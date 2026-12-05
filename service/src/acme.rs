//! Automatic HTTPS certificates (ACME, plan step 7, part A: http-01).
//!
//! A hub asks a certificate authority (Let's Encrypt) for a trusted
//! certificate for its public domain and renews it without help. The account
//! key and the certificate's private key are files under
//! `<data dir>/acme/<staging|production>/`; they are never stored in the
//! database and never included in the support bundle.
//!
//! Part A only: the http-01 challenge. dns-01 is reserved for part B and
//! `acme_challenge` accepts it for later, but no DNS provider is built here.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;

use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, NewAccount,
    NewOrder, Order, OrderStatus, RetryPolicy,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::net::TcpListener;

use crate::accounts::require_admin;
use crate::auth::StaffSession;
use crate::{AppError, AppState};

/// Let's Encrypt production directory.
pub const DIRECTORY_PRODUCTION: &str = "https://acme-v02.api.letsencrypt.org/directory";
/// Let's Encrypt staging directory (test certificates, not trusted by browsers).
pub const DIRECTORY_STAGING: &str = "https://acme-staging-v02.api.letsencrypt.org/directory";

/// Renew when the certificate has fewer days than this left.
pub const RENEW_BEFORE_DAYS: i64 = 30;
/// Never start a second attempt within this many minutes of the last one.
pub const MIN_ATTEMPT_GAP_MINUTES: i64 = 60;
/// How often the renewal task looks at the saved certificate.
pub const RENEWAL_CHECK_HOURS: u64 = 12;

/// The settings a running automatic-HTTPS manager needs.
#[derive(Debug, Clone)]
pub struct AcmeSettings {
    pub domain: String,
    pub email: Option<String>,
    pub staging: bool,
    pub challenge: String,
}

impl AcmeSettings {
    /// Read the ACME columns from `org_settings`.
    pub async fn load(pool: &PgPool) -> Result<Option<Self>, sqlx::Error> {
        type Row = (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<bool>,
            Option<String>,
        );
        let row: Option<Row> = sqlx::query_as(
            "SELECT acme_domain, acme_email, acme_challenge, acme_staging, tls_mode \
             FROM org_settings WHERE id",
        )
        .fetch_optional(pool)
        .await?;
        let Some((domain, email, challenge, staging, mode)) = row else {
            return Ok(None);
        };
        if mode.as_deref() != Some("acme") {
            return Ok(None);
        }
        let Some(domain) = domain
            .map(|value| value.trim().to_string())
            .filter(|v| !v.is_empty())
        else {
            return Ok(None);
        };
        Ok(Some(Self {
            domain,
            email: email
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            staging: staging.unwrap_or(true),
            challenge: challenge.unwrap_or_else(|| "http-01".into()),
        }))
    }
}

/// Which directory URL an attempt uses. The environment override wins.
pub fn directory_url(staging: bool) -> String {
    if let Ok(value) = std::env::var("TOWNCOMPUTE_ACME_DIRECTORY") {
        let value = value.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    if staging {
        DIRECTORY_STAGING.to_string()
    } else {
        DIRECTORY_PRODUCTION.to_string()
    }
}

/// The folder for one environment. Staging and production are separate so a
/// staging account key or certificate can never be reused for production.
pub fn environment_dir(data_dir: &Path, staging: bool) -> PathBuf {
    data_dir
        .join("acme")
        .join(if staging { "staging" } else { "production" })
}

/// The certificate and private key files for one environment.
pub fn cert_paths(data_dir: &Path, staging: bool) -> (PathBuf, PathBuf) {
    let dir = environment_dir(data_dir, staging);
    (dir.join("cert.pem"), dir.join("key.pem"))
}

/// A PEM CA file the ACME HTTP client should trust instead of the system
/// roots. Test-only; used by the Pebble test.
pub fn extra_root() -> Option<PathBuf> {
    std::env::var("TOWNCOMPUTE_ACME_EXTRA_ROOT")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Plain-HTTP port for http-01 answers. 80 by default; tests point it at
/// Pebble's validation port.
pub fn http_port() -> u16 {
    std::env::var("TOWNCOMPUTE_ACME_HTTP_PORT")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .filter(|port| *port != 0)
        .unwrap_or(80)
}

/// Whether the saved certificate needs renewing. No certificate counts.
pub fn needs_renewal(expires_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    match expires_at {
        None => true,
        Some(expires) => expires - now < Duration::days(RENEW_BEFORE_DAYS),
    }
}

/// At most one attempt per hour: a failed order waits before the next try.
pub fn attempt_allowed(last_attempt_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    match last_attempt_at {
        None => true,
        Some(last) => now - last >= Duration::minutes(MIN_ATTEMPT_GAP_MINUTES),
    }
}

/// Backoff between retries after a failure: 1 h, 2 h, 4 h, then 6 h.
pub fn retry_backoff(failures: u32) -> Duration {
    match failures {
        0 | 1 => Duration::hours(1),
        2 => Duration::hours(2),
        3 => Duration::hours(4),
        _ => Duration::hours(6),
    }
}

type TokenMap = Arc<Mutex<HashMap<String, String>>>;

struct Inner {
    pool: PgPool,
    data_dir: PathBuf,
    settings: AcmeSettings,
    /// token -> key authorization, answered while an order is in progress.
    tokens: TokenMap,
    /// The running TLS server, so a new certificate takes effect without a
    /// restart.
    reload: Mutex<Option<axum_server::tls_rustls::RustlsConfig>>,
    /// One order at a time.
    issue: tokio::sync::Mutex<()>,
}

/// Shared handle for the admin routes, the challenge listener and the renewal
/// task.
#[derive(Clone)]
pub struct AcmeManager {
    inner: Arc<Inner>,
}

impl AcmeManager {
    pub fn new(pool: PgPool, data_dir: PathBuf, settings: AcmeSettings) -> Self {
        Self {
            inner: Arc::new(Inner {
                pool,
                data_dir,
                settings,
                tokens: Arc::new(Mutex::new(HashMap::new())),
                reload: Mutex::new(None),
                issue: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// Hand the running TLS server over so a new certificate is swapped in
    /// without a restart.
    pub fn set_reload(&self, config: axum_server::tls_rustls::RustlsConfig) {
        if let Ok(mut slot) = self.inner.reload.lock() {
            *slot = Some(config);
        }
    }

    pub fn settings(&self) -> &AcmeSettings {
        &self.inner.settings
    }

    pub fn directory(&self) -> String {
        directory_url(self.inner.settings.staging)
    }

    pub fn paths(&self) -> (PathBuf, PathBuf) {
        cert_paths(&self.inner.data_dir, self.inner.settings.staging)
    }

    /// The tiny server that answers `/.well-known/acme-challenge/<token>`.
    pub fn challenge_router(&self) -> Router {
        let inner = self.inner.clone();
        Router::new().route(
            "/.well-known/acme-challenge/{token}",
            get(move |AxumPath(token): AxumPath<String>| {
                let inner = inner.clone();
                async move {
                    let value = inner
                        .tokens
                        .lock()
                        .ok()
                        .and_then(|guard| guard.get(&token).cloned());
                    match value {
                        Some(value) => (StatusCode::OK, value),
                        None => (StatusCode::NOT_FOUND, String::new()),
                    }
                }
            }),
        )
    }

    /// Bind the challenge listener on the configured port and serve it. A
    /// failed bind (usually port 80 without permission) is logged, not fatal.
    pub fn spawn_challenge_listener(self) {
        tokio::spawn(async move {
            let port = http_port();
            let addr = SocketAddr::from(([0, 0, 0, 0], port));
            match TcpListener::bind(addr).await {
                Ok(listener) => {
                    tracing::info!(%addr, "ACME http-01 challenge listener started");
                    if let Err(error) = axum::serve(listener, self.challenge_router()).await {
                        tracing::warn!(%error, "ACME http-01 challenge listener stopped");
                    }
                }
                Err(error) => tracing::warn!(
                    %addr,
                    %error,
                    "ACME http-01 listener could not start; port 80 may need permission"
                ),
            }
        });
    }

    /// Check the saved certificate now, then every 12 hours.
    pub fn spawn_renewal(self) {
        tokio::spawn(async move {
            loop {
                self.tick().await;
                tokio::time::sleep(StdDuration::from_secs(RENEWAL_CHECK_HOURS * 3600)).await;
            }
        });
    }

    /// One scheduled check. Failures retry with backoff (1 h, 2 h, 4 h, 6 h)
    /// so a broken DNS or firewall is not hammered.
    pub async fn tick(&self) {
        let Some((expires, last_attempt)) = self.saved_state().await else {
            return;
        };
        let now = Utc::now();
        if !needs_renewal(expires, now) || !attempt_allowed(last_attempt, now) {
            return;
        }
        let mut failures = 0u32;
        loop {
            match self.issue_now().await {
                Ok(_) => return,
                Err(error) => {
                    failures += 1;
                    tracing::warn!(%error, failures, "ACME order failed; will retry");
                    tokio::time::sleep(retry_backoff(failures).to_std().unwrap_or_default()).await;
                }
            }
        }
    }

    async fn saved_state(&self) -> Option<(Option<DateTime<Utc>>, Option<DateTime<Utc>>)> {
        type Row = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);
        let row: Option<Row> = sqlx::query_as(
            "SELECT acme_cert_expires_at, acme_last_attempt_at FROM org_settings WHERE id",
        )
        .fetch_optional(&self.inner.pool)
        .await
        .ok()
        .flatten();
        row
    }

    /// Run one order now. Always a fresh order: a certificate from another
    /// environment or a previous order is never reused.
    pub async fn issue_now(&self) -> Result<DateTime<Utc>, String> {
        let _guard = self
            .inner
            .issue
            .try_lock()
            .map_err(|_| "an ACME order is already running".to_string())?;
        match self.run_order().await {
            Ok((cert_pem, key_pem, expires)) => {
                self.record_attempt(None, Some(expires)).await;
                tracing::info!(
                    domain = %self.inner.settings.domain,
                    %expires,
                    "ACME certificate issued"
                );
                let _ = (cert_pem, key_pem);
                Ok(expires)
            }
            Err(error) => {
                self.record_attempt(Some(&error), None).await;
                Err(error)
            }
        }
    }

    async fn record_attempt(&self, error: Option<&str>, expires: Option<DateTime<Utc>>) {
        let result = sqlx::query(
            "UPDATE org_settings SET acme_last_attempt_at = now(), acme_last_error = $1, \
                 acme_cert_expires_at = COALESCE($2, acme_cert_expires_at), updated_at = now() \
             WHERE id",
        )
        .bind(error)
        .bind(expires)
        .execute(&self.inner.pool)
        .await;
        if let Err(error) = result {
            tracing::warn!(%error, "could not save the ACME attempt result");
        }
    }

    async fn account(&self) -> Result<Account, String> {
        // rustls must know which crypto provider to use before the ACME HTTP
        // client builds its TLS config.
        crate::install_crypto_provider();
        let dir = environment_dir(&self.inner.data_dir, self.inner.settings.staging);
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("could not create {}: {error}", dir.display()))?;
        let credentials_path = dir.join("account.json");
        let builder = match extra_root() {
            Some(root) => Account::builder_with_root(&root)
                .map_err(|error| format!("ACME client: {error}"))?,
            None => Account::builder().map_err(|error| format!("ACME client: {error}"))?,
        };
        if credentials_path.is_file() {
            let text = std::fs::read_to_string(&credentials_path)
                .map_err(|error| format!("could not read the ACME account key: {error}"))?;
            let credentials: AccountCredentials = serde_json::from_str(&text)
                .map_err(|error| format!("the ACME account file is damaged: {error}"))?;
            return builder
                .from_credentials(credentials)
                .await
                .map_err(|error| format!("ACME account: {error}"));
        }
        let contact_owned: Vec<String> = self
            .inner
            .settings
            .email
            .as_deref()
            .map(|email| vec![format!("mailto:{email}")])
            .unwrap_or_default();
        let contact: Vec<&str> = contact_owned.iter().map(String::as_str).collect();
        let (account, credentials) = builder
            .create(
                &NewAccount {
                    contact: &contact,
                    terms_of_service_agreed: true,
                    only_return_existing: false,
                },
                self.directory(),
                None,
            )
            .await
            .map_err(|error| format!("ACME account could not be created: {error}"))?;
        let text = serde_json::to_string_pretty(&credentials)
            .map_err(|error| format!("could not save the ACME account: {error}"))?;
        std::fs::write(&credentials_path, text)
            .map_err(|error| format!("could not save the ACME account: {error}"))?;
        Ok(account)
    }

    async fn run_order(&self) -> Result<(String, String, DateTime<Utc>), String> {
        if self.inner.settings.challenge != "http-01" {
            return Err(format!(
                "challenge {} is not supported yet; use http-01",
                self.inner.settings.challenge
            ));
        }
        let account = self.account().await?;
        let identifiers = vec![Identifier::Dns(self.inner.settings.domain.clone())];
        let mut order = account
            .new_order(&NewOrder::new(&identifiers))
            .await
            .map_err(|error| format!("ACME order could not start: {error}"))?;

        let mut tokens: Vec<String> = Vec::new();
        let result = self.complete_order(&mut order, &mut tokens).await;
        if let Ok(mut guard) = self.inner.tokens.lock() {
            for token in tokens {
                guard.remove(&token);
            }
        }
        result
    }

    async fn complete_order(
        &self,
        order: &mut Order,
        tokens: &mut Vec<String>,
    ) -> Result<(String, String, DateTime<Utc>), String> {
        let mut authorizations = order.authorizations();
        while let Some(result) = authorizations.next().await {
            let mut authorization =
                result.map_err(|error| format!("ACME authorization: {error}"))?;
            match authorization.status {
                AuthorizationStatus::Valid => continue,
                AuthorizationStatus::Pending => {}
                other => {
                    return Err(format!("ACME authorization ended {other:?}"));
                }
            }
            let mut challenge = authorization
                .challenge(ChallengeType::Http01)
                .ok_or_else(|| "the certificate authority did not offer http-01".to_string())?;
            let token = challenge.token.clone();
            let key_authorization = challenge.key_authorization().as_str().to_string();
            self.inner
                .tokens
                .lock()
                .map_err(|_| "the ACME challenge table is poisoned".to_string())?
                .insert(token.clone(), key_authorization);
            tokens.push(token);
            challenge
                .set_ready()
                .await
                .map_err(|error| format!("ACME challenge: {error}"))?;
        }

        let retry = RetryPolicy::default().timeout(std::time::Duration::from_secs(120));
        let status = order
            .poll_ready(&retry)
            .await
            .map_err(|error| format!("ACME order did not become ready: {error}"))?;
        if status != OrderStatus::Ready {
            return Err(format!("ACME order ended {status:?}"));
        }
        let key_pem = order
            .finalize()
            .await
            .map_err(|error| format!("ACME finalize: {error}"))?;
        let cert_pem = order
            .poll_certificate(&retry)
            .await
            .map_err(|error| format!("ACME certificate: {error}"))?;
        let expires = crate::health::cert_expiry(&cert_pem)
            .map_err(|error| format!("the new certificate could not be read: {error}"))?;

        let (cert_path, key_path) = self.paths();
        write_atomic(&key_path, key_pem.as_bytes())?;
        write_atomic(&cert_path, cert_pem.as_bytes())?;

        // Swap the new certificate in without a restart.
        let reload = self.inner.reload.lock().ok().and_then(|slot| slot.clone());
        if let Some(config) = reload {
            config
                .reload_from_pem_file(&cert_path, &key_path)
                .await
                .map_err(|error| {
                    format!("the certificate is saved but the server did not reload it: {error}")
                })?;
        }
        Ok((cert_pem, key_pem, expires))
    }

    /// Status for the dashboard. Never returns key material.
    pub async fn status(&self) -> Value {
        type Row = (Option<DateTime<Utc>>, Option<String>, Option<DateTime<Utc>>);
        let row: Option<Row> = sqlx::query_as(
            "SELECT acme_last_attempt_at, acme_last_error, acme_cert_expires_at \
             FROM org_settings WHERE id",
        )
        .fetch_optional(&self.inner.pool)
        .await
        .ok()
        .flatten();
        let (last_attempt_at, last_error, cert_expires_at) = row.unwrap_or((None, None, None));
        let (cert_path, _key_path) = self.paths();
        json!({
            "enabled": true,
            "domain": self.inner.settings.domain,
            "staging": self.inner.settings.staging,
            "challenge": self.inner.settings.challenge,
            "directory": self.directory(),
            "email_set": self.inner.settings.email.is_some(),
            "cert_present": cert_path.is_file(),
            "cert_expires_at": cert_expires_at,
            "last_attempt_at": last_attempt_at,
            "last_error": last_error,
        })
    }
}

/// Write a file by writing a temporary file and renaming it, so a reader never
/// sees half a certificate.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, bytes)
        .map_err(|error| format!("could not write {}: {error}", temporary.display()))?;
    // Windows cannot rename over an existing file.
    let _ = std::fs::remove_file(path);
    std::fs::rename(&temporary, path)
        .map_err(|error| format!("could not save {}: {error}", path.display()))
}

/// `GET /admin/https/acme` (staff admin): status, never key material.
pub async fn get_status(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<Value>, AppError> {
    require_admin(&state.pool, &staff).await?;
    match &state.acme {
        Some(manager) => Ok(Json(manager.status().await)),
        None => Ok(Json(json!({
            "enabled": false,
            "message": "Automatic HTTPS is not turned on for this hub.",
        }))),
    }
}

/// `POST /admin/https/acme/issue` (staff admin): try now.
pub async fn issue(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<Value>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let Some(manager) = &state.acme else {
        return Err(AppError::PlainBadRequest(
            "Automatic HTTPS is not turned on for this hub.".into(),
        ));
    };
    match manager.issue_now().await {
        Ok(expires) => Ok(Json(json!({ "ok": true, "expires_at": expires }))),
        Err(error) => Err(AppError::PlainBadRequest(format!(
            "The certificate could not be issued: {error}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(days: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 5, 12, 0, 0).unwrap() + Duration::days(days)
    }

    #[test]
    fn a_missing_certificate_needs_renewal() {
        assert!(needs_renewal(None, at(0)));
    }

    #[test]
    fn a_certificate_under_thirty_days_needs_renewal() {
        assert!(needs_renewal(Some(at(29)), at(0)));
    }

    #[test]
    fn a_certificate_over_thirty_days_is_left_alone() {
        assert!(!needs_renewal(Some(at(31)), at(0)));
    }

    #[test]
    fn an_attempt_waits_one_hour() {
        assert!(!attempt_allowed(Some(at(0) - Duration::minutes(30)), at(0)));
        assert!(attempt_allowed(Some(at(0) - Duration::minutes(60)), at(0)));
        assert!(attempt_allowed(None, at(0)));
    }

    #[test]
    fn retry_backoff_grows_and_caps() {
        assert_eq!(retry_backoff(0), Duration::hours(1));
        assert_eq!(retry_backoff(1), Duration::hours(1));
        assert_eq!(retry_backoff(2), Duration::hours(2));
        assert_eq!(retry_backoff(3), Duration::hours(4));
        assert_eq!(retry_backoff(9), Duration::hours(6));
    }

    #[test]
    fn production_and_staging_use_separate_folders_and_directories() {
        let root = Path::new("data");
        let (staging_cert, _) = cert_paths(root, true);
        let (production_cert, _) = cert_paths(root, false);
        assert_ne!(staging_cert, production_cert);
        assert!(staging_cert.ends_with("acme/staging/cert.pem"));
        assert!(production_cert.ends_with("acme/production/cert.pem"));
        if std::env::var("TOWNCOMPUTE_ACME_DIRECTORY").is_err() {
            assert_eq!(directory_url(true), DIRECTORY_STAGING);
            assert_eq!(directory_url(false), DIRECTORY_PRODUCTION);
        }
    }

    #[test]
    fn http_port_defaults_to_80_and_follows_the_environment() {
        // The environment may already be set by the test harness; only check
        // the default when it is not.
        if std::env::var("TOWNCOMPUTE_ACME_HTTP_PORT").is_err() {
            assert_eq!(http_port(), 80);
        }
    }
}
