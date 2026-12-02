use payment_gateway::service::webhook_signature;
use serde_json::json;

fn main() {
    let cases = [
        (
            "whsec_test_secret",
            1700000000i64,
            r#"{"id":"evt_1","type":"payment.paid","created":1700000000,"data":{"payment":{"id":"abc","amount":1000,"currency":"EUR"}}}"#,
        ),
        (
            "another-secret-value",
            1700000500i64,
            r#"{"id":"evt_2","type":"refund.completed","data":{}}"#,
        ),
        (
            "whsec_test_secret",
            1800000000i64,
            "{\"description\":\"caf\u{e9} \u{26a1} \\\"quoted\\\"\",\"line\":\"a\\nb\"}",
        ),
        ("whsec_test_secret", 1700000000i64, ""),
    ];
    let vectors: Vec<_> = cases
        .iter()
        .map(|(secret, ts, body)| {
            let sig = webhook_signature(secret, *ts, body);
            json!({
                "secret": secret,
                "timestamp": ts,
                "body": body,
                "signature": sig,
                "header": format!("t={ts},v1={sig}"),
            })
        })
        .collect();
    let overlap_body = r#"{"id":"evt_3","type":"payment.paid","data":{}}"#;
    let overlap_ts = 1700001000i64;
    let overlap_secrets = ["whsec_new_secret", "whsec_old_secret"];
    let overlap_sigs: Vec<String> = overlap_secrets
        .iter()
        .map(|s| webhook_signature(s, overlap_ts, overlap_body))
        .collect();
    let overlap_header = format!(
        "t={overlap_ts},{}",
        overlap_sigs
            .iter()
            .map(|s| format!("v1={s}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let overlap = json!([{
        "secrets": overlap_secrets,
        "timestamp": overlap_ts,
        "body": overlap_body,
        "signatures": overlap_sigs,
        "header": overlap_header,
    }]);
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({ "header": "x-gateway-signature", "vectors": vectors, "overlap_vectors": overlap })
        )
        .unwrap()
    );
}
