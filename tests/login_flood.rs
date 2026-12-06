mod common;
use axum::http::StatusCode;
use common::*;
use payment_gateway::accounts;
use payment_gateway::api::{self, AppState};
use payment_gateway::ratelimit::{RateConfig, RateLimits, Rule};
use serde_json::{Value, json};
use std::sync::Arc;

fn gated(h: &Harness, config: RateConfig) -> (axum::Router, Arc<RateLimits>) {
    let mut state = AppState::new(h.service.clone(), ADMIN.into(), true, None);
    let limits = Arc::new(RateLimits::new(config));
    state.rate_limits = limits.clone();
    (api::router(state), limits)
}

fn config(hash_concurrency: usize) -> RateConfig {
    let big = Rule::new(100_000, 100_000.0);
    RateConfig {
        login_ip: big,
        login_global: big,
        hash_concurrency,
        console_inflight: 10_000,
        ..RateConfig::default()
    }
}

async fn login_from(app: &axum::Router, ip: &str, body: Value) -> Reply {
    send(
        app,
        "POST",
        "/console/api/login",
        None,
        &[("x-forwarded-for", ip)],
        body,
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifty_bad_logins_from_fifty_addresses_with_a_cap_of_two_mostly_get_429() {
    let h = harness().await;
    let (app, limits) = gated(&h, config(2));
    let mut tasks = Vec::new();
    for i in 0..50 {
        let app = app.clone();
        tasks.push(tokio::spawn(async move {
            login_from(
                &app,
                &format!("198.51.100.{i}"),
                json!({"email": format!("victim{i}@example.com"), "password": "wrong wrong wrong"}),
            )
            .await
        }));
    }
    let mut limited = 0;
    let mut unauthorized = 0;
    for t in tasks {
        let r = t.await.expect("no panic");
        match r.status {
            StatusCode::TOO_MANY_REQUESTS => {
                assert!(r.headers.contains_key("retry-after"));
                limited += 1;
            }
            StatusCode::UNAUTHORIZED => unauthorized += 1,
            other => panic!("unexpected {other}"),
        }
    }
    assert_eq!(limited + unauthorized, 50);
    assert!(limited >= 25, "only {limited} limited");
    assert!(unauthorized >= 1);
    assert_eq!(limits.hash_gate.verifications(), unauthorized);
    assert_eq!(limits.hash_gate.available(), 2);
}

#[tokio::test]
async fn permit_is_released_after_wrong_password_and_after_success() {
    let h = harness().await;
    let (app, limits) = gated(&h, config(1));
    let hash = accounts::hash_password("correct horse battery").unwrap();
    accounts::insert_account(&h.pool, "real@example.com", &hash, false)
        .await
        .unwrap();
    let bad = login_from(
        &app,
        "203.0.113.1",
        json!({"email": "real@example.com", "password": "nope nope nope"}),
    )
    .await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
    assert_eq!(limits.hash_gate.available(), 1);
    let unknown = login_from(
        &app,
        "203.0.113.2",
        json!({"email": "ghost@example.com", "password": "nope nope nope"}),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);
    assert_eq!(limits.hash_gate.available(), 1);
    let ok = login_from(
        &app,
        "203.0.113.3",
        json!({"email": "real@example.com", "password": "correct horse battery"}),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text);
    assert_eq!(limits.hash_gate.available(), 1);
    assert_eq!(limits.hash_gate.verifications(), 3);
}

#[tokio::test]
async fn malformed_login_bodies_cost_no_hash() {
    let h = harness().await;
    let (app, limits) = gated(&h, config(2));
    let bodies = [
        json!({"email": "not-an-email", "password": "whatever whatever"}),
        json!({"email": "", "password": "whatever whatever"}),
        json!({"email": "a@b", "password": "whatever whatever"}),
        json!({"password": "whatever whatever"}),
        json!({"email": "x@example.com"}),
        json!([1, 2, 3]),
        json!("text"),
    ];
    for b in bodies {
        let r = login_from(&app, "203.0.113.9", b.clone()).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{b}");
    }
    assert_eq!(limits.hash_gate.verifications(), 0);
    assert_eq!(limits.hash_gate.available(), 2);
}

#[tokio::test]
async fn global_login_bucket_answers_429_before_any_hash() {
    let h = harness().await;
    let (app, limits) = gated(
        &h,
        RateConfig {
            login_global: Rule::new(2, 0.001),
            ..config(8)
        },
    );
    let mut statuses = Vec::new();
    for i in 0..5 {
        let r = login_from(
            &app,
            &format!("192.0.2.{i}"),
            json!({"email": format!("u{i}@example.com"), "password": "wrong wrong wrong"}),
        )
        .await;
        if r.status == StatusCode::TOO_MANY_REQUESTS {
            assert!(r.headers.contains_key("retry-after"));
        }
        statuses.push(r.status);
    }
    assert_eq!(
        statuses,
        vec![
            StatusCode::UNAUTHORIZED,
            StatusCode::UNAUTHORIZED,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::TOO_MANY_REQUESTS
        ]
    );
    assert_eq!(limits.hash_gate.verifications(), 2);
}

#[tokio::test]
async fn console_inflight_cap_sheds_with_503_and_retry_after() {
    let h = harness().await;
    let (app, limits) = gated(
        &h,
        RateConfig {
            console_inflight: 1,
            ..config(8)
        },
    );
    let held = limits.console_inflight.clone().try_acquire_owned().unwrap();
    let r = login_from(
        &app,
        "192.0.2.1",
        json!({"email": "u@example.com", "password": "wrong wrong wrong"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(r.headers.contains_key("retry-after"));
    assert_eq!(limits.hash_gate.verifications(), 0);
    let health = send(&app, "GET", "/health", None, &[], Value::Null).await;
    assert_eq!(health.status, StatusCode::OK);
    drop(held);
    let r = login_from(
        &app,
        "192.0.2.1",
        json!({"email": "u@example.com", "password": "wrong wrong wrong"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}
