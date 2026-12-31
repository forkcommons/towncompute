//! ForkCommons Agent-Ready Standard v1.0 runtime surface for TownCompute.
//!
//! Provides:
//! - Level 0 public discovery: `/robots.txt`, `/llms.txt`
//! - Level 2 structured read-only public data: `/api/public/info`, `/api/public/openapi.json`
//! - Level 3 operator-controlled delegated agency: `/admin/agent-access*` and `POST /agent/mcp`
//! - Hard human-only gate middleware (`agent_token_gate`) blocking `tc_agent_` tokens from every
//!   endpoint other than `/agent/mcp`
//! - Locked, atomic, fail-closed sidecar persistence (`<data_dir>/agent-access.json`)
//! - Blocking file I/O decoupled from `MemoryState` and offloaded via `tokio::task::spawn_blocking`
//! - Monotonic, 4096-key bounded sliding-window rate limiting
//! - Zero-disk-churn in-memory `rejected_summary` and unattributed `ping_count` counters

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, Extension, FromRequestParts, Path as AxumPath, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use chrono::{DateTime, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::accounts::require_admin;
use crate::auth::StaffSession;
use crate::{audit, error_response_code, restrict_private, AppError, AppState};

pub const STANDARD_VERSION: &str = "1.0";
pub const READINESS_LEVEL: u8 = 3;
pub const FILE_NAME: &str = "agent-access.json";
pub const LOCK_FILE_NAME: &str = "agent-access.json.lock";
pub const ENV_STATE_PATH: &str = "TOWNCOMPUTE_AGENT_ACCESS_PATH";

pub const TOKEN_PREFIX: &str = "tc_agent_";
pub const ALLOWED_SCOPES: &[&str] = &["read:health", "read:models", "read:usage"];

pub const MIN_TTL_SECONDS: i64 = 60;
pub const MAX_TTL_SECONDS: i64 = 315_360_000; // 10 years
pub const DEFAULT_TTL_SECONDS: i64 = 2_592_000; // 30 days
pub const MIN_RATE_LIMIT_RPM: u32 = 1;
pub const MAX_RATE_LIMIT_RPM: u32 = 600;
pub const DEFAULT_RATE_LIMIT_RPM: u32 = 60;
pub const PUBLIC_RATE_LIMIT_RPM: u32 = 60;
pub const MAX_LABEL_LEN: usize = 80;
pub const MAX_AUDIT_ENTRIES: usize = 500;
pub const MAX_RATE_LIMIT_KEYS: usize = 4096;
pub const MAX_MCP_BODY_BYTES: usize = 65_536;
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
pub const MCP_ENDPOINT: &str = "/agent/mcp";

const RATE_WINDOW: Duration = Duration::from_secs(60);
const FILE_LOCK_TIMEOUT: Duration = Duration::from_secs(2);

const AI_TRAINING_BOTS: &[&str] = &[
    "GPTBot",
    "ClaudeBot",
    "CCBot",
    "Google-Extended",
    "Bytespider",
    "Applebot-Extended",
    "Meta-ExternalAgent",
    "Amazonbot",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentPolicy {
    pub public_agents: bool,
    pub ai_training: bool,
    pub delegated_agents: bool,
}

impl Default for AgentPolicy {
    fn default() -> Self {
        Self {
            public_agents: true,
            ai_training: false,
            delegated_agents: false,
        }
    }
}

impl AgentPolicy {
    fn closed() -> Self {
        Self {
            public_agents: false,
            ai_training: false,
            delegated_agents: false,
        }
    }

    pub fn content_signal(&self) -> String {
        if !self.public_agents {
            "ai-train=no, search=no, ai-input=no".to_string()
        } else if self.ai_training {
            "ai-train=yes, search=yes, ai-input=yes".to_string()
        } else {
            "ai-train=no, search=yes, ai-input=yes".to_string()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredToken {
    pub id: Uuid,
    pub label: String,
    pub prefix: String,
    pub token_hash: String,
    pub scopes: Vec<String>,
    pub rate_limit_rpm: u32,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_by: String,
}

impl StoredToken {
    fn public_record(&self) -> AgentTokenRecord {
        AgentTokenRecord {
            id: self.id,
            label: self.label.clone(),
            prefix: self.prefix.clone(),
            scopes: self.scopes.clone(),
            rate_limit_rpm: self.rate_limit_rpm,
            created_at: self.created_at,
            expires_at: self.expires_at,
            revoked_at: self.revoked_at,
            created_by: self.created_by.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentTokenRecord {
    pub id: Uuid,
    pub label: String,
    pub prefix: String,
    pub scopes: Vec<String>,
    pub rate_limit_rpm: u32,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_by: String,
}

/// Persisted audit record matching ForkCommons Agent-Ready Standard v1.0 field names.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentAuditEntry {
    pub id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub token_id: Uuid,
    pub token_name: String,
    pub method: String,
    pub path_or_tool: String,
    pub outcome: String,
    pub status_code: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredState {
    schema_version: u32,
    policy: AgentPolicy,
    tokens: Vec<StoredToken>,
    audit: Vec<AgentAuditEntry>,
}

impl Default for StoredState {
    fn default() -> Self {
        Self {
            schema_version: 1,
            policy: AgentPolicy::default(),
            tokens: Vec::new(),
            audit: Vec::new(),
        }
    }
}

impl StoredState {
    fn closed() -> Self {
        Self {
            schema_version: 1,
            policy: AgentPolicy::closed(),
            tokens: Vec::new(),
            audit: Vec::new(),
        }
    }

    fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != 1 {
            return Err("unsupported schema_version");
        }
        let mut seen_ids = HashSet::new();
        for token in &self.tokens {
            if !seen_ids.insert(token.id) {
                return Err("duplicate token id");
            }
            let label = token.label.trim();
            if label.is_empty() || label.chars().count() > MAX_LABEL_LEN {
                return Err("invalid token label");
            }
            if !is_sha256_hex(&token.token_hash) {
                return Err("invalid token hash");
            }
            if token.scopes.is_empty() {
                return Err("empty token scopes");
            }
            for scope in &token.scopes {
                if !ALLOWED_SCOPES.contains(&scope.as_str()) {
                    return Err("unknown token scope");
                }
            }
            if !(MIN_RATE_LIMIT_RPM..=MAX_RATE_LIMIT_RPM).contains(&token.rate_limit_rpm) {
                return Err("token rate_limit_rpm out of range");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RejectedSummary {
    pub invalid_token: u64,
    pub revoked_token: u64,
    pub expired_token: u64,
    pub scope_denied: u64,
    pub delegated_disabled: u64,
    pub rate_limited: u64,
    pub human_only_gate: u64,
    pub bad_request: u64,
    pub audit_write_failures: u64,
}

#[derive(Debug, Clone)]
pub struct RateDecision {
    pub allowed: bool,
    pub limit: u32,
    pub remaining: u32,
    pub reset_seconds: u64,
    pub retry_after_seconds: u64,
}

struct SlidingRateLimiter {
    buckets: HashMap<String, VecDeque<Instant>>,
    max_keys: usize,
    window: Duration,
}

impl SlidingRateLimiter {
    fn new(max_keys: usize, window: Duration) -> Self {
        Self {
            buckets: HashMap::new(),
            max_keys,
            window,
        }
    }

    fn check(&mut self, key: &str, limit: u32, now: Instant) -> RateDecision {
        let limit_usize = limit.max(1) as usize;
        self.evict_expired(now);
        if !self.buckets.contains_key(key) && self.buckets.len() >= self.max_keys {
            if let Some(oldest_key) = self
                .buckets
                .iter()
                .min_by_key(|(_, queue)| queue.front().copied().unwrap_or(now))
                .map(|(k, _)| k.clone())
            {
                self.buckets.remove(&oldest_key);
            }
        }
        let queue = self.buckets.entry(key.to_string()).or_default();
        while let Some(&front) = queue.front() {
            if now.saturating_duration_since(front) >= self.window {
                queue.pop_front();
            } else {
                break;
            }
        }
        if queue.len() >= limit_usize {
            let oldest = queue.front().copied().unwrap_or(now);
            let wait = self
                .window
                .saturating_sub(now.saturating_duration_since(oldest));
            let retry_after = wait.as_secs().saturating_add(1).max(1);
            return RateDecision {
                allowed: false,
                limit,
                remaining: 0,
                reset_seconds: retry_after,
                retry_after_seconds: retry_after,
            };
        }
        queue.push_back(now);
        let remaining = limit_usize.saturating_sub(queue.len()) as u32;
        let reset = queue
            .front()
            .map(|&oldest| {
                self.window
                    .saturating_sub(now.saturating_duration_since(oldest))
                    .as_secs()
                    .saturating_add(1)
                    .max(1)
            })
            .unwrap_or_else(|| self.window.as_secs());
        RateDecision {
            allowed: true,
            limit,
            remaining,
            reset_seconds: reset,
            retry_after_seconds: 0,
        }
    }

    fn evict_expired(&mut self, now: Instant) {
        let window = self.window;
        self.buckets.retain(|_, queue| {
            while let Some(&front) = queue.front() {
                if now.saturating_duration_since(front) >= window {
                    queue.pop_front();
                } else {
                    break;
                }
            }
            !queue.is_empty()
        });
    }
}

struct MemoryState {
    corrupt_logged_digest: Option<String>,
    corrupt_backed_up_digest: Option<String>,
    corrupt_state: bool,
    rejected: RejectedSummary,
    ping_count: u64,
    public_limiter: SlidingRateLimiter,
    token_limiter: SlidingRateLimiter,
}

impl Default for MemoryState {
    fn default() -> Self {
        Self {
            corrupt_logged_digest: None,
            corrupt_backed_up_digest: None,
            corrupt_state: false,
            rejected: RejectedSummary::default(),
            ping_count: 0,
            public_limiter: SlidingRateLimiter::new(MAX_RATE_LIMIT_KEYS, RATE_WINDOW),
            token_limiter: SlidingRateLimiter::new(MAX_RATE_LIMIT_KEYS, RATE_WINDOW),
        }
    }
}

#[derive(Clone)]
pub struct AgentAccess {
    state_path: PathBuf,
    lock_path: PathBuf,
    /// Brief in-memory lock only — NEVER held across file locks or disk I/O.
    inner: Arc<Mutex<MemoryState>>,
    /// Dedicated in-process writer/lock serializer kept separate from `MemoryState`.
    io_lock: Arc<Mutex<()>>,
}

#[derive(Debug)]
enum LoadOutcome {
    Missing,
    Loaded(StoredState),
    Corrupt { digest: String, raw: Vec<u8> },
    TransientIo(String),
}

#[derive(Debug)]
enum StoreError {
    NotFound,
    BadRequest(String),
    TransientIo(String),
}

impl AgentAccess {
    /// Resolve state path from `TOWNCOMPUTE_AGENT_ACCESS_PATH` if set and non-empty,
    /// otherwise `<data_dir>/agent-access.json`.
    pub fn for_data_dir(data_dir: &Path) -> Self {
        Self::at_path(resolve_state_path(data_dir))
    }

    /// Construct an instance bound to an explicit sidecar file path.
    pub fn at_path(state_path: PathBuf) -> Self {
        let lock_path = lock_path_for(&state_path);
        Self {
            state_path,
            lock_path,
            inner: Arc::new(Mutex::new(MemoryState::default())),
            io_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn state_path(&self) -> &Path {
        &self.state_path
    }

    fn lock_mem(&self) -> std::sync::MutexGuard<'_, MemoryState> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_io(&self) -> std::sync::MutexGuard<'_, ()> {
        self.io_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Classify the sidecar path without swallowing permission/metadata errors.
    fn check_path_outcome(&self) -> LoadOutcome {
        match fs::metadata(&self.state_path) {
            Ok(_) => {
                let _file_lock = match acquire_file_lock(&self.lock_path) {
                    Ok(guard) => guard,
                    Err(err) => return LoadOutcome::TransientIo(err.to_string()),
                };
                load_from_disk(&self.state_path)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => LoadOutcome::Missing,
            Err(err) => LoadOutcome::TransientIo(err.to_string()),
        }
    }

    fn read_snapshot_blocking(&self) -> (StoredState, bool) {
        let _io = self.lock_io();
        let outcome = self.check_path_outcome();
        match outcome {
            LoadOutcome::Missing => {
                let mut mem = self.lock_mem();
                mem.corrupt_state = false;
                mem.corrupt_logged_digest = None;
                mem.corrupt_backed_up_digest = None;
                (StoredState::default(), false)
            }
            LoadOutcome::Loaded(state) => {
                let mut mem = self.lock_mem();
                mem.corrupt_state = false;
                mem.corrupt_logged_digest = None;
                mem.corrupt_backed_up_digest = None;
                (state, false)
            }
            LoadOutcome::Corrupt { digest, raw } => {
                let _ = self.quarantine_corrupt(&digest, &raw);
                (StoredState::closed(), true)
            }
            LoadOutcome::TransientIo(err) => {
                tracing::warn!(error = %err, "agent-access read encountered transient I/O error; failing closed without modifying disk");
                let corrupt = self.lock_mem().corrupt_state;
                (StoredState::closed(), corrupt)
            }
        }
    }

    async fn read_snapshot_async(&self) -> (StoredState, bool) {
        let this = self.clone();
        match tokio::task::spawn_blocking(move || this.read_snapshot_blocking()).await {
            Ok(result) => result,
            Err(err) => {
                tracing::warn!(error = %err, "agent-access blocking read failed; failing closed");
                let corrupt = self.lock_mem().corrupt_state;
                (StoredState::closed(), corrupt)
            }
        }
    }

    /// Copy corrupt bytes to a unique backup file. Returns `Ok(())` only if this exact
    /// corrupt digest is safely backed up on disk.
    fn quarantine_corrupt(&self, digest: &str, raw: &[u8]) -> io::Result<()> {
        let (already_backed_up, already_logged) = {
            let mut mem = self.lock_mem();
            mem.corrupt_state = true;
            let backed_up = mem.corrupt_backed_up_digest.as_deref() == Some(digest);
            let logged = mem.corrupt_logged_digest.as_deref() == Some(digest);
            if !logged {
                mem.corrupt_logged_digest = Some(digest.to_string());
            }
            (backed_up, logged)
        };
        if already_backed_up {
            return Ok(());
        }
        let ts_ms = Utc::now().timestamp_millis();
        let short_digest = &digest[..12.min(digest.len())];
        let base_name = self
            .state_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(FILE_NAME);
        let backup_path = self
            .state_path
            .with_file_name(format!("{base_name}.corrupt-{ts_ms}-{short_digest}"));
        match write_private_new(&backup_path, raw) {
            Ok(()) => {
                self.lock_mem().corrupt_backed_up_digest = Some(digest.to_string());
                tracing::error!(
                    backup = %backup_path.display(),
                    "quarantined corrupt agent-access.json; failing closed"
                );
                Ok(())
            }
            Err(err) => {
                if !already_logged {
                    tracing::error!(error = %err, "failed to quarantine corrupt agent-access.json");
                }
                Err(err)
            }
        }
    }

    /// Load existing state under the held OS file lock before a mutating write.
    /// Refuses to overwrite a corrupt file if the quarantine backup fails.
    fn load_for_write(&self) -> Result<(StoredState, bool), StoreError> {
        match load_from_disk(&self.state_path) {
            LoadOutcome::Missing => Ok((StoredState::default(), false)),
            LoadOutcome::Loaded(state) => {
                let mut mem = self.lock_mem();
                mem.corrupt_state = false;
                mem.corrupt_logged_digest = None;
                mem.corrupt_backed_up_digest = None;
                Ok((state, false))
            }
            LoadOutcome::Corrupt { digest, raw } => {
                self.quarantine_corrupt(&digest, &raw).map_err(|err| {
                    StoreError::TransientIo(format!(
                        "refusing to overwrite corrupt agent-access.json because backup failed: {err}"
                    ))
                })?;
                Ok((StoredState::closed(), true))
            }
            LoadOutcome::TransientIo(err) => Err(StoreError::TransientIo(err)),
        }
    }

    pub fn policy(&self) -> AgentPolicy {
        self.read_snapshot_blocking().0.policy
    }

    pub fn snapshot(&self) -> AgentAccessSnapshot {
        let (state, corrupt_state) = self.read_snapshot_blocking();
        let mem = self.lock_mem();
        let mut tokens: Vec<AgentTokenRecord> = state
            .tokens
            .iter()
            .map(StoredToken::public_record)
            .collect();
        tokens.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        let mut audit_entries = state.audit;
        audit_entries.reverse();
        AgentAccessSnapshot {
            policy: state.policy,
            corrupt_state,
            tokens,
            audit: audit_entries,
            rejected_summary: mem.rejected.clone(),
            ping_count: mem.ping_count,
            scopes: ALLOWED_SCOPES.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    async fn snapshot_async(&self) -> AgentAccessSnapshot {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.snapshot())
            .await
            .unwrap_or_else(|_| {
                let mem = self.lock_mem();
                AgentAccessSnapshot {
                    policy: AgentPolicy::closed(),
                    corrupt_state: mem.corrupt_state,
                    tokens: Vec::new(),
                    audit: Vec::new(),
                    rejected_summary: mem.rejected.clone(),
                    ping_count: mem.ping_count,
                    scopes: ALLOWED_SCOPES.iter().map(|s| (*s).to_string()).collect(),
                }
            })
    }

    pub fn audit_snapshot(&self) -> AgentAuditSnapshot {
        let (state, corrupt_state) = self.read_snapshot_blocking();
        let mem = self.lock_mem();
        let mut entries = state.audit;
        entries.reverse();
        AgentAuditSnapshot {
            entries,
            rejected_summary: mem.rejected.clone(),
            ping_count: mem.ping_count,
            corrupt_state,
        }
    }

    async fn audit_snapshot_async(&self) -> AgentAuditSnapshot {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.audit_snapshot())
            .await
            .unwrap_or_else(|_| {
                let mem = self.lock_mem();
                AgentAuditSnapshot {
                    entries: Vec::new(),
                    rejected_summary: mem.rejected.clone(),
                    ping_count: mem.ping_count,
                    corrupt_state: mem.corrupt_state,
                }
            })
    }

    fn set_policy_blocking(&self, policy: AgentPolicy) -> Result<AgentPolicy, StoreError> {
        let _io = self.lock_io();
        let _file_lock = acquire_file_lock(&self.lock_path)
            .map_err(|e| StoreError::TransientIo(e.to_string()))?;
        let (mut state, _) = self.load_for_write()?;
        state.policy = policy.clone();
        write_atomic(&self.state_path, &state)
            .map_err(|e| StoreError::TransientIo(e.to_string()))?;
        let mut mem = self.lock_mem();
        mem.corrupt_state = false;
        mem.corrupt_logged_digest = None;
        mem.corrupt_backed_up_digest = None;
        Ok(policy)
    }

    async fn set_policy_async(&self, policy: AgentPolicy) -> Result<AgentPolicy, StoreError> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.set_policy_blocking(policy))
            .await
            .map_err(|e| StoreError::TransientIo(e.to_string()))?
    }

    fn mint_token_blocking(
        &self,
        req: &MintTokenRequest,
        created_by: &str,
    ) -> Result<(String, AgentTokenRecord), StoreError> {
        let label = req.label.trim();
        if label.is_empty() || label.chars().count() > MAX_LABEL_LEN {
            return Err(StoreError::BadRequest(format!(
                "label must be between 1 and {MAX_LABEL_LEN} characters"
            )));
        }
        let scopes = validate_scopes(&req.scopes)?;
        let ttl_seconds = req.ttl_seconds.unwrap_or(DEFAULT_TTL_SECONDS);
        if !(MIN_TTL_SECONDS..=MAX_TTL_SECONDS).contains(&ttl_seconds) {
            return Err(StoreError::BadRequest(format!(
                "ttl_seconds must be between {MIN_TTL_SECONDS} and {MAX_TTL_SECONDS}"
            )));
        }
        let rate_limit_rpm = req.rate_limit_rpm.unwrap_or(DEFAULT_RATE_LIMIT_RPM);
        if !(MIN_RATE_LIMIT_RPM..=MAX_RATE_LIMIT_RPM).contains(&rate_limit_rpm) {
            return Err(StoreError::BadRequest(format!(
                "rate_limit_rpm must be between {MIN_RATE_LIMIT_RPM} and {MAX_RATE_LIMIT_RPM}"
            )));
        }

        let plaintext = generate_token();
        let token_hash = sha256_hex(plaintext.as_bytes());
        let prefix = format!("{}...", &plaintext[..TOKEN_PREFIX.len() + 6]);
        let now = Utc::now();
        let expires_at = now + chrono::Duration::seconds(ttl_seconds);
        let stored = StoredToken {
            id: Uuid::new_v4(),
            label: label.to_string(),
            prefix,
            token_hash,
            scopes,
            rate_limit_rpm,
            created_at: now,
            expires_at,
            revoked_at: None,
            created_by: created_by.to_string(),
        };
        let record = stored.public_record();

        let _io = self.lock_io();
        let _file_lock = acquire_file_lock(&self.lock_path)
            .map_err(|e| StoreError::TransientIo(e.to_string()))?;
        let (mut state, _) = self.load_for_write()?;
        state.tokens.push(stored);
        write_atomic(&self.state_path, &state)
            .map_err(|e| StoreError::TransientIo(e.to_string()))?;
        let mut mem = self.lock_mem();
        mem.corrupt_state = false;
        mem.corrupt_logged_digest = None;
        mem.corrupt_backed_up_digest = None;
        Ok((plaintext, record))
    }

    async fn mint_token_async(
        &self,
        req: MintTokenRequest,
        created_by: String,
    ) -> Result<(String, AgentTokenRecord), StoreError> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.mint_token_blocking(&req, &created_by))
            .await
            .map_err(|e| StoreError::TransientIo(e.to_string()))?
    }

    fn revoke_token_blocking(&self, token_id: Uuid) -> Result<AgentTokenRecord, StoreError> {
        let _io = self.lock_io();
        let _file_lock = acquire_file_lock(&self.lock_path)
            .map_err(|e| StoreError::TransientIo(e.to_string()))?;
        let (mut state, was_corrupt) = self.load_for_write()?;
        if was_corrupt {
            return Err(StoreError::NotFound);
        }
        let Some(token) = state.tokens.iter_mut().find(|t| t.id == token_id) else {
            return Err(StoreError::NotFound);
        };
        if token.revoked_at.is_none() {
            token.revoked_at = Some(Utc::now());
        }
        let record = token.public_record();
        write_atomic(&self.state_path, &state)
            .map_err(|e| StoreError::TransientIo(e.to_string()))?;
        Ok(record)
    }

    async fn revoke_token_async(&self, token_id: Uuid) -> Result<AgentTokenRecord, StoreError> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.revoke_token_blocking(token_id))
            .await
            .map_err(|e| StoreError::TransientIo(e.to_string()))?
    }

    fn record_audit_blocking(&self, entry: AgentAuditEntry) {
        let _io = self.lock_io();
        let _file_lock = match acquire_file_lock(&self.lock_path) {
            Ok(guard) => guard,
            Err(err) => {
                self.bump_rejected(|r| {
                    r.audit_write_failures = r.audit_write_failures.saturating_add(1);
                });
                tracing::warn!(error = %err, "agent-access audit lock failed; skipping write");
                return;
            }
        };
        let (mut state, was_corrupt) = match load_from_disk(&self.state_path) {
            LoadOutcome::Loaded(s) => (s, false),
            LoadOutcome::Corrupt { digest, raw } => {
                let _ = self.quarantine_corrupt(&digest, &raw);
                (StoredState::closed(), true)
            }
            LoadOutcome::Missing | LoadOutcome::TransientIo(_) => {
                self.bump_rejected(|r| {
                    r.audit_write_failures = r.audit_write_failures.saturating_add(1);
                });
                tracing::warn!(
                    "agent-access audit reload failed; skipping write to preserve state"
                );
                return;
            }
        };
        if was_corrupt {
            self.bump_rejected(|r| {
                r.audit_write_failures = r.audit_write_failures.saturating_add(1);
            });
            return;
        }
        state.audit.push(entry);
        if state.audit.len() > MAX_AUDIT_ENTRIES {
            let excess = state.audit.len() - MAX_AUDIT_ENTRIES;
            state.audit.drain(0..excess);
        }
        if let Err(err) = write_atomic(&self.state_path, &state) {
            self.bump_rejected(|r| {
                r.audit_write_failures = r.audit_write_failures.saturating_add(1);
            });
            tracing::warn!(error = %err, "agent-access audit write failed");
        }
    }

    async fn record_audit_async(&self, entry: AgentAuditEntry) {
        let this = self.clone();
        let _ = tokio::task::spawn_blocking(move || this.record_audit_blocking(entry)).await;
    }

    fn check_public_rate(&self, key: &str) -> RateDecision {
        let mut mem = self.lock_mem();
        let decision = mem
            .public_limiter
            .check(key, PUBLIC_RATE_LIMIT_RPM, Instant::now());
        if !decision.allowed {
            mem.rejected.rate_limited = mem.rejected.rate_limited.saturating_add(1);
        }
        decision
    }

    fn check_token_rate(&self, token_id: Uuid, limit_rpm: u32) -> RateDecision {
        let mut mem = self.lock_mem();
        let key = format!("tok:{token_id}");
        let decision = mem.token_limiter.check(&key, limit_rpm, Instant::now());
        if !decision.allowed {
            mem.rejected.rate_limited = mem.rejected.rate_limited.saturating_add(1);
        }
        decision
    }

    fn bump_rejected(&self, f: impl FnOnce(&mut RejectedSummary)) {
        let mut mem = self.lock_mem();
        f(&mut mem.rejected);
    }

    fn bump_ping(&self) {
        let mut mem = self.lock_mem();
        mem.ping_count = mem.ping_count.saturating_add(1);
    }

    /// Run a non-mutating health check of the sidecar state file for `doctor --json`.
    pub fn doctor_status(&self) -> Value {
        match fs::metadata(&self.state_path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return json!({
                    "ok": true,
                    "state_file": self.state_path.file_name().and_then(|n| n.to_str()).unwrap_or(FILE_NAME),
                    "present": false,
                    "corrupt": false,
                    "policy": AgentPolicy::default(),
                    "active_tokens": 0,
                });
            }
            Err(err) => {
                return json!({
                    "ok": false,
                    "present": true,
                    "corrupt": false,
                    "error": format!("could not inspect agent-access.json: {err}"),
                });
            }
            Ok(meta) if !meta.is_file() => {
                return json!({
                    "ok": false,
                    "present": true,
                    "corrupt": false,
                    "error": "agent-access.json path is not a regular file",
                });
            }
            Ok(_) => {}
        }
        match load_from_disk(&self.state_path) {
            LoadOutcome::Missing => json!({
                "ok": true,
                "present": false,
                "corrupt": false,
                "policy": AgentPolicy::default(),
                "active_tokens": 0,
            }),
            LoadOutcome::Loaded(state) => {
                let now = Utc::now();
                let active_tokens = state
                    .tokens
                    .iter()
                    .filter(|t| t.revoked_at.is_none() && t.expires_at > now)
                    .count();
                json!({
                    "ok": true,
                    "present": true,
                    "corrupt": false,
                    "policy": state.policy,
                    "active_tokens": active_tokens,
                    "total_tokens": state.tokens.len(),
                    "audit_entries": state.audit.len(),
                })
            }
            LoadOutcome::Corrupt { .. } => json!({
                "ok": false,
                "present": true,
                "corrupt": true,
                "error": "agent-access.json is corrupt or failed schema validation (failing closed)",
                "policy": AgentPolicy::closed(),
            }),
            LoadOutcome::TransientIo(err) => json!({
                "ok": false,
                "present": true,
                "corrupt": false,
                "error": format!("could not read agent-access.json: {err}"),
            }),
        }
    }
}

pub fn resolve_state_path(data_dir: &Path) -> PathBuf {
    if let Ok(raw) = std::env::var(ENV_STATE_PATH) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    data_dir.join(FILE_NAME)
}

fn lock_path_for(state_path: &Path) -> PathBuf {
    let mut name = state_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| FILE_NAME.into());
    name.push(".lock");
    state_path.with_file_name(name)
}

struct FileLockGuard {
    file: File,
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn acquire_file_lock(lock_path: &Path) -> io::Result<FileLockGuard> {
    if let Some(parent) = lock_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file = open_private_rw(lock_path)?;
    let deadline = Instant::now() + FILE_LOCK_TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(FileLockGuard { file }),
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "timed out waiting for agent-access file lock",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::Error(err)) => return Err(err),
        }
    }
}

fn open_private_rw(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).read(true).write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    let _ = restrict_private(path);
    Ok(file)
}

fn write_private_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    let _ = restrict_private(path);
    Ok(())
}

fn load_from_disk(path: &Path) -> LoadOutcome {
    let raw = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return LoadOutcome::Missing,
        Err(err) => return LoadOutcome::TransientIo(err.to_string()),
    };
    let parsed: StoredState = match serde_json::from_slice(&raw) {
        Ok(state) => state,
        Err(_) => {
            return LoadOutcome::Corrupt {
                digest: sha256_hex(&raw),
                raw,
            };
        }
    };
    if parsed.validate().is_err() {
        return LoadOutcome::Corrupt {
            digest: sha256_hex(&raw),
            raw,
        };
    }
    LoadOutcome::Loaded(parsed)
}

fn write_atomic(path: &Path, state: &StoredState) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp_name = format!(
        "{}.tmp-{}-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(FILE_NAME),
        std::process::id(),
        Uuid::new_v4()
    );
    let tmp_path = parent.join(tmp_name);
    if let Err(err) = write_private_new(&tmp_path, &bytes) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    let _ = restrict_private(path);
    Ok(())
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    format!(
        "{TOKEN_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn validate_scopes(raw: &[String]) -> Result<Vec<String>, StoreError> {
    if raw.is_empty() {
        return Err(StoreError::BadRequest(
            "at least one scope is required".into(),
        ));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in raw {
        let scope = item.trim();
        if !ALLOWED_SCOPES.contains(&scope) {
            return Err(StoreError::BadRequest(format!("unknown scope: {scope}")));
        }
        if seen.insert(scope.to_string()) {
            out.push(scope.to_string());
        }
    }
    Ok(out)
}

/// Optional socket peer extractor that works both under
/// `into_make_service_with_connect_info::<SocketAddr>()` and bare `axum::serve` / `oneshot`.
pub struct OptionalPeer(pub Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for OptionalPeer {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(addr)| addr.ip());
        Ok(Self(ip))
    }
}

/// Extract a Bearer token from an `Authorization` header value, accepting one or more
/// ASCII spaces/tabs after case-insensitive `Bearer`.
fn parse_bearer_value(raw: &str) -> Option<&str> {
    let trimmed = raw.trim_start_matches([' ', '\t']);
    if trimmed.len() < 7 {
        return None;
    }
    let (scheme, rest) = trimmed.split_at(6);
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let first = rest.as_bytes().first()?;
    if *first != b' ' && *first != b'\t' {
        return None;
    }
    let token = rest.trim_matches([' ', '\t']);
    if token.is_empty() {
        return None;
    }
    Some(token)
}

fn is_agent_token_prefixed(token: &str) -> bool {
    token.len() >= TOKEN_PREFIX.len()
        && token[..TOKEN_PREFIX.len()].eq_ignore_ascii_case(TOKEN_PREFIX)
}

fn has_agent_token_header(headers: &HeaderMap) -> bool {
    for value in headers.get_all(header::AUTHORIZATION) {
        if let Ok(text) = value.to_str() {
            if let Some(token) = parse_bearer_value(text) {
                if is_agent_token_prefixed(token) {
                    return true;
                }
            }
        }
    }
    false
}

/// Hard human-only gate middleware: refuses any `tc_agent_` Bearer token on every
/// route other than `POST /agent/mcp` before session or two-step checks run.
pub async fn agent_token_gate(request: Request, next: Next) -> Response {
    if request.uri().path() != MCP_ENDPOINT && has_agent_token_header(request.headers()) {
        if let Some(access) = request.extensions().get::<AgentAccess>() {
            access.bump_rejected(|r| r.human_only_gate = r.human_only_gate.saturating_add(1));
        }
        return error_response_code(
            StatusCode::FORBIDDEN,
            "agent tokens cannot access human-only endpoints",
            "human_only_gate",
        );
    }
    next.run(request).await
}

fn apply_rate_headers(headers: &mut HeaderMap, decision: &RateDecision) {
    if let Ok(v) = HeaderValue::from_str(&decision.limit.to_string()) {
        headers.insert("X-RateLimit-Limit", v);
    }
    if let Ok(v) = HeaderValue::from_str(&decision.remaining.to_string()) {
        headers.insert("X-RateLimit-Remaining", v);
    }
    if let Ok(v) = HeaderValue::from_str(&decision.reset_seconds.to_string()) {
        headers.insert("X-RateLimit-Reset", v);
    }
    if !decision.allowed {
        if let Ok(v) = HeaderValue::from_str(&decision.retry_after_seconds.to_string()) {
            headers.insert(header::RETRY_AFTER, v);
        }
    }
}

fn apply_content_signal(headers: &mut HeaderMap, policy: &AgentPolicy) {
    if let Ok(v) = HeaderValue::from_str(&policy.content_signal()) {
        headers.insert("Content-Signal", v);
    }
}

fn rate_limited_response(decision: &RateDecision) -> Response {
    let mut resp = error_response_code(
        StatusCode::TOO_MANY_REQUESTS,
        "rate limit exceeded; please retry shortly",
        "rate_limited",
    );
    apply_rate_headers(resp.headers_mut(), decision);
    resp
}

fn public_disabled_response(policy: &AgentPolicy, decision: &RateDecision) -> Response {
    let mut resp = error_response_code(
        StatusCode::FORBIDDEN,
        "public agent access is disabled by the operator",
        "public_agents_disabled",
    );
    apply_content_signal(resp.headers_mut(), policy);
    apply_rate_headers(resp.headers_mut(), decision);
    resp
}

fn unauthorized_mcp_response(message: &str, code: &str) -> Response {
    let mut resp = error_response_code(StatusCode::UNAUTHORIZED, message, code);
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer realm=\"towncompute-agent-mcp\""),
    );
    resp
}

fn sanitize_single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

async fn org_name_best_effort(state: &AppState) -> String {
    let query =
        sqlx::query_scalar::<_, String>("SELECT org_name FROM org_settings WHERE id = true")
            .fetch_optional(&state.pool);
    match tokio::time::timeout(Duration::from_millis(500), query).await {
        Ok(Ok(Some(name))) => {
            let clean = sanitize_single_line(&name);
            if clean.is_empty() {
                "TownCompute".to_string()
            } else {
                clean
            }
        }
        _ => "TownCompute".to_string(),
    }
}

async fn db_reachable_best_effort(state: &AppState) -> bool {
    let query = sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(&state.pool);
    matches!(
        tokio::time::timeout(Duration::from_millis(500), query).await,
        Ok(Ok(1))
    )
}

// ---------------------------------------------------------------------------
// Level 0 & Level 2 public discovery endpoints
// ---------------------------------------------------------------------------

pub fn render_robots_txt(policy: &AgentPolicy) -> String {
    let mut lines = Vec::new();
    lines.push(format!("# Content-Signal: {}", policy.content_signal()));
    lines.push(String::new());
    if !policy.public_agents {
        lines.push("User-agent: *".to_string());
        lines.push("Disallow: /".to_string());
        lines.push(String::new());
        return lines.join("\n");
    }
    lines.push("User-agent: *".to_string());
    lines.push(format!("Content-Signal: {}", policy.content_signal()));
    lines.push("Allow: /robots.txt".to_string());
    lines.push("Allow: /llms.txt".to_string());
    lines.push("Allow: /health".to_string());
    lines.push("Allow: /api/public/".to_string());
    lines.push("Disallow: /admin/".to_string());
    lines.push("Disallow: /auth/".to_string());
    lines.push("Disallow: /me/".to_string());
    lines.push("Disallow: /setup".to_string());
    lines.push("Disallow: /helper/".to_string());
    lines.push("Disallow: /guest/".to_string());
    lines.push("Disallow: /v1/".to_string());
    lines.push("Disallow: /agent/".to_string());
    if !policy.ai_training {
        for bot in AI_TRAINING_BOTS {
            lines.push(String::new());
            lines.push(format!("User-agent: {bot}"));
            lines.push("Disallow: /".to_string());
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

/// `GET /robots.txt`
pub async fn robots_txt(Extension(access): Extension<AgentAccess>) -> Response {
    let (stored, _) = access.read_snapshot_async().await;
    let policy = stored.policy;
    let body = render_robots_txt(&policy);
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .unwrap_or_else(|_| {
            error_response_code(
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to render robots.txt",
                "render_error",
            )
        });
    apply_content_signal(resp.headers_mut(), &policy);
    resp
}

pub fn render_llms_txt(org_name: &str, policy: &AgentPolicy) -> String {
    let clean_org = sanitize_single_line(org_name);
    let version = env!("CARGO_PKG_VERSION");
    let delegated_status = if policy.delegated_agents {
        "enabled (requires scoped `tc_agent_` Bearer token)"
    } else {
        "disabled by default (enable in Settings -> Agent access)"
    };
    let training_status = if policy.ai_training {
        "allowed"
    } else {
        "disallowed (`ai-train=no`)"
    };
    format!(
        "# {clean_org} (TownCompute v{version})\n\
         \n\
         > Self-hosted community AI utility hub (AGPL-3.0-or-later). A Fork Commons project implementing Agent-Ready Standard v{STANDARD_VERSION} (Level {READINESS_LEVEL}).\n\
         \n\
         ## Policy\n\
         \n\
         - Public live-agent access (`ai-input`): allowed\n\
         - AI model training crawlers (`ai-train`): {training_status}\n\
         - Delegated agent MCP (`POST /agent/mcp`): {delegated_status}\n\
         - Content-Signal: `{}`\n\
         \n\
         ## Public Discovery & Health Endpoints\n\
         \n\
         - `GET /health` — deterministic liveness check\n\
         - `GET /robots.txt` — crawler policy and `Content-Signal`\n\
         - `GET /llms.txt` — this summary\n\
         - `GET /api/public/info` — structured public hub metadata (zero PII)\n\
         - `GET /api/public/openapi.json` — OpenAPI 3.1 schema for public and health routes only\n\
         \n\
         ## Delegated Agent MCP\n\
         \n\
         - `POST /agent/mcp` — Streamable HTTP JSON-RPC 2.0 endpoint guarded by scoped, expirable, revocable `tc_agent_` Bearer tokens (`read:health`, `read:models`, `read:usage`)\n\
         \n\
         ## Hard Human-Only Gates\n\
         \n\
         Agent Bearer tokens are architecturally blocked (`403 human_only_gate`) from all routes outside `/agent/mcp`, including:\n\
         - `/admin/*` (staff administration, settings, backups, updates, policy controls)\n\
         - `/auth/*` (human sign-in, invites, password resets, two-step auth)\n\
         - `/me/*` (member chat history, encryption keys, profile)\n\
         - `/setup*` (first-run installation and role selection)\n\
         ",
        policy.content_signal()
    )
}

/// `GET /llms.txt`
pub async fn llms_txt(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    OptionalPeer(peer): OptionalPeer,
    headers: HeaderMap,
) -> Response {
    let client_ip = crate::lockout::request_ip(&headers, peer, &state.trusted_proxies);
    let decision = access.check_public_rate(&client_ip);
    if !decision.allowed {
        return rate_limited_response(&decision);
    }
    let (stored, _) = access.read_snapshot_async().await;
    let policy = stored.policy;
    if !policy.public_agents {
        return public_disabled_response(&policy, &decision);
    }
    let org_name = org_name_best_effort(&state).await;
    let body = render_llms_txt(&org_name, &policy);
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .unwrap_or_else(|_| {
            error_response_code(
                StatusCode::INTERNAL_SERVER_ERROR,
                "failed to render llms.txt",
                "render_error",
            )
        });
    apply_content_signal(resp.headers_mut(), &policy);
    apply_rate_headers(resp.headers_mut(), &decision);
    resp
}

/// `GET /api/public/info`
pub async fn public_info(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    OptionalPeer(peer): OptionalPeer,
    headers: HeaderMap,
) -> Response {
    let client_ip = crate::lockout::request_ip(&headers, peer, &state.trusted_proxies);
    let decision = access.check_public_rate(&client_ip);
    if !decision.allowed {
        return rate_limited_response(&decision);
    }
    let (stored, _) = access.read_snapshot_async().await;
    let policy = stored.policy;
    if !policy.public_agents {
        return public_disabled_response(&policy, &decision);
    }
    let org_name = org_name_best_effort(&state).await;
    let payload = json!({
        "product": "TownCompute",
        "version": env!("CARGO_PKG_VERSION"),
        "organization": org_name,
        "agent_ready_standard": STANDARD_VERSION,
        "agent_readiness_level": READINESS_LEVEL,
        "policy": policy,
        "content_signal": policy.content_signal(),
        "endpoints": {
            "health": "/health",
            "robots_txt": "/robots.txt",
            "llms_txt": "/llms.txt",
            "public_info": "/api/public/info",
            "openapi_public": "/api/public/openapi.json",
            "mcp_agent": MCP_ENDPOINT
        }
    });
    let mut resp = (StatusCode::OK, Json(payload)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    apply_content_signal(resp.headers_mut(), &policy);
    apply_rate_headers(resp.headers_mut(), &decision);
    resp
}

pub fn build_public_openapi() -> Value {
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "TownCompute Public Agent Discovery API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Unauthenticated, read-only public discovery and health endpoints for TownCompute. Private staff, member, setup, helper, and delegated MCP routes are intentionally excluded."
        },
        "paths": {
            "/health": {
                "get": {
                    "operationId": "getHealth",
                    "summary": "Deterministic liveness check",
                    "responses": {
                        "200": {
                            "description": "Service is running",
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "properties": { "status": { "type": "string" } },
                                        "required": ["status"]
                                    }
                                }
                            }
                        }
                    }
                }
            },
            "/robots.txt": {
                "get": {
                    "operationId": "getRobotsTxt",
                    "summary": "Crawler rules and Content-Signal header",
                    "responses": {
                        "200": {
                            "description": "robots.txt policy",
                            "content": { "text/plain": { "schema": { "type": "string" } } }
                        }
                    }
                }
            },
            "/llms.txt": {
                "get": {
                    "operationId": "getLlmsTxt",
                    "summary": "Plain Markdown summary of public endpoints and agent policy",
                    "responses": {
                        "200": {
                            "description": "Markdown summary",
                            "content": { "text/markdown": { "schema": { "type": "string" } } }
                        },
                        "403": { "description": "Public agent access disabled" },
                        "429": { "description": "Rate limit exceeded" }
                    }
                }
            },
            "/api/public/info": {
                "get": {
                    "operationId": "getPublicInfo",
                    "summary": "Structured public metadata for this TownCompute hub (zero PII)",
                    "responses": {
                        "200": {
                            "description": "Public hub information",
                            "content": { "application/json": { "schema": { "type": "object" } } }
                        },
                        "403": { "description": "Public agent access disabled" },
                        "429": { "description": "Rate limit exceeded" }
                    }
                }
            },
            "/api/public/openapi.json": {
                "get": {
                    "operationId": "getPublicOpenApi",
                    "summary": "OpenAPI 3.1 schema for public and health endpoints only",
                    "responses": {
                        "200": {
                            "description": "OpenAPI 3.1 JSON document",
                            "content": { "application/json": { "schema": { "type": "object" } } }
                        },
                        "403": { "description": "Public agent access disabled" },
                        "429": { "description": "Rate limit exceeded" }
                    }
                }
            }
        }
    })
}

/// `GET /api/public/openapi.json`
pub async fn public_openapi(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    OptionalPeer(peer): OptionalPeer,
    headers: HeaderMap,
) -> Response {
    let client_ip = crate::lockout::request_ip(&headers, peer, &state.trusted_proxies);
    let decision = access.check_public_rate(&client_ip);
    if !decision.allowed {
        return rate_limited_response(&decision);
    }
    let (stored, _) = access.read_snapshot_async().await;
    let policy = stored.policy;
    if !policy.public_agents {
        return public_disabled_response(&policy, &decision);
    }
    let mut resp = (StatusCode::OK, Json(build_public_openapi())).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    apply_content_signal(resp.headers_mut(), &policy);
    apply_rate_headers(resp.headers_mut(), &decision);
    resp
}

// ---------------------------------------------------------------------------
// Level 3 operator control plane (/admin/agent-access*)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct AgentAccessSnapshot {
    pub policy: AgentPolicy,
    pub corrupt_state: bool,
    pub tokens: Vec<AgentTokenRecord>,
    pub audit: Vec<AgentAuditEntry>,
    pub rejected_summary: RejectedSummary,
    pub ping_count: u64,
    pub scopes: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct AgentAuditSnapshot {
    pub entries: Vec<AgentAuditEntry>,
    pub rejected_summary: RejectedSummary,
    pub ping_count: u64,
    pub corrupt_state: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MintTokenRequest {
    pub label: String,
    pub scopes: Vec<String>,
    pub ttl_seconds: Option<i64>,
    pub rate_limit_rpm: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct MintTokenResponse {
    pub token: String,
    pub record: AgentTokenRecord,
}

fn map_store_error(err: StoreError) -> AppError {
    match err {
        StoreError::NotFound => AppError::PersonNotFound,
        StoreError::BadRequest(msg) => AppError::BadRequest(msg),
        StoreError::TransientIo(msg) => {
            tracing::error!(error = %msg, "agent-access storage unavailable");
            AppError::Coded {
                status: StatusCode::SERVICE_UNAVAILABLE,
                code: "agent_access_storage_unavailable",
                message: "Could not save agent access settings right now. Please try again.".into(),
            }
        }
    }
}

/// `GET /admin/agent-access` (admin session)
pub async fn admin_get(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    staff: StaffSession,
) -> Result<Json<AgentAccessSnapshot>, AppError> {
    require_admin(&state.pool, &staff).await?;
    Ok(Json(access.snapshot_async().await))
}

/// `PUT /admin/agent-access/policy` (admin session)
pub async fn admin_put_policy(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    staff: StaffSession,
    Json(policy): Json<AgentPolicy>,
) -> Result<Json<AgentPolicy>, AppError> {
    require_admin(&state.pool, &staff).await?;
    let saved = access
        .set_policy_async(policy)
        .await
        .map_err(map_store_error)?;
    audit::record_staff(
        &state.pool,
        &staff,
        audit::SETTINGS_CHANGED,
        None,
        Some("agent-access"),
        json!({
            "surface": "agent_access_policy",
            "public_agents": saved.public_agents,
            "ai_training": saved.ai_training,
            "delegated_agents": saved.delegated_agents,
        }),
    )
    .await;
    Ok(Json(saved))
}

/// `GET /admin/agent-access/tokens` (admin session)
pub async fn admin_list_tokens(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    staff: StaffSession,
) -> Result<Json<Vec<AgentTokenRecord>>, AppError> {
    require_admin(&state.pool, &staff).await?;
    Ok(Json(access.snapshot_async().await.tokens))
}

/// `POST /admin/agent-access/tokens` (admin session)
pub async fn admin_mint_token(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    staff: StaffSession,
    Json(req): Json<MintTokenRequest>,
) -> Result<Response, AppError> {
    require_admin(&state.pool, &staff).await?;
    let (token, record) = access
        .mint_token_async(req, staff.display_name.clone())
        .await
        .map_err(map_store_error)?;
    audit::record_staff(
        &state.pool,
        &staff,
        audit::SETTINGS_CHANGED,
        Some(record.id),
        Some(&record.label),
        json!({
            "surface": "agent_token_minted",
            "token_id": record.id,
            "prefix": record.prefix,
            "scopes": record.scopes,
            "rate_limit_rpm": record.rate_limit_rpm,
            "expires_at": record.expires_at,
        }),
    )
    .await;
    let mut resp = (
        StatusCode::CREATED,
        Json(MintTokenResponse { token, record }),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

/// `DELETE /admin/agent-access/tokens/{id}` (admin session)
pub async fn admin_revoke_token(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    staff: StaffSession,
    AxumPath(token_id): AxumPath<Uuid>,
) -> Result<Response, AppError> {
    require_admin(&state.pool, &staff).await?;
    let record = match access.revoke_token_async(token_id).await {
        Ok(rec) => rec,
        Err(StoreError::NotFound) => {
            return Ok(error_response_code(
                StatusCode::NOT_FOUND,
                "agent token not found",
                "token_not_found",
            ));
        }
        Err(other) => return Err(map_store_error(other)),
    };
    audit::record_staff(
        &state.pool,
        &staff,
        audit::SETTINGS_CHANGED,
        Some(record.id),
        Some(&record.label),
        json!({
            "surface": "agent_token_revoked",
            "token_id": record.id,
            "prefix": record.prefix,
        }),
    )
    .await;
    Ok((StatusCode::OK, Json(record)).into_response())
}

/// `GET /admin/agent-access/audit` (admin session)
pub async fn admin_get_audit(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    staff: StaffSession,
) -> Result<Json<AgentAuditSnapshot>, AppError> {
    require_admin(&state.pool, &staff).await?;
    Ok(Json(access.audit_snapshot_async().await))
}

// ---------------------------------------------------------------------------
// Level 3 delegated MCP endpoint (POST /agent/mcp)
// ---------------------------------------------------------------------------

enum TokenAuthResult {
    Valid(StoredToken),
    Invalid,
    Revoked,
    Expired,
}

fn verify_token(tokens: &[StoredToken], headers: &HeaderMap) -> TokenAuthResult {
    let mut header_iter = headers.get_all(header::AUTHORIZATION).iter();
    let Some(first) = header_iter.next() else {
        return TokenAuthResult::Invalid;
    };
    // Refuse duplicate Authorization headers to prevent ambiguity.
    if header_iter.next().is_some() {
        return TokenAuthResult::Invalid;
    }
    let Ok(raw) = first.to_str() else {
        return TokenAuthResult::Invalid;
    };
    let Some(candidate) = parse_bearer_value(raw) else {
        return TokenAuthResult::Invalid;
    };
    if !candidate.starts_with(TOKEN_PREFIX) {
        return TokenAuthResult::Invalid;
    }
    let candidate_hash = sha256_hex(candidate.as_bytes());
    let mut matched: Option<&StoredToken> = None;
    // Scan every stored token in constant time so match position does not leak.
    for token in tokens {
        if constant_time_eq(candidate_hash.as_bytes(), token.token_hash.as_bytes()) {
            matched = Some(token);
        }
    }
    let Some(token) = matched else {
        return TokenAuthResult::Invalid;
    };
    if token.revoked_at.is_some() {
        return TokenAuthResult::Revoked;
    }
    if token.expires_at <= Utc::now() {
        return TokenAuthResult::Expired;
    }
    TokenAuthResult::Valid(token.clone())
}

struct McpToolDef {
    name: &'static str,
    scope: &'static str,
    description: &'static str,
}

const MCP_TOOLS: &[McpToolDef] = &[
    McpToolDef {
        name: "towncompute_public_info",
        scope: "read:health",
        description: "Return public TownCompute hub metadata and agent policy (zero PII).",
    },
    McpToolDef {
        name: "towncompute_health_summary",
        scope: "read:health",
        description: "Return high-level service and database reachability status without secrets or file paths.",
    },
    McpToolDef {
        name: "towncompute_models_summary",
        scope: "read:models",
        description: "Return default model name and boolean engine flags (no keys or URLs).",
    },
    McpToolDef {
        name: "towncompute_usage_summary",
        scope: "read:usage",
        description: "Return aggregate account and 30-day request counts only (zero emails, names, or chat text).",
    },
];

fn jsonrpc_ok(id: Value, result: Value, decision: &RateDecision) -> Response {
    let mut resp = (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        })),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    apply_rate_headers(resp.headers_mut(), decision);
    resp
}

fn jsonrpc_error(
    status: StatusCode,
    id: Value,
    code: i64,
    message: &str,
    decision: &RateDecision,
) -> Response {
    let mut resp = (
        status,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            }
        })),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    apply_rate_headers(resp.headers_mut(), decision);
    resp
}

async fn run_mcp_tool(state: &AppState, policy: &AgentPolicy, name: &str) -> (Value, bool) {
    match name {
        "towncompute_public_info" => {
            let org_name = org_name_best_effort(state).await;
            (
                json!({
                    "product": "TownCompute",
                    "version": env!("CARGO_PKG_VERSION"),
                    "organization": org_name,
                    "agent_ready_standard": STANDARD_VERSION,
                    "agent_readiness_level": READINESS_LEVEL,
                    "policy": policy,
                }),
                false,
            )
        }
        "towncompute_health_summary" => {
            let database_reachable = db_reachable_best_effort(state).await;
            (
                json!({
                    "service": "ok",
                    "version": env!("CARGO_PKG_VERSION"),
                    "database_reachable": database_reachable,
                    "local_only_forced": state.local_only_forced,
                    "tls_configured": state.tls.files().is_some(),
                    "policy": policy,
                }),
                false,
            )
        }
        "towncompute_models_summary" => (
            json!({
                "default_model": state.default_model,
                "local_only_forced": state.local_only_forced,
                "web_search_configured": state.search_url.is_some(),
            }),
            false,
        ),
        "towncompute_usage_summary" => {
            let query = async {
                let active_accounts: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM accounts WHERE status = 'active'")
                        .fetch_one(&state.pool)
                        .await?;
                let total_requests_30d: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM usage_receipts WHERE created_at >= now() - interval '30 days'",
                )
                .fetch_one(&state.pool)
                .await?;
                Ok::<(i64, i64), sqlx::Error>((active_accounts, total_requests_30d))
            };
            match tokio::time::timeout(Duration::from_millis(500), query).await {
                Ok(Ok((active_accounts, total_requests_30d))) => (
                    json!({
                        "database_reachable": true,
                        "active_accounts": active_accounts,
                        "total_requests_30d": total_requests_30d,
                    }),
                    false,
                ),
                _ => (
                    json!({
                        "database_reachable": false,
                        "active_accounts": Value::Null,
                        "total_requests_30d": Value::Null,
                    }),
                    true,
                ),
            }
        }
        _ => (json!({ "error": "unknown tool" }), true),
    }
}

/// `POST /agent/mcp` — Streamable HTTP JSON-RPC 2.0 endpoint guarded by scoped `tc_agent_` tokens.
pub async fn mcp_handler(
    State(state): State<AppState>,
    Extension(access): Extension<AgentAccess>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let (stored, _corrupt) = access.read_snapshot_async().await;
    if !stored.policy.delegated_agents {
        access.bump_rejected(|r| r.delegated_disabled = r.delegated_disabled.saturating_add(1));
        return error_response_code(
            StatusCode::FORBIDDEN,
            "delegated agent access is disabled",
            "delegated_agents_disabled",
        );
    }

    let token = match verify_token(&stored.tokens, &headers) {
        TokenAuthResult::Valid(tok) => tok,
        TokenAuthResult::Invalid => {
            access.bump_rejected(|r| r.invalid_token = r.invalid_token.saturating_add(1));
            return unauthorized_mcp_response(
                "valid tc_agent_ bearer token required",
                "unauthorized",
            );
        }
        TokenAuthResult::Revoked => {
            access.bump_rejected(|r| r.revoked_token = r.revoked_token.saturating_add(1));
            return unauthorized_mcp_response("agent token has been revoked", "token_revoked");
        }
        TokenAuthResult::Expired => {
            access.bump_rejected(|r| r.expired_token = r.expired_token.saturating_add(1));
            return unauthorized_mcp_response("agent token has expired", "token_expired");
        }
    };

    let decision = access.check_token_rate(token.id, token.rate_limit_rpm);
    if !decision.allowed {
        return rate_limited_response(&decision);
    }

    let payload: Value = match serde_json::from_slice(&body) {
        Ok(val) => val,
        Err(_) => {
            access.bump_rejected(|r| r.bad_request = r.bad_request.saturating_add(1));
            access
                .record_audit_async(AgentAuditEntry {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    token_id: token.id,
                    token_name: token.label,
                    method: "parse_error".into(),
                    path_or_tool: MCP_ENDPOINT.into(),
                    outcome: "bad_request".into(),
                    status_code: 400,
                })
                .await;
            return jsonrpc_error(
                StatusCode::BAD_REQUEST,
                Value::Null,
                -32700,
                "Parse error",
                &decision,
            );
        }
    };

    let Some(obj) = payload.as_object() else {
        access.bump_rejected(|r| r.bad_request = r.bad_request.saturating_add(1));
        access
            .record_audit_async(AgentAuditEntry {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                token_id: token.id,
                token_name: token.label,
                method: "invalid_request".into(),
                path_or_tool: MCP_ENDPOINT.into(),
                outcome: "bad_request".into(),
                status_code: 400,
            })
            .await;
        return jsonrpc_error(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "Invalid Request",
            &decision,
        );
    };

    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        access.bump_rejected(|r| r.bad_request = r.bad_request.saturating_add(1));
        access
            .record_audit_async(AgentAuditEntry {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                token_id: token.id,
                token_name: token.label,
                method: "invalid_request".into(),
                path_or_tool: MCP_ENDPOINT.into(),
                outcome: "bad_request".into(),
                status_code: 400,
            })
            .await;
        return jsonrpc_error(
            StatusCode::BAD_REQUEST,
            id,
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
            &decision,
        );
    }

    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        access.bump_rejected(|r| r.bad_request = r.bad_request.saturating_add(1));
        access
            .record_audit_async(AgentAuditEntry {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                token_id: token.id,
                token_name: token.label,
                method: "invalid_request".into(),
                path_or_tool: MCP_ENDPOINT.into(),
                outcome: "bad_request".into(),
                status_code: 400,
            })
            .await;
        return jsonrpc_error(
            StatusCode::BAD_REQUEST,
            id,
            -32600,
            "Invalid Request: method is required",
            &decision,
        );
    };

    match method {
        "notifications/initialized" => {
            access
                .record_audit_async(AgentAuditEntry {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    token_id: token.id,
                    token_name: token.label,
                    method: "notifications/initialized".into(),
                    path_or_tool: MCP_ENDPOINT.into(),
                    outcome: "ok".into(),
                    status_code: 202,
                })
                .await;
            let mut resp = StatusCode::ACCEPTED.into_response();
            apply_rate_headers(resp.headers_mut(), &decision);
            resp
        }
        "ping" => {
            // Unattributed in-memory counter only: ping floods cannot evict tool-read audit logs.
            access.bump_ping();
            jsonrpc_ok(id, json!({}), &decision)
        }
        "initialize" => {
            let result = json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "towncompute-agent-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                }
            });
            access
                .record_audit_async(AgentAuditEntry {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    token_id: token.id,
                    token_name: token.label,
                    method: "initialize".into(),
                    path_or_tool: MCP_ENDPOINT.into(),
                    outcome: "ok".into(),
                    status_code: 200,
                })
                .await;
            jsonrpc_ok(id, result, &decision)
        }
        "tools/list" => {
            let tools: Vec<Value> = MCP_TOOLS
                .iter()
                .filter(|tool| token.scopes.iter().any(|s| s == tool.scope))
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "inputSchema": {
                            "type": "object",
                            "properties": {},
                            "additionalProperties": false
                        }
                    })
                })
                .collect();
            let result = json!({ "tools": tools });
            access
                .record_audit_async(AgentAuditEntry {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    token_id: token.id,
                    token_name: token.label,
                    method: "tools/list".into(),
                    path_or_tool: MCP_ENDPOINT.into(),
                    outcome: "ok".into(),
                    status_code: 200,
                })
                .await;
            jsonrpc_ok(id, result, &decision)
        }
        "tools/call" => {
            let tool_name = obj
                .get("params")
                .and_then(Value::as_object)
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str);
            let Some(tool_name) = tool_name else {
                access.bump_rejected(|r| r.bad_request = r.bad_request.saturating_add(1));
                access
                    .record_audit_async(AgentAuditEntry {
                        id: Uuid::new_v4(),
                        timestamp: Utc::now(),
                        token_id: token.id,
                        token_name: token.label,
                        method: "tools/call".into(),
                        path_or_tool: MCP_ENDPOINT.into(),
                        outcome: "bad_request".into(),
                        status_code: 400,
                    })
                    .await;
                return jsonrpc_error(
                    StatusCode::BAD_REQUEST,
                    id,
                    -32602,
                    "Invalid params: name is required",
                    &decision,
                );
            };
            let Some(tool_def) = MCP_TOOLS.iter().find(|t| t.name == tool_name) else {
                access.bump_rejected(|r| r.bad_request = r.bad_request.saturating_add(1));
                access
                    .record_audit_async(AgentAuditEntry {
                        id: Uuid::new_v4(),
                        timestamp: Utc::now(),
                        token_id: token.id,
                        token_name: token.label,
                        method: "tools/call".into(),
                        path_or_tool: tool_name.chars().take(80).collect(),
                        outcome: "bad_request".into(),
                        status_code: 200,
                    })
                    .await;
                return jsonrpc_error(StatusCode::OK, id, -32602, "Unknown tool", &decision);
            };
            if !token.scopes.iter().any(|s| s == tool_def.scope) {
                access.bump_rejected(|r| r.scope_denied = r.scope_denied.saturating_add(1));
                access
                    .record_audit_async(AgentAuditEntry {
                        id: Uuid::new_v4(),
                        timestamp: Utc::now(),
                        token_id: token.id,
                        token_name: token.label,
                        method: "tools/call".into(),
                        path_or_tool: tool_name.to_string(),
                        outcome: "denied".into(),
                        status_code: 200,
                    })
                    .await;
                return jsonrpc_error(
                    StatusCode::OK,
                    id,
                    -32003,
                    "Insufficient scope for requested tool",
                    &decision,
                );
            }
            let (tool_output, is_error) = run_mcp_tool(&state, &stored.policy, tool_name).await;
            // Serialize tool payload BEFORE logging outcome.
            let text = match serde_json::to_string(&tool_output) {
                Ok(serialized) => serialized,
                Err(_) => {
                    access
                        .record_audit_async(AgentAuditEntry {
                            id: Uuid::new_v4(),
                            timestamp: Utc::now(),
                            token_id: token.id,
                            token_name: token.label,
                            method: "tools/call".into(),
                            path_or_tool: tool_name.to_string(),
                            outcome: "error".into(),
                            status_code: 500,
                        })
                        .await;
                    return jsonrpc_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        id,
                        -32603,
                        "Failed to serialize tool output",
                        &decision,
                    );
                }
            };
            access
                .record_audit_async(AgentAuditEntry {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    token_id: token.id,
                    token_name: token.label,
                    method: "tools/call".into(),
                    path_or_tool: tool_name.to_string(),
                    outcome: if is_error { "error" } else { "ok" }.into(),
                    status_code: 200,
                })
                .await;
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": is_error
                }),
                &decision,
            )
        }
        other => {
            access.bump_rejected(|r| r.bad_request = r.bad_request.saturating_add(1));
            access
                .record_audit_async(AgentAuditEntry {
                    id: Uuid::new_v4(),
                    timestamp: Utc::now(),
                    token_id: token.id,
                    token_name: token.label,
                    method: other.chars().take(80).collect(),
                    path_or_tool: MCP_ENDPOINT.into(),
                    outcome: "bad_request".into(),
                    status_code: 200,
                })
                .await;
            jsonrpc_error(StatusCode::OK, id, -32601, "Method not found", &decision)
        }
    }
}
