mod common;
use axum::http::StatusCode;
use common::*;
use payment_gateway::db;
use payment_gateway::ledger;
use payment_gateway::ops::integrity;
use payment_gateway::providers::{EventSink, ProviderEvent};
use payment_gateway::service::{ProviderSink, webhook_signature};
use payment_gateway::shared::shared_key;
use serde_json::{Value, json};
use std::collections::HashSet;

const REFUND_ADDRESS: &str = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
const TOTAL: u64 = 2500;
const FIRST_REFUND: u64 = 1000;

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    method: &'static str,
    shared: bool,
}

const CASES: &[Case] = &[
    Case {
        name: "lightning",
        method: "lightning",
        shared: false,
    },
    Case {
        name: "lightning_shared",
        method: "lightning",
        shared: true,
    },
    Case {
        name: "onchain",
        method: "onchain",
        shared: false,
    },
    Case {
        name: "stripe",
        method: "stripe",
        shared: false,
    },
    Case {
        name: "revolut",
        method: "revolut",
        shared: false,
    },
    Case {
        name: "paypal",
        method: "paypal",
        shared: false,
    },
    Case {
        name: "fixedfloat",
        method: "fixedfloat",
        shared: false,
    },
];

struct World {
    h: Harness,
    clock: std::sync::Arc<ManualClock>,
    a: TenantFixture,
    b: TenantFixture,
    settle_provider: u64,
    shared: bool,
}

async fn shared_lightning(h: &Harness, t: &TenantFixture) -> u64 {
    let (s, r) = call(
        &h.app,
        "POST",
        "/admin/shared",
        Some(ADMIN),
        json!({
            "name": unique("shared"), "method": "lightning", "provider_type": "mock",
            "network": "regtest", "config": {"macaroon": "topsecret"},
            "fee_bps": 0, "fee_base_msat": 0, "allow_untrusted": true,
        }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let sid = r["id"].as_u64().unwrap();
    let tenant = db::get_tenant(&h.pool, t.id).await.unwrap().unwrap();
    h.service.enable_shared(&tenant, sid).await.unwrap();
    shared_key(sid)
}

async fn world(case: Case) -> World {
    let clock = ManualClock::at(2030, 1, 1);
    let h = harness_with_clock(clock.clone()).await;
    let a = tenant(&h).await;
    let b = tenant(&h).await;
    let settle_provider = match case.method {
        "fixedfloat" => {
            provider(&h, &a, "fixedfloat", json!({"coins": ["XMR"]}), None).await;
            provider(&h, &a, "onchain", json!({}), None).await
        }
        _ if case.shared => shared_lightning(&h, &a).await,
        method => provider(&h, &a, method, json!({}), None).await,
    };
    World {
        h,
        clock,
        a,
        b,
        settle_provider,
        shared: case.shared,
    }
}

fn payment_body(reference: &str) -> Value {
    json!({
        "reference": reference,
        "currency": "EUR",
        "customer_email": "buyer@example.com",
        "line_items": [
            {"name": "Widget", "quantity": 2, "unit_amount": 1000, "sku": "W-1"},
            {"name": "Shipping", "unit_amount": 500}
        ],
    })
}

fn attempt_body(case: Case) -> Value {
    match case.method {
        "fixedfloat" => json!({"method": "fixedfloat", "option": "XMR"}),
        method => json!({"method": method}),
    }
}

async fn pay(w: &World, case: Case) -> String {
    let p = new_payment(&w.h, &w.a, payment_body(case.name)).await;
    assert_eq!(p["amount"], TOTAL);
    let id = p["id"].as_str().unwrap().to_string();
    let (s, r) = attempt(&w.h, &w.a, &id, attempt_body(case)).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let aid = r["attempts"][0]["id"].as_u64().unwrap();
    let row = db::get_attempt(&w.h.pool, aid).await.unwrap().unwrap();
    let amount = matches!(case.method, "onchain" | "fixedfloat")
        .then(|| r["attempts"][0]["amount"].as_u64().unwrap());
    ProviderSink {
        service: w.h.service.clone(),
        provider_id: w.settle_provider,
    }
    .event(
        ProviderEvent::Paid {
            lookup: row.lookup.clone(),
            reference: format!("{}:0", row.lookup),
            amount,
            confirmed: true,
            saved: None,
        },
        None,
    )
    .await
    .unwrap();
    id
}

async fn refund_provider(w: &World, id: &str) -> u64 {
    if w.shared {
        return w.settle_provider;
    }
    let attempts = db::attempts_for_payment(&w.h.pool, &pid(id)).await.unwrap();
    let a = attempts.iter().find(|a| a.status == "paid").unwrap();
    if a.method == "fixedfloat" {
        a.watch_provider_id
    } else {
        a.provider_config_id
    }
}

fn assert_signed(secret: &str, headers: &axum::http::HeaderMap, body: &str) {
    let sig = headers["x-gateway-signature"].to_str().unwrap();
    let (ts, v1) = sig.strip_prefix("t=").unwrap().split_once(",v1=").unwrap();
    assert_eq!(v1, webhook_signature(secret, ts.parse().unwrap(), body));
}

fn deliveries_of(t: &TenantFixture, kind: &str) -> Vec<(axum::http::HeaderMap, String, Value)> {
    t.receiver
        .got
        .lock()
        .unwrap()
        .iter()
        .map(|(h, b)| {
            (
                h.clone(),
                b.clone(),
                serde_json::from_str::<Value>(b).unwrap(),
            )
        })
        .filter(|(_, _, e)| e["type"] == kind)
        .collect()
}

async fn webhook_recovers(w: &World) {
    let t = &w.a;
    t.receiver.fail_with(500);
    assert_eq!(w.h.service.deliver_due().await.unwrap(), 0);
    assert_eq!(w.h.service.deliver_due().await.unwrap(), 0);
    assert_eq!(t.receiver.got.lock().unwrap().len(), 1);
    w.clock.advance_secs(31);
    assert_eq!(w.h.service.deliver_due().await.unwrap(), 0);
    assert_eq!(t.receiver.got.lock().unwrap().len(), 2);
    w.clock.advance_secs(61);
    t.receiver.fail_with(200);
    assert_eq!(w.h.service.deliver_due().await.unwrap(), 1);
    assert_eq!(w.h.service.deliver_due().await.unwrap(), 0);

    let got = t.receiver.got.lock().unwrap().clone();
    assert_eq!(got.len(), 3, "exactly three tries of one event");
    assert!(got.iter().all(|(_, b)| b == &got[0].1));
    let ids: HashSet<_> = got
        .iter()
        .map(|(h, _)| h["x-gateway-event-id"].to_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 1);
    for (headers, body) in &got {
        assert_signed(&t.webhook_secret, headers, body);
    }
    let event: Value = serde_json::from_str(&got[0].1).unwrap();
    assert_eq!(event["type"], "payment.paid");
    assert_eq!(event["data"]["payment"]["status"], "paid");
    assert_eq!(event["id"].as_str().unwrap(), ids.iter().next().unwrap());
}

fn assert_no_secrets(w: &World, text: &str) {
    for secret in [
        w.a.key.as_str(),
        w.a.webhook_secret.as_str(),
        "topsecret",
        "api_key",
        "macaroon",
        "preimage",
    ] {
        assert!(!text.contains(secret), "leaks {secret}");
    }
}

async fn receipt_and_view(w: &World, id: &str) {
    assert_eq!(id.len(), 64);
    let unknown = send(
        &w.h.app,
        "GET",
        &format!("/receipt/{}", "0".repeat(64)),
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let other = new_payment(&w.h, &w.b, payment_body("other")).await;
    assert_ne!(other["id"].as_str().unwrap(), id);
    let r = send(
        &w.h.app,
        "GET",
        &format!("/receipt/{id}"),
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    for needle in ["Widget", "Shipping", "buyer@example.com", "25.00 EUR", id] {
        assert!(r.text.contains(needle), "receipt misses {needle}");
    }
    assert_no_secrets(w, &r.text);
    for marker in ["bolt11", "payment_hash", "deposit_address", "checkout.mock"] {
        assert!(!r.text.contains(marker), "receipt leaks {marker}");
    }

    let v = send(
        &w.h.app,
        "GET",
        &format!("/v1/payments/{id}"),
        Some(&w.a.key),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(v.status, StatusCode::OK);
    assert_eq!(v.json["status"], "paid");
    assert_eq!(v.json["amount"], TOTAL);
    let stored: Option<String> =
        sqlx::query_scalar("select customer_email from payment where id = ?")
            .bind(hex::decode(id).unwrap())
            .fetch_one(&w.h.pool)
            .await
            .unwrap();
    assert_eq!(stored.as_deref(), Some("buyer@example.com"));
    let lines: u64 = v.json["line_items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["total"].as_u64().unwrap())
        .sum();
    assert_eq!(lines, TOTAL);
    assert!(
        v.json["receipt_url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/receipt/{id}"))
    );
    assert_no_secrets(w, &v.text);
}

async fn refund(w: &World, t: &TenantFixture, id: &str, key: &str, body: Value) -> common::Reply {
    send(
        &w.h.app,
        "POST",
        &format!("/v1/payments/{id}/refund"),
        Some(&t.key),
        &[("idempotency-key", key)],
        body,
    )
    .await
}

async fn refund_rows(w: &World, id: &str) -> i64 {
    sqlx::query_scalar("select count(*) from refund where payment_id = ?")
        .bind(hex::decode(id).unwrap())
        .fetch_one(&w.h.pool)
        .await
        .unwrap()
}

async fn tenant_b_is_locked_out(w: &World, id: &str) {
    let b = &w.b;
    let get = send(
        &w.h.app,
        "GET",
        &format!("/v1/payments/{id}"),
        Some(&b.key),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(get.status, StatusCode::NOT_FOUND, "{}", get.text);
    let r = refund(w, b, id, "intruder", json!({"amount": 100})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
    let (s, _) = attempt(&w.h, b, id, json!({"method": "lightning"})).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let list = send(
        &w.h.app,
        "GET",
        "/v1/payments",
        Some(&b.key),
        &[],
        Value::Null,
    )
    .await;
    assert!(!list.text.contains(id), "tenant B lists tenant A payment");
}

async fn run(case: Case) {
    let w = world(case).await;
    let id = pay(&w, case).await;
    assert_eq!(get_payment(&w.h, &w.a, &id).await["status"], "paid");
    tenant_b_is_locked_out(&w, &id).await;

    webhook_recovers(&w).await;
    receipt_and_view(&w, &id).await;
    tenant_b_is_locked_out(&w, &id).await;

    let provider_id = refund_provider(&w, &id).await;
    let mut body = json!({"amount": FIRST_REFUND});
    if matches!(case.method, "lightning" | "onchain") {
        body["destination"] = json!(if case.method == "onchain" {
            REFUND_ADDRESS
        } else {
            "lnbc1refund"
        });
    }
    let first = refund(&w, &w.a, &id, "partial-1", body.clone()).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text);
    assert_eq!(first.json["status"], "completed");
    assert_eq!(first.json["amount"], FIRST_REFUND);
    let replay = refund(&w, &w.a, &id, "partial-1", body.clone()).await;
    assert_eq!(replay.status, StatusCode::OK, "{}", replay.text);
    assert_eq!(replay.json["id"], first.json["id"]);
    assert_eq!(refund_rows(&w, &id).await, 1);
    assert_eq!(mock(&w.h, provider_id).refunds.lock().unwrap().len(), 1);
    assert_eq!(
        get_payment(&w.h, &w.a, &id).await["status"],
        "partially_refunded"
    );
    tenant_b_is_locked_out(&w, &id).await;

    let mut rest = body.clone();
    rest.as_object_mut().unwrap().remove("amount");
    let second = refund(&w, &w.a, &id, "rest-1", rest.clone()).await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.text);
    assert_eq!(second.json["status"], "completed");
    assert_eq!(second.json["amount"], TOTAL - FIRST_REFUND);
    assert_ne!(second.json["id"], first.json["id"]);
    assert_eq!(get_payment(&w.h, &w.a, &id).await["status"], "refunded");
    assert_eq!(refund_rows(&w, &id).await, 2);

    let third = refund(&w, &w.a, &id, "third-1", rest.clone()).await;
    assert_eq!(third.status, StatusCode::CONFLICT, "{}", third.text);
    let again = refund(&w, &w.a, &id, "third-2", json!({"amount": 1})).await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.text);
    assert_eq!(again.json, third.json);
    assert_eq!(refund_rows(&w, &id).await, 2);
    assert_eq!(mock(&w.h, provider_id).refunds.lock().unwrap().len(), 2);
    tenant_b_is_locked_out(&w, &id).await;

    w.clock.advance_secs(600);
    assert_eq!(w.h.service.deliver_due().await.unwrap(), 2);
    let completed = deliveries_of(&w.a, "refund.completed");
    assert_eq!(completed.len(), 2);
    let event_ids: HashSet<_> = completed
        .iter()
        .map(|(h, _, _)| h["x-gateway-event-id"].to_str().unwrap().to_string())
        .collect();
    assert_eq!(event_ids.len(), 2);
    let amounts: Vec<u64> = completed
        .iter()
        .map(|(_, _, e)| e["data"]["detail"]["amount"].as_u64().unwrap())
        .collect();
    assert_eq!(amounts, vec![FIRST_REFUND, TOTAL - FIRST_REFUND]);
    for (headers, body, _) in &completed {
        assert_signed(&w.a.webhook_secret, headers, body);
    }
    assert_eq!(deliveries_of(&w.a, "payment.paid").len(), 3);
    assert_eq!(w.h.service.deliver_due().await.unwrap(), 0);

    let findings = integrity::check(&w.h.pool).await.unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    assert!(ledger::reconcile(&w.h.pool).await.unwrap().is_empty());
    let (net,): (i64,) =
        sqlx::query_as("select cast(coalesce(sum(balance), 0) as signed) from ledger_account")
            .fetch_one(&w.h.pool)
            .await
            .unwrap();
    assert_eq!(net, 0);
    if case.shared {
        assert_eq!(
            ledger::tenant_balance(&w.h.pool, w.a.id, "BTC")
                .await
                .unwrap(),
            0
        );
    }
}

#[tokio::test]
async fn lifecycle_lightning() {
    run(CASES[0]).await;
}

#[tokio::test]
async fn lifecycle_lightning_shared() {
    run(CASES[1]).await;
}

#[tokio::test]
async fn lifecycle_onchain() {
    run(CASES[2]).await;
}

#[tokio::test]
async fn lifecycle_stripe() {
    run(CASES[3]).await;
}

#[tokio::test]
async fn lifecycle_revolut() {
    run(CASES[4]).await;
}

#[tokio::test]
async fn lifecycle_paypal() {
    run(CASES[5]).await;
}

#[tokio::test]
async fn lifecycle_fixedfloat() {
    run(CASES[6]).await;
}
