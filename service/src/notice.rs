//! The member privacy notice and terms (member extras).
//!
//! Every member and guest reads the organization's notice once and accepts it
//! before chatting. Staff edit the English and Spanish text on the Settings
//! page; every save bumps the version, so a changed notice is shown again at
//! the next sign-in. Staff pages are not gated by the notice.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::accounts::require_admin;
use crate::auth::{Session, StaffSession};
use crate::{AppError, AppState};

/// The notice version, both texts, and who has accepted the current version.
#[derive(Debug, Serialize)]
pub struct NoticeView {
    pub version: i32,
    pub accepted_version: Option<i32>,
    pub en: String,
    pub es: String,
}

async fn settings(pool: &PgPool) -> Result<(i32, String, String), AppError> {
    let row: (i32, String, String) = sqlx::query_as(
        "SELECT member_notice_version, member_notice_md_en, member_notice_md_es \
         FROM org_settings WHERE id",
    )
    .fetch_one(pool)
    .await?;
    Ok(row)
}

async fn accepted_version(pool: &PgPool, person_id: Uuid) -> Result<Option<i32>, AppError> {
    Ok(
        sqlx::query_scalar("SELECT notice_accepted_version FROM people WHERE id = $1")
            .bind(person_id)
            .fetch_optional(pool)
            .await?
            .flatten(),
    )
}

/// Is this person required to accept the current notice? Staff are not.
pub async fn required(pool: &PgPool, person_id: Uuid, role: &str) -> Result<bool, AppError> {
    if role == "staff" {
        return Ok(false);
    }
    let (current, _, _) = settings(pool).await?;
    let accepted = accepted_version(pool, person_id).await?;
    Ok(accepted.unwrap_or(0) < current)
}

/// Refuse a member or guest route until the current notice is accepted.
pub async fn require_accepted(pool: &PgPool, person_id: Uuid, role: &str) -> Result<(), AppError> {
    if required(pool, person_id, role).await? {
        return Err(AppError::Coded {
            status: StatusCode::FORBIDDEN,
            code: "notice_required",
            message: "Please read and accept the notice first.".into(),
        });
    }
    Ok(())
}

/// `GET /me/notice` (any signed-in person): the current notice and whether
/// this person has accepted it. `/me` stays available until then.
pub async fn get_me_notice(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<NoticeView>, AppError> {
    let (version, en, es) = settings(&state.pool).await?;
    Ok(Json(NoticeView {
        version,
        accepted_version: accepted_version(&state.pool, session.id).await?,
        en,
        es,
    }))
}

#[derive(Debug, Deserialize)]
pub struct AcceptNoticeRequest {
    pub version: i32,
}

#[derive(Debug, Serialize)]
pub struct AcceptNoticeResponse {
    pub accepted_version: i32,
}

/// `POST /me/accept-notice` (any signed-in person): accept the current version.
pub async fn accept_notice(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<AcceptNoticeRequest>,
) -> Result<Json<AcceptNoticeResponse>, AppError> {
    let (current, _, _) = settings(&state.pool).await?;
    if body.version != current {
        return Err(AppError::Coded {
            status: StatusCode::CONFLICT,
            code: "notice_version_changed",
            message: "The notice changed. Please read the new version.".into(),
        });
    }
    sqlx::query(
        "UPDATE people SET notice_accepted_version = $2, notice_accepted_at = now() \
         WHERE id = $1",
    )
    .bind(session.id)
    .bind(current)
    .execute(&state.pool)
    .await?;
    Ok(Json(AcceptNoticeResponse {
        accepted_version: current,
    }))
}

#[derive(Debug, Serialize)]
pub struct AdminNoticeView {
    pub version: i32,
    pub en: String,
    pub es: String,
}

/// `GET /admin/notice` (staff session): the notice text for the editor.
pub async fn get_admin_notice(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<AdminNoticeView>, AppError> {
    let (version, en, es) = settings(&state.pool).await?;
    Ok(Json(AdminNoticeView { version, en, es }))
}

#[derive(Debug, Deserialize)]
pub struct AdminNoticeUpdate {
    pub en: String,
    pub es: String,
}

/// `PUT /admin/notice` (admin session): save both texts and bump the version,
/// so every member and guest accepts the new text at their next sign-in.
pub async fn put_admin_notice(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<AdminNoticeUpdate>,
) -> Result<Json<AdminNoticeView>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let en = body.en.trim();
    let es = body.es.trim();
    if en.is_empty() || es.is_empty() {
        return Err(AppError::BadRequest(
            "Both the English and Spanish notice are required.".into(),
        ));
    }
    let (version, en, es): (i32, String, String) = sqlx::query_as(
        "UPDATE org_settings SET member_notice_md_en = $1, member_notice_md_es = $2, \
             member_notice_version = member_notice_version + 1, updated_at = now() \
         WHERE id RETURNING member_notice_version, member_notice_md_en, member_notice_md_es",
    )
    .bind(en)
    .bind(es)
    .fetch_one(&state.pool)
    .await?;
    Ok(Json(AdminNoticeView { version, en, es }))
}
