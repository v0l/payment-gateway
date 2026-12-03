mod common;
use axum::Router;
use axum::http::StatusCode;
use common::*;
use payment_gateway::ratelimit::{RateConfig, RateLimits, Rule};
use payment_gateway::{accounts, api};
use serde_json::{Value, json};
use std::sync::Arc;

const PW: &str = "correct horse battery";

fn open_app(h: &Harness) -> Router {
    api::router(open_state(h))
}

fn open_state(h: &Harness) -> api::AppState {
    let mut state = api::AppState::new(h.service.clone(), ADMIN.into(), true, None);
    state.open_signup = true;
    state
}

fn limited_app(h: &Harness, config: RateConfig) -> Router {
    let mut state = open_state(h);
    state.rate_limits = Arc::new(RateLimits::new(config));
    api::router(state)
}

async fn post_from(app: &Router, path: &str, ip: &str, body: Value) -> Reply {
    send(
        app,
        "POST",
        &format!("/console/api{path}"),
        None,
        &[("x-forwarded-for", ip)],
        body,
    )
    .await
}

async fn request_link(app: &Router, email: &str, ip: &str) -> Reply {
    post_from(app, "/signup/request", ip, json!({"email": email})).await
}

fn token_in(text: &str) -> String {
    let start = text.find("/console/signup/").expect("signup link");
    text[start..]
        .split_whitespace()
        .next()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .trim_end_matches(['"', '<'])
        .to_string()
}

async fn mailed_token(h: &Harness, app: &Router, email: &str, ip: &str) -> String {
    h.mailer.clear();
    let r = request_link(app, email, ip).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let sent = h.mailer.wait_for(1).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, email.to_lowercase());
    token_in(&sent[0].text)
}

async fn complete(app: &Router, token: &str, extra: Value) -> Reply {
    let mut body = json!({"token": token, "password": PW});
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    post_from(app, "/signup", "203.0.113.50", body).await
}

struct Signed {
    cookie: String,
    csrf: String,
}

impl Signed {
    fn of(r: &Reply) -> Self {
        Self {
            cookie: r.headers["set-cookie"]
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .trim_start_matches("pgw_session=")
                .to_string(),
            csrf: r.json["csrf"].as_str().unwrap().to_string(),
        }
    }

    async fn req(&self, app: &Router, method: &str, path: &str, body: Value) -> Reply {
        let cookie = format!("pgw_session={}", self.cookie);
        send(
            app,
            method,
            &format!("/console/api{path}"),
            None,
            &[
                ("cookie", cookie.as_str()),
                ("x-csrf-token", self.csrf.as_str()),
            ],
            body,
        )
        .await
    }
}

#[tokio::test]
async fn request_route_is_404_when_the_flag_is_off() {
    let h = harness_with_mail().await;
    let r = request_link(&h.app, "new@example.com", "198.51.100.1").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(h.mailer.sent().is_empty());
}

#[tokio::test]
async fn status_says_closed_when_the_flag_is_off() {
    let h = harness_with_mail().await;
    let r = send(
        &h.app,
        "GET",
        "/console/api/signup/status",
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["open"], false);
}

#[tokio::test]
async fn status_reports_the_flag_when_on() {
    let h = harness_with_mail().await;
    let r = send(
        &open_app(&h),
        "GET",
        "/console/api/signup/status",
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["open"], true);
}

#[tokio::test]
async fn request_link_signup_creates_a_verified_account_with_an_untrusted_project() {
    let h = harness_with_mail().await;
    let app = open_app(&h);
    let token = mailed_token(&h, &app, "New@Example.com", "198.51.100.2").await;
    let info = send(
        &app,
        "GET",
        &format!("/console/api/signup/info/{token}"),
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(info.json["email"], "new@example.com");
    let r = complete(&app, &token, json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["email"], "new@example.com");
    assert_eq!(r.json["is_operator"], false);
    let session = Signed::of(&r);
    let me = session.req(&app, "GET", "/me", Value::Null).await;
    assert_eq!(me.status, StatusCode::OK);
    let projects = me.json["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["role"], "owner");
    let pid = projects[0]["id"].as_u64().unwrap();
    let p = session
        .req(&app, "GET", &format!("/projects/{pid}"), Value::Null)
        .await;
    assert_eq!(p.json["trusted"], false);
    let account = accounts::account_by_email(&h.pool, "new@example.com")
        .await
        .unwrap()
        .unwrap();
    assert!(account.email_verified_at.is_some());
    assert_eq!(account.source, "self_serve");
    let login = post_from(
        &app,
        "/login",
        "198.51.100.3",
        json!({"email": "new@example.com", "password": PW}),
    )
    .await;
    assert_eq!(login.status, StatusCode::OK);
}

#[tokio::test]
async fn signup_events_are_audited() {
    let h = harness_with_mail().await;
    let app = open_app(&h);
    let token = mailed_token(&h, &app, "audit@example.com", "198.51.100.4").await;
    complete(&app, &token, json!({})).await;
    for action in ["signup.requested", "signup.completed"] {
        let n: i64 = sqlx::query_scalar("select count(*) from audit_event where action = ?")
            .bind(action)
            .fetch_one(&h.pool)
            .await
            .unwrap();
        assert_eq!(n, 1, "{action}");
    }
}

#[tokio::test]
async fn known_and_unknown_emails_get_the_same_answer_and_the_owner_is_not_mailed() {
    let h = harness_with_mail().await;
    let app = open_app(&h);
    let hash = accounts::hash_password(PW).unwrap();
    accounts::insert_account(&h.pool, "owner@example.com", &hash, false)
        .await
        .unwrap();
    let known = request_link(&app, "owner@example.com", "198.51.100.5").await;
    let unknown = request_link(&app, "nobody@example.com", "198.51.100.6").await;
    assert_eq!(known.status, unknown.status);
    assert_eq!(known.text, unknown.text);
    let sent = h.mailer.wait_for(1).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let sent_after = h.mailer.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent_after.len(), 1);
    assert_eq!(sent_after[0].to, "nobody@example.com");
    let tokens: i64 = sqlx::query_scalar("select count(*) from signup_request where email = ?")
        .bind("owner@example.com")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(tokens, 0);
}

#[tokio::test]
async fn expired_reused_and_foreign_tokens_are_refused() {
    let h = harness_with_mail().await;
    let app = open_app(&h);

    let expired = mailed_token(&h, &app, "late@example.com", "198.51.100.7").await;
    sqlx::query("update signup_request set expires = ? where email = ?")
        .bind(chrono::Utc::now() - chrono::Duration::minutes(1))
        .bind("late@example.com")
        .execute(&h.pool)
        .await
        .unwrap();
    assert_eq!(
        complete(&app, &expired, json!({})).await.status,
        StatusCode::NOT_FOUND
    );

    let once = mailed_token(&h, &app, "once@example.com", "198.51.100.8").await;
    assert_eq!(
        complete(&app, &once, json!({})).await.status,
        StatusCode::OK
    );
    assert_eq!(
        complete(&app, &once, json!({})).await.status,
        StatusCode::NOT_FOUND
    );

    let mine = mailed_token(&h, &app, "mine@example.com", "198.51.100.9").await;
    let r = complete(&app, &mine, json!({"email": "someone.else@example.com"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(
        accounts::account_by_email(&h.pool, "someone.else@example.com")
            .await
            .unwrap()
            .is_none()
    );

    let r = complete(&app, &"ab".repeat(32), json!({})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_newer_request_replaces_the_older_link() {
    let h = harness_with_mail().await;
    let app = open_app(&h);
    let first = mailed_token(&h, &app, "twice@example.com", "198.51.100.10").await;
    let second = mailed_token(&h, &app, "twice@example.com", "198.51.100.11").await;
    assert_eq!(
        complete(&app, &first, json!({})).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        complete(&app, &second, json!({})).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn invite_tokens_still_work_with_the_flag_on() {
    let h = harness_with_mail().await;
    let app = open_app(&h);
    let (_, inv) = call(
        &app,
        "POST",
        "/admin/invites",
        Some(ADMIN),
        json!({"email": "invited@example.com"}),
    )
    .await;
    let token = inv["invite_url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    let r = complete(&app, &token, json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let account = accounts::account_by_email(&h.pool, "invited@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(account.source, "invite");
    assert!(account.email_verified_at.is_some());
}

#[tokio::test]
async fn request_is_rate_limited_per_ip_and_per_email_with_retry_after() {
    let h = harness_with_mail().await;
    let big = Rule::new(10_000, 1000.0);
    let config = RateConfig {
        api_key: big,
        api_ip: big,
        pay_ip: big,
        pay_attempt_ip: big,
        signup_ip: Rule::new(2, 0.001),
        login_ip: big,
        hook_ip: big,
        reset_ip: big,
        reset_email: Rule::new(2, 0.001),
        token_confirm_ip: big,
        admin_ip: big,
        ..Default::default()
    };
    let app = limited_app(&h, config);
    for i in 0..2 {
        let r = request_link(&app, &format!("ip{i}@example.com"), "198.51.100.20").await;
        assert_eq!(r.status, StatusCode::OK);
    }
    let r = request_link(&app, "ip9@example.com", "198.51.100.20").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers.contains_key("retry-after"));

    for i in 0..2 {
        let r = request_link(&app, "same@example.com", &format!("198.51.100.{}", 30 + i)).await;
        assert_eq!(r.status, StatusCode::OK);
    }
    let r = request_link(&app, "same@example.com", "198.51.100.40").await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers.contains_key("retry-after"));
}

#[tokio::test]
async fn self_serve_accounts_are_isolated_and_cannot_lift_test_limits() {
    let h = harness_with_mail().await;
    let app = open_app(&h);
    let a = complete(
        &app,
        &mailed_token(&h, &app, "a@example.com", "198.51.100.50").await,
        json!({}),
    )
    .await;
    let b = complete(
        &app,
        &mailed_token(&h, &app, "b@example.com", "198.51.100.51").await,
        json!({}),
    )
    .await;
    let (sa, sb) = (Signed::of(&a), Signed::of(&b));
    let pa = a.json["projects"][0]["id"].as_u64().unwrap();
    let pb = b.json["projects"][0]["id"].as_u64().unwrap();
    assert_ne!(pa, pb);
    let r = sb
        .req(&app, "GET", &format!("/projects/{pa}"), Value::Null)
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = sb
        .req(
            &app,
            "POST",
            &format!("/projects/{pa}/rotate-key"),
            Value::Null,
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    for path in [
        format!("/admin/projects/{pb}/trusted"),
        format!("/admin/projects/{pb}/limits"),
    ] {
        let r = sa.req(&app, "POST", &path, json!({"trusted": true})).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
    }
    let r = sb
        .req(
            &app,
            "POST",
            "/admin/invites",
            json!({"email": "x@example.com"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let p = sb
        .req(&app, "GET", &format!("/projects/{pb}"), Value::Null)
        .await;
    assert_eq!(p.json["trusted"], false);
}

#[tokio::test]
async fn terms_acceptance_is_required_and_recorded_for_self_serve_signup() {
    let h = harness_with_mail().await;
    let mut state = open_state(&h);
    state.terms_version = Some("2027-01".into());
    let app = api::router(state);
    let token = mailed_token(&h, &app, "terms@example.com", "198.51.100.60").await;
    let r = complete(&app, &token, json!({})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["error_detail"]["field"], "accept_terms");
    let r = complete(&app, &token, json!({"accept_terms": true})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let n: i64 = sqlx::query_scalar("select count(*) from terms_acceptance where version = ?")
        .bind("2027-01")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn operator_account_list_shows_verified_and_source() {
    let h = harness_with_mail().await;
    let app = open_app(&h);
    complete(
        &app,
        &mailed_token(&h, &app, "listed@example.com", "198.51.100.70").await,
        json!({}),
    )
    .await;
    let hash = accounts::hash_password(PW).unwrap();
    accounts::insert_account(&h.pool, "op@example.com", &hash, true)
        .await
        .unwrap();
    let login = post_from(
        &app,
        "/login",
        "198.51.100.71",
        json!({"email": "op@example.com", "password": PW}),
    )
    .await;
    let op = Signed::of(&login);
    let list = op.req(&app, "GET", "/admin/accounts", Value::Null).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.text);
    let row = list
        .json
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["email"] == "listed@example.com")
        .unwrap();
    assert_eq!(row["email_verified"], true);
    assert_eq!(row["source"], "self_serve");
    let op_row = list
        .json
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["email"] == "op@example.com")
        .unwrap();
    assert_eq!(op_row["source"], "invite");
}

#[tokio::test]
async fn signup_token_is_stored_hashed_and_the_plain_token_is_nowhere_in_the_row() {
    let h = harness_with_mail().await;
    let app = open_app(&h);
    let token = mailed_token(&h, &app, "hashed@example.com", "198.51.100.80").await;
    assert_eq!(token.len(), 64);
    let stored: String =
        sqlx::query_scalar("select token_hash from signup_request where email = ?")
            .bind("hashed@example.com")
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_ne!(stored, token);
    assert_eq!(stored, payment_gateway::crypto::hash_api_key(&token));
    let leaks: i64 = sqlx::query_scalar(
        "select count(*) from signup_request where token_hash = ? or email = ? or concat_ws(' ', id, email, token_hash, created, expires, used_at) like ?",
    )
    .bind(&token)
    .bind(&token)
    .bind(format!("%{token}%"))
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(leaks, 0);
}

fn median(mut v: Vec<std::time::Duration>) -> std::time::Duration {
    v.sort();
    v[v.len() / 2]
}

#[tokio::test]
async fn known_and_unknown_requests_answer_in_the_same_time_class() {
    let h = harness_with_mail().await;
    let big = Rule::new(1_000_000, 1_000_000.0);
    let app = limited_app(
        &h,
        RateConfig {
            signup_ip: big,
            reset_email: big,
            ..Default::default()
        },
    );
    let hash = accounts::hash_password(PW).unwrap();
    accounts::insert_account(&h.pool, "taken@example.com", &hash, false)
        .await
        .unwrap();
    let mut known = vec![];
    let mut unknown = vec![];
    for i in 0..20 {
        let t = std::time::Instant::now();
        let a = request_link(&app, "taken@example.com", "198.51.100.90").await;
        known.push(t.elapsed());
        let t = std::time::Instant::now();
        let b = request_link(&app, &format!("free{i}@example.com"), "198.51.100.91").await;
        unknown.push(t.elapsed());
        assert_eq!(a.status, b.status);
        assert_eq!(a.text, b.text);
    }
    let (k, u) = (median(known), median(unknown));
    println!("median known {k:?} unknown {u:?}");
    let (lo, hi) = if k < u { (k, u) } else { (u, k) };
    assert!(
        hi - lo < std::time::Duration::from_millis(20),
        "{k:?} vs {u:?}"
    );
    h.mailer.wait_for(20).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(h.mailer.sent().iter().all(|m| m.to != "taken@example.com"));
    assert_eq!(h.mailer.sent().len(), 20);
}

#[tokio::test]
async fn used_expired_and_unknown_tokens_get_the_same_refusal() {
    let h = harness_with_mail().await;
    let app = open_app(&h);
    let expired = mailed_token(&h, &app, "gone@example.com", "198.51.100.81").await;
    sqlx::query("update signup_request set expires = ? where email = ?")
        .bind(chrono::Utc::now() - chrono::Duration::minutes(1))
        .bind("gone@example.com")
        .execute(&h.pool)
        .await
        .unwrap();
    let used = mailed_token(&h, &app, "spent@example.com", "198.51.100.82").await;
    assert_eq!(
        complete(&app, &used, json!({})).await.status,
        StatusCode::OK
    );
    let refused_expired = complete(&app, &expired, json!({})).await;
    let refused_used = complete(&app, &used, json!({})).await;
    let refused_unknown = complete(&app, &"cd".repeat(32), json!({})).await;
    assert_eq!(refused_expired.status, StatusCode::NOT_FOUND);
    assert_eq!(refused_expired.status, refused_used.status);
    assert_eq!(refused_expired.status, refused_unknown.status);
    assert_eq!(refused_expired.text, refused_used.text);
    assert_eq!(refused_expired.text, refused_unknown.text);
}
