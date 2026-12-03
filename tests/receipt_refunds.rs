mod common;
use axum::http::StatusCode;
use chrono::Utc;
use common::*;
use payment_gateway::db;
use payment_gateway::providers::{EventSink, ProviderEvent};
use payment_gateway::service::ProviderSink;
use serde_json::{Value, json};

struct Paid {
    id: String,
    hash: String,
    provider: u64,
}

async fn paid(h: &Harness, t: &TenantFixture, cents: u64) -> Paid {
    let provider = provider(h, t, "lightning", json!({}), None).await;
    let p = new_payment(h, t, eur("rf", cents)).await;
    let id = p["id"].as_str().unwrap().to_string();
    let (_, r) = attempt(h, t, &id, json!({"method": "lightning"})).await;
    let hash = r["attempts"][0]["details"]["payment_hash"]
        .as_str()
        .unwrap()
        .to_string();
    ProviderSink {
        service: h.service.clone(),
        provider_id: provider,
    }
    .event(
        ProviderEvent::Paid {
            lookup: hash.clone(),
            reference: hash.clone(),
            amount: None,
            confirmed: true,
            saved: None,
        },
        None,
    )
    .await
    .unwrap();
    Paid { id, hash, provider }
}

async fn refund(h: &Harness, t: &TenantFixture, id: &str, body: Value) -> Value {
    let (s, r) = call(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(&t.key),
        body,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    r
}

async fn receipt(h: &Harness, id: &str) -> (StatusCode, String) {
    let r = send(
        &h.app,
        "GET",
        &format!("/receipt/{id}"),
        None,
        &[],
        Value::Null,
    )
    .await;
    (r.status, r.text)
}

#[tokio::test]
async fn receipt_escapes_every_free_text_field() {
    let h = harness().await;
    let t = tenant(&h).await;
    let (s, r) = call(
        &h.app,
        "POST",
        &format!("/admin/tenants/{}/settings", t.id),
        Some(ADMIN),
        json!({"legal_name": "Acme <script>alert(3)</script>"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let provider = provider(&h, &t, "lightning", json!({}), None).await;
    let (s, p) = call(
        &h.app,
        "POST",
        "/v1/payments",
        Some(&t.key),
        json!({
            "reference": "esc",
            "currency": "EUR",
            "customer_email": "<script>alert(2)</script>@example.com",
            "line_items": [{"name": "Item", "description": "<script>alert(1)</script>", "unit_amount": 5000}]
        }),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{p}");
    let id = p["id"].as_str().unwrap().to_string();
    let (_, r) = attempt(&h, &t, &id, json!({"method": "lightning"})).await;
    let hash = r["attempts"][0]["details"]["payment_hash"]
        .as_str()
        .unwrap()
        .to_string();
    ProviderSink {
        service: h.service.clone(),
        provider_id: provider,
    }
    .event(
        ProviderEvent::Paid {
            lookup: hash.clone(),
            reference: hash,
            amount: None,
            confirmed: true,
            saved: None,
        },
        None,
    )
    .await
    .unwrap();
    refund(&h, &t, &id, json!({"amount": 100})).await;
    let (s, html) = receipt(&h, &id).await;
    assert_eq!(s, StatusCode::OK);
    for n in ["alert(1)", "alert(2)", "alert(3)"] {
        assert!(
            html.contains(&format!("&lt;script&gt;{n}&lt;/script&gt;")),
            "{n} not escaped"
        );
    }
    assert!(!html.contains("<script>alert"));
    assert_eq!(html.matches("<script").count(), 1);
}

#[tokio::test]
async fn partial_refund_shows_amount_net_and_date() {
    let h = harness().await;
    let t = tenant(&h).await;
    let p = paid(&h, &t, 5000).await;
    let (_, before) = receipt(&h, &p.id).await;
    assert!(!before.contains("Refunds"));
    assert!(before.contains("<h1>Receipt</h1>"));

    refund(&h, &t, &p.id, json!({"amount": 1200})).await;
    let (s, html) = receipt(&h, &p.id).await;
    assert_eq!(s, StatusCode::OK);
    assert!(html.contains("<h1>Receipt, partly refunded</h1>"), "{html}");
    assert!(html.contains("Refunds"));
    assert!(html.contains("-12.00 EUR"), "{html}");
    assert!(html.contains("Total refunded"));
    assert!(html.contains("Net paid"));
    assert!(html.contains("38.00 EUR"), "{html}");
    assert!(html.contains(&Utc::now().format("%Y-%m-%d").to_string()));
    assert!(html.contains("Lightning"));
}

#[tokio::test]
async fn full_refund_changes_heading_and_nets_to_zero() {
    let h = harness().await;
    let t = tenant(&h).await;
    let p = paid(&h, &t, 5000).await;
    refund(&h, &t, &p.id, json!({"amount": 2000})).await;
    refund(&h, &t, &p.id, json!({"amount": 3000})).await;
    let (_, html) = receipt(&h, &p.id).await;
    assert!(html.contains("<h1>Receipt, refunded</h1>"), "{html}");
    assert!(html.contains("-50.00 EUR"));
    assert!(html.contains("0.00 EUR"));
    assert_eq!(html.matches("-20.00 EUR").count(), 1);
    assert_eq!(html.matches("-30.00 EUR").count(), 1);
}

#[tokio::test]
async fn failed_refund_leaves_the_receipt_unchanged() {
    let h = harness().await;
    let t = tenant(&h).await;
    let p = paid(&h, &t, 5000).await;
    let (_, before) = receipt(&h, &p.id).await;
    *mock(&h, p.provider).fail_refund.lock().unwrap() = true;
    let r = refund(&h, &t, &p.id, json!({})).await;
    assert_eq!(r["status"], "failed");
    let (_, after) = receipt(&h, &p.id).await;
    assert_eq!(before, after);
}

#[tokio::test]
async fn refund_block_hides_provider_ids_and_destinations() {
    let h = harness().await;
    let t = tenant(&h).await;
    let p = paid(&h, &t, 5000).await;
    refund(
        &h,
        &t,
        &p.id,
        json!({"amount": 1000, "destination": "<script>alert(1)</script>"}),
    )
    .await;
    let rows = db::refunds_for_payment(&h.pool, &hex::decode(&p.id).unwrap().try_into().unwrap())
        .await
        .unwrap();
    let (_, html) = receipt(&h, &p.id).await;
    assert!(html.contains("Refunds"), "{html}");
    assert!(!html.contains("<script>alert"));
    assert!(!html.contains("alert(1)"));
    assert!(!html.contains(&p.hash));
    for r in rows {
        if let Some(e) = r.external_id {
            assert!(!html.contains(&e));
        }
    }
    for marker in ["bolt11", "lnbc", "payment_hash", "destination", "external"] {
        assert!(!html.contains(marker), "leaks {marker}");
    }
}

#[tokio::test]
async fn receipt_stays_404_for_unpaid_and_foreign_refunds_never_show() {
    let h = harness().await;
    let a = tenant(&h).await;
    let b = tenant(&h).await;
    let pa = paid(&h, &a, 5000).await;
    let pb = paid(&h, &b, 7000).await;
    refund(&h, &a, &pa.id, json!({"amount": 1111})).await;

    let unpaid = new_payment(&h, &b, eur("u", 100)).await;
    assert_eq!(
        receipt(&h, unpaid["id"].as_str().unwrap()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(receipt(&h, &"00".repeat(32)).await.0, StatusCode::NOT_FOUND);
    let (s, html) = receipt(&h, &pb.id).await;
    assert_eq!(s, StatusCode::OK);
    assert!(!html.contains("Refunds"));
    assert!(!html.contains("11.11"));
}
