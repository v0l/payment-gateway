use crate::accounts::random_token;
use crate::crypto::hash_api_key;
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use sqlx::{Executor, FromRow, MySql, MySqlPool};
use subtle::ConstantTimeEq;

pub const TOKEN_MINUTES: i64 = 60;

#[derive(Debug, Clone, FromRow)]
pub struct SignupRequestRow {
    pub id: u64,
    pub email: String,
    pub token_hash: String,
    pub expires: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
}

pub async fn issue(pool: &MySqlPool, email: &str) -> Result<String> {
    let token = random_token();
    let now = Utc::now();
    sqlx::query("update signup_request set used_at = ? where email = ? and used_at is null")
        .bind(now)
        .bind(email)
        .execute(pool)
        .await?;
    sqlx::query(
        "insert into signup_request (email, token_hash, created, expires) values (?, ?, ?, ?)",
    )
    .bind(email)
    .bind(hash_api_key(&token))
    .bind(now)
    .bind(now + Duration::minutes(TOKEN_MINUTES))
    .execute(pool)
    .await?;
    Ok(token)
}

pub async fn find_valid<'e, E: Executor<'e, Database = MySql>>(
    ex: E,
    token: &str,
) -> Result<Option<SignupRequestRow>> {
    let presented = hash_api_key(token);
    let row: Option<SignupRequestRow> = sqlx::query_as(
        "select id, email, token_hash, expires, used_at from signup_request where token_hash = ?",
    )
    .bind(&presented)
    .fetch_optional(ex)
    .await?;
    Ok(row.filter(|r| {
        bool::from(r.token_hash.as_bytes().ct_eq(presented.as_bytes()))
            && r.used_at.is_none()
            && r.expires > Utc::now()
    }))
}

pub async fn consume<'e, E: Executor<'e, Database = MySql>>(ex: E, id: u64) -> Result<bool> {
    let r = sqlx::query(
        "update signup_request set used_at = ? where id = ? and used_at is null and expires > ?",
    )
    .bind(Utc::now())
    .bind(id)
    .bind(Utc::now())
    .execute(ex)
    .await?;
    Ok(r.rows_affected() == 1)
}
