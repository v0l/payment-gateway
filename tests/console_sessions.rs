mod common;
use axum::Router;
use axum::http::StatusCode;
use common::*;
use payment_gateway::{accounts, api, totp, twofactor};
use serde_json::{Value, json};

const PW: &str = "correct horse battery";

struct Client {
    app: Router,
    cookie: String,
    csrf: String,
}

impl Client {
    async fn req(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let r = self.raw(method, path, body, true).await;
        (r.status, r.json)
    }

    async fn raw(&self, method: &str, path: &str, body: Value, with_csrf: bool) -> Reply {
        let mut headers: Vec<(&str, String)> =
            vec![("cookie", format!("pgw_session={}", self.cookie))];
        if with_csrf {
            headers.push(("x-csrf-token", self.csrf.clone()));
        }
        let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        send(
            &self.app,
            method,
            &format!("/console/api{path}"),
            None,
            &h,
            body,
        )
        .await
    }
}

async fn make_account(h: &Harness, email: &str) -> u64 {
    accounts::insert_account(&h.pool, email, &accounts::hash_password(PW).unwrap(), false)
        .await
        .unwrap()
}

async fn login(app: &Router, email: &str) -> Client {
    let r = send(
        app,
        "POST",
        "/console/api/login",
        None,
        &[
            ("user-agent", "TestBrowser/1.0"),
            ("x-forwarded-for", "203.0.113.9"),
        ],
        json!({"email": email, "password": PW}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    Client {
        app: app.clone(),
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

async fn session_count(h: &Harness) -> i64 {
    sqlx::query_scalar("select count(*) from account_session")
        .fetch_one(&h.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn listing_flags_the_current_session_and_revoking_kills_the_other() {
    let h = harness().await;
    make_account(&h, "me@example.com").await;
    let a = login(&h.app, "me@example.com").await;
    let b = login(&h.app, "me@example.com").await;
    let (s, list) = a.req("GET", "/account/sessions", Value::Null).await;
    assert_eq!(s, StatusCode::OK, "{list}");
    let rows = list["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().filter(|r| r["current"] == true).count(), 1);
    assert!(rows.iter().all(|r| r["user_agent"] == "TestBrowser/1.0"));
    assert!(rows.iter().all(|r| r["ip"] == "203.0.113.9"));
    let other = rows.iter().find(|r| r["current"] == false).unwrap()["id"]
        .as_u64()
        .unwrap();
    let (s, _) = a
        .req("DELETE", &format!("/account/sessions/{other}"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = b.req("GET", "/me", Value::Null).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = a.req("GET", "/me", Value::Null).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn revoke_others_keeps_only_the_current_session() {
    let h = harness().await;
    make_account(&h, "me@example.com").await;
    let a = login(&h.app, "me@example.com").await;
    let b = login(&h.app, "me@example.com").await;
    let c = login(&h.app, "me@example.com").await;
    let (s, r) = b
        .req("POST", "/account/sessions/revoke-others", json!({}))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["revoked"], 2);
    assert_eq!(
        a.req("GET", "/me", Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        c.req("GET", "/me", Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(b.req("GET", "/me", Value::Null).await.0, StatusCode::OK);
    let details: Vec<(String,)> =
        sqlx::query_as("select details from audit_event where action = 'session.revoked_others'")
            .fetch_all(&h.pool)
            .await
            .unwrap();
    assert_eq!(details.len(), 1);
    assert!(details[0].0.contains("\"count\":2"), "{}", details[0].0);
}

#[tokio::test]
async fn another_account_cannot_list_or_revoke_my_sessions() {
    let h = harness().await;
    make_account(&h, "a@example.com").await;
    make_account(&h, "b@example.com").await;
    let a = login(&h.app, "a@example.com").await;
    let b = login(&h.app, "b@example.com").await;
    let (_, list) = a.req("GET", "/account/sessions", Value::Null).await;
    let a_id = list["sessions"][0]["id"].as_u64().unwrap();
    let (_, mine) = b.req("GET", "/account/sessions", Value::Null).await;
    assert_eq!(mine["sessions"].as_array().unwrap().len(), 1);
    assert_ne!(mine["sessions"][0]["id"].as_u64().unwrap(), a_id);
    let (s, _) = b
        .req("DELETE", &format!("/account/sessions/{a_id}"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(a.req("GET", "/me", Value::Null).await.0, StatusCode::OK);
}

#[tokio::test]
async fn revoking_needs_the_csrf_header() {
    let h = harness().await;
    make_account(&h, "me@example.com").await;
    let a = login(&h.app, "me@example.com").await;
    let b = login(&h.app, "me@example.com").await;
    let (_, list) = a.req("GET", "/account/sessions", Value::Null).await;
    let other = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["current"] == false)
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let r = a
        .raw(
            "DELETE",
            &format!("/account/sessions/{other}"),
            Value::Null,
            false,
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = a
        .raw("POST", "/account/sessions/revoke-others", json!({}), false)
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(b.req("GET", "/me", Value::Null).await.0, StatusCode::OK);
}

#[tokio::test]
async fn revoking_your_own_session_signs_you_out_cleanly() {
    let h = harness().await;
    make_account(&h, "me@example.com").await;
    let a = login(&h.app, "me@example.com").await;
    let (_, list) = a.req("GET", "/account/sessions", Value::Null).await;
    let own = list["sessions"][0]["id"].as_u64().unwrap();
    let r = a
        .raw(
            "DELETE",
            &format!("/account/sessions/{own}"),
            Value::Null,
            false,
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(a.req("GET", "/me", Value::Null).await.0, StatusCode::OK);
    let (s, _) = a
        .req("DELETE", &format!("/account/sessions/{own}"), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        a.req("GET", "/me", Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(session_count(&h).await, 0);
}

#[tokio::test]
async fn listing_never_contains_tokens_or_csrf() {
    let h = harness().await;
    make_account(&h, "me@example.com").await;
    let a = login(&h.app, "me@example.com").await;
    let b = login(&h.app, "me@example.com").await;
    let r = a.raw("GET", "/account/sessions", Value::Null, true).await;
    for secret in [&a.cookie, &a.csrf, &b.cookie, &b.csrf] {
        assert!(!r.text.contains(secret.as_str()));
        assert!(
            !r.text
                .contains(&payment_gateway::crypto::hash_api_key(secret))
        );
    }
    assert!(!r.text.contains("token"));
    assert!(!r.text.contains("csrf"));
}

#[tokio::test]
async fn enabling_two_factor_kills_other_sessions_and_keeps_this_one() {
    let h = harness().await;
    let id = make_account(&h, "me@example.com").await;
    let a = login(&h.app, "me@example.com").await;
    let b = login(&h.app, "me@example.com").await;
    let (s, _) = a.req("POST", "/2fa/setup", json!({})).await;
    assert_eq!(s, StatusCode::OK);
    let secret = twofactor::pending_secret(&h.pool, &h.service.sealer, id)
        .await
        .unwrap()
        .unwrap();
    let code = totp::code_for_step(
        &secret,
        totp::step_at(chrono::Utc::now().timestamp() as u64),
    );
    let (s, act) = a.req("POST", "/2fa/activate", json!({"code": code})).await;
    assert_eq!(s, StatusCode::OK, "{act}");
    assert_eq!(
        b.req("GET", "/me", Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(a.req("GET", "/me", Value::Null).await.0, StatusCode::OK);
}

#[tokio::test]
async fn disabling_and_regenerating_recovery_codes_kill_other_sessions() {
    let h = harness().await;
    let id = make_account(&h, "me@example.com").await;
    let a = login(&h.app, "me@example.com").await;
    a.req("POST", "/2fa/setup", json!({})).await;
    let secret = twofactor::pending_secret(&h.pool, &h.service.sealer, id)
        .await
        .unwrap()
        .unwrap();
    let step = totp::step_at(chrono::Utc::now().timestamp() as u64);
    let (s, _) = a
        .req(
            "POST",
            "/2fa/activate",
            json!({"code": totp::code_for_step(&secret, step - 1)}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);

    let second = extra_session(&h, id).await;
    let (s, r) = a
        .req(
            "POST",
            "/2fa/recovery-codes",
            json!({"password": PW, "code": totp::code_for_step(&secret, step)}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(
        second.req("GET", "/me", Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );

    let third = extra_session(&h, id).await;
    let (s, r) = a
        .req(
            "POST",
            "/2fa/disable",
            json!({"password": PW, "code": totp::code_for_step(&secret, step + 1)}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(
        third.req("GET", "/me", Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(a.req("GET", "/me", Value::Null).await.0, StatusCode::OK);
}

async fn extra_session(h: &Harness, id: u64) -> Client {
    let (token, csrf) =
        accounts::create_session(&h.pool, id, &payment_gateway::audit::Origin::default())
            .await
            .unwrap();
    Client {
        app: h.app.clone(),
        cookie: token,
        csrf,
    }
}

#[tokio::test]
async fn idle_sessions_are_rejected_and_deleted() {
    let h = harness().await;
    make_account(&h, "me@example.com").await;
    let a = login(&h.app, "me@example.com").await;
    sqlx::query("update account_session set last_seen = ?")
        .bind(chrono::Utc::now() - chrono::Duration::hours(71))
        .execute(&h.pool)
        .await
        .unwrap();
    assert_eq!(a.req("GET", "/me", Value::Null).await.0, StatusCode::OK);
    sqlx::query("update account_session set last_seen = ?")
        .bind(chrono::Utc::now() - chrono::Duration::hours(73))
        .execute(&h.pool)
        .await
        .unwrap();
    assert_eq!(
        a.req("GET", "/me", Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(session_count(&h).await, 0);
}

#[tokio::test]
async fn idle_timeout_of_zero_disables_the_check() {
    let h = harness().await;
    make_account(&h, "me@example.com").await;
    let mut state = api::AppState::new(h.service.clone(), ADMIN.into(), true, None);
    state.session_idle_hours = 0;
    let app = api::router(state);
    let a = login(&app, "me@example.com").await;
    sqlx::query("update account_session set last_seen = ?")
        .bind(chrono::Utc::now() - chrono::Duration::days(10))
        .execute(&h.pool)
        .await
        .unwrap();
    assert_eq!(a.req("GET", "/me", Value::Null).await.0, StatusCode::OK);
}

#[tokio::test]
async fn last_seen_moves_at_most_once_a_minute() {
    let h = harness().await;
    make_account(&h, "me@example.com").await;
    let a = login(&h.app, "me@example.com").await;
    let read = || async {
        sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(
            "select last_seen from account_session",
        )
        .fetch_one(&h.pool)
        .await
        .unwrap()
    };
    let recent = chrono::Utc::now() - chrono::Duration::seconds(20);
    sqlx::query("update account_session set last_seen = ?")
        .bind(recent)
        .execute(&h.pool)
        .await
        .unwrap();
    let before = read().await;
    a.req("GET", "/me", Value::Null).await;
    assert_eq!(read().await, before);
    sqlx::query("update account_session set last_seen = ?")
        .bind(chrono::Utc::now() - chrono::Duration::seconds(120))
        .execute(&h.pool)
        .await
        .unwrap();
    let stale = read().await;
    a.req("GET", "/me", Value::Null).await;
    assert!(read().await > stale + chrono::Duration::seconds(60));
}

#[tokio::test]
async fn the_eleventh_login_removes_the_oldest_session() {
    let h = harness().await;
    make_account(&h, "me@example.com").await;
    let mut clients = vec![];
    for _ in 0..11 {
        clients.push(login(&h.app, "me@example.com").await);
    }
    assert_eq!(session_count(&h).await, 10);
    assert_eq!(
        clients[0].req("GET", "/me", Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        clients[10].req("GET", "/me", Value::Null).await.0,
        StatusCode::OK
    );
    assert_eq!(
        clients[1].req("GET", "/me", Value::Null).await.0,
        StatusCode::OK
    );
}
