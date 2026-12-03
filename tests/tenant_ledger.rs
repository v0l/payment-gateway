mod common;
use axum::http::StatusCode;
use bitcoin::hashes::{Hash, sha256};
use common::*;
use lightning_invoice::{Currency, InvoiceBuilder, PaymentSecret};
use payment_gateway::db;
use payment_gateway::ledger::{AccountKind, AccountRef, Entry, Posting, TxKind, post};
use payment_gateway::payouts::PayoutPolicy;
use payment_gateway::providers::{EventSink, ProviderEvent};
use payment_gateway::service::ProviderSink;
use payment_gateway::shared::shared_key;
use serde_json::{Value, json};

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

async fn scoped_key(h: &Harness, tenant_id: u64, scopes: &str) -> String {
    let key = payment_gateway::api_keys::new_scoped_key("test");
    db::insert_api_key(
        &h.pool,
        &db::NewApiKey {
            tenant_id,
            name: scopes,
            key_hash: &payment_gateway::crypto::hash_api_key(&key),
            key_prefix: &payment_gateway::api_keys::key_prefix(&key),
            scopes,
            mode: "test",
            expires: None,
        },
    )
    .await
    .unwrap();
    key
}

async fn get(h: &Harness, key: &str, uri: &str) -> Reply {
    send(&h.app, "GET", uri, Some(key), &[], Value::Null).await
}

async fn fund(h: &Harness, tenant: u64, msat: i64, key: &str) {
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
        key,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn balance_follows_settlement_then_withdrawal_reserve() {
    let h = harness().await;
    h.service.payouts.set_policy(PayoutPolicy {
        network: bitcoin::Network::Regtest,
        ..PayoutPolicy::default()
    });
    let t = tenant(&h).await;
    db::set_tenant_trusted(&h.pool, t.id, true).await.unwrap();
    let (s, r) = call(
        &h.app,
        "POST",
        "/admin/shared",
        Some(ADMIN),
        json!({
            "name": unique("shared"), "method": "lightning", "provider_type": "mock",
            "network": "regtest", "config": {"macaroon": "topsecret"},
            "fee_bps": 150, "fee_base_msat": 2000, "allow_untrusted": true,
        }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let sid = r["id"].as_u64().unwrap();
    let tenant_row = db::get_tenant(&h.pool, t.id).await.unwrap().unwrap();
    h.service.enable_shared(&tenant_row, sid).await.unwrap();
    let p = new_payment(&h, &t, eur("o", 5000)).await;
    let id = p["id"].as_str().unwrap().to_string();
    let (st, a) = attempt(&h, &t, &id, json!({"method": "lightning"})).await;
    assert_eq!(st, StatusCode::OK, "{a}");
    let hash = a["attempts"][0]["details"]["payment_hash"]
        .as_str()
        .unwrap()
        .to_string();
    ProviderSink {
        service: h.service.clone(),
        provider_id: shared_key(sid),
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

    let received = 100_000_000i64;
    let net = received - (received * 150 / 10_000 + 2000);
    let key = scoped_key(&h, t.id, "ledger:read").await;
    let b = get(&h, &key, "/v1/balance").await;
    assert_eq!(b.status, StatusCode::OK, "{}", b.text);
    assert_eq!(
        b.json["balances"],
        json!([{"currency": "BTC", "available": net, "reserved": 0, "total": net}])
    );

    let w = send(
        &h.app,
        "POST",
        "/v1/withdrawals",
        Some(&t.key),
        &[("idempotency-key", "w1")],
        json!({"amount": 5_000_000, "destination": bolt11(5_000_000)}),
    )
    .await;
    assert_eq!(w.status, StatusCode::CREATED, "{}", w.text);
    let b = get(&h, &key, "/v1/balance").await;
    let row = &b.json["balances"][0];
    let reserved = row["reserved"].as_i64().unwrap();
    assert!(reserved >= 5_000_000);
    assert_eq!(row["available"], net - reserved);
    assert_eq!(row["total"], net);

    let kinds = get(&h, &key, "/v1/ledger?kind=payout_requested").await;
    assert_eq!(kinds.status, StatusCode::OK);
    assert_eq!(kinds.json.as_array().unwrap().len(), 2);
    let by_ref = get(
        &h,
        &key,
        &format!(
            "/v1/ledger?reference_kind=withdrawal&reference_id={}",
            w.json["id"]
        ),
    )
    .await;
    assert_eq!(by_ref.json.as_array().unwrap().len(), 2);
    let text = get(&h, &key, "/v1/ledger").await.text;
    assert!(!text.contains("platform_wallet"));
    assert!(!text.contains("destination"));
}

#[tokio::test]
async fn ledger_paging_has_no_gaps_or_duplicates() {
    let h = harness().await;
    let t = tenant(&h).await;
    for i in 0..120 {
        fund(&h, t.id, 1000, &format!("p{}-{i}", t.id)).await;
    }
    let key = scoped_key(&h, t.id, "ledger:read").await;
    let mut seen: Vec<u64> = vec![];
    let mut uri = "/v1/ledger?limit=25".to_string();
    let mut pages = 0;
    loop {
        let r = send_raw(&h, &key, &uri).await;
        assert_eq!(r.0, StatusCode::OK);
        seen.extend(
            r.1.as_array()
                .unwrap()
                .iter()
                .map(|e| e["id"].as_u64().unwrap()),
        );
        pages += 1;
        match r.2 {
            Some(c) => uri = format!("/v1/ledger?limit=25&cursor={c}"),
            None => break,
        }
    }
    assert_eq!(seen.len(), 120);
    assert_eq!(pages, 5);
    let mut sorted = seen.clone();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    sorted.dedup();
    assert_eq!(sorted, seen);
}

async fn send_raw(h: &Harness, key: &str, uri: &str) -> (StatusCode, Value, Option<String>) {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;
    let res = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .header("authorization", format!("Bearer {key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let next = res
        .headers()
        .get("x-next-cursor")
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        next,
    )
}

#[tokio::test]
async fn ledger_and_balance_need_the_scope() {
    let h = harness().await;
    let t = tenant(&h).await;
    let other = scoped_key(&h, t.id, "payments:read,withdrawals:read").await;
    for uri in ["/v1/balance", "/v1/ledger"] {
        let r = get(&h, &other, uri).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
        assert_eq!(r.json["error_detail"]["code"], "insufficient_scope");
    }
    let admin = scoped_key(&h, t.id, "admin").await;
    assert_eq!(get(&h, &admin, "/v1/balance").await.status, StatusCode::OK);
}

#[tokio::test]
async fn tenants_only_see_their_own_balance_and_entries() {
    let h = harness().await;
    let a = tenant(&h).await;
    let b = tenant(&h).await;
    fund(&h, a.id, 7_000, &format!("iso-a-{}", a.id)).await;
    fund(&h, b.id, 3_000, &format!("iso-b-{}", b.id)).await;
    let ka = scoped_key(&h, a.id, "ledger:read").await;
    let kb = scoped_key(&h, b.id, "ledger:read").await;
    let ba = get(&h, &ka, "/v1/balance").await;
    let bb = get(&h, &kb, "/v1/balance").await;
    assert_eq!(ba.json["balances"][0]["available"], 7_000);
    assert_eq!(bb.json["balances"][0]["available"], 3_000);
    let eb = get(&h, &kb, "/v1/ledger").await;
    let rows = eb.json.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["amount"], 3_000);
    assert_eq!(rows[0]["account_kind"], "tenant_balance");
}

#[tokio::test]
async fn responses_hold_no_platform_account_or_destination_fields() {
    let h = harness().await;
    let t = tenant(&h).await;
    fund(&h, t.id, 9_000_000, &format!("priv-{}", t.id)).await;
    db::set_tenant_trusted(&h.pool, t.id, true).await.unwrap();
    let invoice = bolt11(1_000_000);
    let w = send(
        &h.app,
        "POST",
        "/v1/withdrawals",
        Some(&t.key),
        &[("idempotency-key", "priv1")],
        json!({"amount": 1_000_000, "destination": invoice}),
    )
    .await;
    assert_eq!(w.status, StatusCode::CREATED, "{}", w.text);
    let key = scoped_key(&h, t.id, "ledger:read").await;
    let ledger = get(&h, &key, "/v1/ledger").await;
    let balance = get(&h, &key, "/v1/balance").await;
    assert!(!ledger.json.as_array().unwrap().is_empty());
    for body in [&ledger.json, &balance.json] {
        let text = body.to_string();
        assert!(!text.contains("platform_wallet"));
        assert!(!text.contains("platform_fees"));
        assert!(!text.contains("destination"));
        assert!(!text.contains(&invoice));
        assert!(!text.contains("account_id"));
        assert!(!text.contains("tenant_id"));
    }
    for row in ledger.json.as_array().unwrap() {
        assert_ne!(row["account_kind"], "platform_wallet");
        assert!(row.get("account_id").is_none());
    }
}

#[tokio::test]
async fn ledger_rejects_bad_filters() {
    let h = harness().await;
    let t = tenant(&h).await;
    let key = scoped_key(&h, t.id, "ledger:read").await;
    let r = get(&h, &key, "/v1/ledger?created_from=nope").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = get(&h, &key, "/v1/ledger?cursor=zz").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}
