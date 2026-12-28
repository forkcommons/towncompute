//! A brand-new hub can download its first AI model from `deploy/models.lock`.
//!
//! A local HTTP server stands in for Hugging Face, and a stub LUCID checks the
//! token and records the import (`/api/pull`) and peer-pull (`/api/lucid/pull`)
//! calls. The service writes into a temporary model folder.

mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use common::{fresh_database, serve, state};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use towncompute_service::lucid_admin::{parse_models_lock, LucidAdmin};
use uuid::Uuid;

const MODEL_BYTES: &[u8] = b"a tiny stand-in for a GGUF model file\n";

fn sha_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "towncompute-first-model-{tag}-{}-{}",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

// --- Fake model file server ------------------------------------------------

#[derive(Clone)]
struct FileServerState {
    status: u16,
    body: Vec<u8>,
    hits: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct FileServer {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
}

impl FileServer {
    fn url(&self) -> String {
        format!("http://{}/model.gguf", self.addr)
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

async fn file_dispatch(State(server): State<Arc<FileServerState>>) -> Response {
    server.hits.fetch_add(1, Ordering::SeqCst);
    Response::builder()
        .status(server.status)
        .header("content-type", "application/octet-stream")
        .body(axum::body::Body::from(server.body.clone()))
        .expect("response")
}

async fn file_server(status: u16, body: Vec<u8>) -> FileServer {
    let hits = Arc::new(AtomicUsize::new(0));
    let server = Arc::new(FileServerState {
        status,
        body,
        hits: hits.clone(),
    });
    let app = Router::new().fallback(file_dispatch).with_state(server);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind file server");
    let addr = listener.local_addr().expect("file server addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("file server");
    });
    FileServer { addr, hits }
}

// --- Stub LUCID ------------------------------------------------------------

#[derive(Clone, Debug)]
struct Recorded {
    method: String,
    path: String,
    authorization: Option<String>,
    body: Value,
}

struct StubState {
    requests: Arc<Mutex<Vec<Recorded>>>,
    /// Status and message for `/api/pull`.
    pull_status: u16,
    pull_error: String,
    /// Models LUCID has imported, answered by `/api/lucid/models`.
    imported: Arc<Mutex<Vec<String>>>,
    /// Whether `/api/lucid/models` lists the imported models as local.
    list_imports: bool,
}

#[derive(Clone)]
struct Stub {
    addr: SocketAddr,
    state: Arc<StubState>,
}

impl Stub {
    fn url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    fn posts_to(&self, path: &str) -> Vec<Recorded> {
        self.state
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|record| record.method == "POST" && record.path == path)
            .cloned()
            .collect()
    }
}

async fn stub_dispatch(
    State(stub): State<Arc<StubState>>,
    method: Method,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_string();
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    stub.requests.lock().unwrap().push(Recorded {
        method: method.to_string(),
        path: path.clone(),
        authorization,
        body: body.clone(),
    });

    if method == Method::POST && path == "/api/pull" {
        if stub.pull_status >= 300 {
            return (
                StatusCode::from_u16(stub.pull_status).unwrap(),
                axum::Json(json!({ "error": stub.pull_error })),
            )
                .into_response();
        }
        if let Some(name) = body.get("name").and_then(Value::as_str) {
            let mut imported = stub.imported.lock().unwrap();
            if !imported.iter().any(|existing| existing == name) {
                imported.push(name.to_string());
            }
        }
        return axum::Json(json!({ "status": "success" })).into_response();
    }
    if method == Method::POST && path == "/api/lucid/pull" {
        return axum::Json(json!({ "status": "installed", "model_id": "peer-model" }))
            .into_response();
    }
    if path == "/api/lucid/models" {
        let rows = if stub.list_imports {
            stub.imported
                .lock()
                .unwrap()
                .iter()
                .map(|name| json!({ "name": name, "id": name, "available_locally": true }))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        return axum::Json(json!({ "models": rows, "model_dirs": [] })).into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn stub_lucid_listing(
    _token: &str,
    pull_status: u16,
    pull_error: &str,
    list_imports: bool,
) -> Stub {
    let state = Arc::new(StubState {
        requests: Arc::new(Mutex::new(Vec::new())),
        pull_status,
        pull_error: pull_error.to_string(),
        imported: Arc::new(Mutex::new(Vec::new())),
        list_imports,
    });
    let app = Router::new()
        .fallback(stub_dispatch)
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind stub");
    let addr = listener.local_addr().expect("stub addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("stub serve");
    });
    Stub { addr, state }
}

// --- Service environment ---------------------------------------------------

struct TestEnv {
    addr: SocketAddr,
    stub: Stub,
    server: FileServer,
    model_dir: PathBuf,
    hits_before: usize,
}

struct Setup {
    env: TestEnv,
    pool: PgPool,
    cookie: String,
}

async fn setup(
    tag: &str,
    sha256: &str,
    size_bytes: u64,
    file_status: u16,
    file_body: Vec<u8>,
    pull_status: u16,
    pull_error: &str,
) -> Setup {
    setup_with_listing(
        tag,
        sha256,
        size_bytes,
        file_status,
        file_body,
        pull_status,
        pull_error,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn setup_with_listing(
    tag: &str,
    sha256: &str,
    size_bytes: u64,
    file_status: u16,
    file_body: Vec<u8>,
    pull_status: u16,
    pull_error: &str,
    list_imports: bool,
) -> Setup {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _db_url) = fresh_database(&test_url).await;

    let token = format!("test-control-{}", Uuid::new_v4());
    let token_file = std::env::temp_dir().join(format!(
        "towncompute-first-model-token-{}-{}.txt",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    std::fs::write(&token_file, &token).expect("write token");

    let stub = stub_lucid_listing(&token, pull_status, pull_error, list_imports).await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(stub.url())
        .execute(&pool)
        .await
        .expect("point lucid at the stub");
    let server = file_server(file_status, file_body).await;
    let model_dir = temp_dir(&format!("{tag}-models"));
    let lock_file = temp_dir(&format!("{tag}-lock")).join("models.lock");

    std::fs::write(
        &lock_file,
        format!(
            "default = \"tiny-model\"

[[models]]
name = \"tiny-model\"
             label = \"Tiny Model\"
speed_quality = \"Test only.\"
             size_bytes = {size_bytes}
sha256 = \"{sha256}\"
             url = \"{}\"
license = \"MIT\"
",
            server.url()
        ),
    )
    .expect("write lock file");

    let mut app_state = state(&pool, &stub.url());
    app_state.lucid_admin = LucidAdmin::with_token_file(&token_file)
        .with_model_dir(&model_dir)
        .with_lock_file(&lock_file);
    assert!(
        app_state.lucid_admin.catalog().get("tiny-model").is_some(),
        "the lock file was read"
    );

    let env = TestEnv {
        addr: serve(app_state).await,
        stub,
        server,
        model_dir,
        hits_before: 0,
    };

    let email = format!("admin-{}@example.test", Uuid::new_v4());
    let password = "correct horse battery staple";
    create_staff(&pool, &email, "Test Admin", password)
        .await
        .expect("create admin");
    let cookie = login(&env, &email, password).await;

    Setup { env, pool, cookie }
}

async fn login(env: &TestEnv, email: &str, password: &str) -> String {
    let response = reqwest::Client::new()
        .post(format!("http://{}/auth/login", env.addr))
        .json(&json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login");
    assert_eq!(response.status(), 200, "login");
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .expect("Set-Cookie")
        .to_str()
        .expect("ASCII cookie")
        .split(';')
        .next()
        .expect("cookie pair")
        .to_string()
}

async fn download(env: &TestEnv, cookie: &str, model: &str) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .post(format!("http://{}/admin/models/download", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({ "model": model }))
        .send()
        .await
        .expect("download");
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, body)
}

async fn wait_progress(env: &TestEnv, cookie: &str) -> Value {
    let client = reqwest::Client::new();
    for _ in 0..200 {
        let body = client
            .get(format!(
                "http://{}/admin/models/download-progress",
                env.addr
            ))
            .header(reqwest::header::COOKIE, cookie)
            .send()
            .await
            .expect("progress")
            .json::<Value>()
            .await
            .unwrap_or(Value::Null);
        if body["state"] != "downloading" {
            return body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("download never finished");
}

async fn get_models(env: &TestEnv, cookie: &str) -> Value {
    reqwest::Client::new()
        .get(format!("http://{}/admin/models", env.addr))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("models")
        .json::<Value>()
        .await
        .expect("models json")
}

// --- Tests -----------------------------------------------------------------

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_new_hub_downloads_verifies_and_imports_its_first_model() {
    let sha = sha_hex(MODEL_BYTES);
    let setup = setup(
        "ok",
        &sha,
        MODEL_BYTES.len() as u64,
        200,
        MODEL_BYTES.to_vec(),
        200,
        "",
    )
    .await;
    let env = &setup.env;

    let (status, body) = download(env, &setup.cookie, "tiny-model").await;
    assert_eq!(status, 200, "download accepted: {body}");
    let progress = wait_progress(env, &setup.cookie).await;
    assert_eq!(progress["state"], "done", "progress: {progress}");
    assert_eq!(
        progress["bytes_done"].as_u64(),
        Some(MODEL_BYTES.len() as u64)
    );
    assert_eq!(
        progress["bytes_total"].as_u64(),
        Some(MODEL_BYTES.len() as u64)
    );

    let saved = env.model_dir.join("tiny-model.gguf");
    assert_eq!(
        std::fs::read(&saved).expect("the downloaded file stays"),
        MODEL_BYTES,
        "LUCID reads this folder at each start; without the file the model is gone after a restart"
    );
    assert!(!env.model_dir.join("tiny-model.gguf.part").exists());

    let imports = env.stub.posts_to("/api/pull");
    assert_eq!(imports.len(), 1, "one local import");
    assert_eq!(
        imports[0].body,
        json!({ "name": "tiny-model", "stream": false }),
        "documented local import body"
    );
    assert!(imports[0]
        .authorization
        .as_deref()
        .unwrap_or_default()
        .starts_with("Bearer "));

    // The list offers the starter even when LUCID knows no models at all.
    let models = get_models(env, &setup.cookie).await;
    let starters = models["starter_models"].as_array().expect("starters");
    assert_eq!(starters.len(), 1);
    assert_eq!(starters[0]["name"], "tiny-model");
    assert_eq!(starters[0]["recommended"], true);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_model_lucid_already_has_is_not_downloaded_or_imported_again() {
    let sha = sha_hex(MODEL_BYTES);
    let setup = setup(
        "present",
        &sha,
        MODEL_BYTES.len() as u64,
        200,
        MODEL_BYTES.to_vec(),
        200,
        "",
    )
    .await;
    let env = &setup.env;

    let (status, _) = download(env, &setup.cookie, "tiny-model").await;
    assert_eq!(status, 200);
    assert_eq!(wait_progress(env, &setup.cookie).await["state"], "done");
    let hits_after_first = env.server.hits();
    assert_eq!(hits_after_first - env.hits_before, 1, "downloaded once");

    let (status, _) = download(env, &setup.cookie, "tiny-model").await;
    assert_eq!(status, 200);
    assert_eq!(wait_progress(env, &setup.cookie).await["state"], "done");
    assert_eq!(env.server.hits(), hits_after_first, "no second download");
    assert_eq!(
        env.stub.posts_to("/api/pull").len(),
        1,
        "LUCID already has the model, so nothing is imported again"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_checksum_mismatch_is_discarded_and_named() {
    let wrong = "0".repeat(64);
    let setup = setup(
        "sha",
        &wrong,
        MODEL_BYTES.len() as u64,
        200,
        MODEL_BYTES.to_vec(),
        200,
        "",
    )
    .await;
    let env = &setup.env;

    let (status, _) = download(env, &setup.cookie, "tiny-model").await;
    assert_eq!(status, 200);
    let progress = wait_progress(env, &setup.cookie).await;
    assert_eq!(progress["state"], "failed");
    let message = progress["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("checksum"),
        "names the checksum problem: {message}"
    );
    assert!(!message.contains("not answering"), "not a service error");
    assert!(!env.model_dir.join("tiny-model.gguf").exists());
    assert!(!env.model_dir.join("tiny-model.gguf.part").exists());
    assert!(env.stub.posts_to("/api/pull").is_empty());
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_404_from_the_file_server_is_named() {
    let sha = sha_hex(MODEL_BYTES);
    let setup = setup(
        "http",
        &sha,
        MODEL_BYTES.len() as u64,
        404,
        b"not found".to_vec(),
        200,
        "",
    )
    .await;
    let env = &setup.env;

    let (status, _) = download(env, &setup.cookie, "tiny-model").await;
    assert_eq!(status, 200);
    let progress = wait_progress(env, &setup.cookie).await;
    assert_eq!(progress["state"], "failed");
    let message = progress["message"].as_str().unwrap_or_default();
    assert!(message.contains("404"), "names the HTTP status: {message}");
    assert!(!message.contains("not answering"));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_lucid_import_refusal_keeps_lucids_own_message() {
    let sha = sha_hex(MODEL_BYTES);
    let setup = setup(
        "refused",
        &sha,
        MODEL_BYTES.len() as u64,
        200,
        MODEL_BYTES.to_vec(),
        400,
        "the model file is not a GGUF file",
    )
    .await;
    let env = &setup.env;

    let (status, _) = download(env, &setup.cookie, "tiny-model").await;
    assert_eq!(status, 200);
    let progress = wait_progress(env, &setup.cookie).await;
    assert_eq!(progress["state"], "failed");
    assert_eq!(
        progress["message"].as_str(),
        Some("the model file is not a GGUF file"),
        "LUCID's reason reaches the page"
    );
    // The import did not finish, so our downloaded file stays where it is.
    assert!(
        env.model_dir.join("tiny-model.gguf").exists(),
        "a failed import keeps the downloaded file"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_model_lucid_does_not_list_keeps_the_downloaded_file() {
    let sha = sha_hex(MODEL_BYTES);
    let setup = setup_with_listing(
        "unlisted",
        &sha,
        MODEL_BYTES.len() as u64,
        200,
        MODEL_BYTES.to_vec(),
        200,
        "",
        false,
    )
    .await;
    let env = &setup.env;

    let (status, _) = download(env, &setup.cookie, "tiny-model").await;
    assert_eq!(status, 200);
    let progress = wait_progress(env, &setup.cookie).await;
    assert_eq!(progress["state"], "done");
    assert!(
        env.model_dir.join("tiny-model.gguf").exists(),
        "LUCID did not report the model as available locally, so the file is kept"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_unreachable_lucid_says_it_is_not_answering() {
    let sha = sha_hex(MODEL_BYTES);
    let setup = setup(
        "down",
        &sha,
        MODEL_BYTES.len() as u64,
        200,
        MODEL_BYTES.to_vec(),
        200,
        "",
    )
    .await;
    let env = &setup.env;

    // The file is already there, so only the import is attempted.
    std::fs::write(env.model_dir.join("tiny-model.gguf"), MODEL_BYTES).expect("model file");
    // Point the service at a closed port.
    sqlx::query("UPDATE org_settings SET lucid_base_url = 'http://127.0.0.1:1/v1' WHERE id")
        .execute(&setup.pool)
        .await
        .expect("point lucid away");

    let (status, _) = download(env, &setup.cookie, "tiny-model").await;
    assert_eq!(status, 200);
    let progress = wait_progress(env, &setup.cookie).await;
    assert_eq!(progress["state"], "failed");
    assert_eq!(
        progress["message"].as_str(),
        Some("The AI service on this computer is not answering.")
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_model_from_peers_uses_the_control_pull() {
    let setup = setup("peer", &"0".repeat(64), 1, 200, Vec::new(), 200, "").await;
    let env = &setup.env;

    let (status, body) = download(env, &setup.cookie, "peer-model").await;
    assert_eq!(status, 200, "accepted: {body}");
    let progress = wait_progress(env, &setup.cookie).await;
    assert_eq!(progress["state"], "done");

    let pulls = env.stub.posts_to("/api/lucid/pull");
    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0].body, json!({ "model": "peer-model" }));
    assert!(env.stub.posts_to("/api/pull").is_empty(), "no local import");
}

#[test]
fn the_shipped_models_lock_parses_to_a_default_model() {
    let text = include_str!("../../deploy/models.lock");
    let catalog = parse_models_lock(text).expect("models.lock parses");
    assert!(!catalog.models.is_empty(), "at least one starter model");
    let default = catalog.default.as_deref().expect("a default model");
    let model = catalog.get(default).expect("default is in the list");
    assert!(model.url.starts_with("https://huggingface.co/"));
    assert_eq!(model.sha256.len(), 64);
    assert!(model.size_bytes > 0);
    assert!(!model.label.is_empty());
    assert!(!model.speed_quality.is_empty());
    assert!(["Apache-2.0", "MIT"].contains(&model.license.as_str()));
}
