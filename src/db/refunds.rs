use super::*;

pub async fn insert_refund<'e, E: Executor<'e, Database = MySql>>(
    ex: E,
    payment_id: &PaymentId,
    attempt_id: u64,
    amount: u64,
    charge_amount: u64,
    currency: &str,
    destination: Option<&str>,
) -> Result<u64> {
    let r = sqlx::query(
        "insert into refund (payment_id, attempt_id, amount, charge_amount, currency, destination, status, created) values (?, ?, ?, ?, ?, ?, 'pending', ?)",
    )
    .bind(&payment_id[..])
    .bind(attempt_id)
    .bind(amount)
    .bind(charge_amount)
    .bind(currency)
    .bind(destination)
    .bind(Utc::now())
    .execute(ex)
    .await?;
    Ok(r.last_insert_id())
}

pub async fn set_refund_idempotency<'e, E: Executor<'e, Database = MySql>>(
    ex: E,
    id: u64,
    key: &str,
    request_hash: &str,
) -> Result<()> {
    sqlx::query("update refund set idempotency_key = ?, request_hash = ? where id = ?")
        .bind(key)
        .bind(request_hash)
        .bind(id)
        .execute(ex)
        .await?;
    Ok(())
}

pub async fn refund_by_idempotency<'e, E: Executor<'e, Database = MySql>>(
    ex: E,
    payment_id: &PaymentId,
    key: &str,
) -> Result<Option<(u64, Option<String>)>> {
    Ok(sqlx::query_as(
        "select id, request_hash from refund where payment_id = ? and idempotency_key = ?",
    )
    .bind(&payment_id[..])
    .bind(key)
    .fetch_optional(ex)
    .await?)
}

pub async fn finish_refund<'e, E: Executor<'e, Database = MySql>>(
    ex: E,
    id: u64,
    status: &str,
    external_id: Option<&str>,
    error: Option<&str>,
) -> Result<()> {
    sqlx::query("update refund set status = ?, external_id = ?, error = ? where id = ?")
        .bind(status)
        .bind(external_id)
        .bind(error)
        .bind(id)
        .execute(ex)
        .await?;
    Ok(())
}

pub async fn refunds_for_payment<'e, E: Executor<'e, Database = MySql>>(
    ex: E,
    id: &PaymentId,
) -> Result<Vec<RefundRow>> {
    Ok(sqlx::query_as(&format!(
        "select {REFUND_COLS} from refund where payment_id = ? order by id"
    ))
    .bind(&id[..])
    .fetch_all(ex)
    .await?)
}

pub async fn get_refund<'e, E: Executor<'e, Database = MySql>>(
    ex: E,
    id: u64,
) -> Result<Option<RefundRow>> {
    Ok(
        sqlx::query_as(&format!("select {REFUND_COLS} from refund where id = ?"))
            .bind(id)
            .fetch_optional(ex)
            .await?,
    )
}

pub async fn list_refunds_page(
    pool: &MySqlPool,
    tenant_id: u64,
    after: Option<u64>,
    payment: Option<&PaymentId>,
    status: Option<&str>,
    limit: u32,
) -> Result<Vec<RefundRow>> {
    let mut sql = String::from(
        "select r.id, r.payment_id, r.attempt_id, r.amount, r.charge_amount, r.currency, r.destination, r.status, r.external_id, r.error, r.created from refund r join payment p on p.id = r.payment_id where p.tenant_id = ?",
    );
    if after.is_some() {
        sql.push_str(" and r.id < ?");
    }
    if payment.is_some() {
        sql.push_str(" and r.payment_id = ?");
    }
    if status.is_some() {
        sql.push_str(" and r.status = ?");
    }
    sql.push_str(" order by r.id desc limit ?");
    let mut q = sqlx::query_as(&sql).bind(tenant_id);
    if let Some(a) = after {
        q = q.bind(a);
    }
    if let Some(p) = payment {
        q = q.bind(p.to_vec());
    }
    if let Some(s) = status {
        q = q.bind(s);
    }
    Ok(q.bind(limit + 1).fetch_all(pool).await?)
}
