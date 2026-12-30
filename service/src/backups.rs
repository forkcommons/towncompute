//! Nightly database backups and the backup check (redesign step R3b).
//!
//! `pg_dump -Fc` writes one file into the folder staff choose. The database
//! password reaches the child process through `PGPASSWORD` only, never through
//! the command line or a log line. Old files are removed only when they match
//! the exact `towncompute-YYYYMMDD-HHMMSS.dump` name this module writes.
//!
//! "Check this backup" restores into a brand-new database named
//! `towncompute_restore_check_*`, counts a few rows, and drops it again. The
//! live database is never restored into from the dashboard.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use axum::extract::{Path as AxumPath, State};
use axum::Json;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::accounts::require_admin;
use crate::auth::{Session, StaffSession};
use crate::{AppError, AppState};

/// The exact file name shape this module writes and may delete.
const FILE_PREFIX: &str = "towncompute-";
const FILE_SUFFIX: &str = ".dump";
const DATE_FORMAT: &str = "%Y%m%d-%H%M%S";

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BackupSettings {
    pub folder: Option<String>,
    pub keep_days: i32,
    pub daily_time: String,
    pub enabled: bool,
}

impl BackupSettings {
    fn normalised(&self) -> Self {
        let mut settings = self.clone();
        settings.folder = settings
            .folder
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        settings
    }
}

pub async fn settings(pool: &PgPool) -> Result<BackupSettings, AppError> {
    let row: BackupSettings = sqlx::query_as(
        "SELECT backup_folder AS folder, backup_keep_days AS keep_days, \
                backup_daily_time AS daily_time, backup_enabled AS enabled \
         FROM org_settings WHERE id",
    )
    .fetch_one(pool)
    .await?;
    Ok(row.normalised())
}

pub async fn save_settings(
    pool: &PgPool,
    body: &BackupSettings,
) -> Result<BackupSettings, AppError> {
    let settings = body.normalised();
    if !(1..=365).contains(&settings.keep_days) {
        return Err(AppError::BadRequest(
            "keep backups for between 1 and 365 days".into(),
        ));
    }
    NaiveTime::parse_from_str(&settings.daily_time, "%H:%M")
        .map_err(|_| AppError::BadRequest("the backup time must look like 02:30".to_string()))?;
    let row: BackupSettings = sqlx::query_as(
        "UPDATE org_settings SET backup_folder = $1, backup_keep_days = $2, \
             backup_daily_time = $3, backup_enabled = $4, updated_at = now() \
         WHERE id \
         RETURNING backup_folder AS folder, backup_keep_days AS keep_days, \
                   backup_daily_time AS daily_time, backup_enabled AS enabled",
    )
    .bind(&settings.folder)
    .bind(settings.keep_days)
    .bind(&settings.daily_time)
    .bind(settings.enabled)
    .fetch_one(pool)
    .await?;
    Ok(row.normalised())
}

#[derive(Debug, Clone, Deserialize)]
pub struct BackupSettingsUpdate {
    pub folder: Option<String>,
    pub keep_days: i32,
    pub daily_time: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_enabled() -> bool {
    true
}

impl From<BackupSettingsUpdate> for BackupSettings {
    fn from(update: BackupSettingsUpdate) -> Self {
        Self {
            folder: update.folder,
            keep_days: update.keep_days,
            daily_time: update.daily_time,
            enabled: update.enabled,
        }
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BackupRow {
    pub id: Uuid,
    pub file_name: String,
    pub size_bytes: i64,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub ok: bool,
    pub message: Option<String>,
}

// ---------------------------------------------------------------------------
// Staff routes
// ---------------------------------------------------------------------------

/// Only a staff admin may change or run backups. A member gets a plain 403;
/// an admin check follows.
async fn require_staff_admin(state: &AppState, session: &Session) -> Result<(), AppError> {
    if session.role != "staff" {
        return Err(AppError::Forbidden);
    }
    let staff = StaffSession {
        session_id: session.session_id,
        id: session.id,
        display_name: session.display_name.clone(),
        email: session.email.clone(),
        role: session.role.clone(),
    };
    require_admin(&state.pool, &staff).await
}

/// `GET /admin/backups/settings` (admin session).
pub async fn get_settings(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<BackupSettings>, AppError> {
    require_staff_admin(&state, &session).await?;
    Ok(Json(settings(&state.pool).await?))
}

/// `PUT /admin/backups/settings` (admin session).
pub async fn put_settings(
    State(state): State<AppState>,
    session: Session,
    Json(body): Json<BackupSettingsUpdate>,
) -> Result<Json<BackupSettings>, AppError> {
    require_staff_admin(&state, &session).await?;
    let saved = save_settings(&state.pool, &body.into()).await?;
    Ok(Json(saved))
}

/// `GET /admin/backups` (admin session): the newest backups.
pub async fn list_handler(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<BackupRow>>, AppError> {
    require_staff_admin(&state, &session).await?;
    Ok(Json(list(&state.pool, 30).await?))
}

/// `POST /admin/backups/run` (admin session): "Back up now".
pub async fn run_now(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<BackupRow>, AppError> {
    require_staff_admin(&state, &session).await?;
    Ok(Json(run_backup(&state).await?))
}

/// `POST /admin/backups/:id/check` (admin session): restore into a throwaway
/// database and report what is in it.
pub async fn check(
    State(state): State<AppState>,
    session: Session,
    AxumPath(id): AxumPath<Uuid>,
) -> Result<Json<CheckResult>, AppError> {
    require_staff_admin(&state, &session).await?;
    Ok(Json(check_backup(&state, id).await?))
}

/// The newest backups, for the Settings page.
pub async fn list(pool: &PgPool, limit: i64) -> Result<Vec<BackupRow>, AppError> {
    Ok(sqlx::query_as(
        "SELECT id, file_name, size_bytes, started_at, finished_at, ok, message \
         FROM backups ORDER BY started_at DESC LIMIT $1",
    )
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await?)
}

/// The dump file for a saved backup, once it is known to be usable: the row
/// finished cleanly and the file is still in the folder. Going back to the
/// previous version uses this to find the backup taken before the update.
pub async fn path_for(pool: &PgPool, id: Uuid) -> Result<PathBuf, AppError> {
    let row = one(pool, id).await?;
    if !row.ok {
        return Err(AppError::BadRequest(
            "that backup did not finish, so it cannot be put back".into(),
        ));
    }
    let settings = settings(pool).await?;
    let folder = settings
        .folder
        .ok_or_else(|| AppError::BadRequest("Choose a folder for backups first.".into()))?;
    let path = Path::new(&folder).join(&row.file_name);
    if !path.is_file() {
        return Err(AppError::BadRequest(
            "that backup file is no longer in the folder".into(),
        ));
    }
    Ok(path)
}

async fn one(pool: &PgPool, id: Uuid) -> Result<BackupRow, AppError> {
    sqlx::query_as(
        "SELECT id, file_name, size_bytes, started_at, finished_at, ok, message \
         FROM backups WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("that backup is not in the list".into()))
}

/// When the last backup finished cleanly.
pub async fn last_good_at(pool: &PgPool) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT finished_at FROM backups WHERE ok AND finished_at IS NOT NULL \
         ORDER BY started_at DESC LIMIT 1",
    )
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------
// PostgreSQL tools
// ---------------------------------------------------------------------------

/// Locate `pg_dump` and `pg_restore`.
#[derive(Debug, Clone)]
pub struct PgTools {
    pub dir: Option<PathBuf>,
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn has_tool(dir: &Path, name: &str) -> bool {
    dir.join(exe(name)).is_file() || dir.join(name).is_file()
}

fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|value| std::env::split_paths(&value).collect())
        .unwrap_or_default()
}

/// Find the tools, or say plainly that they are missing.
pub fn tools() -> Result<PgTools, String> {
    let from_env = std::env::var("TOWNCOMPUTE_PG_BIN_DIR")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    if let Some(dir) = from_env {
        if has_tool(&dir, "pg_dump") && has_tool(&dir, "pg_restore") {
            return Ok(PgTools { dir: Some(dir) });
        }
        return Err(format!(
            "The PostgreSQL tools were not found in {}.",
            dir.display()
        ));
    }
    for dir in path_dirs() {
        if has_tool(&dir, "pg_dump") && has_tool(&dir, "pg_restore") {
            return Ok(PgTools { dir: Some(dir) });
        }
    }
    Err("The PostgreSQL tools (pg_dump and pg_restore) are not installed.".into())
}

impl PgTools {
    fn command(&self, name: &str) -> tokio::process::Command {
        match &self.dir {
            Some(dir) if dir.join(exe(name)).is_file() => {
                tokio::process::Command::new(dir.join(exe(name)))
            }
            Some(dir) if dir.join(name).is_file() => tokio::process::Command::new(dir.join(name)),
            _ => tokio::process::Command::new(name),
        }
    }
}

// ---------------------------------------------------------------------------
// Connection details
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct DbParams {
    host: String,
    port: String,
    user: String,
    password: Option<String>,
    database: String,
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[at + 1..at + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                at += 3;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Read the parts of a `postgres://user:pass@host:port/database` URL. A
/// password is kept for `PGPASSWORD` and never printed.
fn parse_database_url(url: &str) -> Option<DbParams> {
    let rest = url
        .strip_prefix("postgres://")
        .or_else(|| url.strip_prefix("postgresql://"))?;
    let rest = rest.split('?').next().unwrap_or(rest);
    let (authority, database) = rest.rsplit_once('/')?;
    let database = database.split('?').next().unwrap_or(database);
    if database.is_empty() {
        return None;
    }
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (userinfo, hostport),
        None => ("", authority),
    };
    let (user, password) = match userinfo.split_once(':') {
        Some((user, password)) => (percent_decode(user), Some(percent_decode(password))),
        None => (percent_decode(userinfo), None),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((host, port)) => (host, port),
        None => (hostport, "5432"),
    };
    Some(DbParams {
        host: host.trim_matches(|ch| ch == '[' || ch == ']').to_string(),
        port: port.to_string(),
        user: if user.is_empty() {
            "postgres".to_string()
        } else {
            user
        },
        password: password.filter(|value| !value.is_empty()),
        database: database.to_string(),
    })
}

fn replace_database(url: &str, database: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let prefix = base
        .rsplit_once('/')
        .map(|(prefix, _)| prefix)
        .unwrap_or(base);
    match query {
        Some(query) => format!("{prefix}/{database}?{query}"),
        None => format!("{prefix}/{database}"),
    }
}

fn redact(text: &str, password: Option<&str>) -> String {
    match password {
        Some(password) if !password.is_empty() => text.replace(password, "***"),
        _ => text.to_string(),
    }
}

fn short_error(output: std::process::Output, password: Option<&str>) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let text = if stderr.trim().is_empty() {
        stdout.trim().to_string()
    } else {
        stderr.trim().to_string()
    };
    let text = redact(&text, password);
    let mut message: String = text.chars().take(400).collect();
    if text.chars().count() > 400 {
        message.push('…');
    }
    if message.is_empty() {
        format!("the command stopped with {}", output.status)
    } else {
        message
    }
}

// ---------------------------------------------------------------------------
// Running a backup
// ---------------------------------------------------------------------------

fn file_name_for(now: NaiveDateTime) -> String {
    format!("{FILE_PREFIX}{}{FILE_SUFFIX}", now.format(DATE_FORMAT))
}

/// Parse the time out of a backup file name, or None when the name is not one
/// this module wrote.
fn name_time(name: &str) -> Option<NaiveDateTime> {
    let middle = name.strip_prefix(FILE_PREFIX)?.strip_suffix(FILE_SUFFIX)?;
    if middle.len() != 15 || middle.as_bytes().get(8) != Some(&b'-') {
        return None;
    }
    NaiveDateTime::parse_from_str(middle, DATE_FORMAT).ok()
}

/// Run `pg_dump -Fc` into `path`. The password goes in `PGPASSWORD` only.
async fn dump(tools: &PgTools, params: &DbParams, path: &Path) -> Result<(), String> {
    let mut command = tools.command("pg_dump");
    command
        .arg("-Fc")
        .arg("--no-password")
        .arg("-h")
        .arg(&params.host)
        .arg("-p")
        .arg(&params.port)
        .arg("-U")
        .arg(&params.user)
        .arg("-d")
        .arg(&params.database)
        .arg("-f")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(password) = params.password.as_deref() {
        command.env("PGPASSWORD", password);
    }
    let output = command
        .output()
        .await
        .map_err(|error| format!("pg_dump could not start: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(short_error(output, params.password.as_deref()))
    }
}

/// Write one backup now. A failed dump is recorded and returned, not turned
/// into an error, so the dashboard can show what happened.
/// Set while a backup runs. "Back up now" and the nightly job share one
/// process, so one flag is enough, and it costs no database connection (a
/// held transaction would deadlock a single-connection pool).
static BACKUP_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct BackupGuard;

impl Drop for BackupGuard {
    fn drop(&mut self) {
        BACKUP_RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

pub async fn run_backup(state: &AppState) -> Result<BackupRow, AppError> {
    // One run at a time: "Back up now" and the nightly job used to collide on
    // the same second-stamped name, overwriting one dump (audit COR-14).
    if BACKUP_RUNNING
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        )
        .is_err()
    {
        return Err(AppError::BadRequest(
            "A backup is already running. Wait for it to finish, then try again.".into(),
        ));
    }
    let _guard = BackupGuard;
    let settings = settings(&state.pool).await?;
    let folder = settings
        .folder
        .clone()
        .ok_or_else(|| AppError::BadRequest("Choose a folder for backups first.".into()))?;
    let tools = tools().map_err(AppError::BadRequest)?;
    let url = state
        .database_url
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("The database address is not available.".into()))?;
    let params = parse_database_url(url)
        .ok_or_else(|| AppError::BadRequest("The database address is not valid.".into()))?;

    tokio::fs::create_dir_all(&folder).await.map_err(|error| {
        AppError::BadRequest(format!("The backup folder could not be made: {error}"))
    })?;
    let file_name = file_name_for(Local::now().naive_local());
    let path = Path::new(&folder).join(&file_name);
    if path.exists() {
        return Err(AppError::BadRequest(
            "A backup with this name already exists. Wait a moment and try again.".into(),
        ));
    }

    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO backups (file_name, started_at, ok) VALUES ($1, now(), false) RETURNING id",
    )
    .bind(&file_name)
    .fetch_one(&state.pool)
    .await?;

    let (ok, size, message) = match dump(&tools, &params, &path).await {
        Ok(()) => {
            let size = tokio::fs::metadata(&path)
                .await
                .map(|metadata| metadata.len() as i64)
                .unwrap_or(0);
            (true, size, format!("Backup finished ({file_name})."))
        }
        Err(error) => (false, 0, format!("Backup failed: {error}")),
    };

    sqlx::query(
        "UPDATE backups SET size_bytes = $2, finished_at = now(), ok = $3, message = $4 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(size)
    .bind(ok)
    .bind(&message)
    .execute(&state.pool)
    .await?;

    // Also after a failed backup: old ones still age out.
    if let Err(error) = clean_old_backups(&state.pool).await {
        tracing::warn!(%error, "old backup cleanup failed");
    }

    one(&state.pool, id).await
}

/// Delete old backup files, but never the newest one that can be read, nor any
/// newer file. The folder decides, not the database: after a restore the
/// database does not know about the newest backups. With no readable file
/// nothing is deleted.
pub async fn clean_old_backups(pool: &PgPool) -> Result<(), AppError> {
    let settings = settings(pool).await?;
    let Some(folder) = settings.folder else {
        return Ok(());
    };
    let Some(newest) = newest_readable(&folder).await else {
        return Ok(());
    };
    if let Err(error) = cleanup_except(&folder, settings.keep_days, Some(newest)).await {
        tracing::warn!(%error, "old backup cleanup failed");
    }
    Ok(())
}

/// The time of the newest backup in `folder` that `pg_restore` can read to
/// the end.
async fn newest_readable(folder: &str) -> Option<NaiveDateTime> {
    let tools = tools().ok()?;
    let mut entries = tokio::fs::read_dir(folder).await.ok()?;
    let mut found = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        if let Some(stamp) = name_time(&entry.file_name().to_string_lossy()) {
            found.push((stamp, entry.path()));
        }
    }
    found.sort_unstable();
    let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
    for (stamp, path) in found.into_iter().rev() {
        let read = tools
            .command("pg_restore")
            .arg("-f")
            .arg(nowhere)
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        if read.is_ok_and(|status| status.success()) {
            return Some(stamp);
        }
    }
    None
}

/// Delete backup files older than `keep_days` in `folder`. Only names this
/// module writes are touched.
pub async fn cleanup(folder: &str, keep_days: i32) -> Result<Vec<String>, std::io::Error> {
    cleanup_except(folder, keep_days, None).await
}

async fn cleanup_except(
    folder: &str,
    keep_days: i32,
    keep_from: Option<NaiveDateTime>,
) -> Result<Vec<String>, std::io::Error> {
    let mut removed = Vec::new();
    let cutoff = Local::now().naive_local() - chrono::Duration::days(i64::from(keep_days));
    let mut entries = tokio::fs::read_dir(folder).await?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(stamp) = name_time(&name) else {
            continue;
        };
        if stamp >= cutoff || keep_from.is_some_and(|from| stamp >= from) {
            continue;
        }
        let path = entry.path();
        if tokio::fs::metadata(&path)
            .await
            .map(|metadata| metadata.is_file())
            .unwrap_or(false)
            && tokio::fs::remove_file(&path).await.is_ok()
        {
            removed.push(name);
        }
    }
    Ok(removed)
}

// ---------------------------------------------------------------------------
// Checking a backup
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct CheckResult {
    pub ok: bool,
    pub message: String,
    pub people: i64,
    pub chats: i64,
    pub usage: i64,
    /// The throwaway database the check created. Tests use it to confirm that
    /// exactly that database was dropped, without looking at other runs.
    pub check_database: String,
}

/// "1 person", "3 people": the count with the right word.
pub fn plural(count: i64, singular: &str, plural_form: &str) -> String {
    format!(
        "{count} {}",
        if count == 1 { singular } else { plural_form }
    )
}

fn safe_identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

async fn create_database(pool: &PgPool, name: &str) -> Result<(), AppError> {
    if !safe_identifier(name) {
        return Err(AppError::BadRequest(
            "that database name cannot be used".into(),
        ));
    }
    // DDL such as CREATE DATABASE cannot go through a prepared statement.
    sqlx::raw_sql(&format!("CREATE DATABASE \"{name}\""))
        .execute(pool)
        .await?;
    Ok(())
}

async fn drop_database(pool: &PgPool, name: &str) {
    if !safe_identifier(name) {
        return;
    }
    // Autovacuum can start on the freshly restored database and will not let
    // `WITH (FORCE)` terminate it (that is not permitted). Retry a plain drop
    // for a few seconds instead; the worker finishes and releases the database.
    for attempt in 0..40 {
        match sqlx::raw_sql(&format!("DROP DATABASE IF EXISTS \"{name}\""))
            .execute(pool)
            .await
        {
            Ok(_) => return,
            Err(error) => {
                if attempt == 39 {
                    tracing::warn!(%error, %name, "could not drop a restore-check database");
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        }
    }
}

/// Restore `path` into a database called `name` with `pg_restore`.
async fn restore(
    tools: &PgTools,
    params: &DbParams,
    name: &str,
    path: &Path,
) -> Result<(), String> {
    let mut command = tools.command("pg_restore");
    command
        .arg("--no-password")
        .arg("--no-owner")
        .arg("-h")
        .arg(&params.host)
        .arg("-p")
        .arg(&params.port)
        .arg("-U")
        .arg(&params.user)
        .arg("-d")
        .arg(name)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(password) = params.password.as_deref() {
        command.env("PGPASSWORD", password);
    }
    let output = command
        .output()
        .await
        .map_err(|error| format!("pg_restore could not start: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(short_error(output, params.password.as_deref()))
    }
}

async fn count_rows(url: &str, name: &str) -> Result<(i64, i64, i64), String> {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&replace_database(url, name))
        .await
        .map_err(|error| format!("the restored database could not be opened: {error}"))?;
    let people: i64 = sqlx::query_scalar("SELECT count(*) FROM people")
        .fetch_one(&pool)
        .await
        .map_err(|error| format!("the restored database has no people table: {error}"))?;
    let chats: i64 = sqlx::query_scalar("SELECT count(*) FROM chats")
        .fetch_one(&pool)
        .await
        .map_err(|error| format!("the restored database has no chats table: {error}"))?;
    let usage: i64 = sqlx::query_scalar("SELECT count(*) FROM usage_receipts")
        .fetch_one(&pool)
        .await
        .map_err(|error| format!("the restored database has no usage table: {error}"))?;
    pool.close().await;
    Ok((people, chats, usage))
}

/// Restore one saved backup into a throwaway database, count some rows, and
/// drop it again. The live database is never touched.
///
/// It runs in its own task, so a closed browser does not stop it half way and
/// leave the copy behind.
pub async fn check_backup(state: &AppState, id: Uuid) -> Result<CheckResult, AppError> {
    let state = state.clone();
    tokio::spawn(async move { restore_and_count(&state, id).await })
        .await
        .map_err(|error| {
            tracing::error!(%error, "the backup check stopped");
            AppError::BadRequest("This backup could not be checked.".into())
        })?
}

/// Drop check databases that a stopped service left behind.
async fn drop_left_over_checks(pool: &PgPool) -> Result<(), sqlx::Error> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT datname::text FROM pg_database \
         WHERE datname ~ '^towncompute_restore_check_[0-9a-f]{12}$'",
    )
    .fetch_all(pool)
    .await?;
    for name in names {
        drop_database(pool, &name).await;
    }
    Ok(())
}

async fn restore_and_count(state: &AppState, id: Uuid) -> Result<CheckResult, AppError> {
    let row = one(&state.pool, id).await?;
    let settings = settings(&state.pool).await?;
    let folder = settings
        .folder
        .ok_or_else(|| AppError::BadRequest("Choose a folder for backups first.".into()))?;
    let path = Path::new(&folder).join(&row.file_name);
    if !path.is_file() {
        return Err(AppError::BadRequest(
            "That backup file is no longer in the folder.".into(),
        ));
    }
    let tools = tools().map_err(AppError::BadRequest)?;
    let url = state
        .database_url
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("The database address is not available.".into()))?;
    let params = parse_database_url(url)
        .ok_or_else(|| AppError::BadRequest("The database address is not valid.".into()))?;

    let name = format!(
        "towncompute_restore_check_{}",
        &Uuid::new_v4().simple().to_string()[..12]
    );
    create_database(&state.pool, &name).await?;
    let restored = restore(&tools, &params, &name, &path).await;
    let counted = match &restored {
        Ok(()) => count_rows(url, &name).await,
        Err(error) => Err(error.clone()),
    };
    drop_database(&state.pool, &name).await;

    let (people, chats, usage) = counted.map_err(|error| {
        AppError::BadRequest(format!("This backup could not be checked: {error}"))
    })?;
    Ok(CheckResult {
        ok: true,
        message: format!(
            "This backup works: {}, {}",
            plural(people, "person", "people"),
            plural(chats, "chat", "chats")
        ),
        people,
        chats,
        usage,
        check_database: name,
    })
}

// ---------------------------------------------------------------------------
// Restoring for real, from the command line
// ---------------------------------------------------------------------------

/// `towncompute-service restore --file <dump> --into <new_db_name>`.
///
/// Refuses a database that already exists, so a live database can never be
/// overwritten by accident.
pub async fn restore_into_new_database(
    database_url: &str,
    file: &Path,
    into: &str,
) -> Result<(), String> {
    if !safe_identifier(into) {
        return Err(
            "the new database name may use only lowercase letters, digits and underscores".into(),
        );
    }
    if !file.is_file() {
        return Err(format!("no backup file at {}", file.display()));
    }
    let tools = tools()?;
    let params = parse_database_url(database_url)
        .ok_or_else(|| "DATABASE_URL is not a postgres URL".to_string())?;

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(database_url)
        .await
        .map_err(|error| format!("could not reach the database: {error}"))?;
    let exists: Option<i32> = sqlx::query_scalar("SELECT 1 FROM pg_database WHERE datname = $1")
        .bind(into)
        .fetch_optional(&pool)
        .await
        .map_err(|error| format!("could not check for that database: {error}"))?;
    if exists.is_some() {
        let message = format!("a database called {into} already exists; choose a new name");
        pool.close().await;
        return Err(message);
    }
    create_database(&pool, into)
        .await
        .map_err(|error| error.to_string())?;
    let restored = restore(&tools, &params, into, file).await;
    pool.close().await;
    match restored {
        Ok(()) => Ok(()),
        Err(error) => {
            // Leave nothing half-restored behind.
            let cleanup_pool = sqlx::postgres::PgPoolOptions::new()
                .max_connections(1)
                .connect(database_url)
                .await;
            if let Ok(cleanup_pool) = cleanup_pool {
                drop_database(&cleanup_pool, into).await;
                cleanup_pool.close().await;
            }
            Err(format!("the restore failed: {error}"))
        }
    }
}

/// Every minute: once a day at the chosen time, run the nightly backup when it
/// is on, and delete old backups whether it is on or not.
pub async fn run_scheduler(state: AppState) {
    if let Err(error) = drop_left_over_checks(&state.pool).await {
        tracing::warn!(%error, "could not look for left-over restore-check databases");
    }
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_run: Option<NaiveDate> = None;
    let mut last_clean: Option<NaiveDate> = None;
    loop {
        ticker.tick().await;
        let Ok(settings) = settings(&state.pool).await else {
            continue;
        };
        if settings.folder.is_none() {
            continue;
        }
        let Ok(at) = NaiveTime::parse_from_str(&settings.daily_time, "%H:%M") else {
            continue;
        };
        let now = Local::now();
        let today = now.date_naive();
        if now.time() < at {
            continue;
        }
        if settings.enabled && last_run != Some(today) {
            last_run = Some(today);
            match run_backup(&state).await {
                Ok(row) => {
                    tracing::info!(file = %row.file_name, ok = row.ok, "nightly backup finished")
                }
                Err(error) => tracing::error!(%error, "nightly backup did not run"),
            }
        }
        if last_clean != Some(today) {
            last_clean = Some(today);
            if let Err(error) = clean_old_backups(&state.pool).await {
                tracing::warn!(%error, "old backup cleanup failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_file_names_have_a_time() {
        assert!(name_time("towncompute-20261204-023000.dump").is_some());
        assert!(name_time("towncompute-20261204-023000.dump.bak").is_none());
        assert!(name_time("backup-20261204-023000.dump").is_none());
        assert!(name_time("towncompute-notes.dump").is_none());
        assert!(name_time("towncompute-20261204-023000.txt").is_none());
    }

    #[test]
    fn url_parts_are_read_without_exposing_the_password() {
        let params = parse_database_url("postgres://user:p%40ss@127.0.0.1:5544/mydb").expect("url");
        assert_eq!(params.host, "127.0.0.1");
        assert_eq!(params.port, "5544");
        assert_eq!(params.user, "user");
        assert_eq!(params.password.as_deref(), Some("p@ss"));
        assert_eq!(params.database, "mydb");
    }

    #[test]
    fn an_error_message_never_keeps_the_password() {
        let status = if cfg!(windows) {
            std::process::Command::new("cmd")
                .args(["/c", "exit 1"])
                .status()
        } else {
            std::process::Command::new("false").status()
        }
        .expect("a failing process");
        let output = std::process::Output {
            status,
            stdout: Vec::new(),
            stderr: b"password s3cret failed".to_vec(),
        };
        let message = short_error(output, Some("s3cret"));
        assert!(!message.contains("s3cret"), "got {message}");
        assert!(message.contains("***"));
    }

    #[test]
    fn plural_says_one_person_and_many_people() {
        assert_eq!(plural(0, "person", "people"), "0 people");
        assert_eq!(plural(1, "person", "people"), "1 person");
        assert_eq!(plural(2, "person", "people"), "2 people");
        assert_eq!(plural(1, "chat", "chats"), "1 chat");
        assert_eq!(plural(5, "chat", "chats"), "5 chats");
    }

    #[test]
    fn replace_database_swaps_only_the_name() {
        assert_eq!(
            replace_database("postgres://u:p@h:1/old", "new"),
            "postgres://u:p@h:1/new"
        );
    }
}
