use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use sqlx::MySqlPool;

pub const KINDS: [&str; 2] = ["backup", "restore_drill"];
pub const STATUSES: [&str; 2] = ["ok", "failed"];
pub const FAILURE_WINDOW_DAYS: i64 = 7;
pub const DETAIL_MAX: usize = 255;
pub const STALE_ALERT_KIND: &str = "backup_stale";
pub const STALE_ALERT_INTERVAL_SECS: i64 = 86_400;
pub const DEFAULT_MAX_AGE_HOURS: u64 = 36;

pub struct NewRun<'a> {
    pub kind: &'a str,
    pub status: &'a str,
    pub started: DateTime<Utc>,
    pub finished: DateTime<Utc>,
    pub size_bytes: Option<u64>,
    pub detail: Option<&'a str>,
}

pub struct LastOk {
    pub finished: DateTime<Utc>,
    pub size_bytes: Option<u64>,
}

pub fn clean_detail(raw: &str) -> String {
    let cleaned = crate::logsafe::clean(raw);
    cleaned.chars().take(DETAIL_MAX).collect()
}

pub async fn insert(pool: &MySqlPool, run: &NewRun<'_>) -> Result<u64> {
    let res = sqlx::query(
        "insert into ops_run (kind, status, started, finished, size_bytes, detail) values (?, ?, ?, ?, ?, ?)",
    )
    .bind(run.kind)
    .bind(run.status)
    .bind(run.started)
    .bind(run.finished)
    .bind(run.size_bytes)
    .bind(run.detail)
    .execute(pool)
    .await?;
    Ok(res.last_insert_id())
}

pub async fn last_ok(pool: &MySqlPool, kind: &str) -> Result<Option<LastOk>> {
    let row: Option<(DateTime<Utc>, Option<u64>)> = sqlx::query_as(
        "select finished, size_bytes from ops_run where kind = ? and status = 'ok' order by finished desc, id desc limit 1",
    )
    .bind(kind)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(finished, size_bytes)| LastOk {
        finished,
        size_bytes,
    }))
}

pub async fn failures(pool: &MySqlPool, kind: &str, now: DateTime<Utc>) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "select count(*) from ops_run where kind = ? and status = 'failed' and finished >= ?",
    )
    .bind(kind)
    .bind(now - Duration::days(FAILURE_WINDOW_DAYS))
    .fetch_one(pool)
    .await?)
}

pub async fn any_backup(pool: &MySqlPool) -> Result<bool> {
    let n: i64 = sqlx::query_scalar("select count(*) from ops_run where kind = 'backup'")
        .fetch_one(pool)
        .await?;
    Ok(n > 0)
}

pub struct Stale {
    pub since: Option<DateTime<Utc>>,
    pub message: String,
}

pub async fn stale_backup(
    pool: &MySqlPool,
    now: DateTime<Utc>,
    max_age_hours: u64,
) -> Result<Option<Stale>> {
    let limit = Duration::hours(max_age_hours as i64);
    match last_ok(pool, "backup").await? {
        Some(ok) if now - ok.finished > limit => Ok(Some(Stale {
            since: Some(ok.finished),
            message: format!(
                "last good backup finished {} hours ago, limit is {max_age_hours}",
                (now - ok.finished).num_hours()
            ),
        })),
        Some(_) => Ok(None),
        None if any_backup(pool).await? => Ok(Some(Stale {
            since: None,
            message: "no backup has ever finished ok".into(),
        })),
        None => Ok(None),
    }
}
