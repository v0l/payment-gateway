use super::page::{self, Page};
use super::tenant::{TenantAuth, parse_time};
use super::{ApiError, AppState};
use crate::api_keys::SCOPE_LEDGER_READ;
use crate::ledger::{self, EntryFilter, EntryView};
use axum::Json;
use axum::extract::{Query, State};
use serde::Serialize;
use std::collections::BTreeMap;
use std::collections::HashMap;

#[derive(Serialize)]
pub struct CurrencyBalance {
    pub currency: String,
    pub available: i64,
    pub reserved: i64,
    pub total: i64,
}

#[derive(Serialize)]
pub struct TenantBalance {
    pub balances: Vec<CurrencyBalance>,
}

pub async fn get_balance(
    auth: TenantAuth,
    State(s): State<AppState>,
) -> Result<Json<TenantBalance>, ApiError> {
    let t = auth.require(SCOPE_LEDGER_READ)?;
    let mut by_currency: BTreeMap<String, CurrencyBalance> = BTreeMap::new();
    for b in ledger::balances(s.pool(), t.id).await? {
        let row = by_currency
            .entry(b.currency.clone())
            .or_insert_with(|| CurrencyBalance {
                currency: b.currency.clone(),
                available: 0,
                reserved: 0,
                total: 0,
            });
        match b.kind.as_str() {
            "tenant_balance" => row.available += b.balance,
            "pending_payout" => row.reserved += b.balance,
            _ => {}
        }
    }
    let mut balances: Vec<_> = by_currency.into_values().collect();
    for b in &mut balances {
        b.total = b.available + b.reserved;
    }
    Ok(Json(TenantBalance { balances }))
}

pub async fn list_ledger(
    auth: TenantAuth,
    State(s): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Page<EntryView>, ApiError> {
    let t = auth.require(SCOPE_LEDGER_READ)?;
    let limit = page::limit(q.get("limit"))?;
    let text = |k: &str| q.get(k).filter(|v| !v.is_empty()).cloned();
    let filter = EntryFilter {
        before: page::decode_id(q.get("cursor"))?,
        created_from: parse_time(&q, "created_from")?,
        created_to: parse_time(&q, "created_to")?,
        kind: text("kind"),
        reference_kind: text("reference_kind"),
        reference_id: text("reference_id"),
    };
    let rows = ledger::history_filtered(s.pool(), t.id, &filter, limit + 1).await?;
    Ok(Page::cut(rows, limit, |e| e.id.to_string()))
}
