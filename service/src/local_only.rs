//! Local-only mode (plan step 11).
//!
//! An organization can run without any backup providers: every request is
//! marked `X-Lucid-Local-Only: 1` so LUCID refuses rather than routing to a
//! peer, no fallbacks are added, non-LUCID models are refused, and the
//! backup deployments the service owns are removed from the gateway.
//!
//! The setting lives in `org_settings.local_only`. `TOWNCOMPUTE_LOCAL_ONLY=1`
//! forces it on for the life of the process and makes it read-only in the UI.

use crate::litellm::LitellmError;
use crate::{overflow, AppState};

/// The header LUCID honors. LiteLLM forwards it as a per-request
/// `extra_headers` entry through its OpenAI provider.
pub const HEADER: &str = "x-lucid-local-only";

/// True when this instance is pinned to local-only by the environment.
pub fn forced(state: &AppState) -> bool {
    state.local_only_forced
}

/// True when local-only mode is in effect: forced by the environment or set
/// in the organization settings.
pub async fn enabled(state: &AppState) -> bool {
    if forced(state) {
        return true;
    }
    sqlx::query_scalar::<_, bool>("SELECT local_only FROM org_settings WHERE id")
        .fetch_optional(&state.pool)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// True when `model` is a LUCID model for this instance. Test names carry the
/// instance prefix, so the prefix is stripped before the `lucid-` check.
pub fn is_lucid_model(state: &AppState, model: &str) -> bool {
    let base = model.strip_prefix(&state.litellm_prefix).unwrap_or(model);
    base.starts_with("lucid-")
}

/// Remove every backup provider deployment this instance owns from LiteLLM,
/// and drop backup names from the person keys. Called when local-only mode is
/// turned on and at startup when it is already on.
pub async fn enforce(state: &AppState) -> Result<(), LitellmError> {
    for row in overflow::load_all(&state.pool).await.unwrap_or_default() {
        state
            .litellm
            .delete_model_by_name(&overflow::model_name(state, &row))
            .await?;
    }
    overflow::sync_key_models(state).await;
    Ok(())
}
