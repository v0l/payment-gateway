mod common;
use axum::http::StatusCode;
use common::console::*;
use common::*;
use payment_gateway::db;
use payment_gateway::service::webhook_signature;
use serde_json::{Value, json};

struct Setup {
    h: Harness,
    c: Client,
    pid: u64,
    eid: u64,
    secret: String,
    recv: Receiver,
}

async fn setup() -> Setup {
    let h = harness().await;
    let c = signed_in(&h, "a@example.com", false).await;
    let p = project(&c, "shop").await;
    db::set_tenant_trusted(&h.pool, p.id, true).await.unwrap();
    let recv = Receiver::start().await;
    let (s, e) = c
        .req(
            "POST",
            &format!("/projects/{}/webhook-endpoints", p.id),
            json!({"url": recv.url}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{e}");
    Setup {
        h,
        c,
        pid: p.id,
        eid: e["id"].as_u64().unwrap(),
        secret: e["secret"].as_str().unwrap().to_string(),
        recv,
    }
}

impl Setup {
    async fn rotate(&self, body: Value) -> (StatusCode, Value) {
        self.c
            .req(
                "POST",
                &format!(
                    "/projects/{}/webhook-endpoints/{}/rotate-secret",
                    self.pid, self.eid
                ),
                body,
            )
            .await
    }

    async fn rotate_ok(&self, body: Value) -> String {
        let (s, r) = self.rotate(body).await;
        assert_eq!(s, StatusCode::OK, "{r}");
        r["secret"].as_str().unwrap().to_string()
    }

    async fn signature_header(&self) -> (i64, String, Vec<String>) {
        let before = self.recv.got.lock().unwrap().len();
        let (s, r) = self
            .c
            .req(
                "POST",
                &format!("/projects/{}/webhook-endpoints/{}/test", self.pid, self.eid),
                json!({}),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(r["ok"], true, "{r}");
        let got = self.recv.got.lock().unwrap().clone();
        assert_eq!(got.len(), before + 1);
        let (headers, body) = got.last().unwrap().clone();
        let header = headers["x-gateway-signature"].to_str().unwrap().to_string();
        let mut parts = header.split(',');
        let ts: i64 = parts
            .next()
            .unwrap()
            .strip_prefix("t=")
            .unwrap()
            .parse()
            .unwrap();
        let sigs = parts
            .map(|p| p.strip_prefix("v1=").unwrap().to_string())
            .collect();
        (ts, body, sigs)
    }

    async fn expire_previous(&self) {
        sqlx::query("update webhook_endpoint set previous_secret_expires = now() - interval 1 minute where id = ?")
            .bind(self.eid)
            .execute(&self.h.pool)
            .await
            .unwrap();
    }
}

fn signs(secret: &str, ts: i64, body: &str, sigs: &[String]) -> bool {
    sigs.contains(&webhook_signature(secret, ts, body))
}

#[tokio::test]
async fn both_secrets_sign_during_the_window_and_only_the_new_one_after() {
    let t = setup().await;
    let new = t.rotate_ok(json!({})).await;
    let (ts, body, sigs) = t.signature_header().await;
    assert_eq!(sigs.len(), 2);
    assert!(signs(&new, ts, &body, &sigs));
    assert!(signs(&t.secret, ts, &body, &sigs));

    t.expire_previous().await;
    let (ts, body, sigs) = t.signature_header().await;
    assert_eq!(sigs.len(), 1);
    assert!(signs(&new, ts, &body, &sigs));
    assert!(!signs(&t.secret, ts, &body, &sigs));
}

#[tokio::test]
async fn delivery_sweep_clears_an_expired_previous_secret() {
    let t = setup().await;
    t.rotate_ok(json!({})).await;
    t.expire_previous().await;
    t.h.service.deliver_due().await.unwrap();
    let left: Option<Vec<u8>> =
        sqlx::query_scalar("select previous_secret from webhook_endpoint where id = ?")
            .bind(t.eid)
            .fetch_one(&t.h.pool)
            .await
            .unwrap();
    assert!(left.is_none());
}

#[tokio::test]
async fn rotating_twice_inside_the_window_drops_the_oldest_secret() {
    let t = setup().await;
    let second = t.rotate_ok(json!({"overlap_minutes": 30})).await;
    let third = t.rotate_ok(json!({"overlap_minutes": 30})).await;
    let (ts, body, sigs) = t.signature_header().await;
    assert_eq!(sigs.len(), 2);
    assert!(signs(&third, ts, &body, &sigs));
    assert!(signs(&second, ts, &body, &sigs));
    assert!(!signs(&t.secret, ts, &body, &sigs));
}

#[tokio::test]
async fn zero_overlap_replaces_the_secret_at_once() {
    let t = setup().await;
    let new = t.rotate_ok(json!({"overlap_minutes": 0})).await;
    let (ts, body, sigs) = t.signature_header().await;
    assert_eq!(sigs.len(), 1);
    assert!(signs(&new, ts, &body, &sigs));
    let stored: Option<Vec<u8>> =
        sqlx::query_scalar("select previous_secret from webhook_endpoint where id = ?")
            .bind(t.eid)
            .fetch_one(&t.h.pool)
            .await
            .unwrap();
    assert!(stored.is_none());
}

#[tokio::test]
async fn zero_overlap_after_an_overlap_drops_the_previous_secret() {
    let t = setup().await;
    t.rotate_ok(json!({})).await;
    let newest = t.rotate_ok(json!({"overlap_minutes": 0})).await;
    let (ts, body, sigs) = t.signature_header().await;
    assert_eq!(sigs.len(), 1);
    assert!(signs(&newest, ts, &body, &sigs));
}

#[tokio::test]
async fn overlap_outside_the_allowed_range_is_a_bad_request() {
    let t = setup().await;
    for bad in [1441, -1] {
        let (s, r) = t.rotate(json!({"overlap_minutes": bad})).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{r}");
    }
    let (s, _) = t.rotate(json!({"overlap_minutes": 1440})).await;
    assert_eq!(s, StatusCode::OK);
    let (ts, body, sigs) = t.signature_header().await;
    assert_eq!(sigs.len(), 2);
    assert!(!sigs.is_empty() && ts > 0 && !body.is_empty());
}

#[tokio::test]
async fn project_secret_rotation_keeps_the_default_endpoint_overlapping() {
    let h = harness().await;
    let c = signed_in(&h, "a@example.com", false).await;
    let p = project(&c, "shop").await;
    db::set_tenant_trusted(&h.pool, p.id, true).await.unwrap();
    let recv = Receiver::start().await;
    db::set_default_endpoint_url(&h.pool, p.id, Some(&recv.url))
        .await
        .unwrap();
    let (s, r) = c
        .req(
            "POST",
            &format!("/projects/{}/rotate-webhook-secret", p.id),
            json!({"overlap_minutes": 5}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let new = r["webhook_secret"].as_str().unwrap();
    let eid: u64 = sqlx::query_scalar("select id from webhook_endpoint where tenant_id = ?")
        .bind(p.id)
        .fetch_one(&h.pool)
        .await
        .unwrap();
    let (s, r) = c
        .req(
            "POST",
            &format!("/projects/{}/webhook-endpoints/{eid}/test", p.id),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(r["ok"], true, "{r}");
    let (headers, body) = recv.got.lock().unwrap()[0].clone();
    let header = headers["x-gateway-signature"].to_str().unwrap();
    let (ts, _) = header.split_once(',').unwrap();
    let ts: i64 = ts.strip_prefix("t=").unwrap().parse().unwrap();
    assert!(header.contains(&webhook_signature(new, ts, &body)));
    assert!(header.contains(&webhook_signature(&p.secret, ts, &body)));
}

#[tokio::test]
async fn neither_secret_is_exposed_by_endpoints_audit_or_the_database() {
    let t = setup().await;
    let new = t.rotate_ok(json!({"overlap_minutes": 15})).await;
    let (_, list) =
        t.c.req(
            "GET",
            &format!("/projects/{}/webhook-endpoints", t.pid),
            Value::Null,
        )
        .await;
    for marker in [&t.secret, &new] {
        assert!(!list.to_string().contains(marker.as_str()));
    }
    assert!(!list.to_string().contains("previous_secret"));
    let details: Vec<(Option<String>,)> = sqlx::query_as(
        "select details from audit_event where action = 'webhook_endpoint.secret_rotated'",
    )
    .fetch_all(&t.h.pool)
    .await
    .unwrap();
    assert!(!details.is_empty());
    for (d,) in details {
        let d = d.unwrap_or_default();
        assert!(d.contains("\"overlap_minutes\":15"), "{d}");
        for marker in [&t.secret, &new] {
            assert!(!d.contains(marker.as_str()));
        }
    }
    let (secret, previous): (Vec<u8>, Option<Vec<u8>>) =
        sqlx::query_as("select secret, previous_secret from webhook_endpoint where id = ?")
            .bind(t.eid)
            .fetch_one(&t.h.pool)
            .await
            .unwrap();
    let previous = previous.unwrap();
    assert!(!String::from_utf8_lossy(&previous).contains(&t.secret));
    assert_ne!(previous, secret);
    assert_eq!(
        t.h.service.sealer.open(&previous).unwrap(),
        t.secret.as_bytes()
    );
}

#[tokio::test]
async fn another_tenant_cannot_rotate_the_endpoint_or_force_an_overlap() {
    let t = setup().await;
    let b = signed_in(&t.h, "b@example.com", false).await;
    let other = project(&b, "other").await;
    let (s, _) = b
        .req(
            "POST",
            &format!(
                "/projects/{}/webhook-endpoints/{}/rotate-secret",
                t.pid, t.eid
            ),
            json!({"overlap_minutes": 10}),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = b
        .req(
            "POST",
            &format!(
                "/projects/{}/webhook-endpoints/{}/rotate-secret",
                other.id, t.eid
            ),
            json!({}),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, _, sigs) = t.signature_header().await;
    assert_eq!(sigs.len(), 1);
}
