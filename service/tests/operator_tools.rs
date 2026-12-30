//! Plan step 5: installer hardware check, updates from the dashboard and the
//! support bundle.
//!
//! Requires Postgres at TEST_DATABASE_URL (see .env). Each test creates its own
//! throwaway database and its own data folder under the system temp directory.

mod common;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use reqwest::Client;
use serde_json::{json, Value};
#[cfg(any(not(windows), feature = "test-installers"))]
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use towncompute_service::TlsChoice;

const PASSWORD: &str = "correct horse battery staple";

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct Env {
    addr: SocketAddr,
    pool: PgPool,
    data_dir: PathBuf,
    cookie: String,
}

async fn env() -> Env {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _db_url) = common::fresh_database(&test_url).await;
    let mut state = common::state(&pool, "http://127.0.0.1:1/v1");
    let root = std::env::temp_dir().join(format!(
        "towncompute-ops-test-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&root);
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    state.data_dir = data_dir.clone();
    state.database_url = None;
    state.tls = TlsChoice::None;
    let addr = common::serve(state).await;
    let email = "boss@example.test";
    create_staff(&pool, email, "Boss", PASSWORD)
        .await
        .expect("create staff");
    let cookie = login_cookie(addr, email).await;
    Env {
        addr,
        pool,
        data_dir,
        cookie,
    }
}

async fn login_cookie(addr: SocketAddr, email: &str) -> String {
    let response = Client::new()
        .post(format!("http://{addr}/auth/login"))
        .json(&json!({ "email": email, "password": PASSWORD }))
        .send()
        .await
        .expect("POST /auth/login");
    assert_eq!(response.status(), StatusCode::OK, "sign-in should succeed");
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

async fn post(env: &Env, path: &str) -> (StatusCode, Value) {
    let response = Client::new()
        .post(format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, &env.cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("POST");
    let status = response.status();
    let value = response.json().await.unwrap_or(Value::Null);
    (status, value)
}

async fn get_json(env: &Env, path: &str) -> (StatusCode, Value) {
    let response = Client::new()
        .get(format!("http://{}{path}", env.addr))
        .header(reqwest::header::COOKIE, &env.cookie)
        .send()
        .await
        .expect("GET");
    let status = response.status();
    let value = response.json().await.unwrap_or(Value::Null);
    (status, value)
}

#[cfg(any(not(windows), feature = "test-installers"))]
fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn installer_name() -> &'static str {
    if cfg!(windows) {
        "TownCompute-Setup.exe"
    } else if cfg!(target_os = "macos") {
        "TownCompute.pkg"
    } else {
        "towncompute.deb"
    }
}

#[derive(Clone)]
struct FakeRelease {
    base: String,
    latest: Option<Value>,
    files: Arc<HashMap<String, Vec<u8>>>,
}

/// A local release server. Every string in the release JSON has `BASE`
/// replaced with this server's address.
async fn release_server(latest: Option<Value>, files: Vec<(String, Vec<u8>)>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind release server");
    let addr = listener.local_addr().expect("addr");
    let state = FakeRelease {
        base: format!("http://{addr}"),
        latest,
        files: Arc::new(files.into_iter().collect()),
    };
    let app = Router::new()
        .route("/releases/latest", axum::routing::get(latest_release))
        .route("/files/{name}", axum::routing::get(download))
        .with_state(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve release");
    });
    addr
}

async fn latest_release(State(state): State<FakeRelease>) -> Response {
    match state.latest {
        Some(value) => Json(replace_base(&value, &state.base)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn download(State(state): State<FakeRelease>, Path(name): Path<String>) -> Response {
    match state.files.get(&name) {
        Some(bytes) => (
            StatusCode::OK,
            [(reqwest::header::CONTENT_TYPE, "application/octet-stream")],
            bytes.clone(),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn replace_base(value: &Value, base: &str) -> Value {
    match value {
        Value::String(text) => Value::String(text.replace("BASE", base)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| replace_base(item, base)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), replace_base(item, base)))
                .collect(),
        ),
        other => other.clone(),
    }
}

async fn set_source(env: &Env, url: &str) {
    sqlx::query("UPDATE org_settings SET updates_source_url = $1")
        .bind(url)
        .execute(&env.pool)
        .await
        .expect("save source url");
}

fn release_json(tag: &str) -> Value {
    json!({
        "tag_name": tag,
        "name": format!("TownCompute {tag}"),
        "html_url": "BASE/notes",
        "body": "Notes",
        "assets": []
    })
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn update_check_says_up_to_date_for_an_older_release() {
    common::runtime().block_on(async {
        let env = env().await;
        let addr = release_server(Some(release_json("v0.0.1")), Vec::new()).await;
        set_source(&env, &format!("http://{addr}/releases/latest")).await;

        let (status, body) = post(&env, "/admin/updates/check").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["state"], "up_to_date", "{body}");
        assert_eq!(body["latest"], "0.0.1");

        // The saved status remembers the check for the sidebar notice.
        let (_, saved) = get_json(&env, "/admin/updates").await;
        assert_eq!(saved["state"], "up_to_date");
        assert!(saved["last_checked_at"].is_string());
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn update_check_reports_a_newer_release() {
    common::runtime().block_on(async {
        let env = env().await;
        let addr = release_server(Some(release_json("v9.9.9")), Vec::new()).await;
        set_source(&env, &format!("http://{addr}/releases/latest")).await;

        let (status, body) = post(&env, "/admin/updates/check").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["state"], "available", "{body}");
        assert_eq!(body["latest"], "9.9.9");
        assert_eq!(body["notes_url"], format!("http://{addr}/notes"));
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn update_check_says_no_releases_when_the_server_has_none() {
    common::runtime().block_on(async {
        let env = env().await;
        let addr = release_server(None, Vec::new()).await;
        set_source(&env, &format!("http://{addr}/releases/latest")).await;

        let (status, body) = post(&env, "/admin/updates/check").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["state"], "no_releases", "{body}");
        assert!(body["message"]
            .as_str()
            .unwrap_or_default()
            .contains("No releases"));
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn update_check_survives_a_network_error() {
    common::runtime().block_on(async {
        let env = env().await;
        // A port nothing listens on.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = closed.local_addr().expect("addr");
        drop(closed);
        set_source(&env, &format!("http://{addr}/releases/latest")).await;

        let (status, body) = post(&env, "/admin/updates/check").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["state"], "error", "{body}");
        assert!(body["message"].is_string());
        env.pool.close().await;
    });
}

fn release_with_installer(installer: &[u8], sums: &str) -> Value {
    json!({
        "tag_name": "v9.9.9",
        "name": "TownCompute 9.9.9",
        "html_url": "BASE/notes",
        "assets": [
            {
                "name": installer_name(),
                "browser_download_url": format!("BASE/files/{}", installer_name()),
                "size": installer.len()
            },
            {
                "name": "SHA256SUMS",
                "browser_download_url": "BASE/files/SHA256SUMS",
                "size": sums.len()
            }
        ]
    })
}

// The stand-in installer is unsigned: a Windows hub refuses it without the
// test feature.
#[cfg(any(not(windows), feature = "test-installers"))]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn download_checks_the_sha256_and_keeps_the_installer() {
    common::runtime().block_on(async {
        let env = env().await;
        let installer = b"pretend installer bytes".to_vec();
        let sums = format!("{}  {}\n", sha256_hex(&installer), installer_name());
        let release = release_with_installer(&installer, &sums);
        let files = vec![
            (installer_name().to_string(), installer.clone()),
            ("SHA256SUMS".to_string(), sums.into_bytes()),
        ];
        let addr = release_server(Some(release), files).await;
        set_source(&env, &format!("http://{addr}/releases/latest")).await;

        let (status, body) = post(&env, "/admin/updates/download").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["sha256"], sha256_hex(&installer));
        let saved = env.data_dir.join("updates").join(installer_name());
        assert!(saved.is_file(), "installer should be saved");
        assert_eq!(std::fs::read(&saved).expect("read"), installer);
        assert!(
            !env.data_dir
                .join("updates")
                .join(format!("{}.part", installer_name()))
                .exists(),
            "the partial file should be gone"
        );
        env.pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn download_refuses_a_bad_checksum() {
    common::runtime().block_on(async {
        let env = env().await;
        let installer = b"tampered installer".to_vec();
        let sums = format!("{}  {}\n", "0".repeat(64), installer_name());
        let release = release_with_installer(&installer, &sums);
        let files = vec![
            (installer_name().to_string(), installer),
            ("SHA256SUMS".to_string(), sums.into_bytes()),
        ];
        let addr = release_server(Some(release), files).await;
        set_source(&env, &format!("http://{addr}/releases/latest")).await;

        let (status, body) = post(&env, "/admin/updates/download").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("checksum"));
        let saved = env.data_dir.join("updates").join(installer_name());
        assert!(!saved.exists(), "a bad download must not be kept");
        env.pool.close().await;
    });
}

/// Minimal gzip reader for the stored blocks the service writes.
fn gunzip(packed: &[u8]) -> Vec<u8> {
    assert_eq!(&packed[..2], &[0x1f, 0x8b]);
    let mut offset = 10usize;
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
    out
}

fn tar_entries(tar: &[u8]) -> HashMap<String, Vec<u8>> {
    let mut entries = HashMap::new();
    let mut offset = 0usize;
    while offset + 512 <= tar.len() {
        let header = &tar[offset..offset + 512];
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let name_end = header[..100]
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(100);
        let name = String::from_utf8_lossy(&header[..name_end]).to_string();
        let size_text = String::from_utf8_lossy(&header[124..136]);
        let size = usize::from_str_radix(size_text.trim_matches('\0').trim(), 8).unwrap_or(0);
        offset += 512;
        entries.insert(name, tar[offset..offset + size].to_vec());
        offset += size;
        offset += (512 - (size % 512)) % 512;
    }
    entries
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn support_bundle_holds_the_listed_parts_and_no_secrets() {
    common::runtime().block_on(async {
        let env = env().await;
        std::fs::write(
            env.data_dir.join("hardware-check.json"),
            r#"{"total_memory_bytes": 8589934592, "advice": ["8 GB of memory or less: only small AI models will run well."]}"#,
        )
        .expect("write hardware check");
        let root = env.data_dir.parent().expect("root").to_path_buf();
        std::fs::create_dir_all(root.join("lucid")).expect("lucid dir");
        std::fs::write(
            root.join("lucid").join("SOURCE.txt"),
            "lucid build abc123\n",
        )
        .expect("write source");
        std::fs::create_dir_all(root.join("logs")).expect("logs dir");
        // A Mac hub reads its logs from TOWNCOMPUTE_LOG_DIR, under fixed names.
        let (service_log, lucid_log) = if cfg!(target_os = "macos") {
            std::env::set_var("TOWNCOMPUTE_LOG_DIR", root.join("logs"));
            ("service.log", "lucid.log")
        } else {
            ("service-20261205-120000.log", "lucid-20261205-120000.log")
        };
        std::fs::write(
            root.join("logs").join(service_log),
            "hello from the service, mail member@example.test\n",
        )
        .expect("write service log");
        std::fs::write(root.join("logs").join("supervisor.log"), "supervisor line\n")
            .expect("write supervisor log");
        std::fs::write(root.join("logs").join(lucid_log), "lucid line\n")
            .expect("write lucid log");
        // Automatic HTTPS keys: the bundle must never contain these.
        let acme_dir = env.data_dir.join("acme").join("production");
        std::fs::create_dir_all(&acme_dir).expect("acme dir");
        std::fs::write(
            acme_dir.join("account.json"),
            "ACCOUNT-KEY-CANARY-do-not-share",
        )
        .expect("write account key");
        std::fs::write(
            acme_dir.join("key.pem"),
            "-----BEGIN PRIVATE KEY-----\nKEY-CANARY-do-not-share\n-----END PRIVATE KEY-----\n",
        )
        .expect("write private key");
        std::fs::write(
            acme_dir.join("cert.pem"),
            "-----BEGIN CERTIFICATE-----\nCERT-CANARY\n-----END CERTIFICATE-----\n",
        )
        .expect("write certificate");

        sqlx::query(
            "UPDATE org_settings SET support_contact = 'help@example.test', \
                 smtp_password_ciphertext = decode('00ff', 'hex') WHERE id",
        )
        .execute(&env.pool)
        .await
        .expect("settings");
        // A chat that must never appear in the bundle.
        let person: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO people (display_name, email, role) \
             VALUES ('Member', 'member@example.test', 'member') RETURNING id",
        )
        .fetch_one(&env.pool)
        .await
        .expect("person");
        let chat: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO chats (person_id, title) VALUES ($1, 'Private') RETURNING id",
        )
        .bind(person)
        .fetch_one(&env.pool)
        .await
        .expect("chat");
        sqlx::query(
            "INSERT INTO chat_messages (chat_id, role, content) \
             VALUES ($1, 'user', 'CHAT-CANARY-do-not-share')",
        )
        .bind(chat)
        .execute(&env.pool)
        .await
        .expect("message");

        let response = Client::new()
            .get(format!("http://{}/admin/support/bundle", env.addr))
            .header(reqwest::header::COOKIE, &env.cookie)
            .send()
            .await
            .expect("GET bundle");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.bytes().await.expect("bundle bytes");
        let tar = gunzip(&bytes);
        let entries = tar_entries(&tar);

        for name in [
            "README.txt",
            "version.txt",
            "lucid-source.txt",
            "hardware-check.json",
            "status-command.txt",
            "system-status.json",
            "logs/service.log",
            "logs/supervisor.log",
            "logs/lucid.log",
            "org-settings.json",
        ] {
            assert!(entries.contains_key(name), "missing {name}");
        }
        let all = String::from_utf8_lossy(&tar).to_string();
        assert!(all.contains("lucid build abc123"));
        assert!(all.contains("hello from the service"));
        assert!(!all.contains("CHAT-CANARY-do-not-share"));
        assert!(!all.contains("member@example.test"));
        assert!(!all.contains("help@example.test"));
        // The acme folder (account key, private key, certificate) is never read.
        assert!(!all.contains("ACCOUNT-KEY-CANARY-do-not-share"));
        assert!(!all.contains("KEY-CANARY-do-not-share"));
        assert!(!all.contains("CERT-CANARY"));
        assert!(all.contains("member-1"));
        assert!(!all.contains("not-really-encrypted"));
        assert!(all.contains("[removed]"));
        let readme = String::from_utf8(entries["README.txt"].clone()).expect("readme text");
        assert!(readme.contains("What was removed"));
        assert!(readme.contains("Chats"));

        let recorded: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM staff_audit_log WHERE action = 'support_bundle'",
        )
        .fetch_one(&env.pool)
        .await
        .expect("audit count");
        assert_eq!(recorded, 1, "the bundle download is in the staff activity log");
        env.pool.close().await;
    });
}
