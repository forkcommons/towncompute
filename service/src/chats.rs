//! Chat history for the member chat page (redesign step R2).
//!
//! A chat belongs to one person and is readable only by that person. Messages
//! are stored only when the organization keeps chat history. When it does not,
//! the chat page talks to `/v1/chat/completions` directly and keeps the
//! conversation in the browser tab.
//!
//! Sending a message streams the answer as OpenAI-shaped SSE, passes every
//! upstream chunk through unchanged, and appends one final event with the
//! receipt (served by, routing, model, tokens, receipt id). The assistant
//! message and one `usage_receipts` row are saved when the stream ends.
//!
//! The saved chats of members and guests are locked (see [`crate::chat_lock`]):
//! the hub can add to them but cannot read them back, so the page opens them
//! and sends the earlier messages along with each question. Staff chats are
//! saved as plain text.

use std::convert::Infallible;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::Session;
use crate::chat_lock::{self, Sealer};
use crate::{reference_id, router, AppError, AppState};

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ChatRow {
    pub id: Uuid,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// True when `title` is locked and only the person's own key opens it.
    pub sealed: bool,
    /// True for a chat from before the person joined the staff: private and read-only.
    pub before_staff: bool,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct MessageRow {
    pub id: Uuid,
    pub role: String,
    pub content: String,
    pub created_at: DateTime<Utc>,
    pub usage_receipt_id: Option<Uuid>,
    /// Receipt facts for an answer, so a reloaded chat still shows where the
    /// answer came from.
    pub served_by: Option<String>,
    pub model: Option<String>,
    pub routed_via: Option<String>,
    pub receipt_verified: Option<String>,
    pub phase_receipt: Option<String>,
    pub request_id: Option<String>,
    /// Web sources shown under this answer, `[{"n","title","url","snippet"}]`.
    /// A locked message holds one sealed string here instead.
    pub sources: Option<Value>,
    /// True when `content` and `sources` are locked.
    pub sealed: bool,
}

#[derive(Debug, Serialize)]
pub struct ChatDetail {
    #[serde(flatten)]
    pub chat: ChatRow,
    pub messages: Vec<MessageRow>,
}

async fn keep_history(state: &AppState) -> Result<bool, AppError> {
    Ok(
        sqlx::query_scalar("SELECT keep_chat_history FROM org_settings WHERE id")
            .fetch_one(&state.pool)
            .await?,
    )
}

async fn retention_days(state: &AppState) -> Result<Option<i32>, AppError> {
    Ok(
        sqlx::query_scalar("SELECT chat_retention_days FROM org_settings WHERE id")
            .fetch_one(&state.pool)
            .await?,
    )
}

async fn account_for(state: &AppState, person_id: Uuid) -> Result<Uuid, AppError> {
    sqlx::query_scalar("SELECT id FROM accounts WHERE person_id = $1 ORDER BY created_at LIMIT 1")
        .bind(person_id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or(AppError::Forbidden)
}

/// Drop chats older than the retention window (soft delete). `None` keeps all.
async fn apply_retention(state: &AppState, person_id: Uuid) -> Result<(), AppError> {
    let Some(days) = retention_days(state).await? else {
        return Ok(());
    };
    sqlx::query(
        "UPDATE chats SET deleted_at = now() WHERE person_id = $1 AND deleted_at IS NULL \
         AND updated_at <= now() - make_interval(days => $2)",
    )
    .bind(person_id)
    .bind(days)
    .execute(&state.pool)
    .await?;
    Ok(())
}

/// `GET /me/chats`: this person's chats, newest first.
pub async fn list(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<ChatRow>>, AppError> {
    crate::notice::require_accepted(&state.pool, session.id, &session.role).await?;
    apply_retention(&state, session.id).await?;
    let rows = sqlx::query_as::<_, ChatRow>(
        "SELECT id, title, created_at, updated_at, sealed, before_staff FROM chats \
         WHERE person_id = $1 AND deleted_at IS NULL \
         ORDER BY updated_at DESC, created_at DESC, id DESC",
    )
    .bind(session.id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

/// `POST /me/chats`: start an empty chat.
pub async fn create(
    State(state): State<AppState>,
    session: Session,
) -> Result<(StatusCode, Json<ChatRow>), AppError> {
    crate::notice::require_accepted(&state.pool, session.id, &session.role).await?;
    if !keep_history(&state).await? {
        return Err(AppError::Forbidden);
    }
    // A member's or guest's chat is never started without a key to lock it.
    if chat_lock::applies_to(&session.role) {
        chat_lock::sealer_for(&state.pool, session.id).await?;
    }
    let row = sqlx::query_as::<_, ChatRow>(
        "INSERT INTO chats (person_id) VALUES ($1) \
         RETURNING id, title, created_at, updated_at, sealed, before_staff",
    )
    .bind(session.id)
    .fetch_one(&state.pool)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn load_chat(state: &AppState, person_id: Uuid, chat_id: Uuid) -> Result<ChatRow, AppError> {
    sqlx::query_as::<_, ChatRow>(
        "SELECT id, title, created_at, updated_at, sealed, before_staff FROM chats \
         WHERE id = $1 AND person_id = $2 AND deleted_at IS NULL",
    )
    .bind(chat_id)
    .bind(person_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::NotFound("chat not found".into()))
}

/// `GET /me/chats/:id`: one chat and its messages. Another person's chat is a
/// 404, exactly like a chat that does not exist.
pub async fn get(
    State(state): State<AppState>,
    session: Session,
    Path(chat_id): Path<Uuid>,
) -> Result<Json<ChatDetail>, AppError> {
    crate::notice::require_accepted(&state.pool, session.id, &session.role).await?;
    apply_retention(&state, session.id).await?;
    let chat = load_chat(&state, session.id, chat_id).await?;
    let messages = sqlx::query_as::<_, MessageRow>(
        "SELECT m.id, m.role, m.content, m.created_at, m.usage_receipt_id, \
                u.served_by, u.model, u.x_lucid_routed_via AS routed_via, \
                u.x_lucid_receipt_verified AS receipt_verified, \
                u.x_phase_receipt AS phase_receipt, u.request_id, m.sources, m.sealed \
         FROM chat_messages m LEFT JOIN usage_receipts u ON u.id = m.usage_receipt_id \
         WHERE m.chat_id = $1 ORDER BY m.created_at, m.id",
    )
    .bind(chat_id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(ChatDetail { chat, messages }))
}

/// `DELETE /me/chats/:id`: delete the chat and its messages for good. Usage
/// receipts stay because they hold no chat text.
pub async fn delete(
    State(state): State<AppState>,
    session: Session,
    Path(chat_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    crate::notice::require_accepted(&state.pool, session.id, &session.role).await?;
    let mut tx = state.pool.begin().await?;
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM chats WHERE id = $1 AND person_id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(chat_id)
    .bind(session.id)
    .fetch_optional(&mut *tx)
    .await?;
    if found.is_none() {
        return Err(AppError::NotFound("chat not found".into()));
    }
    sqlx::query("DELETE FROM chat_messages WHERE chat_id = $1")
        .bind(chat_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM chats WHERE id = $1 AND person_id = $2")
        .bind(chat_id)
        .bind(session.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// One earlier message, sent by the page because the hub cannot read it.
#[derive(Debug, Deserialize)]
pub struct HistoryMessage {
    pub role: String,
    pub content: String,
}

/// The most earlier text a page may send with a question. The page leaves out
/// the oldest messages to stay under it (`HISTORY_MAX_BYTES` in chatLock.ts).
const HISTORY_MAX_BYTES: usize = 256 * 1024;
const HISTORY_MAX_MESSAGES: usize = 400;

fn check_history(history: &[HistoryMessage]) -> Result<(), AppError> {
    let bytes: usize = history.iter().map(|message| message.content.len()).sum();
    if bytes > HISTORY_MAX_BYTES || history.len() > HISTORY_MAX_MESSAGES {
        return Err(AppError::Coded {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: "chat_too_long",
            message: "This chat is too long to continue. Start a new chat.".into(),
        });
    }
    // Only the two chat roles: a page must not add instructions of its own.
    if history
        .iter()
        .any(|message| !matches!(message.role.as_str(), "user" | "assistant"))
    {
        return Err(AppError::BadRequest(
            "an earlier message is not valid".into(),
        ));
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct MessageRequest {
    #[serde(default)]
    pub content: String,
    /// Re-send the last question and replace the last answer.
    #[serde(default)]
    pub regenerate: bool,
    #[serde(default)]
    pub model: Option<String>,
    /// The page language: only "en" and "es" are used, anything else is "en".
    #[serde(default)]
    pub lang: Option<String>,
    /// Kept so older pages that still send it keep working. Search is now
    /// automatic, so the value is ignored.
    #[serde(default)]
    #[allow(dead_code)]
    pub web_search: bool,
    /// Locked chats only: the earlier messages, opened by the page. After a
    /// regenerate request the last one is the question to answer again.
    #[serde(default)]
    pub history: Vec<HistoryMessage>,
    /// Locked chats only: the key the page holds. The hub refuses a question
    /// from a page whose key is not the one it would lock the answer with.
    #[serde(default)]
    pub public_key: Option<String>,
}

fn title_for(content: &str) -> String {
    let trimmed = content.trim();
    let title: String = trimmed.chars().take(40).collect();
    if title.is_empty() {
        chat_lock::UNTITLED.into()
    } else {
        title
    }
}

/// Text as it is saved: locked when there is a sealer, plain for staff.
fn stored_text(sealer: Option<&Sealer>, text: &str) -> Result<String, AppError> {
    match sealer {
        Some(sealer) => sealer.seal(text),
        None => Ok(text.to_string()),
    }
}

fn sse(body: Value) -> Bytes {
    Bytes::from(format!("data: {body}\n\n"))
}

/// `POST /me/chats/:id/messages`: store the question, stream the answer and
/// store the answer with its receipt when the stream ends.
pub async fn post_message(
    State(state): State<AppState>,
    session: Session,
    Path(chat_id): Path<Uuid>,
    Json(body): Json<MessageRequest>,
) -> Result<Response, AppError> {
    crate::notice::require_accepted(&state.pool, session.id, &session.role).await?;
    if !keep_history(&state).await? {
        return Err(AppError::Forbidden);
    }
    // Only a member's or guest's page sends a key. When it arrives with a staff
    // session, somebody signed in as staff in another tab: the question would be
    // saved without a lock, so it is refused.
    if !chat_lock::applies_to(&session.role) && body.public_key.is_some() {
        return Err(AppError::Coded {
            status: StatusCode::CONFLICT,
            code: "signed_in_changed",
            message:
                "Another person signed in on this browser. Nothing was sent. Reload this page."
                    .into(),
        });
    }
    let chat = load_chat(&state, session.id, chat_id).await?;
    // Members and guests: everything saved from here on is sealed to their own
    // stored key. Staff: plain, and a chat locked before the person joined the
    // staff can be read but not continued, so staff work is never locked away.
    let sealer = if chat_lock::applies_to(&session.role) {
        let sealer = chat_lock::sealer_for(&state.pool, session.id).await?;
        if body.public_key.as_deref() != Some(sealer.public_key_base64().as_str()) {
            return Err(chat_lock::key_changed());
        }
        check_history(&body.history)?;
        Some(sealer)
    } else {
        if chat.sealed || chat.before_staff {
            return Err(AppError::Coded {
                status: StatusCode::CONFLICT,
                code: "chat_read_only",
                message: "This chat is locked and can only be read. Start a new chat.".into(),
            });
        }
        None
    };
    let account_id = account_for(&state, session.id).await?;
    let model = match body.model.clone().filter(|model| !model.trim().is_empty()) {
        Some(model) => model,
        None => crate::lucid_admin::member_model(&state.pool)
            .await
            .unwrap_or_else(|| state.default_model.clone()),
    };

    // Regenerate keeps the old answer until a new one succeeds (COR-6). The
    // question is not stored until the allowance and the AI both accept it
    // (COR-7), so a refused or failed send leaves no trace.
    let mut replaced_message_id: Option<Uuid> = None;
    let mut new_content: Option<String> = None;
    if body.regenerate {
        replaced_message_id = sqlx::query_scalar(
            "SELECT id FROM chat_messages WHERE chat_id = $1 AND role = 'assistant' \
             ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(chat_id)
        .fetch_optional(&state.pool)
        .await?;
    } else {
        let content = body.content.trim();
        if content.is_empty() {
            return Err(AppError::BadRequest("type a message first".into()));
        }
        new_content = Some(content.to_string());
    }

    let mut messages: Vec<Value> = if sealer.is_some() {
        body.history
            .iter()
            .map(|message| json!({ "role": message.role, "content": message.content }))
            .collect()
    } else {
        let history: Vec<(Uuid, String, String)> = sqlx::query_as(
            "SELECT id, role, content FROM chat_messages WHERE chat_id = $1 \
             ORDER BY created_at, id",
        )
        .bind(chat_id)
        .fetch_all(&state.pool)
        .await?;
        history
            .into_iter()
            // A regenerated answer is not part of the prompt the model sees.
            .filter(|(id, _, _)| Some(*id) != replaced_message_id)
            .map(|(_, role, content)| json!({ "role": role, "content": content }))
            .collect()
    };
    if let Some(content) = &new_content {
        messages.push(json!({ "role": "user", "content": content }));
    }
    if messages.is_empty() {
        return Err(AppError::BadRequest("type a message first".into()));
    }

    let local_only = crate::local_only::enabled(&state).await;
    let mut reservation = match crate::chat_precheck(
        &state,
        session.id,
        &session.role,
        account_id,
        &model,
        local_only,
    )
    .await
    {
        Ok(reservation) => reservation,
        Err(response) => return Ok(response),
    };

    // Web search (automatic, one message only): the plan says whether to
    // search and with what phrases; our code searches and keeps the best
    // passages. Any results go in as untrusted data just before that question,
    // for this request only, and are never stored or reused.
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let query = match &new_content {
        Some(content) => content.clone(),
        None => messages
            .iter()
            .rev()
            .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
            .and_then(|message| message.get("content"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    };
    let lang = crate::web_search::normalize_lang(body.lang.as_deref());
    let run =
        crate::web_search::run(&state, &model, &messages, &query, &today, local_only, lang).await;
    let mut saved_sources: Option<Value> = None;
    if !run.sources.is_empty() {
        let block = crate::web_search::prompt_block(&run.sources, &today);
        if let Some(index) = messages
            .iter()
            .rposition(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        {
            messages.insert(index, json!({ "role": "system", "content": block }));
        }
        // Passages are for this prompt only; the saved sources stay small.
        let stored: Vec<Value> = run
            .sources
            .iter()
            .map(|source| {
                json!({
                    "n": source.n,
                    "title": source.title,
                    "url": source.url,
                    "snippet": source.snippet,
                })
            })
            .collect();
        saved_sources = Some(Value::Array(stored));
    }
    let listed: Vec<Value> = run
        .sources
        .iter()
        .map(|source| {
            json!({
                "n": source.n,
                "title": source.title,
                "url": source.url,
                "snippet": source.snippet,
            })
        })
        .collect();
    let search_event = Some(json!({
        "towncompute_web_search": {
            "status": run.status,
            "sources": listed,
            "queries": run.queries,
            "planner": run.planner.map(|planner| planner.as_str()),
        }
    }));

    let request = json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    let started = match router::chat_stream(&state, request, local_only).await {
        Ok(started) => started,
        Err(router::RouteFailure::Unreachable) => {
            reservation.release().await;
            tracing::error!("no AI provider answered");
            return Ok(crate::error_response_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "The AI is busy right now. Please try again in a minute.",
                "ai_busy",
            ));
        }
        Err(router::RouteFailure::NoProvider) => {
            reservation.release().await;
            return Ok(crate::error_response_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "The AI is not set up yet.",
                "ai_not_configured",
            ));
        }
        Err(router::RouteFailure::UpstreamError { status, body }) => {
            reservation.release().await;
            let reference = reference_id();
            tracing::error!(status, %reference, body_len = body.len(), "upstream AI error");
            return Ok(crate::error_response_code(
                StatusCode::BAD_GATEWAY,
                &format!("The AI is not reachable right now. Please try again in a minute. Reference {reference}."),
                "ai_error",
            ));
        }
    };

    // The upstream accepted the request; store the question now. If the stream
    // later fails, this row is removed again so a retry is not a duplicate.
    let question_id: Option<Uuid> = if let Some(content) = &new_content {
        let saved_content = stored_text(sealer.as_ref(), content)?;
        let saved_title = stored_text(sealer.as_ref(), &title_for(content))?;
        let id: Result<Option<Uuid>, sqlx::Error> = sqlx::query_scalar(
            "INSERT INTO chat_messages (chat_id, role, content, sealed) \
             SELECT $1, 'user', $2, $3 WHERE NOT $3 OR EXISTS ( \
                 SELECT 1 FROM chat_keys WHERE person_id = $4 AND public_key = $5 FOR SHARE) \
             RETURNING id",
        )
        .bind(chat_id)
        .bind(&saved_content)
        .bind(sealer.is_some())
        .bind(session.id)
        .bind(sealer.as_ref().map(Sealer::public_key_bytes))
        .fetch_optional(&state.pool)
        .await;
        let id = match id {
            // The person started over on another device while the AI was silent.
            // Nothing may be saved under the old key.
            Ok(None) => {
                reservation.release().await;
                return Err(chat_lock::key_changed());
            }
            Ok(id) => id,
            Err(error) => {
                tracing::error!(%error, "failed to save the question");
                None
            }
        };
        if let Err(error) = sqlx::query(
            "UPDATE chats SET title = CASE WHEN title = $4 THEN $2 ELSE title END, \
                 sealed = CASE WHEN title = $4 THEN $3 ELSE sealed END, \
                 updated_at = now() WHERE id = $1",
        )
        .bind(chat_id)
        .bind(&saved_title)
        .bind(sealer.is_some())
        .bind(chat_lock::UNTITLED)
        .execute(&state.pool)
        .await
        {
            tracing::error!(%error, "failed to title the chat");
        }
        id
    } else {
        None
    };

    let pool = state.pool.clone();
    let served_by = started.served_by.clone();
    let provider_kind = started.provider_kind.clone();
    let provider_id = started.provider_id;
    let model = started.model.clone();
    let routed_via = started.routed_via.clone();
    let trust_label = started.trust_label.clone();
    let receipt_verified = started.receipt_verified.clone();
    let phase_receipt = started.phase_receipt.clone();
    let lucid_route = started.lucid_route.clone();
    let lucid_verification = started.lucid_verification.clone();
    let lucid_route_explanation = started.lucid_route_explanation.clone();
    let response_served_by = served_by.clone();
    let mut upstream = started.response.bytes_stream();
    let first_chunk = started.first_chunk;
    let strip_thinking = started.strip_thinking;
    let stall = started.stall;
    let notice = started.notice;

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(32);
    tokio::spawn(async move {
        let mut accumulated: Vec<u8> = Vec::new();
        let mut filter = crate::strata::LiveFilter::default();

        // Tell the page what the search did before the first answer chunk.
        if let Some(event) = search_event {
            let _ = tx.send(Ok(sse(event))).await;
        }

        // A plain line before the answer (waiting for a slot, or a fallback).
        // It is shown to the member but not stored with the answer.
        if let Some(notice) = notice {
            let line = json!({
                "id": "towncompute-notice",
                "object": "chat.completion.chunk",
                "model": model,
                "choices": [{ "index": 0, "delta": { "content": notice } }],
            });
            let _ = tx.send(Ok(sse(line))).await;
        }

        let mut stalled = false;
        let mut failed = false;
        if let Some(chunk) = first_chunk {
            let out = if strip_thinking {
                filter.push(&chunk)
            } else {
                chunk
            };
            if !out.is_empty() {
                accumulated.extend_from_slice(&out);
                if tx.send(Ok(Bytes::from(out))).await.is_err() {
                    reservation.release().await;
                    if let Some(id) = question_id {
                        let _ = sqlx::query("DELETE FROM chat_messages WHERE id = $1")
                            .bind(id)
                            .execute(&pool)
                            .await;
                    }
                    return;
                }
            }
        }

        loop {
            let next = match stall {
                Some(stall) => match tokio::time::timeout(stall, upstream.next()).await {
                    Ok(next) => next,
                    Err(_) => {
                        stalled = true;
                        break;
                    }
                },
                None => upstream.next().await,
            };
            let Some(item) = next else { break };
            match item {
                Ok(chunk) => {
                    let out = if strip_thinking {
                        filter.push(&chunk)
                    } else {
                        chunk.to_vec()
                    };
                    if out.is_empty() {
                        continue;
                    }
                    accumulated.extend_from_slice(&out);
                    if tx.send(Ok(Bytes::from(out))).await.is_err() {
                        break;
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "chat stream read failed");
                    failed = true;
                    let _ = tx
                        .send(Ok(sse(json!({
                            "error": "The answer stopped early. Please try again."
                        }))))
                        .await;
                    break;
                }
            }
        }
        if strip_thinking && !stalled {
            let tail = filter.finish();
            if !tail.is_empty() {
                accumulated.extend_from_slice(&tail);
                let _ = tx.send(Ok(Bytes::from(tail))).await;
            }
        }
        if stalled {
            failed = true;
            let _ = tx
                .send(Ok(sse(json!({
                    "error": "That took too long. Please try again."
                }))))
                .await;
        }

        // A broken or stalled answer is not billed and is not stored, so a
        // retry is not a second charge or a duplicate question (COR-5).
        if failed {
            reservation.release().await;
            if let Some(id) = question_id {
                let _ = sqlx::query("DELETE FROM chat_messages WHERE id = $1")
                    .bind(id)
                    .execute(&pool)
                    .await;
            }
            let _ = tx
                .send(Ok(sse(json!({ "done": true, "failed": true }))))
                .await;
            return;
        }

        let facts = router::read_stream_facts(&accumulated);
        // A LUCID answer whose final frame reports a verification error is a
        // failed answer: not billed, not stored, and the page offers a retry
        // exactly like a broken stream. A backup provider's `error` chunk
        // keeps today's behavior.
        if router::answer_failed_by_lucid(provider_kind == "lucid", facts.lucid_error) {
            reservation.release().await;
            if let Some(id) = question_id {
                let _ = sqlx::query("DELETE FROM chat_messages WHERE id = $1")
                    .bind(id)
                    .execute(&pool)
                    .await;
            }
            let _ = tx
                .send(Ok(sse(json!({ "done": true, "failed": true }))))
                .await;
            return;
        }
        // The value LUCID reports at the end of the answer wins over the one
        // in the stream's start headers.
        let receipt_verified =
            router::final_or_header(facts.receipt_verified.clone(), receipt_verified);
        let trust_label = router::final_or_header(facts.trust_label.clone(), trust_label);
        let lucid_verification =
            router::final_or_header(facts.verification.clone(), lucid_verification);
        let answer_model = facts.model.clone().unwrap_or_else(|| model.clone());
        let request_id = facts
            .request_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        // Strata runs on the organization's own computers: it costs nothing.
        let cost_cents = if provider_kind == "strata" {
            0.0
        } else {
            let (in_price, out_price) =
                router::price_for(&pool, &provider_kind, &answer_model).await;
            (facts.tokens_in as f64 / 1000.0) * in_price
                + (facts.tokens_out as f64 / 1000.0) * out_price
        };

        // Settle the reservation and save the receipt, the answer and the
        // regenerate swap in one transaction. Our own uuid is the receipt's
        // idempotency key; the provider's request id is display data only and
        // may repeat (COR-8).
        let receipt_id = Uuid::new_v4();
        let mut saved = false;
        let mut db_tx = match pool.begin().await {
            Ok(tx) => Some(tx),
            Err(error) => {
                tracing::error!(%error, "failed to save usage receipt");
                None
            }
        };
        // (The guard releases the reservation if no connection was available.)
        if let Some(mut tx) = db_tx.take() {
            let deleted = sqlx::query("DELETE FROM allowance_reservations WHERE id = $1")
                .bind(reservation.id())
                .execute(&mut *tx)
                .await;
            if let Err(error) = deleted {
                tracing::warn!(%error, "could not release an allowance reservation");
            }
            let receipt = sqlx::query(
                "INSERT INTO usage_receipts \
                 (id, account_id, provider_id, request_id, model, tokens_in, tokens_out, spend_cents, \
                  x_lucid_routed_via, x_lucid_trust_label, x_lucid_receipt_verified, x_phase_receipt, \
                  x_lucid_route, x_lucid_verification, x_lucid_route_explanation, served_by) \
                 VALUES ($1, $2, $3, $4, $5, $6::int, $7::int, $8::numeric, $9, $10, $11, $12, \
                         $13, $14, $15, $16) \
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(receipt_id)
            .bind(account_id)
            .bind(provider_id)
            .bind(&request_id)
            .bind(&answer_model)
            .bind(facts.tokens_in)
            .bind(facts.tokens_out)
            .bind(cost_cents)
            .bind(&routed_via)
            .bind(&trust_label)
            .bind(&receipt_verified)
            .bind(&phase_receipt)
            .bind(&lucid_route)
            .bind(&lucid_verification)
            .bind(&lucid_route_explanation)
            .bind(&served_by)
            .execute(&mut *tx)
            .await;
            match receipt {
                Ok(_) => {
                    // A chat deleted while the answer streamed is now gone for
                    // good. Lock its row so a delete waits for this transaction;
                    // when it is already gone, skip the answer and still save
                    // the receipt (a foreign key failure would abort the whole
                    // transaction and lose the receipt).
                    let chat_exists: bool = match sqlx::query_scalar::<_, Uuid>(
                        "SELECT id FROM chats WHERE id = $1 FOR SHARE",
                    )
                    .bind(chat_id)
                    .fetch_optional(&mut *tx)
                    .await
                    {
                        Ok(found) => found.is_some(),
                        Err(error) => {
                            tracing::error!(%error, "failed to lock chat for the answer");
                            false
                        }
                    };
                    // The answer and its sources as they are saved. When they
                    // cannot be locked they are not saved at all.
                    let stored = match &sealer {
                        Some(sealer) => sealer.seal(&facts.text).and_then(|text| {
                            let sources = saved_sources
                                .as_ref()
                                .map(|sources| sealer.seal_json(sources))
                                .transpose()?;
                            Ok((text, sources))
                        }),
                        None => Ok((facts.text.clone(), saved_sources.clone())),
                    };
                    if let (true, Ok((answer, sources))) = (chat_exists, stored) {
                        if !facts.text.is_empty() {
                            if let Err(error) = sqlx::query(
                                "INSERT INTO chat_messages \
                                 (chat_id, role, content, usage_receipt_id, sources, sealed) \
                                 VALUES ($1, 'assistant', $2, $3, $4, $5)",
                            )
                            .bind(chat_id)
                            .bind(&answer)
                            .bind(receipt_id)
                            .bind(sources)
                            .bind(sealer.is_some())
                            .execute(&mut *tx)
                            .await
                            {
                                tracing::error!(%error, "failed to save chat answer");
                            }
                        }
                        // Replace the old answer only now that the new one is
                        // saved; a failed regenerate keeps it (COR-6).
                        if let Some(old) = replaced_message_id {
                            if let Err(error) =
                                sqlx::query("DELETE FROM chat_messages WHERE id = $1")
                                    .bind(old)
                                    .execute(&mut *tx)
                                    .await
                            {
                                tracing::error!(%error, "failed to remove the old answer");
                            }
                        }
                        if let Err(error) =
                            sqlx::query("UPDATE chats SET updated_at = now() WHERE id = $1")
                                .bind(chat_id)
                                .execute(&mut *tx)
                                .await
                        {
                            tracing::error!(%error, "failed to touch chat");
                        }
                    }
                    match tx.commit().await {
                        Ok(()) => {
                            reservation.finish();
                            saved = true;
                        }
                        Err(error) => tracing::error!(%error, "failed to save usage receipt"),
                    }
                }
                Err(error) => {
                    tracing::error!(%error, "failed to save usage receipt");
                    let _ = tx.rollback().await;
                }
            }
        }
        let receipt_id = if saved { Some(receipt_id) } else { None };

        let final_event = json!({
            "done": true,
            "receipt_id": receipt_id,
            "request_id": request_id,
            "served_by": served_by,
            "provider_kind": provider_kind,
            "routed_via": routed_via,
            "receipt_verified": receipt_verified,
            "phase_receipt": phase_receipt,
            "model": answer_model,
            "tokens_in": facts.tokens_in,
            "tokens_out": facts.tokens_out,
        });
        let _ = tx.send(Ok(sse(final_event))).await;
    });

    let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(stream))
        .map_err(|_| AppError::BadRequest("could not start the answer".into()))?;
    response.headers_mut().insert(
        header::HeaderName::from_static("x-towncompute-served-by"),
        HeaderValue::from_str(&response_served_by)
            .unwrap_or_else(|_| HeaderValue::from_static("unknown")),
    );
    Ok(response)
}
