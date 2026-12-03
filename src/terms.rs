use crate::audit::Origin;
use anyhow::Result;
use chrono::Utc;
use sqlx::{Executor, MySql, MySqlPool};
use std::collections::HashMap;

pub async fn record<'e, E: Executor<'e, Database = MySql>>(
    ex: E,
    account_id: u64,
    version: &str,
    origin: &Origin,
) -> Result<()> {
    sqlx::query(
        "insert into terms_acceptance (account_id, version, accepted_at, ip, user_agent) values (?, ?, ?, ?, ?)",
    )
    .bind(account_id)
    .bind(version)
    .bind(Utc::now())
    .bind(origin.ip.as_deref().map(|s| s.chars().take(64).collect::<String>()))
    .bind(
        origin
            .user_agent
            .as_deref()
            .map(|s| s.chars().take(255).collect::<String>()),
    )
    .execute(ex)
    .await?;
    Ok(())
}

pub async fn latest_version(pool: &MySqlPool, account_id: u64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select version from terms_acceptance where account_id = ? order by id desc limit 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?)
}

pub async fn latest_versions(pool: &MySqlPool) -> Result<HashMap<u64, String>> {
    let rows: Vec<(u64, String)> = sqlx::query_as(
        "select account_id, version from terms_acceptance where id in (select max(id) from terms_acceptance group by account_id)",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn required(pool: &MySqlPool, current: Option<&str>, account_id: u64) -> Result<bool> {
    let Some(current) = current else {
        return Ok(false);
    };
    Ok(latest_version(pool, account_id).await?.as_deref() != Some(current))
}
