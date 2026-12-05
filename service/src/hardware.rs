//! The installer's hardware check, shown on "Your computers".
//!
//! The installers write `<data dir>/hardware-check.json` before configuring.
//! This module only reads it; nothing here changes the file or the computer.

use axum::extract::State;
use axum::Json;
use serde_json::{json, Value};

use crate::auth::StaffSession;
use crate::{AppError, AppState};

/// `GET /admin/hardware-check` (staff session): the saved check, or a plain
/// note when the installer has not written one yet.
pub async fn get(
    State(state): State<AppState>,
    _staff: StaffSession,
) -> Result<Json<Value>, AppError> {
    let path = state.data_dir.join("hardware-check.json");
    let text = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text,
        Err(_) => {
            return Ok(Json(json!({
                "present": false,
                "message": "No hardware check has been saved on this computer yet. It is written when TownCompute is installed.",
            })))
        }
    };
    let check: Value = serde_json::from_str(&text).map_err(|_| {
        AppError::PlainBadRequest("The saved hardware check could not be read.".into())
    })?;
    Ok(Json(json!({ "present": true, "check": check })))
}
