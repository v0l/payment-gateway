mod common;
use axum::Router;
use axum::http::StatusCode;
use common::*;
use payment_gateway::{accounts, api};
use serde_json::{Value, json};

const PW: &str = "correct horse battery";

fn app_with(h: &Harness, version: Option<&str>) -> Router {
    let mut state = api::AppState::new(h.service.clone(), ADMIN.into(), true, None);
    state.terms_version = version.map(str::to_string);
    api::router(state)
}

async fn invite_token(h: &Harness, email: &str, operator: bool) -> String {
    let (_, inv) = call(
        &h.app,
        "POST",
        "/admin/invites",
        Some(ADMIN),
        json!({"email": email, "operator": operator}),
    )
    .await;
    inv["invite_url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string()
}

async fn signup(app: &Router, token: &str, extra: Value) -> Reply {
    let mut body = json!({"token": token, "password": PW});
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    send(
        app,
        "POST",
        "/console/api/signup",
        None,
        &[
            ("x-forwarded-for", "203.0.113.9"),
            ("user-agent", "terms-test/1"),
        ],
        body,
    )
    .await
}

struct Cookie {
    cookie: String,
    csrf: String,
}

impl Cookie {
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
                ("x-forwarded-for", "198.51.100.4"),
                ("user-agent", "terms-test/2"),
            ],
            body,
        )
        .await
    }
}

async fn login(app: &Router, email: &str) -> Reply {
    send(
        app,
        "POST",
        "/console/api/login",
        None,
        &[],
        json!({"email": email, "password": PW}),
    )
    .await
}

async fn signed_up(h: &Harness, app: &Router, email: &str) -> (u64, Cookie) {
    let token = invite_token(h, email, false).await;
    let r = signup(app, &token, json!({"accept_terms": true})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    (r.json["id"].as_u64().unwrap(), Cookie::of(&r))
}

#[tokio::test]
async fn signup_without_accept_terms_is_refused_when_a_version_is_set() {
    let h = harness().await;
    let app = app_with(&h, Some("2027-01"));
    let token = invite_token(&h, "new@example.com", false).await;
    let info = send(
        &app,
        "GET",
        &format!("/console/api/invite/{token}"),
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(info.json["terms_version"], "2027-01");
    for extra in [json!({}), json!({"accept_terms": false})] {
        let r = signup(&app, &token, extra).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
        assert_eq!(r.json["error_detail"]["field"], "accept_terms");
    }
    assert!(
        accounts::account_by_email(&h.pool, "new@example.com")
            .await
            .unwrap()
            .is_none()
    );
    let r = signup(&app, &token, json!({"accept_terms": true})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text,);
}

#[tokio::test]
async fn signup_is_unchanged_when_no_version_is_set() {
    let h = harness().await;
    let app = app_with(&h, None);
    let token = invite_token(&h, "new@example.com", false).await;
    let r = signup(&app, &token, json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["terms_required"], false);
    let id = r.json["id"].as_u64().unwrap();
    assert!(
        payment_gateway::terms::latest_version(&h.pool, id)
            .await
            .unwrap()
            .is_none()
    );
    let c = Cookie::of(&r);
    let r = c.req(&app, "POST", "/terms/accept", json!({})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn accepted_row_has_version_time_ip_and_agent() {
    let h = harness().await;
    let app = app_with(&h, Some("2027-01"));
    let (id, _) = signed_up(&h, &app, "a@example.com").await;
    let row: (
        String,
        chrono::DateTime<chrono::Utc>,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "select version, accepted_at, ip, user_agent from terms_acceptance where account_id = ?",
    )
    .bind(id)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(row.0, "2027-01");
    assert!((chrono::Utc::now() - row.1).num_seconds().abs() < 60);
    assert_eq!(row.2.as_deref(), Some("203.0.113.9"));
    assert_eq!(row.3.as_deref(), Some("terms-test/1"));
    let audited: i64 = sqlx::query_scalar(
        "select count(*) from audit_event where action = 'terms.accepted' and actor_id = ?",
    )
    .bind(id.to_string())
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(audited, 1);
}

#[tokio::test]
async fn changing_the_version_forces_terms_required_until_accepted() {
    let h = harness().await;
    let v1 = app_with(&h, Some("v1"));
    signed_up(&h, &v1, "a@example.com").await;
    let r = login(&v1, "a@example.com").await;
    assert_eq!(r.json["terms_required"], false);

    let v2 = app_with(&h, Some("v2"));
    let r = login(&v2, "a@example.com").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["terms_required"], true);
    assert_eq!(r.json["terms_version"], "v2");
    let c = Cookie::of(&r);
    let r = c.req(&v2, "POST", "/terms/accept", json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    let r = login(&v2, "a@example.com").await;
    assert_eq!(r.json["terms_required"], false);
    let rows: i64 = sqlx::query_scalar("select count(*) from terms_acceptance")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(rows, 2, "history is kept");
    let me = c.req(&v2, "GET", "/me", Value::Null).await;
    assert_eq!(me.json["terms_required"], false);
}

#[tokio::test]
async fn a_session_without_acceptance_cannot_call_project_endpoints() {
    let h = harness().await;
    let v1 = app_with(&h, Some("v1"));
    let (_, old) = signed_up(&h, &v1, "a@example.com").await;
    let created = old
        .req(&v1, "POST", "/projects", json!({"name": "shop"}))
        .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.text);
    let pid = created.json["id"].as_u64().unwrap();

    let v2 = app_with(&h, Some("v2"));
    for (m, path, body) in [
        ("GET", "/projects".to_string(), Value::Null),
        ("GET", format!("/projects/{pid}"), Value::Null),
        ("POST", "/projects".to_string(), json!({"name": "two"})),
        ("GET", format!("/projects/{pid}/payments"), Value::Null),
    ] {
        let r = old.req(&v2, m, &path, body).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(r.json["code"], "terms_required", "{path}");
    }
    assert_eq!(
        old.req(&v2, "GET", "/me", Value::Null).await.status,
        StatusCode::OK
    );
    assert_eq!(
        old.req(&v2, "POST", "/terms/accept", json!({}))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        old.req(&v2, "GET", &format!("/projects/{pid}"), Value::Null)
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn one_account_cannot_accept_for_another() {
    let h = harness().await;
    let v1 = app_with(&h, Some("v1"));
    let (a, _) = signed_up(&h, &v1, "a@example.com").await;
    let (b, b_session) = signed_up(&h, &v1, "b@example.com").await;
    let v2 = app_with(&h, Some("v2"));
    let r = b_session
        .req(&v2, "POST", "/terms/accept", json!({"account_id": a}))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        payment_gateway::terms::latest_version(&h.pool, b)
            .await
            .unwrap()
            .as_deref(),
        Some("v2")
    );
    assert_eq!(
        payment_gateway::terms::latest_version(&h.pool, a)
            .await
            .unwrap()
            .as_deref(),
        Some("v1")
    );
}

#[tokio::test]
async fn an_existing_account_gets_terms_required_when_a_version_is_first_set() {
    let h = harness().await;
    let off = app_with(&h, None);
    let token = invite_token(&h, "old@example.com", false).await;
    let r = signup(&off, &token, json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let on = app_with(&h, Some("v1"));
    let r = login(&on, "old@example.com").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["terms_required"], true);
    let c = Cookie::of(&r);
    let blocked = c.req(&on, "GET", "/projects", Value::Null).await;
    assert_eq!(blocked.status, StatusCode::FORBIDDEN);
    let ok = c.req(&on, "POST", "/terms/accept", json!({})).await;
    assert_eq!(ok.status, StatusCode::OK);
    let again = login(&on, "old@example.com").await;
    assert_eq!(again.json["terms_required"], false);
}

#[tokio::test]
async fn an_account_that_accepted_the_same_version_is_not_asked_again() {
    let h = harness().await;
    let app = app_with(&h, Some("v1"));
    let (_, session) = signed_up(&h, &app, "a@example.com").await;
    let restarted = app_with(&h, Some("v1"));
    let r = login(&restarted, "a@example.com").await;
    assert_eq!(r.json["terms_required"], false);
    let c = Cookie::of(&r);
    assert_eq!(
        c.req(&restarted, "GET", "/projects", Value::Null)
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        session
            .req(&restarted, "GET", "/projects", Value::Null)
            .await
            .status,
        StatusCode::OK
    );
    let rows: i64 = sqlx::query_scalar("select count(*) from terms_acceptance")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn the_operator_accounts_page_shows_the_accepted_version() {
    let h = harness().await;
    let app = app_with(&h, Some("v1"));
    let token = invite_token(&h, "op@example.com", true).await;
    let r = signup(&app, &token, json!({"accept_terms": true})).await;
    let op = Cookie::of(&r);
    signed_up(&h, &app, "a@example.com").await;
    accounts::insert_account(
        &h.pool,
        "old@example.com",
        &accounts::hash_password(PW).unwrap(),
        false,
    )
    .await
    .unwrap();
    let r = op.req(&app, "GET", "/admin/accounts", Value::Null).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let version_of = |email: &str| {
        r.json
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["email"] == email)
            .unwrap()["terms_version"]
            .clone()
    };
    assert_eq!(version_of("a@example.com"), "v1");
    assert_eq!(version_of("old@example.com"), Value::Null);
}
