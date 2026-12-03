use super::admin::AdminAuth;
use super::{ApiError, ApiResult, AppState};
use crate::audit::{Action, Actor, Event, Origin};
use crate::ops::runs::{self, NewRun};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::{Json, Router, routing::post};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn router() -> Router<AppState> {
    Router::new().route("/ops-runs", post(record))
}

#[derive(Deserialize)]
struct Body {
    kind: String,
    status: String,
    #[serde(default)]
    size_bytes: Option<u64>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    started: Option<DateTime<Utc>>,
}

async fn record(
    _: AdminAuth,
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Body>,
) -> ApiResult<Value> {
    if !runs::KINDS.contains(&body.kind.as_str()) {
        return Err(ApiError::bad_request("kind must be backup or restore_drill").with_field("kind"));
    }
    if !runs::STATUSES.contains(&body.status.as_str()) {
        return Err(ApiError::bad_request("status must be ok or failed").with_field("status"));
    }
    let finished = s.service.clock.now();
    let started = body.started.filter(|t| *t <= finished).unwrap_or(finished);
    let mut detail = body.detail.as_deref().map(runs::clean_detail);
    if let Some(d) = detail.as_mut()
        && !s.admin_token.is_empty()
    {
        *d = d.replace(&s.admin_token, "[redacted]");
    }
    let id = runs::insert(
        s.pool(),
        &NewRun {
            kind: &body.kind,
            status: &body.status,
            started,
            finished,
            size_bytes: body.size_bytes,
            detail: detail.as_deref(),
        },
    )
    .await?;
    Event::new(Action::OpsRunRecorded, Actor::System)
        .target("ops_run", id)
        .details(json!({"kind": body.kind, "status": body.status}))
        .record(s.pool(), &Origin::from_headers(&headers))
        .await;
    Ok(Json(json!({"id": id})))
}
