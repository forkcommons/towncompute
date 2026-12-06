//! Automatic HTTPS (ACME, http-01), part A.
//!
//! The admin-route test needs Postgres at `TEST_DATABASE_URL`. The full order
//! test needs Pebble and is started by the GitHub CI job; it is `#[ignore]`
//! locally because this machine cannot run Docker.

mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::http::StatusCode;
use reqwest::Client;
use serde_json::json;
use sqlx::PgPool;
use towncompute_service::acme::{AcmeManager, AcmeSettings};
use towncompute_service::auth::create_staff;
use towncompute_service::TlsChoice;

const PASSWORD: &str = "correct horse battery staple";
static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

fn data_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "towncompute-acme-test-{}-{name}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create data dir");
    dir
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

/// A manager pointed at `dir`, as `main.rs` builds it for automatic HTTPS.
fn manager(pool: &PgPool, dir: &std::path::Path, domain: &str) -> AcmeManager {
    AcmeManager::new(
        pool.clone(),
        dir.to_path_buf(),
        AcmeSettings {
            domain: domain.to_string(),
            email: Some("admin@example.test".into()),
            staging: true,
            challenge: "http-01".into(),
            dns: None,
        },
    )
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn acme_admin_routes_require_admin_and_never_return_keys() {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _db_url) = common::fresh_database(&test_url).await;
    let dir = data_dir("admin");
    let manager = manager(&pool, &dir, "hub.example.test");

    // A key on disk that must never appear in a response.
    let (cert_path, key_path) = manager.paths();
    std::fs::create_dir_all(cert_path.parent().expect("acme dir")).expect("acme dir");
    std::fs::write(
        &key_path,
        "-----BEGIN PRIVATE KEY-----\nKEY-CANARY-do-not-share\n-----END PRIVATE KEY-----\n",
    )
    .expect("write key");
    std::fs::write(
        &cert_path,
        "-----BEGIN CERTIFICATE-----\nCERT\n-----END CERTIFICATE-----\n",
    )
    .expect("write cert");

    let mut state = common::state(&pool, "http://127.0.0.1:1/v1");
    state.data_dir = dir.clone();
    state.acme = towncompute_service::acme::AcmeSlot::new(Some(manager.clone()));
    state.tls = TlsChoice::Automatic {
        domain: "hub.example.test".into(),
        cert: cert_path.clone(),
        key: key_path.clone(),
        fallback_cert: dir.join("self-signed-cert.pem"),
        fallback_key: dir.join("self-signed-key.pem"),
        staging: true,
    };
    state.cookie_secure = true;
    let addr = common::serve(state).await;

    let email = "boss@example.test";
    create_staff(&pool, email, "Boss", PASSWORD)
        .await
        .expect("create staff");
    let cookie = login_cookie(addr, email).await;

    // No session: the staff extractor refuses both routes.
    let anonymous = Client::new()
        .get(format!("http://{addr}/admin/https/acme"))
        .send()
        .await
        .expect("anonymous GET");
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let anonymous_issue = Client::new()
        .post(format!("http://{addr}/admin/https/acme/issue"))
        .json(&json!({}))
        .send()
        .await
        .expect("anonymous POST");
    assert_eq!(anonymous_issue.status(), StatusCode::UNAUTHORIZED);

    // An admin gets the status, which never contains key material.
    let response = Client::new()
        .get(format!("http://{addr}/admin/https/acme"))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("GET status");
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().await.expect("status text");
    assert!(
        body.contains("hub.example.test"),
        "status names the domain: {body}"
    );
    assert!(body.contains("\"staging\":true"));
    assert!(!body.contains("PRIVATE KEY"), "no key material: {body}");
    assert!(!body.contains("KEY-CANARY-do-not-share"));
    assert!(!body.contains("account.json"));

    pool.close().await;
}

/// The settings API saves the Hostinger token write-only: it never comes back
/// in a response or in `Debug`, and it is sealed in the database.
#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn acme_settings_keep_the_dns_token_write_only() {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _db_url) = common::fresh_database(&test_url).await;
    let dir = data_dir("dns-settings");
    let manager = manager(&pool, &dir, "hub.example.test");
    let mut state = common::state(&pool, "http://127.0.0.1:1/v1");
    state.data_dir = dir.clone();
    state.acme = towncompute_service::acme::AcmeSlot::new(Some(manager));
    let addr = common::serve(state).await;

    let email = "boss-dns@example.test";
    create_staff(&pool, email, "Boss", PASSWORD)
        .await
        .expect("create staff");
    let cookie = login_cookie(addr, email).await;

    let token = "hostinger-canary-TOKEN-do-not-return";
    let response = Client::new()
        .put(format!("http://{addr}/admin/https/acme/settings"))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({
            "domain": "hub.example.test",
            "email": "admin@example.test",
            "challenge": "dns-01",
            "staging": true,
            "dns_provider": "hostinger",
            "dns_zone": "example.test",
            "dns_token": token,
        }))
        .send()
        .await
        .expect("PUT settings");
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().await.expect("settings text");
    assert!(
        !body.contains(token),
        "the token must never be returned: {body}"
    );
    assert!(body.contains("\"dns_token_set\":true"), "{body}");
    assert!(body.contains("\"challenge\":\"dns-01\""), "{body}");

    // A plain read is just as quiet.
    let response = Client::new()
        .get(format!("http://{addr}/admin/https/acme/settings"))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .expect("GET settings");
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().await.expect("settings text");
    assert!(!body.contains(token), "{body}");

    // Sealed at rest, not plain text.
    let ciphertext: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT acme_dns_token_ciphertext FROM org_settings WHERE id")
            .fetch_one(&pool)
            .await
            .expect("ciphertext column");
    let ciphertext = ciphertext.expect("saved token");
    assert!(
        !ciphertext
            .windows(token.len())
            .any(|window| window == token.as_bytes()),
        "the token must not be stored in plain text"
    );

    // The in-memory settings decrypt it, and `Debug` still hides it.
    let settings = AcmeSettings::load(&pool, &common::crypto())
        .await
        .expect("load settings")
        .expect("automatic HTTPS is on");
    assert_eq!(settings.challenge, "dns-01");
    let dns = settings.dns.as_ref().expect("dns settings");
    assert_eq!(dns.provider, "hostinger");
    assert_eq!(dns.token.as_deref(), Some(token));
    let printed = format!("{settings:?}");
    assert!(!printed.contains(token), "{printed}");

    // dns-01 without a provider is refused before anything is saved.
    let response = Client::new()
        .put(format!("http://{addr}/admin/https/acme/settings"))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({
            "domain": "hub.example.test",
            "challenge": "dns-01",
        }))
        .send()
        .await
        .expect("PUT without provider");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    pool.close().await;
}

/// Saving Automatic HTTPS settings starts the manager in the running process:
/// "Get certificate now" reaches the ACME client straight away instead of
/// answering "not turned on", with no restart. The directory points at a closed
/// port, so the order fails with a plain ACME/network message and never reaches
/// a real certificate authority.
#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn acme_issue_works_right_after_settings_are_saved() {
    dotenvy::dotenv().ok();
    std::env::set_var("TOWNCOMPUTE_ACME_DIRECTORY", "http://127.0.0.1:1/directory");
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _db_url) = common::fresh_database(&test_url).await;
    let dir = data_dir("save-then-issue");
    let mut state = common::state(&pool, "http://127.0.0.1:1/v1");
    state.data_dir = dir.clone();
    let addr = common::serve(state).await;

    let email = "boss-save@example.test";
    create_staff(&pool, email, "Boss", PASSWORD)
        .await
        .expect("create staff");
    let cookie = login_cookie(addr, email).await;

    // Before saving, automatic HTTPS is off.
    let response = Client::new()
        .post(format!("http://{addr}/admin/https/acme/issue"))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("POST issue before saving");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = response.text().await.expect("issue text");
    assert!(body.contains("not turned on"), "{body}");

    // Save the settings with the plain http-01 challenge (no DNS token). This
    // turns the manager on in the running process.
    let response = Client::new()
        .put(format!("http://{addr}/admin/https/acme/settings"))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({
            "domain": "hub.example.test",
            "email": "admin@example.test",
            "challenge": "http-01",
            "staging": true,
        }))
        .send()
        .await
        .expect("PUT settings");
    assert_eq!(response.status(), StatusCode::OK);

    // No restart: the same process now reaches the ACME client. It fails
    // because the directory is unreachable, not because HTTPS is off.
    let response = Client::new()
        .post(format!("http://{addr}/admin/https/acme/issue"))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("POST issue after saving");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = response.text().await.expect("issue text");
    assert!(!body.contains("not turned on"), "{body}");
    assert!(body.contains("could not be issued"), "{body}");

    pool.close().await;
}

/// A full http-01 order against Pebble. Started only by the CI job, which
/// sets the environment below.
#[tokio::test]
#[ignore = "needs Pebble; run by the ACME CI job"]
async fn http_01_order_against_pebble() {
    let directory = std::env::var("TOWNCOMPUTE_ACME_DIRECTORY")
        .expect("TOWNCOMPUTE_ACME_DIRECTORY (Pebble directory URL)");
    let root = std::env::var("TOWNCOMPUTE_ACME_EXTRA_ROOT")
        .expect("TOWNCOMPUTE_ACME_EXTRA_ROOT (Pebble test CA)");
    assert!(
        std::path::Path::new(&root).is_file(),
        "Pebble test CA not found at {root}"
    );
    let port: u16 = std::env::var("TOWNCOMPUTE_ACME_HTTP_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .expect("TOWNCOMPUTE_ACME_HTTP_PORT");
    let domain = std::env::var("TOWNCOMPUTE_ACME_TEST_DOMAIN")
        .unwrap_or_else(|_| "acme-test.example".into());

    let dir = data_dir("pebble");
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .expect("lazy pool");
    let manager = manager(&pool, &dir, &domain);
    assert_eq!(manager.directory(), directory);

    // Answer http-01 on the port Pebble validates against.
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .expect("bind the http-01 listener");
    let router = manager.challenge_router();
    tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve challenges");
    });

    let expires = tokio::time::timeout(Duration::from_secs(180), manager.issue_now())
        .await
        .expect("the order timed out")
        .expect("the order should succeed against Pebble");
    assert!(
        expires > chrono::Utc::now(),
        "the certificate is in the future"
    );

    let (cert_path, key_path) = manager.paths();
    let cert = std::fs::read_to_string(&cert_path).expect("certificate file");
    let key = std::fs::read_to_string(&key_path).expect("key file");
    assert!(cert.contains("BEGIN CERTIFICATE"));
    assert!(key.contains("BEGIN"));
    assert!(
        towncompute_service::health::cert_expiry(&cert).is_ok(),
        "the issued certificate parses"
    );
}
