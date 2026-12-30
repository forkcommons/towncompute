//! System status (redesign step R3b).
//!
//! One place answers "is everything working?" in plain words. The same checks
//! run in the background every five minutes; a part that goes to problem (or a
//! disk or backup warning) emails every active staff admin once, and a "fixed"
//! email goes out when it recovers. At most one email per part per six hours
//! while it stays bad.
//!
//! Nothing here calls a backup provider: their saved state is reported, not
//! checked live.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::Json;
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::Session;
use crate::{email, AppError, AppState};

/// How long a part may stay bad before it is emailed again.
const REPEAT_EMAIL_HOURS: i64 = 6;
/// Free space below this share of the disk is a problem.
const DISK_PROBLEM_RATIO: f64 = 0.03;
/// Free space below this share, or below the floor, is a warning.
const DISK_WARNING_RATIO: f64 = 0.10;
const DISK_WARNING_FLOOR_BYTES: u64 = 10 * 1024 * 1024 * 1024;
/// A disk that is warning or problem goes back to ok only when free space is
/// this clearly above the line, so a disk sitting near the line does not flap.
const DISK_CLEAR_RATIO_MARGIN: f64 = 0.02;
const DISK_CLEAR_FLOOR_MARGIN_BYTES: u64 = 5 * 1024 * 1024 * 1024;
/// A backup older than this many hours is a warning.
const BACKUP_STALE_HOURS: i64 = 36;
/// A certificate expiring within this many days is a warning.
const CERT_WARNING_DAYS: i64 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PartState {
    Ok,
    Warning,
    Problem,
}

impl PartState {
    pub fn as_str(self) -> &'static str {
        match self {
            PartState::Ok => "ok",
            PartState::Warning => "warning",
            PartState::Problem => "problem",
        }
    }
}

/// A place to go to fix a part, shown as a link on System status.
#[derive(Debug, Clone, Serialize)]
pub struct HealthLink {
    pub label: String,
    pub href: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthPart {
    pub key: String,
    pub name: String,
    pub state: PartState,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<HealthLink>,
}

impl HealthPart {
    fn new(
        key: &str,
        name: &str,
        state: PartState,
        message: impl Into<String>,
        detail: Option<String>,
    ) -> Self {
        Self {
            key: key.to_string(),
            name: name.to_string(),
            state,
            message: message.into(),
            detail,
            link: None,
        }
    }

    fn with_link(mut self, label: &str, href: &str) -> Self {
        self.link = Some(HealthLink {
            label: label.to_string(),
            href: href.to_string(),
        });
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthReport {
    pub overall: PartState,
    pub checked_at: DateTime<Utc>,
    pub parts: Vec<HealthPart>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AlertEventRow {
    pub id: uuid::Uuid,
    pub part: String,
    pub state: String,
    pub message: String,
    pub created_at: DateTime<Utc>,
    pub emailed: bool,
}

fn overall_of(parts: &[HealthPart]) -> PartState {
    if parts.iter().any(|part| part.state == PartState::Problem) {
        PartState::Problem
    } else if parts.iter().any(|part| part.state == PartState::Warning) {
        PartState::Warning
    } else {
        PartState::Ok
    }
}

/// Run every check and combine them into one report.
pub async fn collect(state: &AppState) -> HealthReport {
    let parts = vec![
        database_part(state).await,
        ai_part(state).await,
        email_part(state).await,
        disk_part(state).await,
        backups_part(state).await,
        https_part(state).await,
        providers_part(state).await,
    ];
    HealthReport {
        overall: overall_of(&parts),
        checked_at: Utc::now(),
        parts,
    }
}

async fn database_part(state: &AppState) -> HealthPart {
    match sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pool)
        .await
    {
        Ok(_) => HealthPart::new(
            "database",
            "Database",
            PartState::Ok,
            "The database is working.",
            None,
        ),
        Err(error) => {
            tracing::error!(%error, "health: database check failed");
            HealthPart::new(
                "database",
                "Database",
                PartState::Problem,
                "The database is not answering.",
                Some(
                    "Restart the TownCompute service. If it still fails, ask whoever installed it."
                        .into(),
                ),
            )
        }
    }
}

/// The peers connected to this hub right now, from `/cluster`.
fn connected_peer_ids(cluster: &Value) -> Vec<String> {
    cluster
        .get("connected_peers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| crate::lucid_admin::string_at(row, &["peer_id"]))
        .collect()
}

/// The AI part is ok when the member model is not on this computer but an
/// enrolled helper offers it and is connected to this hub.
fn helper_model_state(
    member_model: &str,
    offers: &HashMap<String, Vec<String>>,
    connected_peers: &[String],
) -> PartState {
    let wanted = crate::lucid_admin::strip_latest(member_model);
    let served = connected_peers.iter().any(|peer_id| {
        offers.get(peer_id).is_some_and(|models| {
            models
                .iter()
                .any(|name| crate::lucid_admin::strip_latest(name) == wanted)
        })
    });
    if served {
        PartState::Ok
    } else {
        PartState::Problem
    }
}

/// True when the member model is downloaded on this computer.
fn has_member_model(downloaded: &[String], member_model: &str) -> bool {
    let wanted = crate::lucid_admin::strip_latest(member_model);
    downloaded
        .iter()
        .any(|name| crate::lucid_admin::strip_latest(name) == wanted)
}

/// The helper offers and connected peer ids from `/cluster`, or nothing when
/// the cluster endpoint cannot be read.
async fn helper_cluster(state: &AppState) -> (HashMap<String, Vec<String>>, Vec<String>) {
    match state.lucid_admin.get(state, "/cluster").await {
        Ok(cluster) => (
            crate::lucid_control::peer_offers(Some(&cluster)),
            connected_peer_ids(&cluster),
        ),
        Err(_) => (HashMap::new(), Vec::new()),
    }
}

/// What the AI part should say, kept separate from the live checks so it can
/// be unit tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AiKind {
    /// The member model is downloaded on this computer.
    Local,
    /// A connected helper serves the member model.
    Helper,
    /// No model is downloaded on this computer and no helper serves it.
    NoModel,
    /// Models are downloaded, but not the member model, and no helper serves it.
    OtherModel,
}

fn ai_model_state(
    downloaded: &[String],
    member_model: &str,
    offers: &HashMap<String, Vec<String>>,
    connected: &[String],
) -> (PartState, AiKind) {
    if has_member_model(downloaded, member_model) {
        (PartState::Ok, AiKind::Local)
    } else if helper_model_state(member_model, offers, connected) == PartState::Ok {
        (PartState::Ok, AiKind::Helper)
    } else if downloaded.is_empty() {
        (PartState::Problem, AiKind::NoModel)
    } else {
        (PartState::Problem, AiKind::OtherModel)
    }
}

async fn ai_part(state: &AppState) -> HealthPart {
    if let Err(error) = state.lucid_admin.get(state, "/status").await {
        return HealthPart::new(
            "ai",
            "AI on this computer",
            PartState::Problem,
            error.message(),
            Some("Restart this computer or the TownCompute service.".into()),
        );
    }
    let models = match state.lucid_admin.get(state, "/models").await {
        Ok(value) => value,
        Err(error) => {
            return HealthPart::new(
                "ai",
                "AI on this computer",
                PartState::Problem,
                error.message(),
                None,
            );
        }
    };
    let downloaded = crate::lucid_admin::models_on_device(&models);
    let member_model = crate::lucid_admin::member_model(&state.pool)
        .await
        .unwrap_or_else(|| state.default_model.clone());
    // Skip the cluster check when a local model already serves members.
    let (offers, connected) = if has_member_model(&downloaded, &member_model) {
        (HashMap::new(), Vec::new())
    } else {
        helper_cluster(state).await
    };
    let (part_state, kind) = ai_model_state(&downloaded, &member_model, &offers, &connected);
    match kind {
        AiKind::Local => HealthPart::new(
            "ai",
            "AI on this computer",
            part_state,
            format!("The AI is working. Members use {member_model}."),
            None,
        ),
        AiKind::Helper => HealthPart::new(
            "ai",
            "AI on this computer",
            part_state,
            format!(
                "The AI is working. Members use {member_model}, from another computer in your group."
            ),
            None,
        ),
        AiKind::NoModel => HealthPart::new(
            "ai",
            "AI on this computer",
            part_state,
            "There is no AI model on this computer yet.",
            Some("Open Your machines and download an AI model.".into()),
        ),
        AiKind::OtherModel => HealthPart::new(
            "ai",
            "AI on this computer",
            part_state,
            format!("The AI model members use ({member_model}) is not on this computer."),
            Some("Open Your machines and choose a model that is downloaded.".into()),
        ),
    }
}

async fn email_part(state: &AppState) -> HealthPart {
    let settings = match email::Settings::load(&state.pool).await {
        Ok(settings) => settings,
        Err(error) => {
            return HealthPart::new(
                "email",
                "Email",
                PartState::Problem,
                "The email settings could not be read.",
                Some(error.to_string()),
            );
        }
    };
    if !settings.configured() {
        return HealthPart::new(
            "email",
            "Email",
            PartState::Warning,
            "Email is not set up.",
            Some("Add a mail server and a from address in Settings so alerts and invites can be emailed.".into()),
        );
    }
    type LastEmail = (Option<DateTime<Utc>>, Option<String>, Option<DateTime<Utc>>);
    let row: Option<LastEmail> = sqlx::query_as(
        "SELECT email_last_ok_at, email_last_error, email_last_error_at FROM org_settings WHERE id",
    )
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    if let Some((last_ok, Some(error), Some(error_at))) = row {
        if last_ok.is_none_or(|ok_at| error_at > ok_at) {
            return HealthPart::new(
                "email",
                "Email",
                PartState::Problem,
                "The last email could not be sent.",
                Some(error),
            );
        }
    }
    HealthPart::new("email", "Email", PartState::Ok, "Email is set up.", None)
}

/// The disk rule, kept separate so it can be unit tested.
///
/// A disk that was ok switches on the plain thresholds. One that is already
/// warning or problem needs clearly more free space (two percentage points and
/// five more GB than the line) before it is called ok again, so a disk that
/// hovers near the line does not flip back and forth every check.
pub fn disk_state_with_previous(free: u64, total: u64, previous: PartState) -> PartState {
    if total == 0 {
        return PartState::Ok;
    }
    let ratio = free as f64 / total as f64;
    let raw = if ratio < DISK_PROBLEM_RATIO {
        PartState::Problem
    } else if ratio < DISK_WARNING_RATIO || free < DISK_WARNING_FLOOR_BYTES {
        PartState::Warning
    } else {
        PartState::Ok
    };
    let warning_clear = ratio >= DISK_WARNING_RATIO + DISK_CLEAR_RATIO_MARGIN
        && free >= DISK_WARNING_FLOOR_BYTES + DISK_CLEAR_FLOOR_MARGIN_BYTES;
    let problem_clear = ratio >= DISK_PROBLEM_RATIO + DISK_CLEAR_RATIO_MARGIN;
    match previous {
        PartState::Ok => raw,
        PartState::Warning => {
            if raw == PartState::Ok && !warning_clear {
                PartState::Warning
            } else {
                raw
            }
        }
        PartState::Problem => {
            if !problem_clear {
                PartState::Problem
            } else if raw == PartState::Ok && !warning_clear {
                PartState::Warning
            } else {
                raw
            }
        }
    }
}

/// The disk rule with no history: the same state a fresh install starts from.
pub fn disk_state(free: u64, total: u64) -> PartState {
    disk_state_with_previous(free, total, PartState::Ok)
}

fn human_bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut size = value as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value} bytes")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

/// Strip a Windows verbatim prefix (`\\?\`) so `\\?\D:\models` can be matched
/// against the plain `D:\` mount point.
fn strip_verbatim(text: &str) -> &str {
    text.strip_prefix(r"\\?\").unwrap_or(text)
}

/// Lowercase the path text on Windows for case-insensitive mount matching.
fn normalize_for_mount(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Index of the longest mount point that holds `path`, compared by path
/// components so `/variety` does not match `/var`.
fn best_mount(path: &Path, mounts: &[&Path]) -> Option<usize> {
    let text = path.to_string_lossy();
    let text = strip_verbatim(text.as_ref());
    let path = normalize_for_mount(Path::new(text));
    let mut best: Option<(usize, usize)> = None;
    for (index, mount) in mounts.iter().enumerate() {
        let mount = normalize_for_mount(mount);
        let len = mount.as_os_str().len();
        if path.starts_with(&mount) && best.is_none_or(|(_, best_len)| len > best_len) {
            best = Some((index, len));
        }
    }
    best.map(|(index, _)| index)
}

/// Free and total space on the disk that holds `path`.
pub(crate) fn disk_space(path: &Path) -> Option<(u64, u64)> {
    use sysinfo::Disks;
    let disks = Disks::new_with_refreshed_list();
    let mounts: Vec<&Path> = disks.list().iter().map(|disk| disk.mount_point()).collect();
    let index = best_mount(path, &mounts)?;
    let disk = &disks.list()[index];
    Some((disk.available_space(), disk.total_space()))
}

/// A short name for the disk that holds `path`: `C:` on Windows, else the
/// path itself, so the page can say which disk a free-space number measures.
fn disk_label(path: &Path) -> String {
    #[cfg(windows)]
    {
        use std::path::Component;
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            let text = prefix.as_os_str().to_string_lossy();
            if let Some(colon) = text.find(':') {
                return text[..=colon].to_string();
            }
        }
    }
    path.display().to_string()
}

async fn disk_part(state: &AppState) -> HealthPart {
    let backup_folder = crate::backups::settings(&state.pool)
        .await
        .ok()
        .and_then(|settings| settings.folder)
        .map(PathBuf::from);
    // The folder the service writes to, not the one the dashboard was served
    // from. Make it absolute so the drive is found and shown in full.
    let data_dir = std::path::absolute(&state.data_dir).unwrap_or_else(|_| state.data_dir.clone());

    let mut checked: Vec<(&'static str, PathBuf, u64, u64)> = Vec::new();
    if let Some((free, total)) = disk_space(&data_dir) {
        checked.push(("data folder", data_dir.clone(), free, total));
    }
    if let Some(folder) = backup_folder.as_deref() {
        if let Some((free, total)) = disk_space(folder) {
            checked.push(("backup folder", folder.to_path_buf(), free, total));
        }
    }
    if checked.is_empty() {
        return HealthPart::new(
            "disk",
            "Disk space",
            PartState::Ok,
            "Disk space was not checked.",
            None,
        );
    }

    // Hysteresis needs the state last reported, not a fresh look at the
    // thresholds, so a disk near the line does not flap.
    let previous = previous_disk_state(&state.pool).await;
    let worst = checked
        .iter()
        .map(|(_, _, free, total)| disk_state_with_previous(*free, *total, previous))
        .fold(PartState::Ok, |acc, state| match (acc, state) {
            (PartState::Problem, _) | (_, PartState::Problem) => PartState::Problem,
            (PartState::Warning, _) | (_, PartState::Warning) => PartState::Warning,
            _ => PartState::Ok,
        });
    let (kind, path, free, _) = checked
        .iter()
        .min_by_key(|(_, _, free, _)| *free)
        .expect("checked has at least one entry");
    // Say which disk and which folder the number is about, so it cannot look
    // like the number on the Machines page disagrees with this one.
    let on_disk = format!("{} (the {kind} is there)", disk_label(path));
    let message = match worst {
        PartState::Problem => {
            format!(
                "There is very little free space left on {on_disk}: {}",
                human_bytes(*free)
            )
        }
        PartState::Warning => {
            format!(
                "Free space is getting low on {on_disk}: {}",
                human_bytes(*free)
            )
        }
        PartState::Ok => format!(
            "There is plenty of free space on {on_disk}: {}",
            human_bytes(*free)
        ),
    };
    let detail = checked
        .iter()
        .map(|(kind, path, free, _)| {
            format!(
                "The {kind} ({}): {} free",
                path.display(),
                human_bytes(*free)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    HealthPart::new("disk", "Disk space", worst, message, Some(detail))
}

/// The state the disk part last recorded, or ok when it has no history.
async fn previous_disk_state(pool: &PgPool) -> PartState {
    let previous: Option<String> = sqlx::query_scalar(
        "SELECT state FROM alert_events WHERE part = 'disk' ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    match previous.as_deref() {
        Some("problem") => PartState::Problem,
        Some("warning") => PartState::Warning,
        _ => PartState::Ok,
    }
}

async fn backups_part(state: &AppState) -> HealthPart {
    let mut part = backup_runs_part(state).await;
    let Some(why) = crate::backups::cleanup_problem(&state.pool).await else {
        return part;
    };
    // Added to what the line already says, never in place of it.
    if part.state == PartState::Ok {
        part.state = PartState::Warning;
        part.message = "Old backups are not cleaned up.".into();
        part.detail = Some(why);
    } else {
        part.message.push_str(" Old backups are not cleaned up.");
        part.detail = Some(match part.detail.take() {
            Some(detail) => format!("{detail} {why}"),
            None => why,
        });
    }
    part
}

async fn backup_runs_part(state: &AppState) -> HealthPart {
    let settings = match crate::backups::settings(&state.pool).await {
        Ok(settings) => settings,
        Err(error) => {
            return HealthPart::new(
                "backups",
                "Backups",
                PartState::Problem,
                "The backup settings could not be read.",
                Some(error.to_string()),
            );
        }
    };
    if !settings.enabled {
        return HealthPart::new(
            "backups",
            "Backups",
            PartState::Warning,
            "Nightly backups are turned off.",
            Some("Turn backups on in Settings.".into()),
        );
    }
    if let Err(error) = crate::backups::tools() {
        return HealthPart::new(
            "backups",
            "Backups",
            PartState::Problem,
            "Backups need the PostgreSQL tools. Reinstall TownCompute.",
            Some(error),
        );
    }
    let Some(folder) = settings.folder.as_deref().filter(|f| !f.trim().is_empty()) else {
        return HealthPart::new(
            "backups",
            "Backups",
            PartState::Warning,
            "No backup folder is chosen.",
            Some("Choose a folder for backups in Settings.".into()),
        );
    };

    let latest: Option<(bool, Option<DateTime<Utc>>, String)> = sqlx::query_as(
        "SELECT ok, finished_at, file_name FROM backups ORDER BY started_at DESC LIMIT 1",
    )
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    if let Some((false, _, file_name)) = &latest {
        return HealthPart::new(
            "backups",
            "Backups",
            PartState::Problem,
            format!("The last backup did not finish ({file_name})."),
            Some("Try Back up now in Settings. If it fails again, check free disk space and the PostgreSQL tools.".into()),
        );
    }

    match crate::backups::last_good_at(&state.pool).await {
        Ok(None) => HealthPart::new(
            "backups",
            "Backups",
            PartState::Warning,
            "There has not been a backup yet.",
            Some("Back up now in Settings, or wait for tonight's backup.".into()),
        ),
        Ok(Some(at)) => {
            let age = Utc::now() - at;
            if age > Duration::hours(BACKUP_STALE_HOURS) {
                HealthPart::new(
                    "backups",
                    "Backups",
                    PartState::Warning,
                    format!(
                        "The last backup was more than {} hours ago.",
                        BACKUP_STALE_HOURS
                    ),
                    Some(format!(
                        "Last good backup: {}.",
                        at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
                    )),
                )
            } else {
                HealthPart::new(
                    "backups",
                    "Backups",
                    PartState::Ok,
                    format!(
                        "The last backup finished on {}.",
                        at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
                    ),
                    Some(format!("Folder: {folder}")),
                )
            }
        }
        Err(error) => HealthPart::new(
            "backups",
            "Backups",
            PartState::Problem,
            "The backup history could not be read.",
            Some(error.to_string()),
        ),
    }
}

/// The organization name the wizard writes into a test certificate. A
/// certificate with this name was made by us and is not for real use.
pub const TEST_CERT_ORG: &str = "TownCompute test certificate";

/// True when `pem` is one of the test certificates the setup wizard makes.
pub fn is_test_certificate(pem: &str) -> bool {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    let Ok(certs) = CertificateDer::pem_slice_iter(pem.as_bytes()).collect::<Result<Vec<_>, _>>()
    else {
        return false;
    };
    let Some(first) = certs.first() else {
        return false;
    };
    let Ok((_, cert)) = x509_parser::parse_x509_certificate(first.as_ref()) else {
        return false;
    };
    let marked = cert.subject().iter_organization().any(|org| {
        org.as_str()
            .map(|value| value == TEST_CERT_ORG)
            .unwrap_or(false)
    });
    marked
}

/// Environment certificate paths, as the service read them at start.
fn env_tls_paths() -> (Option<PathBuf>, Option<PathBuf>) {
    let path = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    (path("TLS_CERT_PATH"), path("TLS_KEY_PATH"))
}

/// The HTTPS part from the choice the service is running with and the choice
/// saved in settings. Separate from the database so the tests can set every
/// state.
pub async fn https_part_for(
    running: &crate::TlsChoice,
    saved: &crate::TlsChoice,
    env_wins: bool,
    acme_last_error: Option<&str>,
) -> HealthPart {
    if !env_wins && running != saved {
        return HealthPart::new(
            "https",
            "HTTPS",
            PartState::Warning,
            "New HTTPS settings are saved. Restart TownCompute to use them.",
            None,
        );
    }
    if let crate::TlsChoice::Automatic {
        domain,
        cert,
        staging,
        ..
    } = running
    {
        return automatic_https_part(domain, *staging, cert, acme_last_error).await;
    }
    let Some((cert_path, _key_path)) = running.files() else {
        return HealthPart::new(
            "https",
            "HTTPS",
            PartState::Warning,
            "Members on other computers cannot connect safely. Open the setup wizard, step HTTPS, to turn it on.",
            None,
        )
        .with_link("Go to the setup wizard", "/setup");
    };
    let pem = match tokio::fs::read_to_string(&cert_path).await {
        Ok(pem) => pem,
        Err(_) => {
            return HealthPart::new(
                "https",
                "HTTPS",
                PartState::Warning,
                "The HTTPS certificate could not be read.",
                Some(format!(
                    "Look for the certificate at {}.",
                    cert_path.display()
                )),
            );
        }
    };
    if is_test_certificate(&pem) {
        return HealthPart::new(
            "https",
            "HTTPS",
            PartState::Warning,
            "HTTPS uses a test certificate. Browsers show a warning. Fine for testing; get a real certificate before members use it.",
            None,
        );
    }
    let expires = match cert_expiry(&pem) {
        Ok(expires) => expires,
        Err(error) => {
            return HealthPart::new(
                "https",
                "HTTPS",
                PartState::Warning,
                "The HTTPS certificate could not be read.",
                Some(error),
            );
        }
    };
    let remaining = expires - Utc::now();
    if remaining <= Duration::zero() {
        return HealthPart::new(
            "https",
            "HTTPS",
            PartState::Problem,
            "The HTTPS certificate has expired.",
            Some("Put a new certificate in place and restart the service.".into()),
        );
    }
    if remaining < Duration::days(CERT_WARNING_DAYS) {
        return HealthPart::new(
            "https",
            "HTTPS",
            PartState::Warning,
            format!(
                "The HTTPS certificate expires in {} days.",
                remaining.num_days().max(1)
            ),
            Some("Renew the certificate before it expires.".into()),
        );
    }
    HealthPart::new(
        "https",
        "HTTPS",
        PartState::Ok,
        format!(
            "Members connect over HTTPS. Certificate valid until {}.",
            expires.format("%Y-%m-%d")
        ),
        None,
    )
}

/// The HTTPS part for an automatic (Let's Encrypt) certificate. The certificate
/// file is the source of truth for validity; the last attempt's error comes
/// from settings. Plain words, no ACME jargon.
async fn automatic_https_part(
    domain: &str,
    staging: bool,
    cert_path: &Path,
    last_error: Option<&str>,
) -> HealthPart {
    let pem = match tokio::fs::read_to_string(cert_path).await {
        Ok(pem) => pem,
        Err(_) => {
            let (state, message) = match last_error {
                Some(error) => (
                    PartState::Warning,
                    format!(
                        "The last try to get a certificate failed: {error}. TownCompute will try again."
                    ),
                ),
                None => (
                    PartState::Warning,
                    format!(
                        "There is no certificate for {domain} yet. TownCompute will try again."
                    ),
                ),
            };
            return HealthPart::new("https", "HTTPS", state, message, None);
        }
    };
    let expires = match cert_expiry(&pem) {
        Ok(expires) => expires,
        Err(error) => {
            return HealthPart::new(
                "https",
                "HTTPS",
                PartState::Warning,
                "The HTTPS certificate could not be read.",
                Some(error),
            );
        }
    };
    let now = Utc::now();
    if expires <= now {
        return HealthPart::new(
            "https",
            "HTTPS",
            PartState::Problem,
            format!("The certificate for {domain} has expired. TownCompute will try again."),
            None,
        );
    }
    if let Some(error) = last_error {
        return HealthPart::new(
            "https",
            "HTTPS",
            PartState::Warning,
            format!(
                "The last try to get a certificate failed: {error}. TownCompute will try again."
            ),
            None,
        );
    }
    let remaining = expires - now;
    if remaining < Duration::days(CERT_WARNING_DAYS) {
        return HealthPart::new(
            "https",
            "HTTPS",
            PartState::Warning,
            format!(
                "The certificate for {domain} expires in {} days. TownCompute will renew it.",
                remaining.num_days().max(1)
            ),
            None,
        );
    }
    if staging {
        return HealthPart::new(
            "https",
            "HTTPS",
            PartState::Warning,
            "This is a test certificate. Turn off 'test server' in Settings when the test works.",
            None,
        );
    }
    HealthPart::new(
        "https",
        "HTTPS",
        PartState::Ok,
        format!(
            "Certificate for {domain} is valid until {}.",
            expires.format("%Y-%m-%d")
        ),
        None,
    )
}

/// Read the saved HTTPS choice the same way the service did at start, then
/// compare it with the choice the service is actually using.
async fn https_part(state: &AppState) -> HealthPart {
    type TlsRow = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<bool>,
        Option<String>,
    );
    let saved: Option<TlsRow> = sqlx::query_as(
        "SELECT tls_mode, tls_cert_path, tls_key_path, acme_domain, acme_staging, \
                acme_last_error \
         FROM org_settings WHERE id",
    )
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    let (mode, cert_path, key_path, acme_domain, acme_staging, acme_last_error) =
        saved.unwrap_or((None, None, None, None, None, None));
    let saved_choice = crate::choose_tls(
        None,
        None,
        mode.as_deref(),
        cert_path.as_deref(),
        key_path.as_deref(),
        crate::AcmeChoice {
            domain: acme_domain.as_deref(),
            staging: acme_staging.unwrap_or(true),
        },
        &state.data_dir,
    );
    let (env_cert, env_key) = env_tls_paths();
    let env_wins = env_cert.is_some() && env_key.is_some();
    https_part_for(
        &state.tls,
        &saved_choice,
        env_wins,
        acme_last_error.as_deref(),
    )
    .await
}

async fn providers_part(state: &AppState) -> HealthPart {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM overflow_providers WHERE enabled")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    if count == 0 {
        HealthPart::new(
            "providers",
            "Backup AI services",
            PartState::Warning,
            "No backup AI service is saved.",
            Some("Add one on the Backup AI services page if this computer should fall back to another service. Not checked live.".into()),
        )
    } else {
        HealthPart::new(
            "providers",
            "Backup AI services",
            PartState::Ok,
            if count == 1 {
                "1 backup AI service is saved.".to_string()
            } else {
                format!("{count} backup AI services are saved.")
            },
            Some("These are not checked live on this page.".into()),
        )
    }
}

/// Read the `notAfter` time from the first PEM certificate in `pem`.
///
/// The certificate authority returns a chain (leaf plus intermediate), each
/// certificate wrapped in its own PEM markers. Only the first block is read:
/// gluing the blocks together puts the leaf's base64 padding in the middle of
/// one string, which the base64 decoder rejects.
///
/// The dashboard needs only one date, so this reads the short path through
/// the DER structure instead of pulling in a full X.509 library.
pub fn cert_expiry(pem: &str) -> Result<DateTime<Utc>, String> {
    use base64::Engine;
    let mut encoded = String::new();
    let mut in_block = false;
    for line in pem.lines().map(str::trim) {
        if line.starts_with("-----") {
            if in_block {
                break; // the end of the first certificate
            }
            in_block = true;
            continue;
        }
        if in_block && !line.is_empty() {
            encoded.push_str(line);
        }
    }
    if encoded.is_empty() {
        return Err("no certificate found in the file".into());
    }
    let der = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "the certificate is not valid base64".to_string())?;

    let mut outer = Der::new(&der);
    let (tag, certificate) = outer.read().ok_or("the certificate is not valid DER")?;
    if tag != 0x30 {
        return Err("the certificate is not valid DER".into());
    }
    let mut cert = Der::new(certificate);
    let (tag, tbs) = cert.read().ok_or("the certificate has no body")?;
    if tag != 0x30 {
        return Err("the certificate has no body".into());
    }
    let mut body = Der::new(tbs);
    // Optional explicit version tag [0].
    let mut peek = body;
    if peek.read().map(|(tag, _)| tag) == Some(0xa0) {
        body = peek;
    }
    // serialNumber INTEGER, signature SEQUENCE, issuer SEQUENCE; then validity.
    for expected in [0x02, 0x30, 0x30] {
        let (tag, _) = body.read().ok_or("the certificate is incomplete")?;
        if tag != expected {
            return Err("the certificate is in an unexpected shape".into());
        }
    }
    let (tag, validity) = body.read().ok_or("the certificate has no dates")?;
    if tag != 0x30 {
        return Err("the certificate has no dates".into());
    }
    let mut dates = Der::new(validity);
    let _not_before = dates.read().ok_or("the certificate has no start date")?;
    let (tag, not_after) = dates.read().ok_or("the certificate has no end date")?;
    parse_cert_time(tag, not_after)
}

#[derive(Clone, Copy)]
struct Der<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Der<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    /// Read one tag-length-value; returns the tag and its content.
    fn read(&mut self) -> Option<(u8, &'a [u8])> {
        let tag = *self.data.get(self.at)?;
        let first = *self.data.get(self.at + 1)?;
        let mut at = self.at + 2;
        let length = if first & 0x80 == 0 {
            first as usize
        } else {
            let count = (first & 0x7f) as usize;
            if count == 0 || count > 4 {
                return None;
            }
            let mut length = 0usize;
            for _ in 0..count {
                length = (length << 8) | *self.data.get(at)? as usize;
                at += 1;
            }
            length
        };
        let end = at.checked_add(length)?;
        let content = self.data.get(at..end)?;
        self.at = end;
        Some((tag, content))
    }
}

fn parse_cert_time(tag: u8, value: &[u8]) -> Result<DateTime<Utc>, String> {
    let text = std::str::from_utf8(value).map_err(|_| "the certificate date is not text")?;
    let digits = text.trim_end_matches('Z');
    let number = |start: usize, len: usize| -> Result<u32, String> {
        digits
            .get(start..start + len)
            .and_then(|part| part.parse::<u32>().ok())
            .ok_or_else(|| "the certificate date is not readable".to_string())
    };
    let (year, rest) = match tag {
        0x17 => {
            let short = number(0, 2)? as i32;
            let year = if short < 50 {
                2000 + short
            } else {
                1900 + short
            };
            (year, 2)
        }
        0x18 => (number(0, 4)? as i32, 4),
        _ => return Err("the certificate date is in an unexpected format".into()),
    };
    let month = number(rest, 2)?;
    let day = number(rest + 2, 2)?;
    let hour = number(rest + 4, 2)?;
    let minute = number(rest + 6, 2)?;
    let second = number(rest + 8, 2)?;
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(hour, minute, second))
        .ok_or("the certificate date is not a real date")?;
    Ok(Utc.from_utc_datetime(&date))
}

// ---------------------------------------------------------------------------
// Alerts
// ---------------------------------------------------------------------------

/// A part that is bad enough to email about.
fn notifies(key: &str, state: PartState) -> bool {
    match state {
        PartState::Problem => true,
        PartState::Warning => matches!(key, "disk" | "backups"),
        PartState::Ok => false,
    }
}

fn was_bad(key: &str, state: &str) -> bool {
    match state {
        "problem" => true,
        "warning" => matches!(key, "disk" | "backups"),
        _ => false,
    }
}

/// The last recorded event for a part, as the alert decision needs it.
#[derive(Debug, Clone, Copy)]
struct PreviousAlert<'a> {
    state: &'a str,
    created_at: DateTime<Utc>,
    emailed: bool,
}

/// What to do with one part's current state.
#[derive(Debug, PartialEq, Eq)]
struct AlertDecision {
    /// Record an `alert_events` row.
    record: bool,
    /// Email staff admins.
    notify: bool,
    /// The mail is a "working again" one.
    fixed: bool,
}

/// Decide whether a part's state is worth recording and emailing, without a
/// database, so the rules can be unit tested.
///
/// `last_fixed_at` is when the most recent "working again" email for this part
/// went out. A new warning for the same part within `REPEAT_EMAIL_HOURS` of it
/// is recorded but not mailed, so a disk that flips back and forth does not
/// mail staff on every flip. A new problem always mails at once.
fn decide_alert(
    key: &str,
    state: PartState,
    previous: Option<PreviousAlert<'_>>,
    last_fixed_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> AlertDecision {
    let Some(previous) = previous else {
        return AlertDecision {
            record: true,
            notify: notifies(key, state),
            fixed: false,
        };
    };
    if previous.state != state.as_str() {
        if state == PartState::Ok {
            // Only say "fixed" when staff were told it broke.
            let fixed = was_bad(key, previous.state) && previous.emailed;
            return AlertDecision {
                record: true,
                notify: fixed,
                fixed,
            };
        }
        let mut notify = notifies(key, state);
        if notify && state == PartState::Warning {
            if let Some(at) = last_fixed_at {
                if now - at < Duration::hours(REPEAT_EMAIL_HOURS) {
                    notify = false;
                }
            }
        }
        return AlertDecision {
            record: true,
            notify,
            fixed: false,
        };
    }
    // Same state, still bad: remind at most every six hours.
    let due =
        notifies(key, state) && now - previous.created_at >= Duration::hours(REPEAT_EMAIL_HOURS);
    AlertDecision {
        record: due,
        notify: due,
        fixed: false,
    }
}

/// Compare this report with the last recorded state of every part and email
/// staff admins when something breaks or is fixed. Returns the rows recorded.
pub async fn process_alerts(state: &AppState, report: &HealthReport) -> Vec<AlertEventRow> {
    let mut recorded = Vec::new();
    for part in &report.parts {
        let previous: Option<(String, DateTime<Utc>, bool)> = sqlx::query_as(
            "SELECT state, created_at, emailed FROM alert_events \
             WHERE part = $1 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&part.key)
        .fetch_optional(&state.pool)
        .await
        .ok()
        .flatten();
        let last_fixed_at: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT created_at FROM alert_events \
             WHERE part = $1 AND state = 'ok' AND emailed \
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&part.key)
        .fetch_optional(&state.pool)
        .await
        .ok()
        .flatten();

        let now = Utc::now();
        let current = part.state.as_str();
        let decision = decide_alert(
            &part.key,
            part.state,
            previous
                .as_ref()
                .map(|(last, created_at, emailed)| PreviousAlert {
                    state: last,
                    created_at: *created_at,
                    emailed: *emailed,
                }),
            last_fixed_at,
            now,
        );
        let (record, notify, fixed) = (decision.record, decision.notify, decision.fixed);
        if !record {
            continue;
        }

        let id: uuid::Uuid = match sqlx::query_scalar(
            "INSERT INTO alert_events (part, state, message) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(&part.key)
        .bind(current)
        .bind(&part.message)
        .fetch_one(&state.pool)
        .await
        {
            Ok(id) => id,
            Err(error) => {
                tracing::error!(%error, part = %part.key, "could not record an alert");
                continue;
            }
        };

        let mut emailed = false;
        if notify {
            let recipients = alert_recipients(state).await;
            emailed = deliver_alert(state, id, &part.name, &part.message, fixed, &recipients).await;
        }

        recorded.push(AlertEventRow {
            id,
            part: part.key.clone(),
            state: current.to_string(),
            message: part.message.clone(),
            created_at: now,
            emailed,
        });
    }
    // Try again, soon, for any recipient whose mail failed earlier.
    retry_pending_alert_deliveries(state, report).await;
    recorded
}

/// True for an address on a domain reserved for testing (RFC 2606 / 6761).
/// These can never receive mail, so alert mail to them only bounces back.
pub fn is_reserved_test_address(address: &str) -> bool {
    let Some((_, domain)) = address.trim().rsplit_once('@') else {
        return false;
    };
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    matches!(
        domain.as_str(),
        "localhost" | "example.com" | "example.org" | "example.net"
    ) || [".test", ".local", ".localhost", ".invalid", ".example"]
        .iter()
        .any(|suffix| domain.ends_with(suffix))
}

/// How soon a failed alert email is tried again.
const ALERT_RETRY_MINUTES: i64 = 15;

async fn alert_recipients(state: &AppState) -> Vec<String> {
    let admins: Vec<String> = sqlx::query_scalar(
        "SELECT email FROM people \
         WHERE role = 'staff' AND staff_role = 'admin' AND status = 'active' \
           AND email IS NOT NULL \
         ORDER BY email",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    admins
        .into_iter()
        .filter(|address| {
            if is_reserved_test_address(address) {
                tracing::info!(%address, "skipping alert email to a reserved test address");
                false
            } else {
                true
            }
        })
        .collect()
}

fn alert_mail(part_name: &str, message: &str, fixed: bool) -> (String, String) {
    if fixed {
        (
            format!("TownCompute: {part_name} is working again"),
            format!(
                "Good news: {part_name} is working again.\n\nWhat the check says now: {message}\n\nYou can see the full system status in the staff dashboard.\n"
            ),
        )
    } else {
        (
            format!("TownCompute: {part_name} needs attention"),
            format!(
                "{part_name} needs attention.\n\nWhat the check says: {message}\n\nYou can see the details and what to do in the staff dashboard, on the System status page.\n"
            ),
        )
    }
}

/// Mark one event emailed only when every recipient row has been delivered.
async fn settle_event_delivery(state: &AppState, event_id: Uuid) {
    let _ = sqlx::query(
        "UPDATE alert_events SET emailed = NOT EXISTS ( \
             SELECT 1 FROM alert_deliveries WHERE alert_event_id = $1 AND sent_at IS NULL) \
         WHERE id = $1",
    )
    .bind(event_id)
    .execute(&state.pool)
    .await;
}

/// Queue a delivery row for each admin and try it now. Returns true when every
/// recipient got the mail; one failure no longer hides behind another success.
async fn deliver_alert(
    state: &AppState,
    event_id: Uuid,
    part_name: &str,
    message: &str,
    fixed: bool,
    recipients: &[String],
) -> bool {
    if recipients.is_empty() {
        return false;
    }
    let (subject, text) = alert_mail(part_name, message, fixed);
    let mut queued = true;
    for address in recipients {
        if let Err(error) = sqlx::query(
            "INSERT INTO alert_deliveries (alert_event_id, address) VALUES ($1, $2) \
             ON CONFLICT (alert_event_id, address) DO NOTHING",
        )
        .bind(event_id)
        .bind(address)
        .execute(&state.pool)
        .await
        {
            tracing::warn!(%error, "could not record an alert delivery");
            queued = false;
        }
    }
    if queued {
        // A fresh event: try every recipient that is still pending.
        let pending: Vec<String> = sqlx::query_scalar(
            "SELECT address FROM alert_deliveries \
             WHERE alert_event_id = $1 AND sent_at IS NULL ORDER BY address",
        )
        .bind(event_id)
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
        for address in pending {
            if let Err(error) = send_alert_to(state, event_id, &address, &subject, &text).await {
                tracing::warn!(%error, "an alert email did not go out");
            }
        }
    }
    settle_event_delivery(state, event_id).await;
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM alert_deliveries WHERE alert_event_id = $1 AND sent_at IS NULL",
    )
    .bind(event_id)
    .fetch_one(&state.pool)
    .await
    .unwrap_or(1);
    pending == 0
}

/// Send one queued alert mail and record the outcome for just that address.
async fn send_alert_to(
    state: &AppState,
    event_id: Uuid,
    address: &str,
    subject: &str,
    text: &str,
) -> Result<(), email::EmailError> {
    match email::send(state, address, subject, text).await {
        Ok(()) => {
            let _ = sqlx::query(
                "UPDATE alert_deliveries SET attempts = attempts + 1, \
                     last_attempt_at = now(), sent_at = now() \
                 WHERE alert_event_id = $1 AND address = $2",
            )
            .bind(event_id)
            .bind(address)
            .execute(&state.pool)
            .await;
            Ok(())
        }
        Err(error) => {
            let _ = sqlx::query(
                "UPDATE alert_deliveries SET attempts = attempts + 1, last_attempt_at = now() \
                 WHERE alert_event_id = $1 AND address = $2",
            )
            .bind(event_id)
            .bind(address)
            .execute(&state.pool)
            .await;
            Err(error)
        }
    }
}

/// Retry failed alert emails after a short backoff. Only the newest event per
/// part is retried, so an old warning does not keep mailing after a fix.
async fn retry_pending_alert_deliveries(state: &AppState, report: &HealthReport) {
    type Pending = (Uuid, String, String, String, String);
    let rows: Vec<Pending> = sqlx::query_as(
        "SELECT d.alert_event_id, d.address, e.part, e.state, e.message \
         FROM alert_deliveries d JOIN alert_events e ON e.id = d.alert_event_id \
         WHERE d.sent_at IS NULL \
           AND d.last_attempt_at <= now() - make_interval(mins => $1) \
           AND e.id = (SELECT e2.id FROM alert_events e2 WHERE e2.part = e.part \
                       ORDER BY e2.created_at DESC, e2.id DESC LIMIT 1)",
    )
    .bind(ALERT_RETRY_MINUTES as i32)
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    for (event_id, address, part_key, event_state, message) in rows {
        let part_name = report
            .parts
            .iter()
            .find(|part| part.key == part_key)
            .map(|part| part.name.clone())
            .unwrap_or(part_key);
        let (subject, text) = alert_mail(&part_name, &message, event_state == "ok");
        if let Err(error) = send_alert_to(state, event_id, &address, &subject, &text).await {
            tracing::warn!(%error, "an alert email retry did not go out");
            if matches!(error, email::EmailError::NotConfigured) {
                continue;
            }
        }
        settle_event_delivery(state, event_id).await;
    }
}

/// Any staff member may read the system status. Others get a plain 403.
fn require_staff(session: &Session) -> Result<(), AppError> {
    if session.role == "staff" {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// `GET /admin/health` (any staff): every part of the service, in plain words.
pub async fn status(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<HealthReport>, AppError> {
    require_staff(&session)?;
    Ok(Json(collect(&state).await))
}

/// `GET /admin/alerts` (any staff): the last ten alert events.
pub async fn alerts(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<AlertEventRow>>, AppError> {
    require_staff(&session)?;
    Ok(Json(recent_alerts(&state.pool, 10).await?))
}

/// The last `limit` alert events, newest first.
pub async fn recent_alerts(pool: &PgPool, limit: i64) -> Result<Vec<AlertEventRow>, AppError> {
    Ok(sqlx::query_as(
        "SELECT id, part, state, message, created_at, emailed FROM alert_events \
         ORDER BY created_at DESC LIMIT $1",
    )
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await?)
}

/// Every five minutes: run the checks and email when something changes.
pub async fn run_scheduler(state: AppState) {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(300));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticker.tick().await;
        let report = collect(&state).await;
        if report.overall == PartState::Problem {
            tracing::warn!("system status has a problem");
        }
        process_alerts(&state, &report).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_state_uses_the_agreed_thresholds() {
        let gb = 1024u64 * 1024 * 1024;
        assert_eq!(disk_state(500 * gb, 1000 * gb), PartState::Ok);
        assert_eq!(disk_state(80 * gb, 1000 * gb), PartState::Warning);
        assert_eq!(disk_state(150 * gb, 1000 * gb), PartState::Ok);
        assert_eq!(disk_state(20 * gb, 1000 * gb), PartState::Problem);
        // A tiny disk with 20% free is still a warning: under the 10 GB floor.
        assert_eq!(disk_state(8 * gb, 40 * gb), PartState::Warning);
        assert_eq!(disk_state(0, 0), PartState::Ok);
    }

    #[test]
    fn disk_stays_warning_until_clearly_above_the_line() {
        let gb = 1024u64 * 1024 * 1024;
        // 11% free is above the warning line but not the extra margin, so a
        // disk that was warning stays warning while one that was ok is ok.
        assert_eq!(
            disk_state_with_previous(110 * gb, 1000 * gb, PartState::Warning),
            PartState::Warning
        );
        assert_eq!(
            disk_state_with_previous(110 * gb, 1000 * gb, PartState::Ok),
            PartState::Ok
        );
        // 12.5% free is clearly above the line: it goes back to ok.
        assert_eq!(
            disk_state_with_previous(125 * gb, 1000 * gb, PartState::Warning),
            PartState::Ok
        );
        // The floor gets its own margin: 12 GB free on a 100 GB disk is above
        // the 10 GB floor but not the extra 5 GB.
        assert_eq!(
            disk_state_with_previous(12 * gb, 100 * gb, PartState::Warning),
            PartState::Warning
        );
        assert_eq!(
            disk_state_with_previous(12 * gb, 100 * gb, PartState::Ok),
            PartState::Ok
        );
        assert_eq!(
            disk_state_with_previous(16 * gb, 100 * gb, PartState::Warning),
            PartState::Ok
        );
    }

    #[test]
    fn disk_leaves_problem_the_same_way() {
        let gb = 1024u64 * 1024 * 1024;
        // Under the problem line stays problem even at 4.5%, above it at 5.5%
        // the disk is a warning, not ok.
        assert_eq!(
            disk_state_with_previous(45 * gb, 1000 * gb, PartState::Problem),
            PartState::Problem
        );
        assert_eq!(
            disk_state_with_previous(55 * gb, 1000 * gb, PartState::Problem),
            PartState::Warning
        );
        assert_eq!(
            disk_state_with_previous(130 * gb, 1000 * gb, PartState::Problem),
            PartState::Ok
        );
    }

    #[test]
    fn a_warning_right_after_a_fix_is_recorded_but_not_mailed() {
        let now = Utc::now();
        let fixed_at = now - Duration::minutes(10);
        let previous = PreviousAlert {
            state: "ok",
            created_at: fixed_at,
            emailed: true,
        };
        let decision = decide_alert(
            "disk",
            PartState::Warning,
            Some(previous),
            Some(fixed_at),
            now,
        );
        assert!(decision.record, "the flip is still recorded");
        assert!(!decision.notify, "but it is not mailed again");
        assert!(!decision.fixed);

        // The same warning after the window is mailed.
        let later = now + Duration::hours(REPEAT_EMAIL_HOURS + 1);
        let decision = decide_alert(
            "disk",
            PartState::Warning,
            Some(previous),
            Some(fixed_at),
            later,
        );
        assert!(decision.notify, "outside the window it mails");

        // A problem always mails at once, even inside the window.
        let decision = decide_alert(
            "disk",
            PartState::Problem,
            Some(previous),
            Some(fixed_at),
            now,
        );
        assert!(decision.notify, "a problem is not held back");
        assert!(!decision.fixed);
    }

    #[test]
    fn a_fix_is_mailed_only_when_the_break_was_mailed() {
        let now = Utc::now();
        let mailed_break = PreviousAlert {
            state: "problem",
            created_at: now - Duration::minutes(5),
            emailed: true,
        };
        let quiet_break = PreviousAlert {
            emailed: false,
            ..mailed_break
        };
        let decision = decide_alert("database", PartState::Ok, Some(mailed_break), None, now);
        assert!(decision.record && decision.notify && decision.fixed);

        let decision = decide_alert("database", PartState::Ok, Some(quiet_break), None, now);
        assert!(decision.record);
        assert!(!decision.notify, "no fix mail for a break nobody heard");
    }

    #[test]
    fn test_domains_are_never_emailed() {
        for address in [
            "admin@towncompute.test",
            "walk-admin@towncompute.local",
            "s7-staff@example.test",
            "someone@example.com",
            "someone@example.org",
            "someone@example.net",
            "someone@localhost",
            "someone@host.localhost",
            "someone@host.invalid",
            "someone@host.example",
            "someone@EXAMPLE.TEST",
        ] {
            assert!(is_reserved_test_address(address), "{address}");
        }
        for address in [
            "admin@towncompute.org",
            "staff@towncomputer.com",
            "someone@example.community",
            "not-an-address",
        ] {
            assert!(!is_reserved_test_address(address), "{address}");
        }
    }

    #[test]
    fn overall_is_the_worst_part() {
        let ok = HealthPart::new("a", "A", PartState::Ok, "", None);
        let warn = HealthPart::new("b", "B", PartState::Warning, "", None);
        let bad = HealthPart::new("c", "C", PartState::Problem, "", None);
        assert_eq!(overall_of(std::slice::from_ref(&ok)), PartState::Ok);
        assert_eq!(overall_of(&[ok.clone(), warn.clone()]), PartState::Warning);
        assert_eq!(overall_of(&[warn, bad]), PartState::Problem);
    }

    /// A real certificate written to a throwaway file, `days` before/after now.
    fn automatic_with_cert(days: i64) -> (crate::TlsChoice, std::path::PathBuf) {
        use chrono::Datelike;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let when = Utc::now() + Duration::days(days);
        let mut params =
            rcgen::CertificateParams::new(vec!["hub.example.com".to_string()]).expect("params");
        params.not_after = rcgen::date_time_ymd(when.year(), when.month() as u8, when.day() as u8);
        let key = rcgen::KeyPair::generate().expect("key");
        let cert = params.self_signed(&key).expect("certificate");
        let dir = std::env::temp_dir().join(format!(
            "towncompute-health-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("cert.pem");
        std::fs::write(&path, cert.pem()).expect("cert file");
        let key_path = dir.join("key.pem");
        std::fs::write(&key_path, key.serialize_pem()).expect("key file");
        let choice = crate::TlsChoice::Automatic {
            domain: "hub.example.com".into(),
            cert: path.clone(),
            key: key_path,
            fallback_cert: dir.join("fallback-cert.pem"),
            fallback_key: dir.join("fallback-key.pem"),
            staging: false,
        };
        (choice, dir)
    }

    fn missing_automatic() -> (crate::TlsChoice, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("towncompute-health-missing-{}", std::process::id()));
        let choice = crate::TlsChoice::Automatic {
            domain: "hub.example.com".into(),
            cert: dir.join("absent-cert.pem"),
            key: dir.join("absent-key.pem"),
            fallback_cert: dir.join("fallback-cert.pem"),
            fallback_key: dir.join("fallback-key.pem"),
            staging: false,
        };
        (choice, dir)
    }

    #[tokio::test]
    async fn automatic_certificate_reports_the_valid_until_date() {
        let (choice, dir) = automatic_with_cert(90);
        let part = https_part_for(&choice, &choice, false, None).await;
        assert_eq!(part.state, PartState::Ok, "{}", part.message);
        assert!(
            part.message
                .starts_with("Certificate for hub.example.com is valid until "),
            "{}",
            part.message
        );
        assert!(part.message.ends_with('.'), "{}", part.message);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn automatic_certificate_under_two_weeks_warns() {
        let (choice, dir) = automatic_with_cert(10);
        let part = https_part_for(&choice, &choice, false, None).await;
        assert_eq!(part.state, PartState::Warning, "{}", part.message);
        assert!(
            part.message
                .contains("The certificate for hub.example.com expires in 9 days"),
            "{}",
            part.message
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn automatic_expired_certificate_is_a_problem() {
        let (choice, dir) = automatic_with_cert(-2);
        let part = https_part_for(&choice, &choice, false, None).await;
        assert_eq!(part.state, PartState::Problem, "{}", part.message);
        assert!(part.message.contains("has expired"), "{}", part.message);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn automatic_staging_certificate_is_a_test_warning() {
        let (mut choice, dir) = automatic_with_cert(90);
        if let crate::TlsChoice::Automatic { staging, .. } = &mut choice {
            *staging = true;
        }
        let part = https_part_for(&choice, &choice, false, None).await;
        assert_eq!(part.state, PartState::Warning, "{}", part.message);
        assert_eq!(
            part.message,
            "This is a test certificate. Turn off 'test server' in Settings when the test works."
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn automatic_last_failed_try_warns_with_the_reason() {
        let (choice, dir) = automatic_with_cert(90);
        let part = https_part_for(&choice, &choice, false, Some("port 80 is closed")).await;
        assert_eq!(part.state, PartState::Warning, "{}", part.message);
        assert_eq!(
            part.message,
            "The last try to get a certificate failed: port 80 is closed. TownCompute will try again."
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn automatic_missing_certificate_warns() {
        let (choice, _dir) = missing_automatic();
        let part = https_part_for(&choice, &choice, false, None).await;
        assert_eq!(part.state, PartState::Warning, "{}", part.message);
        assert!(
            part.message
                .contains("no certificate for hub.example.com yet"),
            "{}",
            part.message
        );

        let part = https_part_for(
            &choice,
            &choice,
            false,
            Some("the DNS record was not found"),
        )
        .await;
        assert_eq!(part.state, PartState::Warning, "{}", part.message);
        assert!(
            part.message.contains(
                "The last try to get a certificate failed: the DNS record was not found."
            ),
            "{}",
            part.message
        );
    }

    #[test]
    fn certificate_expiry_is_read_from_a_real_certificate() {
        let mut params =
            rcgen::CertificateParams::new(vec!["localhost".to_string()]).expect("params");
        params.not_after = rcgen::date_time_ymd(2031, 1, 2);
        let key = rcgen::KeyPair::generate().expect("key");
        let cert = params.self_signed(&key).expect("certificate");
        let expires = cert_expiry(&cert.pem()).expect("expiry");
        assert_eq!(
            expires.format("%Y-%m-%d").to_string(),
            "2031-01-02",
            "got {expires}"
        );
    }

    /// The certificate authority returns the leaf plus the intermediate, each
    /// wrapped at 64 columns, the way Pebble and Let's Encrypt do. The first
    /// certificate is the one whose date the dashboard shows.
    #[test]
    fn certificate_expiry_is_read_from_a_full_chain() {
        let mut leaf_params =
            rcgen::CertificateParams::new(vec!["hub.example.com".to_string()]).expect("params");
        leaf_params.not_after = rcgen::date_time_ymd(2031, 1, 2);
        let leaf_key = rcgen::KeyPair::generate().expect("leaf key");
        let body = |cert: &rcgen::Certificate| -> String {
            cert.pem()
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with("-----"))
                .collect()
        };
        // An ECDSA signature varies by a byte or two, so the leaf's body length
        // varies too. Sign until the base64 ends in padding: joining every PEM
        // line into one string (the old reading) moves that padding into the
        // middle once the intermediate is appended, which is the bug this test
        // covers.
        let mut leaf = None;
        for _ in 0..64 {
            let cert = leaf_params
                .clone()
                .self_signed(&leaf_key)
                .expect("leaf certificate");
            if body(&cert).ends_with('=') {
                leaf = Some(cert);
                break;
            }
        }
        let leaf = leaf.expect("a leaf certificate whose base64 ends in padding");

        let mut issuer_params =
            rcgen::CertificateParams::new(vec!["Test Intermediate CA".to_string()])
                .expect("params");
        issuer_params.not_after = rcgen::date_time_ymd(2035, 6, 7);
        let issuer_key = rcgen::KeyPair::generate().expect("issuer key");
        let issuer = issuer_params
            .self_signed(&issuer_key)
            .expect("issuer certificate");

        let chain = format!("{}\n{}", leaf.pem(), issuer.pem());
        assert!(body(&leaf).ends_with('='), "leaf body: {}", body(&leaf));
        let expires = cert_expiry(&chain).expect("expiry from the chain");
        assert_eq!(
            expires.format("%Y-%m-%d").to_string(),
            "2031-01-02",
            "got {expires}"
        );
    }

    #[test]
    fn an_empty_file_is_not_a_certificate() {
        assert!(cert_expiry("").is_err());
        assert!(cert_expiry("-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n").is_err());
    }

    fn cluster_with(enrolled: Value, connected: Value) -> Value {
        serde_json::json!({ "enrolled_peers": enrolled, "connected_peers": connected })
    }

    fn remote_state(member_model: &str, cluster: &Value) -> PartState {
        let offers = crate::lucid_control::peer_offers(Some(cluster));
        let connected = connected_peer_ids(cluster);
        helper_model_state(member_model, &offers, &connected)
    }

    #[test]
    fn member_model_on_a_connected_helper_is_ok() {
        let cluster = cluster_with(
            serde_json::json!([{"peer_id": "helper-1", "models": ["phi4-mini"]}]),
            serde_json::json!([{"peer_id": "helper-1", "authorized": true}]),
        );
        assert_eq!(remote_state("phi4-mini:latest", &cluster), PartState::Ok);
    }

    #[test]
    fn member_model_offered_by_a_disconnected_helper_is_a_problem() {
        let cluster = cluster_with(
            serde_json::json!([{"peer_id": "helper-1", "providing_models": ["phi4-mini"]}]),
            serde_json::json!([]),
        );
        assert_eq!(remote_state("phi4-mini", &cluster), PartState::Problem);
    }

    #[test]
    fn member_model_not_offered_is_a_problem() {
        let cluster = cluster_with(
            serde_json::json!([{"peer_id": "helper-1", "approved_provide_models": ["gemma4:12b"]}]),
            serde_json::json!([{"peer_id": "helper-1", "authorized": true}]),
        );
        assert_eq!(remote_state("phi4-mini", &cluster), PartState::Problem);
    }

    #[test]
    fn no_local_model_with_a_helper_serving_members_model_is_ok() {
        let mut offers = HashMap::new();
        offers.insert("helper-1".to_string(), vec!["phi4-mini".to_string()]);
        let connected = vec!["helper-1".to_string()];
        assert_eq!(
            ai_model_state(&[], "phi4-mini:latest", &offers, &connected),
            (PartState::Ok, AiKind::Helper)
        );
    }

    #[test]
    fn no_local_model_and_no_helper_is_a_problem() {
        assert_eq!(
            ai_model_state(&[], "phi4-mini:latest", &HashMap::new(), &[]),
            (PartState::Problem, AiKind::NoModel)
        );
    }

    #[cfg(windows)]
    #[test]
    fn best_mount_matches_windows_drives_and_verbatim_paths() {
        let mounts = [Path::new(r"C:\"), Path::new(r"D:\")];
        assert_eq!(best_mount(Path::new(r"C:\data"), &mounts), Some(0));
        assert_eq!(best_mount(Path::new(r"\\?\D:\models"), &mounts), Some(1));
        assert_eq!(best_mount(Path::new(r"c:\Data"), &mounts), Some(0));
        assert_eq!(best_mount(Path::new(r"E:\data"), &mounts), None);
    }

    #[cfg(unix)]
    #[test]
    fn best_mount_picks_the_longest_matching_unix_mount() {
        let mounts = [Path::new("/"), Path::new("/var")];
        assert_eq!(best_mount(Path::new("/var/lib/x"), &mounts), Some(1));
        assert_eq!(best_mount(Path::new("/variety"), &mounts), Some(0));
        assert_eq!(
            best_mount(
                Path::new("/home/x"),
                &[Path::new("/var"), Path::new("/opt")]
            ),
            None
        );
    }
}
