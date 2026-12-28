//! Local-only mode (plan step 11).
//!
//! An organization can run without any backup providers: every request is
//! marked `X-Lucid-Local-Only: 1` so the local engine refuses rather than
//! routing to a peer, the router never falls back, and models that belong to a
//! backup provider are refused.
//!
//! The setting lives in `org_settings.local_only`. `TOWNCOMPUTE_LOCAL_ONLY=1`
//! forces it on for the life of the process and makes it read-only in the UI.

use crate::{overflow, AppState};

/// The header the local engine honors.
pub const HEADER: &str = "x-lucid-local-only";

/// Every request to the `lucid` provider carries this, so the local engine
/// never reaches a public pool on the organization's behalf.
pub const NO_PUBLIC_FALLBACK_HEADER: &str = "x-lucid-no-public-fallback";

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
    let saved = sqlx::query_scalar::<_, bool>("SELECT local_only FROM org_settings WHERE id")
        .fetch_optional(&state.pool)
        .await;
    saved_or_on(saved)
}

/// No saved setting means off. A database error means on: when in doubt, the
/// question stays on this computer.
fn saved_or_on(saved: Result<Option<bool>, sqlx::Error>) -> bool {
    match saved {
        Ok(saved) => saved.unwrap_or(false),
        Err(error) => {
            tracing::warn!(%error, "could not read the local-only setting; it counts as on");
            true
        }
    }
}

/// True when `model` may be served locally in local-only mode: the service's
/// default model, any `lucid`-prefixed name, a Strata model on a loopback
/// address, or any model that is not the configured model of a backup provider.
pub async fn is_lucid_model(state: &AppState, model: &str) -> bool {
    let base = model.strip_prefix("lucid-").unwrap_or(model);
    if base != model || model == state.default_model {
        return true;
    }
    let strata = crate::strata::load(&state.pool).await;
    if strata.enabled && strata.models.iter().any(|known| known == model) {
        // A big Strata model is local only when Strata runs on this computer.
        return strata.is_loopback();
    }
    let rows = overflow::load_all(&state.pool).await.unwrap_or_default();
    !rows
        .iter()
        .any(|row| row.model == model || row.model_name == model)
}

#[cfg(test)]
mod tests {
    use super::saved_or_on;

    #[test]
    fn a_database_error_counts_as_local_only() {
        assert!(saved_or_on(Err(sqlx::Error::PoolTimedOut)));
        assert!(saved_or_on(Ok(Some(true))));
        assert!(!saved_or_on(Ok(Some(false))));
        assert!(!saved_or_on(Ok(None)));
    }
}
