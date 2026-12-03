use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use sqlx::{FromRow, MySqlPool};

pub const MAX_SESSIONS: i64 = 10;
pub const TOUCH_INTERVAL_SECS: i64 = 60;

#[derive(Debug, Clone, FromRow)]
pub struct SessionInfo {
    pub id: u64,
    pub created: DateTime<Utc>,
    pub last_seen: Option<DateTime<Utc>>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

pub async fn touch(pool: &MySqlPool, id: u64) -> Result<()> {
    let now = Utc::now();
    sqlx::query(
        "update account_session set last_seen = ? where id = ? and (last_seen is null or last_seen < ?)",
    )
    .bind(now)
    .bind(id)
    .bind(now - Duration::seconds(TOUCH_INTERVAL_SECS))
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn enforce_cap(pool: &MySqlPool, account_id: u64) -> Result<()> {
    sqlx::query(
        "delete from account_session where account_id = ? and id not in (
            select id from (select id from account_session where account_id = ? order by id desc limit ?) newest
        )",
    )
    .bind(account_id)
    .bind(account_id)
    .bind(MAX_SESSIONS)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list(pool: &MySqlPool, account_id: u64) -> Result<Vec<SessionInfo>> {
    Ok(sqlx::query_as(
        "select id, created, last_seen, ip, user_agent from account_session where account_id = ? and expires > ? order by id desc",
    )
    .bind(account_id)
    .bind(Utc::now())
    .fetch_all(pool)
    .await?)
}

pub async fn revoke(pool: &MySqlPool, account_id: u64, id: u64) -> Result<bool> {
    let done = sqlx::query("delete from account_session where id = ? and account_id = ?")
        .bind(id)
        .bind(account_id)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}
