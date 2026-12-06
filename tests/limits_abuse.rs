mod common;
use axum::http::StatusCode;
use common::*;
use payment_gateway::api::{self, AppState};
use payment_gateway::ratelimit::{RateConfig, RateLimits, Rule};
use serde_json::Value;
use std::sync::Arc;
use tower::ServiceExt;

fn limited_app(h: &Harness, config: RateConfig) -> axum::Router {
    let mut state = AppState::new(h.service.clone(), ADMIN.into(), true, None);
    state.rate_limits = Arc::new(RateLimits::new(config));
    api::router(state)
}

fn generous() -> RateConfig {
    let big = Rule::new(10_000, 1000.0);
    RateConfig {
        api_key: big,
        api_ip: big,
        pay_ip: big,
        pay_attempt_ip: big,
        signup_ip: big,
        login_ip: big,
        login_global: big,
        hash_concurrency: 8,
        console_inflight: 10_000,
        hook_ip: big,
        reset_ip: big,
        reset_email: big,
        token_confirm_ip: big,
        admin_ip: big,
        streams_per_ip: 8,
        streams_per_payment: 32,
    }
}

fn admin_limited(h: &Harness) -> axum::Router {
    limited_app(
        h,
        RateConfig {
            admin_ip: Rule::new(10, 0.001),
            ..generous()
        },
    )
}

async fn get_as(app: &axum::Router, path: &str, token: &str, xff: &str) -> Reply {
    send(
        app,
        "GET",
        path,
        Some(token),
        &[("x-forwarded-for", xff)],
        Value::Null,
    )
    .await
}

#[tokio::test]
async fn wrong_admin_tokens_are_throttled_but_a_good_token_from_another_ip_works() {
    let h = harness().await;
    let app = admin_limited(&h);
    for _ in 0..10 {
        let r = get_as(&app, "/admin/tenants", "wrong", "5.5.5.5").await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let r = get_as(&app, "/admin/tenants", "wrong", "5.5.5.5").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers.contains_key("retry-after"));
    let r = get_as(&app, "/admin/tenants", ADMIN, "6.6.6.6").await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn correct_admin_token_does_not_consume_the_failure_bucket() {
    let h = harness().await;
    let app = admin_limited(&h);
    for _ in 0..30 {
        let r = get_as(&app, "/admin/tenants", ADMIN, "5.5.5.5").await;
        assert_eq!(r.status, StatusCode::OK);
    }
    for _ in 0..10 {
        let r = get_as(&app, "/admin/tenants", "wrong", "5.5.5.5").await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn admin_failure_bucket_ignores_a_spoofed_first_hop() {
    let h = harness().await;
    let app = admin_limited(&h);
    for i in 0..10 {
        let xff = format!("9.9.9.{i}, 5.5.5.5");
        let r = get_as(&app, "/admin/tenants", "wrong", &xff).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let r = get_as(&app, "/admin/tenants", "wrong", "1.2.3.4, 5.5.5.5").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn metrics_failures_share_the_admin_failure_bucket() {
    let h = harness().await;
    let app = admin_limited(&h);
    for _ in 0..10 {
        let r = get_as(&app, "/metrics", "wrong", "5.5.5.5").await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let r = get_as(&app, "/metrics", "wrong", "5.5.5.5").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    let r = get_as(&app, "/metrics", ADMIN, "5.5.5.5").await;
    assert_eq!(r.status, StatusCode::OK);
    let r = get_as(&app, "/metrics", ADMIN, "6.6.6.6").await;
    assert_eq!(r.status, StatusCode::OK);
}

fn open_streams(h: &Harness) -> f64 {
    h.service
        .metrics
        .gauges("gateway_sse_streams")
        .first()
        .map(|g| g.1)
        .unwrap_or(0.0)
}

async fn open_stream(
    app: &axum::Router,
    id: &str,
    xff: &str,
) -> (
    StatusCode,
    axum::http::HeaderMap,
    axum::body::BodyDataStream,
) {
    let req = axum::http::Request::builder()
        .uri(format!("/pay/{id}/events"))
        .header("x-forwarded-for", xff)
        .body(axum::body::Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    (
        res.status(),
        res.headers().clone(),
        res.into_body().into_data_stream(),
    )
}

async fn payment_id(h: &Harness) -> String {
    let t = tenant(h).await;
    let p = new_payment(h, &t, eur("o", 1000)).await;
    p["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn ninth_stream_from_one_ip_is_refused_and_closing_frees_a_slot() {
    let h = harness().await;
    let id = payment_id(&h).await;
    let app = limited_app(&h, generous());
    let mut open = vec![];
    for _ in 0..8 {
        let (status, _, body) = open_stream(&app, &id, "7.7.7.7").await;
        assert_eq!(status, StatusCode::OK);
        open.push(body);
    }
    assert_eq!(open_streams(&h), 8.0);
    let (status, headers, _) = open_stream(&app, &id, "7.7.7.7").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key("retry-after"));
    let (status, _, other) = open_stream(&app, &id, "8.8.8.8").await;
    assert_eq!(status, StatusCode::OK);
    open.push(other);
    assert_eq!(open_streams(&h), 9.0);

    drop(open.remove(0));
    assert_eq!(open_streams(&h), 8.0);
    let (status, _, again) = open_stream(&app, &id, "7.7.7.7").await;
    assert_eq!(status, StatusCode::OK);
    drop(open);
    drop(again);
    assert_eq!(open_streams(&h), 0.0);
}

#[tokio::test]
async fn thirty_third_stream_on_one_payment_is_refused() {
    let h = harness().await;
    let id = payment_id(&h).await;
    let app = limited_app(&h, generous());
    let mut open = vec![];
    for i in 0..32 {
        let (status, _, body) = open_stream(&app, &id, &format!("10.0.0.{}", i / 4)).await;
        assert_eq!(status, StatusCode::OK, "{i}");
        open.push(body);
    }
    let (status, _, _) = open_stream(&app, &id, "10.9.9.9").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn streams_are_released_when_the_server_shuts_down() {
    use futures::StreamExt;
    let h = harness().await;
    let id = payment_id(&h).await;
    let mut state = AppState::new(h.service.clone(), ADMIN.into(), true, None);
    state.rate_limits = Arc::new(RateLimits::new(generous()));
    let ops = state.ops.clone();
    let app = api::router(state);
    let (_, _, mut body) = open_stream(&app, &id, "7.7.7.7").await;
    body.next().await;
    assert_eq!(open_streams(&h), 1.0);
    ops.begin_shutdown();
    while body.next().await.is_some() {}
    drop(body);
    assert_eq!(open_streams(&h), 0.0);
}

#[tokio::test]
async fn env_rate_api_key_limits_the_fourth_request() {
    let h = harness().await;
    let t = tenant(&h).await;
    let get = |k: &str| (k == "RATE_API_KEY").then(|| "3:1".to_string());
    let mut env = payment_gateway::config::Env::new(&get);
    let mut rate = RateConfig::from_env(&mut env);
    env.finish().unwrap();
    rate.api_ip = Rule::new(10_000, 1000.0);
    let app = limited_app(&h, rate);
    for _ in 0..3 {
        let r = send(&app, "GET", "/v1/methods", Some(&t.key), &[], Value::Null).await;
        assert_eq!(r.status, StatusCode::OK);
    }
    let r = send(&app, "GET", "/v1/methods", Some(&t.key), &[], Value::Null).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
}
