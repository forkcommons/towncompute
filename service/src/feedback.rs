//! "Report a problem" from inside the product (pilot kit item 5.4).
//!
//! Any signed-in person (member, guest or staff) can send one short report.
//! The service adds the app version and the browser's user agent; it never
//! stores chat content. Staff see the reports in the dashboard and mark them
//! done. When email is set up, staff admins get one summary email, at most
//! once every 15 minutes.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::Session;
use crate::email;
use crate::{error_response, AppError, AppState};

/// The app version sent with every report.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The longest report we accept.
pub const MAX_MESSAGE_CHARS: usize = 2000;
/// At most this many reports per person in one hour.
pub const RATE_LIMIT_PER_HOUR: i64 = 10;
/// At most one summary email to staff admins in this many minutes.
pub const EMAIL_EVERY_MINUTES: i64 = 15;
/// Reports that arrive within this many seconds share one summary email.
pub const EMAIL_BATCH_DELAY_SECS: u64 = 3;

#[derive(Debug, Deserialize)]
pub struct NewReport {
    #[serde(default)]
    pub page: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub contact_ok: bool,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Report {
    pub id: Uuid,
    pub person_id: Option<Uuid>,
    pub display_name: Option<String>,
    pub role: String,
    pub page: String,
    pub message: String,
    pub contact_ok: bool,
    pub app_version: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub status: String,
    pub done_at: Option<DateTime<Utc>>,
    pub done_by: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct ReportsResponse {
    pub open: i64,
    pub reports: Vec<Report>,
}

const SELECT_REPORTS: &str = "SELECT r.id, r.person_id, p.display_name, r.role, r.page, \
     r.message, r.contact_ok, r.app_version, r.user_agent, r.created_at, r.status, \
     r.done_at, r.done_by \
     FROM problem_reports r LEFT JOIN people p ON p.id = r.person_id";

/// `POST /feedback`: any signed-in person reports a problem.
pub async fn create(
    State(state): State<AppState>,
    session: Session,
    headers: HeaderMap,
    Json(body): Json<NewReport>,
) -> Response {
    let message = body.message.trim();
    if message.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "Please write what went wrong.");
    }
    if message.chars().count() > MAX_MESSAGE_CHARS {
        return error_response(
            StatusCode::BAD_REQUEST,
            "Please keep the message under 2,000 characters.",
        );
    }
    let page = {
        let trimmed = body.page.trim();
        if trimmed.is_empty() {
            "unknown".to_string()
        } else {
            trimmed.chars().take(300).collect()
        }
    };

    // Simple per-person rate limit over the last hour.
    let recent: i64 = match sqlx::query_scalar(
        "SELECT count(*) FROM problem_reports \
         WHERE person_id = $1 AND created_at > now() - interval '1 hour'",
    )
    .bind(session.id)
    .fetch_one(&state.pool)
    .await
    {
        Ok(count) => count,
        Err(error) => {
            tracing::error!(%error, "could not count recent problem reports");
            return error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error");
        }
    };
    if recent >= RATE_LIMIT_PER_HOUR {
        return error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "You have sent several reports in the last hour. Please try again later.",
        );
    }

    let user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.chars().take(500).collect::<String>());

    let inserted = sqlx::query(
        "INSERT INTO problem_reports \
         (person_id, role, page, message, contact_ok, app_version, user_agent) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(session.id)
    .bind(&session.role)
    .bind(&page)
    .bind(message)
    .bind(body.contact_ok)
    .bind(APP_VERSION)
    .bind(&user_agent)
    .execute(&state.pool)
    .await;
    if let Err(error) = inserted {
        tracing::error!(%error, "could not save a problem report");
        return error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error");
    }

    // Email is a courtesy: a report is saved even when it cannot be sent.
    if let Err(error) = notify_new_reports(&state).await {
        tracing::warn!(%error, "could not email staff about a problem report");
    }

    (StatusCode::CREATED, Json(serde_json::json!({ "ok": true }))).into_response()
}

/// `GET /admin/reports` (staff): newest first, plus the open count.
pub async fn list_reports(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<ReportsResponse>, AppError> {
    require_staff(&session)?;
    let reports: Vec<Report> = sqlx::query_as(&format!(
        "{SELECT_REPORTS} ORDER BY r.created_at DESC LIMIT 500"
    ))
    .fetch_all(&state.pool)
    .await?;
    let open: i64 =
        sqlx::query_scalar("SELECT count(*) FROM problem_reports WHERE status = 'open'")
            .fetch_one(&state.pool)
            .await?;
    Ok(Json(ReportsResponse { open, reports }))
}

/// `GET /admin/reports/open-count` (staff): the number for the nav badge.
pub async fn open_count(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<serde_json::Value>, AppError> {
    require_staff(&session)?;
    let open: i64 =
        sqlx::query_scalar("SELECT count(*) FROM problem_reports WHERE status = 'open'")
            .fetch_one(&state.pool)
            .await?;
    Ok(Json(serde_json::json!({ "open": open })))
}

/// `POST /admin/reports/{id}/done` (staff): close one report.
pub async fn mark_done(
    State(state): State<AppState>,
    session: Session,
    Path(id): Path<Uuid>,
) -> Result<Json<Report>, AppError> {
    require_staff(&session)?;
    let updated: Option<Uuid> = sqlx::query_scalar(
        "UPDATE problem_reports SET status = 'done', done_at = now(), done_by = $2 \
         WHERE id = $1 RETURNING id",
    )
    .bind(id)
    .bind(session.id)
    .fetch_optional(&state.pool)
    .await?;
    if updated.is_none() {
        return Err(AppError::NotFound("report not found".into()));
    }
    let report: Report = sqlx::query_as(&format!("{SELECT_REPORTS} WHERE r.id = $1"))
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
    Ok(Json(report))
}

fn require_staff(session: &Session) -> Result<(), AppError> {
    if session.role == "staff" {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Send staff admins one summary of the reports since the last summary.
///
/// The claim is a compare-and-swap on `org_settings.reports_email_at`, so two
/// reports arriving together still produce at most one email. Failures are
/// logged by the caller and never fail the report.
pub async fn notify_new_reports(state: &AppState) -> Result<(), AppError> {
    if !email::configured(&state.pool).await? {
        return Ok(());
    }

    let stored: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT reports_email_at FROM org_settings WHERE id")
            .fetch_optional(&state.pool)
            .await?;
    let last = stored.flatten();
    let since = last.unwrap_or_else(|| Utc::now() - Duration::minutes(EMAIL_EVERY_MINUTES));

    // Claim this window atomically: only one report in any 15 minutes sets the
    // timestamp, even when two arrive at the same moment.
    let claimed: Option<DateTime<Utc>> = sqlx::query_scalar(
        "UPDATE org_settings SET reports_email_at = now() \
         WHERE id AND (reports_email_at IS NULL \
                       OR reports_email_at < now() - make_interval(mins => $1)) \
         RETURNING reports_email_at",
    )
    .bind(EMAIL_EVERY_MINUTES as i32)
    .fetch_optional(&state.pool)
    .await?;
    if claimed.is_none() {
        return Ok(());
    }

    // Wait a few seconds so reports sent one after another land in the same
    // summary. The window is already claimed, so only one task sends.
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(EMAIL_BATCH_DELAY_SECS)).await;
        if let Err(error) = send_summary(&state, since).await {
            tracing::warn!(%error, "could not email staff about problem reports");
        }
    });
    Ok(())
}

/// Build and send one summary of the reports created after `since`.
async fn send_summary(state: &AppState, since: DateTime<Utc>) -> Result<(), AppError> {
    let rows: Vec<Report> = sqlx::query_as(&format!(
        "{SELECT_REPORTS} WHERE r.created_at > $1 ORDER BY r.created_at"
    ))
    .bind(since)
    .fetch_all(&state.pool)
    .await?;
    if rows.is_empty() {
        return Ok(());
    }

    let admins: Vec<(String, String)> = sqlx::query_as(
        "SELECT display_name, email FROM people \
         WHERE role = 'staff' AND staff_role = 'admin' AND email IS NOT NULL \
           AND status <> 'removed'",
    )
    .fetch_all(&state.pool)
    .await?;

    let mut text = String::from("New problem reports in TownCompute:\n\n");
    for row in &rows {
        let who = row.display_name.as_deref().unwrap_or("Someone");
        let contact = if row.contact_ok {
            "may be contacted"
        } else {
            "asked not to be contacted"
        };
        text.push_str(&format!(
            "- {who} ({}) on {}: {}\n  {contact}\n",
            row.role, row.page, row.message
        ));
    }
    text.push_str("\nOpen the staff dashboard: Problem reports.\n");

    let subject = format!(
        "New {} in TownCompute",
        crate::backups::plural(rows.len() as i64, "problem report", "problem reports")
    );
    for (_, address) in admins {
        if let Err(error) = email::send(state, &address, &subject, &text).await {
            tracing::warn!(%error, "could not email a staff admin about problem reports");
        }
    }
    Ok(())
}
