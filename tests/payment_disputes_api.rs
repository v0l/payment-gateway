mod common;
use axum::http::StatusCode;
use common::*;
use payment_gateway::audit::{self, Filter};
use payment_gateway::providers::{DisputeState, EventSink, ProviderEvent};
use payment_gateway::service::ProviderSink;
use serde_json::{Value, json};

async fn setup(h: &Harness) -> (TenantFixture, u64) {
    let t = tenant(h).await;
    let p = provider(h, &t, "lightning", json!({}), None).await;
    (t, p)
}

async fn sink(h: &Harness, provider: u64, ev: ProviderEvent) {
    ProviderSink {
        service: h.service.clone(),
        provider_id: provider,
    }
    .event(ev, None)
    .await
    .unwrap();
}

async fn paid(h: &Harness, t: &TenantFixture, provider: u64, reference: &str) -> (String, String) {
    let p = new_payment(h, t, eur(reference, 1000)).await;
    let id = p["id"].as_str().unwrap().to_string();
    let (s, r) = attempt(h, t, &id, json!({"method": "lightning"})).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let lookup = r["attempts"][0]["details"]["payment_hash"]
        .as_str()
        .unwrap()
        .to_string();
    sink(
        h,
        provider,
        ProviderEvent::Paid {
            lookup: lookup.clone(),
            reference: lookup.clone(),
            amount: None,
            confirmed: true,
            saved: None,
        },
    )
    .await;
    (id, lookup)
}

async fn dispute(h: &Harness, provider: u64, lookup: &str, state: DisputeState) {
    sink(
        h,
        provider,
        ProviderEvent::Dispute {
            lookup: lookup.into(),
            state,
            reason: Some("not received".into()),
        },
    )
    .await;
}

async fn list(h: &Harness, t: &TenantFixture, query: &str) -> (StatusCode, Value) {
    let r = list_reply(h, t, query).await;
    (r.status, r.json)
}

async fn list_reply(h: &Harness, t: &TenantFixture, query: &str) -> Reply {
    send(
        &h.app,
        "GET",
        &format!("/v1/payments{query}"),
        Some(&t.key),
        &[],
        Value::Null,
    )
    .await
}

fn next_cursor(r: &Reply) -> String {
    r.headers["x-next-cursor"].to_str().unwrap().to_string()
}

fn ids(page: &Value) -> Vec<String> {
    page.as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect()
}

async fn refund(h: &Harness, t: &TenantFixture, id: &str, body: Value) -> (StatusCode, Value) {
    call(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(&t.key),
        body,
    )
    .await
}

#[tokio::test]
async fn dispute_status_filter_returns_only_matching_payments() {
    let h = harness().await;
    let (t, p) = setup(&h).await;
    let (open, lk) = paid(&h, &t, p, "open").await;
    let (plain, _) = paid(&h, &t, p, "plain").await;
    dispute(&h, p, &lk, DisputeState::Open).await;

    let (s, r) = list(&h, &t, "?dispute_status=open").await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(ids(&r), vec![open.clone()]);
    let (_, r) = list(&h, &t, "?dispute_status=won").await;
    assert!(ids(&r).is_empty(), "{r}");
    let (_, r) = list(&h, &t, "?dispute_status=any").await;
    assert_eq!(ids(&r), vec![open.clone()]);
    let (_, r) = list(&h, &t, "").await;
    assert_eq!(ids(&r).len(), 2);
    assert!(ids(&r).contains(&plain));

    dispute(&h, p, &lk, DisputeState::Won).await;
    let (_, r) = list(&h, &t, "?dispute_status=open").await;
    assert!(ids(&r).is_empty(), "{r}");
    let (_, r) = list(&h, &t, "?dispute_status=won").await;
    assert_eq!(ids(&r), vec![open.clone()]);
    let (_, r) = list(&h, &t, "?dispute_status=any").await;
    assert_eq!(ids(&r), vec![open]);
    let (_, r) = list(&h, &t, "?dispute_status=lost").await;
    assert!(ids(&r).is_empty(), "{r}");
}

#[tokio::test]
async fn dispute_status_combines_with_status_and_cursor() {
    let h = harness().await;
    let (t, p) = setup(&h).await;
    let mut disputed = vec![];
    for i in 0..3 {
        let (id, lk) = paid(&h, &t, p, &format!("d{i}")).await;
        dispute(&h, p, &lk, DisputeState::Open).await;
        disputed.push(id);
    }
    let first_reply = list_reply(&h, &t, "?dispute_status=open&status=paid&limit=2").await;
    let first = first_reply.json.clone();
    assert_eq!(ids(&first).len(), 2);
    let cursor = next_cursor(&first_reply);
    let (_, second) = list(
        &h,
        &t,
        &format!("?dispute_status=open&status=paid&limit=2&cursor={cursor}"),
    )
    .await;
    assert_eq!(ids(&second).len(), 1);
    let mut all = ids(&first);
    all.extend(ids(&second));
    all.sort();
    disputed.sort();
    assert_eq!(all, disputed);
    let (_, none) = list(&h, &t, "?dispute_status=open&status=pending").await;
    assert!(ids(&none).is_empty());
}

#[tokio::test]
async fn invalid_dispute_status_is_a_400_with_field() {
    let h = harness().await;
    let (t, _) = setup(&h).await;
    let (s, r) = list(&h, &t, "?dispute_status=bogus").await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{r}");
    assert_eq!(r["error_detail"]["field"], "dispute_status");
}

#[tokio::test]
async fn tenant_never_sees_another_tenants_disputes() {
    let h = harness().await;
    let (a, pa) = setup(&h).await;
    let (b, _) = setup(&h).await;
    let (_, lk) = paid(&h, &a, pa, "a1").await;
    dispute(&h, pa, &lk, DisputeState::Open).await;
    let (_, r) = list(&h, &b, "?dispute_status=any").await;
    assert!(ids(&r).is_empty(), "{r}");
    let (_, r) = list(&h, &a, "?dispute_status=any").await;
    assert_eq!(ids(&r).len(), 1);
}

async fn refund_count(h: &Harness) -> i64 {
    sqlx::query_scalar("select count(*) from refund")
        .fetch_one(&h.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn refund_on_open_dispute_is_refused_unless_forced() {
    let h = harness().await;
    let (t, p) = setup(&h).await;
    let (id, lk) = paid(&h, &t, p, "r").await;
    dispute(&h, p, &lk, DisputeState::Open).await;

    let (s, r) = refund(&h, &t, &id, json!({"amount": 500, "destination": "lnbc1x"})).await;
    assert_eq!(s, StatusCode::CONFLICT, "{r}");
    assert_eq!(r["error_detail"]["code"], "dispute_open");
    assert_eq!(refund_count(&h).await, 0);
    assert!(mock(&h, p).refunds.lock().unwrap().is_empty());

    let (s, r) = refund(
        &h,
        &t,
        &id,
        json!({"amount": 500, "destination": "lnbc1x", "force": true}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(refund_count(&h).await, 1);
    assert_eq!(mock(&h, p).refunds.lock().unwrap().len(), 1);

    let events = audit::list(
        &h.pool,
        &Filter {
            action: Some("refund.requested".into()),
            limit: Some(50),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(
        events.iter().filter(|e| e.details["force"] == true).count(),
        1
    );
}

#[tokio::test]
async fn refund_after_a_dispute_closes_needs_no_force() {
    let h = harness().await;
    let (t, p) = setup(&h).await;
    let (id, lk) = paid(&h, &t, p, "r2").await;
    dispute(&h, p, &lk, DisputeState::Open).await;
    dispute(&h, p, &lk, DisputeState::Won).await;
    let (s, r) = refund(&h, &t, &id, json!({"amount": 500, "destination": "lnbc1x"})).await;
    assert_eq!(s, StatusCode::OK, "{r}");
}
