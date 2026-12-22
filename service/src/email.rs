//! Outgoing email over SMTP (redesign step R3c).
//!
//! Staff enter SMTP settings in the dashboard; the password is sealed with
//! `crypto` and never leaves the service. When email is not set up every
//! caller still works with copy-paste links: [`configured`] reports false and
//! sending is skipped.

use std::time::Duration;

use lettre::message::{header::ContentType, Mailbox};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::Serialize;
use sqlx::PgPool;

use crate::{AppError, AppState};

#[derive(Debug, thiserror::Error)]
pub enum EmailError {
    #[error("email is not set up")]
    NotConfigured,
    #[error("invalid address: {0}")]
    Address(String),
    #[error("smtp error: {0}")]
    Transport(String),
}

impl From<EmailError> for AppError {
    fn from(error: EmailError) -> Self {
        AppError::BadRequest(error.to_string())
    }
}

/// The stored SMTP settings, never including the plaintext password.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Settings {
    pub smtp_host: Option<String>,
    pub smtp_port: Option<i32>,
    pub smtp_security: Option<String>,
    pub smtp_username: Option<String>,
    pub smtp_password_ciphertext: Option<Vec<u8>>,
    pub smtp_password_nonce: Option<Vec<u8>>,
    pub smtp_from_address: Option<String>,
    pub smtp_from_name: Option<String>,
}

impl Settings {
    pub async fn load(pool: &PgPool) -> Result<Self, AppError> {
        Ok(sqlx::query_as(
            "SELECT smtp_host, smtp_port, smtp_security, smtp_username, \
                    smtp_password_ciphertext, smtp_password_nonce, \
                    smtp_from_address, smtp_from_name \
             FROM org_settings WHERE id",
        )
        .fetch_one(pool)
        .await?)
    }

    pub fn server(&self) -> Option<&str> {
        self.smtp_host
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    pub fn from_address(&self) -> Option<&str> {
        self.smtp_from_address
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    pub fn password_set(&self) -> bool {
        self.smtp_password_ciphertext.is_some() && self.smtp_password_nonce.is_some()
    }

    pub fn security(&self) -> &str {
        match self.smtp_security.as_deref() {
            Some("tls") => "tls",
            Some("none") => "none",
            _ => "starttls",
        }
    }

    /// Email works when a server and a from address are set. Authentication is
    /// optional: some relays take no user name.
    pub fn configured(&self) -> bool {
        self.server().is_some() && self.from_address().is_some()
    }

    /// The settings the dashboard may see: the password is only a boolean.
    pub fn public_view(&self) -> PublicSettings {
        PublicSettings {
            configured: self.configured(),
            server: self.server().map(str::to_string),
            port: self.smtp_port.unwrap_or(587),
            security: self.security().to_string(),
            username: self.smtp_username.clone(),
            password_set: self.password_set(),
            from_address: self.from_address().map(str::to_string),
            from_name: self.smtp_from_name.clone(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PublicSettings {
    pub configured: bool,
    pub server: Option<String>,
    pub port: i32,
    pub security: String,
    pub username: Option<String>,
    pub password_set: bool,
    pub from_address: Option<String>,
    pub from_name: Option<String>,
}

/// Is outgoing email ready?
pub async fn configured(pool: &PgPool) -> Result<bool, AppError> {
    Ok(Settings::load(pool).await?.configured())
}

fn transport(
    state: &AppState,
    settings: &Settings,
) -> Result<AsyncSmtpTransport<Tokio1Executor>, EmailError> {
    let host = settings
        .server()
        .ok_or(EmailError::NotConfigured)?
        .to_string();
    let port = settings.smtp_port.unwrap_or(587);
    let mut builder =
        AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&host).port(port as u16);
    match settings.security() {
        "none" => {
            // Never send credentials over a connection with no TLS.
            if settings
                .smtp_username
                .as_deref()
                .map(str::trim)
                .is_some_and(|value| !value.is_empty())
            {
                return Err(EmailError::Transport(
                    "clear-text email security cannot be used with a username".into(),
                ));
            }
        }
        "tls" => {
            let tls = TlsParameters::new(host.clone())
                .map_err(|error| EmailError::Transport(error.to_string()))?;
            builder = builder.tls(Tls::Wrapper(tls));
        }
        _ => {
            let tls = TlsParameters::new(host.clone())
                .map_err(|error| EmailError::Transport(error.to_string()))?;
            builder = builder.tls(Tls::Required(tls));
        }
    }
    if let Some(username) = settings
        .smtp_username
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let password = match (
            &settings.smtp_password_ciphertext,
            &settings.smtp_password_nonce,
        ) {
            (Some(ciphertext), Some(nonce)) => String::from_utf8(
                state
                    .crypto
                    .decrypt(ciphertext, nonce)
                    .map_err(|error| EmailError::Transport(error.to_string()))?,
            )
            .map_err(|_| EmailError::Transport("stored password is not valid text".into()))?,
            _ => String::new(),
        };
        builder = builder.credentials(Credentials::new(username.to_string(), password));
    }
    Ok(builder.timeout(Some(Duration::from_secs(20))).build())
}

fn mailbox(address: &str, name: Option<&str>) -> Result<Mailbox, EmailError> {
    let parsed = address
        .trim()
        .parse()
        .map_err(|_| EmailError::Address(address.to_string()))?;
    let name = name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(Mailbox::new(name, parsed))
}

/// Send one plain-text email. Refuses with [`EmailError::NotConfigured`] when
/// staff have not set email up yet.
pub async fn send(state: &AppState, to: &str, subject: &str, text: &str) -> Result<(), EmailError> {
    let settings = Settings::load(&state.pool)
        .await
        .map_err(|_| EmailError::Transport("could not read email settings".into()))?;
    if !settings.configured() {
        return Err(EmailError::NotConfigured);
    }
    let from_address = settings.from_address().ok_or(EmailError::NotConfigured)?;
    let message = Message::builder()
        .from(mailbox(from_address, settings.smtp_from_name.as_deref())?)
        .to(mailbox(to, None)?)
        .subject(subject)
        .header(ContentType::TEXT_PLAIN)
        .body(text.to_string())
        .map_err(|error| EmailError::Transport(error.to_string()))?;

    let sent = transport(state, &settings)?.send(message).await;
    let error = sent.as_ref().err().map(ToString::to_string);
    record_result(state, error.as_deref()).await;
    sent.map_err(|error| EmailError::Transport(error.to_string()))?;
    Ok(())
}

/// Remember whether the last email left this computer, so System status can
/// say plainly when it did not. Only the failure text is kept, shortened.
async fn record_result(state: &AppState, error: Option<&str>) {
    let result = match error {
        None => {
            sqlx::query(
                "UPDATE org_settings SET email_last_ok_at = now(), \
                     email_last_error = NULL, email_last_error_at = NULL WHERE id",
            )
            .execute(&state.pool)
            .await
        }
        Some(text) => {
            let short: String = text.chars().take(200).collect();
            sqlx::query(
                "UPDATE org_settings SET email_last_error = $1, \
                     email_last_error_at = now() WHERE id",
            )
            .bind(short)
            .execute(&state.pool)
            .await
        }
    };
    if let Err(error) = result {
        tracing::warn!(%error, "could not record the last email result");
    }
}

/// True when `value` looks like an absolute http(s) URL we may put in a link.
pub fn valid_base_url(value: &str) -> Option<String> {
    let trimmed = value.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    Some(trimmed.to_string())
}

/// Scheme, host and an optional port only, lower case and with no path,
/// query or trailing slash. `None` when `value` is not an http(s) URL.
pub fn normalize_origin(value: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(value.trim()).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    match parsed.port() {
        Some(port) => Some(format!("{scheme}://{host}:{port}")),
        None => Some(format!("{scheme}://{host}")),
    }
}

/// Remember an origin the dashboard used on a staff-authenticated request, so
/// a later link can point to it.
pub async fn remember_origin(pool: &PgPool, base: &str) -> Result<(), AppError> {
    let Some(origin) = normalize_origin(base) else {
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO known_origins (origin, last_seen_at) VALUES ($1, now()) \
         ON CONFLICT (origin) DO UPDATE SET last_seen_at = now()",
    )
    .bind(&origin)
    .execute(pool)
    .await?;
    Ok(())
}

/// True when this origin points at this computer (a local test or dev page).
fn is_loopback_origin(origin: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(origin) else {
        return false;
    };
    matches!(
        parsed.host_str().map(str::to_ascii_lowercase).as_deref(),
        Some("localhost") | Some("127.0.0.1") | Some("[::1]") | Some("::1")
    )
}

/// The origin to put in an emailed link. The caller's choice is used only
/// when it matches a remembered origin; otherwise the most recently seen
/// origin that is not loopback is used, then the most recent loopback one,
/// and `None` when none is known yet.
pub async fn trusted_origin(
    pool: &PgPool,
    wanted: Option<&str>,
) -> Result<Option<String>, AppError> {
    if let Some(origin) = wanted.and_then(normalize_origin) {
        let found: Option<String> =
            sqlx::query_scalar("SELECT origin FROM known_origins WHERE origin = $1")
                .bind(&origin)
                .fetch_optional(pool)
                .await?;
        if found.is_some() {
            return Ok(found);
        }
    }
    let origins: Vec<String> =
        sqlx::query_scalar("SELECT origin FROM known_origins ORDER BY last_seen_at DESC, origin")
            .fetch_all(pool)
            .await?;
    Ok(origins
        .iter()
        .find(|origin| !is_loopback_origin(origin))
        .or_else(|| origins.first())
        .cloned())
}

#[cfg(test)]
mod tests {
    use super::normalize_origin;

    #[test]
    fn normalize_origin_keeps_only_scheme_host_and_port() {
        assert_eq!(
            normalize_origin("HTTPS://Chat.Example.ORG/some/path/?x=1#top").as_deref(),
            Some("https://chat.example.org")
        );
        assert_eq!(
            normalize_origin("  http://App.Example.Test:8080/  ").as_deref(),
            Some("http://app.example.test:8080")
        );
        assert_eq!(
            normalize_origin("http://[::1]:8090/chat").as_deref(),
            Some("http://[::1]:8090")
        );
    }

    #[test]
    fn normalize_origin_rejects_values_that_are_not_http_urls() {
        for value in ["", "not a url", "ftp://example.test", "javascript:alert(1)"] {
            assert_eq!(normalize_origin(value), None, "{value}");
        }
    }
}
