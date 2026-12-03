use super::*;
use crate::treasury::{self, RunView};

#[derive(Serialize)]
pub(super) struct TreasuryPage {
    latest: Option<RunView>,
    liabilities: i64,
    tenant_balances: i64,
    pending_payouts: i64,
    fees_earned: i64,
    assets: Option<i64>,
    difference: Option<i64>,
    tolerance_msat: u64,
    tenants: Vec<treasury::TenantLine>,
    runs: Vec<RunView>,
    wallets: Value,
    stuck: Vec<treasury::StuckItem>,
}

async fn stale_backup(s: &AppState) -> Result<Option<crate::ops::runs::Stale>, ApiError> {
    Ok(crate::ops::runs::stale_backup(
        s.pool(),
        s.service.clock.now(),
        s.service.treasury.backup_max_age_hours(),
    )
    .await?)
}

pub(super) async fn admin_treasury(
    sess: Session,
    State(s): State<AppState>,
) -> ApiResult<TreasuryPage> {
    sess.operator(&s)?;
    let totals = treasury::totals(s.pool()).await?;
    let latest = treasury::latest_run(s.pool()).await?;
    let details = treasury::latest_details(s.pool()).await?;
    let now = s.service.clock.now();
    let mut stuck =
        treasury::find_stuck(s.pool(), now, crate::service::UNCONFIRMED_GRACE_SECS).await?;
    if let Some(stale) = stale_backup(&s).await? {
        stuck.push(treasury::StuckItem {
            kind: treasury::StuckKind::BackupStale,
            tenant_id: 0,
            reference: stale.message,
            since: stale.since.unwrap_or(now),
            link: "#/treasury".into(),
        });
    }
    Ok(Json(TreasuryPage {
        assets: latest.as_ref().map(|r| r.assets),
        difference: latest.as_ref().map(|r| r.difference),
        latest: latest.map(RunView::from),
        liabilities: totals.liabilities,
        tenant_balances: totals.tenant_balances,
        pending_payouts: totals.pending_payouts,
        fees_earned: totals.platform_fees,
        tolerance_msat: s.service.treasury.tolerance_msat(),
        tenants: treasury::tenant_lines(s.pool()).await?,
        runs: treasury::list_runs(s.pool(), 50)
            .await?
            .into_iter()
            .map(RunView::from)
            .collect(),
        wallets: details
            .and_then(|d| d.get("wallets").cloned())
            .unwrap_or(json!([])),
        stuck,
    }))
}

pub(super) async fn admin_treasury_run(
    sess: Session,
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<RunView> {
    sess.operator(&s)?;
    let run = s.service.run_reconciliation("manual").await?;
    sess.event(Action::TreasuryReconciled)
        .details(json!({"run": run.id, "status": run.status}))
        .record(s.pool(), &Origin::from_headers(&headers))
        .await;
    Ok(Json(run.into()))
}

pub(super) async fn admin_treasury_banner(
    sess: Session,
    State(s): State<AppState>,
) -> ApiResult<Value> {
    sess.operator(&s)?;
    let mut alerts = treasury::latest_run(s.pool())
        .await?
        .map(|r| r.alert_list())
        .unwrap_or_default();
    if let Some(stale) = stale_backup(&s).await? {
        alerts.push(format!("Backup: {}", stale.message));
    }
    Ok(Json(json!({"alerts": alerts})))
}
