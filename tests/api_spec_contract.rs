mod common;
use axum::http::StatusCode;
use chrono::Utc;
use common::*;
use payment_gateway::api_keys::{SCOPES, key_prefix, new_scoped_key};
use payment_gateway::crypto::hash_api_key;
use payment_gateway::db;
use serde_json::{Value, json};

const METHODS: [&str; 5] = ["GET", "POST", "DELETE", "PUT", "PATCH"];

struct SpecOp {
    method: String,
    path: String,
    scope: String,
    body: Option<String>,
}

fn spec_ops() -> Vec<SpecOp> {
    let spec = payment_gateway::openapi::spec();
    let mut out = vec![];
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            out.push(SpecOp {
                method: method.to_uppercase(),
                path: path.clone(),
                scope: op["x-required-scope"].as_str().unwrap_or("").to_string(),
                body: op["requestBody"]["content"]["application/json"]["schema"]["$ref"]
                    .as_str()
                    .map(|r| r.rsplit('/').next().unwrap().to_string()),
            });
        }
    }
    out
}

fn minimal_body(schema: &str) -> Value {
    let spec = payment_gateway::openapi::spec();
    let def = &spec["components"]["schemas"][schema];
    let mut body = serde_json::Map::new();
    for key in def["required"].as_array().into_iter().flatten() {
        let key = key.as_str().unwrap();
        let kind = def["properties"][key]["type"].as_str().unwrap_or("string");
        let value = match kind {
            "integer" => json!(1),
            "boolean" => json!(true),
            "number" => json!(1.0),
            "array" => json!([]),
            "object" => json!({}),
            _ => json!("x"),
        };
        body.insert(key.to_string(), value);
    }
    Value::Object(body)
}

fn concrete(path: &str) -> String {
    format!("/v1{}", path.replace("{id}", "1"))
}

fn routed(r: &Reply) -> bool {
    r.status != StatusCode::METHOD_NOT_ALLOWED
        && !(r.status == StatusCode::NOT_FOUND && r.json["error_detail"].is_null())
}

async fn key_with(h: &Harness, tenant_id: u64, scopes: &str) -> String {
    let key = new_scoped_key("test");
    db::insert_api_key(
        &h.pool,
        &db::NewApiKey {
            tenant_id,
            name: &unique("k"),
            key_hash: &hash_api_key(&key),
            key_prefix: &key_prefix(&key),
            scopes,
            mode: "test",
            expires: None,
        },
    )
    .await
    .unwrap();
    key
}

#[tokio::test]
async fn spec_and_router_list_the_same_operations() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ops = spec_ops();
    assert!(ops.len() >= 28, "{}", ops.len());

    for op in &ops {
        let r = send(
            &h.app,
            &op.method,
            &concrete(&op.path),
            Some(&t.key),
            &[],
            Value::Null,
        )
        .await;
        assert!(
            routed(&r),
            "spec lists {} {} but the router has no handler",
            op.method,
            op.path
        );
    }

    let spec_paths: Vec<&str> = ops.iter().map(|o| o.path.as_str()).collect();
    let handler_paths = payment_gateway::api::v1_route_paths();
    assert!(handler_paths.len() >= 25, "{}", handler_paths.len());
    for path in &handler_paths {
        assert!(
            spec_paths.contains(&path.as_str()),
            "handler route {path} is not in the spec"
        );
        for method in METHODS {
            let r = send(
                &h.app,
                method,
                &concrete(path),
                Some(&t.key),
                &[],
                Value::Null,
            )
            .await;
            if routed(&r) {
                assert!(
                    ops.iter().any(|o| o.method == method && &o.path == path),
                    "handler answers {method} {path} but the spec does not list it"
                );
            }
        }
    }
}

#[tokio::test]
async fn every_operation_enforces_the_scope_the_spec_declares() {
    let h = harness().await;
    let t = tenant(&h).await;
    let ops: Vec<SpecOp> = spec_ops()
        .into_iter()
        .filter(|o| !o.scope.is_empty())
        .collect();
    assert!(ops.len() >= 28, "{}", ops.len());
    for op in ops {
        let accepted: Vec<&str> = op.scope.split(" or ").collect();
        let without: Vec<&str> = SCOPES
            .iter()
            .copied()
            .filter(|s| *s != "admin" && !accepted.contains(s))
            .collect();
        let denied_key = key_with(&h, t.id, &without.join(",")).await;
        let allowed_key = key_with(&h, t.id, accepted[0]).await;
        let body = op.body.as_deref().map(minimal_body).unwrap_or(Value::Null);
        let uri = concrete(&op.path);
        let denied = send(
            &h.app,
            &op.method,
            &uri,
            Some(&denied_key),
            &[],
            body.clone(),
        )
        .await;
        assert_eq!(
            denied.status,
            StatusCode::FORBIDDEN,
            "{} {} {}",
            op.method,
            op.path,
            denied.text
        );
        assert_eq!(
            denied.json["error_detail"]["code"], "insufficient_scope",
            "{} {}",
            op.method, op.path
        );
        let allowed = send(&h.app, &op.method, &uri, Some(&allowed_key), &[], body).await;
        assert_ne!(
            allowed.status,
            StatusCode::FORBIDDEN,
            "{} {} rejects its declared scope {}: {}",
            op.method,
            op.path,
            op.scope,
            allowed.text
        );
    }
}

fn bolt11(amount_msat: u64) -> String {
    use bitcoin::hashes::{Hash, sha256};
    use lightning_invoice::{Currency, InvoiceBuilder, PaymentSecret};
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
    use payment_gateway::ledger::{AccountKind, AccountRef, Entry, Posting, TxKind, post};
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
        "contract-fund",
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn card(h: &Harness, t: &TenantFixture, stripe: u64) -> u64 {
    let p = new_payment(
        h,
        t,
        json!({"reference": "first", "amount": 100, "currency": "EUR", "customer_ref": "cust-1"}),
    )
    .await;
    let id = p["id"].as_str().unwrap().to_string();
    let (s, r) = attempt(h, t, &id, json!({"method": "stripe", "save_method": true})).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let aid = r["attempts"][0]["id"].as_u64().unwrap();
    let lookup = db::get_attempt(&h.pool, aid).await.unwrap().unwrap().lookup;
    let hook = send(
        &h.app,
        "POST",
        &format!("/hook/{}/{stripe}", t.id),
        None,
        &[("x-mock-secret", "mock-secret")],
        json!({"lookup": lookup, "saved": "pm_cust-1"}),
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
    saved[0]["id"].as_u64().unwrap()
}

async fn ok(h: &Harness, method: &str, uri: &str, key: &str, body: Value) -> Value {
    let r = send(&h.app, method, uri, Some(key), &[], body).await;
    assert!(r.status.is_success(), "{method} {uri}: {}", r.text);
    r.json
}

fn each(name: &str, value: &Value) {
    schema::assert_matches_schema(name, value);
}

fn each_item(name: &str, list: &Value) {
    let items = list.as_array().expect("list response");
    assert!(!items.is_empty(), "no {name} in the list to check");
    for item in items {
        each(name, item);
    }
}

#[tokio::test]
async fn responses_match_the_schemas_in_the_spec() {
    let h = harness().await;
    h.service
        .payouts
        .set_policy(payment_gateway::payouts::PayoutPolicy {
            network: bitcoin::Network::Regtest,
            ..Default::default()
        });
    let t = tenant(&h).await;
    db::set_tenant_trusted(&h.pool, t.id, true).await.unwrap();
    let ln = provider(&h, &t, "lightning", json!({}), None).await;
    let stripe = provider(&h, &t, "stripe", json!({}), None).await;
    let key = t.key.clone();

    let created = ok(&h, "POST", "/v1/payments", &key, eur("shape", 1000)).await;
    each("Payment", &created);
    let id = created["id"].as_str().unwrap().to_string();
    let attempted = ok(
        &h,
        "POST",
        &format!("/v1/payments/{id}/attempts"),
        &key,
        json!({"method": "lightning"}),
    )
    .await;
    each("Payment", &attempted);
    each(
        "Payment",
        &ok(&h, "GET", &format!("/v1/payments/{id}"), &key, Value::Null).await,
    );
    each_item(
        "Payment",
        &ok(&h, "GET", "/v1/payments", &key, Value::Null).await,
    );
    let other = ok(&h, "POST", "/v1/payments", &key, eur("to-cancel", 500)).await;
    let cancelled = ok(
        &h,
        "POST",
        &format!("/v1/payments/{}/cancel", other["id"].as_str().unwrap()),
        &key,
        json!({}),
    )
    .await;
    each("Payment", &cancelled);

    let paid_id = {
        let p = new_payment(&h, &t, eur("paid", 1000)).await;
        let pid = p["id"].as_str().unwrap().to_string();
        let (_, r) = attempt(&h, &t, &pid, json!({"method": "lightning"})).await;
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
        pid
    };
    let refund = ok(
        &h,
        "POST",
        &format!("/v1/payments/{paid_id}/refund"),
        &key,
        json!({"amount": 100}),
    )
    .await;
    each("Refund", &refund);
    each(
        "Payment",
        &ok(
            &h,
            "GET",
            &format!("/v1/payments/{paid_id}"),
            &key,
            Value::Null,
        )
        .await,
    );
    each_item(
        "Refund",
        &ok(&h, "GET", "/v1/refunds", &key, Value::Null).await,
    );
    each_item(
        "Event",
        &ok(&h, "GET", "/v1/events", &key, Value::Null).await,
    );
    each_item(
        "Method",
        &ok(&h, "GET", "/v1/methods", &key, Value::Null).await,
    );
    each(
        "Project",
        &ok(&h, "GET", "/v1/project", &key, Value::Null).await,
    );
    each(
        "Rates",
        &ok(&h, "GET", "/v1/rates", &key, Value::Null).await,
    );

    fund(&h, t.id, 50_000_000).await;
    let withdrawal = send(
        &h.app,
        "POST",
        "/v1/withdrawals",
        Some(&key),
        &[("idempotency-key", "shape")],
        json!({"amount": 5_000_000, "destination": bolt11(5_000_000)}),
    )
    .await;
    assert_eq!(
        withdrawal.status,
        StatusCode::CREATED,
        "{}",
        withdrawal.text
    );
    each("Withdrawal", &withdrawal.json);
    let wid = withdrawal.json["id"].as_u64().unwrap();
    each(
        "Withdrawal",
        &ok(
            &h,
            "GET",
            &format!("/v1/withdrawals/{wid}"),
            &key,
            Value::Null,
        )
        .await,
    );
    each_item(
        "Withdrawal",
        &ok(&h, "GET", "/v1/withdrawals", &key, Value::Null).await,
    );

    let saved_id = card(&h, &t, stripe).await;
    each_item(
        "SavedMethod",
        &ok(&h, "GET", "/v1/saved-methods", &key, Value::Null).await,
    );
    let imported = ok(
        &h,
        "POST",
        "/v1/saved-methods",
        &key,
        json!({"customer_ref": "cust-2", "provider_id": stripe, "external_customer_id": "cus_1", "external_id": "pm_1", "brand": "visa", "last4": "4242", "exp_month": 12, "exp_year": 2031}),
    )
    .await;
    each("SavedMethod", &imported);
    let removed = ok(
        &h,
        "DELETE",
        &format!("/v1/saved-methods/{}", imported["id"]),
        &key,
        Value::Null,
    )
    .await;
    assert_eq!(removed, json!({"deleted": true}));
    let charged = ok(
        &h,
        "POST",
        &format!("/v1/saved-methods/{saved_id}/charge"),
        &key,
        eur("charge", 300),
    )
    .await;
    each("Payment", &charged);

    let plan = ok(
        &h,
        "POST",
        "/v1/plans",
        &key,
        json!({"name": "Pro", "amount": 500, "currency": "EUR", "interval": "month"}),
    )
    .await;
    each("Plan", &plan);
    let plan_id = plan["id"].as_u64().unwrap();
    each(
        "Plan",
        &ok(
            &h,
            "GET",
            &format!("/v1/plans/{plan_id}"),
            &key,
            Value::Null,
        )
        .await,
    );
    each_item("Plan", &ok(&h, "GET", "/v1/plans", &key, Value::Null).await);
    let sub = ok(
        &h,
        "POST",
        "/v1/subscriptions",
        &key,
        json!({"customer_ref": "cust-1", "plan_id": plan_id, "saved_method_id": saved_id}),
    )
    .await;
    each("Subscription", &sub);
    let sid = sub["id"].as_u64().unwrap();
    each(
        "Subscription",
        &ok(
            &h,
            "GET",
            &format!("/v1/subscriptions/{sid}"),
            &key,
            Value::Null,
        )
        .await,
    );
    each_item(
        "Subscription",
        &ok(&h, "GET", "/v1/subscriptions", &key, Value::Null).await,
    );
    let unsaved = ok(
        &h,
        "POST",
        "/v1/subscriptions",
        &key,
        json!({"customer_ref": "cust-3", "plan_id": plan_id}),
    )
    .await;
    each("Subscription", &unsaved);
    for action in ["pause", "resume"] {
        each(
            "Subscription",
            &ok(
                &h,
                "POST",
                &format!("/v1/subscriptions/{sid}/{action}"),
                &key,
                json!({}),
            )
            .await,
        );
    }
    let plan_b = ok(
        &h,
        "POST",
        "/v1/plans",
        &key,
        json!({"name": "Max", "amount": 900, "currency": "EUR"}),
    )
    .await;
    each(
        "Subscription",
        &ok(
            &h,
            "POST",
            &format!("/v1/subscriptions/{sid}/change-plan"),
            &key,
            json!({"plan_id": plan_b["id"]}),
        )
        .await,
    );
    each(
        "Subscription",
        &ok(
            &h,
            "POST",
            &format!("/v1/subscriptions/{sid}/cancel"),
            &key,
            json!({}),
        )
        .await,
    );
    each(
        "Plan",
        &ok(
            &h,
            "POST",
            &format!("/v1/plans/{plan_id}/archive"),
            &key,
            json!({}),
        )
        .await,
    );
    let _ = Utc::now();
}

#[tokio::test]
async fn the_schema_walker_flags_missing_and_unknown_fields() {
    let good = json!({"id": 1, "customer_ref": "c", "provider_id": 2});
    let missing = std::panic::catch_unwind(|| {
        schema::assert_matches_schema("Event", &json!({"id": "e"}));
    });
    assert!(missing.is_err());
    let unknown = std::panic::catch_unwind(|| {
        schema::assert_matches_schema(
            "SavedMethod",
            &json!({"id": 1, "customer_ref": "c", "provider_id": 2, "surprise": true}),
        );
    });
    assert!(unknown.is_err());
    schema::assert_matches_schema("SavedMethod", &good);
}
