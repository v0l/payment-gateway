use super::*;
use crate::mailer::templates;
use crate::signup_requests;
use sqlx::{MySql, Transaction};

fn open_only(s: &AppState) -> Result<(), ApiError> {
    if s.open_signup {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

pub(super) async fn signup_status(State(s): State<AppState>) -> ApiResult<Value> {
    Ok(Json(json!({"open": s.open_signup})))
}

#[derive(Deserialize)]
pub(super) struct SignupRequest {
    email: String,
}

async fn send_signup_link(s: AppState, email: String, origin: Origin) {
    let result: anyhow::Result<()> = async {
        if accounts::account_by_email(s.pool(), &email)
            .await?
            .is_some()
        {
            return Ok(());
        }
        let token = signup_requests::issue(s.pool(), &email).await?;
        let link = format!("{}/console/signup/{token}", s.service.public_url);
        s.service.send_mail(templates::signup_link(&email, &link));
        Event::new(Action::SignupRequested, Actor::System)
            .target("email", &email)
            .record(s.pool(), &origin)
            .await;
        Ok(())
    }
    .await;
    if let Err(e) = result {
        log::error!("signup request failed: {e:#}");
    }
}

pub(super) async fn request_signup(
    State(s): State<AppState>,
    headers: HeaderMap,
    Json(r): Json<SignupRequest>,
) -> ApiResult<Value> {
    open_only(&s)?;
    let email = accounts::normalize_email(&r.email)
        .ok_or_else(|| ApiError::bad_request("enter a valid email address").with_field("email"))?;
    if let Err(secs) = s.rate_limits.signup_request_email.check(&email) {
        return Err(ApiError::rate_limited(secs));
    }
    if s.service.mailer.enabled() {
        tokio::spawn(send_signup_link(
            s.clone(),
            email,
            Origin::from_headers(&headers),
        ));
    }
    Ok(Json(json!({"ok": true})))
}

pub(super) async fn signup_info(
    State(s): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<Value> {
    open_only(&s)?;
    let request = signup_requests::find_valid(s.pool(), &token)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(
        json!({"email": request.email, "terms_version": s.terms_version}),
    ))
}

pub(super) async fn complete(
    s: &AppState,
    headers: &HeaderMap,
    mut tx: Transaction<'static, MySql>,
    request: signup_requests::SignupRequestRow,
    claimed_email: Option<&str>,
    password_hash: &str,
) -> Result<Response, ApiError> {
    if let Some(claimed) = claimed_email
        && accounts::normalize_email(claimed).as_deref() != Some(request.email.as_str())
    {
        return Err(ApiError::not_found());
    }
    if !signup_requests::consume(&mut *tx, request.id).await? {
        return Err(ApiError::not_found());
    }
    if accounts::account_by_email(s.pool(), &request.email)
        .await?
        .is_some()
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "an account with this email already exists".into(),
        ));
    }
    let account_id =
        accounts::insert_self_serve_account(&mut *tx, &request.email, password_hash).await?;
    let key = new_api_key();
    let secret = new_webhook_secret();
    let sealed = s.service.sealer.seal(secret.as_bytes())?;
    let project_name = format!("Test project {account_id}");
    let project_id =
        accounts::insert_project(&mut *tx, &project_name, &hash_api_key(&key), &sealed).await?;
    db::set_default_key(&mut *tx, project_id, &hash_api_key(&key)).await?;
    accounts::add_member(&mut *tx, project_id, account_id, Role::Owner).await?;
    let origin = Origin::from_headers(headers);
    if let Some(version) = s.terms_version.as_deref() {
        terms::record(&mut *tx, account_id, version, &origin).await?;
    }
    tx.commit().await?;
    if let Some(version) = s.terms_version.as_deref() {
        Event::new(Action::TermsAccepted, Actor::Account(account_id))
            .target("account", account_id)
            .details(json!({"version": version}))
            .record(s.pool(), &origin)
            .await;
    }
    Event::new(Action::SignupCompleted, Actor::Account(account_id))
        .target("account", account_id)
        .details(json!({"source": accounts::SOURCE_SELF_SERVE}))
        .record(s.pool(), &origin)
        .await;
    Event::new(Action::ProjectCreated, Actor::Account(account_id))
        .tenant(project_id)
        .target("project", project_id)
        .details(json!({"name": project_name}))
        .record(s.pool(), &origin)
        .await;
    let (token, csrf) =
        accounts::create_session(s.pool(), account_id, &Origin::from_headers(&headers)).await?;
    let account = accounts::account_by_id(s.pool(), account_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let projects = accounts::projects_for_account(s.pool(), &account).await?;
    Ok(session_response(s, account, token, csrf, projects, false))
}
