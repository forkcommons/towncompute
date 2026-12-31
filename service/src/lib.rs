//! TownCompute service library: router, state, handlers, chat router and crypto.

pub mod accounts;
pub mod acme;
pub mod acme_dns;
pub mod admin;
pub mod agent_access;
pub mod allowance;
pub mod audit;
pub mod auth;
pub mod backups;
pub mod chat_lock;
pub mod chats;
pub mod crypto;
pub mod email;
pub mod feedback;
pub mod guests;
pub mod hardware;
pub mod health;
pub mod helper_agent;
pub mod join_code;
pub mod local_only;
pub mod lockout;
pub mod lucid_admin;
pub mod lucid_control;
pub mod members;
pub mod metrics;
pub mod notice;
pub mod overflow;
pub mod records;
pub mod role;
pub mod router;
pub mod settings;
pub mod strata;
pub mod support;
pub mod totp;
pub mod two_step;
pub mod updates;
pub mod web_search;
pub mod wizard;

use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{ConnectInfo, FromRequestParts, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::{AuthError, Session, StaffSession};
use crate::crypto::Crypto;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub crypto: Crypto,
    pub default_model: String,
    /// Set `Secure` on session cookies (env `TOWNCOMPUTE_COOKIE_SECURE=1`, or
    /// automatically when TLS is configured).
    pub cookie_secure: bool,
    /// Shared client for chat forwarding.
    pub http: reqwest::Client,
    /// Default base URL for the bundled local engine's OpenAI API.
    pub lucid_base_url: String,
    /// `TOWNCOMPUTE_SEARCH_URL`: base URL of the SearXNG server. Empty or
    /// unset turns web search off.
    pub search_url: Option<String>,
    /// `TOWNCOMPUTE_SEARCH_PLAN_MODEL`: model that plans web searches. Unset
    /// or empty uses the member's model.
    pub search_plan_model: Option<String>,
    /// `TOWNCOMPUTE_LOCAL_ONLY=1`: force local-only mode on and make it
    /// read-only in the dashboard.
    pub local_only_forced: bool,
    /// `TOWNCOMPUTE_DASHBOARD_DIR`: serve the built dashboard from here.
    pub dashboard_dir: Option<PathBuf>,
    /// Staff control of the AI engine: token cache and download progress.
    pub lucid_admin: lucid_admin::LucidAdmin,
    /// The service's own database URL, used to run `pg_dump`. None in tests
    /// that never back up.
    pub database_url: Option<String>,
    /// `TOWNCOMPUTE_DATA_DIR`: generated files, including a test certificate.
    pub data_dir: PathBuf,
    /// Addresses allowed to set `X-Forwarded-For` / `X-Real-IP`.
    /// `TOWNCOMPUTE_TRUSTED_PROXIES` (comma-separated IPs). Empty means the
    /// headers are ignored and the socket peer is the address.
    pub trusted_proxies: Vec<std::net::IpAddr>,
    /// The HTTPS choice the service started with. System status compares this
    /// with the saved settings so a wizard change that needs a restart shows.
    pub tls: TlsChoice,
    /// The running automatic-HTTPS (ACME) manager. Empty when automatic HTTPS
    /// is off. Shared, because saving the settings can turn it on while the
    /// process serves.
    pub acme: acme::AcmeSlot,
}

/// The LUCID URL the service shipped with before installers picked a free port.
pub const LEGACY_LUCID_BASE_URL: &str = "http://127.0.0.1:11435/v1";

/// Follow the port the installer picked.
///
/// When `TOWNCOMPUTE_LUCID_URL` names an engine URL and the saved
/// `org_settings.lucid_base_url` is still empty or the old default, save the
/// environment value so the router and the control API talk to the engine the
/// installer actually started. A value a staff member chose is left alone.
/// Returns whether the column changed.
pub async fn adopt_installer_lucid_url(pool: &PgPool, env_url: &str) -> Result<bool, sqlx::Error> {
    let env_url = env_url.trim();
    if env_url.is_empty() {
        return Ok(false);
    }
    let saved = sqlx::query_scalar::<_, String>("SELECT lucid_base_url FROM org_settings WHERE id")
        .fetch_optional(pool)
        .await?;
    let Some(saved) = saved else {
        return Ok(false);
    };
    let saved = saved.trim();
    if !saved.is_empty() && saved != LEGACY_LUCID_BASE_URL {
        return Ok(false);
    }
    if saved == env_url {
        return Ok(false);
    }
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1, updated_at = now() WHERE id")
        .bind(env_url)
        .execute(pool)
        .await?;
    tracing::info!(
        lucid_base_url = env_url,
        "adopted the installer's LUCID URL from TOWNCOMPUTE_LUCID_URL"
    );
    Ok(true)
}

/// Write a secret file readable only by the service's own user: 0600 on Unix.
/// Windows keeps the ACL it inherits from the data folder (the service user's
/// profile or a ProgramData folder restricted at install time).
pub fn write_private_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)?;
    restrict_private(path)
}

/// Tighten an existing secret file to 0600 on Unix; a no-op elsewhere.
pub fn restrict_private(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Create a directory that holds secrets: 0700 on Unix, default elsewhere.
pub fn create_private_dir(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Parse `TOWNCOMPUTE_TRUSTED_PROXIES`: comma-separated addresses that may set
/// forwarding headers. Anything unparsable is dropped (and logged by the
/// caller), never trusted.
pub fn parse_trusted_proxies(value: &str) -> Vec<std::net::IpAddr> {
    value
        .split(',')
        .filter_map(|item| item.trim().parse().ok())
        .collect()
}

/// Select a process-wide TLS crypto provider. Call once before serving TLS.
/// More than one provider can be compiled in, which rustls refuses to guess.
pub fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Build the HTTP router.
pub fn build_app(state: AppState) -> Router {
    let dashboard_dir = state.dashboard_dir.clone();
    let app = Router::new()
        .route("/health", get(health))
        .route("/helper/target-version", get(helper_agent::target_version))
        .route("/helper/report", post(helper_agent::report))
        .route("/setup/status", get(accounts::setup_status))
        // First-run only, local network only: make this computer a helper.
        .route("/setup/role", post(role::become_helper))
        .route("/setup/role/status", get(role::status))
        // GET /setup serves the dashboard's setup page; POST /setup creates the
        // first admin. Without the GET route axum answers 405 and the page the
        // installer opens could not load.
        .route("/setup", get(setup_page).post(accounts::setup))
        .route("/auth/login", post(login))
        .route("/auth/two-step", post(two_step::sign_in))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/me/two-step", get(two_step::status))
        .route("/me/two-step/start", post(two_step::start))
        .route("/me/two-step/confirm", post(two_step::confirm))
        .route("/me/two-step/disable", post(two_step::disable))
        .route("/auth/accept-invite", post(accounts::accept_invite))
        .route("/auth/accept-member-invite", post(members::accept_invite))
        .route("/auth/forgot-password", post(members::forgot_password))
        .route("/auth/reset-password", post(members::reset_password))
        .route("/auth/check-token", post(members::check_token))
        .route("/me", get(members::me))
        .route("/me/usage", get(members::usage))
        .route("/me/notice", get(notice::get_me_notice))
        .route("/me/accept-notice", post(notice::accept_notice))
        .route("/me/chat-key", get(chat_lock::get).post(chat_lock::create))
        .route(
            "/me/chat-key/password",
            post(chat_lock::verify).put(chat_lock::relock),
        )
        .route("/me/chat-key/start-over", post(chat_lock::start_over))
        .route("/me/chats", get(chats::list).post(chats::create))
        .route("/me/chats/{id}", get(chats::get).delete(chats::delete))
        .route("/me/chats/{id}/messages", post(chats::post_message))
        .route("/admin/staff", get(accounts::list).post(accounts::invite))
        .route("/admin/staff/{id}", axum::routing::delete(accounts::remove))
        .route("/admin/staff/{id}/reset", post(accounts::reset))
        .route("/admin/staff/{id}/unlock", post(accounts::unlock))
        .route(
            "/admin/staff/{id}/two-step/reset",
            post(two_step::admin_reset),
        )
        .route("/admin/audit", get(audit::list))
        .route("/admin/audit.csv", get(audit::export_csv))
        .route("/admin/members/invite", post(members::invite))
        .route("/admin/members/invite/email", post(members::email_invite))
        .route("/admin/members/invites", get(members::list_invites))
        .route(
            "/admin/members/invites/{id}/resend",
            post(members::resend_invite),
        )
        .route(
            "/admin/members/invites/{id}/cancel",
            post(members::cancel_invite),
        )
        .route(
            "/admin/notice",
            get(notice::get_admin_notice).put(notice::put_admin_notice),
        )
        .route("/admin/people/{id}/suspend", post(admin::suspend))
        .route("/admin/people/{id}/restore", post(admin::restore))
        .route("/admin/people/{id}/remove", post(admin::remove))
        .route("/admin/email-status", get(admin::email_status))
        .route(
            "/admin/email-settings",
            get(admin::get_email_settings).put(admin::put_email_settings),
        )
        .route("/admin/email-settings/test", post(admin::test_email))
        .route("/admin/people/{id}/key", post(admin::create_tool_key))
        .route("/admin/people/{id}/tool-key", post(admin::create_tool_key))
        .route("/admin/accounts/{id}/topup", post(topup_account))
        .route("/admin/usage", get(admin_usage))
        .route(
            "/admin/people",
            get(admin::list_people).post(admin::create_person),
        )
        .route(
            "/admin/org-settings",
            get(admin::get_org_settings).put(admin::put_org_settings),
        )
        .route(
            "/admin/records/settings",
            get(records::get_settings).put(records::put_settings),
        )
        .route("/admin/records/preview", get(records::preview))
        .route("/admin/records/log", get(records::list_log))
        .route(
            "/admin/records/unlocked-chats/delete",
            post(records::delete_unlocked),
        )
        .route(
            "/admin/people/{id}/records/export",
            get(records::export_person),
        )
        .route(
            "/admin/people/{id}/records/chats",
            axum::routing::delete(records::delete_on_request),
        )
        .route("/admin/health", get(health::status))
        .route("/admin/alerts", get(health::alerts))
        .route("/feedback", post(feedback::create))
        .route("/admin/reports", get(feedback::list_reports))
        .route("/admin/reports/open-count", get(feedback::open_count))
        .route("/admin/reports/{id}/done", post(feedback::mark_done))
        .route(
            "/admin/backups/settings",
            get(backups::get_settings).put(backups::put_settings),
        )
        .route("/admin/backups", get(backups::list_handler))
        .route("/admin/backups/run", post(backups::run_now))
        .route("/admin/backups/{id}/check", post(backups::check))
        .route("/admin/machines", get(lucid_admin::machines))
        .route("/admin/models", get(lucid_admin::models))
        .route(
            "/admin/models/member-model",
            axum::routing::put(lucid_admin::put_member_model),
        )
        .route("/admin/models/download", post(lucid_admin::download))
        .route(
            "/admin/models/download-progress",
            get(lucid_admin::download_progress),
        )
        // Full LUCID control from "Your machines". Reads are for any staff
        // member; every change is admin only (checked in each handler).
        .route("/admin/lucid/overview", get(lucid_control::overview))
        .route("/admin/lucid/status", get(lucid_control::status))
        .route("/admin/lucid/telemetry", get(lucid_control::telemetry))
        .route("/admin/lucid/probe", get(lucid_control::probe))
        .route("/admin/lucid/runtime", get(lucid_control::runtime))
        .route("/admin/lucid/cluster", get(lucid_control::cluster))
        .route("/admin/lucid/models", get(lucid_control::models_list))
        .route("/admin/lucid/peers", get(lucid_control::peers))
        .route(
            "/admin/lucid/peers/{peer_id}/nickname",
            axum::routing::put(lucid_control::put_nickname).delete(lucid_control::delete_nickname),
        )
        .route("/admin/lucid/settings", post(lucid_control::put_settings))
        .route("/admin/lucid/provide", post(lucid_control::provide))
        .route("/admin/lucid/folders", post(lucid_control::folders))
        .route("/admin/lucid/invitations", post(lucid_control::invitations))
        .route("/admin/lucid/enroll", post(lucid_control::enroll))
        .route(
            "/admin/lucid/probe/refresh",
            post(lucid_control::probe_refresh),
        )
        .route(
            "/admin/lucid/runtime/setup",
            post(lucid_control::runtime_setup),
        )
        .route(
            "/admin/lucid/cluster/rebalance",
            post(lucid_control::cluster_rebalance),
        )
        .route(
            "/admin/lucid/cluster/plan",
            post(lucid_control::cluster_plan),
        )
        .route(
            "/admin/lucid/cluster/execute",
            post(lucid_control::cluster_execute),
        )
        .route("/admin/lucid/restart", post(lucid_control::restart))
        .route("/admin/lucid/actions", get(lucid_control::actions))
        // A helper asks this hub to enroll back. The single-use token in the
        // join code is the whole proof; no session is involved.
        .route("/helper/enroll-back", post(lucid_control::enroll_back))
        .route(
            "/admin/setup",
            get(wizard::get_setup).put(wizard::put_setup),
        )
        .route("/admin/share-base", get(wizard::share_base))
        .route("/admin/setup/check-cert", post(wizard::check_cert))
        .route("/admin/setup/tls", axum::routing::put(wizard::put_tls))
        .route("/admin/setup/test-chat", post(wizard::test_chat))
        .route("/admin/allowance", get(admin::list_allowance))
        .route("/admin/guests", get(guests::list).post(guests::create))
        .route("/guest/redeem", post(guests::redeem))
        .route("/admin/metrics", get(list_metrics))
        .route("/admin/metrics/run", post(run_metrics))
        .route(
            "/admin/overflow",
            get(overflow::list).post(overflow::create),
        )
        .route(
            "/admin/overflow/{id}",
            axum::routing::put(overflow::update).delete(overflow::delete),
        )
        .route("/admin/overflow/{id}/test", post(overflow::test))
        .route("/admin/overflow/order", axum::routing::put(overflow::order))
        // Step 8 routes kept as a co-op-only adapter over the overflow list.
        .route(
            "/admin/settings/coop",
            get(settings::get_coop).put(settings::put_coop),
        )
        .route("/admin/settings/coop/test", post(settings::test_coop))
        .route(
            "/admin/settings/strata",
            get(strata::get_settings).put(strata::put_settings),
        )
        .route("/admin/settings/strata/check", post(strata::check))
        // Plan step 5: hardware check, updates from the dashboard, support
        // bundle. Each handler checks that the caller is a staff admin.
        .route(
            "/admin/updates",
            get(updates::status).put(updates::put_settings),
        )
        .route("/admin/updates/check", post(updates::check))
        .route("/admin/updates/download", post(updates::download))
        .route("/admin/updates/install", post(updates::install))
        .route("/admin/updates/revert", post(updates::revert))
        .route("/admin/support/bundle", get(support::bundle))
        .route("/admin/hardware-check", get(hardware::get))
        // Plan step 7: automatic HTTPS (ACME, http-01 or dns-01).
        .route("/admin/https/acme", get(acme::get_status))
        .route("/admin/https/acme/issue", post(acme::issue))
        .route(
            "/admin/https/acme/settings",
            get(acme::get_settings).put(acme::put_settings),
        )
        // Agent-Ready Standard v1.0: public discovery (Levels 0 & 2),
        // operator controls and delegated MCP (Level 3).
        .route("/robots.txt", get(agent_access::robots_txt))
        .route("/llms.txt", get(agent_access::llms_txt))
        .route("/api/public/info", get(agent_access::public_info))
        .route(
            "/api/public/openapi.json",
            get(agent_access::public_openapi),
        )
        .route(
            "/agent/mcp",
            post(agent_access::mcp_handler).layer(axum::extract::DefaultBodyLimit::max(
                agent_access::MAX_MCP_BODY_BYTES,
            )),
        )
        .route("/admin/agent-access", get(agent_access::admin_get))
        .route(
            "/admin/agent-access/policy",
            axum::routing::put(agent_access::admin_put_policy),
        )
        .route(
            "/admin/agent-access/tokens",
            get(agent_access::admin_list_tokens).post(agent_access::admin_mint_token),
        )
        .route(
            "/admin/agent-access/tokens/{id}",
            axum::routing::delete(agent_access::admin_revoke_token),
        )
        .route(
            "/admin/agent-access/audit",
            get(agent_access::admin_get_audit),
        )
        .route("/v1/chat/completions", post(injector_chat))
        .route("/v1/models", get(injector_models));

    let app = if dashboard_dir.is_some() {
        app.fallback(static_file)
    } else {
        app.fallback(not_found)
    };

    let agent_access = agent_access::AgentAccess::for_data_dir(&state.data_dir);
    let header_state = state.clone();
    app.layer(middleware::from_fn_with_state(state.clone(), two_step_rule))
        .layer(middleware::from_fn(csrf_guard))
        .layer(middleware::from_fn(agent_access::agent_token_gate))
        .layer(axum::Extension(agent_access))
        .layer(middleware::from_fn_with_state(
            header_state,
            security_headers,
        ))
        .with_state(state)
}

/// Staff routes stay closed until a required second sign-in step is set up.
/// `StaffSession` holds the rule; asking it here covers every `/admin/` path,
/// whatever the handler takes. Its other refusals are left to the handler.
async fn two_step_rule(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if !request.uri().path().starts_with("/admin/") {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    match StaffSession::from_request_parts(&mut parts, &state).await {
        Err(
            error @ (AuthError::TwoStepSetupRequired
            | AuthError::TwoStepUnknown(_)
            | AuthError::Database(_)),
        ) => error.into_response(),
        _ => next.run(Request::from_parts(parts, body)).await,
    }
}

/// Headers every response gets. The CSP suits the built single-page dashboard
/// (its own scripts and styles, no framing). `wasm-unsafe-eval` lets the page
/// start libsodium, which is WebAssembly and locks the member's chat key; it
/// does not allow `eval`. HSTS is added only when the
/// service is serving TLS, so a plain-HTTP install is never told to upgrade.
async fn security_headers(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
             img-src 'self' data:; font-src 'self' data:; connect-src 'self'; \
             frame-ancestors 'none'; base-uri 'self'; form-action 'self'; object-src 'none'",
        ),
    );
    if state.cookie_secure {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    response
}

/// The host part of an `Origin` or `Referer` URL: the scheme, path and query
/// are dropped, and a bare `null` Origin never matches a real host.
fn url_host(value: &str) -> &str {
    value
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(value)
        .split('/')
        .next()
        .unwrap_or_default()
}

/// The host the request was sent to. HTTP/1.1 carries it in `Host`; HTTP/2
/// (what a browser uses over TLS, via ALPN) has no `Host` header and puts it
/// in the URI authority instead. A request with neither has no own origin to
/// compare against.
fn request_host<'a>(headers: &'a HeaderMap, uri: &'a Uri) -> Option<&'a str> {
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .filter(|host| !host.is_empty())
        .or_else(|| uri.authority().map(|authority| authority.as_str()))
}

/// True when a state-changing request proves it came from the page's own
/// origin. An `Origin` header wins when present; otherwise a `Referer` is
/// compared the same way. A request with neither cannot prove its origin.
fn request_is_same_origin(headers: &HeaderMap, uri: &Uri) -> bool {
    let host = match request_host(headers, uri) {
        Some(host) => host,
        None => return false,
    };
    if let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        return url_host(origin).eq_ignore_ascii_case(host);
    }
    if let Some(referer) = headers
        .get(header::REFERER)
        .and_then(|value| value.to_str().ok())
    {
        return url_host(referer).eq_ignore_ascii_case(host);
    }
    false
}

/// CSRF guard for cookie-authenticated state-changing requests: the request
/// must come from the same origin as `Host`, proven by `Origin` (or, when
/// there is no `Origin`, by `Referer`). A session-cookie request with neither
/// header is refused, so an origin-stripping client cannot ride the cookie.
/// Bearer-key calls, helper endpoints and other requests without the session
/// cookie are unaffected.
async fn csrf_guard(request: Request, next: Next) -> Response {
    let state_changing = matches!(
        *request.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if state_changing {
        let has_session_cookie = request
            .headers()
            .get(header::COOKIE)
            .and_then(|value| value.to_str().ok())
            .map(|cookies| cookies.contains(&format!("{}=", auth::SESSION_COOKIE)))
            .unwrap_or(false);
        if has_session_cookie && !request_is_same_origin(request.headers(), request.uri()) {
            return error_response(StatusCode::FORBIDDEN, "cross-origin request refused");
        }
    }
    next.run(request).await
}

async fn not_found() -> Response {
    error_response(StatusCode::NOT_FOUND, "not found")
}

/// The dashboard's `/setup` page. The single-page app routes it itself, so the
/// server returns `index.html`; without this a GET would be 405 because the
/// same path also accepts the setup POST.
async fn setup_page(State(state): State<AppState>) -> Response {
    static_file(State(state), Uri::from_static("/setup")).await
}

/// Whether `part` is an ordinary file name on every system. Windows reads a
/// backslash, a colon, a trailing dot or a device name as something else.
fn plain_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default();
    let stem = stem.to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    !part.is_empty()
        && !part.ends_with('.')
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        && !device
}

/// The file a request path names, relative to the dashboard folder. `None` when
/// any part of the path is not a plain name.
fn dashboard_file(path: &str) -> Option<PathBuf> {
    let path = path.trim_start_matches('/');
    let path = path.strip_suffix('/').unwrap_or(path);
    if path.is_empty() {
        return Some(PathBuf::from("index.html"));
    }
    path.split('/')
        .map(|part| plain_name(part).then_some(part))
        .collect()
}

/// Read `file` only when it really is inside `dir`, links followed.
async fn read_inside(dir: &std::path::Path, file: &std::path::Path) -> Option<Vec<u8>> {
    let root = tokio::fs::canonicalize(dir).await.ok()?;
    let real = tokio::fs::canonicalize(file).await.ok()?;
    if !real.starts_with(root) {
        return None;
    }
    tokio::fs::read(real).await.ok()
}

/// Serve the built dashboard. Unknown paths fall back to `index.html` so the
/// single-page app can route.
async fn static_file(State(state): State<AppState>, uri: Uri) -> Response {
    let Some(dir) = state.dashboard_dir.as_deref() else {
        return not_found().await;
    };
    let Some(relative) = dashboard_file(uri.path()) else {
        return error_response(StatusCode::FORBIDDEN, "bad path");
    };
    let candidate = dir.join(&relative);
    match read_inside(dir, &candidate).await {
        Some(bytes) => response_with_type(&candidate.to_string_lossy(), bytes),
        None => match tokio::fs::read(dir.join("index.html")).await {
            Ok(bytes) => response_with_type("index.html", bytes),
            Err(_) => not_found().await,
        },
    }
}

fn response_with_type(path: &str, bytes: Vec<u8>) -> Response {
    let content_type = match path.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "map" => "application/json",
        _ => "application/octet-stream",
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(bytes))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "read error"))
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

/// A valid Argon2 hash of a value nobody uses, hashed once. The login route
/// verifies against it for an unknown email so both answers cost the same.
fn dummy_password_hash() -> &'static str {
    static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HASH.get_or_init(|| {
        auth::hash_password("not-a-real-password").unwrap_or_else(|_| "!".to_string())
    })
}

/// `(id, display_name, email, role, staff_role, password_hash, status)`.
type LoginRow = (
    Uuid,
    String,
    Option<String>,
    String,
    Option<String>,
    String,
    String,
);

async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Result<Response, AuthError> {
    let email = body.email.trim();
    let account_key = lockout::account_key(email);
    let ip_key = lockout::request_ip(&headers, Some(peer.ip()), &state.trusted_proxies);
    let now = chrono::Utc::now();

    // A locked account or address is refused before the password is looked at,
    // so a right password does not help until the lock ends. The words are the
    // same for an unknown email, which is counted too.
    if let Some(lock) = lockout::check(&state.pool, &account_key, &ip_key, now).await? {
        return Ok(two_step::locked_response(lock));
    }

    // Staff passwords first, then member passwords. Guests sign in by
    // redeeming an invite; they have no password.
    let mut row: Option<LoginRow> = sqlx::query_as(
        "SELECT p.id, p.display_name, p.email, p.role, p.staff_role, c.password_hash, p.status \
             FROM people p JOIN staff_credentials c ON c.person_id = p.id \
             WHERE lower(p.email) = lower($1)",
    )
    .bind(email)
    .fetch_optional(&state.pool)
    .await?;
    if row.is_none() {
        row = sqlx::query_as(
            "SELECT p.id, p.display_name, p.email, p.role, p.staff_role, c.password_hash, p.status \
                 FROM people p JOIN member_credentials c ON c.person_id = p.id \
                 WHERE lower(p.email) = lower($1)",
        )
        .bind(email)
        .fetch_optional(&state.pool)
        .await?;
    }

    // Unknown email and wrong password get the same 401. A removed person is
    // refused exactly like an unknown one. Both count toward the lockout, so
    // a made-up address behaves like a real one.
    let Some((id, display_name, email, role, staff_role, password_hash, status)) = row else {
        // Verify against a dummy hash so an unknown address costs the same
        // Argon2 work as a known one; otherwise response time reveals which
        // emails have accounts despite the identical 401.
        let _ = auth::verify_password(dummy_password_hash(), &body.password);
        record_login_failure(&state, &account_key, &ip_key, email, now).await?;
        return Err(AuthError::Unauthorized);
    };
    if !auth::verify_password(&password_hash, &body.password) {
        record_login_failure(
            &state,
            &account_key,
            &ip_key,
            email.as_deref().unwrap_or(""),
            now,
        )
        .await?;
        return Err(AuthError::Unauthorized);
    }
    if status == "removed" {
        return Err(AuthError::Unauthorized);
    }
    if status == "suspended" {
        return Err(AuthError::Paused(auth::paused_message(&state.pool).await?));
    }

    // Staff with two-step sign-in get a short-lived challenge instead of a
    // session. The dashboard asks for the six-digit code next. The wrong-
    // password counter is cleared only after the full sign-in: a right
    // password alone must not lift a lock before the second step proves the
    // person, or a stolen password becomes an unlimited code-guessing token.
    if role == "staff" && two_step::enabled(&state.pool, id).await {
        let challenge = two_step::create_challenge(&state.pool, id).await?;
        return Ok(two_step::challenge_response(&challenge));
    }
    lockout::clear(&state.pool, "account", &account_key).await?;

    let token = auth::create_session(&state.pool, id).await?;
    // An admin signing in teaches the hub its own web address, so an upgraded
    // hub can send reset links without needing an invite first.
    if staff_role.as_deref() == Some("admin") {
        if let Some(origin) = headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
        {
            if let Err(error) = email::remember_origin(&state.pool, origin).await {
                tracing::warn!(%error, "could not remember the dashboard origin");
            }
        }
    }
    let me = accounts::MeResponse::load(&state.pool, id)
        .await
        .map_err(|_| AuthError::Unauthorized)?;
    audit::record(
        &state.pool,
        Some(id),
        &display_name,
        audit::SIGN_IN,
        Some(id),
        email.as_deref(),
        json!({ "method": "password" }),
    )
    .await;
    let mut response = Json(me).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        auth::session_cookie(&token, state.cookie_secure),
    );
    Ok(response)
}

/// Count one wrong password for the account and the caller's address, and
/// write the activity rows. A failure here never changes the answer to the
/// person.
async fn record_login_failure(
    state: &AppState,
    account_key: &str,
    ip_key: &str,
    email: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), AuthError> {
    let (account_failures, account_lock) = lockout::record_failure(
        &state.pool,
        "account",
        account_key,
        lockout::ACCOUNT_LIMIT,
        now,
    )
    .await?;
    let (_ip_failures, ip_lock) =
        lockout::record_failure(&state.pool, "ip", ip_key, lockout::IP_LIMIT, now).await?;
    audit::record(
        &state.pool,
        None,
        "unknown",
        audit::SIGN_IN_FAILURE,
        None,
        Some(email),
        json!({ "failures": account_failures }),
    )
    .await;
    if let Some(until) = account_lock {
        audit::record(
            &state.pool,
            None,
            "unknown",
            audit::LOCKED_OUT,
            None,
            Some(email),
            json!({ "scope": "account", "until": until }),
        )
        .await;
    }
    if let Some(until) = ip_lock {
        audit::record(
            &state.pool,
            None,
            "unknown",
            audit::LOCKED_OUT,
            None,
            Some(email),
            json!({ "scope": "ip", "until": until }),
        )
        .await;
    }
    Ok(())
}

async fn logout(State(state): State<AppState>, session: Session) -> Result<Response, AuthError> {
    auth::revoke_session(&state.pool, session.session_id).await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        auth::clear_session_cookie(state.cookie_secure),
    );
    Ok(response)
}

async fn me(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<accounts::MeResponse>, AppError> {
    Ok(Json(
        accounts::MeResponse::load(&state.pool, session.id).await?,
    ))
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("account not found")]
    AccountNotFound,
    #[error("person not found")]
    PersonNotFound,
    #[error("overflow provider not found")]
    ProviderNotFound,
    #[error("invalid request: {0}")]
    BadRequest(String),
    /// A bad request whose message is already staff-facing plain words; sent
    /// without the "invalid request:" prefix.
    #[error("{0}")]
    PlainBadRequest(String),
    #[error("forbidden")]
    Forbidden,
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("crypto error: {0}")]
    Crypto(#[from] crypto::CryptoError),
    #[error("allowance error: {0}")]
    Allowance(#[from] allowance::AllowanceError),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    /// A refusal the member pages translate themselves. `code` is stable.
    #[error("{message}")]
    Coded {
        status: StatusCode,
        code: &'static str,
        message: String,
    },
}

/// A short random id shown to the caller so a staff member can find the
/// matching server log line without the raw upstream text reaching the page.
pub(crate) fn reference_id() -> String {
    Uuid::new_v4().simple().to_string()[..8].to_string()
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let AppError::Coded {
            status,
            code,
            message,
        } = &self
        {
            return (*status, Json(json!({ "error": message, "code": code }))).into_response();
        }
        // Database text stays in the server log; the caller gets no schema or
        // constraint names, only a generic message.
        if let AppError::Database(error)
        | AppError::Allowance(allowance::AllowanceError::Database(error)) = &self
        {
            tracing::error!(%error, "database error");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "internal error" })),
            )
                .into_response();
        }
        let status = match &self {
            AppError::AccountNotFound | AppError::PersonNotFound | AppError::ProviderNotFound => {
                StatusCode::NOT_FOUND
            }
            AppError::BadRequest(_) | AppError::PlainBadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::Forbidden => StatusCode::FORBIDDEN,
            AppError::NotFound(_) => StatusCode::NOT_FOUND,
            AppError::Conflict(_) => StatusCode::CONFLICT,
            AppError::Allowance(allowance::AllowanceError::AccountNotFound) => {
                StatusCode::NOT_FOUND
            }
            AppError::Allowance(allowance::AllowanceError::BadTopup(_)) => StatusCode::BAD_REQUEST,
            AppError::Allowance(_) | AppError::Crypto(_) | AppError::Database(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
            AppError::Coded { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(json!({ "error": self.to_string() }))).into_response()
    }
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

#[derive(Debug, Deserialize)]
pub struct TopupRequest {
    pub amount_cents: i64,
}

#[derive(Debug, Serialize)]
pub struct TopupResponse {
    pub account_id: Uuid,
    pub balance_cents: i64,
    pub grace_cleared: bool,
    pub allowed: bool,
}

/// `POST /admin/accounts/:id/topup` (staff admin session): add credit to an
/// account.
async fn topup_account(
    State(state): State<AppState>,
    staff: StaffSession,
    Path(account_id): Path<Uuid>,
    Json(body): Json<TopupRequest>,
) -> Result<Json<TopupResponse>, AppError> {
    crate::accounts::require_admin(&state.pool, &staff).await?;
    let source = allowance::DbSpendSource::new(state.pool.clone());
    let decision = allowance::record_topup(
        &state.pool,
        &source,
        account_id,
        body.amount_cents,
        chrono::Utc::now().fixed_offset(),
    )
    .await?;
    audit::record_staff(
        &state.pool,
        &staff,
        audit::ALLOWANCE_CHANGED,
        None,
        None,
        json!({ "account_id": account_id, "added_cents": body.amount_cents, "balance_cents": decision.balance_cents }),
    )
    .await;
    allowance::spawn_reminder_email(&state, account_id, &decision);
    Ok(Json(TopupResponse {
        account_id,
        balance_cents: decision.balance_cents,
        grace_cleared: decision.grace_cleared,
        allowed: decision.allowed,
    }))
}

fn tool_key_hash(key: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(key.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub(crate) fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// A refusal whose `code` lets the member pages show their own translation.
pub(crate) fn error_response_code(status: StatusCode, message: &str, code: &str) -> Response {
    (status, Json(json!({ "error": message, "code": code }))).into_response()
}

/// The same, plus facts the page needs (for example when an allowance resets).
pub(crate) fn error_response_code_extra(
    status: StatusCode,
    message: &str,
    code: &str,
    extra: Value,
) -> Response {
    let mut body = json!({ "error": message, "code": code });
    if let (Some(object), Value::Object(extra)) = (body.as_object_mut(), extra) {
        for (key, value) in extra {
            object.insert(key, value);
        }
    }
    (status, Json(body)).into_response()
}

/// A resolved chat caller: the account that pays, and who is asking.
struct Caller {
    account_id: Uuid,
    person_id: Uuid,
    role: String,
}

/// Resolve the caller of a chat request: a signed-in session cookie (staff,
/// member or guest) or a per-person `tc_...` key as a bearer token.
async fn caller(state: &AppState, headers: &HeaderMap) -> Result<Caller, Response> {
    if let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    {
        if let Some((scheme, token)) = value.split_once(' ') {
            if scheme.eq_ignore_ascii_case("bearer") && token.starts_with("tc_") {
                return tool_key_caller(state, token).await;
            }
        }
        return Err(error_response(StatusCode::UNAUTHORIZED, "bad API key"));
    }

    let token = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .and_then(|cookies| {
            cookies.split(';').find_map(|pair| {
                let (name, value) = pair.split_once('=')?;
                (name.trim() == auth::SESSION_COOKIE).then(|| value.trim().to_string())
            })
        })
        .ok_or_else(|| error_response(StatusCode::UNAUTHORIZED, "sign in to chat"))?;

    let hash = auth::hash_token(&token);
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT p.id, p.status FROM sessions s JOIN people p ON p.id = s.person_id \
         WHERE s.token_hash = $1 AND s.revoked_at IS NULL AND s.expires_at > now()",
    )
    .bind(&hash)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    let (person_id, status) =
        row.ok_or_else(|| error_response(StatusCode::UNAUTHORIZED, "sign in to chat"))?;
    match status.as_str() {
        "removed" => return Err(error_response(StatusCode::UNAUTHORIZED, "sign in to chat")),
        "suspended" => {
            let message = auth::paused_message(&state.pool)
                .await
                .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
            return Err(error_response_code(
                StatusCode::FORBIDDEN,
                &message,
                "account_paused",
            ));
        }
        _ => {}
    }
    resolve_account(state, person_id).await
}

async fn tool_key_caller(state: &AppState, token: &str) -> Result<Caller, Response> {
    // A paused person's key is refused at once; a removed person's keys are
    // deleted when they are removed, and any straggler reads as a bad key.
    let person: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT k.person_id, p.status FROM tool_api_keys k \
         JOIN people p ON p.id = k.person_id \
         WHERE k.key_hash = $1 AND k.revoked_at IS NULL",
    )
    .bind(tool_key_hash(token))
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    let (person_id, status) =
        person.ok_or_else(|| error_response(StatusCode::UNAUTHORIZED, "bad API key"))?;
    match status.as_str() {
        "removed" => return Err(error_response(StatusCode::UNAUTHORIZED, "bad API key")),
        "suspended" => {
            let message = auth::paused_message(&state.pool)
                .await
                .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
            return Err(error_response(StatusCode::FORBIDDEN, &message));
        }
        _ => {}
    }
    resolve_account(state, person_id).await
}

/// The first account for a person, or a refusal when they have none.
async fn resolve_account(state: &AppState, person_id: Uuid) -> Result<Caller, Response> {
    let account: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT a.id, p.role FROM accounts a JOIN people p ON p.id = a.person_id \
         WHERE a.person_id = $1 ORDER BY a.created_at LIMIT 1",
    )
    .bind(person_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "database error"))?;
    let (account_id, role) = account
        .ok_or_else(|| error_response(StatusCode::FORBIDDEN, "no account for this person"))?;
    Ok(Caller {
        account_id,
        person_id,
        role,
    })
}

/// `POST /v1/chat/completions`: check the allowance, route through the provider
/// chain and save one `usage_receipts` row with the receipt values.
async fn injector_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let caller = match caller(&state, &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };

    let Ok(request) = serde_json::from_slice::<Value>(&body) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid JSON body");
    };

    let local_only = local_only::enabled(&state).await;
    let request_model = request
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let reservation = match chat_precheck(
        &state,
        caller.person_id,
        &caller.role,
        caller.account_id,
        &request_model,
        local_only,
    )
    .await
    {
        Ok(reservation) => reservation,
        Err(response) => return response,
    };

    let routed = match router::chat(&state, request, local_only).await {
        Ok(routed) => routed,
        Err(router::RouteFailure::Unreachable) => {
            reservation.release().await;
            tracing::error!("no AI provider answered");
            return error_response_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "The AI service is not reachable right now. Please try again in a few minutes.",
                "ai_busy",
            );
        }
        Err(router::RouteFailure::NoProvider) => {
            reservation.release().await;
            tracing::error!("no AI provider is configured");
            return error_response_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "The AI service is not configured yet.",
                "ai_not_configured",
            );
        }
        Err(router::RouteFailure::UpstreamError { status, body }) => {
            reservation.release().await;
            let reference = reference_id();
            tracing::error!(status, %reference, body_len = body.len(), "upstream AI error");
            return error_response_code(
                StatusCode::BAD_GATEWAY,
                &format!("The AI service returned an error. Reference {reference}."),
                "ai_error",
            );
        }
    };

    save_receipt(&state.pool, caller.account_id, &routed, reservation).await;

    let mut builder = Response::builder().status(routed.status);
    if let Some(content_type) = routed.content_type.as_deref() {
        if let Ok(value) = HeaderValue::from_str(content_type) {
            builder = builder.header(header::CONTENT_TYPE, value);
        }
    }
    for (name, value) in [
        ("x-lucid-routed-via", routed.routed_via.as_deref()),
        ("x-lucid-trust-label", routed.trust_label.as_deref()),
        (
            "x-lucid-receipt-verified",
            routed.receipt_verified.as_deref(),
        ),
        ("x-phase-receipt", routed.phase_receipt.as_deref()),
        ("x-towncompute-served-by", Some(routed.served_by.as_str())),
    ] {
        if let Some(value) = value {
            if let Ok(value) = HeaderValue::from_str(value) {
                builder = builder.header(name, value);
            }
        }
    }
    builder
        .body(Body::from(routed.body))
        .unwrap_or_else(|_| error_response(StatusCode::BAD_GATEWAY, "bad upstream response"))
}

/// How long an in-flight chat holds its share of the balance. Long enough for
/// a slow answer, short enough that a crashed request frees the credit again.
pub(crate) const CHAT_RESERVATION_SECS: i64 = 30 * 60;

/// An allowance reservation held while a chat is in flight. Dropping it
/// releases the credit asynchronously, so no error path can strand it.
pub(crate) struct ChatReservation {
    id: Uuid,
    pool: PgPool,
    finished: bool,
}

impl ChatReservation {
    pub(crate) fn id(&self) -> Uuid {
        self.id
    }

    /// The caller removed the row in its own transaction (receipt written or
    /// request abandoned); do not release it again.
    pub(crate) fn finish(&mut self) {
        self.finished = true;
    }

    pub(crate) async fn release(mut self) {
        self.finished = true;
        if let Err(error) = sqlx::query("DELETE FROM allowance_reservations WHERE id = $1")
            .bind(self.id)
            .execute(&self.pool)
            .await
        {
            tracing::warn!(%error, "could not release an allowance reservation");
        }
    }
}

impl Drop for ChatReservation {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let pool = self.pool.clone();
        let id = self.id;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = sqlx::query("DELETE FROM allowance_reservations WHERE id = $1")
                    .bind(id)
                    .execute(&pool)
                    .await;
            });
        }
    }
}

/// Local-only, allowance and guest-cap checks that every chat path shares.
/// On success the caller owns an allowance reservation and must settle or
/// release it. Returns a plain-language response when the request is refused.
pub(crate) async fn chat_precheck(
    state: &AppState,
    person_id: Uuid,
    role: &str,
    account_id: Uuid,
    model: &str,
    local_only: bool,
) -> Result<ChatReservation, Response> {
    if let Err(error) = notice::require_accepted(&state.pool, person_id, role).await {
        let (status, code, message) = match error {
            AppError::Coded {
                status,
                code,
                message,
            } => (status, code, message),
            other => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "unknown",
                other.to_string(),
            ),
        };
        return Err(error_response_code(status, &message, code));
    }

    if local_only && !local_only::is_lucid_model(state, model).await {
        return Err(error_response_code(
            StatusCode::FORBIDDEN,
            "This organization runs in local-only mode.",
            "local_only",
        ));
    }

    let source = allowance::DbSpendSource::new(state.pool.clone());
    let (decision, reservation) = match allowance::evaluate_and_reserve(
        &state.pool,
        &source,
        account_id,
        chrono::Utc::now().fixed_offset(),
        CHAT_RESERVATION_SECS,
    )
    .await
    {
        Ok(pair) => pair,
        Err(error) => {
            // Fail closed with a plain message. Do not charge anything: no
            // receipt is written and no reservation exists (audit COR-4).
            tracing::error!(%error, "allowance check failed");
            return Err(error_response_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "We could not check your allowance just now. Please try again in a minute.",
                "allowance_unavailable",
            ));
        }
    };
    let reservation = ChatReservation {
        id: reservation.unwrap_or_else(Uuid::nil),
        pool: state.pool.clone(),
        finished: false,
    };
    allowance::spawn_reminder_email(state, account_id, &decision);
    if !decision.allowed {
        reservation.release().await;
        // The page says when the allowance comes back: the next period start.
        let resets_at = decision
            .period_start
            .checked_add_months(chrono::Months::new(1))
            .map(|date| date.to_string());
        return Err(error_response_code_extra(
            StatusCode::PAYMENT_REQUIRED,
            &decision.reason,
            "allowance_exceeded",
            json!({ "resets_at": resets_at }),
        ));
    }

    // Guests have a hard cap on total spend. When the total cannot be read the
    // question is refused, not let through.
    match guest_over_cap(&state.pool, account_id).await {
        Ok(false) => {
            // The cap sees only answered questions, so a guest may have only a
            // few in the air: that bounds how far the total can go past it.
            let open = guest_has_too_many_open(&state.pool, account_id).await;
            if let Some(refusal) = guest_in_flight_refusal(open) {
                reservation.release().await;
                return Err(refusal);
            }
        }
        Ok(true) => {
            reservation.release().await;
            return Err(error_response_code(
                StatusCode::PAYMENT_REQUIRED,
                "This guest invite has reached its limit.",
                "guest_limit",
            ));
        }
        Err(error) => {
            tracing::error!(%error, "guest limit check failed");
            reservation.release().await;
            return Err(allowance_unavailable());
        }
    }
    Ok(reservation)
}

const GUEST_QUESTIONS_AT_ONCE: i64 = 3;

/// The guest limits could not be read, so nothing is asked of the AI.
fn allowance_unavailable() -> Response {
    error_response_code(
        StatusCode::SERVICE_UNAVAILABLE,
        "We could not check your allowance just now. Please try again in a minute.",
        "allowance_unavailable",
    )
}

/// The answer when a guest may not ask yet, from [`guest_has_too_many_open`].
fn guest_in_flight_refusal(open: Result<bool, sqlx::Error>) -> Option<Response> {
    match open {
        Ok(false) => None,
        Ok(true) => Some(error_response_code(
            StatusCode::TOO_MANY_REQUESTS,
            "Wait until your other questions are answered, then ask again.",
            "guest_busy",
        )),
        Err(error) => {
            tracing::error!(%error, "guest limit check failed");
            Some(allowance_unavailable())
        }
    }
}

/// True when this is a guest account with more questions being answered, this
/// one included, than a guest may have at once. Each holds a reservation.
async fn guest_has_too_many_open(pool: &PgPool, account_id: Uuid) -> Result<bool, sqlx::Error> {
    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM allowance_reservations r JOIN accounts a ON a.id = r.account_id \
         WHERE a.id = $1 AND a.kind = 'guest' AND r.expires_at > now()",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await?;
    Ok(open > GUEST_QUESTIONS_AT_ONCE)
}

/// True when this is a guest account whose total spend has reached the cap.
async fn guest_over_cap(pool: &PgPool, account_id: Uuid) -> Result<bool, sqlx::Error> {
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await?;
    if kind.as_deref() != Some("guest") {
        return Ok(false);
    }
    // Sum the `numeric` column as numeric and round once, in cent integers.
    let total: i64 = sqlx::query_scalar(
        "SELECT COALESCE(ROUND(SUM(spend_cents)), 0)::bigint \
         FROM usage_receipts WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await?;
    Ok(total >= guests::GUEST_CAP_CENTS)
}

/// Save one usage row and turn the allowance reservation into that receipt in
/// one transaction. A failure here is logged and never fails the request.
async fn save_receipt(
    pool: &PgPool,
    account_id: Uuid,
    routed: &router::Routed,
    mut reservation: ChatReservation,
) {
    // Our own id is the idempotency key; the provider's request id is only
    // display data and may repeat (audit COR-8).
    let receipt_id = Uuid::new_v4();
    let mut tx = match pool.begin().await {
        Ok(tx) => tx,
        Err(error) => {
            tracing::error!(%error, "failed to save usage receipt");
            return;
        }
    };
    if let Err(error) = sqlx::query("DELETE FROM allowance_reservations WHERE id = $1")
        .bind(reservation.id())
        .execute(&mut *tx)
        .await
    {
        tracing::warn!(%error, "could not release an allowance reservation");
    }
    let result = sqlx::query(
        "INSERT INTO usage_receipts \
         (id, account_id, provider_id, request_id, model, tokens_in, tokens_out, spend_cents, \
          x_lucid_routed_via, x_lucid_trust_label, x_lucid_receipt_verified, x_phase_receipt, \
          x_lucid_route, x_lucid_verification, x_lucid_route_explanation, served_by) \
         VALUES ($1, $2, $3, $4, $5, $6::int, $7::int, $8::numeric, $9, $10, $11, $12, \
                 $13, $14, $15, $16) \
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(receipt_id)
    .bind(account_id)
    .bind(routed.provider_id)
    .bind(&routed.request_id)
    .bind(&routed.model)
    .bind(routed.tokens_in)
    .bind(routed.tokens_out)
    .bind(routed.cost_cents)
    .bind(&routed.routed_via)
    .bind(&routed.trust_label)
    .bind(&routed.receipt_verified)
    .bind(&routed.phase_receipt)
    .bind(&routed.lucid_route)
    .bind(&routed.lucid_verification)
    .bind(&routed.lucid_route_explanation)
    .bind(&routed.served_by)
    .execute(&mut *tx)
    .await;
    match result {
        Ok(_) => {
            if let Err(error) = tx.commit().await {
                tracing::error!(%error, "failed to save usage receipt");
                return;
            }
            reservation.finish();
        }
        Err(error) => {
            tracing::error!(%error, "failed to save usage receipt");
            // The reservation is still released by the guard's Drop.
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct MetricsRunQuery {
    pub day: Option<chrono::NaiveDate>,
}

/// `POST /admin/metrics/run?day=YYYY-MM-DD` (staff session): rebuild one daily
/// row on demand, for tests and catch-up.
async fn run_metrics(
    State(state): State<AppState>,
    _staff: StaffSession,
    Query(query): Query<MetricsRunQuery>,
) -> Result<Json<metrics::DailyMetricRow>, AppError> {
    let day = query.day.unwrap_or_else(metrics::yesterday_local);
    Ok(Json(metrics::run_for_day(&state.pool, day).await?))
}

#[derive(Debug, Deserialize)]
pub struct MetricsListQuery {
    pub days: Option<i64>,
}

/// `GET /admin/metrics?days=14` (staff session): the most recent daily rows.
async fn list_metrics(
    State(state): State<AppState>,
    _staff: StaffSession,
    Query(query): Query<MetricsListQuery>,
) -> Result<Json<Vec<metrics::DailyMetricRow>>, AppError> {
    Ok(Json(
        metrics::list_daily(&state.pool, query.days.unwrap_or(14)).await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct UsageQuery {
    pub account_id: Uuid,
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct UsageRow {
    pub id: Uuid,
    pub account_id: Uuid,
    pub request_id: String,
    pub model: String,
    pub tokens_in: i32,
    pub tokens_out: i32,
    pub spend_cents: f64,
    pub x_lucid_routed_via: Option<String>,
    pub x_lucid_trust_label: Option<String>,
    pub x_lucid_receipt_verified: Option<String>,
    pub x_phase_receipt: Option<String>,
    pub served_by: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// `GET /admin/usage?account_id=...&limit=...` (staff session): recent rows.
async fn admin_usage(
    State(state): State<AppState>,
    _staff: StaffSession,
    Query(query): Query<UsageQuery>,
) -> Result<Json<Vec<UsageRow>>, AppError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 500);
    let rows = sqlx::query_as::<_, UsageRow>(
        "SELECT id, account_id, request_id, model, tokens_in, tokens_out, \
         spend_cents::float8 AS spend_cents, x_lucid_routed_via, x_lucid_trust_label, \
         x_lucid_receipt_verified, x_phase_receipt, served_by, created_at \
         FROM usage_receipts WHERE account_id = $1 \
         ORDER BY created_at DESC LIMIT $2",
    )
    .bind(query.account_id)
    .bind(limit)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows))
}

/// `GET /v1/models`: the local engine's model list, for a signed-in caller or
/// a `tc_...` key.
async fn injector_models(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = caller(&state, &headers).await {
        return response;
    }
    Json(router::models(&state).await).into_response()
}

/// Load service configuration from the environment.
pub struct Config {
    pub database_url: String,
    pub key_enc_key: String,
    pub bind_addr: String,
    pub default_model: String,
    pub cookie_secure: bool,
    pub lucid_base_url: String,
    /// `TOWNCOMPUTE_SEARCH_URL`: SearXNG base URL; empty or unset is off.
    pub search_url: Option<String>,
    /// `TOWNCOMPUTE_SEARCH_PLAN_MODEL`: model that plans web searches; empty
    /// or unset uses the member's model.
    pub search_plan_model: Option<String>,
    pub local_only_forced: bool,
    pub dashboard_dir: Option<PathBuf>,
    pub tls_cert_path: Option<PathBuf>,
    pub tls_key_path: Option<PathBuf>,
    /// `TOWNCOMPUTE_DATA_DIR`: generated files live here (default `./data`).
    pub data_dir: PathBuf,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let get = |name: &str| {
            std::env::var(name).map_err(|_| format!("missing required env var {name}"))
        };
        let path = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let tls_cert_path = path("TLS_CERT_PATH");
        let tls_key_path = path("TLS_KEY_PATH");
        let cookie_secure = std::env::var("TOWNCOMPUTE_COOKIE_SECURE")
            .map(|value| value == "1")
            .unwrap_or(tls_cert_path.is_some() && tls_key_path.is_some());
        Ok(Self {
            database_url: get("DATABASE_URL")?,
            key_enc_key: get("TOWNCOMPUTE_KEY_ENC_KEY")?,
            bind_addr: std::env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into()),
            default_model: std::env::var("TOWNCOMPUTE_DEFAULT_MODEL")
                .unwrap_or_else(|_| "phi4-mini:latest".into()),
            cookie_secure,
            lucid_base_url: std::env::var("TOWNCOMPUTE_LUCID_URL")
                .unwrap_or_else(|_| LEGACY_LUCID_BASE_URL.into()),
            search_url: std::env::var("TOWNCOMPUTE_SEARCH_URL")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            search_plan_model: std::env::var("TOWNCOMPUTE_SEARCH_PLAN_MODEL")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            local_only_forced: std::env::var("TOWNCOMPUTE_LOCAL_ONLY")
                .map(|value| value == "1")
                .unwrap_or(false),
            dashboard_dir: path("TOWNCOMPUTE_DASHBOARD_DIR"),
            tls_cert_path,
            tls_key_path,
            data_dir: std::env::var("TOWNCOMPUTE_DATA_DIR")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("./data")),
        })
    }
}

/// Where the service finds its TLS files on start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TlsChoice {
    Custom {
        cert: PathBuf,
        key: PathBuf,
    },
    SelfSigned {
        cert: PathBuf,
        key: PathBuf,
    },
    /// Let's Encrypt certificate fetched automatically. `cert`/`key` are the
    /// ACME certificate; `fallback_cert`/`fallback_key` are the self-signed
    /// pair served until the first certificate arrives.
    Automatic {
        domain: String,
        cert: PathBuf,
        key: PathBuf,
        fallback_cert: PathBuf,
        fallback_key: PathBuf,
        staging: bool,
    },
    None,
}

impl TlsChoice {
    /// The certificate the service is serving with. Every automatic-HTTPS
    /// choice counts as TLS on, even before the certificate exists, so the
    /// cookie, Origin/Host check and listen address treat it like any other
    /// HTTPS choice.
    pub fn files(&self) -> Option<(PathBuf, PathBuf)> {
        match self {
            TlsChoice::Custom { cert, key }
            | TlsChoice::SelfSigned { cert, key }
            | TlsChoice::Automatic { cert, key, .. } => Some((cert.clone(), key.clone())),
            TlsChoice::None => None,
        }
    }

    /// The pair to load at start. Automatic uses the real certificate once it
    /// exists and the self-signed fallback until then.
    pub fn serving_files(&self) -> Option<(PathBuf, PathBuf)> {
        match self {
            TlsChoice::Automatic {
                cert,
                key,
                fallback_cert,
                fallback_key,
                ..
            } => {
                if cert.is_file() && key.is_file() {
                    Some((cert.clone(), key.clone()))
                } else {
                    Some((fallback_cert.clone(), fallback_key.clone()))
                }
            }
            other => other.files(),
        }
    }
}

/// Where the service listens. `BIND_ADDR` gives the address and the port; when
/// HTTPS is on, the port saved in the setup wizard (`public_port`) wins,
/// because that is the port the quick-start sheet prints and the firewall rule
/// names. With HTTPS off the saved port may be a router's forwarded port, so
/// the local bind port stays as configured.
pub fn listen_addr(
    bind_addr: &str,
    tls: &TlsChoice,
    public_port: Option<i32>,
) -> Result<std::net::SocketAddr, String> {
    let mut addr: std::net::SocketAddr = bind_addr
        .parse()
        .map_err(|_| format!("invalid BIND_ADDR {bind_addr}"))?;
    if tls.files().is_some() {
        if let Some(port) = public_port.and_then(|port| u16::try_from(port).ok()) {
            if port != 0 {
                addr.set_port(port);
            }
        }
    }
    Ok(addr)
}

/// The saved automatic-HTTPS settings, grouped so `choose_tls` keeps a
/// readable argument list.
#[derive(Debug, Clone, Copy, Default)]
pub struct AcmeChoice<'a> {
    pub domain: Option<&'a str>,
    pub staging: bool,
}

/// The environment wins over the wizard settings; the wizard settings are used
/// when the environment names no certificate. No hot reload: a restart reads
/// this again.
pub fn choose_tls(
    env_cert: Option<PathBuf>,
    env_key: Option<PathBuf>,
    tls_mode: Option<&str>,
    cert_path: Option<&str>,
    key_path: Option<&str>,
    acme: AcmeChoice<'_>,
    data_dir: &std::path::Path,
) -> TlsChoice {
    if let (Some(cert), Some(key)) = (env_cert, env_key) {
        return TlsChoice::Custom { cert, key };
    }
    let saved_pair = || {
        let cert = cert_path.map(str::trim).filter(|path| !path.is_empty())?;
        let key = key_path.map(str::trim).filter(|path| !path.is_empty())?;
        Some(TlsChoice::Custom {
            cert: PathBuf::from(cert),
            key: PathBuf::from(key),
        })
    };
    match tls_mode {
        Some("cert") => saved_pair().unwrap_or(TlsChoice::None),
        Some("self_signed") => {
            let (cert, key) = wizard::self_signed_paths(data_dir);
            TlsChoice::SelfSigned { cert, key }
        }
        Some("acme") => {
            let Some(domain) = acme.domain.map(str::trim).filter(|value| !value.is_empty()) else {
                return TlsChoice::None;
            };
            let (cert, key) = acme::cert_paths(data_dir, acme.staging);
            let (fallback_cert, fallback_key) = wizard::self_signed_paths(data_dir);
            TlsChoice::Automatic {
                domain: domain.to_string(),
                cert,
                key,
                fallback_cert,
                fallback_key,
                staging: acme.staging,
            }
        }
        _ => TlsChoice::None,
    }
}

#[cfg(test)]
mod listen_addr_tests {
    use super::{listen_addr, TlsChoice};
    use std::path::PathBuf;

    fn https() -> TlsChoice {
        TlsChoice::SelfSigned {
            cert: PathBuf::from("cert.pem"),
            key: PathBuf::from("key.pem"),
        }
    }

    #[test]
    fn https_listens_on_the_saved_public_port() {
        let addr = listen_addr("0.0.0.0:8090", &https(), Some(443)).unwrap();
        assert_eq!(addr.to_string(), "0.0.0.0:443");
    }

    #[test]
    fn https_without_a_saved_port_keeps_the_bind_port() {
        let addr = listen_addr("0.0.0.0:8090", &https(), None).unwrap();
        assert_eq!(addr.to_string(), "0.0.0.0:8090");
    }

    #[test]
    fn plain_http_keeps_the_bind_port() {
        let addr = listen_addr("0.0.0.0:8090", &TlsChoice::None, Some(443)).unwrap();
        assert_eq!(addr.to_string(), "0.0.0.0:8090");
    }
}

#[cfg(test)]
mod automatic_tls_tests {
    use super::*;
    use crate::crypto::Crypto;
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use sqlx::postgres::PgPoolOptions;
    use tower::ServiceExt;

    fn state(data_dir: &std::path::Path) -> AppState {
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .expect("lazy pool");
        let tls = choose_tls(
            None,
            None,
            Some("acme"),
            None,
            None,
            AcmeChoice {
                domain: Some("hub.example.com"),
                staging: true,
            },
            data_dir,
        );
        AppState {
            pool,
            crypto: Crypto::from_base64("MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=")
                .expect("crypto"),
            default_model: "test".into(),
            cookie_secure: tls.files().is_some(),
            http: reqwest::Client::new(),
            lucid_base_url: "http://127.0.0.1:1/v1".into(),
            search_url: None,
            search_plan_model: None,
            local_only_forced: false,
            dashboard_dir: None,
            lucid_admin: crate::lucid_admin::LucidAdmin::from_env(),
            database_url: None,
            data_dir: data_dir.to_path_buf(),
            trusted_proxies: Vec::new(),
            tls,
            acme: crate::acme::AcmeSlot::new(None),
        }
    }

    #[test]
    fn acme_mode_chooses_automatic_tls() {
        let root = std::path::Path::new("data");
        let tls = choose_tls(
            None,
            None,
            Some("acme"),
            None,
            None,
            AcmeChoice {
                domain: Some("hub.example.com"),
                staging: true,
            },
            root,
        );
        match &tls {
            TlsChoice::Automatic {
                domain,
                staging,
                cert,
                ..
            } => {
                assert_eq!(domain, "hub.example.com");
                assert!(*staging);
                assert!(cert.ends_with("acme/staging/cert.pem"));
            }
            other => panic!("expected Automatic, got {other:?}"),
        }
        // Automatic counts as TLS on, so cookies are Secure and the listen
        // address follows the public port.
        assert!(tls.files().is_some());
        assert_eq!(
            listen_addr("0.0.0.0:8090", &tls, Some(443))
                .unwrap()
                .to_string(),
            "0.0.0.0:443"
        );
    }

    #[test]
    fn acme_mode_without_a_domain_stays_plain() {
        let tls = choose_tls(
            None,
            None,
            Some("acme"),
            None,
            None,
            AcmeChoice {
                domain: Some("   "),
                staging: true,
            },
            std::path::Path::new("data"),
        );
        assert_eq!(tls, TlsChoice::None);
    }

    #[tokio::test]
    async fn automatic_https_guards_origin_and_would_secure_the_cookie() {
        let dir = std::env::temp_dir().join("towncompute-acme-unit");
        let state = state(&dir);
        assert!(
            state.cookie_secure,
            "automatic HTTPS sets Secure on the session cookie"
        );
        let app = build_app(state);

        let bad = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/anything")
                    .header(header::COOKIE, format!("{}=", auth::SESSION_COOKIE))
                    .header(header::ORIGIN, "https://evil.example")
                    .header(header::HOST, "hub.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::FORBIDDEN);

        let same = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/anything")
                    .header(header::COOKIE, format!("{}=", auth::SESSION_COOKIE))
                    .header(header::ORIGIN, "https://hub.example.com")
                    .header(header::HOST, "hub.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(same.status(), StatusCode::FORBIDDEN);
    }
}

#[cfg(test)]
mod csrf_guard_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    async fn status(origin: Option<&str>, referer: Option<&str>, cookie: bool) -> StatusCode {
        status_with(
            "/anything",
            Some("hub.example.com"),
            origin,
            referer,
            cookie,
        )
        .await
    }

    /// A POST over HTTP/2 sends no `Host` header: the host lives only in the
    /// request URI's authority (absolute-form), which the guard must accept.
    async fn status_with(
        uri: &str,
        host: Option<&str>,
        origin: Option<&str>,
        referer: Option<&str>,
        cookie: bool,
    ) -> StatusCode {
        let app = Router::new()
            .route("/anything", post(|| async { StatusCode::NO_CONTENT }))
            .layer(middleware::from_fn(csrf_guard));
        let mut request = Request::builder().method(Method::POST).uri(uri);
        if let Some(host) = host {
            request = request.header(header::HOST, host);
        }
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        if let Some(referer) = referer {
            request = request.header(header::REFERER, referer);
        }
        if cookie {
            request = request.header(header::COOKIE, format!("{}=", auth::SESSION_COOKIE));
        }
        app.oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[test]
    fn only_plain_names_name_a_dashboard_file() {
        let file = |path: &str| dashboard_file(path);
        for (path, relative) in [
            ("/", "index.html"),
            ("/setup", "setup"),
            ("/activity/", "activity"),
            ("/settings/coop", "settings/coop"),
            ("/assets/index-11e2_T0w.js", "assets/index-11e2_T0w.js"),
            ("/accept-invite/AbC-123_x", "accept-invite/AbC-123_x"),
            ("/console/com10.txt", "console/com10.txt"),
        ] {
            assert_eq!(file(path), Some(PathBuf::from(relative)), "{path}");
        }
        for path in [
            "/C:/Windows/win.ini",
            "/c:win.ini",
            "//server\\share\\file",
            "/\\server\\share",
            "/\\Windows\\win.ini",
            "/assets\\..\\..\\hub.env",
            "/index.html::$DATA",
            "/index.html.",
            "/index.html%20",
            "/assets./x.js",
            "/..",
            "/../hub.env",
            "/assets/../../hub.env",
            "/./x",
            "/assets//x.js",
            "/a b",
            "/nul",
            "/CON",
            "/assets/aux.js",
            "/com1.txt",
            "/LPT9",
            "/~1",
        ] {
            assert_eq!(file(path), None, "{path}");
        }
    }

    #[test]
    fn url_host_drops_scheme_path_and_query() {
        assert_eq!(url_host("https://hub.example.com"), "hub.example.com");
        assert_eq!(
            url_host("https://hub.example.com:8443/path?q=1"),
            "hub.example.com:8443"
        );
        assert_eq!(url_host("null"), "null");
    }

    #[tokio::test]
    async fn cookie_post_with_neither_origin_nor_referer_is_refused() {
        assert_eq!(
            status(None, None, true).await,
            StatusCode::FORBIDDEN,
            "a session-cookie POST must prove its origin"
        );
    }

    #[tokio::test]
    async fn http2_request_without_host_uses_the_uri_authority() {
        // No `Host` header at all, as over HTTP/2; the authority is the host.
        assert_eq!(
            status_with(
                "https://hub.example.com/anything",
                None,
                Some("https://hub.example.com"),
                None,
                true,
            )
            .await,
            StatusCode::NO_CONTENT,
            "same-origin over HTTP/2 passes"
        );
        assert_eq!(
            status_with(
                "https://hub.example.com/anything",
                None,
                Some("https://evil.example"),
                None,
                true,
            )
            .await,
            StatusCode::FORBIDDEN,
            "cross-origin over HTTP/2 is still refused"
        );
        assert_eq!(
            status_with(
                "https://hub.example.com:8090/anything",
                None,
                Some("https://hub.example.com:8090"),
                None,
                true,
            )
            .await,
            StatusCode::NO_CONTENT,
            "the authority keeps its port"
        );
    }

    #[tokio::test]
    async fn same_origin_and_same_referer_are_allowed() {
        assert_eq!(
            status(Some("https://hub.example.com"), None, true).await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            status(None, Some("https://hub.example.com/me/chats"), true).await,
            StatusCode::NO_CONTENT
        );
    }

    #[tokio::test]
    async fn cross_origin_and_cross_referer_are_refused() {
        assert_eq!(
            status(Some("https://evil.example"), None, true).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status(None, Some("https://evil.example/x"), true).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status(Some("null"), None, true).await,
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn requests_without_the_session_cookie_are_untouched() {
        // Bearer-key, helper and login traffic does not carry `tc_session`.
        assert_eq!(
            status(None, None, false).await,
            StatusCode::NO_CONTENT,
            "non-cookie POST stays open"
        );
    }
}

#[cfg(test)]
mod login_timing_tests {
    use super::*;

    #[test]
    fn a_database_error_is_not_reported_as_a_busy_guest() {
        let status = |open| super::guest_in_flight_refusal(open).map(|answer| answer.status());
        assert_eq!(status(Ok(false)), None);
        assert_eq!(status(Ok(true)).map(|code| code.as_u16()), Some(429));
        let failed = status(Err(sqlx::Error::PoolTimedOut));
        assert_eq!(failed.map(|code| code.as_u16()), Some(503));
    }

    /// The unknown-email branch verifies against this fixed hash so it costs
    /// the same Argon2 work as a real password check.
    #[test]
    fn dummy_hash_is_a_real_argon2_hash_that_verifies() {
        let hash = dummy_password_hash();
        assert!(hash.starts_with("$argon2"), "{hash}");
        assert!(auth::verify_password(hash, "not-a-real-password"));
        assert!(!auth::verify_password(hash, "a-different-password"));
        assert!(std::ptr::eq(hash, dummy_password_hash()), "made once");
    }
}
