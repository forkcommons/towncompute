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
    let check = parse_check(&text).map_err(|message| AppError::PlainBadRequest(message.into()))?;
    Ok(Json(json!({ "present": true, "check": check })))
}

/// Read the saved check, or a plain sentence for a file that is not JSON.
/// Split from the route so the message can be tested without a running service.
fn parse_check(text: &str) -> Result<Value, &'static str> {
    serde_json::from_str(text).map_err(|_| "The saved hardware check could not be read.")
}

#[cfg(test)]
mod tests {
    use super::parse_check;

    #[test]
    fn hardware_check_bad_json_is_a_plain_message() {
        assert_eq!(
            parse_check("{ this is not json").unwrap_err(),
            "The saved hardware check could not be read."
        );
    }

    #[test]
    fn hardware_check_valid_json_is_read() {
        let check = parse_check(r#"{"role":"Good helper","total_memory_bytes":0}"#)
            .expect("valid JSON is read");
        assert_eq!(check["role"], "Good helper");
        assert_eq!(check["total_memory_bytes"], 0);
    }
}
