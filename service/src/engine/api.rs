//! The local routes: the ones of LUCID that the TownCompute service, the
//! dashboard and the install scripts use, with the same field names.

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use subtle::ConstantTimeEq;

use super::link::{self, Invitation};
use super::state::HubRef;
use super::{chat, models, Engine};

type Shared = State<Arc<Engine>>;

pub fn router(engine: Arc<Engine>) -> Router {
    let control = Router::new()
        .route("/api/lucid/status", get(status))
        .route("/api/lucid/runtime", get(runtime))
        .route("/api/lucid/telemetry", get(telemetry))
        .route("/api/lucid/peers", get(peers))
        .route("/api/lucid/peers/remove", post(remove_peer))
        .route("/api/lucid/models", get(model_list))
        .route("/api/lucid/cluster", get(cluster))
        .route("/api/lucid/probe", get(probe))
        .route("/api/lucid/probe/refresh", post(probe))
        .route("/api/lucid/runtime/setup", post(runtime))
        .route("/api/lucid/settings", post(settings))
        .route("/api/lucid/provide", post(provide))
        .route("/api/lucid/folders", post(folders))
        .route("/api/lucid/invitations", post(invitations))
        .route("/api/lucid/enroll", post(enroll))
        .route("/api/lucid/pull", post(no_pull))
        .route("/api/lucid/cluster/plan", post(no_split))
        .route("/api/lucid/cluster/rebalance", post(no_split))
        .route("/api/lucid/cluster/execute", post(no_split))
        .route("/api/pull", post(import))
        .layer(middleware::from_fn_with_state(engine.clone(), need_token));
    Router::new()
        .route("/v1/chat/completions", post(chat::ask))
        .route("/v1/models", get(v1_models))
        .route("/api/tags", get(tags))
        .merge(control)
        .layer(DefaultBodyLimit::max(chat::MAX_QUESTION))
        .layer(middleware::from_fn(only_local_programs))
        .with_state(engine)
}

/// A web page in a browser on this computer must not reach the engine: it
/// sends an `Origin`, or (with a tricked name) a foreign `Host`.
async fn only_local_programs(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .map(|host| host.rsplit_once(':').map_or(host, |(name, _)| name));
    if !matches!(host, Some("127.0.0.1" | "localhost")) || headers.contains_key(header::ORIGIN) {
        return refuse(StatusCode::FORBIDDEN, "only programs on this computer");
    }
    next.run(request).await
}

async fn need_token(State(engine): Shared, request: Request, next: Next) -> Response {
    let sent = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !bool::from(sent.as_bytes().ct_eq(engine.token.as_bytes())) {
        return refuse(StatusCode::UNAUTHORIZED, "wrong control token");
    }
    next.run(request).await
}

/// The error shape the service and the scripts read.
fn refuse(status: StatusCode, message: &str) -> Response {
    let body = Json(json!({ "error": message, "message": message }));
    (status, body).into_response()
}

fn failed(error: &anyhow::Error) -> Response {
    tracing::error!("{error:#}");
    let message = "The AI service could not save this change.";
    refuse(StatusCode::INTERNAL_SERVER_ERROR, message)
}

// --- Reading -----------------------------------------------------------------

async fn status(State(engine): Shared) -> Json<Value> {
    let saved = engine.saved.get();
    let (state, message) = engine.join.status(&engine);
    let linked = linked(&engine).len();
    // The join scripts read "connected" as "the hub let this computer in".
    let on = if engine.options.hub {
        linked > 0
    } else {
        state == "connected"
    };
    let known = saved.helpers.len() + usize::from(saved.hub.is_some());
    // The helper's updater asks the hub at the address that works now.
    let hub_host = saved
        .hub
        .as_ref()
        .filter(|_| state == "connected")
        .and_then(|hub| hub.addresses.first()?.rsplit_once(':'))
        .map(|(host, _)| host.to_string());
    Json(json!({
        "engine": "own",
        "active_path": (linked > 0).then_some("direct"),
        "authorized_peer_count": known,
        "peer_count": linked,
        "peer_labels": {},
        "cluster_enabled": false,
        "device_name": sysinfo::System::host_name(),
        "enrollment": { "state": state, "message": message, "refused": engine.join.refused() },
        "hub_host": hub_host,
        "notice": engine.notice(),
        "model_count": models::here(&engine).await.len(),
        "onboarding_completed": saved.onboarding_completed,
        "paused_reason": engine.policy.paused(&saved),
        "policy": {
            "auto_pause_on_battery": saved.auto_pause_on_battery,
            "manual_pause": saved.manual_pause,
            "max_concurrent_remote_jobs": super::link::JOBS,
            "thermal_limit_c": saved.thermal_limit_c,
        },
        "providing_enabled": !saved.offered.is_empty(),
        "providing_models": saved.offered,
        "serve_model_content": false,
        "state": if on { "connected" } else { "offline" },
    }))
}

async fn runtime(State(engine): Shared) -> Json<Value> {
    let hardware = &engine.hardware;
    let mut system = sysinfo::System::new();
    system.refresh_memory();
    let budget = hardware.budget();
    let disk = crate::health::disk_space(&engine.options.dir).map(|(free, _)| free);
    let cpus = std::thread::available_parallelism().map_or(0, usize::from);
    let ready = engine.options.llama_server.is_file();
    Json(json!({
        "hardware": {
            "arch": std::env::consts::ARCH,
            "available_memory_bytes": system.available_memory(),
            "can_contribute": true,
            "cpu_cores": cpus,
            "device_name": sysinfo::System::host_name(),
            "free_disk_bytes": disk,
            "gpu_backend": hardware.backend,
            "gpu_count": usize::from(hardware.gpu_name.is_some()),
            "gpu_name": hardware.gpu_name,
            "gpu_vram_bytes": hardware.gpu_total,
            "os": std::env::consts::OS,
            "recommended_max_model_bytes": budget.gpu.max(if budget.gpu == 0 { budget.ram } else { 0 }),
            "total_memory_bytes": hardware.ram_total,
        },
        "runtime": {
            "pinned_path": engine.options.llama_server,
            "status": if ready { "ready" } else { "missing" },
        },
    }))
}

async fn telemetry(State(engine): Shared) -> Json<Value> {
    let started = engine.runner.status();
    let active: usize = started.iter().map(|(_, _, active, _)| active).sum();
    let slots: usize = started.iter().map(|(_, _, _, slots)| slots).sum();
    let active = active + engine.helpers.active();
    let loaded: Vec<_> = started.iter().filter(|m| m.1).map(|m| &m.0).collect();
    Json(json!({
        "active_requests": [],
        "recent_requests": [],
        "cluster": { "cluster_enabled": false, "resident_models": loaded },
        "queue": {
            "active_slots": active,
            "max_slots": slots.max(1),
            "queued": chat::waiting(),
        },
    }))
}

/// The computers with an open link now: (id, models).
fn linked(engine: &Engine) -> Vec<(String, Vec<link::Offer>)> {
    let helpers = engine.helpers.reports().into_iter();
    helpers
        .map(|(id, report)| (id, report.models))
        .chain(engine.join.hub().map(|hub| (hub, Vec::new())))
        .collect()
}

/// Every computer this one trusts, linked now or not.
fn trusted(engine: &Engine) -> Vec<(String, Option<String>, Vec<link::Offer>, bool)> {
    let linked = linked(engine);
    let saved = engine.saved.get();
    let helpers = saved.helpers.into_iter().map(|(id, h)| (id, Some(h.name)));
    helpers
        .chain(saved.hub.map(|hub| (hub.id, None)))
        .map(|(id, name)| {
            let link = linked.iter().find(|(known, _)| *known == id);
            let offers = link.map(|(_, offers)| offers.clone()).unwrap_or_default();
            (id, name, offers, link.is_some())
        })
        .collect()
}

async fn peers(State(engine): Shared) -> Json<Value> {
    let rows: Vec<Value> = trusted(&engine)
        .into_iter()
        .map(|(id, name, _, on)| {
            json!({ "peer_id": id, "name": name, "authorized": true, "path": on.then_some("direct") })
        })
        .collect();
    let count = linked(&engine).len();
    Json(json!({
        "active_path": (count > 0).then_some("direct"),
        "peer_count": count,
        "peers": rows,
    }))
}

async fn cluster(State(engine): Shared) -> Json<Value> {
    let trusted = trusted(&engine);
    let enrolled: Vec<Value> = trusted
        .iter()
        .map(|(id, name, offers, _)| {
            let models: Vec<_> = offers.iter().map(|offer| &offer.name).collect();
            json!({ "peer_id": id, "name": name, "models": models })
        })
        .collect();
    let connected: Vec<Value> = trusted
        .iter()
        .filter(|(_, _, _, on)| *on)
        .map(|(id, ..)| json!({ "peer_id": id, "path": "direct", "authorized": true }))
        .collect();
    let mut system = sysinfo::System::new();
    system.refresh_memory();
    Json(json!({
        "cluster_enabled": false,
        "cluster_auto_split": false,
        "cluster_rpc_peers": [],
        "cluster_tensor_split": null,
        "cluster_helper_budget_bytes": null,
        "cluster_slice_overrides": {},
        "quorum": [],
        "local_node": {
            "peer_id": engine.identity.id,
            "device_name": sysinfo::System::host_name(),
            "available_memory_bytes": system.available_memory(),
            "backend": engine.hardware.backend,
        },
        "connected_peers": connected,
        "enrolled_peers": enrolled,
    }))
}

async fn probe(State(engine): Shared) -> Json<Value> {
    let on = !engine.saved.get().offered.is_empty();
    Json(json!({ "discovered_models": [], "providing_enabled": on }))
}

/// Models here, then models that only a linked helper has. The scripts cut
/// this text at every `}`, so one model must stay one flat object.
async fn model_list(State(engine): Shared) -> Json<Value> {
    let offered = engine.saved.get().offered;
    let here = models::here(&engine).await;
    let mut rows: Vec<Value> = Vec::new();
    for model in &here {
        rows.push(json!({
            "id": model.name,
            "name": model.name,
            "size_bytes": model.size,
            "source": "local",
            "local_path": model.path,
            "available_locally": true,
            "can_request": true,
            "on_device": true,
            "fits_hardware": model.fits,
            "fits_local": model.fits,
            "fits_pool": model.fits,
            "blocked_by": model.blocked_by,
            "unreadable": model.unreadable,
            "providing": offered.iter().any(|name| models::same(name, &model.name)),
            "cid": null,
            "quantization": null,
        }));
    }
    for (_, offers) in linked(&engine) {
        for offer in offers {
            let known = |row: &Value| {
                let name = row["name"].as_str().unwrap_or_default();
                models::same(name, &offer.name)
            };
            if rows.iter().any(known) {
                continue;
            }
            rows.push(json!({
                "id": offer.name,
                "name": offer.name,
                "size_bytes": offer.size,
                "source": "network",
                "local_path": null,
                // As LUCID: members can use it, so staff can choose it.
                "available_locally": true,
                "can_request": true,
                "on_device": false,
                "fits_hardware": true,
                "fits_local": false,
                "fits_pool": false,
                "providing": false,
                "cid": null,
                "quantization": null,
            }));
        }
    }
    // The first folder is this engine's own. Staff cannot add or remove it.
    let folders: Vec<_> = models::folders(&engine).into_iter().skip(1).collect();
    Json(json!({
        "model_dirs": folders,
        "models": rows,
        "pool": { "cluster_enabled": false },
    }))
}

/// The names a question can use.
async fn usable(engine: &Arc<Engine>) -> Vec<(String, u64)> {
    let here = models::here(engine).await.into_iter();
    let mut all: Vec<(String, u64)> = here
        .filter(|model| model.fits)
        .map(|model| (model.name, model.size))
        .collect();
    for (_, offers) in linked(engine) {
        for offer in offers {
            if !all.iter().any(|(name, _)| models::same(name, &offer.name)) {
                all.push((offer.name, offer.size));
            }
        }
    }
    all
}

async fn v1_models(State(engine): Shared) -> Json<Value> {
    let rows: Vec<Value> = usable(&engine)
        .await
        .into_iter()
        .map(|(name, _)| json!({ "id": name, "object": "model", "owned_by": "towncompute" }))
        .collect();
    Json(json!({ "object": "list", "data": rows }))
}

async fn tags(State(engine): Shared) -> Json<Value> {
    let rows: Vec<Value> = usable(&engine)
        .await
        .into_iter()
        .map(|(name, size)| json!({ "name": name, "model": name, "size": size }))
        .collect();
    Json(json!({ "models": rows }))
}

// --- Changing ----------------------------------------------------------------

const NO_SPLIT: &str = "This AI engine cannot split one model over several computers yet.";

async fn no_split() -> Response {
    refuse(StatusCode::CONFLICT, NO_SPLIT)
}

async fn no_pull() -> Response {
    let message = "This AI engine cannot copy a model from another computer. \
                   Download it from the starter list, or add a model folder.";
    refuse(StatusCode::CONFLICT, message)
}

async fn settings(State(engine): Shared, Json(change): Json<Map<String, Value>>) -> Response {
    let off = |value: &Value| match value {
        Value::Null | Value::Bool(false) => true,
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
        Value::String(text) => text.is_empty(),
        Value::Number(number) => number.as_u64() == Some(0),
        Value::Bool(true) => false,
    };
    let mut next = engine.saved.get();
    for (name, value) in &change {
        let known = match (name.as_str(), value) {
            ("onboarding_completed", Value::Bool(on)) => {
                next.onboarding_completed = *on;
                true
            }
            ("manual_pause", Value::Bool(on)) => {
                next.manual_pause = *on;
                true
            }
            ("auto_pause_on_battery", Value::Bool(on)) => {
                next.auto_pause_on_battery = *on;
                true
            }
            ("thermal_limit_c", Value::Null) => {
                next.thermal_limit_c = None;
                true
            }
            ("thermal_limit_c", Value::Number(limit)) => {
                next.thermal_limit_c = limit.as_f64().map(|limit| limit as f32);
                true
            }
            // The page sends the split settings together. "Off" is true here.
            (name, value) if name.starts_with("cluster_") => {
                if !off(value) {
                    return refuse(StatusCode::CONFLICT, NO_SPLIT);
                }
                true
            }
            ("serve_model_content", value) if off(value) => true,
            ("serve_model_content", _) => return no_pull().await,
            _ => false,
        };
        if !known {
            return refuse(StatusCode::BAD_REQUEST, "That setting is not known.");
        }
    }
    let saved = engine.saved.change(|saved| {
        saved.onboarding_completed = next.onboarding_completed;
        saved.manual_pause = next.manual_pause;
        saved.auto_pause_on_battery = next.auto_pause_on_battery;
        saved.thermal_limit_c = next.thermal_limit_c;
    });
    match saved {
        Ok(()) => Json(json!({ "restart_required": false })).into_response(),
        Err(error) => failed(&error),
    }
}

#[derive(Deserialize)]
struct RemovePeer {
    peer_id: String,
}

async fn remove_peer(State(engine): Shared, Json(ask): Json<RemovePeer>) -> Response {
    match engine.helpers.remove(&engine, &ask.peer_id) {
        Ok(true) => Json(json!({ "removed": true })).into_response(),
        Ok(false) => refuse(
            StatusCode::BAD_REQUEST,
            "This computer is not in the group.",
        ),
        Err(error) => failed(&error),
    }
}

#[derive(Deserialize)]
struct Provide {
    model_name: String,
    enable: bool,
    confirm_permission: Option<bool>,
}

async fn provide(State(engine): Shared, Json(ask): Json<Provide>) -> Response {
    let changed = if ask.enable {
        if ask.confirm_permission != Some(true) {
            let message = "Confirm that you may share this AI model.";
            return refuse(StatusCode::PRECONDITION_REQUIRED, message);
        }
        let Some(model) = models::find(&engine, &ask.model_name).await else {
            let message = "This AI model is not on this computer.";
            return refuse(StatusCode::BAD_REQUEST, message);
        };
        if let Some(other) = &model.blocked_by {
            let message = format!(
                "This AI model cannot run here: {other} always stays loaded, and there is \
                 not enough memory for both."
            );
            return refuse(StatusCode::BAD_REQUEST, &message);
        }
        if model.unreadable {
            let message = "The AI engine cannot read this type of model file. Choose another one.";
            return refuse(StatusCode::BAD_REQUEST, message);
        }
        if !model.fits {
            let message = "This AI model is larger than this computer can run.";
            return refuse(StatusCode::BAD_REQUEST, message);
        }
        engine.saved.change(|saved| {
            saved.offered.insert(model.name);
        })
    } else {
        engine.saved.change(|saved| {
            saved
                .offered
                .retain(|name| !models::same(name, &ask.model_name));
        })
    };
    match changed {
        Ok(()) => {
            let offered = engine.saved.get().offered;
            Json(json!({ "providing_models": offered, "restart_required": false })).into_response()
        }
        Err(error) => failed(&error),
    }
}

#[derive(Deserialize)]
struct Folder {
    action: String,
    path: std::path::PathBuf,
}

async fn folders(State(engine): Shared, Json(ask): Json<Folder>) -> Response {
    let changed = if ask.action == "add" {
        if !ask.path.is_absolute() || std::fs::read_dir(&ask.path).is_err() {
            let message = "The AI engine cannot open that folder. Check the path, and \
                           that every user of this computer may read it. On Linux \
                           the engine cannot read folders in /home.";
            return refuse(StatusCode::BAD_REQUEST, message);
        }
        engine.saved.change(|saved| {
            if !saved.folders.contains(&ask.path) {
                saved.folders.push(ask.path);
            }
            true
        })
    } else {
        engine.saved.change(|saved| {
            let before = saved.folders.len();
            saved.folders.retain(|folder| *folder != ask.path);
            saved.folders.len() < before
        })
    };
    match changed {
        Ok(true) => {
            let all: Vec<_> = models::folders(&engine).into_iter().skip(1).collect();
            Json(json!({ "model_dirs": all, "restart_required": false })).into_response()
        }
        Ok(false) => {
            let message = "That folder is part of the installation and stays in the list.";
            refuse(StatusCode::CONFLICT, message)
        }
        Err(error) => failed(&error),
    }
}

#[derive(Deserialize)]
struct Pull {
    name: String,
}

async fn import(State(engine): Shared, Json(ask): Json<Pull>) -> Response {
    // A copy to another disk takes minutes for a big model.
    let done = tokio::task::spawn_blocking(move || models::import(&engine, ask.name.trim())).await;
    match done {
        Ok(Ok(())) => Json(json!({ "status": "success" })).into_response(),
        Ok(Err(error)) => {
            tracing::warn!("import failed: {error:#}");
            refuse(StatusCode::BAD_REQUEST, &error.to_string())
        }
        Err(error) => failed(&error.into()),
    }
}

#[derive(Deserialize)]
struct Invite {
    ttl_seconds: Option<u32>,
}

async fn invitations(State(engine): Shared, Json(ask): Json<Invite>) -> Response {
    let seconds = i64::from(ask.ttl_seconds.unwrap_or(900).clamp(1, 3600));
    let made = if engine.options.hub {
        link::invite(&engine, seconds)
    } else {
        let helper = engine.identity.id.clone();
        let back = Invitation::Back { helper }.encode();
        Ok((back, super::state::now() + seconds))
    };
    match made {
        Ok((invitation, expires_at)) => {
            let expires_at = chrono::DateTime::from_timestamp(expires_at, 0)
                .unwrap_or_default()
                .to_rfc3339();
            let body = json!({
                "invitation": invitation,
                "expires_at": expires_at,
                "grant_expires_at": expires_at,
            });
            (StatusCode::CREATED, Json(body)).into_response()
        }
        Err(error) => failed(&error),
    }
}

#[derive(Deserialize)]
struct Enroll {
    invitation: String,
}

async fn enroll(State(engine): Shared, Json(ask): Json<Enroll>) -> Response {
    let bad = |message| refuse(StatusCode::BAD_REQUEST, message);
    match Invitation::decode(&ask.invitation) {
        // The last join step. It checks, and it never adds a computer.
        Some(Invitation::Back { helper }) if engine.options.hub => {
            if !engine.saved.get().helpers.contains_key(&helper) {
                return bad("This computer has not joined the hub.");
            }
            let message = "This computer is already joined.";
            Json(json!({ "state": "connected", "message": message })).into_response()
        }
        Some(Invitation::Join { .. }) if engine.options.hub => {
            bad("A hub with this AI engine cannot join another group.")
        }
        Some(Invitation::Join {
            hub,
            secret,
            addresses,
        }) if !addresses.is_empty() => {
            let hub = HubRef {
                id: hub,
                addresses: addresses.into_iter().take(16).collect(),
            };
            engine.join.ask(hub, secret);
            let body = json!({ "state": "pending", "message": "Asked the hub to join." });
            (StatusCode::ACCEPTED, Json(body)).into_response()
        }
        Some(_) => bad("That invitation has no hub address."),
        None => bad(
            "That invitation is for a different AI engine. The hub and this \
             computer must use the same one.",
        ),
    }
}
