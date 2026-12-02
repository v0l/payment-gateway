mod common;
use axum::http::StatusCode;
use common::*;
use payment_gateway::providers::{EventSink, ProviderEvent};
use payment_gateway::service::ProviderSink;
use serde_json::{Value, json};

async fn paid_lightning(h: &Harness, t: &TenantFixture, provider_id: u64, cents: u64) -> String {
    let p = new_payment(h, t, eur("o", cents)).await;
    let id = p["id"].as_str().unwrap().to_string();
    let (_, r) = attempt(h, t, &id, json!({"method": "lightning"})).await;
    let hash = r["attempts"][0]["details"]["payment_hash"]
        .as_str()
        .unwrap()
        .to_string();
    ProviderSink {
        service: h.service.clone(),
        provider_id,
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
    id
}

async fn refund(h: &Harness, t: &TenantFixture, id: &str, key: &str, body: Value) -> Reply {
    send(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(&t.key),
        &[("idempotency-key", key)],
        body,
    )
    .await
}

async fn post(app: &axum::Router, key: &str, id: &str) -> Reply {
    send(
        app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(key),
        &[("idempotency-key", "k1")],
        json!({"amount": 100}),
    )
    .await
}

async fn refund_rows(h: &Harness, id: &str) -> i64 {
    let raw = hex::decode(id).unwrap();
    sqlx::query_scalar("select count(*) from refund where payment_id = ?")
        .bind(raw)
        .fetch_one(&h.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn same_key_replays_the_stored_refund() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let id = paid_lightning(&h, &t, ln, 5000).await;

    let a = refund(&h, &t, &id, "k1", json!({"amount": 100})).await;
    let b = refund(&h, &t, &id, "k1", json!({"amount": 100})).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.text);
    assert_eq!(b.status, StatusCode::OK, "{}", b.text);
    assert_eq!(a.json["id"], b.json["id"]);
    assert_eq!(refund_rows(&h, &id).await, 1);
    assert_eq!(mock(&h, ln).refunds.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn concurrent_requests_with_one_key_create_one_refund() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let id = paid_lightning(&h, &t, ln, 5000).await;

    let a = tokio::spawn({
        let (h, k, id) = (h.app.clone(), t.key.clone(), id.clone());
        async move { post(&h, &k, &id).await }
    });
    let b = tokio::spawn({
        let (h, k, id) = (h.app.clone(), t.key.clone(), id.clone());
        async move { post(&h, &k, &id).await }
    });
    let (a, b) = (a.await.unwrap(), b.await.unwrap());
    for r in [&a, &b] {
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        assert_eq!(r.json["id"], a.json["id"]);
    }
    assert_eq!(refund_rows(&h, &id).await, 1);
    assert_eq!(mock(&h, ln).refunds.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn same_key_with_different_amount_conflicts_and_writes_nothing() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let id = paid_lightning(&h, &t, ln, 5000).await;

    refund(&h, &t, &id, "k1", json!({"amount": 100})).await;
    let r = refund(&h, &t, &id, "k1", json!({"amount": 200})).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.text);
    assert_eq!(refund_rows(&h, &id).await, 1);
    assert_eq!(mock(&h, ln).refunds.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn keys_are_independent_per_tenant() {
    let h = harness().await;
    let a = tenant(&h).await;
    let b = tenant(&h).await;
    let pa = provider(&h, &a, "lightning", json!({}), None).await;
    let pb = provider(&h, &b, "lightning", json!({}), None).await;
    let ida = paid_lightning(&h, &a, pa, 5000).await;
    let idb = paid_lightning(&h, &b, pb, 5000).await;

    let ra = refund(&h, &a, &ida, "shared", json!({"amount": 100})).await;
    let rb = refund(&h, &b, &idb, "shared", json!({"amount": 100})).await;
    assert_eq!(ra.status, StatusCode::OK);
    assert_eq!(rb.status, StatusCode::OK);
    assert_ne!(ra.json["id"], rb.json["id"]);
    let cross = refund(&h, &b, &ida, "shared", json!({"amount": 100})).await;
    assert_eq!(cross.status, StatusCode::NOT_FOUND, "{}", cross.text);
    assert_eq!(refund_rows(&h, &ida).await, 1);
}

#[tokio::test]
async fn failed_refund_is_replayed_not_retried() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let id = paid_lightning(&h, &t, ln, 5000).await;

    *mock(&h, ln).fail_refund.lock().unwrap() = true;
    let a = refund(&h, &t, &id, "k1", json!({"amount": 100})).await;
    assert_eq!(a.json["status"], "failed");
    *mock(&h, ln).fail_refund.lock().unwrap() = false;
    let b = refund(&h, &t, &id, "k1", json!({"amount": 100})).await;
    assert_eq!(b.json["status"], "failed");
    assert_eq!(a.json["id"], b.json["id"]);
    assert_eq!(refund_rows(&h, &id).await, 1);
    assert_eq!(mock(&h, ln).refunds.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn overlong_key_is_rejected() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let id = paid_lightning(&h, &t, ln, 5000).await;
    let r = refund(&h, &t, &id, &"x".repeat(129), json!({"amount": 100})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
}
