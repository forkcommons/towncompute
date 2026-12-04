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

use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::Json;
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use serde::Serialize;
use sqlx::PgPool;

use crate::auth::Session;
use crate::{email, AppError, AppState};

/// How long a part may stay bad before it is emailed again.
const REPEAT_EMAIL_HOURS: i64 = 6;
/// Free space below this share of the disk is a problem.
const DISK_PROBLEM_RATIO: f64 = 0.03;
/// Free space below this share, or below the floor, is a warning.
const DISK_WARNING_RATIO: f64 = 0.10;
const DISK_WARNING_FLOOR_BYTES: u64 = 10 * 1024 * 1024 * 1024;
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
    if downloaded.is_empty() {
        return HealthPart::new(
            "ai",
            "AI on this computer",
            PartState::Problem,
            "There is no AI model on this computer yet.",
            Some("Open Your machines and download an AI model.".into()),
        );
    }
    let member_model = crate::lucid_admin::member_model(&state.pool)
        .await
        .unwrap_or_else(|| state.default_model.clone());
    let wanted = crate::lucid_admin::strip_latest(&member_model);
    let ready = downloaded
        .iter()
        .any(|name| crate::lucid_admin::strip_latest(name) == wanted);
    if !ready {
        return HealthPart::new(
            "ai",
            "AI on this computer",
            PartState::Problem,
            format!("The AI model members use ({member_model}) is not on this computer."),
            Some("Open Your machines and choose a model that is downloaded.".into()),
        );
    }
    HealthPart::new(
        "ai",
        "AI on this computer",
        PartState::Ok,
        format!("The AI is working. Members use {member_model}."),
        None,
    )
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
pub fn disk_state(free: u64, total: u64) -> PartState {
    if total == 0 {
        return PartState::Ok;
    }
    let ratio = free as f64 / total as f64;
    if ratio < DISK_PROBLEM_RATIO {
        PartState::Problem
    } else if ratio < DISK_WARNING_RATIO || free < DISK_WARNING_FLOOR_BYTES {
        PartState::Warning
    } else {
        PartState::Ok
    }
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

/// Free and total space on the disk that holds `path`.
fn disk_space(path: &Path) -> Option<(u64, u64)> {
    use sysinfo::Disks;
    let disks = Disks::new_with_refreshed_list();
    let wanted = path.to_string_lossy().to_lowercase();
    disks
        .list()
        .iter()
        .filter(|disk| wanted.starts_with(&disk.mount_point().to_string_lossy().to_lowercase()))
        .max_by_key(|disk| disk.mount_point().to_string_lossy().len())
        .map(|disk| (disk.available_space(), disk.total_space()))
        .or_else(|| {
            disks
                .list()
                .first()
                .map(|disk| (disk.available_space(), disk.total_space()))
        })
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

    let mut checked: Vec<(String, u64, u64)> = Vec::new();
    if let Some((free, total)) = disk_space(&data_dir) {
        checked.push((format!("Data folder ({})", data_dir.display()), free, total));
    }
    if let Some(folder) = backup_folder.as_deref() {
        if let Some((free, total)) = disk_space(folder) {
            checked.push((format!("Backup folder ({})", folder.display()), free, total));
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

    let worst = checked
        .iter()
        .map(|(_, free, total)| disk_state(*free, *total))
        .fold(PartState::Ok, |acc, state| match (acc, state) {
            (PartState::Problem, _) | (_, PartState::Problem) => PartState::Problem,
            (PartState::Warning, _) | (_, PartState::Warning) => PartState::Warning,
            _ => PartState::Ok,
        });
    let free = checked.iter().map(|(_, free, _)| *free).min().unwrap_or(0);
    let message = match worst {
        PartState::Problem => {
            format!(
                "There is very little free space left ({})",
                human_bytes(free)
            )
        }
        PartState::Warning => {
            format!("Free space is getting low ({})", human_bytes(free))
        }
        PartState::Ok => format!("There is plenty of free space ({})", human_bytes(free)),
    };
    let detail = checked
        .iter()
        .map(|(label, free, _)| format!("{label}: {} free", human_bytes(*free)))
        .collect::<Vec<_>>()
        .join("\n");
    HealthPart::new("disk", "Disk space", worst, message, Some(detail))
}

async fn backups_part(state: &AppState) -> HealthPart {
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
    let mut reader = pem.as_bytes();
    let Ok(certs) = rustls_pemfile::certs(&mut reader).collect::<Result<Vec<_>, _>>() else {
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

/// Read the saved HTTPS choice the same way the service did at start, then
/// compare it with the choice the service is actually using.
async fn https_part(state: &AppState) -> HealthPart {
    type TlsRow = (Option<String>, Option<String>, Option<String>);
    let saved: Option<TlsRow> =
        sqlx::query_as("SELECT tls_mode, tls_cert_path, tls_key_path FROM org_settings WHERE id")
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten();
    let (mode, cert_path, key_path) = saved.unwrap_or((None, None, None));
    let saved_choice = crate::choose_tls(
        None,
        None,
        mode.as_deref(),
        cert_path.as_deref(),
        key_path.as_deref(),
        &state.data_dir,
    );
    let (env_cert, env_key) = env_tls_paths();
    let env_wins = env_cert.is_some() && env_key.is_some();
    https_part_for(&state.tls, &saved_choice, env_wins).await
}

async fn providers_part(state: &AppState) -> HealthPart {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM overflow_providers WHERE enabled")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    if count == 0 {
        HealthPart::new(
            "providers",
            "Backup AI providers",
            PartState::Warning,
            "No backup AI provider is saved.",
            Some("Add one on the Backup AI providers page if this computer should fall back to another service. Not checked live.".into()),
        )
    } else {
        HealthPart::new(
            "providers",
            "Backup AI providers",
            PartState::Ok,
            if count == 1 {
                "1 backup AI provider is saved.".to_string()
            } else {
                format!("{count} backup AI providers are saved.")
            },
            Some("These are not checked live on this page.".into()),
        )
    }
}

/// Read the `notAfter` time from the first PEM certificate in `pem`.
///
/// The dashboard needs only one date, so this reads the short path through
/// the DER structure instead of pulling in a full X.509 library.
pub fn cert_expiry(pem: &str) -> Result<DateTime<Utc>, String> {
    use base64::Engine;
    let encoded: String = pem
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("-----"))
        .collect();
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

        let now = Utc::now();
        let current = part.state.as_str();
        let (record, notify, fixed) = match &previous {
            None => (true, notifies(&part.key, part.state), false),
            Some((last, _, was_emailed)) if last != current => (
                true,
                if part.state == PartState::Ok {
                    // Only say "fixed" when staff were told it broke.
                    was_bad(&part.key, last) && *was_emailed
                } else {
                    notifies(&part.key, part.state)
                },
                part.state == PartState::Ok,
            ),
            Some((_, created_at, _)) => {
                // Same state, still bad: remind at most every six hours.
                let due = notifies(&part.key, part.state)
                    && now - *created_at >= Duration::hours(REPEAT_EMAIL_HOURS);
                (due, due, false)
            }
        };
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
            emailed = email_staff_admins(state, part, fixed).await;
            if emailed {
                let _ = sqlx::query("UPDATE alert_events SET emailed = true WHERE id = $1")
                    .bind(id)
                    .execute(&state.pool)
                    .await;
            }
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
    recorded
}

async fn email_staff_admins(state: &AppState, part: &HealthPart, fixed: bool) -> bool {
    let admins: Vec<String> = sqlx::query_scalar(
        "SELECT email FROM people \
         WHERE role = 'staff' AND staff_role = 'admin' AND status = 'active' \
           AND email IS NOT NULL \
         ORDER BY email",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    if admins.is_empty() {
        return false;
    }

    let (subject, text) = if fixed {
        (
            format!("TownCompute: {} is working again", part.name),
            format!(
                "Good news: {} is working again.\n\nWhat the check says now: {}\n\nYou can see the full system status in the staff dashboard.\n",
                part.name, part.message
            ),
        )
    } else {
        (
            format!("TownCompute: {} needs attention", part.name),
            format!(
                "{} needs attention.\n\nWhat the check says: {}\n\nYou can see the details and what to do in the staff dashboard, on the System status page.\n",
                part.name, part.message
            ),
        )
    };

    let mut sent = false;
    for address in admins {
        match email::send(state, &address, &subject, &text).await {
            Ok(()) => sent = true,
            Err(email::EmailError::NotConfigured) => return false,
            Err(error) => {
                tracing::warn!(%error, "an alert email did not go out");
            }
        }
    }
    sent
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
    fn overall_is_the_worst_part() {
        let ok = HealthPart::new("a", "A", PartState::Ok, "", None);
        let warn = HealthPart::new("b", "B", PartState::Warning, "", None);
        let bad = HealthPart::new("c", "C", PartState::Problem, "", None);
        assert_eq!(overall_of(std::slice::from_ref(&ok)), PartState::Ok);
        assert_eq!(overall_of(&[ok.clone(), warn.clone()]), PartState::Warning);
        assert_eq!(overall_of(&[warn, bad]), PartState::Problem);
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

    #[test]
    fn an_empty_file_is_not_a_certificate() {
        assert!(cert_expiry("").is_err());
        assert!(cert_expiry("-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n").is_err());
    }
}
