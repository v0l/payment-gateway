mod common;
use axum::http::StatusCode;
use common::*;
use payment_gateway::db;
use payment_gateway::logging::Logger;
use serde_json::{Value, json};
use std::sync::{Mutex, OnceLock};

const MARKERS: [&str; 3] = [
    "LEAK_HOST_10_0_0_5:10009",
    "/etc/lnd/tls.cert",
    "Bearer pgw_leaktoken0123456789abcdef",
];

fn leaky() -> String {
    format!(
        "dial tcp {}: cert {} auth {}",
        MARKERS[0], MARKERS[1], MARKERS[2]
    )
}

fn captured() -> &'static Mutex<Vec<String>> {
    static LINES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    static INSTALLED: OnceLock<()> = OnceLock::new();
    let lines = LINES.get_or_init(Default::default);
    INSTALLED.get_or_init(|| {
        let sink = Box::new(|line: &str| captured().lock().unwrap().push(line.to_string()));
        let logger = Logger::new(log::LevelFilter::Trace, true, sink);
        if log::set_boxed_logger(Box::new(logger)).is_ok() {
            log::set_max_level(log::LevelFilter::Trace);
        }
    });
    lines
}

fn assert_no_markers(text: &str) {
    for m in MARKERS {
        assert!(!text.contains(m), "{m} leaked in {text}");
    }
    assert!(
        !text.contains("10009") && !text.contains("tls.cert"),
        "{text}"
    );
}

fn assert_generic(s: StatusCode, body: &Value, text: &str, message: &str) {
    assert_eq!(s, StatusCode::BAD_GATEWAY, "{text}");
    assert_eq!(body["error_detail"]["code"], "upstream_error", "{text}");
    assert_eq!(body["error"], message, "{text}");
    assert_no_markers(text);
}

async fn arm(h: &Harness, id: u64) {
    h.service.registry.get(id).await.unwrap();
    *mock(h, id).fail_with.lock().unwrap() = Some(leaky());
}

#[tokio::test]
async fn attempt_failure_hides_provider_text_and_logs_it() {
    let lines = captured();
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let p = new_payment(&h, &t, eur("a", 100)).await;
    let id = p["id"].as_str().unwrap();
    arm(&h, ln).await;
    let r = send(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/attempts"),
        Some(&t.key),
        &[],
        json!({"method": "lightning"}),
    )
    .await;
    assert_generic(r.status, &r.json, &r.text, "provider rejected the request");
    assert_eq!(r.json["provider_method"], "lightning");
    let logged = lines.lock().unwrap().join("\n");
    assert!(logged.contains(MARKERS[0]) && logged.contains(MARKERS[1]));
    assert!(!logged.contains('\u{1b}'));
    let got = get_payment(&h, &t, id).await;
    assert!(got["attempts"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn pay_page_attempt_failure_hides_provider_text() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let p = new_payment(&h, &t, eur("a", 100)).await;
    let id = p["id"].as_str().unwrap();
    arm(&h, ln).await;
    let r = send(
        &h.app,
        "POST",
        &format!("/pay/{id}/attempts"),
        None,
        &[],
        json!({"method": "lightning", "provider_id": ln}),
    )
    .await;
    assert_generic(r.status, &r.json, &r.text, "provider rejected the request");
}

#[tokio::test]
async fn unavailable_provider_is_reported_generically() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let p = new_payment(&h, &t, eur("a", 100)).await;
    let id = p["id"].as_str().unwrap();
    sqlx::query("update provider_config set config = ? where id = ?")
        .bind("not sealed LEAK_HOST_10_0_0_5:10009 /etc/lnd/tls.cert")
        .bind(ln)
        .execute(&h.pool)
        .await
        .unwrap();
    h.service.registry.invalidate(ln);
    let r = send(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/attempts"),
        Some(&t.key),
        &[],
        json!({"method": "lightning"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_GATEWAY, "{}", r.text);
    assert_eq!(r.json["error"], "provider unavailable");
    assert_no_markers(&r.text);
}

#[tokio::test]
async fn off_session_charge_failure_hides_provider_text() {
    let h = harness().await;
    let t = tenant(&h).await;
    let st = provider(&h, &t, "stripe", json!({}), None).await;
    let p = new_payment(
        &h,
        &t,
        json!({"reference": "first", "amount": 1000, "currency": "EUR", "customer_ref": "cust-1", "customer_email": "a@b.c"}),
    )
    .await;
    let id = p["id"].as_str().unwrap();
    let (_, r) = attempt(&h, &t, id, json!({"method": "stripe", "save_method": true})).await;
    let aid = r["attempts"][0]["id"].as_u64().unwrap();
    let lookup = db::get_attempt(&h.pool, aid).await.unwrap().unwrap().lookup;
    let hook = send(
        &h.app,
        "POST",
        &format!("/hook/{}/{st}", t.id),
        None,
        &[("x-mock-secret", "mock-secret")],
        json!({"lookup": lookup, "saved": "pm_card_1"}),
    )
    .await;
    assert_eq!(hook.status, StatusCode::OK, "{}", hook.text);
    let (_, saved) = call(
        &h.app,
        "GET",
        "/v1/saved-methods?customer_ref=cust-1",
        Some(&t.key),
        Value::Null,
    )
    .await;
    let sid = saved[0]["id"].as_u64().unwrap();
    arm(&h, st).await;
    let r = send(
        &h.app,
        "POST",
        &format!("/v1/saved-methods/{sid}/charge"),
        Some(&t.key),
        &[("idempotency-key", "k")],
        eur("r", 100),
    )
    .await;
    assert_generic(r.status, &r.json, &r.text, "provider rejected the request");
}

#[tokio::test]
async fn capture_failure_hides_provider_text() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let p = new_payment(&h, &t, eur("a", 100)).await;
    let id = p["id"].as_str().unwrap();
    let (_, r) = attempt(&h, &t, id, json!({"method": "lightning"})).await;
    let aid = r["attempts"][0]["id"].as_u64().unwrap();
    let lookup = db::get_attempt(&h.pool, aid).await.unwrap().unwrap().lookup;
    arm(&h, ln).await;
    let r = send(
        &h.app,
        "GET",
        &format!("/pay/{id}/return?token={lookup}"),
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_generic(r.status, &r.json, &r.text, "provider rejected the request");
}

#[tokio::test]
async fn refund_failure_hides_provider_text_and_logs_it() {
    let lines = captured();
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let p = new_payment(&h, &t, eur("a", 5000)).await;
    let id = p["id"].as_str().unwrap().to_string();
    let (_, r) = attempt(&h, &t, &id, json!({"method": "lightning"})).await;
    let hash = r["attempts"][0]["details"]["payment_hash"]
        .as_str()
        .unwrap()
        .to_string();
    use payment_gateway::providers::{EventSink, ProviderEvent};
    payment_gateway::service::ProviderSink {
        service: h.service.clone(),
        provider_id: ln,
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
    arm(&h, ln).await;
    let r = send(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(&t.key),
        &[],
        json!({"amount": 100}),
    )
    .await;
    assert_eq!(r.json["status"], "failed", "{}", r.text);
    assert_no_markers(&r.text);
    let (_, got) = call(
        &h.app,
        "GET",
        &format!("/v1/payments/{id}"),
        Some(&t.key),
        Value::Null,
    )
    .await;
    assert_no_markers(&got.to_string());
    let logged = lines.lock().unwrap().join("\n");
    assert!(logged.contains(MARKERS[0]));
}

#[tokio::test]
async fn rate_lookup_failure_is_generic() {
    let h = harness().await;
    let t = tenant(&h).await;
    let r = send(
        &h.app,
        "POST",
        "/v1/payments",
        Some(&t.key),
        &[],
        json!({"reference": "x", "amount": 100, "currency": "JPY"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_GATEWAY, "{}", r.text);
    assert_eq!(r.json["error_detail"]["code"], "upstream_error");
    assert_eq!(r.json["error"], "exchange rate unavailable");
}

#[tokio::test]
async fn tenant_b_gets_the_same_body_and_no_log_detail() {
    let h = harness().await;
    let a = tenant(&h).await;
    let b = tenant(&h).await;
    let la = provider(&h, &a, "lightning", json!({}), None).await;
    let lb = provider(&h, &b, "lightning", json!({}), None).await;
    arm(&h, la).await;
    h.service.registry.get(lb).await.unwrap();
    *mock(&h, lb).fail_with.lock().unwrap() = Some("other tenant detail".into());
    let pa = new_payment(&h, &a, eur("a", 100)).await;
    let pb = new_payment(&h, &b, eur("b", 100)).await;
    let ra = send(
        &h.app,
        "POST",
        &format!("/v1/payments/{}/attempts", pa["id"].as_str().unwrap()),
        Some(&a.key),
        &[],
        json!({"method": "lightning"}),
    )
    .await;
    let rb = send(
        &h.app,
        "POST",
        &format!("/v1/payments/{}/attempts", pb["id"].as_str().unwrap()),
        Some(&b.key),
        &[],
        json!({"method": "lightning"}),
    )
    .await;
    assert_eq!(ra.json, rb.json);
    assert!(!rb.text.contains("LEAK_HOST") && !rb.text.contains("other tenant"));
    let cross = send(
        &h.app,
        "POST",
        &format!("/v1/payments/{}/attempts", pa["id"].as_str().unwrap()),
        Some(&b.key),
        &[],
        json!({"method": "lightning"}),
    )
    .await;
    assert_eq!(cross.status, StatusCode::NOT_FOUND);
    assert_no_markers(&cross.text);
}

#[tokio::test]
async fn webhook_parse_failure_returns_a_fixed_body_and_logs_the_cause() {
    let lines = captured();
    let h = harness().await;
    let t = tenant(&h).await;
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    arm(&h, ln).await;
    let r = send(
        &h.app,
        "POST",
        &format!("/hook/{}/{ln}", t.id),
        None,
        &[("x-mock-secret", "mock-secret")],
        json!({"lookup": "x"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    assert_eq!(r.json["error"], "invalid webhook");
    assert_no_markers(&r.text);
    let logged = lines.lock().unwrap().join("\n");
    assert!(logged.contains(MARKERS[0]));
}
