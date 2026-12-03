mod common;
use axum::http::StatusCode;
use common::*;
use payment_gateway::accounts;
use serde_json::{Value, json};

async fn post_run(h: &Harness, body: Value) -> (StatusCode, Value) {
    call(&h.app, "POST", "/admin/ops-runs", Some(ADMIN), body).await
}

async fn metrics(h: &Harness) -> std::collections::HashMap<String, f64> {
    let r = send(&h.app, "GET", "/metrics", Some(ADMIN), &[], Value::Null).await;
    assert_eq!(r.status, StatusCode::OK);
    r.text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (k, v) = l.rsplit_once(' ')?;
            Some((k.to_string(), v.parse().ok()?))
        })
        .collect()
}

async fn operator(h: &Harness, email: &str) {
    let hash = accounts::hash_password("correct horse battery").unwrap();
    accounts::insert_account(&h.pool, email, &hash, true)
        .await
        .unwrap();
}

async fn banner(h: &Harness) -> Vec<String> {
    let r = send(
        &h.app,
        "POST",
        "/console/api/login",
        None,
        &[],
        json!({"email": "ops@example.com", "password": "correct horse battery"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let cookie = r.headers["set-cookie"].to_str().unwrap();
    let cookie = cookie.split(';').next().unwrap().to_string();
    let r = send(
        &h.app,
        "GET",
        "/console/api/admin/treasury/banner",
        None,
        &[("cookie", cookie.as_str())],
        Value::Null,
    )
    .await;
    r.json["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn ok_backup_moves_the_timestamp_and_a_failed_one_only_counts() {
    let clock = ManualClock::at(2030, 1, 1);
    let h = harness_with_clock(clock.clone()).await;
    let (s, r) = post_run(
        &h,
        json!({"kind": "backup", "status": "ok", "size_bytes": 4096, "detail": "restic"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let first = metrics(&h).await;
    let stamp = first["gateway_last_backup_timestamp_seconds"];
    assert_eq!(first["gateway_last_backup_size_bytes"], 4096.0);
    assert_eq!(first["gateway_ops_run_failures{kind=\"backup\"}"], 0.0);

    clock.advance_secs(3600);
    let (s, _) = post_run(
        &h,
        json!({"kind": "backup", "status": "failed", "detail": "dump failed"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let second = metrics(&h).await;
    assert_eq!(second["gateway_last_backup_timestamp_seconds"], stamp);
    assert_eq!(second["gateway_ops_run_failures{kind=\"backup\"}"], 1.0);
    assert!(!second.contains_key("gateway_last_restore_drill_timestamp_seconds"));

    let (s, _) = post_run(&h, json!({"kind": "restore_drill", "status": "ok"})).await;
    assert_eq!(s, StatusCode::OK);
    let third = metrics(&h).await;
    assert!(third["gateway_last_restore_drill_timestamp_seconds"] > stamp);

    clock.advance_days(8);
    let later = metrics(&h).await;
    assert_eq!(later["gateway_ops_run_failures{kind=\"backup\"}"], 0.0);
}

#[tokio::test]
async fn ops_runs_refuse_bad_tokens_tenant_keys_and_bad_bodies() {
    let h = harness().await;
    let t = tenant(&h).await;
    let body = json!({"kind": "backup", "status": "ok"});
    for token in [Some("wrong"), None, Some(t.key.as_str())] {
        let (s, _) = call(&h.app, "POST", "/admin/ops-runs", token, body.clone()).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    for bad in [
        json!({"kind": "nightly", "status": "ok"}),
        json!({"kind": "backup", "status": "maybe"}),
    ] {
        let (s, _) = post_run(&h, bad).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }
    let n: i64 = sqlx::query_scalar("select count(*) from ops_run")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn detail_never_stores_the_admin_token_or_control_characters() {
    let h = harness().await;
    let long = "x".repeat(600);
    let (s, _) = post_run(
        &h,
        json!({"kind": "backup", "status": "failed", "detail": format!("curl {ADMIN} failed\nnext {long}")}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let detail: String = sqlx::query_scalar("select detail from ops_run")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert!(!detail.contains(ADMIN));
    assert!(!detail.contains('\n'));
    assert!(detail.len() <= 255);
}

#[tokio::test]
async fn posting_a_run_is_audited_as_system() {
    let h = harness().await;
    post_run(&h, json!({"kind": "restore_drill", "status": "ok"})).await;
    let (actor, action): (String, String) = sqlx::query_as(
        "select actor_kind, action from audit_event where action = 'ops_run.recorded'",
    )
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(actor, "system");
    assert_eq!(action, "ops_run.recorded");
}

#[tokio::test]
async fn stale_backup_shows_a_banner_and_mails_once_a_day() {
    let clock = ManualClock::at(2030, 1, 1);
    let h = harness_with_clock_and_mail(clock.clone()).await;
    operator(&h, "ops@example.com").await;

    assert!(h.service.check_backup_freshness().await.unwrap().is_none());
    post_run(&h, json!({"kind": "backup", "status": "ok"})).await;
    clock.advance_secs(35 * 3600);
    assert!(h.service.check_backup_freshness().await.unwrap().is_none());
    assert!(banner(&h).await.is_empty());
    assert!(h.mailer.sent().is_empty());

    clock.advance_secs(2 * 3600);
    assert!(h.service.check_backup_freshness().await.unwrap().is_some());
    let alerts = banner(&h).await;
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].contains("last good backup"));
    let mails = h.mailer.wait_for(1).await;
    assert_eq!(mails[0].to, "ops@example.com");
    assert!(mails[0].subject.contains("Backup alert"));

    for _ in 0..3 {
        clock.advance_secs(3600);
        h.service.check_backup_freshness().await.unwrap();
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(h.mailer.sent().len(), 1);

    clock.advance_secs(24 * 3600);
    h.service.check_backup_freshness().await.unwrap();
    h.mailer.wait_for(2).await;

    post_run(&h, json!({"kind": "backup", "status": "ok"})).await;
    assert!(banner(&h).await.is_empty());
}

#[tokio::test]
async fn failed_only_history_counts_as_stale() {
    let h = harness().await;
    post_run(&h, json!({"kind": "backup", "status": "failed"})).await;
    assert!(h.service.check_backup_freshness().await.unwrap().is_some());
}

#[tokio::test]
async fn max_age_is_configurable() {
    let clock = ManualClock::at(2030, 1, 1);
    let h = harness_with_clock(clock.clone()).await;
    h.service.treasury.set_backup_max_age_hours(2);
    post_run(&h, json!({"kind": "backup", "status": "ok"})).await;
    clock.advance_secs(3 * 3600);
    assert!(h.service.check_backup_freshness().await.unwrap().is_some());
}

#[test]
fn app_code_never_updates_or_deletes_ops_runs() {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    walk(std::path::Path::new("src"), &mut files);
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap().to_lowercase();
        for banned in [
            "update ops_run",
            "delete from ops_run",
            "truncate table ops_run",
            "drop table ops_run",
        ] {
            assert!(!text.contains(banned), "{} contains {banned}", f.display());
        }
    }
}
