//! Helpers follow the hub's version (v0.1.5).
//!
//! Two halves live here:
//!
//! * Hub routes. `GET /helper/target-version` says which version the hub runs
//!   and `POST /helper/report` lets a helper say which version it runs. Both
//!   answer only callers on a private, link-local, tailnet or loopback address.
//!   Neither carries a secret.
//! * `towncompute-service helper-agent`: a run-once command that the operating
//!   system's scheduler starts every 15 minutes on a helper. It asks the hub
//!   for its version and, when that is newer, downloads that exact release from
//!   GitHub, checks it and installs it. It never needs a database.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::Json;
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::{AppError, AppState};

/// The software version of this build.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The hub's HTTPS port (the helper derives the hub address from LUCID's).
pub const HUB_PORT: u16 = 8090;
const RELEASE_BASE: &str = "https://github.com/forkcommons/towncompute/releases/download";
const MAX_HELPER_ROWS: i64 = 500;

// ---------------------------------------------------------------------------
// Checks shared by both halves (pure; unit tested).
// ---------------------------------------------------------------------------

/// True for an address on this computer or a local network: loopback, private
/// (10/8, 172.16/12, 192.168/16), link-local, tailnet (100.64.0.0/10), and the
/// IPv6 forms (loopback, fc00::/7, fe80::/10). An IPv4 address written as
/// `::ffff:a.b.c.d` is tested as the IPv4 address it is.
pub fn is_local_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_local_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_local_v4(v4);
            }
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

fn is_local_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
}

/// A strict release version: `1.2.3` or `1.2.3-rc.1`.
pub fn valid_version(value: &str) -> bool {
    if value.is_empty() || value.len() > 40 {
        return false;
    }
    let (core, pre) = match value.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (value, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3
        || !parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    match pre {
        None => true,
        Some(pre) => !pre.is_empty() && pre.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'),
    }
}

/// A LUCID peer id: base58 characters only, at most 100 of them.
pub fn valid_peer_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() && !matches!(b, b'0' | b'O' | b'I' | b'l'))
}

pub fn valid_os(value: &str) -> bool {
    matches!(value, "windows" | "linux" | "macos")
}

// ---------------------------------------------------------------------------
// Hub routes.
// ---------------------------------------------------------------------------

/// Refuse a caller that is not on this computer or a local network. The client
/// address comes from `lockout::request_ip`, so a forwarded address counts only
/// from a configured trusted proxy.
fn require_local_caller(
    state: &AppState,
    peer: std::net::SocketAddr,
    headers: &HeaderMap,
) -> Result<String, AppError> {
    let key = crate::lockout::request_ip(headers, Some(peer.ip()), &state.trusted_proxies);
    match key.parse::<IpAddr>() {
        Ok(ip) if is_local_network(ip) => Ok(key),
        _ => Err(crate::lockout::local_refusal(&key)),
    }
}

/// `GET /helper/target-version`: the version helpers should run.
pub async fn target_version(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    require_local_caller(&state, peer, &headers)?;
    Ok(Json(json!({ "version": VERSION })))
}

#[derive(Debug, Deserialize)]
pub struct ReportBody {
    pub peer_id: String,
    pub version: String,
    pub os: String,
}

/// Check a report body before it touches the database.
pub fn validate_report(body: &ReportBody) -> Result<(), &'static str> {
    if !valid_peer_id(&body.peer_id) {
        return Err("peer_id is not valid");
    }
    if !valid_version(&body.version) {
        return Err("version is not valid");
    }
    if !valid_os(&body.os) {
        return Err("os is not valid");
    }
    Ok(())
}

/// `POST /helper/report`: remember the version a helper runs.
pub async fn report(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<ReportBody>,
) -> Result<Json<Value>, AppError> {
    let ip_key = require_local_caller(&state, peer, &headers)?;
    validate_report(&body).map_err(|message| AppError::BadRequest(message.into()))?;
    let now = Utc::now();
    let too_many = || AppError::Coded {
        status: axum::http::StatusCode::TOO_MANY_REQUESTS,
        code: "too_many_attempts",
        message: "Too many reports. Try again later.".into(),
    };
    if !crate::lockout::allow(&state.pool, "helper_report_ip", &ip_key, 60, 15, now).await? {
        return Err(too_many());
    }
    if !crate::lockout::allow(&state.pool, "helper_report_peer", &body.peer_id, 6, 15, now).await? {
        return Err(too_many());
    }
    // A bounded table: a stranger on the network cannot grow it for ever.
    let known: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM helper_versions WHERE peer_id = $1)")
            .bind(&body.peer_id)
            .fetch_one(&state.pool)
            .await?;
    if !known {
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM helper_versions")
            .fetch_one(&state.pool)
            .await?;
        if rows >= MAX_HELPER_ROWS {
            return Err(AppError::BadRequest("too many helpers reported".into()));
        }
    }
    sqlx::query(
        "INSERT INTO helper_versions (peer_id, version, os, last_seen) VALUES ($1, $2, $3, now()) \
         ON CONFLICT (peer_id) DO UPDATE \
         SET version = EXCLUDED.version, os = EXCLUDED.os, last_seen = now()",
    )
    .bind(&body.peer_id)
    .bind(&body.version)
    .bind(&body.os)
    .execute(&state.pool)
    .await?;
    Ok(Json(json!({ "ok": true })))
}

/// The reported version of each helper, by peer id. Empty when unreadable.
pub async fn load_versions(pool: &PgPool) -> HashMap<String, String> {
    sqlx::query_as::<_, (String, String)>("SELECT peer_id, version FROM helper_versions")
        .fetch_all(pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect()
}

// ---------------------------------------------------------------------------
// The helper agent (pure parts; unit tested).
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
    Macos,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Macos
        } else {
            Os::Linux
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Os::Windows => "windows",
            Os::Linux => "linux",
            Os::Macos => "macos",
        }
    }
}

/// Parse a `hub.env` file: `KEY=VALUE` lines, `#` comments, optional quotes.
pub fn parse_env(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            map.insert(key.trim().to_string(), value.to_string());
        }
    }
    map
}

/// The hub's base address: `TOWNCOMPUTE_HUB_URL` (always spoken to over
/// https), else `https://<first address in LUCIDD_BOOTSTRAP_PEERS>:8090`.
pub fn hub_url(env: &HashMap<String, String>) -> Option<String> {
    if let Some(saved) = env.get("TOWNCOMPUTE_HUB_URL") {
        let saved = saved.trim().trim_end_matches('/');
        let rest = saved
            .strip_prefix("https://")
            .or_else(|| saved.strip_prefix("http://"))
            .unwrap_or("");
        if !rest.is_empty()
            && !rest.contains(['/', ' ', '?', '#', '@'])
            && rest.bytes().all(|b| b.is_ascii_graphic())
        {
            return Some(format!("https://{rest}"));
        }
    }
    let peers = env.get("LUCIDD_BOOTSTRAP_PEERS")?;
    let first = peers.split(',').map(str::trim).find(|p| !p.is_empty())?;
    let mut parts = first.split('/').filter(|p| !p.is_empty());
    let kind = parts.next()?;
    let host = parts.next()?;
    match kind {
        "ip4" => host
            .parse::<Ipv4Addr>()
            .ok()
            .map(|ip| format!("https://{ip}:{HUB_PORT}")),
        "ip6" => host
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|ip| format!("https://[{ip}]:{HUB_PORT}")),
        _ => None,
    }
}

/// The release asset for this operating system and CPU, or nothing when the
/// release has none (a helper on another CPU is left alone).
pub fn asset_name(os: Os, arch: &str, version: &str) -> Option<String> {
    match (os, arch) {
        (Os::Windows, "x86_64") => Some(format!("TownCompute-Setup-{version}.exe")),
        (Os::Linux, "x86_64") => Some(format!("towncompute_{version}_amd64.deb")),
        (Os::Macos, "aarch64") => Some(format!("TownCompute-{version}-arm64.pkg")),
        _ => None,
    }
}

/// The SHA-256 listed for `file` in a SHA256SUMS file.
pub fn sums_hash(sums: &str, file: &str) -> Option<String> {
    for line in sums.lines() {
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let name = name.strip_prefix('*').unwrap_or(name);
        if name == file && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// The release download address: GitHub, or the one line of a root-owned
/// override file. The override must be https, or http to this computer (tests).
pub fn release_base(override_line: Option<&str>) -> Result<String, &'static str> {
    let Some(line) = override_line else {
        return Ok(RELEASE_BASE.to_string());
    };
    let value = line
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('/');
    if value.bytes().any(|b| !b.is_ascii_graphic()) {
        return Err("update source is not valid");
    }
    let local_http = ["http://localhost", "http://127.0.0.1"]
        .iter()
        .any(|prefix| {
            value.strip_prefix(prefix).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(':') || rest.starts_with('/')
            })
        });
    if (value.starts_with("https://") && value.len() > "https://".len()) || local_http {
        Ok(value.to_string())
    } else {
        Err("update source must be https")
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The `schtasks /Create` arguments that start the Windows installer outside
/// the agent (a one-time SYSTEM task, as the hub's own update does). The mode
/// is named, so a helper stays a helper.
pub fn installer_task_args(path: &Path, time: &str, log_path: &Path) -> Vec<String> {
    vec![
        "/Create".into(),
        "/TN".into(),
        "TownComputeHelperUpdate".into(),
        "/TR".into(),
        format!(
            "\"{}\" {} /MODE=helper /LOG=\"{}\"",
            path.display(),
            crate::updates::SILENT_ARGS,
            log_path.display()
        ),
        "/SC".into(),
        "ONCE".into(),
        "/ST".into(),
        time.into(),
        "/RL".into(),
        "HIGHEST".into(),
        "/RU".into(),
        "SYSTEM".into(),
        "/F".into(),
    ]
}

// ---------------------------------------------------------------------------
// The helper agent (does I/O).
// ---------------------------------------------------------------------------

/// Where this operating system keeps the helper's files.
pub struct Paths {
    pub hub_env: PathBuf,
    pub update_source: PathBuf,
    pub log: PathBuf,
    pub work: PathBuf,
}

pub fn paths_for(os: Os, program_data: Option<&str>) -> Paths {
    match os {
        Os::Linux => Paths {
            hub_env: "/etc/towncompute/hub.env".into(),
            update_source: "/etc/towncompute/update-source".into(),
            log: "/var/log/towncompute-update.log".into(),
            work: "/var/lib/towncompute-helper-agent".into(),
        },
        Os::Macos => Paths {
            hub_env: "/usr/local/etc/towncompute/hub.env".into(),
            update_source: "/usr/local/etc/towncompute/update-source".into(),
            log: "/Library/Logs/TownCompute/update.log".into(),
            work: "/var/db/towncompute-helper-agent".into(),
        },
        Os::Windows => {
            let root = PathBuf::from(program_data.unwrap_or("C:\\ProgramData")).join("TownCompute");
            Paths {
                hub_env: root.join("config").join("hub.env"),
                update_source: root.join("config").join("update-source"),
                log: root.join("logs").join("helper-agent.log"),
                work: root.join("helper-agent"),
            }
        }
    }
}

fn log_line(path: &Path, text: &str) {
    use std::io::Write;
    let line = format!(
        "{} helper-agent: {}\n",
        Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
        text.replace(['\n', '\r'], " ")
    );
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

/// A root-only work folder, emptied when dropped.
struct WorkDir(PathBuf);

impl WorkDir {
    fn create(os: Os, path: &Path) -> Result<WorkDir, String> {
        // Start clean: a failed run may have left files behind.
        if std::fs::symlink_metadata(path).is_ok() {
            let _ = std::fs::remove_dir_all(path);
        }
        std::fs::create_dir_all(path).map_err(|e| format!("work folder: {e}"))?;
        let dir = WorkDir(path.to_path_buf());
        if os == Os::Windows {
            // Only SYSTEM and Administrators (by well-known SID).
            let out = quiet(std::process::Command::new("icacls"))
                .arg(path)
                .args([
                    "/inheritance:r",
                    "/grant:r",
                    "*S-1-5-18:(OI)(CI)F",
                    "*S-1-5-32-544:(OI)(CI)F",
                ])
                .output()
                .map_err(|e| format!("work folder permissions: {e}"))?;
            if !out.status.success() {
                return Err("work folder permissions could not be set".into());
            }
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| format!("work folder permissions: {e}"))?;
                let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
                if !meta.is_dir() || meta.uid() != 0 {
                    return Err("work folder is not owned by root".into());
                }
            }
        }
        Ok(dir)
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Never open a console window for a helper command on Windows.
fn quiet(mut command: std::process::Command) -> std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    {
        let _ = &mut command;
    }
    command
}

/// The root-owned update-source line, if the file exists and is safe.
fn read_update_source(os: Os, path: &Path) -> Result<Option<String>, String> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Err("update source file is not a plain file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err("update source file is not root-owned and private".into());
        }
    }
    if os == Os::Windows {
        // Owner SYSTEM or Administrators, and nobody else may write it.
        let script = format!(
            "$p='{}'; $a=Get-Acl -LiteralPath $p; \
             if ($a.Owner -notin 'NT AUTHORITY\\SYSTEM','BUILTIN\\Administrators') {{ 'BAD'; exit 0 }}; \
             foreach ($r in $a.Access) {{ if ($r.AccessControlType -eq 'Allow' -and \
             ($r.FileSystemRights -band 0x40116) -and \
             $r.IdentityReference.Value -notin 'NT AUTHORITY\\SYSTEM','BUILTIN\\Administrators','NT SERVICE\\TrustedInstaller') {{ 'BAD'; exit 0 }} }}; 'OK'",
            path.display()
        );
        let out = powershell(&script)?;
        if out.trim() != "OK" {
            return Err("update source file is not owned by SYSTEM or Administrators".into());
        }
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("update source: {e}"))?;
    Ok(Some(text))
}

fn powershell(script: &str) -> Result<String, String> {
    let out = quiet(std::process::Command::new("powershell.exe"))
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .output()
        .map_err(|e| format!("powershell: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn http_client(accept_any_certificate: bool, https_only: bool) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(if accept_any_certificate {
            15
        } else {
            900
        }))
        .connect_timeout(Duration::from_secs(15))
        .https_only(https_only);
    if accept_any_certificate {
        // The hub's certificate is made for its DNS name, and a helper reaches
        // the hub by IP address, so the name cannot match. This client is used
        // ONLY for the version number and the version report on the local
        // network. The version is not trusted for integrity: whatever it says,
        // the package is downloaded from GitHub over a fully checked https
        // connection and verified against the published SHA256SUMS and (on
        // Windows and macOS) the publisher's signature. A forged version can at
        // worst make a helper look for a release that does not exist, or for a
        // newer genuine release.
        builder = builder
            .danger_accept_invalid_certs(true)
            .redirect(reqwest::redirect::Policy::none());
    }
    builder.build().map_err(|e| format!("http client: {e}"))
}

/// This computer's LUCID peer id, from the local control API; None if LUCID is
/// not answering.
async fn local_peer_id(env: &HashMap<String, String>) -> Option<String> {
    let port = env
        .get("LUCIDD_PORT")
        .map(String::as_str)
        .unwrap_or("11435");
    let token_file = env.get("TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE")?;
    let token = std::fs::read_to_string(token_file).ok()?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    let value: Value = client
        .get(format!("http://127.0.0.1:{port}/api/lucid/cluster"))
        .bearer_auth(token.trim())
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let id = value
        .get("local_node")?
        .get("peer_id")?
        .as_str()?
        .to_string();
    valid_peer_id(&id).then_some(id)
}

async fn get_limited(client: &reqwest::Client, url: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("download {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "download {url}: HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("download: {e}"))?
    {
        if body.len() + chunk.len() > limit {
            return Err("download is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Download `url` into `dest`, returning the SHA-256 of what was written.
async fn download_to(client: &reqwest::Client, url: &str, dest: &Path) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    const MAX_BYTES: u64 = 3 * 1024 * 1024 * 1024;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("download {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "download {url}: HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("create file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("download: {e}"))?
    {
        total += chunk.len() as u64;
        if total > MAX_BYTES {
            return Err("download is too large".into());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("write file: {e}"))?;
    }
    file.flush().await.map_err(|e| format!("write file: {e}"))?;
    Ok(hex(&hasher.finalize()))
}

/// Run once. Returns the process exit code (0 unless an install failed).
pub async fn run() -> i32 {
    let os = Os::current();
    let paths = paths_for(os, std::env::var("ProgramData").ok().as_deref());
    // Read hub.env first; a hub or a computer with no TownCompute config
    // exits quietly (no log line), so a misplaced timer is harmless.
    let Ok(text) = std::fs::read_to_string(&paths.hub_env) else {
        return 0;
    };
    let env = parse_env(&text);
    if env.get("TOWNCOMPUTE_MODE").map(|m| m.trim()) != Some("helper") {
        return 0;
    }
    match run_inner(os, &paths, &env).await {
        Ok(summary) => {
            log_line(&paths.log, &summary);
            0
        }
        Err(error) => {
            log_line(&paths.log, &format!("failed: {error}"));
            1
        }
    }
}

async fn hub_target_version(client: &reqwest::Client, hub: &str) -> Result<String, String> {
    let body = get_limited(client, &format!("{hub}/helper/target-version"), 4096)
        .await
        .map_err(|e| format!("hub version: {e}"))?;
    let parsed: Value = serde_json::from_slice(&body).map_err(|_| "hub version: not JSON")?;
    parsed
        .get("version")
        .and_then(Value::as_str)
        .filter(|v| valid_version(v))
        .map(str::to_string)
        .ok_or_else(|| "hub version: not a valid version".to_string())
}

async fn run_inner(os: Os, paths: &Paths, env: &HashMap<String, String>) -> Result<String, String> {
    let Some(hub) = hub_url(env) else {
        return Ok("no hub address saved (join a hub first)".into());
    };
    let hub_client = http_client(true, true)?;

    // Tell the hub which version this helper runs. Never fatal.
    let mut note = String::new();
    match local_peer_id(env).await {
        Some(peer_id) => {
            let result = hub_client
                .post(format!("{hub}/helper/report"))
                .json(&json!({ "peer_id": peer_id, "version": VERSION, "os": os.name() }))
                .send()
                .await;
            match result {
                Ok(r) if r.status().is_success() => {}
                Ok(r) => note = format!(" (report refused: HTTP {})", r.status().as_u16()),
                Err(e) => note = format!(" (report failed: {e})"),
            }
        }
        None => note = " (no LUCID peer id, report skipped)".into(),
    }

    // A hub that is off or unreachable is not a failure of this job: log it
    // and try again at the next run.
    let target = match hub_target_version(&hub_client, &hub).await {
        Ok(target) => target,
        Err(error) => return Ok(format!("hub not usable: {error}{note}")),
    };
    if !crate::updates::is_newer(&target, VERSION) {
        return Ok(format!("version {VERSION} hub {target}: up to date{note}"));
    }
    let Some(asset) = asset_name(os, std::env::consts::ARCH, &target) else {
        return Ok(format!(
            "version {VERSION} hub {target}: no package for {} {}{note}",
            os.name(),
            std::env::consts::ARCH
        ));
    };

    // Where to download from: GitHub unless a root-owned file says otherwise.
    let source = match read_update_source(os, &paths.update_source) {
        Ok(source) => source,
        Err(error) => return Ok(format!("update not started: {error}{note}")),
    };
    let base = match release_base(source.as_deref()) {
        Ok(base) => base,
        Err(error) => return Ok(format!("update not started: {error}{note}")),
    };
    let github = http_client(false, base.starts_with("https://"))?;

    let work = WorkDir::create(os, &paths.work)?;
    let sums_bytes = get_limited(
        &github,
        &format!("{base}/v{target}/SHA256SUMS.txt"),
        1 << 20,
    )
    .await?;
    let sums = String::from_utf8_lossy(&sums_bytes).to_string();
    let expected =
        sums_hash(&sums, &asset).ok_or_else(|| format!("{asset} is not in SHA256SUMS"))?;
    let file = work.0.join(&asset);
    let actual = download_to(&github, &format!("{base}/v{target}/{asset}"), &file).await?;
    if actual != expected {
        return Err(format!("{asset} does not match the published checksum"));
    }

    match os {
        Os::Linux | Os::Macos => {
            let script = if os == Os::Linux {
                "/opt/towncompute/bin/towncompute-apply-update"
            } else {
                "/usr/local/towncompute/bin/towncompute-apply-update"
            };
            let status = tokio::process::Command::new(script)
                .arg("--local")
                .arg(&file)
                .arg(&target)
                .status()
                .await
                .map_err(|e| format!("install: {e}"))?;
            if !status.success() {
                return Err(format!(
                    "install of {target} was refused or failed (see the update log)"
                ));
            }
            Ok(format!("updated {VERSION} to {target}{note}"))
        }
        Os::Windows => {
            check_authenticode(&file).map_err(|problem| problem.to_string())?;
            check_installer_version(&file, &target).map_err(|problem| problem.to_string())?;
            start_windows_installer(&file, &target, &paths.work)?;
            // The installer is now running from the work folder; leave the
            // files in place for it. The next run starts clean.
            std::mem::forget(work);
            Ok(format!("installer for {target} started{note}"))
        }
    }
}

// A release build never skips the signature check or a scheduled task.
// test-installers turns test-no-tasks on.
#[cfg(all(feature = "test-no-tasks", not(debug_assertions)))]
compile_error!("test-installers and test-no-tasks are for tests only");

/// Why an installer may not run.
#[derive(Debug, PartialEq)]
pub(crate) enum SignatureProblem {
    /// Windows could not look at the signature.
    NotChecked(String),
    /// The signature is missing, broken, or not ours.
    Refused(String),
}

impl std::fmt::Display for SignatureProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::NotChecked(said) | Self::Refused(said)) = self;
        write!(f, "installer signature check failed: {said}")
    }
}

const PUBLISHER_FUNCTION: &str = "function Test-Publisher($Certificate) { \
     return $Certificate.GetNameInfo(\
         [Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false) -ceq 'Scott Converse' }";

/// How long Windows may take over one signature.
const SIGNATURE_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Runs a program and waits at most `limit` for it.
fn run_limited(
    mut command: std::process::Command,
    limit: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    use std::io::Read;
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    // Read while it runs: a full pipe would stop the program.
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut said = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut said);
            }
            said
        })
    };
    let stdout = drain(child.stdout.take().map(|p| Box::new(p) as _));
    let stderr = drain(child.stderr.take().map(|p| Box::new(p) as _));
    let until = std::time::Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if std::time::Instant::now() >= until {
            // Only the program started here.
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "no answer in time",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    Ok(std::process::Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

/// Reads the version inside a signed installer; see the script.
const VERSION_SCRIPT: &str = include_str!("../../deploy/windows/scripts/installer-version.ps1");

/// The signed file must be the version it is offered as: the signature alone
/// would also pass an older installer under a newer name.
pub(crate) fn check_installer_version(file: &Path, expected: &str) -> Result<(), SignatureProblem> {
    if cfg!(feature = "test-installers") {
        return Ok(());
    }
    let utf16: Vec<u8> = VERSION_SCRIPT
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut command = quiet(std::process::Command::new("powershell.exe"));
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &base64::Engine::encode(&base64::engine::general_purpose::STANDARD, utf16),
        ])
        .env("TOWNCOMPUTE_SIGNED_FILE", file)
        .env_remove("PSModulePath");
    let out = run_limited(command, SIGNATURE_LIMIT)
        .map_err(|e| SignatureProblem::NotChecked(format!("powershell: {e}")))?;
    version_verdict(
        String::from_utf8_lossy(&out.stdout).trim(),
        String::from_utf8_lossy(&out.stderr).trim(),
        expected,
    )
}

fn version_verdict(said: &str, errors: &str, expected: &str) -> Result<(), SignatureProblem> {
    let number = |text: &str| text.trim().trim_start_matches('v').to_string();
    match said.strip_prefix("VERSION ") {
        Some(found) if number(found) == number(expected) => Ok(()),
        Some(found) => Err(SignatureProblem::Refused(format!(
            "it is version {found}, offered as {expected}"
        ))),
        None if said.starts_with("BAD ") => Err(SignatureProblem::Refused(said.to_string())),
        None => Err(SignatureProblem::NotChecked(
            format!("{said} {errors}").trim().to_string(),
        )),
    }
}

/// The installer must be signed by us, with a timestamp. The helper's update
/// and the hub's update both use this one check.
pub(crate) fn check_authenticode(file: &Path) -> Result<(), SignatureProblem> {
    // Tests of everything around the check use files that are no programs.
    if cfg!(feature = "test-installers") {
        return Ok(());
    }
    // The path goes in a variable, so no character in it is read as script.
    let script = format!(
        "$ErrorActionPreference = 'Stop'; {PUBLISHER_FUNCTION}; \
         $s=Get-AuthenticodeSignature -LiteralPath $env:TOWNCOMPUTE_SIGNED_FILE; \
         if ($s.Status -ne 'Valid') {{ 'BAD status ' + $s.Status; exit 0 }}; \
         if (-not $s.SignerCertificate -or -not (Test-Publisher $s.SignerCertificate)) {{ 'BAD signer'; exit 0 }}; \
         if (-not $s.TimeStamperCertificate) {{ 'BAD timestamp'; exit 0 }}; 'OK'"
    );
    let mut command = quiet(std::process::Command::new("powershell.exe"));
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .env("TOWNCOMPUTE_SIGNED_FILE", file)
        // A PowerShell 7 module path would hide the signature command.
        .env_remove("PSModulePath");
    let out = run_limited(command, SIGNATURE_LIMIT)
        .map_err(|e| SignatureProblem::NotChecked(format!("powershell: {e}")))?;
    signature_verdict(
        String::from_utf8_lossy(&out.stdout).trim(),
        String::from_utf8_lossy(&out.stderr).trim(),
    )
}

/// What the check script's answer means. Only `OK` lets a file run.
fn signature_verdict(said: &str, errors: &str) -> Result<(), SignatureProblem> {
    match said {
        "OK" => Ok(()),
        // Windows could not work it out, for one without the network.
        "BAD status UnknownError" => Err(SignatureProblem::NotChecked(said.to_string())),
        said if said.starts_with("BAD ") => Err(SignatureProblem::Refused(said.to_string())),
        _ => Err(SignatureProblem::NotChecked(errors.to_string())),
    }
}

/// Start the silent installer as a one-time SYSTEM task, so it keeps running
/// when the installer stops this program and replaces its files.
fn start_windows_installer(file: &Path, version: &str, work: &Path) -> Result<(), String> {
    let time = (chrono::Local::now() + chrono::Duration::minutes(5))
        .format("%H:%M")
        .to_string();
    let log = work.join(format!("install-{version}.log"));
    let create = installer_task_args(file, &time, &log);
    let out = crate::updates::schtasks(&create).map_err(|e| {
        // No answer in time: a task with a timer may have been made.
        if e.kind() == std::io::ErrorKind::TimedOut {
            let _ = crate::updates::schtasks(&["/Delete", "/TN", "TownComputeHelperUpdate", "/F"]);
        }
        format!("schtasks: {e}")
    })?;
    if !out.status.success() {
        return Err("Windows could not schedule the installer".into());
    }
    match crate::updates::schtasks(&["/Run", "/TN", "TownComputeHelperUpdate"]) {
        Ok(out) if out.status.success() => {}
        Ok(_) => return Err("Windows could not start the installer".into()),
        // No answer in time says nothing either way: ask for the state.
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
        Err(e) => return Err(format!("schtasks: {e}")),
    }
    // Wait until Task Scheduler shows it running; deleting the one-time task
    // too soon would stop the installer before it starts.
    let _ = crate::updates::wait_for_task_start("TownComputeHelperUpdate");
    let _ = crate::updates::schtasks(&["/Delete", "/TN", "TownComputeHelperUpdate", "/F"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Certificates made in memory: nothing is added to a certificate store.
    #[cfg(windows)]
    #[test]
    fn the_publisher_is_the_whole_name() {
        let script = format!(
            "$ErrorActionPreference = 'Stop'; {PUBLISHER_FUNCTION} \
             foreach ($name in 'CN=Scott Converse, O=Scott Converse', 'CN=Scott Converse Something', \
                 'CN=Not Scott Converse', 'CN=Someone, O=CN=Scott Converse') {{ \
               $key = [Security.Cryptography.RSA]::Create(2048); \
               $request = New-Object Security.Cryptography.X509Certificates.CertificateRequest($name, $key, \
                   [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1); \
               $cert = $request.CreateSelfSigned([DateTimeOffset]::Now.AddDays(-1), [DateTimeOffset]::Now.AddDays(1)); \
               [string](Test-Publisher $cert) }}"
        );
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env_remove("PSModulePath")
            .output()
            .expect("powershell");
        let said = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            said.split_whitespace().collect::<Vec<_>>(),
            ["True", "False", "False", "False"],
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// `UnknownError` is what Windows says when it could not work a signature
    /// out, for one without the network: that is not another publisher.
    #[test]
    fn only_a_clear_answer_names_the_publisher() {
        assert_eq!(signature_verdict("OK", ""), Ok(()));
        for said in ["BAD status UnknownError", "", "OK but", "ok"] {
            let answer = signature_verdict(said, "");
            assert!(
                matches!(answer, Err(SignatureProblem::NotChecked(_))),
                "{said:?} {answer:?}"
            );
        }
        for said in [
            "BAD status NotSigned",
            "BAD status HashMismatch",
            "BAD status NotTrusted",
            "BAD signer",
            "BAD timestamp",
        ] {
            let answer = signature_verdict(said, "");
            assert!(
                matches!(answer, Err(SignatureProblem::Refused(_))),
                "{said:?} {answer:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_signature_check_that_hangs_ends() {
        let mut hangs = std::process::Command::new("powershell.exe");
        hangs.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep 20",
        ]);
        let started = std::time::Instant::now();
        let answer = run_limited(hangs, std::time::Duration::from_secs(2));
        assert!(answer.is_err(), "{answer:?}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    /// A plain `--ignored` run has no installer: it says so and passes.
    #[cfg(all(windows, not(feature = "test-installers")))]
    fn released_installer() -> Option<PathBuf> {
        let path = std::env::var_os("TC_RELEASED_INSTALLER").map(PathBuf::from);
        if path.is_none() {
            use std::io::Write;
            // Not eprintln!: the test runner would hide it.
            let _ = writeln!(
                std::io::stderr(),
                "SKIPPED: TC_RELEASED_INSTALLER is not set"
            );
        }
        path
    }

    /// Against a real released installer (TC_RELEASED_INSTALLER), on Windows.
    /// The file is only read, never run.
    #[cfg(all(windows, not(feature = "test-installers")))]
    #[test]
    #[ignore = "requires a released installer at TC_RELEASED_INSTALLER"]
    fn a_released_installer_is_only_its_own_version() {
        let Some(released) = released_installer() else {
            return;
        };
        assert_eq!(check_installer_version(&released, "v0.1.15"), Ok(()));
        assert!(matches!(
            check_installer_version(&released, "v0.2.0"),
            Err(SignatureProblem::Refused(_))
        ));
    }

    #[test]
    fn only_the_offered_version_passes() {
        assert_eq!(version_verdict("VERSION 0.2.0", "", "v0.2.0"), Ok(()));
        for said in ["VERSION 0.1.15", "BAD no TownCompute payload"] {
            assert!(matches!(
                version_verdict(said, "", "v0.2.0"),
                Err(SignatureProblem::Refused(_))
            ));
        }
        assert!(matches!(
            version_verdict("", "no powershell", "v0.2.0"),
            Err(SignatureProblem::NotChecked(_))
        ));
        assert!(matches!(
            version_verdict("UNCHECKED the disk is full", "", "v0.2.0"),
            Err(SignatureProblem::NotChecked(_))
        ));
    }

    #[cfg(all(windows, not(feature = "test-installers")))]
    #[test]
    #[ignore = "requires a released installer at TC_RELEASED_INSTALLER"]
    fn only_our_signed_installer_passes() {
        let Some(released) = released_installer() else {
            return;
        };
        assert_eq!(check_authenticode(&released), Ok(()));

        let dir = std::env::temp_dir().join(format!("tc signed '{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // A path with spaces and a quote, and the name a download has first.
        let copy = dir.join("Town Compute Setup.exe.part");
        std::fs::copy(&released, &copy).unwrap();
        assert_eq!(check_authenticode(&copy), Ok(()));

        let mut bytes = std::fs::read(&copy).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        std::fs::write(&copy, &bytes).unwrap();
        let changed = check_authenticode(&copy);
        assert!(
            matches!(changed, Err(SignatureProblem::Refused(_))),
            "{changed:?}"
        );

        // This test program itself is a program without a signature.
        let unsigned = dir.join("unsigned.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &unsigned).unwrap();
        let answer = check_authenticode(&unsigned);
        assert!(
            matches!(answer, Err(SignatureProblem::Refused(_))),
            "{answer:?}"
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn version_regex_is_strict() {
        for good in ["0.1.5", "10.20.30", "0.1.5-rc.1", "1.2.3-beta"] {
            assert!(valid_version(good), "{good}");
        }
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.x",
            "1.2.3-",
            "1.2.3-a_b",
            "1.2.3 ",
            "1..3",
            "1.2.3-a/b",
            "../1.2.3",
        ] {
            assert!(!valid_version(bad), "{bad}");
        }
    }

    #[test]
    fn newer_means_newer_only() {
        assert!(crate::updates::is_newer("0.1.5", "0.1.4"));
        assert!(!crate::updates::is_newer("0.1.4", "0.1.4"));
        assert!(!crate::updates::is_newer("0.1.3", "0.1.4"));
        assert!(crate::updates::is_newer("0.2.0", "0.1.9"));
        // pre-releases: older than their release, ordered among themselves
        assert!(crate::updates::is_newer("0.1.5-rc2", "0.1.5-rc1"));
        assert!(!crate::updates::is_newer("0.1.5-rc1", "0.1.5-rc2"));
        assert!(crate::updates::is_newer("0.1.5", "0.1.5-rc2"));
        assert!(!crate::updates::is_newer("0.1.5-rc2", "0.1.5"));
        assert!(crate::updates::is_newer("0.1.5-rc1", "0.1.4"));
        assert!(crate::updates::is_newer("0.1.5-rc10", "0.1.5-rc9"));
        assert!(!crate::updates::is_newer("0.1.5-rc1", "0.1.5-rc1"));
        assert!(crate::updates::is_newer("v0.1.5", "0.1.5-rc1"));
    }

    #[test]
    fn report_validation() {
        let body = |peer: &str, version: &str, os: &str| ReportBody {
            peer_id: peer.into(),
            version: version.into(),
            os: os.into(),
        };
        let id = "12D3KooWAbCdEfGhJkLmNpQrStUvWxYz123456789abcdefghijk";
        assert!(validate_report(&body(id, "0.1.5", "linux")).is_ok());
        assert!(validate_report(&body("", "0.1.5", "linux")).is_err());
        assert!(validate_report(&body("abc0", "0.1.5", "linux")).is_err());
        assert!(validate_report(&body("abc/def", "0.1.5", "linux")).is_err());
        assert!(validate_report(&body(&"a".repeat(101), "0.1.5", "linux")).is_err());
        assert!(validate_report(&body(&"a".repeat(100), "0.1.5", "linux")).is_ok());
        assert!(validate_report(&body("abc", "1.2", "linux")).is_err());
        assert!(validate_report(&body("abc", "0.1.5", "freebsd")).is_err());
    }

    #[test]
    fn local_network_addresses() {
        for yes in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.9",
            "172.31.255.1",
            "192.168.1.5",
            "169.254.1.1",
            "100.64.0.1",
            "100.127.255.254",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.1.5",
            "::ffff:100.100.1.1",
        ] {
            assert!(is_local_network(yes.parse().unwrap()), "{yes}");
        }
        for no in [
            "8.8.8.8",
            "172.32.0.1",
            "100.128.0.1",
            "100.63.255.255",
            "203.0.113.4",
            "2001:db8::1",
            "::ffff:8.8.8.8",
            "::",
        ] {
            assert!(!is_local_network(no.parse().unwrap()), "{no}");
        }
    }

    #[test]
    fn hub_env_parsing() {
        let text = "\u{feff}# comment\r\nTOWNCOMPUTE_MODE=helper\r\nLUCIDD_PORT=\"11435\"\n\nKEY='v'\nnoequals\n";
        let map = parse_env(text);
        assert_eq!(map["TOWNCOMPUTE_MODE"], "helper");
        assert_eq!(map["LUCIDD_PORT"], "11435");
        assert_eq!(map["KEY"], "v");
        assert!(!map.contains_key("noequals"));
    }

    #[test]
    fn hub_url_derivation() {
        let peers = "/ip4/192.168.1.20/tcp/11436/p2p/12D3KooWabc,/ip4/10.0.0.2/tcp/11436/p2p/x";
        assert_eq!(
            hub_url(&env(&[("LUCIDD_BOOTSTRAP_PEERS", peers)])).as_deref(),
            Some("https://192.168.1.20:8090")
        );
        // A saved hub address wins, and is always https.
        assert_eq!(
            hub_url(&env(&[
                ("TOWNCOMPUTE_HUB_URL", "http://hub.example:8090/"),
                ("LUCIDD_BOOTSTRAP_PEERS", peers)
            ]))
            .as_deref(),
            Some("https://hub.example:8090")
        );
        // A bad saved value falls back to the peer address.
        assert_eq!(
            hub_url(&env(&[
                ("TOWNCOMPUTE_HUB_URL", "https://a/b c"),
                ("LUCIDD_BOOTSTRAP_PEERS", peers)
            ]))
            .as_deref(),
            Some("https://192.168.1.20:8090")
        );
        assert_eq!(
            hub_url(&env(&[(
                "LUCIDD_BOOTSTRAP_PEERS",
                "/ip6/fd00::5/tcp/1/p2p/x"
            )]))
            .as_deref(),
            Some("https://[fd00::5]:8090")
        );
        assert_eq!(
            hub_url(&env(&[("LUCIDD_BOOTSTRAP_PEERS", "/dns4/evil.test/tcp/1")])),
            None
        );
        assert_eq!(hub_url(&env(&[("LUCIDD_BOOTSTRAP_PEERS", "")])), None);
        assert_eq!(hub_url(&env(&[])), None);
    }

    #[test]
    fn asset_choice() {
        assert_eq!(
            asset_name(Os::Windows, "x86_64", "0.1.5").as_deref(),
            Some("TownCompute-Setup-0.1.5.exe")
        );
        assert_eq!(
            asset_name(Os::Linux, "x86_64", "0.1.5").as_deref(),
            Some("towncompute_0.1.5_amd64.deb")
        );
        assert_eq!(
            asset_name(Os::Macos, "aarch64", "0.1.5").as_deref(),
            Some("TownCompute-0.1.5-arm64.pkg")
        );
        assert_eq!(asset_name(Os::Linux, "aarch64", "0.1.5"), None);
        assert_eq!(asset_name(Os::Macos, "x86_64", "0.1.5"), None);
        assert_eq!(asset_name(Os::Windows, "aarch64", "0.1.5"), None);
    }

    #[test]
    fn sums_parsing() {
        let hash = "a".repeat(64);
        let upper = "B".repeat(64);
        let sums = format!(
            "{hash}  towncompute_0.1.5_amd64.deb\n{upper} *TownCompute-Setup-0.1.5.exe\nshort  x.pkg\n"
        );
        assert_eq!(sums_hash(&sums, "towncompute_0.1.5_amd64.deb"), Some(hash));
        assert_eq!(
            sums_hash(&sums, "TownCompute-Setup-0.1.5.exe"),
            Some("b".repeat(64))
        );
        assert_eq!(sums_hash(&sums, "x.pkg"), None);
        assert_eq!(sums_hash(&sums, "missing"), None);
    }

    #[test]
    fn release_base_rules() {
        assert_eq!(release_base(None).unwrap(), RELEASE_BASE);
        assert_eq!(
            release_base(Some("https://mirror.test/dl/\n")).unwrap(),
            "https://mirror.test/dl"
        );
        assert_eq!(
            release_base(Some("http://127.0.0.1:8000/x")).unwrap(),
            "http://127.0.0.1:8000/x"
        );
        assert_eq!(
            release_base(Some("http://localhost")).unwrap(),
            "http://localhost"
        );
        assert!(release_base(Some("http://mirror.test/dl")).is_err());
        assert!(release_base(Some("http://localhost.evil.test/")).is_err());
        assert!(release_base(Some("http://127.0.0.1.evil.test/")).is_err());
        assert!(release_base(Some("ftp://x")).is_err());
        assert!(release_base(Some("")).is_err());
        assert!(release_base(Some("https://")).is_err());
    }

    #[test]
    fn per_os_paths() {
        assert_eq!(
            paths_for(Os::Linux, None).hub_env,
            PathBuf::from("/etc/towncompute/hub.env")
        );
        assert_eq!(
            paths_for(Os::Macos, None).hub_env,
            PathBuf::from("/usr/local/etc/towncompute/hub.env")
        );
        let win = paths_for(Os::Windows, Some("D:\\PD"));
        assert_eq!(
            win.hub_env,
            PathBuf::from("D:\\PD")
                .join("TownCompute")
                .join("config")
                .join("hub.env")
        );
    }

    #[test]
    fn windows_installer_keeps_the_helper_mode() {
        let args = installer_task_args(
            Path::new("C:\\w\\TownCompute-Setup-0.1.5.exe"),
            "14:05",
            Path::new("C:\\w\\i.log"),
        );
        let tr = &args[args.iter().position(|a| a == "/TR").unwrap() + 1];
        assert!(
            tr.contains("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /MODE=helper"),
            "{tr}"
        );
        assert!(args.windows(2).any(|w| w == ["/RU", "SYSTEM"]));
    }
}
