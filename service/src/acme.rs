//! Automatic HTTPS certificates (ACME, plan step 7, part A: http-01).
//!
//! A hub asks a certificate authority (Let's Encrypt) for a trusted
//! certificate for its public domain and renews it without help. The account
//! key and the certificate's private key are files under
//! `<data dir>/acme/<staging|production>/`; they are never stored in the
//! database and never included in the support bundle.
//!
//! Part A built the http-01 challenge. Part B adds dns-01 with a DNS provider
//! (Hostinger), for a hub on a private network with no open port.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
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
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::net::TcpListener;

use crate::accounts::require_admin;
use crate::acme_dns::{self, ApiToken, DnsProvider, HostingerProvider};
use crate::auth::StaffSession;
use crate::crypto::Crypto;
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

/// The DNS provider settings a dns-01 order needs. `Debug` redacts the token so
/// it can never be printed by a log line or an error dump.
#[derive(Clone)]
pub struct DnsSettings {
    pub provider: String,
    pub zone: Option<String>,
    pub token: Option<String>,
}

impl std::fmt::Debug for DnsSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DnsSettings")
            .field("provider", &self.provider)
            .field("zone", &self.zone)
            .field(
                "token",
                &if self.token.is_some() {
                    "<redacted>"
                } else {
                    "<none>"
                },
            )
            .finish()
    }
}

/// The settings a running automatic-HTTPS manager needs.
#[derive(Debug, Clone)]
pub struct AcmeSettings {
    pub domain: String,
    pub email: Option<String>,
    pub staging: bool,
    pub challenge: String,
    pub dns: Option<DnsSettings>,
}

impl AcmeSettings {
    /// Read the ACME columns from `org_settings`. The DNS token is decrypted
    /// here and kept only in memory; it is never written back or logged.
    pub async fn load(pool: &PgPool, crypto: &Crypto) -> Result<Option<Self>, sqlx::Error> {
        type Row = (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<bool>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
        );
        let row: Option<Row> = sqlx::query_as(
            "SELECT acme_domain, acme_email, acme_challenge, acme_staging, tls_mode, \
                    acme_dns_provider, acme_dns_zone, acme_dns_token_ciphertext, \
                    acme_dns_token_nonce \
             FROM org_settings WHERE id",
        )
        .fetch_optional(pool)
        .await?;
        let Some((domain, email, challenge, staging, mode, provider, zone, ciphertext, nonce)) =
            row
        else {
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
        let dns = provider
            .map(|provider| provider.trim().to_string())
            .filter(|provider| !provider.is_empty())
            .map(|provider| DnsSettings {
                provider,
                zone: zone
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty()),
                token: decrypt_dns_token(crypto, ciphertext.as_deref(), nonce.as_deref()),
            });
        Ok(Some(Self {
            domain,
            email: email
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            staging: staging.unwrap_or(true),
            challenge: challenge.unwrap_or_else(|| "dns-01".into()),
            dns,
        }))
    }
}

/// Decrypt a saved token. A damaged value is logged without the ciphertext and
/// treated as missing, so the order fails with a clear "set the token" error.
fn decrypt_dns_token(
    crypto: &Crypto,
    ciphertext: Option<&[u8]>,
    nonce: Option<&[u8]>,
) -> Option<String> {
    let (ciphertext, nonce) = (ciphertext?, nonce?);
    match crypto.decrypt(ciphertext, nonce) {
        Ok(plaintext) => String::from_utf8(plaintext).ok(),
        Err(error) => {
            tracing::warn!(%error, "the saved Hostinger DNS token could not be decrypted");
            None
        }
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

/// Which ACME challenge an order uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChallengeKind {
    Http,
    Dns,
}

/// Remove every TXT record an order created. A delete failure is logged and
/// never replaces the order's own result: the order already succeeded or
/// failed for its own reason.
async fn cleanup_txt_records(provider: &dyn DnsProvider, created: &[(String, String)]) {
    for (fqdn, value) in created {
        if let Err(error) = provider.delete_txt(fqdn, value).await {
            tracing::warn!(%fqdn, %error, "could not delete the ACME TXT record");
        }
    }
}

/// The TXT record name for an identifier: `_acme-challenge.hub.example`.
/// A wildcard authorization (`*.example`) uses the same name as the apex.
fn dns_record_name(identifier: &str) -> Result<String, String> {
    let domain = identifier.trim().trim_end_matches('.');
    let domain = domain.strip_prefix("*.").unwrap_or(domain);
    if domain.is_empty() {
        return Err("the certificate authority gave an empty identifier".to_string());
    }
    Ok(format!("_acme-challenge.{domain}"))
}

type TokenMap = Arc<Mutex<HashMap<String, String>>>;

struct Inner {
    pool: PgPool,
    data_dir: PathBuf,
    /// Saved settings can change while the process serves (the Settings form
    /// and the setup wizard both save them), so they are behind a lock rather
    /// than fixed when the manager is built.
    settings: RwLock<AcmeSettings>,
    /// token -> key authorization, answered while an order is in progress.
    tokens: TokenMap,
    /// The running TLS server, so a new certificate takes effect without a
    /// restart.
    reload: Mutex<Option<axum_server::tls_rustls::RustlsConfig>>,
    /// Sends `true` to stop the renewal task when automatic HTTPS is turned
    /// off. `None` when no renewal task is running.
    renewal: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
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
                settings: RwLock::new(settings),
                tokens: Arc::new(Mutex::new(HashMap::new())),
                reload: Mutex::new(None),
                renewal: Mutex::new(None),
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

    /// A copy of the current settings. Callers must not cache it across an
    /// order, because a settings save can replace it at any time.
    pub fn settings(&self) -> AcmeSettings {
        self.inner
            .settings
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().clone())
    }

    /// Replace the settings in place after a save. The challenge listener, the
    /// renewal task and the TLS reload handle all keep working, so a staff
    /// member can press "Get certificate now" without a restart.
    pub fn update_settings(&self, settings: AcmeSettings) {
        match self.inner.settings.write() {
            Ok(mut guard) => *guard = settings,
            Err(poisoned) => *poisoned.into_inner() = settings,
        }
    }

    pub fn directory(&self) -> String {
        directory_url(self.settings().staging)
    }

    pub fn paths(&self) -> (PathBuf, PathBuf) {
        cert_paths(&self.inner.data_dir, self.settings().staging)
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

    /// Check the saved certificate now, then every 12 hours. Does nothing if a
    /// renewal task is already running.
    pub fn spawn_renewal(&self) {
        self.spawn_renewal_after(StdDuration::ZERO);
    }

    /// Start the renewal task but wait one full interval before its first
    /// check. A manager started by a settings save uses this: staff run the
    /// first order themselves with "Get certificate now".
    pub fn spawn_renewal_deferred(&self) {
        self.spawn_renewal_after(StdDuration::from_secs(RENEWAL_CHECK_HOURS * 3600));
    }

    fn spawn_renewal_after(&self, first_delay: StdDuration) {
        let mut slot = match self.inner.renewal.lock() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        };
        if slot.is_some() {
            return;
        }
        let (cancel, mut cancelled) = tokio::sync::watch::channel(false);
        *slot = Some(cancel);
        drop(slot);
        let manager = self.clone();
        tokio::spawn(async move {
            let mut delay = first_delay;
            loop {
                tokio::select! {
                    _ = cancelled.changed() => break,
                    _ = tokio::time::sleep(delay) => {}
                }
                let mut retry_cancel = cancelled.clone();
                manager.tick_cancellable(Some(&mut retry_cancel)).await;
                delay = StdDuration::from_secs(RENEWAL_CHECK_HOURS * 3600);
            }
        });
    }

    /// Stop the renewal task, e.g. when automatic HTTPS is turned off. An
    /// order already in progress is left to finish.
    pub fn stop_renewal(&self) {
        let sender = match self.inner.renewal.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(sender) = sender {
            let _ = sender.send(true);
        }
    }

    /// One scheduled check. Failures retry with backoff (1 h, 2 h, 4 h, 6 h)
    /// so a broken DNS or firewall is not hammered. The retry loop stops as
    /// soon as automatic HTTPS is turned off, and re-reads the settings each
    /// round (audit COR-12).
    pub async fn tick(&self) {
        self.tick_cancellable(None).await;
    }

    async fn tick_cancellable(&self, mut cancel: Option<&mut tokio::sync::watch::Receiver<bool>>) {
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
                    // Settings can be replaced while this order is running; a
                    // manager told to stop should not keep trying a bad token.
                    let stopped = cancel
                        .as_ref()
                        .map(|receiver| *receiver.borrow())
                        .unwrap_or(false);
                    if stopped || self.settings().domain.trim().is_empty() {
                        tracing::info!("automatic HTTPS was turned off; stopping retries");
                        return;
                    }
                    let delay = retry_backoff(failures).to_std().unwrap_or_default();
                    match cancel.as_mut() {
                        Some(receiver) => {
                            tokio::select! {
                                _ = receiver.changed() => {
                                    tracing::info!("automatic HTTPS was turned off; stopping retries");
                                    return;
                                }
                                _ = tokio::time::sleep(delay) => {}
                            }
                        }
                        None => tokio::time::sleep(delay).await,
                    }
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
                    domain = %self.settings().domain,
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
        let dir = environment_dir(&self.inner.data_dir, self.settings().staging);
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
            .settings()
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
        crate::write_private_file(&credentials_path, text.as_bytes())
            .map_err(|error| format!("could not save the ACME account: {error}"))?;
        Ok(account)
    }

    async fn run_order(&self) -> Result<(String, String, DateTime<Utc>), String> {
        let settings = self.settings();
        let kind = match settings.challenge.as_str() {
            "http-01" => ChallengeKind::Http,
            "dns-01" => ChallengeKind::Dns,
            other => {
                return Err(format!(
                    "challenge {other} is not supported; use http-01 or dns-01"
                ))
            }
        };
        // Build the provider before the order starts, so a missing token fails
        // without leaving a half-finished order at the certificate authority.
        let provider = match kind {
            ChallengeKind::Http => None,
            ChallengeKind::Dns => Some(self.dns_provider()?),
        };
        let account = self.account().await?;
        let identifiers = vec![Identifier::Dns(settings.domain.clone())];
        let mut order = account
            .new_order(&NewOrder::new(&identifiers))
            .await
            .map_err(|error| format!("ACME order could not start: {error}"))?;

        let mut tokens: Vec<String> = Vec::new();
        let mut created: Vec<(String, String)> = Vec::new();
        let result = self
            .complete_order(
                &mut order,
                kind,
                provider
                    .as_ref()
                    .map(|provider| provider as &dyn DnsProvider),
                &mut tokens,
                &mut created,
            )
            .await;
        if let Ok(mut guard) = self.inner.tokens.lock() {
            for token in tokens {
                guard.remove(&token);
            }
        }
        // Always remove the TXT records, whether the order worked or not.
        if let Some(provider) = &provider {
            cleanup_txt_records(provider, &created).await;
        }
        result
    }

    /// The Hostinger provider for a dns-01 order, from the saved settings.
    fn dns_provider(&self) -> Result<HostingerProvider, String> {
        let settings = self.settings();
        let dns = settings
            .dns
            .as_ref()
            .ok_or_else(|| "DNS-01 needs a DNS provider in Settings".to_string())?;
        if dns.provider != "hostinger" {
            return Err(format!(
                "DNS provider {:?} is not supported; use Hostinger",
                dns.provider
            ));
        }
        let token = dns
            .token
            .as_deref()
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| "the Hostinger API token is not set in Settings".to_string())?;
        Ok(HostingerProvider::new(
            ApiToken::new(token.to_string()),
            dns.zone.clone(),
        ))
    }

    async fn complete_order(
        &self,
        order: &mut Order,
        kind: ChallengeKind,
        provider: Option<&dyn DnsProvider>,
        tokens: &mut Vec<String>,
        created: &mut Vec<(String, String)>,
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
            match kind {
                ChallengeKind::Http => {
                    let mut challenge =
                        authorization
                            .challenge(ChallengeType::Http01)
                            .ok_or_else(|| {
                                "the certificate authority did not offer http-01".to_string()
                            })?;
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
                ChallengeKind::Dns => {
                    let provider =
                        provider.ok_or_else(|| "DNS-01 needs a DNS provider".to_string())?;
                    let fqdn = dns_record_name(&authorization.identifier().to_string())?;
                    let mut challenge =
                        authorization
                            .challenge(ChallengeType::Dns01)
                            .ok_or_else(|| {
                                "the certificate authority did not offer dns-01".to_string()
                            })?;
                    let value = challenge.key_authorization().dns_value();
                    provider.create_txt(&fqdn, &value).await.map_err(|error| {
                        format!("could not create the DNS TXT record at {fqdn}: {error}")
                    })?;
                    created.push((fqdn.clone(), value.to_string()));
                    acme_dns::wait_for_txt(&fqdn, &value)
                        .await
                        .map_err(|error| error.to_string())?;
                    challenge
                        .set_ready()
                        .await
                        .map_err(|error| format!("ACME challenge: {error}"))?;
                }
            }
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
        crate::restrict_private(&key_path)
            .map_err(|error| format!("could not restrict {}: {error}", key_path.display()))?;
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
        let settings = self.settings();
        let (cert_path, _key_path) = self.paths();
        json!({
            "enabled": true,
            "domain": settings.domain,
            "staging": settings.staging,
            "challenge": settings.challenge,
            "directory": self.directory(),
            "email_set": settings.email.is_some(),
            "cert_present": cert_path.is_file(),
            "cert_expires_at": cert_expires_at,
            "last_attempt_at": last_attempt_at,
            "last_error": last_error,
            // The DNS token itself is never included.
            "dns_provider": settings.dns.as_ref().map(|dns| dns.provider.clone()),
            "dns_zone": settings.dns.as_ref().and_then(|dns| dns.zone.clone()),
            "dns_token_set": settings
                .dns
                .as_ref()
                .and_then(|dns| dns.token.as_ref())
                .is_some(),
        })
    }
}

/// Shared slot for the running automatic-HTTPS manager. Staff can save the
/// settings (and turn automatic HTTPS on) while the process serves, so the
/// manager is not fixed at startup. Every clone of `AppState` sees the same
/// slot.
#[derive(Clone, Default)]
pub struct AcmeSlot {
    inner: Arc<RwLock<Option<AcmeManager>>>,
}

impl AcmeSlot {
    pub fn new(manager: Option<AcmeManager>) -> Self {
        Self {
            inner: Arc::new(RwLock::new(manager)),
        }
    }

    pub fn get(&self) -> Option<AcmeManager> {
        match self.inner.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    pub fn set(&self, manager: AcmeManager) {
        match self.inner.write() {
            Ok(mut guard) => *guard = Some(manager),
            Err(poisoned) => *poisoned.into_inner() = Some(manager),
        }
    }

    pub fn clear(&self) {
        match self.inner.write() {
            Ok(mut guard) => *guard = None,
            Err(poisoned) => *poisoned.into_inner() = None,
        }
    }
}

/// Bring the running manager in line with the settings just saved. Called by
/// both the Automatic HTTPS form and the wizard's HTTPS step.
///
/// Automatic: update a running manager in place (so "Get certificate now"
/// works without a restart), or start one when the process began without it.
/// Anything else: stop the renewal task and report automatic HTTPS as off.
pub async fn apply_saved_settings(state: &AppState) {
    match AcmeSettings::load(&state.pool, &state.crypto).await {
        Ok(Some(settings)) => {
            if let Some(manager) = state.acme.get() {
                manager.update_settings(settings);
                manager.spawn_renewal();
            } else {
                let manager =
                    AcmeManager::new(state.pool.clone(), state.data_dir.clone(), settings);
                manager.clone().spawn_challenge_listener();
                manager.spawn_renewal_deferred();
                state.acme.set(manager);
            }
        }
        Ok(None) => {
            if let Some(manager) = state.acme.get() {
                manager.stop_renewal();
            }
            state.acme.clear();
        }
        Err(error) => {
            // A transient read failure must not switch off a working manager.
            tracing::warn!(%error, "could not reload the automatic HTTPS settings");
        }
    }
}

/// Write a file by writing a temporary file and renaming it, so a reader never
/// sees half a certificate.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        crate::create_private_dir(parent)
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
    match state.acme.get() {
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
    let Some(manager) = state.acme.get() else {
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

/// The saved Automatic-HTTPS settings, as the dashboard may see them. The DNS
/// token is only ever reported as `dns_token_set`; it is never returned.
#[derive(Debug, Serialize)]
pub struct AcmeSettingsResponse {
    pub domain: Option<String>,
    pub email: Option<String>,
    pub challenge: String,
    pub staging: bool,
    pub dns_provider: Option<String>,
    pub dns_zone: Option<String>,
    pub dns_token_set: bool,
    pub restart_required: bool,
}

type SettingsRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<bool>,
    Option<String>,
    Option<String>,
    Option<Vec<u8>>,
);

const SETTINGS_SELECT: &str = "SELECT acme_domain, acme_email, acme_challenge, acme_staging, \
     acme_dns_provider, acme_dns_zone, acme_dns_token_ciphertext \
     FROM org_settings WHERE id";

impl AcmeSettingsResponse {
    fn from_row(row: SettingsRow) -> Self {
        let (domain, email, challenge, staging, provider, zone, token) = row;
        Self {
            domain: domain.filter(|value| !value.trim().is_empty()),
            email: email.filter(|value| !value.trim().is_empty()),
            challenge: challenge.unwrap_or_else(|| "dns-01".into()),
            staging: staging.unwrap_or(true),
            dns_provider: provider,
            dns_zone: zone,
            dns_token_set: token.is_some_and(|value| !value.is_empty()),
            restart_required: true,
        }
    }
}

/// `GET /admin/https/acme/settings` (staff admin): saved settings, no token.
pub async fn get_settings(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<AcmeSettingsResponse>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let row: Option<SettingsRow> = sqlx::query_as(SETTINGS_SELECT)
        .fetch_optional(&state.pool)
        .await?;
    let row = row.unwrap_or((None, None, None, None, None, None, None));
    Ok(Json(AcmeSettingsResponse::from_row(row)))
}

#[derive(Debug, Deserialize)]
pub struct AcmeSettingsUpdate {
    pub domain: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub challenge: Option<String>,
    /// Omitted keeps the saved value.
    #[serde(default)]
    pub staging: Option<bool>,
    #[serde(default)]
    pub dns_provider: Option<String>,
    #[serde(default)]
    pub dns_zone: Option<String>,
    /// Write-only. Omitted or empty keeps the saved token.
    #[serde(default)]
    pub dns_token: Option<String>,
}

/// A plain hostname: at least two labels, letters/digits/hyphens, no spaces.
fn valid_domain(domain: &str) -> bool {
    let mut labels = domain.split('.');
    if domain.split('.').count() < 2 {
        return false;
    }
    labels.all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// `PUT /admin/https/acme/settings` (staff admin): save the Automatic HTTPS
/// settings and turn on `tls_mode = 'acme'`. The token is sealed with the
/// service key and never read back.
pub async fn put_settings(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<AcmeSettingsUpdate>,
) -> Result<Json<AcmeSettingsResponse>, AppError> {
    require_admin(&state.pool, &staff).await?;

    let domain = body
        .domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if !valid_domain(&domain) {
        return Err(AppError::BadRequest(
            "Enter the hub's public domain, such as hub.example.com.".into(),
        ));
    }
    let challenge = body
        .challenge
        .as_deref()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "dns-01".to_string());
    if !matches!(challenge.as_str(), "http-01" | "dns-01") {
        return Err(AppError::BadRequest(
            "The challenge must be http-01 or dns-01.".into(),
        ));
    }
    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let provider = body
        .dns_provider
        .as_deref()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    if let Some(provider) = &provider {
        if provider != "hostinger" {
            return Err(AppError::BadRequest(
                "Only Hostinger is supported as the DNS provider.".into(),
            ));
        }
    }
    if challenge == "dns-01" && provider.is_none() {
        return Err(AppError::BadRequest(
            "DNS-01 needs a DNS provider; choose Hostinger.".into(),
        ));
    }
    let zone = body
        .dns_zone
        .as_deref()
        .map(|value| value.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    if let Some(zone) = &zone {
        acme_dns::zone_and_name(&domain, Some(zone))
            .map_err(|error| AppError::BadRequest(error.to_string()))?;
    }

    let token = body
        .dns_token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let (ciphertext, nonce) = match token {
        Some(token) => {
            let (ciphertext, nonce) = state
                .crypto
                .encrypt(token.as_bytes())
                .map_err(|_| AppError::BadRequest("the DNS token could not be saved".into()))?;
            (Some(ciphertext), Some(nonce))
        }
        None => (None, None),
    };

    let result = sqlx::query(
        "UPDATE org_settings SET tls_mode = 'acme', acme_domain = $1, acme_email = $2, \
             acme_challenge = $3, acme_staging = COALESCE($4, acme_staging), \
             acme_dns_provider = $5, acme_dns_zone = $6, \
             acme_dns_token_ciphertext = CASE WHEN $5 IS NULL THEN NULL \
                 ELSE COALESCE($7, acme_dns_token_ciphertext) END, \
             acme_dns_token_nonce = CASE WHEN $5 IS NULL THEN NULL \
                 ELSE COALESCE($8, acme_dns_token_nonce) END, \
             updated_at = now() \
         WHERE id",
    )
    .bind(&domain)
    .bind(&email)
    .bind(&challenge)
    .bind(body.staging)
    .bind(&provider)
    .bind(&zone)
    .bind(&ciphertext)
    .bind(&nonce)
    .execute(&state.pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "the organization settings have not been set up yet".into(),
        ));
    }

    let row: Option<SettingsRow> = sqlx::query_as(SETTINGS_SELECT)
        .fetch_optional(&state.pool)
        .await?;
    let row = row.unwrap_or((
        Some(domain),
        email,
        Some(challenge),
        body.staging,
        provider,
        zone,
        ciphertext,
    ));
    // Start or update the running manager now, so the staff member can press
    // "Get certificate now" straight after saving.
    apply_saved_settings(&state).await;
    Ok(Json(AcmeSettingsResponse::from_row(row)))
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

    struct FakeProvider {
        deleted: std::sync::Mutex<Vec<(String, String)>>,
        fail_delete: bool,
    }

    #[async_trait::async_trait]
    impl DnsProvider for FakeProvider {
        async fn create_txt(&self, _fqdn: &str, _value: &str) -> Result<(), acme_dns::DnsError> {
            Ok(())
        }

        async fn delete_txt(&self, fqdn: &str, value: &str) -> Result<(), acme_dns::DnsError> {
            self.deleted
                .lock()
                .unwrap()
                .push((fqdn.to_string(), value.to_string()));
            if self.fail_delete {
                return Err(acme_dns::DnsError::Provider("mock delete failed".into()));
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn every_created_txt_record_is_deleted_after_an_order() {
        let provider = FakeProvider {
            deleted: std::sync::Mutex::new(Vec::new()),
            fail_delete: false,
        };
        let created = vec![
            (
                "_acme-challenge.a.example".to_string(),
                "value-a".to_string(),
            ),
            (
                "_acme-challenge.b.example".to_string(),
                "value-b".to_string(),
            ),
        ];
        cleanup_txt_records(&provider, &created).await;
        assert_eq!(*provider.deleted.lock().unwrap(), created);
    }

    #[tokio::test]
    async fn a_failed_delete_does_not_stop_the_other_cleanups() {
        let provider = FakeProvider {
            deleted: std::sync::Mutex::new(Vec::new()),
            fail_delete: true,
        };
        let created = vec![
            (
                "_acme-challenge.a.example".to_string(),
                "value-a".to_string(),
            ),
            (
                "_acme-challenge.b.example".to_string(),
                "value-b".to_string(),
            ),
        ];
        cleanup_txt_records(&provider, &created).await;
        assert_eq!(provider.deleted.lock().unwrap().len(), 2);
    }

    #[test]
    fn dns_record_names_follow_the_identifier() {
        assert_eq!(
            dns_record_name("hub.towncompute.net").unwrap(),
            "_acme-challenge.hub.towncompute.net"
        );
        assert_eq!(
            dns_record_name("towncompute.net.").unwrap(),
            "_acme-challenge.towncompute.net"
        );
        assert_eq!(
            dns_record_name("*.towncompute.net").unwrap(),
            "_acme-challenge.towncompute.net"
        );
        assert!(dns_record_name("  ").is_err());
    }

    #[test]
    fn the_dns_token_is_redacted_from_debug() {
        let settings = DnsSettings {
            provider: "hostinger".into(),
            zone: Some("towncompute.net".into()),
            token: Some("hostinger-secret-token".into()),
        };
        let printed = format!("{settings:?}");
        assert!(!printed.contains("hostinger-secret-token"), "{printed}");
        assert!(printed.contains("redacted"), "{printed}");
    }

    #[test]
    fn only_plain_domains_are_accepted() {
        for good in [
            "hub.example.com",
            "a.b.towncompute.net",
            "hub-1.towncompute.net",
        ] {
            assert!(valid_domain(good), "{good}");
        }
        for bad in [
            "",
            "hub",
            "hub..example.com",
            "-hub.example.com",
            "hub-.example.com",
            "hub example.com",
            "https://hub.example.com",
        ] {
            assert!(!valid_domain(bad), "{bad}");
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
