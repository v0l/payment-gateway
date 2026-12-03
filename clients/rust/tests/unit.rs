use payment_gateway_client::*;
use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../test-vectors/webhook.json")).unwrap()
}

#[test]
fn signatures_match_server_vectors() {
    for v in vectors()["vectors"].as_array().unwrap() {
        let sig = sign_webhook(
            v["body"].as_str().unwrap().as_bytes(),
            v["secret"].as_str().unwrap(),
            v["timestamp"].as_i64().unwrap(),
        );
        assert_eq!(sig, v["signature"].as_str().unwrap());
    }
}

#[test]
fn verifies_server_vectors() {
    for v in vectors()["vectors"].as_array().unwrap() {
        let body = v["body"].as_str().unwrap();
        if body.is_empty() {
            continue;
        }
        let ts = v["timestamp"].as_i64().unwrap();
        verify_webhook_at(
            body.as_bytes(),
            v["header"].as_str(),
            v["secret"].as_str().unwrap(),
            300,
            ts + 5,
        )
        .unwrap();
    }
}

#[test]
fn rejects_tampering_and_bad_timestamps() {
    let all = vectors();
    let v = &all["vectors"][0];
    let body = v["body"].as_str().unwrap();
    let header = v["header"].as_str();
    let secret = v["secret"].as_str().unwrap();
    let ts = v["timestamp"].as_i64().unwrap();
    assert_eq!(
        verify_webhook_at(format!("{body} ").as_bytes(), header, secret, 300, ts),
        Err(WebhookError::SignatureMismatch)
    );
    assert_eq!(
        verify_webhook_at(body.as_bytes(), header, "wrong", 300, ts),
        Err(WebhookError::SignatureMismatch)
    );
    let replay = header
        .unwrap()
        .replace(&format!("t={ts}"), &format!("t={}", ts + 1));
    assert_eq!(
        verify_webhook_at(body.as_bytes(), Some(&replay), secret, 300, ts),
        Err(WebhookError::SignatureMismatch)
    );
    assert_eq!(
        verify_webhook_at(body.as_bytes(), header, secret, 300, ts + 301),
        Err(WebhookError::TimestampOutsideTolerance)
    );
    assert_eq!(
        verify_webhook_at(body.as_bytes(), header, secret, 300, ts - 301),
        Err(WebhookError::TimestampOutsideTolerance)
    );
    assert!(verify_webhook_at(body.as_bytes(), header, secret, 300, ts + 300).is_ok());
    assert!(verify_webhook_at(body.as_bytes(), header, secret, 0, ts + 1_000_000).is_ok());
    assert_eq!(
        verify_webhook_at(body.as_bytes(), None, secret, 300, ts),
        Err(WebhookError::MissingHeader)
    );
    assert_eq!(
        verify_webhook_at(body.as_bytes(), Some("t=abc,v1=00"), secret, 300, ts),
        Err(WebhookError::MalformedHeader)
    );
}

#[test]
fn verifies_overlap_vectors_with_either_secret_or_a_list() {
    for v in vectors()["overlap_vectors"].as_array().unwrap() {
        let body = v["body"].as_str().unwrap().as_bytes();
        let header = v["header"].as_str();
        let ts = v["timestamp"].as_i64().unwrap();
        let secrets: Vec<&str> = v["secrets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect();
        for one in &secrets {
            assert!(verify_webhook_at(body, header, *one, 300, ts).is_ok());
        }
        assert!(verify_webhook_at(body, header, &secrets, 300, ts).is_ok());
        let reversed: Vec<&str> = secrets.iter().rev().copied().collect();
        assert!(verify_webhook_at(body, header, &reversed, 300, ts).is_ok());
        assert!(verify_webhook_at(body, header, &["nope", secrets[1]], 300, ts).is_ok());
        assert_eq!(
            verify_webhook_at(body, header, &["nope", "other"], 300, ts),
            Err(WebhookError::SignatureMismatch)
        );
        assert_eq!(
            verify_webhook_at(body, header, &Vec::<String>::new(), 300, ts),
            Err(WebhookError::SignatureMismatch)
        );
    }
}

async fn scripted_server(
    responses: Vec<(u16, &'static str, &'static str)>,
) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        let mut seen = vec![];
        for (status, extra_headers, body) in responses {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap();
            seen.push(String::from_utf8_lossy(&buf[..n]).to_string());
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{extra_headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(reply.as_bytes()).await.unwrap();
        }
        seen
    });
    (url, handle)
}

fn fast(g: Gateway) -> Gateway {
    g.with_retries(3, Duration::from_millis(1), Duration::from_millis(5))
}

const PAYMENT: &str =
    r#"{"id":"p1","reference":"r","amount":1,"currency":"EUR","status":"pending","pay_url":"u"}"#;

#[tokio::test]
async fn retries_429_and_5xx_with_the_same_idempotency_key() {
    let (url, server) = scripted_server(vec![
        (429, "retry-after: 0\r\n", r#"{"error":"slow"}"#),
        (503, "", r#"{"error":"down"}"#),
        (201, "", PAYMENT),
    ])
    .await;
    let g = fast(Gateway::new(&url, "k"));
    let p = g
        .create_payment(&CreatePayment::new(1, "EUR"))
        .await
        .unwrap();
    assert_eq!(p.id, "p1");
    let seen = server.await.unwrap();
    let keys: Vec<_> = seen
        .iter()
        .map(|r| {
            r.lines()
                .find(|l| l.to_lowercase().starts_with("idempotency-key"))
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(keys[0], keys[1]);
    assert_eq!(keys[1], keys[2]);
}

#[tokio::test]
async fn refund_sends_one_key_and_reuses_it_on_retry() {
    let body = r#"{"id":7,"attempt_id":1,"amount":100,"currency":"EUR","status":"completed"}"#;
    let (url, server) =
        scripted_server(vec![(503, "", r#"{"error":"down"}"#), (200, "", body)]).await;
    let g = fast(Gateway::new(&url, "k"));
    let r = g
        .refund_payment(
            "p1",
            &RefundInput {
                amount: Some(100),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(r.id, 7);
    let seen = server.await.unwrap();
    let keys: Vec<_> = seen
        .iter()
        .map(|r| {
            r.lines()
                .find(|l| l.to_lowercase().starts_with("idempotency-key"))
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
}

#[tokio::test]
async fn api_error_exposes_code_and_field_without_retrying_4xx() {
    let body = r#"{"error":"bad","error_detail":{"code":"invalid_request","message":"bad","field":"amount"}}"#;
    let (url, server) = scripted_server(vec![(400, "", body)]).await;
    let g = fast(Gateway::new(&url, "k"));
    let err = g
        .create_payment(&CreatePayment::new(0, "EUR"))
        .await
        .unwrap_err();
    assert_eq!(err.status(), Some(400));
    assert_eq!(err.code(), Some("invalid_request"));
    assert_eq!(server.await.unwrap().len(), 1);
}

#[tokio::test]
async fn pager_follows_next_cursor() {
    let (url, server) = scripted_server(vec![
        (
            200,
            "x-next-cursor: c1\r\n",
            &*Box::leak(format!("[{PAYMENT}]").into_boxed_str()),
        ),
        (
            200,
            "",
            &*Box::leak(format!("[{PAYMENT}]").into_boxed_str()),
        ),
    ])
    .await;
    let g = fast(Gateway::new(&url, "k"));
    let all = g
        .list_payments(&ListPayments::default())
        .collect()
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    let seen = server.await.unwrap();
    assert!(seen[1].starts_with("GET /v1/payments?cursor=c1"));
}

#[tokio::test]
async fn dispute_filter_is_sent_and_dispute_fields_decode() {
    let body: &'static str = r#"[{"id":"p1","reference":"r","amount":1,"currency":"EUR","status":"paid","pay_url":"u","disputed":true,"dispute_status":"open"},{"id":"p2","reference":"r","amount":1,"currency":"EUR","status":"paid","pay_url":"u"}]"#;
    let (url, server) = scripted_server(vec![(200, "", body)]).await;
    let g = fast(Gateway::new(&url, "k"));
    let all = g
        .list_payments(&ListPayments {
            dispute_status: Some("open".into()),
            ..Default::default()
        })
        .collect()
        .await
        .unwrap();
    assert!(all[0].disputed);
    assert_eq!(all[0].dispute_status.as_deref(), Some("open"));
    assert!(!all[1].disputed);
    assert_eq!(all[1].dispute_status, None);
    let seen = server.await.unwrap();
    assert!(seen[0].starts_with("GET /v1/payments?dispute_status=open"));
}

#[tokio::test]
async fn import_saved_method_posts_the_card_and_decodes_the_view() {
    let reply = r#"{"id":9,"customer_ref":"c","provider_id":3,"brand":"visa","last4":"4242","exp_month":12,"exp_year":2030}"#;
    let (url, server) = scripted_server(vec![(200, "", reply)]).await;
    let g = fast(Gateway::new(&url, "k"));
    let saved = g
        .import_saved_method(&ImportSavedMethod {
            customer_ref: "c".into(),
            provider_id: 3,
            external_customer_id: "cus_1".into(),
            external_id: "pm_1".into(),
            brand: Some("visa".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!((saved.id, saved.provider_id), (9, 3));
    assert_eq!(saved.last4.as_deref(), Some("4242"));
    let seen = server.await.unwrap();
    assert!(seen[0].starts_with("POST /v1/saved-methods "));
    let body: Value = serde_json::from_str(seen[0].split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"customer_ref": "c", "provider_id": 3, "external_customer_id": "cus_1", "external_id": "pm_1", "brand": "visa"})
    );
}

#[tokio::test]
async fn import_saved_method_surfaces_a_forbidden_scope() {
    let body = r#"{"error":"x","error_detail":{"code":"insufficient_scope","message":"x"}}"#;
    let (url, server) = scripted_server(vec![(403, "", body)]).await;
    let g = fast(Gateway::new(&url, "k"));
    let err = g
        .import_saved_method(&ImportSavedMethod::default())
        .await
        .unwrap_err();
    assert_eq!(err.status(), Some(403));
    assert_eq!(err.code(), Some("insufficient_scope"));
    assert_eq!(server.await.unwrap().len(), 1);
}

#[tokio::test]
async fn line_items_are_serialised_as_the_api_schema_says() {
    let stored = r#"{"id":"p1","reference":"r","amount":1230,"currency":"EUR","status":"pending","pay_url":"u","line_items":[{"name":"Widget","quantity":2,"unit_amount":500}]}"#;
    let (url, server) = scripted_server(vec![(201, "", stored)]).await;
    let g = fast(Gateway::new(&url, "k"));
    let mut input = CreatePayment::new(0, "EUR");
    input.line_items = Some(vec![
        LineItemInput {
            quantity: Some(2),
            tax_rate: Some(23.0),
            sku: Some("sku-1".into()),
            description: Some("d".into()),
            ..LineItemInput::new("Widget", 500)
        },
        LineItemInput {
            tax_amount: Some(7),
            ..LineItemInput::new("Plain", 100)
        },
    ]);
    let created = g.create_payment(&input).await.unwrap();
    assert_eq!(created.line_items[0]["name"], "Widget");
    let seen = server.await.unwrap();
    let body: Value = serde_json::from_str(seen[0].split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(
        body["line_items"],
        serde_json::json!([
            {"name": "Widget", "description": "d", "quantity": 2, "unit_amount": 500, "tax_rate": 23.0, "sku": "sku-1"},
            {"name": "Plain", "unit_amount": 100, "tax_amount": 7}
        ])
    );
    let plain = serde_json::to_value(CreatePayment::new(1, "EUR")).unwrap();
    assert!(plain.get("line_items").is_none());
}

#[test]
fn attempt_received_event_parses_into_a_deposit() {
    let body = serde_json::json!({
        "id": "evt_1",
        "type": "attempt.received",
        "created": 1_700_000_000,
        "data": {
            "payment": {"id": "abc", "status": "pending"},
            "detail": {
                "attempt_id": 7,
                "method": "onchain",
                "txid": "deadbeef",
                "reference": "deadbeef:0",
                "amount": 250_000
            }
        }
    });
    let deposit = ReceivedDeposit::from_event(&body).unwrap();
    assert_eq!(deposit.attempt_id, 7);
    assert_eq!(deposit.method, "onchain");
    assert_eq!(deposit.txid, "deadbeef");
    assert_eq!(deposit.reference, "deadbeef:0");
    assert_eq!(deposit.amount, 250_000);
    let paid = serde_json::json!({"type": "payment.paid", "data": {"detail": {}}});
    assert!(ReceivedDeposit::from_event(&paid).is_none());
}

const PLAN: &str = r#"{"id":4,"name":"Pro","description":null,"amount":1500,"currency":"EUR","interval":"month","interval_count":1,"trial_days":0,"grace_days":3,"active":true,"created":"2026-01-01T00:00:00Z"}"#;
const SUBSCRIPTION: &str = r#"{"id":7,"customer_ref":"c","plan_id":4,"saved_method_id":2,"status":"active","current_period_start":"2026-01-01T00:00:00Z","current_period_end":"2026-02-01T00:00:00Z","trial_end":null,"next_charge":null,"cancel_at_period_end":false,"credit":0,"paused_at":null,"cancelled_at":null,"cancel_reason":null,"created":"2026-01-01T00:00:00Z","payment_id":null,"pay_url":null,"periods":[]}"#;
const SUBSCRIPTION_LIST: &str = concat!(
    "[",
    r#"{"id":7,"customer_ref":"c","plan_id":4,"status":"active","current_period_start":"2026-01-01T00:00:00Z","current_period_end":"2026-02-01T00:00:00Z","created":"2026-01-01T00:00:00Z"}"#,
    "]"
);

fn request_line(raw: &str) -> String {
    raw.lines()
        .next()
        .unwrap()
        .trim_end_matches(" HTTP/1.1")
        .to_string()
}

fn request_body(raw: &str) -> Value {
    serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap()
}

fn has_header(raw: &str, name: &str) -> bool {
    raw.lines().any(|l| l.to_lowercase().starts_with(name))
}

#[tokio::test]
async fn plan_methods_use_the_plan_paths_and_bodies() {
    let (url, server) =
        scripted_server(vec![(201, "", PLAN), (200, "", PLAN), (200, "", PLAN)]).await;
    let g = fast(Gateway::new(&url, "k"));
    let plan = g
        .create_plan_with_key(&CreatePlan::new("Pro", 1500, "EUR").interval("month"), "k1")
        .await
        .unwrap();
    assert_eq!((plan.id, plan.amount, plan.active), (4, 1500, true));
    g.get_plan(4).await.unwrap();
    g.archive_plan(4).await.unwrap();
    let seen = server.await.unwrap();
    assert_eq!(request_line(&seen[0]), "POST /v1/plans");
    assert!(seen[0].to_lowercase().contains("idempotency-key: k1"));
    assert_eq!(
        request_body(&seen[0]),
        serde_json::json!({"name": "Pro", "amount": 1500, "currency": "EUR", "interval": "month"})
    );
    assert_eq!(request_line(&seen[1]), "GET /v1/plans/4");
    assert_eq!(request_line(&seen[2]), "POST /v1/plans/4/archive");
}

#[tokio::test]
async fn create_calls_send_a_generated_idempotency_key() {
    let (url, server) = scripted_server(vec![(201, "", PLAN), (201, "", SUBSCRIPTION)]).await;
    let g = fast(Gateway::new(&url, "k"));
    g.create_plan(&CreatePlan::new("P", 1, "EUR"))
        .await
        .unwrap();
    g.create_subscription(&CreateSubscription::new("c", 4))
        .await
        .unwrap();
    let seen = server.await.unwrap();
    assert!(has_header(&seen[0], "idempotency-key"));
    assert!(has_header(&seen[1], "idempotency-key"));
}

#[tokio::test]
async fn subscription_methods_use_the_subscription_paths_and_bodies() {
    let (url, server) = scripted_server(vec![(200, "", SUBSCRIPTION); 6]).await;
    let g = fast(Gateway::new(&url, "k"));
    g.create_subscription(&CreateSubscription::new("c", 4).saved_method(2))
        .await
        .unwrap();
    let sub = g.get_subscription(7).await.unwrap();
    assert_eq!(
        (sub.id, sub.status.as_str(), sub.saved_method_id),
        (7, "active", Some(2))
    );
    g.pause_subscription(7).await.unwrap();
    g.resume_subscription(7).await.unwrap();
    g.cancel_subscription(7, true).await.unwrap();
    g.change_plan(7, &ChangePlan::new(5).prorate())
        .await
        .unwrap();
    let seen = server.await.unwrap();
    let lines: Vec<_> = seen.iter().map(|r| request_line(r)).collect();
    assert_eq!(
        lines,
        [
            "POST /v1/subscriptions",
            "GET /v1/subscriptions/7",
            "POST /v1/subscriptions/7/pause",
            "POST /v1/subscriptions/7/resume",
            "POST /v1/subscriptions/7/cancel",
            "POST /v1/subscriptions/7/change-plan",
        ]
    );
    assert_eq!(
        request_body(&seen[0]),
        serde_json::json!({"customer_ref": "c", "plan_id": 4, "saved_method_id": 2})
    );
    assert_eq!(
        request_body(&seen[4]),
        serde_json::json!({"at_period_end": true})
    );
    assert_eq!(
        request_body(&seen[5]),
        serde_json::json!({"plan_id": 5, "proration": "prorate"})
    );
}

#[tokio::test]
async fn cancel_now_sends_an_empty_body() {
    let (url, server) = scripted_server(vec![(200, "", SUBSCRIPTION)]).await;
    let g = fast(Gateway::new(&url, "k"));
    g.cancel_subscription(7, false).await.unwrap();
    let seen = server.await.unwrap();
    assert_eq!(request_body(&seen[0]), serde_json::json!({}));
}

#[tokio::test]
async fn list_subscriptions_filters_and_follows_the_cursor() {
    let (url, server) = scripted_server(vec![
        (200, "x-next-cursor: c1\r\n", SUBSCRIPTION_LIST),
        (200, "", SUBSCRIPTION_LIST),
    ])
    .await;
    let g = fast(Gateway::new(&url, "k"));
    let all = g
        .list_subscriptions(&ListSubscriptions {
            customer_ref: Some("c".into()),
            status: Some("active".into()),
            limit: Some(1),
        })
        .collect()
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    let seen = server.await.unwrap();
    assert_eq!(
        request_line(&seen[0]),
        "GET /v1/subscriptions?customer_ref=c&status=active&limit=1"
    );
    assert!(request_line(&seen[1]).ends_with("&cursor=c1"));
}

#[tokio::test]
async fn balance_and_ledger_use_their_paths_and_filters() {
    let (url, server) = scripted_server(vec![
        (
            200,
            "",
            r#"{"balances":[{"currency":"BTC","available":90,"reserved":10,"total":100}]}"#,
        ),
        (
            200,
            "x-next-cursor: c1\r\n",
            r#"[{"id":2,"transaction_id":1,"account_kind":"tenant_balance","amount":5,"currency":"BTC","transaction_kind":"fee","reference_kind":null,"reference_id":null,"created":"t"}]"#,
        ),
        (
            200,
            "",
            r#"[{"id":1,"transaction_id":1,"account_kind":"tenant_balance","amount":5,"currency":"BTC","transaction_kind":"fee","created":"t"}]"#,
        ),
    ])
    .await;
    let g = fast(Gateway::new(&url, "k"));
    let b = g.get_balance().await.unwrap();
    assert_eq!(
        (
            b.balances[0].available,
            b.balances[0].reserved,
            b.balances[0].total
        ),
        (90, 10, 100)
    );
    let rows = g
        .list_ledger(&ListLedger {
            kind: Some("fee".into()),
            limit: Some(1),
            ..Default::default()
        })
        .collect()
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    let seen = server.await.unwrap();
    assert_eq!(request_line(&seen[0]), "GET /v1/balance");
    assert_eq!(request_line(&seen[1]), "GET /v1/ledger?kind=fee&limit=1");
    assert!(request_line(&seen[2]).ends_with("&cursor=c1"));
}

#[tokio::test]
async fn project_and_rates_use_their_paths() {
    let (url, server) = scripted_server(vec![
        (200, "", r#"{"id":1,"name":"n","customer_receipts":true}"#),
        (200, "", r#"{"btc":{"EUR":1}}"#),
    ])
    .await;
    let g = fast(Gateway::new(&url, "k"));
    let project = g.get_project().await.unwrap();
    assert_eq!(
        (project.id, project.name.as_str(), project.customer_receipts),
        (1, "n", true)
    );
    assert_eq!(g.rates().await.unwrap()["btc"]["EUR"], 1);
    let seen = server.await.unwrap();
    assert_eq!(request_line(&seen[0]), "GET /v1/project");
    assert_eq!(request_line(&seen[1]), "GET /v1/rates");
}

#[tokio::test]
async fn a_missing_plan_surfaces_as_a_404_api_error() {
    let (url, _server) = scripted_server(vec![(404, "", r#"{"error":"not found"}"#)]).await;
    let g = fast(Gateway::new(&url, "k"));
    let err = g.get_plan(99).await.unwrap_err();
    assert!(matches!(err, Error::Api { status: 404, .. }));
}

#[test]
fn webhook_event_types_cover_billing_deposits_and_withdrawals() {
    for t in [
        "subscription.created",
        "subscription.cancelled",
        "invoice.paid",
        "invoice.payment_required",
        "attempt.received",
        "withdrawal.completed",
    ] {
        assert!(WEBHOOK_EVENT_TYPES.contains(&t), "{t}");
    }
}
