//! Full LUCID control from "Your machines".
//!
//! Every route here forwards only the fields LUCID's control API documents,
//! turns LUCID's answers into plain sentences, and writes one `lucid_actions`
//! line per change. Plain staff may read; only staff admins may change.

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use base64::Engine;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::accounts::require_admin;
use crate::auth::{Session, StaffSession};
use crate::lucid_admin::{
    bool_at, downloaded, member_model, models_on_device, number_at, os_name, require_staff_admin,
    string_at, strip_latest,
};
use crate::{AppError, AppState};

async fn require_any_staff(session: &Session) -> Result<(), AppError> {
    if session.role == "staff" {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// One line per change in `lucid_actions`. A log failure never fails the
/// action itself; the action already happened in LUCID or was already refused.
async fn log_action(
    state: &AppState,
    session: &Session,
    action: &str,
    detail: Option<&str>,
    outcome: &str,
    message: &str,
) {
    let result = sqlx::query(
        "INSERT INTO lucid_actions (person_id, person_name, action, detail, outcome, message) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(session.id)
    .bind(&session.display_name)
    .bind(action)
    .bind(detail)
    .bind(outcome)
    .bind(message)
    .execute(&state.pool)
    .await;
    if let Err(error) = result {
        tracing::warn!(%error, "could not write the AI engine action log");
    }
}

/// Forward one change to LUCID and write the action log line either way.
async fn forward_change(
    state: &AppState,
    session: &Session,
    action: &str,
    detail: Option<&str>,
    path: &str,
    body: Value,
) -> Result<Value, AppError> {
    match state.lucid_admin.post(state, path, &body).await {
        Ok(value) => {
            log_action(state, session, action, detail, "ok", "").await;
            Ok(value)
        }
        Err(error) => {
            log_action(
                state,
                session,
                action,
                detail,
                error.outcome(),
                &error.message(),
            )
            .await;
            Err(error.into())
        }
    }
}

/// `GET /admin/lucid/overview`: everything the "Your machines" page shows.
pub async fn overview(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    require_any_staff(&session).await?;

    // Everything at once: a real engine takes a second or two per read, and
    // the page should not wait for seven of them in a row.
    let (status, peers, telemetry, models, runtime, cluster, probe) = tokio::join!(
        state.lucid_admin.get(&state, "/status"),
        state.lucid_admin.get(&state, "/peers"),
        state.lucid_admin.get(&state, "/telemetry"),
        state.lucid_admin.get(&state, "/models"),
        state.lucid_admin.get(&state, "/runtime"),
        state.lucid_admin.get(&state, "/cluster"),
        state.lucid_admin.get(&state, "/probe"),
    );
    let status = match status {
        Ok(status) => status,
        Err(error) => {
            return Ok(Json(json!({
                "reachable": false,
                "message": error.message(),
                "starter_models": state.lucid_admin.catalog().rows(&[]),
            })));
        }
    };
    let peers = peers.ok();
    let telemetry = telemetry.ok();
    let models = models.ok();
    let runtime = runtime.ok();
    let cluster = cluster.ok();
    let probe = probe.ok();

    let hardware = runtime
        .as_ref()
        .and_then(|value| value.get("hardware"))
        .cloned()
        .unwrap_or(Value::Null);
    let queue = telemetry
        .as_ref()
        .and_then(|value| value.get("queue"))
        .cloned()
        .unwrap_or(Value::Null);
    let name = string_at(&hardware, &["device_name"])
        .filter(|name| !name.trim().is_empty())
        .or_else(|| string_at(&status, &["device_name"]))
        .unwrap_or_else(|| "This computer".to_string());

    let this_machine = json!({
        "name": name,
        "os": os_name(&string_at(&hardware, &["os"]).unwrap_or_default()),
        "gpu_name": string_at(&hardware, &["gpu_name"]),
        "gpu_backend": string_at(&hardware, &["gpu_backend"]),
        "memory_total_bytes": number_at(&hardware, &["total_memory_bytes"]),
        "memory_free_bytes": number_at(&hardware, &["available_memory_bytes"]),
        "disk_free_bytes": number_at(&hardware, &["free_disk_bytes"]),
        "busy": number_at(&queue, &["active_slots"]).unwrap_or(0) > 0,
        "queued": number_at(&queue, &["queued"]).unwrap_or(0),
        "max_slots": number_at(&queue, &["max_slots"]).unwrap_or(0),
        "paused_reason": status.get("paused_reason").cloned().unwrap_or(Value::Null),
    });

    // Nicknames staff gave the computers LUCID found.
    let names: HashMap<String, String> =
        sqlx::query_as::<_, (String, String)>("SELECT peer_id, nickname FROM lucid_peer_names")
            .fetch_all(&state.pool)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();

    let peer_rows: Vec<Value> = peers
        .as_ref()
        .and_then(|value| value.get("peers"))
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    let peer_id = string_at(row, &["peer_id"]).unwrap_or_default();
                    json!({
                        "peer_id": peer_id,
                        "path": string_at(row, &["path"]),
                        "authorized": bool_at(row, &["authorized"]),
                        "nickname": names.get(&peer_id).cloned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let member_model = member_model(&state.pool)
        .await
        .unwrap_or_else(|| state.default_model.clone());
    let model_rows = overview_models(models.as_ref(), &member_model);
    let downloaded_names = models_on_device(&models.clone().unwrap_or(Value::Null));
    let starter_models = state.lucid_admin.catalog().rows(&downloaded_names);

    let cluster_value = cluster.unwrap_or(Value::Null);
    let cluster_present = !cluster_value.is_null();
    let settings = json!({
        "manual_pause": bool_at(&status, &["policy", "manual_pause"]),
        "auto_pause_on_battery": bool_at(&status, &["policy", "auto_pause_on_battery"]),
        "thermal_limit_c": status.get("policy").and_then(|p| p.get("thermal_limit_c")).cloned().unwrap_or(Value::Null),
        "max_concurrent_remote_jobs": status.get("policy").and_then(|p| p.get("max_concurrent_remote_jobs")).cloned().unwrap_or(Value::Null),
        "serve_model_content": status.get("serve_model_content").cloned().unwrap_or(Value::Bool(false)),
        "providing_enabled": bool_at(&status, &["providing_enabled"]),
        "paused_reason": status.get("paused_reason").cloned().unwrap_or(Value::Null),
        "cluster_enabled": if cluster_present { bool_at(&cluster_value, &["cluster_enabled"]) } else { bool_at(&status, &["cluster_enabled"]) },
        "cluster_rpc_peers": cluster_value.get("cluster_rpc_peers").cloned().unwrap_or_else(|| json!([])),
        "cluster_tensor_split": cluster_value.get("cluster_tensor_split").cloned().unwrap_or(Value::Null),
        "cluster_helper_budget_bytes": cluster_value.get("cluster_helper_budget_bytes").cloned().unwrap_or(Value::Null),
        "cluster_auto_split": bool_at(&cluster_value, &["cluster_auto_split"]),
        "cluster_slice_overrides": cluster_value.get("cluster_slice_overrides").cloned().unwrap_or_else(|| json!({})),
    });

    Ok(Json(json!({
        "reachable": true,
        "this_machine": this_machine,
        "settings": settings,
        "peers": peer_rows,
        "peer_count": number_at(&status, &["peer_count"]).unwrap_or(peer_rows.len() as i64),
        "active_path": status.get("active_path").cloned().unwrap_or(Value::Null),
        "models": model_rows,
        "starter_models": starter_models,
        "model_dirs": models.as_ref().and_then(|v| v.get("model_dirs")).cloned().unwrap_or_else(|| json!([])),
        "member_model": member_model,
        "runtime": runtime.unwrap_or(Value::Null),
        "cluster": cluster_value,
        "probe": probe.unwrap_or(Value::Null),
    })))
}

/// One row per model, with `phi4-mini` and `phi4-mini:latest` shown once.
fn overview_models(models: Option<&Value>, member_model: &str) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let member_key = strip_latest(member_model);
    if let Some(list) = models
        .and_then(|value| value.get("models"))
        .and_then(Value::as_array)
    {
        for row in list {
            let id = string_at(row, &["id"]).unwrap_or_default();
            let name = string_at(row, &["name"]).unwrap_or_else(|| id.clone());
            let entry = json!({
                "id": id,
                "name": name,
                "size_bytes": number_at(row, &["size_bytes"]),
                "downloaded": downloaded(row),
                "on_device": bool_at(row, &["on_device"]),
                "fits_hardware": bool_at(row, &["fits_hardware"]),
                "source": string_at(row, &["source"]),
                "provided": bool_at(row, &["providing"]),
                "local_path": string_at(row, &["local_path"]),
                "quantization": string_at(row, &["quantization"]),
                "cid": string_at(row, &["cid"]),
                "in_use_for_members": strip_latest(&name) == member_key
                    || strip_latest(&id) == member_key,
            });
            let key = strip_latest(&name).to_string();
            match seen.iter().position(|seen| seen == &key) {
                Some(at) if downloaded(row) && !bool_at(&rows[at], &["downloaded"]) => {
                    rows[at] = entry
                }
                Some(_) => {}
                None => {
                    seen.push(key);
                    rows.push(entry);
                }
            }
        }
    }
    rows
}

macro_rules! proxy_get_handler {
    ($name:ident, $path:literal, $doc:literal) => {
        #[doc = $doc]
        pub async fn $name(
            State(state): State<AppState>,
            session: Session,
        ) -> Result<Json<Value>, AppError> {
            require_any_staff(&session).await?;
            let value = state.lucid_admin.get(&state, $path).await?;
            Ok(Json(value))
        }
    };
}

proxy_get_handler!(
    status,
    "/status",
    "`GET /admin/lucid/status`: the AI service's own status."
);
proxy_get_handler!(
    telemetry,
    "/telemetry",
    "`GET /admin/lucid/telemetry`: live activity, metadata only."
);
proxy_get_handler!(
    probe,
    "/probe",
    "`GET /admin/lucid/probe`: what this computer can run."
);
proxy_get_handler!(
    runtime,
    "/runtime",
    "`GET /admin/lucid/runtime`: the AI engine's state."
);
proxy_get_handler!(
    cluster,
    "/cluster",
    "`GET /admin/lucid/cluster`: splitting big models across computers."
);
proxy_get_handler!(
    models_list,
    "/models",
    "`GET /admin/lucid/models`: models LUCID knows about."
);

/// `GET /admin/lucid/peers`: the computers LUCID found, with our nicknames.
pub async fn peers(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    require_any_staff(&session).await?;
    let mut value = state.lucid_admin.get(&state, "/peers").await?;
    let names: HashMap<String, String> =
        sqlx::query_as::<_, (String, String)>("SELECT peer_id, nickname FROM lucid_peer_names")
            .fetch_all(&state.pool)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
    if let Some(rows) = value.get_mut("peers").and_then(Value::as_array_mut) {
        for row in rows {
            if let Some(peer_id) = row.get("peer_id").and_then(Value::as_str) {
                row["nickname"] = names
                    .get(peer_id)
                    .map(|name| json!(name))
                    .unwrap_or(Value::Null);
            }
        }
    }
    Ok(Json(value))
}

#[derive(Debug, Deserialize)]
pub struct NicknameRequest {
    pub nickname: String,
}

/// `PUT /admin/lucid/peers/{peer_id}/nickname`: give a found computer a name.
pub async fn put_nickname(
    State(state): State<AppState>,
    session: Session,
    Path(peer_id): Path<String>,
    Json(body): Json<NicknameRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let peer_id = peer_id.trim();
    if peer_id.is_empty() {
        return Err(AppError::BadRequest("choose a computer first".into()));
    }
    let nickname = body.nickname.trim();
    if nickname.is_empty() {
        return Err(AppError::BadRequest("type a name for this computer".into()));
    }
    if nickname.chars().count() > 80 {
        return Err(AppError::BadRequest(
            "keep the name to 80 characters or fewer".into(),
        ));
    }
    sqlx::query(
        "INSERT INTO lucid_peer_names (peer_id, nickname, updated_at) VALUES ($1, $2, now()) \
         ON CONFLICT (peer_id) DO UPDATE SET nickname = EXCLUDED.nickname, updated_at = now()",
    )
    .bind(peer_id)
    .bind(nickname)
    .execute(&state.pool)
    .await?;
    log_action(&state, &session, "peer_nickname", Some(peer_id), "ok", "").await;
    Ok(Json(json!({ "peer_id": peer_id, "nickname": nickname })))
}

/// `DELETE /admin/lucid/peers/{peer_id}/nickname`: forget a name.
pub async fn delete_nickname(
    State(state): State<AppState>,
    session: Session,
    Path(peer_id): Path<String>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    sqlx::query("DELETE FROM lucid_peer_names WHERE peer_id = $1")
        .bind(peer_id.trim())
        .execute(&state.pool)
        .await?;
    log_action(
        &state,
        &session,
        "peer_nickname_clear",
        Some(peer_id.trim()),
        "ok",
        "",
    )
    .await;
    Ok(Json(json!({ "peer_id": peer_id, "nickname": Value::Null })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsRequest {
    #[serde(default)]
    pub onboarding_completed: Option<bool>,
    #[serde(default)]
    pub manual_pause: Option<bool>,
    #[serde(default)]
    pub auto_pause_on_battery: Option<bool>,
    /// `null`/`""` clears the limit; omitting it leaves it as it is.
    #[serde(default)]
    pub thermal_limit_c: Option<Option<f32>>,
    #[serde(default)]
    pub serve_model_content: Option<bool>,
    #[serde(default)]
    pub cluster_enabled: Option<bool>,
    #[serde(default)]
    pub cluster_rpc_peers: Option<Vec<String>>,
    /// `null`/`""` clears a manual split.
    #[serde(default)]
    pub cluster_tensor_split: Option<Option<String>>,
    /// `null`/`0` returns the helper memory budget to Auto.
    #[serde(default)]
    pub cluster_helper_budget_bytes: Option<Option<u64>>,
    #[serde(default)]
    pub cluster_auto_split: Option<bool>,
    #[serde(default)]
    pub cluster_slice_overrides: Option<HashMap<String, u32>>,
}

/// `POST /admin/lucid/settings`: sharing rules and big-model switches.
pub async fn put_settings(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<SettingsRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;

    let mut out = serde_json::Map::new();
    if let Some(value) = body.onboarding_completed {
        out.insert("onboarding_completed".into(), json!(value));
    }
    if let Some(value) = body.manual_pause {
        out.insert("manual_pause".into(), json!(value));
    }
    if let Some(value) = body.auto_pause_on_battery {
        out.insert("auto_pause_on_battery".into(), json!(value));
    }
    if let Some(value) = body.thermal_limit_c {
        if let Some(limit) = value {
            if !(40.0..=105.0).contains(&limit) {
                return Err(AppError::BadRequest(
                    "The heat limit must be between 40 and 105 degrees.".into(),
                ));
            }
        }
        out.insert("thermal_limit_c".into(), json!(value));
    }
    if let Some(value) = body.serve_model_content {
        out.insert("serve_model_content".into(), json!(value));
    }
    if let Some(value) = body.cluster_enabled {
        out.insert("cluster_enabled".into(), json!(value));
    }
    if let Some(value) = body.cluster_rpc_peers {
        out.insert("cluster_rpc_peers".into(), json!(value));
    }
    if let Some(value) = body.cluster_tensor_split {
        out.insert("cluster_tensor_split".into(), json!(value));
    }
    if let Some(value) = body.cluster_helper_budget_bytes {
        if let Some(bytes) = value {
            const GIB: u64 = 1024 * 1024 * 1024;
            const TIB: u64 = 1024 * GIB;
            if bytes != 0 && !(GIB..=TIB).contains(&bytes) {
                return Err(AppError::BadRequest(
                    "The memory to lend must be between 1 and 1024 GB, or blank for automatic."
                        .into(),
                ));
            }
        }
        out.insert("cluster_helper_budget_bytes".into(), json!(value));
    }
    if let Some(value) = body.cluster_auto_split {
        out.insert("cluster_auto_split".into(), json!(value));
    }
    if let Some(value) = body.cluster_slice_overrides {
        if !value.is_empty() && !value.values().all(|slices| (2..=16).contains(slices)) {
            return Err(AppError::BadRequest(
                "Each model can be split into 2 to 16 parts.".into(),
            ));
        }
        out.insert("cluster_slice_overrides".into(), json!(value));
    }

    let result = forward_change(
        &state,
        &session,
        "settings",
        None,
        "/settings",
        Value::Object(out),
    )
    .await?;
    Ok(Json(result))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvideRequest {
    pub model_name: String,
    pub enable: bool,
    #[serde(default)]
    pub make_available_locally: Option<bool>,
    #[serde(default)]
    pub local_path: Option<String>,
    #[serde(default)]
    pub confirm_permission: Option<bool>,
}

/// `POST /admin/lucid/provide`: offer a model to the circle, or stop offering.
pub async fn provide(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<ProvideRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let model = body.model_name.trim();
    if model.is_empty() {
        return Err(AppError::BadRequest("choose an AI model first".into()));
    }
    let mut out = serde_json::Map::new();
    out.insert("model_name".into(), json!(model));
    out.insert("enable".into(), json!(body.enable));
    if let Some(value) = body.make_available_locally {
        out.insert("make_available_locally".into(), json!(value));
    }
    if let Some(value) = body.local_path.filter(|value| !value.trim().is_empty()) {
        out.insert("local_path".into(), json!(value));
    }
    if let Some(value) = body.confirm_permission {
        out.insert("confirm_permission".into(), json!(value));
    }
    let result = forward_change(
        &state,
        &session,
        "provide",
        Some(model),
        "/provide",
        Value::Object(out),
    )
    .await?;
    Ok(Json(result))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderRequest {
    pub action: String,
    pub path: String,
}

/// `POST /admin/lucid/folders`: use a folder of model files already on disk.
pub async fn folders(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<FolderRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let action = body.action.trim();
    if action != "add" && action != "remove" {
        return Err(AppError::BadRequest(
            "choose whether to add or remove the folder".into(),
        ));
    }
    let path = body.path.trim();
    if path.is_empty() {
        return Err(AppError::BadRequest("type the folder path first".into()));
    }
    let result = forward_change(
        &state,
        &session,
        "folders",
        Some(path),
        "/folders",
        json!({ "action": action, "path": path }),
    )
    .await?;
    Ok(Json(result))
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct InvitationRequest {
    #[serde(default)]
    pub ttl_seconds: Option<u64>,
}

/// `POST /admin/lucid/invitations`: make a code another computer can join with.
pub async fn invitations(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<InvitationRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let ttl = body.ttl_seconds.unwrap_or(900);
    if !(1..=3600).contains(&ttl) {
        return Err(AppError::BadRequest(
            "The invitation can last from 1 second to 1 hour.".into(),
        ));
    }
    let result = forward_change(
        &state,
        &session,
        "invitations",
        None,
        "/invitations",
        json!({ "ttl_seconds": ttl }),
    )
    .await?;
    Ok(Json(result))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrollRequest {
    pub invitation: String,
}

/// `POST /admin/lucid/enroll`: join another organization's circle with a code.
pub async fn enroll(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<EnrollRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let invitation = body.invitation.trim();
    if invitation.is_empty() {
        return Err(AppError::BadRequest(
            "paste the invitation code first".into(),
        ));
    }
    let result = forward_change(
        &state,
        &session,
        "enroll",
        None,
        "/enroll",
        json!({ "invitation": invitation }),
    )
    .await?;
    Ok(Json(result))
}

/// `POST /admin/lucid/probe/refresh`: look at the hardware again.
pub async fn probe_refresh(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let result = forward_change(
        &state,
        &session,
        "probe_refresh",
        None,
        "/probe/refresh",
        json!({}),
    )
    .await?;
    Ok(Json(result))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeSetupRequest {
    pub action: String,
    #[serde(default)]
    pub confirm_permission: Option<bool>,
}

/// `POST /admin/lucid/runtime/setup`: install the pinned engine or use the one
/// already on this computer.
pub async fn runtime_setup(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<RuntimeSetupRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let action = body.action.trim();
    if action != "pin_detected" && action != "download_pinned" {
        return Err(AppError::BadRequest(
            "choose whether to use the engine already here or install the pinned one".into(),
        ));
    }
    let mut out = serde_json::Map::new();
    out.insert("action".into(), json!(action));
    if let Some(value) = body.confirm_permission {
        out.insert("confirm_permission".into(), json!(value));
    }
    let result = forward_change(
        &state,
        &session,
        "runtime_setup",
        Some(action),
        "/runtime/setup",
        Value::Object(out),
    )
    .await?;
    Ok(Json(result))
}

/// `POST /admin/lucid/cluster/rebalance`: repack every split model.
pub async fn cluster_rebalance(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    match forward_change(
        &state,
        &session,
        "cluster_rebalance",
        None,
        "/cluster/rebalance",
        json!({}),
    )
    .await
    {
        Ok(value) => Ok(Json(value)),
        Err(AppError::Coded {
            status,
            code: _,
            message,
        }) if status == StatusCode::CONFLICT => Err(AppError::Coded {
            status: StatusCode::CONFLICT,
            code: "rebalance_not_available",
            message: format!(
                "This computer is not splitting big models automatically right now, so there is nothing to rebalance. {message}"
            ),
        }),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanPeer {
    pub peer_id: String,
    pub available_memory_bytes: u64,
    #[serde(default)]
    pub backend: Option<String>,
    /// Left out by our page; filled with a fresh key, as LUCID's own command
    /// line does for a plan preview.
    #[serde(default)]
    pub verifying_key_hex: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRequest {
    pub model_name: String,
    #[serde(default)]
    pub model_path: Option<String>,
    #[serde(default)]
    pub model_cid_hex: Option<String>,
    #[serde(default)]
    pub total_layers: Option<u32>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub peers: Vec<PlanPeer>,
}

fn random_verifying_key_hex() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `POST /admin/lucid/cluster/plan`: work out how to split a big model.
pub async fn cluster_plan(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<PlanRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    let model = body.model_name.trim();
    if model.is_empty() {
        return Err(AppError::BadRequest("choose an AI model first".into()));
    }
    if body.peers.len() < 2 {
        return Err(AppError::BadRequest(
            "choose at least two computers to split the model across".into(),
        ));
    }
    let peers: Vec<Value> = body
        .peers
        .iter()
        .map(|peer| {
            let key = peer
                .verifying_key_hex
                .clone()
                .filter(|key| !key.trim().is_empty())
                .unwrap_or_else(random_verifying_key_hex);
            json!({
                "peer_id": peer.peer_id,
                "verifying_key_hex": key,
                "available_memory_bytes": peer.available_memory_bytes,
                "backend": peer.backend.clone().unwrap_or_else(|| "local".to_string()),
            })
        })
        .collect();
    let mut out = serde_json::Map::new();
    out.insert("model_name".into(), json!(model));
    out.insert("peers".into(), Value::Array(peers));
    if let Some(value) = body.model_path.filter(|v| !v.trim().is_empty()) {
        out.insert("model_path".into(), json!(value));
    }
    if let Some(value) = body.model_cid_hex.filter(|v| !v.trim().is_empty()) {
        out.insert("model_cid_hex".into(), json!(value));
    }
    if let Some(value) = body.total_layers {
        out.insert("total_layers".into(), json!(value));
    }
    if let Some(value) = body.size_bytes {
        out.insert("size_bytes".into(), json!(value));
    }
    let result = forward_change(
        &state,
        &session,
        "cluster_plan",
        Some(model),
        "/cluster/plan",
        Value::Object(out),
    )
    .await?;
    Ok(Json(result))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecuteRequest {
    #[serde(default)]
    pub job_id: Option<String>,
    pub signed_plan: Value,
    /// The text to run across the computers. Encoded here so the browser never
    /// handles base64.
    pub input: String,
    #[serde(default)]
    pub per_stage_timeout_ms: Option<u64>,
}

/// `POST /admin/lucid/cluster/execute`: run a signed plan across the computers.
/// Admin only, and the page asks for confirmation first.
pub async fn cluster_execute(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<ExecuteRequest>,
) -> Result<Json<Value>, AppError> {
    require_staff_admin(&state, &session).await?;
    if !body.signed_plan.is_object() {
        return Err(AppError::BadRequest("make a plan first".into()));
    }
    let input_base64 = base64::engine::general_purpose::STANDARD.encode(body.input.as_bytes());
    let mut out = serde_json::Map::new();
    if let Some(job_id) = body.job_id.filter(|value| !value.trim().is_empty()) {
        out.insert("job_id".into(), json!(job_id));
    }
    out.insert("signed_plan".into(), body.signed_plan);
    out.insert("input_base64".into(), json!(input_base64));
    if let Some(timeout) = body.per_stage_timeout_ms {
        out.insert("per_stage_timeout_ms".into(), json!(timeout));
    }
    let result = forward_change(
        &state,
        &session,
        "cluster_execute",
        None,
        "/cluster/execute",
        Value::Object(out),
    )
    .await?;
    Ok(Json(result))
}

/// `GET /admin/lucid/actions`: the most recent changes, newest first.
pub async fn actions(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Value>, AppError> {
    let staff = StaffSession {
        session_id: session.session_id,
        id: session.id,
        display_name: session.display_name.clone(),
        email: session.email.clone(),
        role: session.role.clone(),
    };
    require_admin(&state.pool, &staff).await?;
    #[derive(sqlx::FromRow)]
    struct Row {
        person_name: Option<String>,
        action: String,
        detail: Option<String>,
        outcome: String,
        message: Option<String>,
        created_at: chrono::DateTime<chrono::Utc>,
    }
    let rows = sqlx::query_as::<_, Row>(
        "SELECT person_name, action, detail, outcome, message, created_at \
         FROM lucid_actions ORDER BY created_at DESC LIMIT 100",
    )
    .fetch_all(&state.pool)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "who": row.person_name,
                "action": row.action,
                "detail": row.detail,
                "outcome": row.outcome,
                "message": row.message,
                "when": row.created_at,
            })
        })
        .collect();
    Ok(Json(json!({ "actions": list })))
}
