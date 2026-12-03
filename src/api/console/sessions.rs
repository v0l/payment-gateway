use super::*;
use crate::sessions;

#[derive(Serialize)]
struct SessionView {
    id: u64,
    created: DateTime<Utc>,
    last_seen: Option<DateTime<Utc>>,
    ip: Option<String>,
    user_agent: Option<String>,
    current: bool,
}

pub(super) async fn list_sessions(sess: Session, State(s): State<AppState>) -> ApiResult<Value> {
    let rows = sessions::list(s.pool(), sess.account.id).await?;
    let views: Vec<SessionView> = rows
        .into_iter()
        .map(|r| SessionView {
            current: r.id == sess.session.id,
            id: r.id,
            created: r.created,
            last_seen: r.last_seen,
            ip: r.ip,
            user_agent: r.user_agent,
        })
        .collect();
    Ok(Json(json!({"sessions": views})))
}

pub(super) async fn revoke_session(
    sess: Session,
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<u64>,
) -> ApiResult<Value> {
    if !sessions::revoke(s.pool(), sess.account.id, id).await? {
        return Err(ApiError::not_found());
    }
    sess.event(Action::SessionRevoked)
        .target("account", sess.account.id)
        .details(json!({"count": 1}))
        .record(s.pool(), &Origin::from_headers(&headers))
        .await;
    Ok(Json(json!({"revoked": 1})))
}

pub(super) async fn revoke_other_sessions(
    sess: Session,
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Value> {
    let count = accounts::delete_other_sessions(s.pool(), sess.account.id, sess.session.id).await?;
    sess.event(Action::SessionsRevokedOthers)
        .target("account", sess.account.id)
        .details(json!({"count": count}))
        .record(s.pool(), &Origin::from_headers(&headers))
        .await;
    Ok(Json(json!({"revoked": count})))
}
