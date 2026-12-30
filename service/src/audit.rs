//! Staff activity log: who did what, when.
//!
//! Rows are written by the service only. Nothing in the app can edit or delete
//! them, and a nightly job drops rows older than one year. The same job clears
//! other old bookkeeping rows. Passwords, keys and
//! one-time codes never go into a row.

use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::accounts::require_admin;
use crate::auth::StaffSession;
use crate::{AppError, AppState};

/// The actions the log records. Keeping them in one list makes the filter and
/// the CSV stable.
pub const ACTIONS: &[&str] = &[
    "sign_in",
    "sign_in_failure",
    "two_step_enabled",
    "two_step_disabled",
    "two_step_reset",
    "locked_out",
    "unlocked",
    "staff_invited",
    "staff_removed",
    "staff_password_reset",
    "member_paused",
    "member_restored",
    "member_removed",
    "guest_invite_created",
    "allowance_changed",
    "settings_changed",
    "backup_provider_added",
    "backup_provider_edited",
    "backup_provider_removed",
    "support_bundle",
];

pub const SIGN_IN: &str = "sign_in";
pub const SIGN_IN_FAILURE: &str = "sign_in_failure";
pub const TWO_STEP_ENABLED: &str = "two_step_enabled";
pub const TWO_STEP_DISABLED: &str = "two_step_disabled";
pub const TWO_STEP_RESET: &str = "two_step_reset";
pub const LOCKED_OUT: &str = "locked_out";
pub const UNLOCKED: &str = "unlocked";
pub const STAFF_INVITED: &str = "staff_invited";
pub const STAFF_REMOVED: &str = "staff_removed";
pub const STAFF_PASSWORD_RESET: &str = "staff_password_reset";
pub const MEMBER_PAUSED: &str = "member_paused";
pub const MEMBER_RESTORED: &str = "member_restored";
pub const MEMBER_REMOVED: &str = "member_removed";
pub const GUEST_INVITE_CREATED: &str = "guest_invite_created";
pub const ALLOWANCE_CHANGED: &str = "allowance_changed";
pub const SETTINGS_CHANGED: &str = "settings_changed";
pub const BACKUP_PROVIDER_ADDED: &str = "backup_provider_added";
pub const BACKUP_PROVIDER_EDITED: &str = "backup_provider_edited";
pub const BACKUP_PROVIDER_REMOVED: &str = "backup_provider_removed";
pub const SUPPORT_BUNDLE: &str = "support_bundle";

/// How long rows are kept.
const KEEP_DAYS: i32 = 365;
/// How long AI routing events (failures and fallbacks) are kept.
const ROUTER_EVENT_KEEP_DAYS: i32 = 90;
/// One page on the Staff activity screen.
const PAGE_SIZE: i64 = 100;

/// Write one row. A failure is logged and never fails the action being
/// recorded.
pub async fn record(
    pool: &PgPool,
    actor_id: Option<Uuid>,
    actor_name: &str,
    action: &str,
    target_id: Option<Uuid>,
    target_name: Option<&str>,
    detail: Value,
) {
    let result = sqlx::query(
        "INSERT INTO staff_audit_log \
         (actor_id, actor_name, action, target_id, target_name, detail) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(actor_id)
    .bind(actor_name)
    .bind(action)
    .bind(target_id)
    .bind(target_name)
    .bind(&detail)
    .execute(pool)
    .await;
    if let Err(error) = result {
        tracing::error!(%error, action, "failed to write a staff activity row");
    }
}

/// Convenience for a handler that has the signed-in staff member at hand.
pub async fn record_staff(
    pool: &PgPool,
    staff: &StaffSession,
    action: &str,
    target_id: Option<Uuid>,
    target_name: Option<&str>,
    detail: Value,
) {
    record(
        pool,
        Some(staff.id),
        &staff.display_name,
        action,
        target_id,
        target_name,
        detail,
    )
    .await;
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AuditRow {
    pub id: i64,
    pub actor_id: Option<Uuid>,
    pub actor_name: String,
    pub action: String,
    pub target_id: Option<Uuid>,
    pub target_name: Option<String>,
    pub detail: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Default)]
pub struct AuditQuery {
    /// Only rows done by this staff member.
    pub staff_id: Option<Uuid>,
    /// Only this action.
    pub action: Option<String>,
    /// 1-based page; 100 rows per page.
    pub page: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct AuditPage {
    pub rows: Vec<AuditRow>,
    pub page: i64,
    pub pages: i64,
    pub total: i64,
}

fn cleaned(query: &AuditQuery) -> (Option<Uuid>, Option<String>) {
    let action = query
        .action
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    (query.staff_id, action)
}

const FILTER: &str =
    "WHERE ($1::uuid IS NULL OR actor_id = $1) AND ($2::text IS NULL OR action = $2)";

/// `GET /admin/audit` (admin session): newest first, 100 per page.
pub async fn list(
    State(state): State<AppState>,
    staff: StaffSession,
    Query(query): Query<AuditQuery>,
) -> Result<Json<AuditPage>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let (staff_id, action) = cleaned(&query);
    let page = query.page.unwrap_or(1).max(1);
    let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM staff_audit_log {FILTER}"))
        .bind(staff_id)
        .bind(&action)
        .fetch_one(&state.pool)
        .await?;
    let rows = sqlx::query_as::<_, AuditRow>(&format!(
        "SELECT id, actor_id, actor_name, action, target_id, target_name, detail, created_at \
         FROM staff_audit_log {FILTER} ORDER BY created_at DESC, id DESC LIMIT $3 OFFSET $4"
    ))
    .bind(staff_id)
    .bind(&action)
    .bind(PAGE_SIZE)
    .bind((page - 1) * PAGE_SIZE)
    .fetch_all(&state.pool)
    .await?;
    let pages = (total + PAGE_SIZE - 1) / PAGE_SIZE;
    Ok(Json(AuditPage {
        rows,
        page,
        pages: pages.max(1),
        total,
    }))
}

fn csv_field(value: &str) -> String {
    // Guard against CSV / spreadsheet formula injection: a cell that a spreadsheet
    // app (Excel / LibreOffice Calc / Google Sheets) would read as a formula — one
    // starting with `=`, `+`, `-`, `@`, or a leading tab / carriage return — is
    // prefixed with a single quote so it is read as literal text. Audit values such
    // as a member's display name are attacker-controlled, so without this a name
    // like `=HYPERLINK(...)` would execute when a staff admin opens the export.
    // See OWASP "CSV Injection".
    let guarded = match value.chars().next() {
        Some('=' | '+' | '-' | '@' | '\t' | '\r') => {
            let mut s = String::with_capacity(value.len() + 1);
            s.push('\'');
            s.push_str(value);
            s
        }
        _ => value.to_string(),
    };
    if guarded.contains(',')
        || guarded.contains('"')
        || guarded.contains('\n')
        || guarded.contains('\r')
    {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

/// `GET /admin/audit.csv` (admin session): every matching row.
pub async fn export_csv(
    State(state): State<AppState>,
    staff: StaffSession,
    Query(query): Query<AuditQuery>,
) -> Result<Response, AppError> {
    require_admin(&state.pool, &staff).await?;
    let (staff_id, action) = cleaned(&query);
    let rows = sqlx::query_as::<_, AuditRow>(&format!(
        "SELECT id, actor_id, actor_name, action, target_id, target_name, detail, created_at \
         FROM staff_audit_log {FILTER} ORDER BY created_at DESC, id DESC LIMIT 100000"
    ))
    .bind(staff_id)
    .bind(&action)
    .fetch_all(&state.pool)
    .await?;

    let mut csv = String::from("When,Who,Action,About,Details\n");
    for row in rows {
        let detail = serde_json::to_string(&row.detail).unwrap_or_default();
        csv.push_str(&csv_field(&row.created_at.to_rfc3339()));
        csv.push(',');
        csv.push_str(&csv_field(&row.actor_name));
        csv.push(',');
        csv.push_str(&csv_field(&row.action));
        csv.push(',');
        csv.push_str(&csv_field(row.target_name.as_deref().unwrap_or("")));
        csv.push(',');
        csv.push_str(&csv_field(&detail));
        csv.push('\n');
    }
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/csv; charset=utf-8"),
        ),
        (
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment; filename=\"staff-activity.csv\""),
        ),
    ];
    Ok((StatusCode::OK, headers, csv).into_response())
}

/// Delete rows older than one year. Called once a day.
pub async fn cleanup(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query(
        "DELETE FROM staff_audit_log \
         WHERE created_at < now() - make_interval(days => $1)",
    )
    .bind(KEEP_DAYS)
    .execute(pool)
    .await?
    .rows_affected();
    // Expired lockouts and old failure rows are no longer useful either.
    sqlx::query("DELETE FROM login_lockouts WHERE until < now() - interval '1 day'")
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM login_failures WHERE created_at < now() - interval '1 day'")
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM login_challenges WHERE expires_at < now() - interval '1 day'")
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM request_throttles WHERE created_at < now() - interval '1 day'")
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM router_events WHERE at < now() - make_interval(days => $1)")
        .bind(ROUTER_EVENT_KEEP_DAYS)
        .execute(pool)
        .await?;
    // Expired sessions are already refused; this only stops the table growing
    // forever.
    sqlx::query("DELETE FROM sessions WHERE expires_at < now() - interval '1 day'")
        .execute(pool)
        .await?;
    Ok(deleted)
}

/// A small detail object for a settings change: which setting, old and new.
pub fn setting_change(key: &str, old: impl Into<Value>, new: impl Into<Value>) -> Value {
    json!({ "setting": key, "old": old.into(), "new": new.into() })
}

/// Run the cleanup now and once a day after that.
pub async fn run_scheduler(state: AppState) {
    if let Err(error) = cleanup(&state.pool).await {
        tracing::warn!(%error, "staff activity cleanup failed");
    }
    loop {
        tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
        if let Err(error) = cleanup(&state.pool).await {
            tracing::warn!(%error, "staff activity cleanup failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::csv_field;

    #[test]
    fn plain_values_pass_through() {
        assert_eq!(csv_field("Alice"), "Alice");
        assert_eq!(csv_field("member_paused"), "member_paused");
        assert_eq!(csv_field("2026-12-10T04:39:34Z"), "2026-12-10T04:39:34Z");
    }

    #[test]
    fn commas_and_quotes_are_still_quoted() {
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("he said \"hi\""), "\"he said \"\"hi\"\"\"");
        assert_eq!(csv_field("line1\nline2"), "\"line1\nline2\"");
        // a JSON "Details" value contains quotes, so it is CSV-quoted (quotes doubled)
        assert_eq!(csv_field("{\"failures\":1}"), "\"{\"\"failures\"\":1}\"");
    }

    #[test]
    fn formula_prefixes_are_neutralized() {
        // CSV injection: a leading = + - @ (or tab / CR) must be prefixed with '
        assert_eq!(csv_field("=1+1"), "'=1+1");
        assert_eq!(csv_field("+1+1"), "'+1+1");
        assert_eq!(csv_field("-1+1"), "'-1+1");
        assert_eq!(csv_field("@SUM(A1:A9)"), "'@SUM(A1:A9)");
        assert_eq!(csv_field("\tcmd"), "'\tcmd");
        assert_eq!(
            csv_field("=HYPERLINK(\"http://evil\")"),
            "\"'=HYPERLINK(\"\"http://evil\"\")\""
        );
    }

    #[test]
    fn formula_then_comma_is_guarded_and_quoted() {
        // prefix ' first, then CSV-quote because of the comma
        assert_eq!(csv_field("=1+1,2"), "\"'=1+1,2\"");
    }
}
