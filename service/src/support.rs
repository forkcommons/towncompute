//! Support bundle (plan step 5): one download for a person helping a hub.
//!
//! The bundle holds only what is needed to understand a problem: versions,
//! the installer's hardware check, status output, the system status report,
//! the last log lines and the organization settings with every secret and
//! member email removed. It never reads chats, member records or personal
//! data.
//!
//! No ZIP crate is in the lock file, so the bundle is a `.tar.gz` written by
//! hand: an ordinary tar archive in a gzip stream made of stored (uncompressed)
//! deflate blocks. Both formats are simple and this keeps the no-new-packages
//! rule.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

use crate::accounts::require_admin;
use crate::auth::StaffSession;
use crate::{AppError, AppState};

const LOG_LINES: usize = 500;

/// `GET /admin/support/bundle` (admin session): build and send the archive.
pub async fn bundle(
    State(state): State<AppState>,
    staff: StaffSession,
) -> Result<Response, AppError> {
    require_admin(&state.pool, &staff).await?;
    let bytes = build_bundle(&state)
        .await
        .map_err(AppError::PlainBadRequest)?;
    crate::audit::record_staff(
        &state.pool,
        &staff,
        crate::audit::SUPPORT_BUNDLE,
        None,
        None,
        json!({ "bytes": bytes.len() }),
    )
    .await;
    let name = format!(
        "towncompute-support-{}.tar.gz",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    );
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
        .unwrap_or_else(|_| {
            HeaderValue::from_static("attachment; filename=\"towncompute-support.tar.gz\"")
        });
    Ok((
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/gzip"),
            ),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        bytes,
    )
        .into_response())
}

/// Everything in the bundle, before packing.
///
/// Only the files named below are read. In particular nothing is ever read
/// from `<data dir>/acme/`, which holds the HTTPS account key and the
/// certificate's private key.
pub async fn collect_files(state: &AppState) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut redactor = Redactor::default();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    let mut readme = String::new();
    readme.push_str("TownCompute support bundle\n");
    readme.push_str("=========================\n\n");
    readme
        .push_str("This archive helps someone who supports TownCompute understand a problem.\n\n");
    readme.push_str("What is inside:\n");
    readme.push_str("  version.txt          TownCompute version and where it runs\n");
    readme.push_str("  lucid-source.txt     the AI engine build (SOURCE.txt from the install)\n");
    readme.push_str("  hardware-check.json  the installer's hardware check for this computer\n");
    readme.push_str(
        "  status-command.txt   the output of the status command (hubctl or towncompute-status)\n",
    );
    readme.push_str("  system-status.json   the System status report\n");
    readme.push_str(
        "  logs/                the last 500 lines of the service, supervisor and AI engine logs\n",
    );
    readme.push_str("  org-settings.json    organization settings with secrets removed\n\n");
    readme.push_str("What was removed:\n");
    readme.push_str("  Passwords, API keys, tokens (including LUCID control tokens and join\n");
    readme.push_str("  codes), session ids, the encryption key and SMTP passwords. Every member\n");
    readme.push_str("  email address is replaced with member-1, member-2, and so on.\n\n");
    readme.push_str("What was never collected:\n");
    readme.push_str("  Chats, chat history, member records and other personal data.\n");
    readme.push_str("  The acme folder: the HTTPS account key and certificate private key.\n");

    let mut version = format!("TownCompute {}\n", crate::updates::current_version());
    version.push_str(&format!("System: {}\n", std::env::consts::OS));
    version.push_str(&format!(
        "Data folder: {}\n",
        state.data_dir.to_string_lossy()
    ));
    if let Ok(host) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")) {
        version.push_str(&format!("Computer name: {host}\n"));
    }

    let home = state.data_dir.parent().map(Path::to_path_buf);
    let lucid_source = home
        .as_ref()
        .map(|root| root.join("lucid").join("SOURCE.txt"))
        .filter(|path| path.is_file())
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_else(|| "SOURCE.txt was not found beside the data folder.\n".to_string());

    let hardware = std::fs::read_to_string(state.data_dir.join("hardware-check.json"))
        .unwrap_or_else(|_| {
            "No hardware check was saved by the installer on this computer.\n".to_string()
        });

    let status_text = status_command_output().await;

    let report = crate::health::collect(state).await;
    let system_status = serde_json::to_string_pretty(&report)
        .unwrap_or_else(|_| "{\"error\":\"could not write the system status\"}".to_string());

    let settings = org_settings_without_secrets(&state.pool)
        .await
        .map_err(|error| format!("The organization settings could not be read: {error}"))?;

    let logs = collect_logs(home.as_deref()).await;

    files.push(("version.txt".into(), redactor.text(&version).into_bytes()));
    files.push((
        "lucid-source.txt".into(),
        redactor.text(&lucid_source).into_bytes(),
    ));
    files.push((
        "hardware-check.json".into(),
        redactor.text(&hardware).into_bytes(),
    ));
    files.push((
        "status-command.txt".into(),
        redactor.text(&status_text).into_bytes(),
    ));
    files.push((
        "system-status.json".into(),
        redactor.text(&system_status).into_bytes(),
    ));
    for (name, text) in logs {
        files.push((name, redactor.text(&text).into_bytes()));
    }
    files.push((
        "org-settings.json".into(),
        redactor.text(&settings).into_bytes(),
    ));
    files.push(("README.txt".into(), readme.into_bytes()));
    Ok(files)
}

async fn build_bundle(state: &AppState) -> Result<Vec<u8>, String> {
    let files = collect_files(state).await?;
    let tar = write_tar(&files);
    Ok(gzip_stored(&tar))
}

/// The organization settings row as JSON, with secret-looking keys and every
/// email address removed before it is ever written.
pub async fn org_settings_without_secrets(pool: &sqlx::PgPool) -> Result<String, sqlx::Error> {
    let value: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(o) FROM org_settings o")
        .fetch_optional(pool)
        .await?;
    let mut value = value.unwrap_or(Value::Null);
    strip_secret_keys(&mut value);
    Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
}

fn secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("password")
        || lower.contains("secret")
        || lower.contains("token")
        || lower.contains("ciphertext")
        || lower.contains("nonce")
        || lower == "key"
        || lower.ends_with("_key")
        || lower.contains("api_key")
        || lower.contains("enc_key")
        || lower.contains("private")
}

fn strip_secret_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if secret_key(key) {
                    *child = Value::String("[removed]".into());
                } else {
                    strip_secret_keys(child);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_secret_keys(item);
            }
        }
        _ => {}
    }
}

/// Replace secret-looking values and member email addresses in free text.
#[derive(Default)]
pub struct Redactor {
    emails: HashMap<String, String>,
}

impl Redactor {
    pub fn text(&mut self, input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut word = String::new();
        let mut previous = String::new();
        for ch in input.chars() {
            if ch.is_whitespace() {
                self.flush_word(&mut word, &mut previous, &mut out);
                out.push(ch);
            } else {
                word.push(ch);
            }
        }
        self.flush_word(&mut word, &mut previous, &mut out);
        out
    }

    fn flush_word(&mut self, word: &mut String, previous: &mut String, out: &mut String) {
        if word.is_empty() {
            return;
        }
        if previous.eq_ignore_ascii_case("bearer") {
            out.push_str("[removed]");
        } else if let Some((key, _value)) = word.split_once('=') {
            if secret_key(key) {
                out.push_str(key);
                out.push_str("=[removed]");
            } else {
                let masked = self.words(word);
                out.push_str(&masked);
            }
        } else {
            let masked = self.words(word);
            out.push_str(&masked);
        }
        previous.clear();
        previous.push_str(word);
        word.clear();
    }

    /// One whitespace-delimited word: first mask whole tokens, then emails.
    fn words(&mut self, word: &str) -> String {
        let mut value = word.to_string();
        if let Some(rest) = value.strip_prefix("tcjoin1.") {
            let keep_dot = rest.len();
            if keep_dot > 8 {
                return "tcjoin1.[removed]".to_string();
            }
        }
        if value.starts_with("tc_session=") {
            return "tc_session=[removed]".to_string();
        }
        if value.starts_with("tc_") && value.len() > 12 {
            return "tc_[removed]".to_string();
        }
        // Common provider key shapes, wherever they appear.
        if value.starts_with("sk-") && value.len() > 8 {
            return "[removed]".to_string();
        }
        // JSON-shaped pairs such as `"api_key":"sk-..."`: keep the name, drop
        // the value. The whitespace splitter cannot see inside these.
        if let Some((name, _rest)) = value.split_once(':') {
            if secret_key(name.trim_matches('"')) {
                return format!("{name}:[removed]");
            }
        }
        value = self.emails_in(&value);
        value
    }

    fn emails_in(&mut self, value: &str) -> String {
        let chars: Vec<char> = value.chars().collect();
        let mut out = String::with_capacity(value.len());
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '@' {
                let mut start = i;
                while start > 0 && is_email_char(chars[start - 1]) {
                    start -= 1;
                }
                let mut end = i + 1;
                while end < chars.len() && is_email_char(chars[end]) {
                    end += 1;
                }
                let email: String = chars[start..end].iter().collect();
                if start < i && email[i - start + 1..].contains('.') {
                    out.push_str(&self.alias(&email));
                    i = end;
                    continue;
                }
            }
            out.push(chars[i]);
            i += 1;
        }
        out
    }

    fn alias(&mut self, email: &str) -> String {
        let key = email.to_ascii_lowercase();
        if let Some(alias) = self.emails.get(&key) {
            return alias.clone();
        }
        let alias = format!("member-{}", self.emails.len() + 1);
        self.emails.insert(key, alias.clone());
        alias
    }
}

fn is_email_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '%' | '+' | '-' | '@')
}

/// The status command's output, or a plain note when it cannot be run.
pub async fn status_command_output() -> String {
    let Some((program, args)) = status_command() else {
        return "The status command was not found on this computer.\n".to_string();
    };
    let mut command = tokio::process::Command::new(program);
    command
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(30), command.output()).await {
        Ok(Ok(output)) => {
            let mut text = String::from_utf8_lossy(&output.stdout).to_string();
            let errors = String::from_utf8_lossy(&output.stderr);
            if !errors.trim().is_empty() {
                text.push_str("\n[stderr]\n");
                text.push_str(&errors);
            }
            if text.trim().is_empty() {
                "The status command printed nothing.\n".to_string()
            } else {
                text
            }
        }
        Ok(Err(_)) => "The status command could not be run.\n".to_string(),
        Err(_) => "The status command took too long and was stopped.\n".to_string(),
    }
}

fn status_command() -> Option<(String, Vec<String>)> {
    let install = std::env::var("TOWNCOMPUTE_INSTALL_DIR")
        .ok()
        .filter(|value| !value.trim().is_empty());
    if cfg!(windows) {
        let script = install
            .map(PathBuf::from)
            .map(|dir| dir.join("scripts").join("hubctl.ps1"))
            .filter(|path| path.is_file())?;
        return Some((
            "powershell.exe".into(),
            vec![
                "-NoProfile".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-File".into(),
                script.to_string_lossy().to_string(),
                "status".into(),
            ],
        ));
    }
    let mut candidates = Vec::new();
    if let Some(dir) = &install {
        candidates.push(PathBuf::from(dir).join("bin").join("towncompute-status"));
    }
    if cfg!(target_os = "macos") {
        candidates.push(PathBuf::from(
            "/usr/local/towncompute/bin/towncompute-status",
        ));
    } else {
        candidates.push(PathBuf::from("/opt/towncompute/bin/towncompute-status"));
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .map(|path| (path.to_string_lossy().to_string(), Vec::new()))
}

/// Last 500 lines of the service, supervisor and LUCID logs.
pub async fn collect_logs(home: Option<&Path>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, candidates) in log_candidates(home) {
        let mut text = String::new();
        let mut found = false;
        for path in candidates {
            if !path.is_file() {
                continue;
            }
            found = true;
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&format!("===== {} =====\n", path.display()));
            text.push_str(&tail_file(&path, LOG_LINES).await);
            break;
        }
        if !found {
            // Linux runs the parts under systemd, which keeps their output in
            // the journal rather than in log files.
            if cfg!(all(unix, not(target_os = "macos"))) {
                text = match name {
                    "service" => journal_tail("towncompute").await,
                    "lucid" => journal_tail("towncompute-lucid").await,
                    _ => "On Linux, systemd is the supervisor. Its output for the\
                          service is in the service log in this bundle.\n"
                        .to_string(),
                };
            } else {
                text = format!("No {name} log file was found on this computer.\n");
            }
        }
        out.push((format!("logs/{name}.log"), text));
    }
    out
}

/// The last log lines systemd kept for one unit, or a plain note.
async fn journal_tail(unit: &str) -> String {
    let mut command = tokio::process::Command::new("journalctl");
    command
        .args(["--no-pager", "-n", "500", "-u", unit])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(20), command.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout).to_string();
            if text.trim().is_empty() {
                format!("systemd has no log lines for {unit}.\n")
            } else {
                text
            }
        }
        _ => format!("No log for {unit} could be read from the system journal.\n"),
    }
}

fn log_candidates(home: Option<&Path>) -> Vec<(&'static str, Vec<PathBuf>)> {
    let mut service = Vec::new();
    let mut supervisor = Vec::new();
    let mut lucid = Vec::new();
    if cfg!(windows) {
        if let Some(root) = home {
            let logs = root.join("logs");
            service.extend(newest_matching(&logs, "service-", ".log"));
            supervisor.push(logs.join("supervisor.log"));
            lucid.extend(newest_matching(&logs, "lucid-", ".log"));
        }
    } else if cfg!(target_os = "macos") {
        let dir = std::env::var("TOWNCOMPUTE_LOG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/Library/Logs/TownCompute"));
        service.push(dir.join("service.log"));
        supervisor.push(dir.join("supervisor.log"));
        lucid.push(dir.join("lucid.log"));
    } else if let Some(root) = home {
        let logs = root.join("logs");
        service.extend(newest_matching(&logs, "service", ".log"));
        supervisor.push(logs.join("supervisor.log"));
        lucid.extend(newest_matching(&logs, "lucid", ".log"));
    }
    vec![
        ("service", service),
        ("supervisor", supervisor),
        ("lucid", lucid),
    ]
}

fn newest_matching(dir: &Path, prefix: &str, suffix: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.starts_with(prefix) || !name.ends_with(suffix) || name.ends_with(".err") {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if newest
            .as_ref()
            .map(|(time, _)| modified > *time)
            .unwrap_or(true)
        {
            newest = Some((modified, path));
        }
    }
    newest.map(|(_, path)| path)
}

async fn tail_file(path: &Path, lines: usize) -> String {
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return format!("{} could not be read.\n", path.display());
    };
    // Logs are small; read the whole file, then keep the last lines.
    let mut text = String::new();
    if file.read_to_string(&mut text).await.is_err() {
        return format!("{} is not text TownCompute can read.\n", path.display());
    }
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

/// A ustar archive. Names are short and ASCII; sizes are small.
pub fn write_tar(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, data) in files {
        let mut header = [0u8; 512];
        put_str(&mut header, 0, 100, name);
        put_octal(&mut header, 100, 8, 0o644);
        put_octal(&mut header, 108, 8, 0);
        put_octal(&mut header, 116, 8, 0);
        put_octal(&mut header, 124, 12, data.len() as u64);
        put_octal(&mut header, 136, 12, 0);
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        put_str(&mut header, 265, 32, "towncompute");
        put_str(&mut header, 297, 32, "towncompute");
        let checksum: u32 = header.iter().map(|byte| *byte as u32).sum();
        let text = format!("{checksum:06o}\0 ");
        header[148..156].copy_from_slice(&text.as_bytes()[..8]);
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        let padding = (512 - (data.len() % 512)) % 512;
        out.extend(std::iter::repeat_n(0u8, padding));
    }
    out.extend(std::iter::repeat_n(0u8, 1024));
    out
}

fn put_str(header: &mut [u8; 512], offset: usize, len: usize, value: &str) {
    let bytes = value.as_bytes();
    let take = bytes.len().min(len.saturating_sub(1));
    header[offset..offset + take].copy_from_slice(&bytes[..take]);
}

fn put_octal(header: &mut [u8; 512], offset: usize, len: usize, value: u64) {
    let text = format!("{value:0width$o}\0", width = len - 1);
    header[offset..offset + len].copy_from_slice(&text.as_bytes()[..len]);
}

/// A gzip stream whose deflate blocks are stored (uncompressed). Every gzip
/// reader accepts this; it keeps the writer dependency-free.
pub fn gzip_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 65535 * 5 + 64);
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03]);
    let mut offset = 0;
    if data.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
    }
    while offset < data.len() {
        let len = (data.len() - offset).min(65535);
        let final_block = offset + len >= data.len();
        out.push(if final_block { 0x01 } else { 0x00 });
        out.extend_from_slice(&(len as u16).to_le_bytes());
        out.extend_from_slice(&(!(len as u16)).to_le_bytes());
        out.extend_from_slice(&data[offset..offset + len]);
        offset += len;
    }
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_and_settings_scrubbing() {
        let mut redactor = Redactor::default();
        let text = redactor.text("mail bob@example.test and amy@example.test; SMTP_PASSWORD=hunter2 tcjoin1.abcdefghijkl");
        assert!(text.contains("member-1"));
        assert!(text.contains("member-2"));
        assert!(!text.contains("bob@example.test"));
        assert!(text.contains("SMTP_PASSWORD=[removed]"));
        assert!(!text.contains("tcjoin1.abcdefghijkl"));
    }

    #[test]
    fn secret_keys_are_stripped() {
        let mut value = json!({"org_name":"Town", "smtp_password_ciphertext":"abc", "lucid_base_url":"http://x"});
        strip_secret_keys(&mut value);
        assert_eq!(value["smtp_password_ciphertext"], "[removed]");
        assert_eq!(value["org_name"], "Town");
    }

    #[test]
    fn json_shaped_secrets_are_redacted() {
        let mut redactor = Redactor::default();
        let text = redactor.text("body {\"api_key\":\"sk-live-1234567890\", \"org\":\"Town\"}");
        assert!(!text.contains("sk-live-1234567890"), "{text}");
        assert!(text.contains("\"api_key\":[removed]"), "{text}");
        assert!(text.contains("Town"), "non-secret values stay: {text}");
        let plain = Redactor::default().text("upstream said sk-abcdefghijkl and stopped");
        assert!(!plain.contains("sk-abcdefghijkl"), "{plain}");
    }

    #[test]
    fn tar_has_the_expected_name_and_data() {
        let tar = write_tar(&[("hello.txt".to_string(), b"hi".to_vec())]);
        assert_eq!(&tar[..9], b"hello.txt");
        assert_eq!(&tar[512..514], b"hi");
        assert_eq!(tar.len(), 512 + 512 + 1024);
    }

    #[test]
    fn gzip_round_trip_through_a_tiny_reader() {
        let data = vec![b'x'; 70_000];
        let packed = gzip_stored(&data);
        let mut offset = 10;
        let mut out = Vec::new();
        loop {
            let header = packed[offset];
            offset += 1;
            let len = u16::from_le_bytes([packed[offset], packed[offset + 1]]) as usize;
            offset += 4;
            out.extend_from_slice(&packed[offset..offset + len]);
            offset += len;
            if header & 1 == 1 {
                break;
            }
        }
        assert_eq!(out, data);
    }
}
