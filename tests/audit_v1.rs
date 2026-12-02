mod common;
use axum::http::StatusCode;
use bitcoin::hashes::{Hash, sha256};
use common::*;
use lightning_invoice::{Currency, InvoiceBuilder, PaymentSecret};
use payment_gateway::accounts;
use payment_gateway::audit::{self, AuditEvent, Filter};
use payment_gateway::crypto::hash_api_key;
use payment_gateway::db;
use payment_gateway::ledger::{AccountKind, AccountRef, Entry, Posting, TxKind, post};
use payment_gateway::payouts::PayoutPolicy;
use serde_json::{Value, json};

const PASSWORD: &str = "correct horse battery";

struct Console {
    app: axum::Router,
    cookie: String,
    csrf: String,
}

impl Console {
    async fn req(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let cookie = format!("pgw_session={}", self.cookie);
        let r = send(
            &self.app,
            method,
            &format!("/console/api{path}"),
            None,
            &[("cookie", cookie.as_str()), ("x-csrf-token", &self.csrf)],
            body,
        )
        .await;
        (r.status, r.json)
    }
}

struct Project {
    id: u64,
    key: String,
    key_id: u64,
    provider: u64,
    console: Console,
}

async fn console_for(h: &Harness, email: &str) -> Console {
    let hash = accounts::hash_password(PASSWORD).unwrap();
    accounts::insert_account(&h.pool, email, &hash, false)
        .await
        .unwrap();
    let r = send(
        &h.app,
        "POST",
        "/console/api/login",
        None,
        &[],
        json!({"email": email, "password": PASSWORD}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let cookie = r.headers["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches("pgw_session=")
        .to_string();
    Console {
        app: h.app.clone(),
        cookie,
        csrf: r.json["csrf"].as_str().unwrap().to_string(),
    }
}

async fn project(h: &Harness, email: &str, method: &str) -> Project {
    let console = console_for(h, email).await;
    let (s, p) = console
        .req("POST", "/projects", json!({"name": unique("proj")}))
        .await;
    assert_eq!(s, StatusCode::OK, "{p}");
    let id = p["id"].as_u64().unwrap();
    let key = p["api_key"].as_str().unwrap().to_string();
    db::set_tenant_trusted(&h.pool, id, true).await.unwrap();
    let (s, prov) = console
        .req(
            "POST",
            &format!("/projects/{id}/providers"),
            json!({"method": method, "provider_type": "mock", "name": "m", "config": {}}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{prov}");
    let key_id = db::api_key_by_hash(&h.pool, &hash_api_key(&key))
        .await
        .unwrap()
        .unwrap()
        .id;
    Project {
        id,
        key,
        key_id,
        provider: prov["id"].as_u64().unwrap(),
        console,
    }
}

async fn events(h: &Harness, action: &str) -> Vec<AuditEvent> {
    audit::list(
        &h.pool,
        &Filter {
            action: Some(action.into()),
            limit: Some(200),
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

async fn one(h: &Harness, action: &str) -> AuditEvent {
    let mut found = events(h, action).await;
    assert_eq!(found.len(), 1, "{action}: {found:?}");
    found.remove(0)
}

fn assert_key_actor(e: &AuditEvent, p: &Project) {
    assert_eq!(e.actor_kind, "api_key", "{e:?}");
    assert_eq!(e.actor_id.as_deref(), Some(p.key_id.to_string().as_str()));
    assert_eq!(e.tenant_id, Some(p.id));
}

async fn paid_payment(h: &Harness, p: &Project, reference: &str) -> String {
    let (s, created) = call(
        &h.app,
        "POST",
        "/v1/payments",
        Some(&p.key),
        eur(reference, 2500),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_string();
    let (s, with_attempt) = call(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/attempts"),
        Some(&p.key),
        json!({"method": "lightning"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{with_attempt}");
    let hash = with_attempt["attempts"][0]["details"]["payment_hash"]
        .as_str()
        .unwrap()
        .to_string();
    use payment_gateway::providers::{EventSink, ProviderEvent};
    payment_gateway::service::ProviderSink {
        service: h.service.clone(),
        provider_id: p.provider,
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

fn bolt11(amount_msat: u64) -> String {
    let secret: [u8; 32] = rand::random();
    let key = bitcoin::secp256k1::SecretKey::from_slice(&[0xcd; 32]).unwrap();
    InvoiceBuilder::new(Currency::Regtest)
        .description("t".into())
        .payment_hash(sha256::Hash::from_slice(&secret).unwrap())
        .payment_secret(PaymentSecret(secret))
        .current_timestamp()
        .min_final_cltv_expiry_delta(144)
        .amount_milli_satoshis(amount_msat)
        .build_signed(|m| bitcoin::secp256k1::Secp256k1::new().sign_ecdsa_recoverable(m, &key))
        .unwrap()
        .to_string()
}

async fn fund(h: &Harness, tenant: u64, msat: i64) {
    let mut tx = h.pool.begin().await.unwrap();
    post(
        &mut tx,
        &Posting::new(
            TxKind::Adjustment,
            vec![
                Entry::new(
                    AccountRef::platform(AccountKind::PlatformWallet, "BTC"),
                    -msat,
                ),
                Entry::new(
                    AccountRef::tenant(tenant, AccountKind::TenantBalance, "BTC"),
                    msat,
                ),
            ],
        ),
        "fund",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn refund_with_a_key_is_recorded_with_the_key_as_actor() {
    let h = harness().await;
    let p = project(&h, "a@example.com", "lightning").await;
    let id = paid_payment(&h, &p, "r1").await;
    let (s, r) = call(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(&p.key),
        json!({"amount": 1000, "destination": "lnbc1x"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let requested = one(&h, "refund.requested").await;
    assert_key_actor(&requested, &p);
    assert_eq!(requested.target_kind.as_deref(), Some("payment"));
    assert_eq!(requested.target_id.as_deref(), Some(id.as_str()));
    assert_eq!(requested.details["amount"], 1000);
    let result = one(&h, "refund.result").await;
    assert_key_actor(&result, &p);
    assert_eq!(result.details["status"], "completed");
}

#[tokio::test]
async fn rejected_refund_with_a_key_is_recorded_as_rejected() {
    let h = harness().await;
    let p = project(&h, "a@example.com", "lightning").await;
    let id = paid_payment(&h, &p, "r2").await;
    let (s, _) = call(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(&p.key),
        json!({"amount": 99999999, "destination": "lnbc1x"}),
    )
    .await;
    assert_ne!(s, StatusCode::OK);
    assert_eq!(one(&h, "refund.result").await.details["status"], "rejected");
}

#[tokio::test]
async fn cancel_with_a_key_is_recorded() {
    let h = harness().await;
    let p = project(&h, "a@example.com", "lightning").await;
    let (_, created) = call(
        &h.app,
        "POST",
        "/v1/payments",
        Some(&p.key),
        eur("c1", 2500),
    )
    .await;
    let id = created["id"].as_str().unwrap();
    let (s, _) = call(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/cancel"),
        Some(&p.key),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let e = one(&h, "payment.cancelled").await;
    assert_key_actor(&e, &p);
    assert_eq!(e.target_id.as_deref(), Some(id));
}

#[tokio::test]
async fn replayed_idempotent_create_writes_one_event() {
    let h = harness().await;
    let p = project(&h, "a@example.com", "lightning").await;
    let headers = [("idempotency-key", "same")];
    for expected in [StatusCode::CREATED, StatusCode::OK] {
        let r = send(
            &h.app,
            "POST",
            "/v1/payments",
            Some(&p.key),
            &headers,
            eur("idem", 2500),
        )
        .await;
        assert_eq!(r.status, expected, "{}", r.text);
    }
    let e = one(&h, "payment.created").await;
    assert_key_actor(&e, &p);
}

#[tokio::test]
async fn withdrawal_create_is_recorded_once_without_the_destination() {
    let h = harness().await;
    h.service.payouts.set_policy(PayoutPolicy {
        network: bitcoin::Network::Regtest,
        ..PayoutPolicy::default()
    });
    let p = project(&h, "a@example.com", "lightning").await;
    fund(&h, p.id, 50_000_000).await;
    let invoice = bolt11(5_000_000);
    let headers = [("idempotency-key", "w1")];
    let body = json!({"amount": 5_000_000, "currency": "BTC", "destination": invoice});
    let first = send(
        &h.app,
        "POST",
        "/v1/withdrawals",
        Some(&p.key),
        &headers,
        body.clone(),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.text);
    let again = send(
        &h.app,
        "POST",
        "/v1/withdrawals",
        Some(&p.key),
        &headers,
        body,
    )
    .await;
    assert_eq!(again.status, StatusCode::OK);
    let e = one(&h, "withdrawal.requested").await;
    assert_key_actor(&e, &p);
    assert_eq!(e.target_kind.as_deref(), Some("withdrawal"));
    assert_eq!(
        e.target_id.as_deref(),
        Some(first.json["id"].as_u64().unwrap().to_string().as_str())
    );
    assert!(!serde_json::to_string(&e).unwrap().contains(&invoice));
}

#[tokio::test]
async fn plans_subscriptions_and_saved_methods_are_recorded() {
    let h = harness().await;
    let p = project(&h, "a@example.com", "stripe").await;
    let (s, plan) = call(
        &h.app,
        "POST",
        "/v1/plans",
        Some(&p.key),
        json!({"name": "Pro", "amount": 500, "currency": "EUR", "interval": "month"}),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{plan}");
    let plan_id = plan["id"].as_u64().unwrap();
    let created = one(&h, "plan.created").await;
    assert_key_actor(&created, &p);
    assert_eq!(
        created.target_id.as_deref(),
        Some(plan_id.to_string().as_str())
    );

    let (s, sub) = call(
        &h.app,
        "POST",
        "/v1/subscriptions",
        Some(&p.key),
        json!({"customer_ref": "cust-1", "plan_id": plan_id}),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{sub}");
    let sub_id = sub["id"].as_u64().unwrap();
    assert_key_actor(&one(&h, "subscription.created").await, &p);

    let (s, r) = call(
        &h.app,
        "POST",
        &format!("/v1/subscriptions/{sub_id}/cancel"),
        Some(&p.key),
        json!({"at_period_end": false}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let cancelled = one(&h, "subscription.cancelled").await;
    assert_key_actor(&cancelled, &p);
    assert_eq!(
        cancelled.target_id.as_deref(),
        Some(sub_id.to_string().as_str())
    );

    let (s, _) = call(
        &h.app,
        "POST",
        &format!("/v1/plans/{plan_id}/archive"),
        Some(&p.key),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_key_actor(&one(&h, "plan.archived").await, &p);

    let (s, saved) = call(
        &h.app,
        "POST",
        "/v1/saved-methods",
        Some(&p.key),
        json!({
            "customer_ref": "cust-1",
            "provider_id": p.provider,
            "external_customer_id": "cus_EXTERNAL_9",
            "external_id": "pm_EXTERNAL_9",
            "brand": "visa",
            "last4": "4242",
            "exp_month": 12,
            "exp_year": 2030
        }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{saved}");
    let saved_id = saved["id"].as_u64().unwrap();
    let imported = one(&h, "saved_method.imported").await;
    assert_key_actor(&imported, &p);
    assert_eq!(
        imported.target_id.as_deref(),
        Some(saved_id.to_string().as_str())
    );

    let (s, _) = call(
        &h.app,
        "DELETE",
        &format!("/v1/saved-methods/{saved_id}"),
        Some(&p.key),
        Value::Null,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let deleted = one(&h, "saved_method.deleted").await;
    assert_key_actor(&deleted, &p);
}

#[tokio::test]
async fn failed_and_read_only_calls_write_nothing() {
    let h = harness().await;
    let p = project(&h, "a@example.com", "lightning").await;
    let (s, _) = call(
        &h.app,
        "POST",
        "/v1/payments/ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff/cancel",
        Some(&p.key),
        json!({}),
    )
    .await;
    assert_ne!(s, StatusCode::OK);
    call(&h.app, "GET", "/v1/payments", Some(&p.key), Value::Null).await;
    call(&h.app, "GET", "/v1/plans", Some(&p.key), Value::Null).await;
    assert!(events(&h, "payment.cancelled").await.is_empty());
    let api: Vec<_> = audit::list(
        &h.pool,
        &Filter {
            actor_kind: Some("api_key".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(api.is_empty(), "{api:?}");
}

#[tokio::test]
async fn tenant_b_cannot_read_tenant_a_key_events() {
    let h = harness().await;
    let a = project(&h, "a@example.com", "lightning").await;
    let b = project(&h, "b@example.com", "lightning").await;
    let (_, created) = call(
        &h.app,
        "POST",
        "/v1/payments",
        Some(&a.key),
        eur("a1", 2500),
    )
    .await;
    let id = created["id"].as_str().unwrap();
    call(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/cancel"),
        Some(&a.key),
        json!({}),
    )
    .await;

    let (s, mine) = a
        .console
        .req("GET", &format!("/projects/{}/activity", a.id), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        mine.as_array()
            .unwrap()
            .iter()
            .any(|e| e["actor_kind"] == "api_key" && e["action"] == "payment.cancelled")
    );

    let (s, _) = b
        .console
        .req("GET", &format!("/projects/{}/activity", a.id), Value::Null)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, theirs) = b
        .console
        .req("GET", &format!("/projects/{}/activity", b.id), Value::Null)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        theirs
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["actor_kind"] != "api_key")
    );
}

#[tokio::test]
async fn no_secret_marker_reaches_the_audit_details() {
    let h = harness().await;
    let p = project(&h, "a@example.com", "lightning").await;
    let id = paid_payment(&h, &p, "marker").await;
    call(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(&p.key),
        json!({"amount": 1000, "destination": "lnbc1xSECRETDEST"}),
    )
    .await;
    let rows = audit::list(
        &h.pool,
        &Filter {
            limit: Some(200),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let dump = serde_json::to_string(&rows).unwrap();
    assert!(dump.contains("api_key"));
    assert!(!dump.contains("SECRETDEST"));
    assert!(!dump.contains(&p.key));
    assert!(!dump.contains("payment_hash"));
}

async fn keyed_refund(h: &Harness, p: &Project, id: &str, key: &str, amount: u64) -> Reply {
    send(
        &h.app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(&p.key),
        &[("idempotency-key", key)],
        json!({"amount": amount, "destination": "lnbc1x"}),
    )
    .await
}

async fn count(h: &Harness, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(&h.pool).await.unwrap()
}

#[tokio::test]
async fn replayed_refund_is_marked_and_has_no_second_effect() {
    let h = harness().await;
    let p = project(&h, "a@example.com", "lightning").await;
    let id = paid_payment(&h, &p, "rp").await;

    let first = keyed_refund(&h, &p, &id, "k1", 1000).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text);
    let ledger = count(&h, "select count(*) from ledger_transaction").await;
    let refunds = count(&h, "select count(*) from refund").await;
    let provider_calls = mock(&h, p.provider).refunds.lock().unwrap().len();

    let second = keyed_refund(&h, &p, &id, "k1", 1000).await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.text);
    assert_eq!(second.json["id"], first.json["id"]);

    assert_eq!(
        count(&h, "select count(*) from ledger_transaction").await,
        ledger
    );
    assert_eq!(count(&h, "select count(*) from refund").await, refunds);
    assert_eq!(
        mock(&h, p.provider).refunds.lock().unwrap().len(),
        provider_calls
    );

    let requested = events(&h, "refund.requested").await;
    assert_eq!(requested.len(), 2);
    assert_eq!(
        requested
            .iter()
            .filter(|e| e.details["replayed"] == true)
            .count(),
        1
    );
    let results = events(&h, "refund.result").await;
    assert_eq!(results.len(), 2);
    let replayed: Vec<_> = results
        .iter()
        .filter(|e| e.details["replayed"] == true)
        .collect();
    assert_eq!(replayed.len(), 1);
    assert_eq!(replayed[0].details["refund_id"], first.json["id"]);
}

#[tokio::test]
async fn replayed_refund_with_different_amount_is_rejected_and_not_marked_replayed() {
    let h = harness().await;
    let p = project(&h, "a@example.com", "lightning").await;
    let id = paid_payment(&h, &p, "rq").await;
    keyed_refund(&h, &p, &id, "k1", 1000).await;
    let clash = keyed_refund(&h, &p, &id, "k1", 2000).await;
    assert_eq!(clash.status, StatusCode::CONFLICT, "{}", clash.text);
    let results = events(&h, "refund.result").await;
    assert_eq!(results.len(), 2);
    let rejected: Vec<_> = results
        .iter()
        .filter(|e| e.details["status"] == "rejected")
        .collect();
    assert_eq!(rejected.len(), 1);
    assert!(rejected[0].details.get("replayed").is_none());
}
