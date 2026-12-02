use hmac::{Hmac, Mac};
use sha2::Sha256;

pub fn verify_webhook(secrets: &[&str], header: &str, body: &str, now: i64, tolerance: i64) -> bool {
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", v)) => timestamp = v.parse::<i64>().ok(),
            Some(("v1", v)) => signatures.extend(hex::decode(v).ok()),
            _ => {}
        }
    }
    let Some(timestamp) = timestamp else {
        return false;
    };
    if signatures.is_empty() || (now - timestamp).abs() > tolerance {
        return false;
    }
    secrets.iter().any(|secret| {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac accepts any key length");
        mac.update(format!("{timestamp}.{body}").as_bytes());
        let expected = mac.finalize().into_bytes();
        signatures.iter().any(|given| given.as_slice() == expected.as_slice())
    })
}
