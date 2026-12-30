//! The setup wizard: saved progress, the address members type, the HTTPS
//! choice and a test chat that really goes through the router.
//!
//! Everything here is for staff admins only. Address, port and contact are
//! small settings; the certificate checks read the two PEM files the operator
//! names and never change them, unless they ask for a test certificate, which
//! is written under `TOWNCOMPUTE_DATA_DIR`.

use std::net::{IpAddr, UdpSocket};
use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::accounts::require_admin;
use crate::auth::Session;
use crate::{AppError, AppState};

pub const STEP_COUNT: i32 = 7;

/// Everything the wizard screen needs in one read.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct WizardRow {
    pub setup_step: i32,
    pub setup_completed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub org_name: String,
    pub public_host: Option<String>,
    pub public_port: Option<i32>,
    pub tls_mode: Option<String>,
    pub tls_cert_path: Option<String>,
    pub tls_key_path: Option<String>,
    pub support_contact: Option<String>,
    pub member_model: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Suggestions {
    pub hostnames: Vec<String>,
    pub addresses: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct WizardState {
    #[serde(flatten)]
    pub row: WizardRow,
    pub step: i32,
    pub completed: bool,
    pub default_model: String,
    pub data_dir: String,
    pub suggestions: Suggestions,
}

async fn load_row(state: &AppState) -> Result<WizardRow, AppError> {
    Ok(sqlx::query_as::<_, WizardRow>(
        "SELECT setup_step, setup_completed_at, org_name, public_host, public_port, \
             tls_mode, tls_cert_path, tls_key_path, support_contact, member_model \
         FROM org_settings WHERE id",
    )
    .fetch_one(&state.pool)
    .await?)
}

fn clamp_step(step: i32) -> i32 {
    step.clamp(1, STEP_COUNT)
}

/// The wizard resumes where it stopped. A finished wizard reopens at step 1 so
/// staff can review or change any setting.
fn resume_step(row: &WizardRow) -> i32 {
    if row.setup_completed_at.is_some() {
        1
    } else {
        clamp_step(row.setup_step)
    }
}

/// This computer's name, from the OS environment.
pub fn local_hostnames() -> Vec<String> {
    let mut names = Vec::new();
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim().to_lowercase();
            if !value.is_empty() && !names.contains(&value) {
                names.push(value);
            }
        }
    }
    names
}

/// The address other computers on the same network reach this one at. Asking
/// the OS for the route to a TEST-NET address (192.0.2.1) sends no packets; it
/// only reveals which local address the OS would use.
pub fn local_ip_addresses() -> Vec<String> {
    let mut found = Vec::new();
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("192.0.2.1:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                let ip = addr.ip();
                if !ip.is_loopback() && !ip.is_unspecified() {
                    found.push(ip.to_string());
                }
            }
        }
    }
    found
}

/// `GET /admin/setup`: saved progress plus this computer's suggested names.
pub async fn get_setup(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<WizardState>, AppError> {
    require_admin(&state.pool, &staff(&session)).await?;
    let row = load_row(&state).await?;
    let step = resume_step(&row);
    let completed = row.setup_completed_at.is_some();
    Ok(Json(WizardState {
        row,
        step,
        completed,
        default_model: state.default_model.clone(),
        data_dir: state.data_dir.to_string_lossy().to_string(),
        suggestions: Suggestions {
            hostnames: local_hostnames(),
            addresses: local_ip_addresses(),
        },
    }))
}

/// The address staff share in invite links. Any staff member may read it.
#[derive(Debug, Serialize)]
pub struct ShareBase {
    pub base: Option<String>,
    pub has_address: bool,
}

/// `GET /admin/share-base`: the saved public address as a URL, or none yet.
pub async fn share_base(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<ShareBase>, AppError> {
    if session.role != "staff" {
        return Err(AppError::Forbidden);
    }
    let row = load_row(&state).await?;
    let host = row
        .public_host
        .as_deref()
        .map(str::trim)
        .filter(|host| !host.is_empty());
    let Some(host) = host else {
        return Ok(Json(ShareBase {
            base: None,
            has_address: false,
        }));
    };
    let https = row.tls_mode.as_deref() != Some("none");
    let port = row.public_port.unwrap_or(if https { 443 } else { 8090 });
    let scheme = if https { "https" } else { "http" };
    let hide_port = (https && port == 443) || (!https && port == 80);
    let base = if hide_port {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:{port}")
    };
    Ok(Json(ShareBase {
        base: Some(base),
        has_address: true,
    }))
}

fn staff(session: &Session) -> crate::auth::StaffSession {
    crate::auth::StaffSession {
        session_id: session.session_id,
        id: session.id,
        display_name: session.display_name.clone(),
        email: session.email.clone(),
        role: session.role.clone(),
    }
}

#[derive(Debug, Deserialize)]
pub struct SetupUpdate {
    #[serde(default)]
    pub step: Option<i32>,
    #[serde(default)]
    pub public_host: Option<String>,
    #[serde(default)]
    pub public_port: Option<i32>,
    #[serde(default)]
    pub contact: Option<String>,
    #[serde(default)]
    pub completed: bool,
}

/// A host name or address, without a scheme, path or spaces.
fn clean_host(raw: &str) -> Result<String, AppError> {
    let host = raw
        .trim()
        .trim_end_matches('/')
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim()
        .to_lowercase();
    if host.is_empty() {
        return Err(AppError::BadRequest(
            "Enter the address members will type.".into(),
        ));
    }
    if host.contains([' ', '/', '\\', '@', ':']) {
        return Err(AppError::BadRequest(
            "Use just the address, like ai.example.org, without a port or a path.".into(),
        ));
    }
    Ok(host)
}

/// `PUT /admin/setup`: save progress, the address or the contact. Every field
/// is optional so each step saves only what it changed.
pub async fn put_setup(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<SetupUpdate>,
) -> Result<Json<WizardState>, AppError> {
    require_admin(&state.pool, &staff(&session)).await?;

    let host = match body.public_host.as_deref() {
        Some(raw) => Some(clean_host(raw)?),
        None => None,
    };
    if let Some(port) = body.public_port {
        if !(1..=65535).contains(&port) {
            return Err(AppError::BadRequest(
                "Enter a port between 1 and 65535.".into(),
            ));
        }
    }
    let step = body.step.map(clamp_step);

    sqlx::query(
        "UPDATE org_settings SET \
             setup_step = COALESCE($1, setup_step), \
             public_host = COALESCE($2, public_host), \
             public_port = COALESCE($3, public_port), \
             support_contact = COALESCE($4, support_contact), \
             setup_completed_at = CASE WHEN $5 THEN now() ELSE setup_completed_at END, \
             updated_at = now() \
         WHERE id",
    )
    .bind(step)
    .bind(host)
    .bind(body.public_port)
    .bind(body.contact.map(|value| value.trim().to_string()))
    .bind(body.completed)
    .execute(&state.pool)
    .await?;

    get_setup(State(state), session).await
}

#[derive(Debug, Clone, Serialize)]
pub struct CertInfo {
    pub subject: String,
    pub issuer: String,
    pub expires_at: String,
    pub covers_host: bool,
    pub host: String,
    pub cert_path: String,
    pub key_path: String,
}

/// Certificate details from a PEM pair. Shared with the tests.
pub fn check_cert_pair(cert_pem: &[u8], key_pem: &[u8], host: &str) -> Result<CertInfo, String> {
    crate::install_crypto_provider();
    let mut cert_reader = cert_pem;
    let certs: Vec<rustls::pki_types::CertificateDer<'static>> =
        rustls_pemfile::certs(&mut cert_reader)
            .collect::<Result<_, _>>()
            .map_err(|_| "The certificate file could not be read.".to_string())?;
    if certs.is_empty() {
        return Err("The certificate file has no certificate in it.".to_string());
    }
    let mut key_reader = key_pem;
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|_| "The private key file could not be read.".to_string())?
        .ok_or_else(|| "The private key file has no key in it.".to_string())?;

    let provider = rustls::crypto::ring::default_provider();
    rustls::sign::CertifiedKey::from_der(certs.clone(), key, &provider).map_err(
        |error| match error {
            rustls::Error::InconsistentKeys(_) => {
                "The key does not match the certificate.".to_string()
            }
            _ => "The certificate and key could not be loaded.".to_string(),
        },
    )?;

    let (_, cert) = x509_parser::parse_x509_certificate(certs[0].as_ref())
        .map_err(|_| "The certificate could not be read.".to_string())?;
    let expires = cert.validity().not_after;
    if !cert.validity().is_valid() {
        return Err(format!(
            "This certificate expired on {}.",
            expires.to_rfc2822().unwrap_or_else(|_| expires.to_string())
        ));
    }

    let covers_host = cert_covers_host(&cert, host);
    if !covers_host {
        return Err(format!(
            "This certificate is not for {host}. It is for {}.",
            cert_names(&cert).join(", ")
        ));
    }

    Ok(CertInfo {
        subject: cert.subject().to_string(),
        issuer: cert.issuer().to_string(),
        expires_at: expires.to_rfc2822().unwrap_or_else(|_| expires.to_string()),
        covers_host,
        host: host.to_string(),
        cert_path: String::new(),
        key_path: String::new(),
    })
}

fn cert_names(cert: &x509_parser::certificate::X509Certificate<'_>) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(Some(san)) = cert.subject_alternative_name() {
        for name in &san.value.general_names {
            match name {
                x509_parser::extensions::GeneralName::DNSName(name) => {
                    names.push((*name).to_string())
                }
                x509_parser::extensions::GeneralName::IPAddress(bytes) => {
                    if let Ok(ip) = ip_from_bytes(bytes) {
                        names.push(ip.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    if names.is_empty() {
        for common in cert.subject().iter_common_name() {
            if let Ok(value) = common.as_str() {
                names.push(value.to_string());
            }
        }
    }
    names
}

fn ip_from_bytes(bytes: &[u8]) -> Result<IpAddr, ()> {
    match bytes.len() {
        4 => Ok(IpAddr::from(<[u8; 4]>::try_from(bytes).map_err(|_| ())?)),
        16 => Ok(IpAddr::from(<[u8; 16]>::try_from(bytes).map_err(|_| ())?)),
        _ => Err(()),
    }
}

fn cert_covers_host(cert: &x509_parser::certificate::X509Certificate<'_>, host: &str) -> bool {
    let host = host.to_lowercase();
    if let Ok(Some(san)) = cert.subject_alternative_name() {
        for name in &san.value.general_names {
            match name {
                x509_parser::extensions::GeneralName::DNSName(name) => {
                    if dns_matches(&name.to_lowercase(), &host) {
                        return true;
                    }
                }
                x509_parser::extensions::GeneralName::IPAddress(bytes) => {
                    if let (Ok(ip), Ok(wanted)) = (ip_from_bytes(bytes), host.parse::<IpAddr>()) {
                        if ip == wanted {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    cert.subject()
        .iter_common_name()
        .filter_map(|name| name.as_str().ok())
        .any(|name| dns_matches(&name.to_lowercase(), &host))
}

/// An exact name, or a single-label wildcard like `*.example.org`.
fn dns_matches(pattern: &str, host: &str) -> bool {
    if pattern == host {
        return true;
    }
    if let Some(rest) = pattern.strip_prefix("*.") {
        if let Some(label) = host.split_once('.').map(|(label, _)| label) {
            return !label.is_empty() && host.split_once('.').map(|(_, tail)| tail) == Some(rest);
        }
    }
    false
}

/// The directories a certificate file may be read from. `TOWNCOMPUTE_TLS_DIRS`
/// is a comma or semicolon list; with it unset only the data folder is
/// allowed, matching where the self-signed pair is written.
fn tls_dirs(data_dir: &Path) -> Vec<PathBuf> {
    match std::env::var("TOWNCOMPUTE_TLS_DIRS") {
        Ok(value) if !value.trim().is_empty() => value
            .split([',', ';'])
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(PathBuf::from)
            .collect(),
        _ => vec![data_dir.to_path_buf()],
    }
}

/// A Windows path that does not start at a drive letter: a network share or a
/// device. Other systems have no such prefixes.
fn network_or_device(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    )
}

/// The server, share and folders of a share path, in lower case, the same for
/// `\\server\share` and its long form `\\?\UNC\server\share`. `None` for any
/// other path.
fn share_parts(path: &Path) -> Option<Vec<String>> {
    let text = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let rest = match text.strip_prefix(r"\\?\unc\") {
        Some(rest) => rest,
        None => text
            .strip_prefix(r"\\")
            .filter(|rest| !rest.starts_with(['?', '.']))?,
    };
    let parts: Vec<String> = rest
        .split('\\')
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    (parts.len() >= 2).then_some(parts)
}

/// True when `path` is a share path at or below the share folder `dir`.
fn on_share(path: &Path, dir: &Path) -> bool {
    match (share_parts(path), share_parts(dir)) {
        (Some(path), Some(dir)) => path.starts_with(&dir),
        _ => false,
    }
}

/// Resolve an admin-supplied path and refuse anything outside the allowed
/// folders. The error is the same for "not found" and "not allowed", so it does
/// not disclose whether a file exists (audit SEC-18).
fn allowed_tls_file(data_dir: &Path, raw: &str) -> Result<PathBuf, AppError> {
    let path = PathBuf::from(raw.trim());
    if !path.is_absolute() {
        return Err(AppError::BadRequest(
            "Choose the certificate file with its full path.".into(),
        ));
    }
    let dirs = tls_dirs(data_dir);
    let allowed: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|dir| std::fs::canonicalize(dir).ok())
        .collect();
    // Resolving a network or device path already makes Windows connect out or
    // open the device, so only a share that is itself an allowed folder is read.
    // The resolved folders count too: they are what an earlier check returned.
    if network_or_device(&path) && !dirs.iter().chain(&allowed).any(|dir| on_share(&path, dir)) {
        return Err(AppError::BadRequest(
            "Choose a certificate file on this computer, not on a network share or device.".into(),
        ));
    }
    let Ok(real) = std::fs::canonicalize(&path) else {
        return Err(AppError::BadRequest(
            "That certificate file cannot be read. Choose a file inside an allowed folder.".into(),
        ));
    };
    if allowed.iter().any(|dir| real.starts_with(dir)) {
        Ok(real)
    } else {
        Err(AppError::BadRequest(
            "That certificate file is outside the allowed folder. Move it into the data folder \
             or add its folder to TOWNCOMPUTE_TLS_DIRS."
                .into(),
        ))
    }
}

fn read_pair(cert_path: &str, key_path: &str) -> Result<(Vec<u8>, Vec<u8>), AppError> {
    let cert = std::fs::read(cert_path).map_err(|_| {
        AppError::BadRequest(format!(
            "The certificate file could not be opened: {cert_path}"
        ))
    })?;
    let key = std::fs::read(key_path).map_err(|_| {
        AppError::BadRequest(format!("The key file could not be opened: {key_path}"))
    })?;
    Ok((cert, key))
}

#[derive(Debug, Deserialize)]
pub struct CertCheckRequest {
    pub cert_path: String,
    pub key_path: String,
}

/// `POST /admin/setup/check-cert`: load a PEM pair and say who issued it, when
/// it expires and whether it covers the saved address.
pub async fn check_cert(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<CertCheckRequest>,
) -> Result<Json<CertInfo>, AppError> {
    require_admin(&state.pool, &staff(&session)).await?;
    let host = saved_host(&state).await;
    let cert_path = allowed_tls_file(&state.data_dir, &body.cert_path)?;
    let key_path = allowed_tls_file(&state.data_dir, &body.key_path)?;
    let cert_path = cert_path.to_string_lossy().to_string();
    let key_path = key_path.to_string_lossy().to_string();
    let (cert, key) = read_pair(&cert_path, &key_path)?;
    let mut info = check_cert_pair(&cert, &key, &host).map_err(AppError::BadRequest)?;
    info.cert_path = cert_path;
    info.key_path = key_path;
    Ok(Json(info))
}

async fn saved_host(state: &AppState) -> String {
    sqlx::query_scalar::<_, Option<String>>("SELECT public_host FROM org_settings WHERE id")
        .fetch_one(&state.pool)
        .await
        .ok()
        .flatten()
        .filter(|host| !host.trim().is_empty())
        .unwrap_or_else(|| {
            local_hostnames()
                .into_iter()
                .next()
                .unwrap_or_else(|| "localhost".to_string())
        })
}

/// Where the self-signed test certificate is written.
pub fn self_signed_paths(data_dir: &Path) -> (PathBuf, PathBuf) {
    let dir = data_dir.join("tls");
    (
        dir.join("self-signed-cert.pem"),
        dir.join("self-signed-key.pem"),
    )
}

/// Make a self-signed certificate for `host` (and localhost) under the data
/// folder. Browsers will warn about it; that is expected for a test.
pub fn generate_self_signed(host: &str, data_dir: &Path) -> Result<CertInfo, String> {
    use chrono::Datelike;
    use rcgen::{CertificateParams, DnType, KeyPair};

    let host = host.trim().to_lowercase();
    let mut names = vec![host.clone()];
    for extra in ["localhost", "127.0.0.1", "::1"] {
        if !names.iter().any(|name| name == extra) {
            names.push(extra.to_string());
        }
    }
    let mut params =
        CertificateParams::new(names).map_err(|_| "The address could not be used.".to_string())?;
    params
        .distinguished_name
        .push(DnType::CommonName, host.clone());
    // A fixed organization name marks this as our test certificate, so System
    // status can tell it apart from a real one.
    params
        .distinguished_name
        .push(DnType::OrganizationName, crate::health::TEST_CERT_ORG);
    // One year, not rcgen's default of the year 4096. Start a day back so a
    // clock a little behind does not see it as not yet valid.
    let ymd = |date: chrono::NaiveDate| {
        rcgen::date_time_ymd(date.year(), date.month() as u8, date.day() as u8)
    };
    let today = chrono::Utc::now().date_naive();
    params.not_before = ymd(today - chrono::Duration::days(1));
    params.not_after = ymd(today + chrono::Duration::days(365));
    let key_pair = KeyPair::generate().map_err(|_| "The key could not be made.".to_string())?;
    let certificate = params
        .self_signed(&key_pair)
        .map_err(|_| "The certificate could not be made.".to_string())?;
    let cert_pem = certificate.pem();
    let key_pem = key_pair.serialize_pem();

    let (cert_path, key_path) = self_signed_paths(data_dir);
    if let Some(parent) = cert_path.parent() {
        crate::create_private_dir(parent)
            .map_err(|_| "The data folder could not be created.".to_string())?;
    }
    std::fs::write(&cert_path, &cert_pem)
        .map_err(|_| "The certificate file could not be written.".to_string())?;
    crate::write_private_file(&key_path, key_pem.as_bytes())
        .map_err(|_| "The key file could not be written.".to_string())?;

    let mut info = check_cert_pair(cert_pem.as_bytes(), key_pem.as_bytes(), &host)?;
    info.cert_path = cert_path.to_string_lossy().to_string();
    info.key_path = key_path.to_string_lossy().to_string();
    Ok(info)
}

#[derive(Debug, Deserialize)]
pub struct TlsRequest {
    /// `cert`, `self_signed` or `none`.
    pub mode: String,
    #[serde(default)]
    pub cert_path: Option<String>,
    #[serde(default)]
    pub key_path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TlsResponse {
    pub tls_mode: String,
    pub tls_cert_path: Option<String>,
    pub tls_key_path: Option<String>,
    pub restart_required: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certificate: Option<CertInfo>,
}

/// `PUT /admin/setup/tls`: save the HTTPS choice. The service reads it on its
/// next start; nothing is reloaded in place.
pub async fn put_tls(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<TlsRequest>,
) -> Result<Json<TlsResponse>, AppError> {
    require_admin(&state.pool, &staff(&session)).await?;
    let host = saved_host(&state).await;

    let (mode, cert_path, key_path, certificate) = match body.mode.as_str() {
        "cert" => {
            let cert_path = body
                .cert_path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .ok_or_else(|| AppError::BadRequest("Choose the certificate file.".into()))?;
            let key_path = body
                .key_path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .ok_or_else(|| AppError::BadRequest("Choose the key file.".into()))?;
            let cert_path = allowed_tls_file(&state.data_dir, cert_path)?;
            let key_path = allowed_tls_file(&state.data_dir, key_path)?;
            let cert_path = cert_path.to_string_lossy().to_string();
            let key_path = key_path.to_string_lossy().to_string();
            let (cert, key) = read_pair(&cert_path, &key_path)?;
            let mut info = check_cert_pair(&cert, &key, &host).map_err(AppError::BadRequest)?;
            info.cert_path = cert_path.to_string();
            info.key_path = key_path.to_string();
            (
                "cert".to_string(),
                Some(cert_path.to_string()),
                Some(key_path.to_string()),
                Some(info),
            )
        }
        "self_signed" => {
            let info =
                generate_self_signed(&host, &state.data_dir).map_err(AppError::BadRequest)?;
            (
                "self_signed".to_string(),
                Some(info.cert_path.clone()),
                Some(info.key_path.clone()),
                Some(info),
            )
        }
        "none" => ("none".to_string(), None, None, None),
        _ => {
            return Err(AppError::BadRequest(
                "Choose a certificate, make a test certificate, or choose not now.".into(),
            ))
        }
    };

    sqlx::query(
        "UPDATE org_settings SET tls_mode = $1, tls_cert_path = $2, tls_key_path = $3, \
             updated_at = now() WHERE id",
    )
    .bind(&mode)
    .bind(&cert_path)
    .bind(&key_path)
    .execute(&state.pool)
    .await?;

    // Turning HTTPS away from automatic stops the certificate renewal task;
    // choosing automatic keeps it running.
    crate::acme::apply_saved_settings(&state).await;

    Ok(Json(TlsResponse {
        tls_mode: mode,
        tls_cert_path: cert_path,
        tls_key_path: key_path,
        restart_required: true,
        message: "Restart TownCompute to use the new settings.".to_string(),
        certificate,
    }))
}

#[derive(Debug, Deserialize)]
pub struct TestChatRequest {
    #[serde(default)]
    pub question: Option<String>,
}

/// `POST /admin/setup/test-chat`: one real question through the router, with
/// the receipt values the chat page shows.
pub async fn test_chat(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<TestChatRequest>,
) -> Result<Json<Value>, AppError> {
    require_admin(&state.pool, &staff(&session)).await?;

    let question = body
        .question
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or("Say hello and tell me in one sentence what you can help with.")
        .to_string();

    let account: Option<(Uuid,)> =
        sqlx::query_as("SELECT id FROM accounts WHERE person_id = $1 ORDER BY created_at LIMIT 1")
            .bind(session.id)
            .fetch_optional(&state.pool)
            .await?;
    let Some((account_id,)) = account else {
        return Err(AppError::BadRequest(
            "The test chat needs a staff account. Ask whoever installed TownCompute.".into(),
        ));
    };

    let model = crate::lucid_admin::member_model(&state.pool)
        .await
        .unwrap_or_else(|| state.default_model.clone());
    let local_only = crate::local_only::enabled(&state).await;
    let reservation =
        crate::chat_precheck(&state, session.id, "staff", account_id, &model, local_only)
            .await
            .map_err(|response| {
                let status = response.status();
                AppError::BadRequest(format!("The test question was refused ({status})."))
            })?;

    let request = json!({
        "model": model,
        "messages": [{ "role": "user", "content": question }],
        "stream": false,
    });
    let routed = match crate::router::chat(&state, request, local_only).await {
        Ok(routed) => routed,
        Err(crate::router::RouteFailure::NoProvider) => {
            reservation.release().await;
            return Err(AppError::BadRequest(
                "No AI model is set up yet. Choose one in step 4.".into(),
            ));
        }
        Err(crate::router::RouteFailure::Unreachable) => {
            reservation.release().await;
            return Err(AppError::PlainBadRequest(
                "The AI service on this computer is not answering. Open Your machines to check it."
                    .into(),
            ));
        }
        Err(crate::router::RouteFailure::UpstreamError { .. }) => {
            reservation.release().await;
            return Err(AppError::BadRequest(
                "The AI service answered with an error. Try again in a few minutes.".into(),
            ));
        }
    };

    let answer = serde_json::from_slice::<Value>(&routed.body)
        .ok()
        .and_then(|body| {
            body.get("choices")
                .and_then(Value::as_array)
                .and_then(|choices| choices.first())
                .and_then(|choice| choice.get("message"))
                .and_then(|message| message.get("content"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    if answer.trim().is_empty() {
        reservation.release().await;
        return Err(AppError::BadRequest(
            "The AI service answered without any text. Try again.".into(),
        ));
    }

    reservation.release().await;
    Ok(Json(json!({
        "answer": answer,
        "model": routed.model,
        "served_by": routed.served_by,
        "provider_kind": routed.provider_kind,
        "routed_via": routed.routed_via,
        "trust_label": routed.trust_label,
        "receipt_verified": routed.receipt_verified,
        "phase_receipt": routed.phase_receipt,
    })))
}

#[cfg(test)]
mod tls_path_tests {
    use super::allowed_tls_file;
    use std::path::{Path, PathBuf};

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "towncompute-wizard-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn a_certificate_inside_the_data_folder_is_allowed() {
        let data = temp_dir("inside");
        let file = data.join("cert.pem");
        std::fs::write(&file, "pem").expect("write");
        let resolved = allowed_tls_file(&data, file.to_str().expect("path")).expect("allowed");
        assert!(resolved.ends_with("cert.pem"));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_certificate_outside_the_allowed_folders_is_refused() {
        let data = temp_dir("data");
        let outside = temp_dir("outside");
        let file = outside.join("cert.pem");
        std::fs::write(&file, "pem").expect("write");
        assert!(allowed_tls_file(&data, file.to_str().expect("path")).is_err());
        let _ = std::fs::remove_dir_all(&data);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[cfg(windows)]
    #[test]
    fn network_and_device_paths_are_refused_unopened() {
        let data = temp_dir("network");
        for raw in [
            r"\\host.invalid\share\cert.pem",
            "//host.invalid/share/cert.pem",
            r"\\?\UNC\host.invalid\share\cert.pem",
            r"\\.\NUL",
        ] {
            let error = allowed_tls_file(&data, raw).expect_err(raw).to_string();
            assert!(error.contains("network share"), "{raw}: {error}");
        }
        // The long form of a path on this computer, as the check itself returns.
        let file = data.join("cert.pem");
        std::fs::write(&file, "pem").expect("write");
        let long = std::fs::canonicalize(&file).expect("real path");
        assert!(allowed_tls_file(&data, long.to_str().expect("path")).is_ok());
        let _ = std::fs::remove_dir_all(&data);
    }

    /// A share on this computer stands in for a network share: the path the
    /// check hands back is what the settings page sends when it saves.
    #[cfg(windows)]
    #[test]
    fn a_certificate_on_an_allowed_share_passes_the_check_and_the_save() {
        let data = temp_dir("share");
        std::fs::write(data.join("cert.pem"), "pem").expect("write");
        let local = data.to_str().expect("path");
        let share = PathBuf::from(format!(r"\\localhost\{}${}", &local[..1], &local[2..]));
        if std::fs::metadata(&share).is_err() {
            eprintln!("skipped: this account cannot open {}", share.display());
            return;
        }
        let file = share.join("cert.pem");
        let checked = allowed_tls_file(&share, file.to_str().expect("path")).expect("check");
        let saved = checked.to_str().expect("path");
        assert!(saved.starts_with(r"\\?\UNC\"), "{saved}");
        allowed_tls_file(&share, saved).expect("save what the check returned");
        // The same share written with other letter case.
        let shouted = saved.replace("localhost", "LOCALHOST");
        allowed_tls_file(&share, &shouted).expect("server name without case");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn both_spellings_of_a_share_are_one_folder() {
        let dir = Path::new(r"\\nas\certs");
        for path in [
            r"\\nas\certs\town.pem",
            r"\\?\UNC\nas\certs\town.pem",
            r"\\?\unc\NAS\Certs\town.pem",
            "//Nas/certs/town.pem",
        ] {
            assert!(super::on_share(Path::new(path), dir), "{path}");
            assert!(
                super::on_share(
                    dir.join("town.pem").as_path(),
                    Path::new(r"\\?\UNC\NAS\CERTS")
                ),
                "long form as the allowed folder"
            );
        }
        for path in [
            r"\\other\certs\town.pem",
            r"\\nas\certs2\town.pem",
            r"\\?\UNC\nas\private\town.pem",
            r"\\.\nas\certs",
            r"\\?\C:\nas\certs",
            r"C:\nas\certs\town.pem",
            "/nas/certs/town.pem",
        ] {
            assert!(!super::on_share(Path::new(path), dir), "{path}");
        }
    }

    #[test]
    fn a_relative_or_missing_path_is_refused() {
        let data = temp_dir("missing");
        assert!(allowed_tls_file(&data, "cert.pem").is_err(), "relative");
        let missing = Path::new(&data).join("gone.pem");
        assert!(
            allowed_tls_file(&data, missing.to_str().unwrap()).is_err(),
            "missing"
        );
        let _ = std::fs::remove_dir_all(&data);
    }
}
