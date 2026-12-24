//! What the engine remembers between starts, in one small file.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HubRef {
    /// The hub's key id. The link accepts this key and no other.
    pub id: String,
    /// `ip:port`, in the order to try.
    pub addresses: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HelperRef {
    pub name: String,
    pub os: String,
    pub joined_at: i64,
    /// This hub's own key id when that computer was last let in.
    #[serde(default)]
    pub hub_key: Option<String>,
}

/// Says the same thing at most once a minute, so that nobody outside can fill
/// the log.
#[derive(Default)]
pub struct Seldom(Mutex<Option<(std::time::Instant, u64)>>);

impl Seldom {
    /// `Some(n)`: say it now; `n` times were left out since the last time.
    pub fn now(&self) -> Option<u64> {
        let mut last = lock(&self.0);
        match &mut *last {
            Some((at, skipped)) if at.elapsed() < std::time::Duration::from_secs(60) => {
                *skipped += 1;
                None
            }
            _ => {
                let skipped = last.map_or(0, |(_, skipped)| skipped);
                *last = Some((std::time::Instant::now(), 0));
                Some(skipped)
            }
        }
    }
}

/// One unused invitation. Only the hash of its secret is kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Invite {
    pub hash: String,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// This computer's own key id when it last linked to its hub. Another id
    /// now means that the key file was lost.
    pub own_id: Option<String>,
    /// Helper: the hub that accepted this computer.
    pub hub: Option<HubRef>,
    /// Hub: every computer that may link, by key id.
    pub helpers: BTreeMap<String, HelperRef>,
    pub invites: Vec<Invite>,
    pub offered: BTreeSet<String>,
    pub folders: Vec<PathBuf>,
    /// The shown name of a model file in the engine's own folder.
    pub names: BTreeMap<String, String>,
    pub onboarding_completed: bool,
    pub manual_pause: bool,
    pub auto_pause_on_battery: bool,
    pub thermal_limit_c: Option<f32>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            own_id: None,
            hub: None,
            helpers: BTreeMap::new(),
            invites: Vec::new(),
            offered: BTreeSet::new(),
            folders: Vec::new(),
            names: BTreeMap::new(),
            onboarding_completed: false,
            manual_pause: false,
            // The same defaults as LUCID.
            auto_pause_on_battery: true,
            thermal_limit_c: Some(75.0),
        }
    }
}

pub struct Store {
    path: PathBuf,
    saved: Mutex<Saved>,
}

impl Store {
    /// A damaged file stops the engine: starting empty would forget which
    /// computers are trusted.
    pub fn open(path: PathBuf) -> Result<Self> {
        let saved = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is damaged", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(error) => return Err(error).context(path.display().to_string()),
        };
        Ok(Self {
            path,
            saved: Mutex::new(saved),
        })
    }

    pub fn get(&self) -> Saved {
        lock(&self.saved).clone()
    }

    /// Change and save in one step. If the save fails, nothing changes.
    pub fn change<T>(&self, change: impl FnOnce(&mut Saved) -> T) -> Result<T> {
        let mut saved = lock(&self.saved);
        let mut next = saved.clone();
        let out = change(&mut next);
        if next != *saved {
            write_private(&self.path, &serde_json::to_vec_pretty(&next)?)?;
            *saved = next;
        }
        Ok(out)
    }
}

/// A lock that a panic elsewhere cannot make unusable.
pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn hash(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

pub fn random_secret() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex(&bytes)
}

/// Write a file that only this account can read. A full disk or a power cut
/// leaves the old file, or no file, but never half a file.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let part = path.with_added_extension("part");
    write(path, bytes, &part, false)
}

/// `close`: the file moves to a folder that is open to others, so it needs its
/// own rights. `part` is in the engine's closed folder the whole time.
fn write(path: &Path, bytes: &[u8], part: &Path, close: bool) -> Result<()> {
    let _ = std::fs::remove_file(part);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(part)
        .with_context(|| format!("create {}", part.display()))?;
    if close {
        protect(part)?;
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(part, path).with_context(|| format!("save {}", path.display()))
}

/// The secret for the control routes. It is in LUCID's own file, so the
/// service and the scripts read the same file with either engine. A secret
/// that LUCID left is replaced: on Windows every user could read it.
pub fn control_token(path: &Path, engine_dir: &Path) -> Result<String> {
    let ours = engine_dir.join("token-hash");
    if let Ok(text) = std::fs::read_to_string(path) {
        let token = text.trim();
        if std::fs::read_to_string(&ours).is_ok_and(|known| known == hash(token)) {
            protect(path)?;
            return Ok(token.to_string());
        }
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let token = random_secret();
    write(path, token.as_bytes(), &engine_dir.join("token.part"), true)?;
    write_private(&ours, hash(&token).as_bytes())?;
    Ok(token)
}

/// Close a file or folder of the engine: leave access for
/// only the system, the administrators and the account that runs the engine.
#[cfg(windows)]
pub fn protect(path: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let all = if path.is_dir() { "(OI)(CI)F" } else { "F" };
    let mut command = std::process::Command::new("icacls");
    command.creation_flags(0x0800_0000); // no window
    command.arg(path).args(["/inheritance:r", "/grant:r"]);
    command.arg(format!("*S-1-5-18:{all}"));
    command.arg(format!("*S-1-5-32-544:{all}"));
    if let Ok(user) = std::env::var("USERNAME") {
        if !user.is_empty() && !user.ends_with('$') && user != "SYSTEM" {
            command.arg(format!("{user}:{all}"));
        }
    }
    let out = command.output().context("run icacls")?;
    anyhow::ensure!(out.status.success(), "could not protect {}", path.display());
    Ok(())
}

#[cfg(not(windows))]
pub fn protect(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if path.is_dir() { 0o700 } else { 0o600 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}
