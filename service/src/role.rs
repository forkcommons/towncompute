//! First-run role choice: make this computer a helper for an existing hub.
//!
//! A fresh hub has no staff yet and shows a setup page. That page can offer
//! "Make this computer a helper" with a join code. The service never becomes
//! root: it checks the code, writes a small request file, and a root-owned
//! trigger (systemd path unit, macOS LaunchDaemon, or a one-shot Windows task
//! that runs as SYSTEM) checks the code again and runs the configure script.
//!
//! The routes only answer while no staff account exists, and only for a
//! visitor on this computer or the local network.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::Json;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::join_code::{JoinCode, PREFIX};
use crate::{lockout, AppError, AppState};

/// Longest join code accepted anywhere (service, shell triggers, PowerShell
/// and the installer page use the same number).
pub const MAX_CODE_LEN: usize = 4096;
pub const REQUEST_FILE: &str = "role-request.json";
pub const RESULT_FILE: &str = "role-result.json";
/// A request older than this was never picked up; ignore it.
const WAITING_MAX_AGE: Duration = Duration::from_secs(10 * 60);
const RUNNING_MAX_AGE: Duration = Duration::from_secs(30 * 60);

/// Check a pasted code strictly and return the trimmed text to hand over.
/// Prefix, base64url characters only, a length limit, and it must decode.
pub fn validate_code(raw: &str) -> Result<String, String> {
    let code = raw.trim();
    let wrong = || format!("That is not a TownCompute join code. It should start with {PREFIX}");
    if code.is_empty() || code.len() > MAX_CODE_LEN {
        return Err(wrong());
    }
    let body = code.strip_prefix(PREFIX).ok_or_else(wrong)?;
    if body.is_empty()
        || !body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(wrong());
    }
    JoinCode::decode(code)?;
    // Keep the encoder honest: the same bytes must come out as base64url.
    debug_assert!(base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(body)
        .is_ok());
    Ok(code.to_string())
}

/// True for an address on this computer or the local network.
pub fn peer_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || o[0] == 10
                || (o[0] == 172 && (16..=31).contains(&o[1]))
                || (o[0] == 192 && o[1] == 168)
                || (o[0] == 169 && o[1] == 254)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return peer_allowed(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// The one gate for the role routes. Pure, so it is tested without a database.
pub fn gate(needs_setup: bool, peer: Option<IpAddr>) -> Result<(), AppError> {
    if !needs_setup {
        return Err(AppError::Forbidden);
    }
    match peer {
        Some(ip) if peer_allowed(ip) => Ok(()),
        _ => Err(AppError::Forbidden),
    }
}

fn setup_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("setup")
}

/// Where the root trigger writes its result (root-owned, readable here).
fn status_dir(data_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        setup_dir(data_dir)
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/var/run/towncompute-role")
    } else {
        PathBuf::from("/run/towncompute-role")
    }
}

fn trigger_present() -> bool {
    if cfg!(windows) {
        install_dir()
            .map(|dir| dir.join("scripts").join("role-switch.ps1").is_file())
            .unwrap_or(false)
    } else if cfg!(target_os = "macos") {
        Path::new("/usr/local/towncompute/bin/towncompute-apply-role").is_file()
            && Path::new("/Library/LaunchDaemons/org.towncompute.role.plist").is_file()
    } else {
        Path::new("/opt/towncompute/bin/towncompute-apply-role").is_file()
            && [
                "/lib/systemd/system/towncompute-role.path",
                "/usr/lib/systemd/system/towncompute-role.path",
                "/etc/systemd/system/towncompute-role.path",
            ]
            .iter()
            .any(|p| Path::new(p).is_file())
    }
}

fn install_dir() -> Option<PathBuf> {
    std::env::var("TOWNCOMPUTE_INSTALL_DIR")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
}

#[derive(Debug, Serialize)]
struct RoleRequest<'a> {
    join_code: &'a str,
    requested_at: String,
}

/// Write the request (0600, temp name then rename, so the trigger never sees
/// half a file). Contains only the validated code and a time.
pub fn write_request(dir: &Path, code: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|err| {
        tracing::warn!(error = %err, "role request folder could not be made");
        "TownCompute could not write the request.".to_string()
    })?;
    let text = serde_json::to_string(&RoleRequest {
        join_code: code,
        requested_at: chrono::Utc::now().to_rfc3339(),
    })
    .map_err(|_| "TownCompute could not write the request.".to_string())?;
    let temp = dir.join(format!("{REQUEST_FILE}.tmp"));
    let target = dir.join(REQUEST_FILE);
    write_private(&temp, &(text + "\n")).map_err(|err| {
        tracing::warn!(error = %err, "role request could not be written");
        "TownCompute could not write the request.".to_string()
    })?;
    std::fs::rename(&temp, &target).map_err(|err| {
        tracing::warn!(error = %err, "role request could not be renamed");
        "TownCompute could not write the request.".to_string()
    })?;
    Ok(target)
}

#[cfg(unix)]
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())
}

#[cfg(not(unix))]
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RoleProgress {
    /// `waiting`, `running`, `done` or `failed`.
    pub state: String,
    pub message: String,
}

fn younger_than(path: &Path, max: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .map(|age| age < max)
        .unwrap_or(false)
}

/// A request still in the folder means `waiting`; otherwise the trigger's
/// result file, when there is one.
pub fn read_progress(status: &Path, setup: &Path) -> Option<RoleProgress> {
    let request = setup.join(REQUEST_FILE);
    if request.exists() && younger_than(&request, WAITING_MAX_AGE) {
        return Some(RoleProgress {
            state: "waiting".into(),
            message: "Starting.".into(),
        });
    }
    let result = status.join(RESULT_FILE);
    let text = std::fs::read_to_string(&result).ok()?;
    let progress: RoleProgress = serde_json::from_str(&text).ok()?;
    match progress.state.as_str() {
        "running" if !younger_than(&result, RUNNING_MAX_AGE) => None,
        "running" | "done" | "failed" => Some(progress),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
pub struct RoleBody {
    pub join_code: String,
}

async fn needs_setup(state: &AppState) -> Result<bool, AppError> {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM staff_credentials")
        .fetch_one(&state.pool)
        .await?;
    Ok(count == 0)
}

/// [`gate`] for the address this request came from.
fn gate_request(
    state: &AppState,
    needs_setup: bool,
    peer: SocketAddr,
    headers: &HeaderMap,
) -> Result<(), AppError> {
    let visitor = lockout::request_ip(headers, Some(peer.ip()), &state.trusted_proxies);
    gate(needs_setup, visitor.parse::<IpAddr>().ok()).map_err(|refusal| {
        if needs_setup {
            lockout::local_refusal(&visitor)
        } else {
            refusal
        }
    })
}

/// `POST /setup/role`: hand a checked join code to the root trigger.
pub async fn become_helper(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RoleBody>,
) -> Result<Json<RoleProgress>, AppError> {
    gate_request(&state, needs_setup(&state).await?, peer, &headers)?;
    let code = validate_code(&body.join_code).map_err(AppError::PlainBadRequest)?;
    if !trigger_present() {
        return Err(AppError::PlainBadRequest(
            "This install is too old to do this here. Update TownCompute, or ask whoever installed it to run the helper command.".into(),
        ));
    }
    let setup = setup_dir(&state.data_dir);
    if let Some(now) = read_progress(&status_dir(&state.data_dir), &setup) {
        if now.state == "waiting" || now.state == "running" {
            return Err(AppError::Conflict(
                "This computer is already being set up as a helper.".into(),
            ));
        }
    }
    write_request(&setup, &code).map_err(AppError::PlainBadRequest)?;
    if cfg!(windows) {
        if let Err(message) = start_windows_task(&state.data_dir) {
            let _ = std::fs::remove_file(setup.join(REQUEST_FILE));
            return Err(AppError::PlainBadRequest(message));
        }
    }
    Ok(Json(RoleProgress {
        state: "waiting".into(),
        message: "Starting.".into(),
    }))
}

/// `GET /setup/role/status`: how the change is going.
pub async fn status(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<Option<RoleProgress>>, AppError> {
    gate_request(&state, needs_setup(&state).await?, peer, &headers)?;
    Ok(Json(read_progress(
        &status_dir(&state.data_dir),
        &setup_dir(&state.data_dir),
    )))
}

/// Windows: the service must not be the parent of the worker (the worker stops
/// this very service), so a one-shot SYSTEM task runs role-switch.ps1. The code
/// stays in the request file, never on a command line.
fn start_windows_task(data_dir: &Path) -> Result<(), String> {
    let install = install_dir()
        .ok_or_else(|| "TownCompute could not find its install folder.".to_string())?;
    let root = data_dir
        .parent()
        .ok_or_else(|| "TownCompute could not find its data folder.".to_string())?;
    let script = install.join("scripts").join("role-switch.ps1");
    let pieces = [script.to_string_lossy(), root.to_string_lossy()];
    if pieces.iter().any(|p| p.contains('"') || p.contains('\n')) {
        return Err("TownCompute could not start the change.".into());
    }
    let command = format!(
        "powershell.exe -NoProfile -ExecutionPolicy Bypass -File \"{}\" -Root \"{}\"",
        pieces[0], pieces[1]
    );
    let created = std::process::Command::new("schtasks")
        .args([
            "/Create",
            "/TN",
            "TownComputeRoleSwitch",
            "/TR",
            &command,
            "/SC",
            "ONCE",
            "/ST",
            "00:00",
            "/RU",
            "SYSTEM",
            "/RL",
            "HIGHEST",
            "/F",
        ])
        .output();
    match created {
        Ok(out) if out.status.success() => {}
        _ => return Err("Windows could not start the change.".into()),
    }
    match std::process::Command::new("schtasks")
        .args(["/Run", "/TN", "TownComputeRoleSwitch"])
        .output()
    {
        Ok(out) if out.status.success() => Ok(()),
        _ => Err("Windows could not start the change.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("tc-role-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Scratch(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn good() -> String {
        JoinCode {
            invitation: "lucid://join/abc".into(),
            bootstrap: vec!["/ip4/10.0.0.5/tcp/4002/p2p/12D3KooWHUB".into()],
            hub_url: "http://10.0.0.5:8090".into(),
            back_token: "tok".into(),
        }
        .encode()
    }

    #[test]
    fn a_real_code_passes_and_is_trimmed() {
        let code = good();
        assert_eq!(validate_code(&format!("  {code}\n")).unwrap(), code);
    }

    #[test]
    fn bad_codes_are_refused() {
        let code = good();
        for bad in [
            "",
            "tcjoin1.",
            "hello",
            "tcjoin2.abc",
            &format!("{code};rm -rf /"),
            &format!("{code} x"),
            &format!("{code}$(id)"),
            &format!("{code}=="),
            "tcjoin1.!!!!",
            "tcjoin1.e30", // valid base64url of {} but not a join code
        ] {
            assert!(validate_code(bad).is_err(), "should refuse {bad:?}");
        }
        let long = format!("{PREFIX}{}", "A".repeat(MAX_CODE_LEN));
        assert!(validate_code(&long).is_err());
    }

    #[test]
    fn gate_needs_setup_and_a_local_peer() {
        let lan: IpAddr = "192.168.1.20".parse().unwrap();
        let lo: IpAddr = "127.0.0.1".parse().unwrap();
        let far: IpAddr = "203.0.113.9".parse().unwrap();
        assert!(gate(true, Some(lan)).is_ok());
        assert!(gate(true, Some(lo)).is_ok());
        assert!(gate(true, Some("::1".parse().unwrap())).is_ok());
        assert!(gate(true, Some("::ffff:10.1.2.3".parse().unwrap())).is_ok());
        assert!(gate(true, Some("fd00::5".parse().unwrap())).is_ok());
        assert!(gate(false, Some(lan)).is_err(), "setup is done");
        assert!(gate(false, Some(lo)).is_err());
        assert!(gate(true, Some(far)).is_err(), "not local");
        assert!(gate(true, Some("2001:db8::1".parse().unwrap())).is_err());
        assert!(gate(true, None).is_err(), "unknown peer");
    }

    #[test]
    fn request_file_holds_only_the_code_and_a_time() {
        let dir = Scratch::new();
        let code = good();
        let path = write_request(&dir.path().join("setup"), &code).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["join_code"], code);
        assert_eq!(value.as_object().unwrap().len(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn progress_reads_request_then_result() {
        let dir = Scratch::new();
        let setup = dir.path().join("setup");
        let status = dir.path().join("status");
        std::fs::create_dir_all(&setup).unwrap();
        std::fs::create_dir_all(&status).unwrap();
        assert!(read_progress(&status, &setup).is_none());
        std::fs::write(
            status.join(RESULT_FILE),
            r#"{"state":"failed","message":"no"}"#,
        )
        .unwrap();
        assert_eq!(read_progress(&status, &setup).unwrap().state, "failed");
        std::fs::write(setup.join(REQUEST_FILE), "{}").unwrap();
        assert_eq!(read_progress(&status, &setup).unwrap().state, "waiting");
    }
}
