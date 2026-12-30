//! Records rules: chat retention, export for a records request, and deletion
//! on request.
//!
//! Admins set whether chat history is kept and for how long. An hourly job
//! deletes chats older than the retention rule in batches of 500. Admins can
//! export one person's records as a ZIP (chat text only for staff: the chats of
//! members and guests are locked, see [`crate::chat_lock`]), or delete one person's chat history
//! on request. Every export and deletion is written to `records_log` with who,
//! when, whose records and why. The log has no delete route.

use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::accounts::require_admin;
use crate::auth::StaffSession;
use crate::{AppError, AppState};

/// Chats removed per query by the retention job before it pauses.
const RETENTION_BATCH: i64 = 500;
/// How long the retention job pauses between batches.
const RETENTION_PAUSE: Duration = Duration::from_millis(50);

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RecordsSettings {
    pub keep_chat_history: bool,
    pub retention_days: Option<i32>,
}

#[derive(Debug, Serialize)]
pub struct SettingsView {
    #[serde(flatten)]
    pub settings: RecordsSettings,
    #[serde(flatten)]
    pub not_locked: crate::chat_lock::NotLockedCounts,
}

/// `GET /admin/records/settings` (admin session).
pub async fn get_settings(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<SettingsView>, AppError> {
    require_admin(&state.pool, &staff).await?;
    Ok(Json(SettingsView {
        settings: load_settings(&state).await?,
        not_locked: crate::chat_lock::not_locked_counts(&state.pool).await?,
    }))
}

async fn load_settings(state: &AppState) -> Result<RecordsSettings, AppError> {
    Ok(sqlx::query_as(
        "SELECT keep_chat_history, chat_retention_days AS retention_days \
         FROM org_settings WHERE id",
    )
    .fetch_one(&state.pool)
    .await?)
}

/// How many chats a rule would delete, and how many messages go with them.
#[derive(Debug, Serialize)]
pub struct Preview {
    pub chats: i64,
    pub messages: i64,
}

async fn count_for_rule(
    state: &AppState,
    keep: bool,
    days: Option<i32>,
) -> Result<Preview, AppError> {
    // Keeping history with no day limit deletes nothing.
    let (chats, messages): (i64, i64) = sqlx::query_as(
        "SELECT count(*), COALESCE(sum((SELECT count(*) FROM chat_messages m \
                                          WHERE m.chat_id = c.id)), 0)::bigint \
         FROM chats c \
         WHERE (NOT $1) \
            OR ($2::int IS NOT NULL AND c.updated_at <= now() - make_interval(days => $2))",
    )
    .bind(keep)
    .bind(days)
    .fetch_one(&state.pool)
    .await?;
    Ok(Preview { chats, messages })
}

#[derive(Debug, Deserialize)]
pub struct PreviewQuery {
    #[serde(default = "default_keep")]
    pub keep_chat_history: bool,
    #[serde(default)]
    pub retention_days: Option<i32>,
}

fn default_keep() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct DeleteUnlockedRequest {
    /// The number of chats the page showed. More is never deleted.
    pub chats: i64,
    #[serde(default)]
    pub confirm: bool,
}

/// `POST /admin/records/unlocked-chats/delete` (admin session): delete the
/// unlocked chats of people who can no longer sign in, so nothing will ever
/// lock them. Never runs by itself.
pub async fn delete_unlocked(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<DeleteUnlockedRequest>,
) -> Result<Json<DeletedChats>, AppError> {
    require_admin(&state.pool, &staff).await?;
    if !body.confirm {
        return Err(AppError::Coded {
            status: axum::http::StatusCode::CONFLICT,
            code: "confirm_required",
            message: "This deletes chats for good. Confirm first.".into(),
        });
    }
    let staff_display = staff_name(&state, staff.id).await?;
    let mut tx = state.pool.begin().await?;
    let mut people = crate::chat_lock::delete_gone_unlocked(&mut tx).await?;
    let deleted = people.len() as i64;
    if deleted != body.chats {
        return Err(AppError::Coded {
            status: axum::http::StatusCode::CONFLICT,
            code: "count_changed",
            message: "The number of chats changed, so nothing was deleted. Check it again.".into(),
        });
    }
    people.sort_unstable();
    people.dedup();
    let reason = format!(
        "unlocked chats of {} people who can no longer sign in",
        people.len()
    );
    sqlx::query(
        "INSERT INTO records_log (action, staff_id, staff_name, reason, chat_count) \
         VALUES ('delete_unlocked', $1, $2, $3, $4)",
    )
    .bind(staff.id)
    .bind(staff_display)
    .bind(reason)
    .bind(deleted as i32)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    crate::chat_lock::vacuum_later(state.pool.clone());
    Ok(Json(DeletedChats {
        deleted_chats: deleted,
    }))
}

/// `GET /admin/records/preview?keep_chat_history=true&retention_days=30`
/// (admin session): what the rule would delete right now.
pub async fn preview(
    State(state): State<AppState>,
    staff: StaffSession,
    Query(query): Query<PreviewQuery>,
) -> Result<Json<Preview>, AppError> {
    require_admin(&state.pool, &staff).await?;
    validate_days(query.retention_days)?;
    Ok(Json(
        count_for_rule(&state, query.keep_chat_history, query.retention_days).await?,
    ))
}

fn validate_days(days: Option<i32>) -> Result<(), AppError> {
    if let Some(days) = days {
        if days < 1 {
            return Err(AppError::BadRequest(
                "the number of days must be 1 or more, or empty to keep chats until they are deleted"
                    .into(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct SettingsUpdate {
    pub keep_chat_history: bool,
    #[serde(default)]
    pub retention_days: Option<i32>,
    /// Staff confirmed the deletion the form previewed.
    #[serde(default)]
    pub confirm: bool,
}

#[derive(Debug, Serialize)]
pub struct SettingsSaved {
    #[serde(flatten)]
    pub settings: RecordsSettings,
    /// Chats deleted as part of this save.
    pub deleted_chats: i64,
}

/// `PUT /admin/records/settings` (admin session). A rule that deletes chats
/// needs `confirm: true`; without it the save is refused with 409 and the
/// count, so the dashboard can show the confirm dialog.
pub async fn put_settings(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<SettingsUpdate>,
) -> Result<Json<SettingsSaved>, AppError> {
    require_admin(&state.pool, &staff).await?;
    validate_days(body.retention_days)?;

    let would_delete = count_for_rule(&state, body.keep_chat_history, body.retention_days).await?;
    if would_delete.chats > 0 && !body.confirm {
        return Err(AppError::Coded {
            status: StatusCode::CONFLICT,
            code: "confirm_required",
            message: format!(
                "This deletes {} {}. Confirm to save.",
                would_delete.chats,
                if would_delete.chats == 1 {
                    "chat"
                } else {
                    "chats"
                }
            ),
        });
    }

    let before: (bool, Option<i32>) =
        sqlx::query_as("SELECT keep_chat_history, chat_retention_days FROM org_settings WHERE id")
            .fetch_one(&state.pool)
            .await?;

    sqlx::query(
        "UPDATE org_settings SET keep_chat_history = $1, chat_retention_days = $2, \
             updated_at = now() WHERE id",
    )
    .bind(body.keep_chat_history)
    .bind(body.retention_days)
    .execute(&state.pool)
    .await?;

    let mut deleted_chats = 0;
    if would_delete.chats > 0 {
        deleted_chats =
            delete_matching_chats(&state, None, body.keep_chat_history, body.retention_days)
                .await?;
        let reason = if body.keep_chat_history {
            "retention rule changed".to_string()
        } else {
            "chat history turned off".to_string()
        };
        log(
            &state,
            "retention_delete",
            None,
            Some((staff.id, staff_name(&state, staff.id).await?)),
            Some(&reason),
            deleted_chats,
        )
        .await?;
    }

    if before != (body.keep_chat_history, body.retention_days) {
        crate::audit::record_staff(
            &state.pool,
            &staff,
            crate::audit::SETTINGS_CHANGED,
            None,
            None,
            serde_json::json!({ "changes": {
                "keep_chat_history": { "old": before.0, "new": body.keep_chat_history },
                "chat_retention_days": { "old": before.1, "new": body.retention_days },
            }}),
        )
        .await;
    }

    Ok(Json(SettingsSaved {
        settings: load_settings(&state).await?,
        deleted_chats,
    }))
}

/// Delete every chat matching the rule (and their messages by cascade), in
/// batches of 500 with a pause between them. `person` limits it to one person.
async fn delete_matching_chats(
    state: &AppState,
    person: Option<Uuid>,
    keep: bool,
    days: Option<i32>,
) -> Result<i64, AppError> {
    let mut total = 0i64;
    loop {
        let deleted = sqlx::query(
            "DELETE FROM chats WHERE id IN ( \
                 SELECT c.id FROM chats c \
                 WHERE ($1::uuid IS NULL OR c.person_id = $1) \
                   AND ((NOT $2) \
                        OR ($3::int IS NOT NULL \
                            AND c.updated_at <= now() - make_interval(days => $3))) \
                 ORDER BY c.updated_at \
                 LIMIT $4)",
        )
        .bind(person)
        .bind(keep)
        .bind(days)
        .bind(RETENTION_BATCH)
        .execute(&state.pool)
        .await?
        .rows_affected() as i64;
        total += deleted;
        if deleted < RETENTION_BATCH {
            break;
        }
        tokio::time::sleep(RETENTION_PAUSE).await;
    }
    Ok(total)
}

/// Delete every chat for one person, regardless of age. Used when an admin
/// deletes a person's chat history on request.
async fn delete_person_chats(state: &AppState, person_id: Uuid) -> Result<i64, AppError> {
    let mut total = 0i64;
    loop {
        let deleted = sqlx::query(
            "DELETE FROM chats WHERE id IN ( \
                 SELECT id FROM chats WHERE person_id = $1 ORDER BY updated_at LIMIT $2)",
        )
        .bind(person_id)
        .bind(RETENTION_BATCH)
        .execute(&state.pool)
        .await?
        .rows_affected() as i64;
        total += deleted;
        if deleted < RETENTION_BATCH {
            break;
        }
        tokio::time::sleep(RETENTION_PAUSE).await;
    }
    Ok(total)
}

/// Delete chats past the retention rule once and write one log line.
/// Called directly by tests and hourly by [`run_scheduler`].
pub async fn run_retention_once(state: &AppState) -> Result<i64, AppError> {
    let settings = load_settings(state).await?;
    if !settings.keep_chat_history {
        // Turning history off deletes existing chats at save time, and new
        // chats are not stored, so there is nothing for the job to do.
        return Ok(0);
    }
    let Some(days) = settings.retention_days else {
        return Ok(0);
    };
    let deleted = delete_matching_chats(state, None, true, Some(days)).await?;
    log(
        state,
        "retention_delete",
        None,
        None,
        Some(&format!("automatic: no new question for {days} days")),
        deleted,
    )
    .await?;
    Ok(deleted)
}

/// Run the retention job at startup and then every hour. An error is logged
/// and the job tries again on the next tick.
pub async fn run_scheduler(state: AppState) {
    let mut ticker = tokio::time::interval(Duration::from_secs(60 * 60));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        match run_retention_once(&state).await {
            Ok(deleted) => {
                if deleted > 0 {
                    tracing::info!(deleted, "retention job deleted old chats");
                }
            }
            Err(error) => tracing::warn!(%error, "retention job failed"),
        }
    }
}

async fn staff_name(state: &AppState, person_id: Uuid) -> Result<String, AppError> {
    Ok(
        sqlx::query_scalar("SELECT display_name FROM people WHERE id = $1")
            .bind(person_id)
            .fetch_optional(&state.pool)
            .await?
            .unwrap_or_else(|| "staff".into()),
    )
}

/// Write one records log line. A failure here fails the caller: an export or
/// deletion that is not logged must not look like it succeeded.
async fn log(
    state: &AppState,
    action: &str,
    person: Option<(Uuid, String)>,
    staff: Option<(Uuid, String)>,
    reason: Option<&str>,
    chat_count: i64,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO records_log \
         (action, person_id, person_name, staff_id, staff_name, reason, chat_count) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(action)
    .bind(person.as_ref().map(|(id, _)| *id))
    .bind(person.as_ref().map(|(_, name)| name.clone()))
    .bind(staff.as_ref().map(|(id, _)| *id))
    .bind(staff.as_ref().map(|(_, name)| name.clone()))
    .bind(reason)
    .bind(chat_count as i32)
    .execute(&state.pool)
    .await?;
    Ok(())
}

/// Write the records log line for an invite accepted by an existing person:
/// the invite reset their password and deleted their unlocked chats. Runs on the
/// caller's transaction so the delete and its log line commit together.
pub async fn log_invite_reset(
    tx: &mut sqlx::PgConnection,
    created_by: Option<Uuid>,
    person: (Uuid, &str),
    chats_deleted: i64,
    messages_deleted: i64,
    chats_kept: i64,
) -> Result<(), AppError> {
    let staff_name: Option<String> = match created_by {
        Some(id) => {
            sqlx::query_scalar("SELECT display_name FROM people WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
        }
        None => None,
    };
    let reason = format!(
        "password reset by invite; deleted {chats_deleted} chats and {messages_deleted} messages; \
         kept {chats_kept} locked chats"
    );
    sqlx::query(
        "INSERT INTO records_log \
         (action, person_id, person_name, staff_id, staff_name, reason, chat_count) \
         VALUES ('invite_reset', $1, $2, $3, $4, $5, $6)",
    )
    .bind(person.0)
    .bind(person.1)
    .bind(created_by)
    .bind(staff_name)
    .bind(&reason)
    .bind(chats_deleted as i32)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// An invite or staff reset accepted for an existing person resets their
/// password. Whoever made the invite may know the new password, so delete the
/// saved chats that have no lock and end the old sessions. Locked chats and the
/// key stay: the new password does not open them, only the person's backup code
/// does. Writes the `invite_reset` records log line, all on the caller's
/// transaction. A brand-new person is not passed here.
pub async fn reset_person_chats_for_invite(
    tx: &mut sqlx::PgConnection,
    person_id: Uuid,
    person_name: &str,
    created_by: Option<Uuid>,
) -> Result<(), AppError> {
    let messages: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM chat_messages m JOIN chats c ON c.id = m.chat_id \
         WHERE c.person_id = $1 AND NOT m.sealed",
    )
    .bind(person_id)
    .fetch_one(&mut *tx)
    .await?;
    let deleted = sqlx::query(
        "DELETE FROM chats c WHERE c.person_id = $1 AND NOT c.sealed AND NOT EXISTS ( \
             SELECT 1 FROM chat_messages m WHERE m.chat_id = c.id AND m.sealed)",
    )
    .bind(person_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM chats WHERE person_id = $1")
        .bind(person_id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE person_id = $1")
        .bind(person_id)
        .execute(&mut *tx)
        .await?;
    log_invite_reset(
        tx,
        created_by,
        (person_id, person_name),
        deleted as i64,
        messages,
        kept,
    )
    .await
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct LogRow {
    pub id: Uuid,
    pub action: String,
    pub person_id: Option<Uuid>,
    pub person_name: Option<String>,
    pub staff_id: Option<Uuid>,
    pub staff_name: Option<String>,
    pub reason: Option<String>,
    pub chat_count: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct LogQuery {
    #[serde(default)]
    pub action: Option<String>,
}

const ACTIONS: [&str; 8] = [
    "retention_delete",
    "export",
    "delete_on_request",
    "invite_reset",
    "start_over",
    "delete_unlocked",
    "staff_removed",
    "member_removed",
];

/// `GET /admin/records/log` (admin session): newest first, optionally filtered
/// by action. There is no delete route for the log.
pub async fn list_log(
    State(state): State<AppState>,
    staff: StaffSession,
    Query(query): Query<LogQuery>,
) -> Result<Json<Vec<LogRow>>, AppError> {
    require_admin(&state.pool, &staff).await?;
    if let Some(action) = query.action.as_deref() {
        if !ACTIONS.contains(&action) {
            return Err(AppError::BadRequest("unknown records action".into()));
        }
    }
    let rows = sqlx::query_as::<_, LogRow>(
        "SELECT id, action, person_id, person_name, staff_id, staff_name, reason, \
                chat_count, created_at \
         FROM records_log \
         WHERE $1::text IS NULL OR action = $1 \
         ORDER BY created_at DESC, id DESC",
    )
    .bind(query.action.as_deref())
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

#[derive(Debug, Deserialize)]
pub struct ReasonQuery {
    #[serde(default)]
    pub reason: String,
}

fn required_reason(reason: &str) -> Result<String, AppError> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::BadRequest(
            "write the reason for this request first".into(),
        ));
    }
    Ok(reason.to_string())
}

/// `(id, display_name, email, role, staff_role, status, created_at)`.
type PersonExportRow = (
    Uuid,
    String,
    Option<String>,
    String,
    Option<String>,
    String,
    DateTime<Utc>,
);

async fn person_row(state: &AppState, person_id: Uuid) -> Result<Value, AppError> {
    let row: Option<PersonExportRow> = sqlx::query_as(
        "SELECT id, display_name, COALESCE(email, former_email), role, staff_role, status, created_at \
             FROM people WHERE id = $1",
    )
    .bind(person_id)
    .fetch_optional(&state.pool)
    .await?;
    let (id, display_name, email, role, staff_role, status, created_at) =
        row.ok_or(AppError::PersonNotFound)?;
    Ok(json!({
        "id": id,
        "display_name": display_name,
        "email": email,
        "role": role,
        "staff_role": staff_role,
        "status": status,
        "created_at": created_at,
        "note": "Profile only. No password hashes or saved keys are included.",
    }))
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ExportMessage {
    id: Uuid,
    role: String,
    content: String,
    created_at: DateTime<Utc>,
    usage_receipt_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
struct ExportChat {
    id: Uuid,
    /// Left out, with `messages`, when the text is not exported.
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
    message_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    messages: Option<Vec<ExportMessage>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'static str>,
}

const LOCKED_NOTE: &str =
    "The text of this chat is locked with a key only the person holds, so it is not in this export.";
const NOT_LOCKED_YET_NOTE: &str =
    "The text of this chat is private to the person, so it is not in this export. It is still \
     stored without a lock, because the person has not signed in since the update.";

/// `(id, title, created_at, updated_at, deleted_at, message_count, locked,
/// before_staff)`.
type ChatExportRow = (
    Uuid,
    String,
    DateTime<Utc>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    i64,
    bool,
    bool,
);

/// Staff chats in full. For a member or guest, and for a chat a staff member
/// locked before joining the staff: the count and dates only.
async fn chats_for(
    state: &AppState,
    person_id: Uuid,
    is_staff: bool,
) -> Result<Vec<ExportChat>, AppError> {
    let chats: Vec<ChatExportRow> = sqlx::query_as(
        "SELECT c.id, c.title, c.created_at, c.updated_at, c.deleted_at, \
                (SELECT count(*) FROM chat_messages m WHERE m.chat_id = c.id), \
                (c.sealed OR c.title = $2) AND NOT EXISTS ( \
                    SELECT 1 FROM chat_messages m WHERE m.chat_id = c.id AND NOT m.sealed), \
                c.before_staff \
         FROM chats c \
         WHERE c.person_id = $1 AND c.deleted_at IS NULL ORDER BY c.created_at, c.id",
    )
    .bind(person_id)
    .bind(crate::chat_lock::UNTITLED)
    .fetch_all(&state.pool)
    .await?;
    let mut out = Vec::with_capacity(chats.len());
    for (id, title, created_at, updated_at, deleted_at, message_count, locked, before_staff) in
        chats
    {
        let empty = message_count == 0 && title == crate::chat_lock::UNTITLED;
        // A chat from before the person joined the staff is private, not staff work.
        let with_text = is_staff && !before_staff && (empty || !locked);
        let messages = if with_text {
            Some(
                sqlx::query_as::<_, ExportMessage>(
                    "SELECT id, role, content, created_at, usage_receipt_id \
                     FROM chat_messages WHERE chat_id = $1 AND NOT sealed \
                     ORDER BY created_at, id",
                )
                .bind(id)
                .fetch_all(&state.pool)
                .await?,
            )
        } else {
            None
        };
        out.push(ExportChat {
            id,
            title: with_text.then_some(title),
            created_at,
            updated_at,
            deleted_at,
            message_count,
            messages,
            note: match (with_text, locked) {
                (true, _) => None,
                (false, true) => Some(LOCKED_NOTE),
                (false, false) => Some(NOT_LOCKED_YET_NOTE),
            },
        });
    }
    Ok(out)
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct UsageCsvRow {
    created_at: DateTime<Utc>,
    request_id: String,
    model: String,
    tokens_in: i32,
    tokens_out: i32,
    spend_cents: f64,
    served_by: Option<String>,
    routed_via: Option<String>,
    receipt_verified: Option<String>,
    phase_receipt: Option<String>,
}

async fn usage_for(state: &AppState, person_id: Uuid) -> Result<Vec<UsageCsvRow>, AppError> {
    Ok(sqlx::query_as::<_, UsageCsvRow>(
        "SELECT u.created_at, u.request_id, u.model, u.tokens_in, u.tokens_out, \
                u.spend_cents::float8 AS spend_cents, u.served_by, \
                u.x_lucid_routed_via AS routed_via, \
                u.x_lucid_receipt_verified AS receipt_verified, u.x_phase_receipt AS phase_receipt \
         FROM usage_receipts u JOIN accounts a ON a.id = u.account_id \
         WHERE a.person_id = $1 ORDER BY u.created_at, u.id",
    )
    .bind(person_id)
    .fetch_all(&state.pool)
    .await?)
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn usage_csv(rows: &[UsageCsvRow]) -> String {
    let mut out = String::from(
        "created_at,request_id,model,tokens_in,tokens_out,spend_cents,served_by,routed_via,receipt_verified,phase_receipt\n",
    );
    for row in rows {
        let fields = [
            row.created_at.to_rfc3339(),
            row.request_id.clone(),
            row.model.clone(),
            row.tokens_in.to_string(),
            row.tokens_out.to_string(),
            format!("{:.4}", row.spend_cents),
            row.served_by.clone().unwrap_or_default(),
            row.routed_via.clone().unwrap_or_default(),
            row.receipt_verified.clone().unwrap_or_default(),
            row.phase_receipt.clone().unwrap_or_default(),
        ];
        let line: Vec<String> = fields.iter().map(|field| csv_field(field)).collect();
        out.push_str(&line.join(","));
        out.push('\n');
    }
    out
}

fn readme(
    person: &str,
    staff: &str,
    reason: &str,
    at: DateTime<Utc>,
    chats: &[ExportChat],
) -> String {
    let with_text = chats.iter().filter(|chat| chat.messages.is_some()).count();
    let without_text = chats.len() - with_text;
    let about_chats = if without_text == 0 {
        "- chats.json: every chat this organization still stores for this person,\n\
         \x20 with its messages and timestamps. Chats the person deleted are left out.\n"
    } else {
        "- chats.json: the number of messages and the dates of every chat this\n\
         \x20 organization still stores for this person. The text of member and guest\n\
         \x20 chats is not in this export. A note on each chat says why. Chats the person deleted are left out.\n"
    };
    format!(
        "Records export\n\
         ==============\n\n\
         Person: {person}\n\
         Exported: {at}\n\
         By: {staff}\n\
         Reason given: {reason}\n\
         Chats listed: {}\n\
         Chats with text: {with_text}\n\
         Chats without text: {without_text}\n\n\
         This folder holds:\n\
         {about_chats}\
         - usage.csv: the usage receipts kept for billing, one row per answer.\n\
         - person.json: the person's profile, without password data or saved keys.\n\
         - README.txt: this note.\n\n\
         Usage receipts are kept even when chat history is deleted, because they\n\
         are the organization's billing records. Nightly database backups may also\n\
         hold a copy of deleted chats until they age out under the backup setting.\n\
         Chats deleted by a person are not included in this export. This export is\n\
         written in the records log with its reason.\n",
        chats.len()
    )
}

// ---------------------------------------------------------------------------
// A small ZIP writer with stored (uncompressed) entries, so the export needs
// no extra dependency.
// ---------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let carry = crc & 1;
            crc >>= 1;
            if carry == 1 {
                crc ^= 0xedb8_8320;
            }
        }
    }
    !crc
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// Build a ZIP archive from named byte slices. Entries are stored without
/// compression; every file is small text.
pub fn zip_store(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    // A fixed 1980-01-01 00:00 timestamp keeps the export reproducible.
    let dos_time = 0u16;
    let dos_date = 0x21u16;

    for (name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;

        put_u32(&mut out, 0x0403_4b50);
        put_u16(&mut out, 20);
        put_u16(&mut out, 0);
        put_u16(&mut out, 0);
        put_u16(&mut out, dos_time);
        put_u16(&mut out, dos_date);
        put_u32(&mut out, crc);
        put_u32(&mut out, size);
        put_u32(&mut out, size);
        put_u16(&mut out, name.len() as u16);
        put_u16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        put_u32(&mut central, 0x0201_4b50);
        put_u16(&mut central, 20);
        put_u16(&mut central, 20);
        put_u16(&mut central, 0);
        put_u16(&mut central, 0);
        put_u16(&mut central, dos_time);
        put_u16(&mut central, dos_date);
        put_u32(&mut central, crc);
        put_u32(&mut central, size);
        put_u32(&mut central, size);
        put_u16(&mut central, name.len() as u16);
        put_u16(&mut central, 0);
        put_u16(&mut central, 0);
        put_u16(&mut central, 0);
        put_u16(&mut central, 0);
        put_u32(&mut central, 0);
        put_u32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }

    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    out.extend_from_slice(&central);
    put_u32(&mut out, 0x0605_4b50);
    put_u16(&mut out, 0);
    put_u16(&mut out, 0);
    put_u16(&mut out, files.len() as u16);
    put_u16(&mut out, files.len() as u16);
    put_u32(&mut out, central_size);
    put_u32(&mut out, central_offset);
    put_u16(&mut out, 0);
    out
}

/// `GET /admin/people/{id}/records/export?reason=...` (admin session): a ZIP
/// with chats.json, usage.csv, person.json and README.txt. Logged as `export`.
pub async fn export_person(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(person_id): Path<Uuid>,
    Query(query): Query<ReasonQuery>,
) -> Result<Response, AppError> {
    require_admin(&state.pool, &staff).await?;
    let reason = required_reason(&query.reason)?;
    let person = person_row(&state, person_id).await?;
    let person_name = person["display_name"]
        .as_str()
        .unwrap_or("person")
        .to_string();
    let staff_display = staff_name(&state, staff.id).await?;
    let at = Utc::now();

    let is_staff = person["role"] == "staff";
    let chats = chats_for(&state, person_id, is_staff).await?;
    let usage = usage_for(&state, person_id).await?;
    let chats_json = serde_json::to_vec_pretty(&chats).map_err(|error| {
        tracing::error!(%error, "failed to serialize chats for export");
        AppError::BadRequest("the export could not be prepared".into())
    })?;
    let person_json = serde_json::to_vec_pretty(&person).map_err(|error| {
        tracing::error!(%error, "failed to serialize person for export");
        AppError::BadRequest("the export could not be prepared".into())
    })?;
    let csv = usage_csv(&usage);
    let readme = readme(&person_name, &staff_display, &reason, at, &chats);

    let zip = zip_store(&[
        ("chats.json", &chats_json),
        ("usage.csv", csv.as_bytes()),
        ("person.json", &person_json),
        ("README.txt", readme.as_bytes()),
    ]);

    log(
        &state,
        "export",
        Some((person_id, person_name)),
        Some((staff.id, staff_display)),
        Some(&reason),
        chats.len() as i64,
    )
    .await?;

    let file_name = format!(
        "records-{}-{}.zip",
        person_id.to_string().split('-').next().unwrap_or("person"),
        at.format("%Y%m%d-%H%M%S")
    );
    let response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{file_name}\""),
        )
        .body(axum::body::Body::from(zip))
        .map_err(|_| AppError::BadRequest("the export could not be prepared".into()))?;
    Ok(response)
}

#[derive(Debug, Deserialize)]
pub struct DeleteRequest {
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct DeletedChats {
    pub deleted_chats: i64,
}

/// `DELETE /admin/people/{id}/records/chats` (admin session): delete one
/// person's chats and messages. Usage receipts stay, because they are the
/// organization's billing records. Logged as `delete_on_request`.
pub async fn delete_on_request(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(person_id): Path<Uuid>,
    Json(body): Json<DeleteRequest>,
) -> Result<Json<DeletedChats>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let reason = required_reason(&body.reason)?;
    let person = person_row(&state, person_id).await?;
    let person_name = person["display_name"]
        .as_str()
        .unwrap_or("person")
        .to_string();
    let staff_display = staff_name(&state, staff.id).await?;

    let deleted = delete_person_chats(&state, person_id).await?;
    log(
        &state,
        "delete_on_request",
        Some((person_id, person_name)),
        Some((staff.id, staff_display)),
        Some(&reason),
        deleted,
    )
    .await?;
    Ok(Json(DeletedChats {
        deleted_chats: deleted,
    }))
}
