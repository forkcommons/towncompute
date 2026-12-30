//! Updates from the dashboard (plan step 5).
//!
//! Staff admins can ask this hub to look at the project's published releases,
//! download the installer for this computer, check its SHA-256, and (on
//! Windows) start it. Nothing is ever downloaded or installed without a staff
//! member pressing a button; the daily check only reads the release page.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use axum::extract::State;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::accounts::require_admin;
use crate::auth::StaffSession;
use crate::helper_agent::{check_authenticode, check_installer_version, SignatureProblem};
use crate::{AppError, AppState};

/// Where the project publishes its releases unless a setting or environment
/// variable points somewhere else.
pub const DEFAULT_RELEASES_URL: &str =
    "https://api.github.com/repos/forkcommons/towncompute/releases/latest";

/// The version this service is running. The installer may set
/// `TOWNCOMPUTE_VERSION`; otherwise the version compiled into the binary.
pub fn current_version() -> String {
    std::env::var("TOWNCOMPUTE_VERSION")
        .ok()
        .map(|value| value.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// The version the last check found, when there is one. Used only to name the
/// installer log; a missing row falls back to the running version.
async fn latest_version(pool: &PgPool) -> Option<String> {
    let saved: Option<Option<String>> =
        sqlx::query_scalar("SELECT update_latest_version FROM org_settings WHERE id")
            .fetch_optional(pool)
            .await
            .ok()?;
    saved
        .flatten()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// The state values the dashboard understands.
pub const STATE_NEVER: &str = "never";
pub const STATE_UP_TO_DATE: &str = "up_to_date";
pub const STATE_AVAILABLE: &str = "available";
pub const STATE_NO_RELEASES: &str = "no_releases";
pub const STATE_ERROR: &str = "error";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckOutcome {
    pub state: String,
    pub current: String,
    pub latest: Option<String>,
    pub notes_url: Option<String>,
    pub message: Option<String>,
}

impl CheckOutcome {
    fn error(current: &str, message: impl Into<String>) -> Self {
        Self {
            state: STATE_ERROR.into(),
            current: current.to_string(),
            latest: None,
            notes_url: None,
            message: Some(message.into()),
        }
    }
}

#[derive(Debug, sqlx::FromRow)]
struct StatusRow {
    update_check_enabled: bool,
    update_last_checked_at: Option<DateTime<Utc>>,
    update_last_state: Option<String>,
    update_latest_version: Option<String>,
    update_notes_url: Option<String>,
    update_last_message: Option<String>,
    previous_version: Option<String>,
    previous_installer: Option<String>,
    previous_installer_sha256: Option<String>,
    pre_update_backup_id: Option<Uuid>,
}

/// What "Go back" uses.
const ROLLBACK_ROW: &str = "SELECT previous_version, previous_installer, \
     previous_installer_sha256, pre_update_backup_id FROM org_settings WHERE id";

#[derive(Debug, Default, sqlx::FromRow)]
struct RollbackRow {
    previous_version: Option<String>,
    previous_installer: Option<String>,
    previous_installer_sha256: Option<String>,
    pre_update_backup_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct UpdateStatus {
    pub check_enabled: bool,
    pub current_version: String,
    pub source_url: String,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub state: String,
    pub latest_version: Option<String>,
    pub notes_url: Option<String>,
    pub message: Option<String>,
    /// The version kept for "Go back", when one was recorded.
    pub previous_version: Option<String>,
    /// True only on Windows, with a verified previous installer and a
    /// pre-update backup still on disk, so the button can safely run.
    pub can_go_back: bool,
    /// Windows only; other systems say going back is not available yet.
    pub rollback_supported: bool,
    /// How an install started from the dashboard is going. On Windows only a
    /// failed setup step is reported.
    pub install_progress: Option<InstallProgress>,
}

/// Read the release address: the saved setting, then the environment, then the
/// shipped default. Tests and forks point the setting at their own server.
pub async fn source_url(pool: &PgPool) -> String {
    let saved: Option<Option<String>> =
        sqlx::query_scalar("SELECT updates_source_url FROM org_settings WHERE id")
            .fetch_optional(pool)
            .await
            .unwrap_or(None);
    if let Some(Some(url)) = saved {
        let url = url.trim().to_string();
        if !url.is_empty() {
            return url;
        }
    }
    std::env::var("TOWNCOMPUTE_RELEASES_URL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_RELEASES_URL.to_string())
}

/// The saved check, seen from the version that runs now. An update installed
/// after that check makes a saved "available" untrue, so it becomes "up to
/// date" and the message about that release goes away. Every other state, and
/// an "available" that is still newer, stays as it was saved.
fn saved_check_now(
    state: Option<String>,
    latest: Option<&str>,
    message: Option<String>,
    current: &str,
) -> (String, Option<String>) {
    let state = state.unwrap_or_else(|| STATE_NEVER.to_string());
    let installed = latest.is_some_and(|latest| !is_newer(latest, current));
    if state == STATE_AVAILABLE && installed {
        return (STATE_UP_TO_DATE.to_string(), None);
    }
    (state, message)
}

/// `GET /admin/updates` (admin session): the saved setting and the last check.
pub async fn status(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<UpdateStatus>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let row: Option<StatusRow> = sqlx::query_as(
        "SELECT update_check_enabled, update_last_checked_at, update_last_state, \
                    update_latest_version, update_notes_url, update_last_message, \
                    previous_version, previous_installer, previous_installer_sha256, \
                    pre_update_backup_id \
             FROM org_settings WHERE id",
    )
    .fetch_optional(&state.pool)
    .await?;
    let row = row.unwrap_or(StatusRow {
        update_check_enabled: true,
        update_last_checked_at: None,
        update_last_state: None,
        update_latest_version: None,
        update_notes_url: None,
        update_last_message: None,
        previous_version: None,
        previous_installer: None,
        previous_installer_sha256: None,
        pre_update_backup_id: None,
    });
    let can_go_back = cfg!(windows)
        && row.previous_installer_sha256.is_some()
        && row.pre_update_backup_id.is_some()
        && row
            .previous_installer
            .as_deref()
            .map(|path| Path::new(path).is_file())
            .unwrap_or(false);
    let current = current_version();
    let (saved_state, message) = saved_check_now(
        row.update_last_state,
        row.update_latest_version.as_deref(),
        row.update_last_message,
        &current,
    );
    Ok(Json(UpdateStatus {
        check_enabled: row.update_check_enabled,
        current_version: current,
        source_url: source_url(&state.pool).await,
        last_checked_at: row.update_last_checked_at,
        state: saved_state,
        latest_version: row.update_latest_version,
        notes_url: row.update_notes_url,
        message,
        previous_version: row.previous_version,
        can_go_back,
        rollback_supported: cfg!(windows),
        install_progress: if cfg!(windows) {
            read_setup_failure(&state.data_dir)
        } else {
            read_install_progress(&install_status_dir(), &updates_dir(&state.data_dir))
        },
    }))
}

#[derive(Debug, Deserialize)]
pub struct SettingsUpdate {
    pub check_enabled: bool,
}

/// `PUT /admin/updates` (admin session): turn the daily check on or off.
pub async fn put_settings(
    State(state): State<AppState>,
    staff: StaffSession,
    Json(body): Json<SettingsUpdate>,
) -> Result<Json<UpdateStatus>, AppError> {
    require_admin(&state.pool, &staff).await?;
    sqlx::query("UPDATE org_settings SET update_check_enabled = $1, updated_at = now() WHERE id")
        .bind(body.check_enabled)
        .execute(&state.pool)
        .await?;
    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::SETTINGS_CHANGED,
        None,
        None,
        crate::audit::setting_change(
            "update_check_enabled",
            !body.check_enabled,
            body.check_enabled,
        ),
    )
    .await;
    status(State(state), staff).await
}

/// One release as GitHub's API describes it (only the fields we use).
#[derive(Debug, Deserialize)]
pub struct Release {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    name: String,
    #[serde(default)]
    browser_download_url: Option<String>,
}

/// The API answers 404 when a repository has no published releases (it still
/// has tags). That is not an error for staff: it is simply "nothing yet".
pub async fn fetch_latest(http: &reqwest::Client, url: &str) -> Result<Option<Release>, String> {
    let response = http
        .get(url)
        .header(reqwest::header::USER_AGENT, "TownCompute")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| "TownCompute could not reach the update server. Check this computer's internet connection.".to_string())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(format!(
            "The update server answered with an error ({}). Try again later.",
            response.status().as_u16()
        ));
    }
    response
        .json::<Release>()
        .await
        .map(Some)
        .map_err(|_| "The update server sent something TownCompute did not understand.".to_string())
}

/// Compare versions ("0.10.2" is newer than "0.9.9"). A pre-release is older
/// than its release ("0.1.5-rc2" < "0.1.5") and pre-releases compare by their
/// dot parts, numbers as numbers ("0.1.5-rc1" < "0.1.5-rc2" < "0.1.5-rc.10").
pub fn is_newer(latest: &str, current: &str) -> bool {
    use std::cmp::Ordering;
    match version_parts(latest).cmp(&version_parts(current)) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => match (pre_release(latest), pre_release(current)) {
            (None, None) => false,
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (Some(a), Some(b)) => compare_pre(&a, &b) == Ordering::Greater,
        },
    }
}

/// The part after "-" (before any "+build"), if there is one.
fn pre_release(value: &str) -> Option<String> {
    let value = value.trim().trim_start_matches(['v', 'V']);
    let value = value.split('+').next().unwrap_or(value);
    value
        .split_once('-')
        .map(|(_, pre)| pre.to_string())
        .filter(|pre| !pre.is_empty())
}

/// Compare two pre-release strings part by part. A run of digits inside a part
/// ("rc10") is compared as a number, so rc9 < rc10.
fn compare_pre(a: &str, b: &str) -> std::cmp::Ordering {
    fn split_alnum(part: &str) -> Vec<Result<u64, String>> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut digits = false;
        for ch in part.chars() {
            let is_digit = ch.is_ascii_digit();
            if !cur.is_empty() && is_digit != digits {
                out.push(if digits {
                    cur.parse::<u64>().map_err(|_| cur.clone())
                } else {
                    Err(cur.clone())
                });
                cur.clear();
            }
            digits = is_digit;
            cur.push(ch);
        }
        if !cur.is_empty() {
            out.push(if digits {
                cur.parse::<u64>().map_err(|_| cur.clone())
            } else {
                Err(cur)
            });
        }
        out
    }
    let left: Vec<_> = a.split('.').flat_map(split_alnum).collect();
    let right: Vec<_> = b.split('.').flat_map(split_alnum).collect();
    for (x, y) in left.iter().zip(right.iter()) {
        let order = match (x, y) {
            (Ok(x), Ok(y)) => x.cmp(y),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
            (Err(x), Err(y)) => x.cmp(y),
        };
        if order != std::cmp::Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len())
}

fn version_parts(value: &str) -> Vec<u64> {
    let value = value.trim().trim_start_matches(['v', 'V']);
    let core = value.split(['-', '+']).next().unwrap_or(value);
    let mut parts: Vec<u64> = core
        .split('.')
        .map(|part| {
            let digits: String = part.chars().take_while(|ch| ch.is_ascii_digit()).collect();
            digits.parse().unwrap_or(0)
        })
        .collect();
    while parts.len() < 3 {
        parts.push(0);
    }
    parts
}

/// Turn one release into the answer staff see.
pub fn outcome_for(release: Option<&Release>, current: &str) -> CheckOutcome {
    let Some(release) = release else {
        return CheckOutcome {
            state: STATE_NO_RELEASES.into(),
            current: current.to_string(),
            latest: None,
            notes_url: None,
            message: Some("No releases are published yet. There is nothing to update to.".into()),
        };
    };
    let latest = release
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if is_newer(&latest, current) {
        CheckOutcome {
            state: STATE_AVAILABLE.into(),
            current: current.to_string(),
            latest: Some(latest),
            notes_url: release.html_url.clone(),
            message: release
                .name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .or_else(|| release.body.clone()),
        }
    } else {
        CheckOutcome {
            state: STATE_UP_TO_DATE.into(),
            current: current.to_string(),
            latest: Some(latest),
            notes_url: release.html_url.clone(),
            message: None,
        }
    }
}

/// Check now, then remember the answer for the sidebar notice and the daily run.
pub async fn check_now(state: &AppState) -> CheckOutcome {
    let current = current_version();
    let url = source_url(&state.pool).await;
    let outcome = match fetch_latest(&state.http, &url).await {
        Ok(release) => outcome_for(release.as_ref(), &current),
        Err(message) => CheckOutcome::error(&current, message),
    };
    let _ = sqlx::query(
        "UPDATE org_settings SET update_last_checked_at = now(), update_last_state = $1, \
             update_latest_version = $2, update_notes_url = $3, update_last_message = $4, \
             updated_at = now() WHERE id",
    )
    .bind(&outcome.state)
    .bind(&outcome.latest)
    .bind(&outcome.notes_url)
    .bind(&outcome.message)
    .execute(&state.pool)
    .await;
    outcome
}

/// `POST /admin/updates/check` (admin session): look now.
pub async fn check(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<CheckOutcome>, AppError> {
    require_admin(&state.pool, &staff).await?;
    Ok(Json(check_now(&state).await))
}

/// The asset name pattern for this computer.
pub fn asset_matches(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if is_checksums_name(&lower) || is_checksums_signature_name(&lower) {
        return false;
    }
    if cfg!(windows) {
        lower.ends_with(".exe")
    } else if cfg!(target_os = "macos") {
        lower.ends_with(".pkg")
    } else {
        lower.ends_with(".deb")
    }
}

fn is_checksums_name(lower: &str) -> bool {
    lower == "sha256sums" || lower == "sha256sums.txt"
}

/// The detached signature of the checksum list, if the release has one. It is
/// never the list itself, so it must not be picked as the checksum file.
fn is_checksums_signature_name(lower: &str) -> bool {
    lower == "sha256sums.sig" || lower == "sha256sums.txt.sig"
}

/// Pick the installer and the checksum list from a release.
pub fn pick_assets(release: &Release) -> Result<(Asset, Asset), String> {
    let installer = release
        .assets
        .iter()
        .find(|asset| asset_matches(&asset.name))
        .cloned();
    let Some(installer) = installer else {
        return Err(format!(
            "This release has no installer for {}. Nothing was downloaded.",
            this_system()
        ));
    };
    let checksums = release
        .assets
        .iter()
        .find(|asset| is_checksums_name(&asset.name.to_ascii_lowercase()))
        .cloned();
    let Some(checksums) = checksums else {
        return Err(
            "This release has no SHA256SUMS file, so the download could not be checked. Nothing was downloaded."
                .into(),
        );
    };
    Ok((installer, checksums))
}

pub fn this_system() -> &'static str {
    if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

/// Find the expected hash for a file name in a SHA256SUMS file. Accepts the
/// usual `hash  name` and `hash *name` forms.
pub fn expected_hash(sums: &str, file_name: &str) -> Option<String> {
    for line in sums.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) && name == file_name {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// A release names its files. Only a plain name is used on disk: no folder or
/// drive, no hidden or trimmed form, and no Windows device name.
fn safe_file_name(name: &str) -> Result<String, String> {
    let plain = !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-');
    // Windows reads `nul.exe` as the device NUL.
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(stem.as_bytes(), [b'C', b'O', b'M', n] | [b'L', b'P', b'T', n] if n.is_ascii_digit());
    if !plain || device {
        return Err("The update server sent a file name TownCompute will not use.".into());
    }
    Ok(name.to_string())
}

fn updates_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("updates")
}

/// What was downloaded and checked. Written next to the installer so install
/// can verify the same file that passed the checksum (audit COR-15).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifiedInstaller {
    pub file: String,
    pub sha256: String,
    pub version: String,
    pub verified_at: String,
}

fn verified_path(dir: &Path, file_name: &str) -> PathBuf {
    dir.join(format!("{file_name}.verified.json"))
}

fn read_verified(dir: &Path, file_name: &str) -> Option<VerifiedInstaller> {
    let text = std::fs::read_to_string(verified_path(dir, file_name)).ok()?;
    serde_json::from_str::<VerifiedInstaller>(&text).ok()
}

/// Every verified installer in the updates folder, newest first. Only a file
/// whose checksum was recorded at download time can run.
fn verified_installers(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.ends_with(".part") || name.ends_with(".verified.json") || !asset_matches(name) {
            continue;
        }
        if read_verified(dir, name).is_none() {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        found.push((modified, path));
    }
    found.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    found.into_iter().map(|(_, path)| path).collect()
}

/// The file already downloaded and verified for this system, if any.
pub fn downloaded_installer(data_dir: &Path) -> Option<PathBuf> {
    verified_installers(&updates_dir(data_dir))
        .into_iter()
        .next()
}

/// The older verified installer kept beside `current`, which is the copy
/// "Go back" would reinstall.
pub fn previous_installer(dir: &Path, current: &Path) -> Option<PathBuf> {
    verified_installers(dir)
        .into_iter()
        .find(|path| path != current)
}

/// Keep the installer just verified and one older one, the previous version
/// that "Go back" needs. Older installers and their sidecars are deleted so a
/// stale or dropped .exe cannot be picked by mistake.
pub fn prune_old_installers(dir: &Path, keep: &Path) {
    let previous = previous_installer(dir, keep);
    let previous_sidecar = previous.as_ref().and_then(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .map(|name| verified_path(dir, name))
    });
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        if previous.as_ref() == Some(&path) || previous_sidecar.as_ref() == Some(&path) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let sidecar = name.ends_with(".verified.json");
        let installer = asset_matches(name) && !name.ends_with(".part") && !sidecar;
        if installer || sidecar || name.ends_with(".part") {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path)
        .map_err(|_| "The downloaded file cannot be opened.".to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    use std::io::Read;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| "The downloaded file cannot be read.".to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let mut out = String::with_capacity(64);
    for byte in hasher.finalize() {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

/// On Windows the installer runs as SYSTEM: it must be signed by us.
fn check_signature(path: &Path) -> Result<(), String> {
    if !cfg!(windows) {
        return Ok(());
    }
    check_authenticode(path).map_err(|problem| {
        tracing::warn!(file = %path.display(), "{problem}");
        match problem {
            SignatureProblem::NotChecked(_) => {
                "The update's signature could not be checked, so it was not started. Try again."
                    .to_string()
            }
            SignatureProblem::Refused(_) => {
                "The update's signature is not the TownCompute publisher's, so it was not started."
                    .to_string()
            }
        }
    })
}

const VERSION_UNCHECKED: &str =
    "The update's version could not be checked, so it was not started. Try again.";

/// A part file that already is the whole download: kept when its version could
/// not be checked.
fn kept_download(part: &Path, expected: &str) -> Option<u64> {
    if sha256_file(part).ok()? != expected {
        return None;
    }
    std::fs::metadata(part).ok().map(|found| found.len())
}

/// On Windows the file must also be the version it is offered or recorded as.
fn check_version(path: &Path, version: &str) -> Result<(), String> {
    if !cfg!(windows) {
        return Ok(());
    }
    check_installer_version(path, version).map_err(|problem| {
        tracing::warn!(file = %path.display(), "{problem}");
        match problem {
            SignatureProblem::NotChecked(_) => VERSION_UNCHECKED.to_string(),
            SignatureProblem::Refused(_) => format!(
                "The update file is not TownCompute version {}, so it was not started.",
                version.trim_start_matches('v')
            ),
        }
    })
}

/// A download that is not finished is removed, also when the browser leaves.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// On Linux and macOS a root job installs later, from the updates folder.
fn refuse_while_installing(status_dir: &Path, updates: &Path) -> Result<(), AppError> {
    let pending = read_install_progress(status_dir, updates);
    if matches!(
        pending.as_ref().map(|p| p.state.as_str()),
        Some("waiting" | "running")
    ) {
        return Err(AppError::PlainBadRequest(
            "An update is already being installed. Wait for it to finish.".into(),
        ));
    }
    Ok(())
}

/// The checks right before an installer runs: still the file that was
/// downloaded (`sha256`), and signed by us. Off the async threads: the file is
/// hundreds of megabytes.
async fn verify_installer(
    path: &Path,
    sha256: &str,
    version: &str,
    changed: &str,
) -> Result<String, AppError> {
    let (path, sha256, changed) = (path.to_path_buf(), sha256.to_string(), changed.to_string());
    let version = version.to_string();
    off_thread(move || {
        let actual = sha256_file(&path)?;
        if !actual.eq_ignore_ascii_case(&sha256) {
            return Err(changed);
        }
        check_signature(&path)?;
        check_version(&path, &version)?;
        Ok(actual)
    })
    .await?
    .map_err(AppError::PlainBadRequest)
}

/// Run blocking work (file reads, Windows commands) away from the requests.
async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| AppError::PlainBadRequest("The update step stopped early. Try again.".into()))
}

/// One download, install or going back at a time: each of them changes the
/// files and the "Go back" record the others work from.
struct UpdateGuard(PathBuf);

static BUSY_UPDATES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

impl UpdateGuard {
    fn take(dir: &Path) -> Result<Self, AppError> {
        let mut running = BUSY_UPDATES.lock().unwrap_or_else(|e| e.into_inner());
        if running.iter().any(|busy| busy == dir) {
            return Err(AppError::Conflict(
                "TownCompute is already working on an update. Wait for it to finish.".into(),
            ));
        }
        running.push(dir.to_path_buf());
        Ok(Self(dir.to_path_buf()))
    }
}

impl Drop for UpdateGuard {
    fn drop(&mut self) {
        let mut running = BUSY_UPDATES.lock().unwrap_or_else(|e| e.into_inner());
        running.retain(|busy| busy != &self.0);
    }
}

const STARTED_HOLD: Duration = Duration::from_secs(15 * 60);

async fn release_after(guard: UpdateGuard, time: Duration) {
    tokio::time::sleep(time).await;
    drop(guard);
}

/// Run an install or going back in its own task: a closed browser drops the
/// request, and the work must not stop half way. The guard goes with the task.
async fn to_the_end(
    guard: UpdateGuard,
    work: impl std::future::Future<Output = Result<Json<InstallResult>, AppError>> + Send + 'static,
) -> Result<Json<InstallResult>, AppError> {
    tokio::spawn(async move {
        let result = work.await;
        // "starting" means the installer will stop this program soon. Until it
        // does, a second one must not start; if it never does, let go in time.
        if matches!(&result, Ok(Json(done)) if done.state == "starting") {
            tokio::spawn(release_after(guard, STARTED_HOLD));
        }
        result
    })
    .await
    .unwrap_or_else(|error| {
        tracing::warn!(%error, "the update task ended unexpectedly");
        Err(AppError::PlainBadRequest(
            "TownCompute could not finish the update.".into(),
        ))
    })
}

async fn download_to(
    http: &reqwest::Client,
    url: &str,
    path: &Path,
) -> Result<(u64, String), String> {
    let response = http
        .get(url)
        .header(reqwest::header::USER_AGENT, "TownCompute")
        .timeout(Duration::from_secs(1800))
        .send()
        .await
        .map_err(|_| {
            "The download could not be started. Check this computer's internet connection."
                .to_string()
        })?;
    if !response.status().is_success() {
        return Err(format!(
            "The download failed ({}). Nothing was saved.",
            response.status().as_u16()
        ));
    }
    let mut file = tokio::fs::File::create(path).await.map_err(|_| {
        "TownCompute could not write the download. Check the data folder.".to_string()
    })?;
    let mut hasher = Sha256::new();
    let mut written: u64 = 0;
    let mut stream = response.bytes_stream();
    use futures_util::StreamExt;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| {
            "The download stopped before it finished. Nothing was kept; try again.".to_string()
        })?;
        hasher.update(&chunk);
        file.write_all(&chunk).await.map_err(|_| {
            "TownCompute could not write the download. Check the data folder.".to_string()
        })?;
        written += chunk.len() as u64;
    }
    // A full disk can show up only here; then the file on disk is short, while
    // the hash above was taken from the network.
    let unwritten =
        |_| "TownCompute could not write the download. Check the data folder.".to_string();
    file.flush().await.map_err(unwritten)?;
    file.sync_all().await.map_err(unwritten)?;
    let mut out = String::with_capacity(64);
    for byte in hasher.finalize() {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok((written, out))
}

async fn fetch_text(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = http
        .get(url)
        .header(reqwest::header::USER_AGENT, "TownCompute")
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|_| "The SHA256SUMS file could not be downloaded.".to_string())?;
    if !response.status().is_success() {
        return Err("The SHA256SUMS file could not be downloaded.".into());
    }
    response
        .text()
        .await
        .map_err(|_| "The SHA256SUMS file could not be read.".to_string())
}

#[derive(Debug, Serialize)]
pub struct DownloadResult {
    pub state: String,
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
    pub message: String,
}

/// `POST /admin/updates/download` (admin session): fetch this system's
/// installer, verify it, and keep it under `<data dir>/updates`.
pub async fn download(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<DownloadResult>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let _guard = UpdateGuard::take(&updates_dir(&state.data_dir))?;
    // A request waiting for the root job names a file this would prune.
    refuse_while_installing(&install_status_dir(), &updates_dir(&state.data_dir))?;
    let url = source_url(&state.pool).await;
    let release = fetch_latest(&state.http, &url)
        .await
        .map_err(AppError::PlainBadRequest)?
        .ok_or_else(|| {
            AppError::PlainBadRequest(
                "No releases are published yet. There is nothing to download.".into(),
            )
        })?;
    let (installer, checksums) = pick_assets(&release).map_err(AppError::PlainBadRequest)?;
    let installer_url = installer
        .browser_download_url
        .clone()
        .ok_or_else(|| AppError::PlainBadRequest("The release has no download address.".into()))?;
    let checksums_url = checksums
        .browser_download_url
        .clone()
        .ok_or_else(|| AppError::PlainBadRequest("The release has no checksum address.".into()))?;
    let file_name = safe_file_name(&installer.name).map_err(AppError::PlainBadRequest)?;

    let sums = fetch_text(&state.http, &checksums_url)
        .await
        .map_err(AppError::PlainBadRequest)?;
    let Some(expected) = expected_hash(&sums, &file_name) else {
        return Err(AppError::PlainBadRequest(format!(
            "SHA256SUMS does not list {file_name}, so the download could not be checked."
        )));
    };

    let dir = updates_dir(&state.data_dir);
    tokio::fs::create_dir_all(&dir).await.map_err(|_| {
        AppError::PlainBadRequest("TownCompute could not create the updates folder.".into())
    })?;
    let final_path = dir.join(&file_name);
    let part_path = dir.join(format!("{file_name}.part"));
    let unfinished = RemoveOnDrop(part_path.clone());
    let (part, wanted) = (part_path.clone(), expected.clone());
    let (bytes, actual) = match off_thread(move || kept_download(&part, &wanted)).await? {
        Some(bytes) => (bytes, expected.clone()),
        None => download_to(&state.http, &installer_url, &part_path)
            .await
            .map_err(AppError::PlainBadRequest)?,
    };

    if actual != expected {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::PlainBadRequest(
            "The download did not match its checksum, so it was deleted. Try again.".into(),
        ));
    }
    let part = part_path.clone();
    let offered = release.tag_name.clone();
    let checked =
        off_thread(move || check_signature(&part).and_then(|()| check_version(&part, &offered)));
    if let Err(message) = checked.await? {
        if message == VERSION_UNCHECKED {
            // The next try checks this file again without fetching it.
            std::mem::forget(unfinished);
        } else {
            let _ = tokio::fs::remove_file(&part_path).await;
        }
        return Err(AppError::PlainBadRequest(message));
    }
    // Windows refuses to rename over an existing file; the verified download
    // is ready, so replace an older copy of the same version.
    let _ = tokio::fs::remove_file(&final_path).await;
    tokio::fs::rename(&part_path, &final_path)
        .await
        .map_err(|_| AppError::PlainBadRequest("The download could not be saved.".into()))?;

    // Only this verified installer may be installed later. Old installers are
    // pruned, and the name, version and hash are kept beside it (COR-15).
    prune_old_installers(&dir, &final_path);
    let verified = VerifiedInstaller {
        file: file_name.clone(),
        sha256: actual.clone(),
        version: release.tag_name.clone(),
        verified_at: Utc::now().to_rfc3339(),
    };
    let sidecar = serde_json::to_vec_pretty(&verified)
        .map_err(|_| AppError::PlainBadRequest("The download could not be recorded.".into()))?;
    tokio::fs::write(verified_path(&dir, &file_name), sidecar)
        .await
        .map_err(|_| AppError::PlainBadRequest("The download could not be recorded.".into()))?;

    Ok(Json(DownloadResult {
        state: "downloaded".into(),
        file: final_path.to_string_lossy().to_string(),
        bytes,
        sha256: actual,
        message: format!("{file_name} is downloaded and checked."),
    }))
}

/// What an update records before it installs: the backup taken right before,
/// and the older verified installer that "Go back" will reinstall.
async fn restore_rollback_row(pool: &PgPool, row: RollbackRow) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE org_settings SET previous_version = $1, previous_installer = $2, \
             previous_installer_sha256 = $3, pre_update_backup_id = $4, updated_at = now() \
         WHERE id",
    )
    .bind(row.previous_version)
    .bind(row.previous_installer)
    .bind(row.previous_installer_sha256)
    .bind(row.pre_update_backup_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct PreparedUpdate {
    pub version: String,
    pub previous_version: Option<String>,
    pub previous_installer: Option<String>,
    pub pre_update_backup_id: Option<Uuid>,
}

/// Take the pre-update backup and remember the previous installer, before the
/// new installer is scheduled. A failed backup is logged but does not block
/// the update; without a good backup "Go back" stays unavailable.
pub async fn prepare_for_update(
    state: &AppState,
    installer: &Path,
) -> Result<PreparedUpdate, AppError> {
    let dir = updates_dir(&state.data_dir);
    // Name the backup after the installer that is about to run, falling back
    // to the checked release and then the running version.
    let file_name = installer
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let version = read_verified(&dir, file_name)
        .map(|entry| entry.version)
        .or(latest_version(&state.pool).await)
        .unwrap_or_else(current_version);
    let version = version.trim().trim_start_matches(['v', 'V']).to_string();

    let backup_id = match crate::backups::run_backup(state).await {
        Ok(row) if row.ok => {
            let label = format!("Before update to {version} ({}).", row.file_name);
            let _ = sqlx::query("UPDATE backups SET message = $2 WHERE id = $1")
                .bind(row.id)
                .bind(&label)
                .execute(&state.pool)
                .await;
            Some(row.id)
        }
        Ok(row) => {
            tracing::warn!(message = ?row.message, "pre-update backup failed");
            None
        }
        Err(error) => {
            tracing::warn!(%error, "pre-update backup did not run");
            None
        }
    };

    let previous = previous_installer(&dir, installer);
    let (previous_version, previous_path, previous_hash) = match previous {
        Some(path) => {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string();
            let verified = read_verified(&dir, &name);
            let version = verified.as_ref().map(|entry| {
                entry
                    .version
                    .trim()
                    .trim_start_matches(['v', 'V'])
                    .to_string()
            });
            (
                version,
                Some(path.to_string_lossy().to_string()),
                verified.map(|entry| entry.sha256),
            )
        }
        None => (None, None, None),
    };

    sqlx::query(
        "UPDATE org_settings SET previous_version = $1, previous_installer = $2, \
             previous_installer_sha256 = $3, pre_update_backup_id = $4, updated_at = now() \
         WHERE id",
    )
    .bind(&previous_version)
    .bind(&previous_path)
    .bind(&previous_hash)
    .bind(backup_id)
    .execute(&state.pool)
    .await?;

    Ok(PreparedUpdate {
        version,
        previous_version,
        previous_installer: previous_path,
        pre_update_backup_id: backup_id,
    })
}

#[derive(Debug, Serialize)]
pub struct InstallResult {
    pub state: String,
    pub message: String,
    pub command: Option<String>,
}

/// The silent-install arguments. Keeping the mode empty makes the installer
/// keep the mode already installed (hub or helper).
pub const SILENT_ARGS: &str = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART";

/// A version made safe for a file name (`0.1.4`, `0.1.4-rc1`).
pub fn version_for_file(version: &str) -> String {
    let cleaned: String = version
        .trim()
        .trim_start_matches(['v', 'V'])
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "update".to_string()
    } else {
        cleaned
    }
}

/// The scheduled-task arguments that start an installer outside this service,
/// so the update survives the service stopping. `time` is the harmless
/// one-time schedule; the task is started right away and then removed. The
/// installer writes its own log beside the downloaded file, so a silent
/// install can be read afterwards.
pub fn install_task_args(path: &Path, time: &str, log_path: &Path) -> (Vec<String>, Vec<String>) {
    let create = vec![
        "/Create".to_string(),
        "/TN".to_string(),
        "TownComputeUpdate".to_string(),
        "/TR".to_string(),
        format!(
            "\"{}\" {SILENT_ARGS} /LOG=\"{}\"",
            path.display(),
            log_path.display()
        ),
        "/SC".to_string(),
        "ONCE".to_string(),
        "/ST".to_string(),
        time.to_string(),
        "/RL".to_string(),
        "HIGHEST".to_string(),
        // Without `/RU`, schtasks resolves the account itself; run as SYSTEM
        // it fails with "No mapping between account names and security IDs".
        // Naming SYSTEM also gives the silent installer the same account as
        // the service.
        "/RU".to_string(),
        "SYSTEM".to_string(),
        "/F".to_string(),
    ];
    let run = vec![
        "/Run".to_string(),
        "/TN".to_string(),
        "TownComputeUpdate".to_string(),
    ];
    (create, run)
}

/// The first non-empty line of schtasks' own message, for the staff error.
/// stderr first because that is where schtasks puts its errors.
fn first_error_line<'a>(stdout: &'a str, stderr: &'a str) -> Option<&'a str> {
    stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
}

/// One short phrase for the staff-facing error, or nothing if Windows gave
/// no message. Long raw output stays in the log, not on screen.
fn windows_said(out: &std::process::Output) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    match first_error_line(&stdout, &stderr) {
        Some(line) => format!(" Windows said: {line}"),
        None => String::new(),
    }
}

/// Log a failed schtasks call with everything needed to diagnose it.
fn log_schtasks_failure(action: &str, out: &std::process::Output) {
    tracing::warn!(
        action,
        code = out.status.code(),
        stdout = %String::from_utf8_lossy(&out.stdout).trim(),
        stderr = %String::from_utf8_lossy(&out.stderr).trim(),
        "schtasks failed"
    );
}

/// How long to wait for Task Scheduler to show the task running.
const START_WAIT: Duration = Duration::from_secs(15);
/// How often to ask while waiting.
const START_POLL: Duration = Duration::from_millis(500);

/// Task Scheduler's state number from the query's output: 1 disabled,
/// 2 queued, 3 ready, 4 running. A number, so it reads the same in every
/// Windows language.
pub fn task_state(output: &str) -> Option<&str> {
    let text = output.trim();
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then_some(text)
}

/// True once Task Scheduler has the task queued or running, not the idle state
/// it shows before `/Run`.
pub fn task_started(state: Option<&str>) -> bool {
    matches!(state, Some("2" | "4"))
}

/// The PowerShell that prints a task's state number. `task_name` is one of the
/// fixed names in this program.
fn state_query(task_name: &str) -> String {
    format!(
        "$ErrorActionPreference = 'Stop'; $s = New-Object -ComObject Schedule.Service; \
         $s.Connect(); [int]$s.GetFolder('\\').GetTask('{task_name}').State"
    )
}

/// How long one Task Scheduler call may take.
#[cfg_attr(any(test, feature = "test-no-tasks"), allow(dead_code))]
const CALL_LIMIT: Duration = Duration::from_secs(30);

/// Every Task Scheduler call goes through here. A test build never makes one:
/// its updates and role changes would create real SYSTEM tasks on the computer
/// that runs the tests, also (and most of all) when the code under test is
/// wrong. It notes the call and answers as if it could not run.
#[cfg(not(any(test, feature = "test-no-tasks")))]
fn run_tool<S: AsRef<std::ffi::OsStr>>(
    program: &str,
    args: &[S],
) -> std::io::Result<std::process::Output> {
    let mut command = std::process::Command::new(program);
    command.args(args);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no window
    output_within(command, CALL_LIMIT)
}

#[cfg(any(test, feature = "test-no-tasks"))]
fn run_tool<S: AsRef<std::ffi::OsStr>>(
    program: &str,
    args: &[S],
) -> std::io::Result<std::process::Output> {
    let mut line = program.to_string();
    for arg in args {
        line.push(' ');
        line.push_str(&arg.as_ref().to_string_lossy());
    }
    NOT_MADE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(line);
    Err(std::io::Error::other(
        "a test build does not use Task Scheduler",
    ))
}

pub(crate) fn schtasks<S: AsRef<std::ffi::OsStr>>(
    args: &[S],
) -> std::io::Result<std::process::Output> {
    run_tool("schtasks", args)
}

/// Like `Command::output`, but a program still running after `limit` is ended
/// and the answer is `TimedOut`: nothing is known about what it did. The
/// programs run here print a few lines, so their pipes cannot fill up.
#[cfg_attr(any(test, feature = "test-no-tasks"), allow(dead_code))]
fn output_within(
    mut command: std::process::Command,
    limit: Duration,
) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = std::time::Instant::now() + limit;
    while child.try_wait()?.is_none() {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output()
}

#[cfg(any(test, feature = "test-no-tasks"))]
static NOT_MADE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The Task Scheduler calls a test build was asked for.
#[cfg(any(test, feature = "test-no-tasks"))]
pub fn task_calls_not_made() -> Vec<String> {
    NOT_MADE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Ask Task Scheduler whether the update task has started. `/Run` only asks
/// for the task to start, so poll until it shows a running status.
pub(crate) fn wait_for_task_start(task_name: &str) -> bool {
    // The loop asks again every half second; log the first failure only so a
    // persistent error does not flood the log.
    let mut logged_failure = false;
    let ask = || {
        let script = state_query(task_name);
        let query = run_tool(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-Command", &script],
        );
        match query {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                return task_state(&text).map(str::to_string);
            }
            Ok(out) => {
                if !logged_failure {
                    log_schtasks_failure("query", &out);
                    logged_failure = true;
                }
            }
            Err(err) => {
                if !logged_failure {
                    tracing::warn!(action = "query", error = %err, "schtasks could not run");
                    logged_failure = true;
                }
            }
        }
        None
    };
    poll_task_start(ask, START_WAIT, START_POLL)
}

/// `ask` gives the task's status, or nothing when Windows did not answer.
///
/// Callers ask only after Windows accepted `/Run`. If it then answers no status
/// question at all, the task counts as started: that is all that is known, and
/// the other guess loses more. Were the old "Go back" record put back after an
/// update that did run, going back would skip a version and restore an older
/// backup. The task is deleted as after a seen start: left in place, its timer
/// would run the installer a second time a few minutes later.
fn poll_task_start(
    mut ask: impl FnMut() -> Option<String>,
    wait: Duration,
    poll: Duration,
) -> bool {
    let deadline = std::time::Instant::now() + wait;
    let mut answered = false;
    loop {
        let status = ask();
        answered |= status.is_some();
        if task_started(status.as_deref()) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            if !answered {
                tracing::warn!("Windows accepted the start but gave no task status");
            }
            return !answered;
        }
        std::thread::sleep(poll);
    }
}

/// The file the hub writes to ask the root-owned trigger to install.
pub const INSTALL_REQUEST_FILE: &str = "install-request.json";
/// The file the root script writes to say how the install is going.
pub const INSTALL_RESULT_FILE: &str = "install-result.json";

#[derive(Debug, Serialize)]
struct InstallRequest<'a> {
    file: &'a str,
    sha256: &'a str,
    version: &'a str,
    requested_at: String,
}

/// Where the root script writes its result (a root-owned folder the hub can
/// read but not change).
fn install_status_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/var/run/towncompute-update")
    } else {
        PathBuf::from("/run/towncompute-update")
    }
}

fn trigger_script_path() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/usr/local/towncompute/bin/towncompute-apply-update")
    } else {
        PathBuf::from("/opt/towncompute/bin/towncompute-apply-update")
    }
}

/// The trigger unit files this system uses; any one present counts.
fn trigger_unit_paths() -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        vec![PathBuf::from(
            "/Library/LaunchDaemons/org.towncompute.update.plist",
        )]
    } else {
        vec![
            PathBuf::from("/lib/systemd/system/towncompute-update.path"),
            PathBuf::from("/usr/lib/systemd/system/towncompute-update.path"),
            PathBuf::from("/etc/systemd/system/towncompute-update.path"),
        ]
    }
}

/// True when the root script and its trigger unit are both installed. Older
/// installs have neither and fall back to the manual command.
pub fn trigger_installed(script: &Path, units: &[PathBuf]) -> bool {
    script.is_file() && units.iter().any(|unit| unit.is_file())
}

/// Write the install request next to the downloaded file. The root script
/// treats everything in it as a hint. It is written to a temporary name and
/// renamed, so the trigger never sees half a file.
pub fn write_install_request(
    dir: &Path,
    file: &str,
    sha256: &str,
    version: &str,
) -> Result<PathBuf, String> {
    let file = safe_file_name(file)?;
    let request = InstallRequest {
        file: &file,
        sha256,
        version,
        requested_at: Utc::now().to_rfc3339(),
    };
    let text = serde_json::to_string_pretty(&request)
        .map_err(|_| "The update request could not be written.".to_string())?;
    let final_path = dir.join(INSTALL_REQUEST_FILE);
    let temp_path = dir.join(format!("{INSTALL_REQUEST_FILE}.tmp"));
    std::fs::write(&temp_path, text + "\n").map_err(|err| {
        tracing::warn!(error = %err, "install request could not be written");
        "TownCompute could not write the update request.".to_string()
    })?;
    std::fs::rename(&temp_path, &final_path).map_err(|err| {
        tracing::warn!(error = %err, "install request could not be renamed");
        "TownCompute could not write the update request.".to_string()
    })?;
    Ok(final_path)
}

/// How a Linux or macOS install started from the dashboard is going.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InstallProgress {
    /// `waiting` (asked, not picked up yet), `running`, `done` or `failed`.
    pub state: String,
    pub message: String,
    #[serde(default)]
    pub version: String,
}

/// Written by the Windows installer (towncompute.iss) when its setup step
/// fails; the next run that succeeds removes it.
pub const SETUP_FAILED_FILE: &str = "setup-failed.txt";

fn read_setup_failure(data_dir: &Path) -> Option<InstallProgress> {
    data_dir
        .join(SETUP_FAILED_FILE)
        .is_file()
        .then(|| InstallProgress {
            state: "failed".into(),
            message: "The last update copied its files, but its setup step failed, so parts of \
                      TownCompute may not work. Run the installer again on this computer. The \
                      reason is in TownCompute-configure.log in the ProgramData folder."
                .into(),
            version: String::new(),
        })
}

/// Read the progress: a request still sitting in the updates folder means
/// `waiting`; otherwise the root script's result file, when there is one.
pub fn read_install_progress(status_dir: &Path, updates: &Path) -> Option<InstallProgress> {
    // A request or a `running` result older than these is stale (the trigger
    // never picked it up, or the root script was killed): ignore it so the
    // button is not locked for ever.
    let request = updates.join(INSTALL_REQUEST_FILE);
    if request.exists() && younger_than(&request, WAITING_MAX_AGE) {
        return Some(InstallProgress {
            state: "waiting".into(),
            message: "The update is about to start.".into(),
            version: String::new(),
        });
    }
    let result = status_dir.join(INSTALL_RESULT_FILE);
    let text = std::fs::read_to_string(&result).ok()?;
    let progress: InstallProgress = serde_json::from_str(&text).ok()?;
    match progress.state.as_str() {
        "running" if !younger_than(&result, RUNNING_MAX_AGE) => None,
        "running" | "done" | "failed" => Some(progress),
        _ => None,
    }
}

const WAITING_MAX_AGE: Duration = Duration::from_secs(10 * 60);
const RUNNING_MAX_AGE: Duration = Duration::from_secs(45 * 60);

/// True when the file was changed less than `max` ago.
fn younger_than(path: &Path, max: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .map(|age| age < max)
        .unwrap_or(true)
}

/// `POST /admin/updates/install` (admin session): start the downloaded
/// installer. Windows runs it through Task Scheduler; Linux and macOS leave a
/// request for the root-owned trigger (or, on an older install with no trigger,
/// get the one command to run).
pub async fn install(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<InstallResult>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let guard = UpdateGuard::take(&updates_dir(&state.data_dir))?;
    to_the_end(guard, run_install(state)).await
}

async fn run_install(state: AppState) -> Result<Json<InstallResult>, AppError> {
    let Some(path) = downloaded_installer(&state.data_dir) else {
        return Err(AppError::PlainBadRequest(
            "No update is downloaded yet. Press Download first.".into(),
        ));
    };
    // Verify the file that will run is the one that passed the checksum at
    // download time; a replaced or edited .exe is refused (COR-15).
    let dir = updates_dir(&state.data_dir);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            AppError::PlainBadRequest("The downloaded file name is not valid.".into())
        })?;
    let Some(verified) = read_verified(&dir, file_name) else {
        return Err(AppError::PlainBadRequest(
            "The downloaded update has no checksum record. Press Download again.".into(),
        ));
    };
    let actual = verify_installer(
        &path,
        &verified.sha256,
        &verified.version,
        "The downloaded update no longer matches its checksum, so it was not started. Press Download again.",
    )
    .await?;

    if cfg!(windows) {
        // Keep the previous installer and take the pre-update backup before
        // the installer is scheduled; "Go back" needs both.
        let before: Option<RollbackRow> = sqlx::query_as(ROLLBACK_ROW)
            .fetch_optional(&state.pool)
            .await?;
        prepare_for_update(&state, &path).await?;
        let started = async {
            // The backup can take minutes: check again, directly before the task
            // that runs the file.
            verify_installer(
                &path,
                &verified.sha256,
                &verified.version,
                "The downloaded update no longer matches its checksum, so it was not started. Press Download again.",
            )
            .await?;
            let time = (chrono::Local::now() + chrono::Duration::minutes(5))
                .format("%H:%M")
                .to_string();
            // Name the installer log after the version being installed, so two
            // updates on the same day leave two logs.
            let version = latest_version(&state.pool)
                .await
                .unwrap_or_else(current_version);
            let log_path = updates_dir(&state.data_dir)
                .join(format!("install-{}.log", version_for_file(&version)));
            let (create, run) = install_task_args(&path, &time, &log_path);
            off_thread(move || -> Result<(), AppError> {
                let created = schtasks(&create);
                match created {
                    Ok(out) if out.status.success() => {}
                    Ok(out) => {
                        log_schtasks_failure("create", &out);
                        return Err(AppError::PlainBadRequest(format!(
                            "Windows could not schedule the update. Open the downloaded file by hand.{}",
                            windows_said(&out)
                        )));
                    }
                    Err(err) => {
                        tracing::warn!(action = "create", error = %err, "schtasks could not run");
                        if err.kind() == std::io::ErrorKind::TimedOut {
                            let _ = schtasks(&["/Delete", "/TN", "TownComputeUpdate", "/F"]);
                        }
                        return Err(AppError::PlainBadRequest(
                            "Windows could not schedule the update. Open the downloaded file by hand."
                                .into(),
                        ));
                    }
                }
                let started = schtasks(&run);
                let mut said = String::new();
                let start_ok = match started {
                    Ok(out) if out.status.success() => true,
                    Ok(out) => {
                        log_schtasks_failure("run", &out);
                        said = windows_said(&out);
                        false
                    }
                    Err(err) => {
                        tracing::warn!(action = "run", error = %err, "schtasks could not run");
                        // No answer in time says nothing either way: ask for the state.
                        err.kind() == std::io::ErrorKind::TimedOut
                    }
                };
                // `/Run` only asks Task Scheduler to start the task. Wait until it
                // reports the task running; deleting it too soon stops the installer
                // before it ever starts.
                let running = start_ok && wait_for_task_start("TownComputeUpdate");
                // The task is one-time; remove it so it cannot run again later.
                let _ = schtasks(&["/Delete", "/TN", "TownComputeUpdate", "/F"]);
                if !running {
                    return Err(AppError::PlainBadRequest(format!(
                        "Windows could not start the update. Open the downloaded file by hand.{said}"
                    )));
                }
                Ok(())
            })
            .await??;
            Ok::<(), AppError>(())
        }
        .await;
        if let Err(error) = started {
            // No update started: "Go back" stays as it was.
            restore_rollback_row(&state.pool, before.unwrap_or_default()).await?;
            return Err(error);
        }
        return Ok(Json(InstallResult {
            state: "starting".into(),
            message: "TownCompute will stop for about a minute while it updates. Members' chats in progress will stop.".into(),
            command: None,
        }));
    }

    // Linux and macOS: the service has no root rights. When the root-owned
    // trigger is installed, leave it a request; it checks the file again and
    // installs. Older installs have no trigger and get the manual command.
    if trigger_installed(&trigger_script_path(), &trigger_unit_paths()) {
        let version = latest_version(&state.pool)
            .await
            .unwrap_or_else(current_version);
        refuse_while_installing(&install_status_dir(), &dir)?;
        write_install_request(&dir, file_name, &actual, &version)
            .map_err(AppError::PlainBadRequest)?;
        return Ok(Json(InstallResult {
            state: "started".into(),
            message: "TownCompute will stop for about a minute while it updates. Members' chats in progress will stop.".into(),
            command: None,
        }));
    }

    let command = if cfg!(target_os = "macos") {
        format!("sudo installer -pkg \"{}\" -target /", path.display())
    } else {
        format!("sudo dpkg -i \"{}\"", path.display())
    };
    Ok(Json(InstallResult {
        state: "manual".into(),
        message: "Run this command in a terminal to install the update.".into(),
        command: Some(command),
    }))
}

/// The command line the rollback task runs. It goes in a small `.cmd` file
/// because schtasks refuses a `/TR` value longer than 261 characters, and the
/// full PowerShell command with real install and backup paths is longer.
pub fn rollback_command_line(
    script: &Path,
    install_dir: &Path,
    installer: &Path,
    backup: &Path,
    sha256: &str,
    version: &str,
) -> String {
    let written = |path: &Path| path.display().to_string().replace('%', "%%");
    format!(
        "powershell.exe -NoProfile -ExecutionPolicy Bypass -File \"{}\" \
         -InstallDir \"{}\" -InstallerPath \"{}\" -BackupFile \"{}\" -InstallerSha256 \"{}\" \
         -PreviousVersion \"{}\"",
        written(script),
        written(install_dir),
        written(installer),
        written(backup),
        sha256,
        version.replace('%', "%%")
    )
}

/// The scheduled-task arguments for going back. The task runs the small
/// `.cmd` file written beside the updates, so `/TR` holds only that short
/// path. PowerShell runs the shipped script, which stops the hub, restores
/// the pre-update backup and runs the previous installer silently.
pub fn rollback_task_args(cmd_file: &Path, time: &str) -> (Vec<String>, Vec<String>) {
    let create = vec![
        "/Create".to_string(),
        "/TN".to_string(),
        "TownComputeRollback".to_string(),
        "/TR".to_string(),
        format!("\"{}\"", cmd_file.display()),
        "/SC".to_string(),
        "ONCE".to_string(),
        "/ST".to_string(),
        time.to_string(),
        "/RL".to_string(),
        "HIGHEST".to_string(),
        "/RU".to_string(),
        "SYSTEM".to_string(),
        "/F".to_string(),
    ];
    let run = vec![
        "/Run".to_string(),
        "/TN".to_string(),
        "TownComputeRollback".to_string(),
    ];
    (create, run)
}

/// The install folder the service runs from (`<install>\service\...exe`).
fn install_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.parent()?.parent().map(Path::to_path_buf)
}

/// `POST /admin/updates/revert` (admin session): reinstall the previous
/// version and restore the backup taken just before that update. Windows only;
/// the admin has already confirmed that changes since the backup are lost.
pub async fn revert(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Json<InstallResult>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let guard = UpdateGuard::take(&updates_dir(&state.data_dir))?;
    to_the_end(guard, run_revert(state)).await
}

async fn run_revert(state: AppState) -> Result<Json<InstallResult>, AppError> {
    if !cfg!(windows) {
        return Err(AppError::PlainBadRequest(
            "Going back is only available on Windows for now.".into(),
        ));
    }
    let row: Option<RollbackRow> = sqlx::query_as(ROLLBACK_ROW)
        .fetch_optional(&state.pool)
        .await?;
    let row = row.unwrap_or_default();

    let version = row.previous_version.ok_or_else(|| {
        AppError::PlainBadRequest(
            "There is no previous version to go back to. Nothing was changed.".into(),
        )
    })?;
    let installer = row.previous_installer.ok_or_else(|| {
        AppError::PlainBadRequest(
            "The previous version's installer was not kept, so there is nothing to reinstall. \
             Nothing was changed."
                .into(),
        )
    })?;
    let hash = row.previous_installer_sha256.ok_or_else(|| {
        AppError::PlainBadRequest(
            "The previous installer has no checksum record, so it will not be started. \
             Nothing was changed."
                .into(),
        )
    })?;
    let installer_path = PathBuf::from(&installer);
    if !installer_path.is_file() {
        return Err(AppError::PlainBadRequest(
            "The previous installer is no longer on this computer, so there is nothing to \
             reinstall. Nothing was changed."
                .into(),
        ));
    }
    // Verify the previous installer is the file that passed its checksum at
    // download time, and ours; a replaced or edited .exe is refused.
    verify_installer(
        &installer_path,
        &hash,
        &version,
        "The previous installer no longer matches its checksum, so it was not started. \
         Nothing was changed.",
    )
    .await?;

    let backup_id = row.pre_update_backup_id.ok_or_else(|| {
        AppError::PlainBadRequest(
            "There is no backup from before the update, so the database cannot be put back. \
             Going back was not started."
                .into(),
        )
    })?;
    let backup_path = crate::backups::path_for(&state.pool, backup_id)
        .await
        .map_err(|error| {
            AppError::PlainBadRequest(format!(
                "The backup taken before the update cannot be used: {error}. \
                 Going back was not started."
            ))
        })?;

    let install_dir = install_dir().ok_or_else(|| {
        AppError::PlainBadRequest(
            "TownCompute cannot find its install folder, so going back was not started.".into(),
        )
    })?;
    let script = install_dir.join("scripts").join("update-rollback.ps1");
    if !script.is_file() {
        return Err(AppError::PlainBadRequest(
            "The going-back script is missing. Install the update again, then try. \
             Nothing was changed."
                .into(),
        ));
    }

    let time = (chrono::Local::now() + chrono::Duration::minutes(5))
        .format("%H:%M")
        .to_string();
    // schtasks limits `/TR` to 261 characters; the whole PowerShell command
    // does not fit with real paths, so it goes in a small script file and the
    // task runs that file.
    let cmd_file = updates_dir(&state.data_dir).join("go-back.cmd");
    let cmd_text = format!(
        "@echo off\r\n{}\r\n",
        rollback_command_line(
            &script,
            &install_dir,
            &installer_path,
            &backup_path,
            &hash,
            &version
        )
    );
    if let Err(error) = std::fs::write(&cmd_file, cmd_text) {
        tracing::warn!(action = "write rollback script", error = %error, "rollback script could not be written");
        return Err(AppError::PlainBadRequest(format!(
            "Going back was not started and nothing was changed: the rollback script could \
             not be written ({error})."
        )));
    }
    let (create, run) = rollback_task_args(&cmd_file, &time);
    off_thread(move || -> Result<(), AppError> {
        let created = schtasks(&create);
        match created {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                log_schtasks_failure("create rollback", &out);
                return Err(AppError::PlainBadRequest(format!(
                    "Windows could not schedule going back.{}",
                    windows_said(&out)
                )));
            }
            Err(err) => {
                tracing::warn!(action = "create rollback", error = %err, "schtasks could not run");
                if err.kind() == std::io::ErrorKind::TimedOut {
                    let _ = schtasks(&["/Delete", "/TN", "TownComputeRollback", "/F"]);
                }
                return Err(AppError::PlainBadRequest(
                    "Windows could not schedule going back.".into(),
                ));
            }
        }
        let started = schtasks(&run);
        let mut said = String::new();
        let start_ok = match started {
            Ok(out) if out.status.success() => true,
            Ok(out) => {
                log_schtasks_failure("run rollback", &out);
                said = windows_said(&out);
                false
            }
            Err(err) => {
                tracing::warn!(action = "run rollback", error = %err, "schtasks could not run");
                // No answer in time says nothing either way: ask for the state.
                err.kind() == std::io::ErrorKind::TimedOut
            }
        };
        let running = start_ok && wait_for_task_start("TownComputeRollback");
        // One-time task; remove it so it cannot run again later.
        let _ = schtasks(&["/Delete", "/TN", "TownComputeRollback", "/F"]);
        if !running {
            return Err(AppError::PlainBadRequest(format!(
                "Windows could not start going back.{said}"
            )));
        }
        Ok(())
    })
    .await??;
    Ok(Json(InstallResult {
        state: "starting".into(),
        message: format!(
            "TownCompute will stop for a few minutes and go back to version {version}. \
             The database goes back to the backup taken before that update, so chats and \
             other changes made since then are lost."
        ),
        command: None,
    }))
}

/// Check once, after the service has settled, then once a day. Never downloads
/// or installs anything.
pub async fn run_scheduler(state: AppState) {
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        let row: Option<(bool, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT update_check_enabled, update_last_checked_at FROM org_settings WHERE id",
        )
        .fetch_optional(&state.pool)
        .await
        .unwrap_or(None);
        let (enabled, last_checked) = row.unwrap_or((true, None));
        // A restart does not cause an extra check: once a day means once in
        // any 24 hours, however often the service starts.
        let due = last_checked
            .map(|last| (Utc::now() - last).num_seconds() >= 24 * 3600)
            .unwrap_or(true);
        if enabled && due {
            let last = check_now(&state).await;
            tracing::info!(state = %last.state, "update check finished");
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

/// A small JSON row the tests use to confirm what was saved.
pub fn outcome_json(outcome: &CheckOutcome) -> Value {
    json!({
        "state": outcome.state,
        "current": outcome.current,
        "latest": outcome.latest,
        "notes_url": outcome.notes_url,
        "message": outcome.message,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        first_error_line, install_task_args, output_within, poll_task_start, release_after,
        rollback_command_line, rollback_task_args, saved_check_now, task_started, task_state,
        to_the_end, version_for_file, InstallResult, UpdateGuard, STATE_AVAILABLE, STATE_ERROR,
        STATE_NEVER, STATE_NO_RELEASES, STATE_UP_TO_DATE,
    };
    use axum::Json;
    use std::path::Path;
    use std::time::Duration;

    const LONG_INSTALL: &str = r"C:\Program Files\TownCompute";
    const LONG_INSTALLER: &str =
        r"C:\ProgramData\TownCompute\data\updates\TownCompute-Setup-0.1.12-rc3.exe";
    const LONG_BACKUP: &str = r"D:\TownCompute Backups\towncompute-20261207-170046.dump";
    const LONG_LOG: &str = r"C:\ProgramData\TownCompute\data\updates\install-0.1.12-rc3.log";

    fn task_arg(args: &[String], name: &str) -> String {
        let at = args
            .iter()
            .position(|arg| arg == name)
            .unwrap_or_else(|| panic!("{name} in the arguments"));
        args[at + 1].clone()
    }

    /// A release names its files; only a plain name may reach the disk.
    #[test]
    fn only_plain_release_file_names_are_used() {
        for good in [
            "TownCompute-Setup-0.1.15.exe",
            "towncompute_0.1.15_amd64.deb",
            "TownCompute-0.1.15-arm64.pkg",
            "SHA256SUMS.txt",
            "SHA256SUMS.txt.sig",
            "console.exe",
        ] {
            assert_eq!(super::safe_file_name(good).as_deref(), Ok(good));
        }
        for bad in [
            "",
            ".",
            "..",
            ".hidden.exe",
            "a.exe.",
            "a.exe ",
            " a.exe",
            "a b.exe",
            "C:name",
            "name:stream",
            "dir/a.exe",
            "dir\\a.exe",
            "CON",
            "nul.exe",
            "Com1.exe",
            "lpt9.tar.deb",
            "AUX",
            "prn.pkg",
            "a\n.exe",
            "a*.exe",
            "caf\u{e9}.exe",
        ] {
            assert!(super::safe_file_name(bad).is_err(), "should refuse {bad:?}");
        }
    }

    /// The check of a large file must not stop the other requests.
    #[tokio::test]
    async fn the_installer_check_leaves_the_thread_free() {
        let path = std::env::temp_dir().join(format!("tc-verify-{}", uuid::Uuid::new_v4()));
        std::fs::write(&path, vec![0u8; 16 * 1024 * 1024]).unwrap();
        let ticks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = ticks.clone();
        let ticker = tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        });
        let result = super::verify_installer(&path, "0000", "0.0.0", "changed").await;
        let during = ticks.load(std::sync::atomic::Ordering::SeqCst);
        ticker.abort();
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
        assert!(during > 0, "nothing else ran while the file was checked");
    }

    #[test]
    fn a_waiting_install_keeps_the_updates_folder() {
        let dir = std::env::temp_dir().join(format!("tc-wait-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(super::refuse_while_installing(&dir, &dir).is_ok());
        std::fs::write(dir.join(super::INSTALL_REQUEST_FILE), "{}").unwrap();
        assert!(super::refuse_while_installing(&dir, &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A write error can be reported only at the flush (a full disk).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_download_that_cannot_be_written_is_an_error() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("installer"))
            .mount(&server)
            .await;
        let result = super::download_to(
            &reqwest::Client::new(),
            &server.uri(),
            Path::new("/dev/full"),
        )
        .await;
        assert!(result.is_err(), "a short file must not count as downloaded");
    }

    #[test]
    fn rollback_task_command_fits_the_schtasks_limit() {
        let cmd_file = Path::new(r"C:\ProgramData\TownCompute\data\updates\go-back.cmd");
        let (create, run) = rollback_task_args(cmd_file, "14:05");
        let tr = task_arg(&create, "/TR");
        assert!(
            tr.chars().count() <= 261,
            "/TR must be at most 261 characters, was {}: {tr}",
            tr.chars().count()
        );
        assert_eq!(
            tr,
            r#""C:\ProgramData\TownCompute\data\updates\go-back.cmd""#
        );
        assert_eq!(run, vec!["/Run", "/TN", "TownComputeRollback"]);
        assert_eq!(task_arg(&create, "/SC"), "ONCE");
        assert_eq!(task_arg(&create, "/RL"), "HIGHEST");
        assert_eq!(task_arg(&create, "/RU"), "SYSTEM");
    }

    #[test]
    fn rollback_script_holds_the_quoted_command() {
        let line = rollback_command_line(
            Path::new(r"C:\Program Files\TownCompute\scripts\update-rollback.ps1"),
            Path::new(LONG_INSTALL),
            Path::new(LONG_INSTALLER),
            Path::new(LONG_BACKUP),
            "0123abcd",
            "0.1.15",
        );
        let odd = Path::new(r"D:\100%TEMP%\a.exe");
        let doubled = rollback_command_line(odd, odd, odd, odd, "0123abcd", "0.1.15");
        assert_eq!(
            doubled.matches(r"D:\100%%TEMP%%\a.exe").count(),
            4,
            "{doubled}"
        );
        assert!(line.contains(r#"-InstallerSha256 "0123abcd""#), "{line}");
        assert!(
            line.contains(r#"-File "C:\Program Files\TownCompute\scripts\update-rollback.ps1""#),
            "{line}"
        );
        assert!(
            line.contains(&format!(r#"-InstallDir "{LONG_INSTALL}""#)),
            "{line}"
        );
        assert!(
            line.contains(&format!(r#"-InstallerPath "{LONG_INSTALLER}""#)),
            "{line}"
        );
        assert!(
            line.contains(&format!(r#"-BackupFile "{LONG_BACKUP}""#)),
            "{line}"
        );
        assert!(line.starts_with("powershell.exe -NoProfile -ExecutionPolicy Bypass -File "));
    }

    #[test]
    fn install_task_command_fits_the_schtasks_limit() {
        let (create, _) =
            install_task_args(Path::new(LONG_INSTALLER), "14:05", Path::new(LONG_LOG));
        let tr = task_arg(&create, "/TR");
        assert!(
            tr.chars().count() <= 261,
            "/TR must be at most 261 characters, was {}: {tr}",
            tr.chars().count()
        );
    }

    #[test]
    fn create_task_names_system_as_the_account() {
        let (create, run) = install_task_args(
            Path::new(r"C:\Updates\TownCompute.exe"),
            "14:05",
            Path::new(r"C:\ProgramData\TownCompute\data\updates\install-0.1.4.log"),
        );
        let ru = create
            .iter()
            .position(|arg| arg == "/RU")
            .expect("/RU in the create arguments");
        assert_eq!(create[ru + 1], "SYSTEM", "the task must run as SYSTEM");
        assert!(create.iter().any(|arg| arg == "/RL"));
        assert!(
            create.windows(2).any(|pair| pair == ["/RL", "HIGHEST"]),
            "/RL HIGHEST must stay"
        );
        assert_eq!(run, vec!["/Run", "/TN", "TownComputeUpdate"]);
    }

    #[test]
    fn create_task_writes_the_installer_log() {
        let (create, _) = install_task_args(
            Path::new(r"C:\Updates\TownCompute.exe"),
            "14:05",
            Path::new(r"C:\ProgramData\TownCompute\data\updates\install-0.1.4.log"),
        );
        let tr = create
            .iter()
            .position(|arg| arg == "/TR")
            .expect("/TR in the create arguments");
        let command = &create[tr + 1];
        assert!(
            command
                .ends_with(r#"/LOG="C:\ProgramData\TownCompute\data\updates\install-0.1.4.log""#),
            "/LOG with the quoted data-dir path must be in the task command: {command}"
        );
        assert!(
            command.contains("/VERYSILENT"),
            "the silent flags must stay: {command}"
        );
    }

    #[test]
    fn a_saved_available_ends_when_that_version_runs() {
        let check = |state: &str, latest: Option<&str>, current: &str| {
            saved_check_now(Some(state.into()), latest, Some("words".into()), current)
        };
        let done = (STATE_UP_TO_DATE.to_string(), None);
        let kept = |state: &str| (state.to_string(), Some("words".to_string()));

        assert_eq!(check(STATE_AVAILABLE, Some("0.1.12"), "0.1.12"), done);
        assert_eq!(check(STATE_AVAILABLE, Some("v0.1.12"), "0.1.12"), done);
        // As text "0.1.9" is later than "0.1.12"; as a version it is older.
        assert_eq!(check(STATE_AVAILABLE, Some("0.1.9"), "0.1.12"), done);
        assert_eq!(
            check(STATE_AVAILABLE, Some("0.1.12"), "0.1.9"),
            kept(STATE_AVAILABLE)
        );
        // A test build of the same version is still older than the release.
        assert_eq!(
            check(STATE_AVAILABLE, Some("0.1.12"), "0.1.12-rc1"),
            kept(STATE_AVAILABLE)
        );
        // Nothing to compare with, or not an "available": left as saved.
        assert_eq!(
            check(STATE_AVAILABLE, None, "0.1.12"),
            kept(STATE_AVAILABLE)
        );
        for state in [STATE_ERROR, STATE_NO_RELEASES] {
            assert_eq!(check(state, None, "0.1.12"), kept(state));
        }
        assert_eq!(
            saved_check_now(None, None, None, "0.1.12"),
            (STATE_NEVER.to_string(), None)
        );
    }

    #[test]
    fn version_names_a_log_without_path_characters() {
        assert_eq!(version_for_file("0.1.4"), "0.1.4");
        assert_eq!(version_for_file("v0.1.4-rc1"), "0.1.4-rc1");
        assert_eq!(version_for_file("1.2/../../x"), "1.2_.._.._x");
        assert_eq!(version_for_file(""), "update");
    }

    #[test]
    fn error_line_prefers_stderr_and_skips_blank_lines() {
        assert_eq!(
            first_error_line("on stdout", "\r\nERROR: No mapping\r\n(16,8):UserId:\r\n"),
            Some("ERROR: No mapping")
        );
        assert_eq!(
            first_error_line("\r\nERROR: on stdout\r\n", ""),
            Some("ERROR: on stdout")
        );
        assert_eq!(first_error_line("", ""), None);
    }

    /// A new direct call would get past the test switch.
    #[test]
    fn only_one_place_runs_schtasks() {
        let direct = concat!("Command::new(\"", "schtasks");
        let count: usize = [
            include_str!("updates.rs"),
            include_str!("role.rs"),
            include_str!("helper_agent.rs"),
        ]
        .iter()
        .map(|source| source.matches(direct).count())
        .sum();
        assert_eq!(count, 0);
    }

    #[test]
    fn a_task_that_stays_ready_did_not_start() {
        let none = Duration::ZERO;
        assert!(!poll_task_start(|| Some("3".into()), none, none));
        assert!(poll_task_start(|| Some("4".into()), none, none));
        // One answer is knowledge, also when the other questions fail.
        let mut answers = vec![None, Some("3".to_string()), None].into_iter();
        let ask = || answers.next().flatten();
        let wait = Duration::from_millis(30);
        assert!(!poll_task_start(ask, wait, Duration::from_millis(5)));
    }

    #[test]
    fn a_start_that_cannot_be_asked_about_counts_as_started() {
        // Windows accepted the start; only the status question fails.
        assert!(poll_task_start(|| None, Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn the_state_query_asks_for_the_number() {
        assert_eq!(
            super::state_query("TownComputeUpdate"),
            "$ErrorActionPreference = 'Stop'; $s = New-Object -ComObject Schedule.Service; \
             $s.Connect(); [int]$s.GetFolder('\\').GetTask('TownComputeUpdate').State"
        );
    }

    #[test]
    fn only_queued_and_running_count_as_started() {
        assert_eq!(task_state("4\r\n"), Some("4"));
        assert_eq!(task_state("Wird ausgef\u{fc}hrt"), None);
        assert_eq!(task_state(""), None);
        assert!(task_started(Some("2")) && task_started(Some("4")));
        for idle in ["0", "1", "3"] {
            assert!(!task_started(Some(idle)));
        }
        assert!(!task_started(None));
    }

    #[test]
    fn a_program_that_does_not_end_is_ended_after_the_limit() {
        let mut command = std::process::Command::new(if cfg!(windows) { "ping" } else { "sleep" });
        command.args(if cfg!(windows) {
            vec!["-n", "30", "127.0.0.1"]
        } else {
            vec!["30"]
        });
        let began = std::time::Instant::now();
        let error = output_within(command, Duration::from_millis(200)).expect_err("too slow");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(began.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn a_started_install_keeps_others_out() {
        let answer = |state: &str| {
            Json(InstallResult {
                state: state.into(),
                message: String::new(),
                command: None,
            })
        };
        let dir = std::env::temp_dir().join(format!("tc-guard-{}", uuid::Uuid::new_v4()));
        let guard = UpdateGuard::take(&dir).expect("free");
        let done = answer("starting");
        assert!(to_the_end(guard, async move { Ok(done) }).await.is_ok());
        assert!(UpdateGuard::take(&dir).is_err(), "still held");

        let other = dir.join("other");
        let guard = UpdateGuard::take(&other).expect("free");
        let done = answer("command");
        assert!(to_the_end(guard, async move { Ok(done) }).await.is_ok());
        assert!(UpdateGuard::take(&other).is_ok(), "nothing was started");

        let guard = UpdateGuard::take(&other).expect("free");
        release_after(guard, Duration::from_millis(10)).await;
        assert!(UpdateGuard::take(&other).is_ok(), "the time is up");
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tc-updates-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn install_request_holds_the_file_name_and_checksum() {
        let dir = scratch("request");
        let path =
            super::write_install_request(&dir, "towncompute_0.1.3_amd64.deb", "abc123", "0.1.3")
                .unwrap();
        assert_eq!(path, dir.join("install-request.json"));
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["file"], "towncompute_0.1.3_amd64.deb");
        assert_eq!(value["sha256"], "abc123");
        assert_eq!(value["version"], "0.1.3");
        // No temporary file is left behind.
        assert!(!dir.join("install-request.json.tmp").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn install_request_refuses_a_path_in_the_file_name() {
        let dir = scratch("badname");
        assert!(super::write_install_request(&dir, "../evil.deb", "a", "1").is_err());
        assert!(super::write_install_request(&dir, "sub/evil.deb", "a", "1").is_err());
        assert!(!dir.join("install-request.json").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_trigger_falls_back_to_manual() {
        let dir = scratch("trigger");
        let script = dir.join("towncompute-apply-update");
        let unit = dir.join("towncompute-update.path");
        let units = vec![unit.clone()];
        assert!(!super::trigger_installed(&script, &units));
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        // The script alone is not enough: the unit must be there too.
        assert!(!super::trigger_installed(&script, &units));
        std::fs::write(&unit, "[Path]\n").unwrap();
        assert!(super::trigger_installed(&script, &units));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stale_request_and_stale_running_result_are_ignored() {
        let updates = scratch("stale-up");
        let status = scratch("stale-st");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 60 * 60);
        let request = updates.join("install-request.json");
        std::fs::write(&request, "{}").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&request)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(super::read_install_progress(&status, &updates), None);
        let result = status.join("install-result.json");
        std::fs::write(
            &result,
            r#"{"state":"running","message":"x","version":"1"}"#,
        )
        .unwrap();
        assert_eq!(
            super::read_install_progress(&status, &updates)
                .unwrap()
                .state,
            "running"
        );
        std::fs::File::options()
            .write(true)
            .open(&result)
            .unwrap()
            .set_modified(old)
            .unwrap();
        std::fs::remove_file(&request).unwrap();
        assert_eq!(super::read_install_progress(&status, &updates), None);
        std::fs::write(&result, r#"{"state":"failed","message":"x","version":"1"}"#).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&result)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(
            super::read_install_progress(&status, &updates)
                .unwrap()
                .state,
            "failed"
        );
        std::fs::remove_dir_all(&updates).ok();
        std::fs::remove_dir_all(&status).ok();
    }

    #[test]
    fn progress_reads_a_waiting_request_then_the_result() {
        let updates = scratch("progress-up");
        let status = scratch("progress-st");
        assert_eq!(super::read_install_progress(&status, &updates), None);
        std::fs::write(updates.join("install-request.json"), "{}").unwrap();
        let waiting = super::read_install_progress(&status, &updates).unwrap();
        assert_eq!(waiting.state, "waiting");
        std::fs::remove_file(updates.join("install-request.json")).unwrap();
        std::fs::write(
            status.join("install-result.json"),
            r#"{"state":"done","message":"TownCompute 0.1.3 is installed.","version":"0.1.3"}"#,
        )
        .unwrap();
        let done = super::read_install_progress(&status, &updates).unwrap();
        assert_eq!(done.state, "done");
        assert_eq!(done.version, "0.1.3");
        std::fs::write(status.join("install-result.json"), "not json").unwrap();
        assert_eq!(super::read_install_progress(&status, &updates), None);
        std::fs::remove_dir_all(&updates).ok();
        std::fs::remove_dir_all(&status).ok();
    }

    #[test]
    fn a_signature_asset_is_never_picked_as_the_checksum_list() {
        // With SHA256SUMS.txt.sig listed first, pick_assets must still choose
        // SHA256SUMS.txt as the checksum list and never the signature.
        let release: super::Release = serde_json::from_value(serde_json::json!({
            "tag_name": "v0.2.0",
            "assets": [
                {"name": "SHA256SUMS.txt.sig", "browser_download_url": "https://example.test/sig"},
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://example.test/sums"},
                {"name": "towncompute_0.2.0_amd64.deb", "browser_download_url": "https://example.test/deb"},
                {"name": "TownCompute-Setup-0.2.0.exe", "browser_download_url": "https://example.test/exe"},
                {"name": "TownCompute-0.2.0-arm64.pkg", "browser_download_url": "https://example.test/pkg"}
            ]
        }))
        .unwrap();
        let (installer, checksums) = super::pick_assets(&release).unwrap();
        assert_eq!(checksums.name, "SHA256SUMS.txt");
        assert_ne!(installer.name, "SHA256SUMS.txt.sig");
    }

    #[test]
    fn only_a_whole_download_is_used_again() {
        use super::{kept_download, sha256_file};
        use uuid::Uuid;

        let part = std::env::temp_dir().join(format!("tc-part-{}", Uuid::new_v4()));
        std::fs::write(&part, b"whole").unwrap();
        let whole = sha256_file(&part).unwrap();
        assert_eq!(kept_download(&part, &whole), Some(5));
        std::fs::write(&part, b"who").unwrap();
        assert_eq!(kept_download(&part, &whole), None);
        std::fs::remove_file(&part).unwrap();
        assert_eq!(kept_download(&part, &whole), None);
    }
}
