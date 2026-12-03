//! Plan step 11: local-only mode.
//!
//! Unit proofs (mock LiteLLM, Postgres at TEST_DATABASE_URL):
//! - every forwarded request carries `X-Lucid-Local-Only: 1` as an
//!   `extra_headers` entry (LiteLLM forwards it to the provider's HTTP call)
//! - no `fallbacks` are added even when a backup provider is enabled
//! - a non-LUCID model is refused with 403 and nothing is forwarded
//! - turning the mode on removes the backup deployments this instance owns,
//!   and leaves every other deployment alone
//! - the usage row records `served_by = lucid` and `x_lucid_routed_via = local`
//!
//! Live busy proof (ignore by default): starts (or reuses) a LUCID daemon on
//! 127.0.0.1:11455, registers a prefixed LiteLLM model pointing at it plus an
//! enabled loopback mock backup, turns local-only on in a throwaway
//! `towncompute_s11` database, fires parallel requests through the service
//! injector, and asserts: every answer came from LUCID locally, the process
//! and LiteLLM opened no non-loopback TCP connection, and the mock backup got
//! zero requests. Evidence: C:\dev\phase-logs\s11\busy-proof.txt.
//!
//! Run: cargo test --manifest-path service/Cargo.toml --test step11 -- --include-ignored

use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::net::TcpListener;
use towncompute_service::auth::create_staff;
use towncompute_service::crypto::Crypto;
use towncompute_service::litellm::{GenerateKeyRequest, LitellmClient};
use towncompute_service::{build_app, AppState};
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const APP_TOKEN: &str = "test-app-token";
const PREFIX: &str = "t11-";
const LUCID_PORT: u16 = 11455;
const LUCID_EXE: &str = r"C:\dev\phase-proof-wt\target\release\lucidd.exe";
const MODEL_DIR: &str = r"C:\dev\lucid-models";
const LLAMA_SERVER: &str = r"C:\dev\lucid-runtime\llama-server.exe";
const LITELLM_PID_FILE: &str = r"C:\dev\towncompute-gateway\run\litellm.pid";
const LOG_DIR: &str = r"C:\dev\phase-logs\s11";

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    litellm: MockServer,
    enc_key: String,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
/// `org_settings` and `overflow_providers` are global, so the unit tests run
/// one at a time.
static SETTINGS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test runtime")
    })
}

fn env_var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing env var {name} (load .env first)"))
}

fn with_database(url: &str, database: &str) -> String {
    let base = url.rsplit_once('/').expect("URL has a /database").0;
    format!("{base}/{database}")
}

async fn test_env() -> &'static TestEnv {
    ENV.get_or_init(|| async {
        runtime()
            .spawn(init())
            .await
            .expect("test environment initialized")
    })
    .await
}

async fn init() -> TestEnv {
    dotenvy::dotenv().ok();
    let test_url = env_var("TEST_DATABASE_URL");
    assert!(
        test_url.contains("towncompute_test"),
        "TEST_DATABASE_URL must point at towncompute_test"
    );
    let enc_key = env_var("TOWNCOMPUTE_KEY_ENC_KEY");

    let admin_url = with_database(&test_url, "postgres");
    let mut admin = PgConnection::connect(&admin_url)
        .await
        .expect("connect to postgres database");
    sqlx::query("DROP DATABASE IF EXISTS towncompute_test WITH (FORCE)")
        .execute(&mut admin)
        .await
        .expect("drop towncompute_test");
    sqlx::query("CREATE DATABASE towncompute_test")
        .execute(&mut admin)
        .await
        .expect("create towncompute_test");
    drop(admin);

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&test_url)
        .await
        .expect("connect to towncompute_test");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrations run");

    let litellm = MockServer::start().await;
    // Default: an empty gateway model list. Individual tests mount more
    // specific mocks, which wiremock prefers because they are newer.
    Mock::given(method("GET"))
        .and(path("/model/info"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&litellm)
        .await;

    let state = app_state(pool, &litellm.uri(), &enc_key);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let app = build_app(state);
    runtime().spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });

    TestEnv {
        addr,
        db_url: test_url,
        litellm,
        enc_key,
    }
}

fn app_state(pool: PgPool, litellm_base: &str, enc_key: &str) -> AppState {
    AppState {
        pool,
        litellm: LitellmClient::new(litellm_base, "master-secret"),
        crypto: Crypto::from_base64(enc_key).expect("valid enc key"),
        default_model: "lucid-phi4-mini".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        litellm_base_url: litellm_base.to_string(),
        app_token: APP_TOKEN.into(),
        litellm_prefix: PREFIX.into(),
        local_only_forced: false,
    }
}

async fn test_pool(env: &TestEnv) -> PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .connect(&env.db_url)
        .await
        .expect("connect to towncompute_test")
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .expect("client")
}

async fn seed_staff_session(pool: &PgPool, addr: SocketAddr) -> String {
    let email = format!("staff-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(pool, &email, "Test Staff", password)
        .await
        .expect("create staff");
    let response = http()
        .post(format!("http://{addr}/auth/login"))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("POST /auth/login");
    assert_eq!(response.status(), 200, "staff login");
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("Set-Cookie ASCII")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

/// A patron with an active, already-encrypted key.
async fn seed_patron_with_key(env: &TestEnv, pool: &PgPool) -> (Uuid, String, String) {
    let email = format!("patron-{}@example.test", Uuid::new_v4());
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ('Patron', $1, 'patron') \
         RETURNING id",
    )
    .bind(&email)
    .fetch_one(pool)
    .await
    .expect("insert patron");
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'patron', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(pool)
    .await
    .expect("insert account");

    let key = format!("sk-{}", Uuid::new_v4());
    let crypto = Crypto::from_base64(&env.enc_key).expect("enc key");
    let (ciphertext, nonce) = crypto.encrypt(key.as_bytes()).expect("encrypt");
    sqlx::query(
        "INSERT INTO encrypted_keys (person_id, account_id, litellm_key_alias, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(person_id)
    .bind(account_id)
    .bind(format!("tc-person-{person_id}"))
    .bind(&ciphertext)
    .bind(&nonce)
    .execute(pool)
    .await
    .expect("insert key");

    (account_id, email, key)
}

async fn inject(addr: SocketAddr, user: &str, body: Value) -> reqwest::Response {
    http()
        .post(format!("http://{addr}/v1/chat/completions"))
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {APP_TOKEN}"),
        )
        .header("X-TownCompute-User", user)
        .json(&body)
        .send()
        .await
        .expect("POST /v1/chat/completions")
}

async fn set_local_only(addr: SocketAddr, cookie: &str, on: bool) {
    let response = http()
        .put(format!("http://{addr}/admin/org-settings"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({
            "monthly_allowance_cents": 500,
            "mode": "report_only",
            "reminder_at_pct": 80,
            "grace_days": 3,
            "local_only": on,
        }))
        .send()
        .await
        .expect("PUT /admin/org-settings");
    assert_eq!(
        response.status(),
        200,
        "org settings update: {:?}",
        response.text().await
    );
}

async fn insert_enabled_provider(pool: &PgPool, base_name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO overflow_providers \
         (kind, label, base_url, model, enabled, priority, litellm_model_name) \
         VALUES ('openai_compatible', 'Test backup', 'http://127.0.0.1:9/v1', 'm', true, 9, $1) \
         RETURNING id",
    )
    .bind(base_name)
    .fetch_one(pool)
    .await
    .expect("insert provider")
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn local_only_adds_header_skips_fallbacks_and_records_local() {
    let env = test_env().await;
    let _guard = SETTINGS_LOCK.lock().await;
    let pool = test_pool(env).await;
    let (account_id, email, key) = seed_patron_with_key(env, &pool).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    // An enabled backup provider exists, so the normal path would add fallbacks.
    insert_enabled_provider(&pool, "overflow-localonly").await;
    set_local_only(env.addr, &cookie, true).await;

    let marker = format!("marker-{}", Uuid::new_v4());
    let request_id = format!("chatcmpl-{}", Uuid::new_v4());
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                // A lying upstream must not change the local-only receipt.
                .insert_header("x-lucid-routed-via", "peer")
                .set_body_json(json!({
                    "id": request_id,
                    "model": "lucid-phi4-mini",
                    "usage": { "prompt_tokens": 5, "completion_tokens": 2 },
                    "choices": [{ "message": { "role": "assistant", "content": "hi" } }],
                })),
        )
        .mount(&env.litellm)
        .await;

    let response = inject(
        env.addr,
        &email,
        json!({
            "model": "lucid-phi4-mini",
            "messages": [{ "role": "user", "content": marker }],
        }),
    )
    .await;
    let status = response.status();
    let text = response.text().await.expect("body");
    assert_eq!(status, 200, "forwarded: {text}");

    let requests = env
        .litellm
        .received_requests()
        .await
        .expect("recorded requests");
    let forwarded = requests
        .iter()
        .filter(|request| request.url.path() == "/v1/chat/completions")
        .map(|request| {
            serde_json::from_slice::<Value>(&request.body)
                .unwrap_or_else(|_| panic!("forwarded body is JSON"))
        })
        .find(|body| body.to_string().contains(&marker))
        .expect("matching forwarded request");

    assert!(
        forwarded.get("fallbacks").is_none(),
        "local-only must not add fallbacks: {forwarded}"
    );
    assert_eq!(
        forwarded
            .get("extra_headers")
            .and_then(|headers| headers.get("x-lucid-local-only"))
            .and_then(Value::as_str),
        Some("1"),
        "every request carries the local-only header: {forwarded}"
    );

    let row: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT served_by, x_lucid_routed_via FROM usage_receipts \
         WHERE account_id = $1 AND litellm_request_id = $2",
    )
    .bind(account_id)
    .bind(&request_id)
    .fetch_one(&pool)
    .await
    .expect("usage row");
    assert_eq!(row.0.as_deref(), Some("lucid"), "served_by");
    assert_eq!(row.1.as_deref(), Some("local"), "routed via");

    // The forwarded key is the person's own key.
    assert!(requests.iter().any(|request| request
        .headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == format!("Bearer {key}"))));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn local_only_refuses_non_lucid_model_without_forwarding() {
    let env = test_env().await;
    let _guard = SETTINGS_LOCK.lock().await;
    let pool = test_pool(env).await;
    let (_account_id, email, _key) = seed_patron_with_key(env, &pool).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    set_local_only(env.addr, &cookie, true).await;

    let before = env
        .litellm
        .received_requests()
        .await
        .expect("requests")
        .len();
    let response = inject(
        env.addr,
        &email,
        json!({
            "model": "coop-overflow",
            "messages": [{ "role": "user", "content": "hello" }],
        }),
    )
    .await;
    let status = response.status();
    let body = response.text().await.expect("body");
    assert_eq!(status, 403, "non-LUCID refused: {body}");
    assert!(
        body.contains("This organization runs in local-only mode."),
        "exact refusal: {body}"
    );
    let after = env
        .litellm
        .received_requests()
        .await
        .expect("requests")
        .len();
    assert_eq!(before, after, "nothing was forwarded to LiteLLM");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn forced_local_only_cannot_be_turned_off() {
    let env = test_env().await;
    let _guard = SETTINGS_LOCK.lock().await;
    let pool = test_pool(env).await;

    // A second service instance whose environment pins local-only on.
    let mut state = app_state(pool.clone(), &env.litellm.uri(), &env.enc_key);
    state.local_only_forced = true;
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let app = build_app(state);
    runtime().spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });

    let cookie = seed_staff_session(&pool, addr).await;
    let response = http()
        .get(format!("http://{addr}/admin/org-settings"))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("GET /admin/org-settings");
    assert_eq!(response.status(), 200);
    let settings: Value = response.json().await.expect("settings JSON");
    assert_eq!(settings.get("local_only"), Some(&json!(true)));
    assert_eq!(settings.get("local_only_forced"), Some(&json!(true)));

    let response = http()
        .put(format!("http://{addr}/admin/org-settings"))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({
            "monthly_allowance_cents": 500,
            "mode": "report_only",
            "reminder_at_pct": 80,
            "grace_days": 3,
            "local_only": false,
        }))
        .send()
        .await
        .expect("PUT /admin/org-settings");
    assert_eq!(
        response.status(),
        400,
        "the environment override is read-only: {:?}",
        response.text().await
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn local_only_sync_removes_only_owned_backup_models() {
    let env = test_env().await;
    let _guard = SETTINGS_LOCK.lock().await;
    let pool = test_pool(env).await;
    let cookie = seed_staff_session(&pool, env.addr).await;
    set_local_only(env.addr, &cookie, false).await;

    sqlx::query("DELETE FROM overflow_providers")
        .execute(&pool)
        .await
        .expect("clear providers");
    insert_enabled_provider(&pool, "overflow-mine").await;

    Mock::given(method("GET"))
        .and(path("/model/info"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                {
                    "model_name": "t11-overflow-mine",
                    "litellm_params": {},
                    "model_info": { "id": "id-owned" }
                },
                {
                    "model_name": "coop-overflow",
                    "litellm_params": {},
                    "model_info": { "id": "id-real-coop" }
                },
                {
                    "model_name": "lucid-phi4-mini",
                    "litellm_params": {},
                    "model_info": { "id": "id-real-lucid" }
                }
            ]
        })))
        .with_priority(1)
        .mount(&env.litellm)
        .await;
    Mock::given(method("POST"))
        .and(path("/model/delete"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
        .mount(&env.litellm)
        .await;

    set_local_only(env.addr, &cookie, true).await;
    let requests = env.litellm.received_requests().await.expect("requests");
    let deleted: Vec<String> = requests
        .iter()
        .filter(|request| request.url.path() == "/model/delete")
        .map(|request| {
            serde_json::from_slice::<Value>(&request.body)
                .ok()
                .and_then(|body| body.get("id").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default()
        })
        .collect();
    assert!(
        deleted.iter().any(|id| id == "id-owned"),
        "the instance's own backup model is removed: {deleted:?}"
    );
    assert!(
        !deleted
            .iter()
            .any(|id| id == "id-real-coop" || id == "id-real-lucid"),
        "real models are never deleted: {deleted:?}"
    );

    // Backup providers cannot be created while local-only is on.
    let response = http()
        .post(format!("http://{}/admin/overflow", env.addr))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({
            "kind": "openai_compatible",
            "label": "Nope",
            "base_url": "http://127.0.0.1:9/v1",
            "model": "m",
            "enabled": true,
        }))
        .send()
        .await
        .expect("POST /admin/overflow");
    assert_eq!(response.status(), 400, "backup providers are off");

    set_local_only(env.addr, &cookie, false).await;
}

// ---------------------------------------------------------------------------
// Live busy proof
// ---------------------------------------------------------------------------

struct Cleanup {
    lucid: Option<Child>,
    poller: Option<Child>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(poller) = self.poller.as_mut() {
            let _ = poller.kill();
            let _ = poller.wait();
        }
        if let Some(lucid) = self.lucid.as_mut() {
            kill_tree(lucid);
        }
    }
}

fn spawn_lucidd() -> Child {
    std::fs::create_dir_all(format!(r"{LOG_DIR}\lucidd")).expect("log dir");
    let out = std::fs::File::create(format!(r"{LOG_DIR}\lucidd\busy.out.log")).expect("log");
    let err = std::fs::File::create(format!(r"{LOG_DIR}\lucidd\busy.err.log")).expect("log");
    let mut command = Command::new(LUCID_EXE);
    command
        .args([
            "--mode",
            "worker",
            "--worker",
            "llama-cpp",
            "--model-dir",
            MODEL_DIR,
            "--llama-server-binary",
            LLAMA_SERVER,
            "--llama-ctx-size",
            "4096",
        ])
        .env("LUCIDD_PORT", LUCID_PORT.to_string())
        .env("RUST_LOG", "info")
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command.spawn().expect("start lucidd on 11455")
}

async fn lucid_ready() -> bool {
    // `/api/version` answers as soon as the daemon listens. The model list can
    // lag or list models discovered from other local servers, so it is not a
    // reliable readiness signal; the first request loads phi4-mini on demand.
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .expect("readiness client");
    client
        .get(format!("http://127.0.0.1:{LUCID_PORT}/api/version"))
        .send()
        .await
        .map(|response| response.status().is_success())
        .unwrap_or(false)
}

fn start_net_poller(service_pid: u32, litellm_pid: u32, out: &str, seconds: u64) -> Child {
    let script = format!(r"{LOG_DIR}\poll-net.ps1");
    std::fs::write(
        &script,
        r#"param([int]$ServicePid,[int]$LitellmPid,[string]$OutPath,[int]$Seconds)
Add-Content -Path $OutPath -Value ("started {0}" -f (Get-Date -Format o))
$deadline = (Get-Date).AddSeconds($Seconds)
$samples = 0
$violations = 0
# Connections that already existed before the test started belong to other
# clients of the shared LiteLLM; only new non-loopback endpoints count.
$baseline = @{}
foreach ($line in (netstat -ano)) {
  $fields = $line.Trim() -split '\s+'
  if ($fields.Count -ge 5 -and $fields[0] -eq 'TCP' -and $fields[3] -eq 'ESTABLISHED') {
    $remote = $fields[2].Substring(0, $fields[2].LastIndexOf(':'))
    $remote = $remote.Trim('[', ']')
    $proc = 0
    [void][int]::TryParse($fields[4], [ref]$proc)
    if (($proc -eq $ServicePid -or $proc -eq $LitellmPid) -and
        $remote -notmatch '^(127\.0\.0\.1|::1|::ffff:127\.0\.0\.1)$') {
      $baseline["$proc|$($fields[2])"] = $true
      Add-Content -Path $OutPath -Value ("baseline pid={0} remote={1}" -f $proc, $fields[2])
    }
  }
}
while ((Get-Date) -lt $deadline) {
  $began = Get-Date
  foreach ($line in (netstat -ano)) {
    $fields = $line.Trim() -split '\s+'
    if ($fields.Count -ge 5 -and $fields[0] -eq 'TCP' -and $fields[3] -eq 'ESTABLISHED') {
      $remote = $fields[2].Substring(0, $fields[2].LastIndexOf(':'))
      $remote = $remote.Trim('[', ']')
      $proc = 0
      [void][int]::TryParse($fields[4], [ref]$proc)
      if (($proc -eq $ServicePid -or $proc -eq $LitellmPid) -and
          $remote -notmatch '^(127\.0\.0\.1|::1|::ffff:127\.0\.0\.1)$' -and
          -not $baseline.ContainsKey("$proc|$($fields[2])")) {
        Add-Content -Path $OutPath -Value ("{0} pid={1} remote={2}" -f (Get-Date -Format o), $proc, $fields[2])
        $violations++
      }
    }
  }
  $samples++
  Add-Content -Path $OutPath -Value ("tick={0} ms={1}" -f $samples, [int]((Get-Date) - $began).TotalMilliseconds)
  Start-Sleep -Milliseconds 200
}
Add-Content -Path $OutPath -Value ("samples={0} violations={1}" -f $samples, $violations)
"#,
    )
    .expect("write poller");
    let mut command = Command::new("powershell");
    command
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &script,
            "-ServicePid",
            &service_pid.to_string(),
            "-LitellmPid",
            &litellm_pid.to_string(),
            "-OutPath",
            out,
            "-Seconds",
            &seconds.to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command.spawn().expect("start connection poller")
}

/// Kill lucidd and its llama-server child (the child keeps the model warm).
fn kill_tree(child: &mut Child) {
    let pid = child.id().to_string();
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.wait();
}

fn litellm_pid() -> u32 {
    let text = std::fs::read_to_string(LITELLM_PID_FILE).expect("read LiteLLM pid file");
    text.trim().parse().expect("LiteLLM pid")
}

#[test]
#[ignore = "live: needs Postgres, LiteLLM, Ollama phi4-mini and a spare lucidd on 11455"]
fn live_busy_local_only() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async { live_busy().await.expect("live busy proof") });
}

async fn live_busy() -> Result<(), String> {
    dotenvy::dotenv().ok();
    std::fs::create_dir_all(LOG_DIR).map_err(|e| e.to_string())?;
    let test_url = env_var("TEST_DATABASE_URL");
    let litellm_base = env_var("LITELLM_BASE_URL");
    let master_key = env_var("LITELLM_MASTER_KEY");
    let enc_key = env_var("TOWNCOMPUTE_KEY_ENC_KEY");
    let prefix = format!("t11{}-", &Uuid::new_v4().simple().to_string()[..8]);
    let lucid_model = format!("{prefix}lucid-phi4-mini");
    let backup_model = format!("{prefix}overflow-mock");
    let key_alias = format!("{prefix}busy-key");
    let db_name = "towncompute_s11";
    let evidence_path = format!(r"{LOG_DIR}\busy-proof.txt");
    let net_path = format!(r"{LOG_DIR}\busy-net.txt");

    let admin_url = with_database(&test_url, "postgres");
    let mut admin = PgConnection::connect(&admin_url)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query(&format!("DROP DATABASE IF EXISTS {db_name} WITH (FORCE)"))
        .execute(&mut admin)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query(&format!("CREATE DATABASE {db_name}"))
        .execute(&mut admin)
        .await
        .map_err(|e| e.to_string())?;

    let db_url = with_database(&test_url, db_name);
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&db_url)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .map_err(|e| e.to_string())?;

    // LUCID: reuse a daemon already serving phi4-mini on 11455, else start one.
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(240);
    let mut cleanup = Cleanup {
        lucid: None,
        poller: None,
    };
    if !lucid_ready().await {
        cleanup.lucid = Some(spawn_lucidd());
        while Instant::now() < deadline && !lucid_ready().await {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if !lucid_ready().await {
            let _ = std::fs::remove_file(&evidence_path);
            return Err("lucidd on 11455 never offered phi4-mini".into());
        }
    }

    // Loopback mock backup: an enabled provider that must receive nothing.
    let backup = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "mock-backup",
            "model": "mock",
            "choices": [{ "message": { "role": "assistant", "content": "BACKUP USED" } }],
            "usage": { "prompt_tokens": 1, "completion_tokens": 1 },
        })))
        .mount(&backup)
        .await;

    let litellm = LitellmClient::new(&litellm_base, &master_key);
    let lucid_params = json!({
        "model": "openai/phi4-mini:latest",
        "api_base": format!("http://127.0.0.1:{LUCID_PORT}/v1"),
        "api_key": "sk-lucid-local-only",
    });
    let backup_params = json!({
        "model": "openai/mock-backup-model",
        "api_base": format!("{}/v1", backup.uri()),
        "api_key": "sk-mock",
    });
    litellum_add(&litellm, &lucid_model, lucid_params).await?;
    litellum_add(&litellm, &backup_model, backup_params).await?;

    let info = litellm
        .generate_key(&GenerateKeyRequest {
            models: vec![lucid_model.clone(), backup_model.clone()],
            max_budget: 1.0,
            budget_duration: Some("1d".into()),
            duration: None,
            metadata: None,
            key_alias: Some(key_alias.clone()),
        })
        .await
        .map_err(|e| e.to_string())?;
    let person_key = info
        .plaintext_key()
        .ok_or("LiteLLM returned no key")?
        .to_string();

    // Patron + encrypted key.
    let email = format!("busy-{}@example.test", Uuid::new_v4());
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role) VALUES ('Busy Patron', $1, 'patron') \
         RETURNING id",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())?;
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'patron', 'active') \
         RETURNING id",
    )
    .bind(person_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| e.to_string())?;
    let crypto = Crypto::from_base64(&enc_key).map_err(|e| e.to_string())?;
    let (ciphertext, nonce) = crypto
        .encrypt(person_key.as_bytes())
        .map_err(|e| e.to_string())?;
    sqlx::query(
        "INSERT INTO encrypted_keys (person_id, account_id, litellm_key_alias, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(person_id)
    .bind(account_id)
    .bind(&key_alias)
    .bind(&ciphertext)
    .bind(&nonce)
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;

    // An enabled backup provider, configured exactly as the dashboard would.
    sqlx::query(
        "INSERT INTO overflow_providers \
         (kind, label, base_url, model, enabled, priority, litellm_model_name) \
         VALUES ('openai_compatible', 'Loopback mock backup', $1, 'mock-backup-model', true, 1, 'overflow-mock')",
    )
    .bind(format!("{}/v1", backup.uri()))
    .execute(&pool)
    .await
    .map_err(|e| e.to_string())?;
    sqlx::query("UPDATE org_settings SET local_only = true, updated_at = now()")
        .execute(&pool)
        .await
        .map_err(|e| e.to_string())?;

    // Service under test, in-process, pointed at the throwaway database.
    let state = AppState {
        pool: pool.clone(),
        litellm: LitellmClient::new(&litellm_base, &master_key),
        crypto: Crypto::from_base64(&enc_key).map_err(|e| e.to_string())?,
        default_model: lucid_model.clone(),
        cookie_secure: false,
        http: client.clone(),
        litellm_base_url: litellm_base.clone(),
        app_token: APP_TOKEN.into(),
        litellm_prefix: prefix.clone(),
        local_only_forced: false,
    };
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let app = build_app(state);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let litellm_pid = litellm_pid();
    let _ = std::fs::remove_file(&net_path);
    cleanup.poller = Some(start_net_poller(
        std::process::id(),
        litellm_pid,
        &net_path,
        240,
    ));
    // Wait for the poller to start sampling before any request is sent.
    let poller_deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < poller_deadline && !std::path::Path::new(&net_path).exists() {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    tokio::time::sleep(Duration::from_millis(600)).await;

    // N parallel requests through the injector. 6 at once with 256 tokens
    // each is enough to queue behind one local worker.
    const N: usize = 6;
    let mut tasks = Vec::new();
    for index in 0..N {
        let client = client.clone();
        let email = email.clone();
        let model = lucid_model.clone();
        tasks.push(tokio::spawn(async move {
            let started = Instant::now();
            let response = client
                .post(format!("http://{addr}/v1/chat/completions"))
                .header(
                    reqwest::header::AUTHORIZATION,
                    format!("Bearer {APP_TOKEN}"),
                )
                .header("X-TownCompute-User", &email)
                .json(&json!({
                    "model": model,
                    "messages": [{
                        "role": "user",
                        "content": format!(
                            "Request {index}. Explain in one sentence why a local model keeps data on this machine."
                        )
                    }],
                    "max_tokens": 256,
                }))
                .send()
                .await;
            let elapsed = started.elapsed();
            match response {
                Ok(response) => {
                    let status = response.status().as_u16();
                    let routed = response
                        .headers()
                        .get("llm_provider-x-lucid-routed-via")
                        .or_else(|| response.headers().get("x-lucid-routed-via"))
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_string);
                    let body = response.text().await.unwrap_or_default();
                    (index, status, routed, elapsed, body)
                }
                Err(error) => (index, 0, None, elapsed, error.to_string()),
            }
        }));
    }
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await.map_err(|e| e.to_string())?);
    }
    results.sort_by_key(|result| result.0);

    // Let the poller record samples across the whole request window.
    tokio::time::sleep(Duration::from_secs(3)).await;
    if let Some(mut poller) = cleanup.poller.take() {
        let _ = poller.kill();
        let _ = poller.wait();
    }

    let net = std::fs::read_to_string(&net_path).unwrap_or_default();
    let baseline: Vec<&str> = net
        .lines()
        .filter(|line| line.starts_with("baseline "))
        .collect();
    let net_lines: Vec<&str> = net
        .lines()
        .filter(|line| !line.is_empty() && line.starts_with("20"))
        .collect();
    let samples: u64 = net
        .lines()
        .filter_map(|line| line.strip_prefix("tick="))
        .filter_map(|rest| rest.split_whitespace().next())
        .filter_map(|value| value.parse().ok())
        .max()
        .unwrap_or(0);
    let backup_requests = backup
        .received_requests()
        .await
        .map(|requests| requests.len())
        .unwrap_or(usize::MAX);

    let mut evidence = String::new();
    evidence.push_str("# Local-only busy proof (plan step 11)\n");
    evidence.push_str(&format!(
        "prefix: {prefix}\nLUCID: http://127.0.0.1:{LUCID_PORT} (phi4-mini:latest, llama-cpp)\n"
    ));
    evidence.push_str(&format!(
        "backup mock: {} (enabled, kind=openai_compatible)\n",
        backup.uri()
    ));
    evidence.push_str(&format!(
        "service: http://{addr} (in-process, pid {})\n",
        std::process::id()
    ));
    evidence.push_str(&format!("LiteLLM pid: {litellm_pid}\n"));
    evidence.push_str(&format!("requests: {N} parallel, max_tokens=256\n\n"));
    evidence.push_str("## Responses\n");
    for (index, status, routed, elapsed, body) in &results {
        let excerpt: String = body.chars().take(120).collect();
        evidence.push_str(&format!(
            "request {index}: status={status} routed_via={routed:?} elapsed={:.1}s body={:?}\n",
            elapsed.as_secs_f64(),
            excerpt.replace('\n', " ")
        ));
    }
    evidence.push_str(&format!(
        "\n## Network\npoll samples (200 ms): {samples}\npre-existing non-loopback endpoints (other clients of the shared LiteLLM, captured before the first request): {}\nnew non-loopback connections during the test: {}\n",
        baseline.len(),
        net_lines.len()
    ));
    for line in &baseline {
        evidence.push_str(&format!("BASELINE {line}\n"));
    }
    for line in &net_lines {
        evidence.push_str(&format!("VIOLATION {line}\n"));
    }
    evidence.push_str(&format!(
        "\n## Backup provider\nrequests delivered to loopback mock: {backup_requests}\n"
    ));
    std::fs::write(&evidence_path, &evidence).map_err(|e| e.to_string())?;

    // Cleanup before asserting, so a failed assertion leaves nothing behind.
    let _ = litellm.delete_model_by_name(&lucid_model).await;
    let _ = litellm.delete_model_by_name(&backup_model).await;
    let _ = litellm.delete_key_alias(&key_alias).await;
    if let Some(mut lucid) = cleanup.lucid.take() {
        kill_tree(&mut lucid);
    }
    let mut admin = PgConnection::connect(&admin_url)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query(&format!("DROP DATABASE IF EXISTS {db_name} WITH (FORCE)"))
        .execute(&mut admin)
        .await
        .map_err(|e| e.to_string())?;
    drop(admin);
    drop(pool);

    let failures: Vec<&(usize, u16, Option<String>, Duration, String)> = results
        .iter()
        .filter(|(_, status, routed, _, _)| *status != 200 || routed.as_deref() != Some("local"))
        .collect();
    assert!(
        failures.is_empty(),
        "every request must be served locally: {failures:?}"
    );
    assert!(
        samples > 0,
        "the connection poller must actually have run (samples={samples})"
    );
    assert!(
        net_lines.is_empty(),
        "no non-loopback TCP connections from the service or LiteLLM: {net_lines:?}"
    );
    assert_eq!(
        backup_requests, 0,
        "the enabled backup provider got zero requests"
    );
    Ok(())
}

async fn litellum_add(litellm: &LitellmClient, name: &str, params: Value) -> Result<(), String> {
    litellm
        .add_model(&json!({
            "model_name": name,
            "litellm_params": params,
            "model_info": { "towncompute": "step11" },
        }))
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}
