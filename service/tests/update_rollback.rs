//! Going back to the previous version after a dashboard update.
//!
//! Requires Postgres at TEST_DATABASE_URL (see .env). Each test creates its own
//! throwaway database and its own data folder under the system temp directory.
//! No test installs anything or restores a real database: the Windows install
//! step is only reached after every refusal, and `prepare_for_update` only
//! takes a backup and records files.

mod common;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use axum::http::StatusCode;
use reqwest::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use towncompute_service::auth::create_staff;
use towncompute_service::{AppState, TlsChoice};

const PASSWORD: &str = "correct horse battery staple";

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn installer_name(version: &str) -> String {
    if cfg!(windows) {
        format!("TownCompute-{version}.exe")
    } else if cfg!(target_os = "macos") {
        format!("TownCompute-{version}.pkg")
    } else {
        format!("towncompute-{version}.deb")
    }
}

/// Write an installer and the sidecar the service requires before it will use
/// it. `age_secs` sets the modified time so "newest first" is deterministic.
fn write_installer(dir: &Path, version: &str, bytes: &[u8], age_secs: u64) -> PathBuf {
    std::fs::create_dir_all(dir).expect("updates dir");
    let name = installer_name(version);
    let path = dir.join(&name);
    std::fs::write(&path, bytes).expect("write installer");
    let modified = SystemTime::now() - Duration::from_secs(age_secs);
    let file = std::fs::File::options()
        .write(true)
        .open(&path)
        .expect("open installer");
    file.set_modified(modified).expect("set modified time");
    let sidecar = dir.join(format!("{name}.verified.json"));
    std::fs::write(
        sidecar,
        serde_json::to_vec(&json!({
            "file": name,
            "sha256": sha256_hex(bytes),
            "version": format!("v{version}"),
            "verified_at": "2026-12-06T12:00:00Z",
        }))
        .expect("sidecar json"),
    )
    .expect("write sidecar");
    path
}

fn temp_dir(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "towncompute-rollback-{label}-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp dir");
    root
}

fn use_test_pg_tools() {
    if std::env::var("TOWNCOMPUTE_PG_BIN_DIR")
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
    {
        return;
    }
    let known = PathBuf::from(r"C:\dev\tc-build\pgtest\pkg\bin");
    if known.join("pg_dump.exe").is_file() && known.join("pg_restore.exe").is_file() {
        std::env::set_var("TOWNCOMPUTE_PG_BIN_DIR", known);
    }
}

/// A served service with an admin signed in, for the refusal tests.
async fn served_env() -> (SocketAddr, PgPool, PathBuf, String) {
    dotenvy::dotenv().ok();
    use_test_pg_tools();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _db_url) = common::fresh_database(&test_url).await;
    let mut state = common::state(&pool, "http://127.0.0.1:1/v1");
    let root = temp_dir("served");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    state.data_dir = data_dir.clone();
    state.database_url = None;
    state.tls = TlsChoice::None;
    let addr = common::serve(state).await;
    create_staff(&pool, "boss@example.test", "Boss", PASSWORD)
        .await
        .expect("create staff");
    let cookie = login_cookie(addr, "boss@example.test").await;
    (addr, pool, data_dir, cookie)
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

async fn post(addr: SocketAddr, cookie: &str, path: &str) -> (StatusCode, Value) {
    let response = Client::new()
        .post(format!("http://{addr}{path}"))
        .header(reqwest::header::COOKIE, cookie)
        .json(&json!({}))
        .send()
        .await
        .expect("POST");
    let status = response.status();
    let value = response.json().await.unwrap_or(Value::Null);
    (status, value)
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn prune_keeps_the_previous_installer() {
    let dir = temp_dir("prune").join("updates");
    write_installer(&dir, "0.1.2", b"old installer", 30);
    write_installer(&dir, "0.1.3", b"previous installer", 20);
    let keep = write_installer(&dir, "0.1.4", b"new installer", 10);

    towncompute_service::updates::prune_old_installers(&dir, &keep);

    let mut installers: Vec<String> = std::fs::read_dir(&dir)
        .expect("read dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| !name.ends_with(".verified.json"))
        .collect();
    installers.sort();
    assert_eq!(
        installers,
        vec![installer_name("0.1.3"), installer_name("0.1.4")],
        "the new installer and the one before it stay"
    );
    assert!(
        dir.join(format!("{}.verified.json", installer_name("0.1.3")))
            .is_file(),
        "the previous installer keeps its checksum record"
    );
    assert!(
        !dir.join(installer_name("0.1.2")).exists(),
        "older installers are removed"
    );
    assert!(
        !dir.join(format!("{}.verified.json", installer_name("0.1.2")))
            .exists(),
        "their sidecars are removed too"
    );
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn install_records_a_backup_before_the_update() {
    common::runtime().block_on(async {
        dotenvy::dotenv().ok();
        use_test_pg_tools();
        let test_url = common::env_var("TEST_DATABASE_URL");
        let (pool, db_url) = common::fresh_database(&test_url).await;
        let root = temp_dir("prepare");
        let data_dir = root.join("data");
        let updates = data_dir.join("updates");
        // The previous version is the older verified installer still kept.
        write_installer(&updates, "0.1.3", b"previous installer", 20);
        let current = write_installer(&updates, "0.1.4", b"new installer", 10);

        let backup_folder = root.join("backups");
        std::fs::create_dir_all(&backup_folder).expect("backup folder");
        sqlx::query("UPDATE org_settings SET backup_folder = $1, update_latest_version = '0.1.4'")
            .bind(backup_folder.to_string_lossy().to_string())
            .execute(&pool)
            .await
            .expect("settings");

        let mut state: AppState = common::state(&pool, "http://127.0.0.1:1/v1");
        state.data_dir = data_dir.clone();
        state.database_url = Some(db_url.clone());

        let prepared = towncompute_service::updates::prepare_for_update(&state, &current)
            .await
            .expect("prepare for update");

        let backup_id = prepared
            .pre_update_backup_id
            .expect("a pre-update backup is recorded");
        assert_eq!(prepared.previous_version.as_deref(), Some("0.1.3"));
        let previous = prepared
            .previous_installer
            .expect("previous installer path");
        assert!(Path::new(&previous).is_file(), "the copy is still there");

        let row: (bool, Option<String>, String) =
            sqlx::query_as("SELECT ok, message, file_name FROM backups WHERE id = $1")
                .bind(backup_id)
                .fetch_one(&pool)
                .await
                .expect("backup row");
        assert!(row.0, "the backup finished");
        let message = row.1.unwrap_or_default();
        assert!(
            message.contains("Before update to 0.1.4"),
            "the backup is marked: {message}"
        );
        assert!(backup_folder.join(&row.2).is_file(), "the dump file exists");

        let saved: (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT previous_version, previous_installer FROM org_settings WHERE id",
        )
        .fetch_one(&pool)
        .await
        .expect("settings row");
        assert_eq!(saved.0.as_deref(), Some("0.1.3"));
        assert!(saved.1.is_some());
        pool.close().await;
    });
}

#[cfg(windows)]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn revert_refuses_without_a_previous_installer() {
    common::runtime().block_on(async {
        let (addr, pool, _data_dir, cookie) = served_env().await;
        // A version is recorded, but its installer was not kept.
        sqlx::query("UPDATE org_settings SET previous_version = '0.1.3' WHERE id")
            .execute(&pool)
            .await
            .expect("settings");
        let (status, body) = post(addr, &cookie, "/admin/updates/revert").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap_or_default()
                .contains("installer"),
            "the message names the missing installer: {body}"
        );
        pool.close().await;
    });
}

// The stand-in installer is unsigned, so this needs the test feature.
#[cfg(all(windows, feature = "test-installers"))]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn revert_refuses_without_a_pre_update_backup() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        // A real, unchanged installer, but no backup from before the update.
        let bytes = b"previous installer";
        let path = write_installer(&data_dir.join("updates"), "0.1.3", bytes, 5);
        sqlx::query(
            "UPDATE org_settings SET previous_version = '0.1.3', previous_installer = $1, \
                 previous_installer_sha256 = $2 WHERE id",
        )
        .bind(path.to_string_lossy().to_string())
        .bind(sha256_hex(bytes))
        .execute(&pool)
        .await
        .expect("settings");
        let (status, body) = post(addr, &cookie, "/admin/updates/revert").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap_or_default()
                .contains("backup"),
            "the message names the missing backup: {body}"
        );
        pool.close().await;
    });
}

#[cfg(not(windows))]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn revert_refuses_outside_windows() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        // A real previous installer and backup are not enough on Linux or macOS:
        // going back is Windows-only, so the handler refuses before it looks at
        // either one.
        let bytes = b"previous installer";
        let path = write_installer(&data_dir.join("updates"), "0.1.3", bytes, 5);
        sqlx::query(
            "UPDATE org_settings SET previous_version = '0.1.3', previous_installer = $1, \
                 previous_installer_sha256 = $2 WHERE id",
        )
        .bind(path.to_string_lossy().to_string())
        .bind(sha256_hex(bytes))
        .execute(&pool)
        .await
        .expect("settings");
        let (status, body) = post(addr, &cookie, "/admin/updates/revert").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap_or_default()
                .contains("only available on Windows"),
            "the message says going back is Windows-only: {body}"
        );
        pool.close().await;
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn revert_is_admin_only() {
    common::runtime().block_on(async {
        let (addr, pool, _data_dir, _admin) = served_env().await;
        // A staff member who is not an admin: the dashboard lets them in, but
        // going back is an admin action.
        create_staff(&pool, "helper@example.test", "Helper", PASSWORD)
            .await
            .expect("create staff");
        sqlx::query("UPDATE people SET staff_role = 'staff' WHERE email = 'helper@example.test'")
            .execute(&pool)
            .await
            .expect("demote to staff member");
        let helper = login_cookie(addr, "helper@example.test").await;

        let (status, body) = post(addr, &helper, "/admin/updates/revert").await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a staff member who is not an admin may not go back: {body}"
        );
        pool.close().await;
    });
}

async fn get_updates(addr: SocketAddr, cookie: &str) -> Value {
    let response = Client::new()
        .get(format!("http://{addr}/admin/updates"))
        .header(reqwest::header::COOKIE, cookie)
        .send()
        .await
        .expect("GET /admin/updates");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("json")
}

async fn save_check(pool: &PgPool, state: &str, latest: Option<&str>, message: &str) {
    sqlx::query(
        "UPDATE org_settings SET update_last_checked_at = now(), update_last_state = $1, \
             update_latest_version = $2, update_last_message = $3 WHERE id",
    )
    .bind(state)
    .bind(latest)
    .bind(message)
    .execute(pool)
    .await
    .expect("save check");
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn status_after_an_update_no_longer_offers_the_running_version() {
    common::runtime().block_on(async {
        let (addr, pool, _data_dir, cookie) = served_env().await;
        let current = get_updates(addr, &cookie).await["current_version"]
            .as_str()
            .expect("current version")
            .to_string();

        // The check found this version, then the update installed it.
        save_check(&pool, "available", Some(&current), "The new release").await;
        let body = get_updates(addr, &cookie).await;
        assert_eq!(body["state"], "up_to_date", "{body}");
        assert_eq!(body["message"], Value::Null, "{body}");

        // A newer release is still offered, and a failed check still shows.
        save_check(&pool, "available", Some("999.0.0"), "The new release").await;
        let body = get_updates(addr, &cookie).await;
        assert_eq!(body["state"], "available", "{body}");
        assert_eq!(body["latest_version"], "999.0.0", "{body}");
        save_check(&pool, "error", None, "The release page did not answer.").await;
        let body = get_updates(addr, &cookie).await;
        assert_eq!(body["state"], "error", "{body}");
        assert_eq!(body["message"], "The release page did not answer.");
        pool.close().await;
    });
}

/// A release page holding one installer and its checksum list. `delay` slows
/// the installer itself.
async fn release_with(pool: &PgPool, bytes: &[u8], delay: Duration) -> wiremock::MockServer {
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let name = installer_name("999.0.0");
    let release = json!({
        "tag_name": "v999.0.0",
        "assets": [
            {"name": name, "browser_download_url": format!("{}/installer", server.uri())},
            {"name": "SHA256SUMS", "browser_download_url": format!("{}/sums", server.uri())},
        ],
    });
    Mock::given(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release))
        .mount(&server)
        .await;
    Mock::given(path("/sums"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(format!("{}  {name}\n", sha256_hex(bytes))),
        )
        .mount(&server)
        .await;
    Mock::given(path("/installer"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(bytes.to_vec())
                .set_delay(delay),
        )
        .mount(&server)
        .await;
    sqlx::query("UPDATE org_settings SET updates_source_url = $1")
        .bind(format!("{}/releases/latest", server.uri()))
        .execute(pool)
        .await
        .expect("source url");
    server
}

/// Change one byte of a file that already has its checksum record.
fn change_one_byte(path: &Path) {
    let mut bytes = std::fs::read(path).expect("read installer");
    bytes[0] ^= 1;
    std::fs::write(path, bytes).expect("write installer");
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn install_refuses_an_installer_changed_after_the_download() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        let path = write_installer(&data_dir.join("updates"), "999.0.0", b"installer", 5);
        change_one_byte(&path);

        let (status, body) = post(addr, &cookie, "/admin/updates/install").await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap_or_default()
                .contains("no longer matches its checksum"),
            "{body}"
        );
        assert!(
            !data_dir
                .join("updates")
                .join("install-request.json")
                .exists(),
            "nothing was handed to the installer"
        );
        pool.close().await;
    });
}

#[cfg(windows)]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn revert_refuses_an_installer_changed_after_the_download() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        let path = write_installer(&data_dir.join("updates"), "0.1.3", b"installer", 5);
        // No backup is recorded, so a go-back that missed the change would
        // still stop there and never start anything.
        sqlx::query(
            "UPDATE org_settings SET previous_version = '0.1.3', previous_installer = $1, \
                 previous_installer_sha256 = $2 WHERE id",
        )
        .bind(path.to_string_lossy().to_string())
        .bind(sha256_hex(b"installer"))
        .execute(&pool)
        .await
        .expect("settings");
        change_one_byte(&path);

        let (status, body) = post(addr, &cookie, "/admin/updates/revert").await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap_or_default()
                .contains("no longer matches its checksum"),
            "{body}"
        );
        pool.close().await;
    });
}

/// A real program without a signature.
#[cfg(all(windows, not(feature = "test-installers")))]
fn unsigned_program() -> Vec<u8> {
    let dir = temp_dir("unsigned");
    let source = dir.join("p.cs");
    std::fs::write(&source, "class P { static int Main() { return 0; } }").expect("source");
    let windir = std::env::var("SystemRoot").expect("SystemRoot");
    let program = dir.join("p.exe");
    let built = std::process::Command::new(format!(
        r"{windir}\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
    ))
    .arg("/nologo")
    .arg(format!("/out:{}", program.display()))
    .arg(&source)
    .status()
    .expect("csc");
    assert!(built.success());
    let bytes = std::fs::read(&program).expect("program");
    let _ = std::fs::remove_dir_all(&dir);
    bytes
}

/// Windows cannot say anything about a file that is no program: nothing is
/// started, and the publisher is not blamed.
#[cfg(all(windows, not(feature = "test-installers")))]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn install_says_try_again_when_the_signature_cannot_be_worked_out() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        write_installer(&data_dir.join("updates"), "999.0.0", b"no program", 5);

        let (status, body) = post(addr, &cookie, "/admin/updates/install").await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let said = body["error"].as_str().unwrap_or_default();
        assert!(said.contains("could not be checked"), "{body}");
        pool.close().await;
    });
}

// The checksum matches, so only the signature stands between these files and a
// SYSTEM task.
#[cfg(all(windows, not(feature = "test-installers")))]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn install_refuses_an_unsigned_installer_with_a_matching_checksum() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        write_installer(&data_dir.join("updates"), "999.0.0", &unsigned_program(), 5);

        let (status, body) = post(addr, &cookie, "/admin/updates/install").await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let said = body["error"].as_str().unwrap_or_default();
        assert!(
            said.contains("is not the TownCompute publisher's"),
            "{body}"
        );
        pool.close().await;
    });
}

#[cfg(all(windows, not(feature = "test-installers")))]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn revert_refuses_an_unsigned_installer_with_a_matching_checksum() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        let bytes = unsigned_program();
        let path = write_installer(&data_dir.join("updates"), "0.1.3", &bytes, 5);
        sqlx::query(
            "UPDATE org_settings SET previous_version = '0.1.3', previous_installer = $1, \
                 previous_installer_sha256 = $2 WHERE id",
        )
        .bind(path.to_string_lossy().to_string())
        .bind(sha256_hex(&bytes))
        .execute(&pool)
        .await
        .expect("settings");

        let (status, body) = post(addr, &cookie, "/admin/updates/revert").await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let said = body["error"].as_str().unwrap_or_default();
        assert!(
            said.contains("is not the TownCompute publisher's"),
            "{body}"
        );
        pool.close().await;
    });
}

/// The installer leaves `setup-failed.txt` when its setup step fails.
#[cfg(windows)]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn status_shows_that_the_setup_step_of_an_update_failed() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        assert!(get_updates(addr, &cookie).await["install_progress"].is_null());
        std::fs::write(data_dir.join("setup-failed.txt"), "9").expect("marker");

        let status = get_updates(addr, &cookie).await;

        assert_eq!(status["install_progress"]["state"], "failed", "{status}");
        let said = status["install_progress"]["message"]
            .as_str()
            .unwrap_or_default();
        assert!(said.contains("setup step failed"), "{status}");
        pool.close().await;
    });
}

/// Without the test feature, a Windows hub keeps no installer that is not
/// signed, even when its checksum matches.
#[cfg(all(windows, not(feature = "test-installers")))]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn download_refuses_an_unsigned_installer() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        let _release = release_with(&pool, b"not a signed installer", Duration::ZERO).await;

        let (status, body) = post(addr, &cookie, "/admin/updates/download").await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap_or_default()
                .contains("signature"),
            "{body}"
        );
        let kept: Vec<_> = std::fs::read_dir(data_dir.join("updates"))
            .expect("updates dir")
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert!(kept.is_empty(), "nothing is kept: {kept:?}");
        pool.close().await;
    });
}

/// The root job installs from the updates folder later; a download would prune
/// the file it names.
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn download_waits_while_an_install_is_asked_for() {
    common::runtime().block_on(async {
        let (addr, pool, data_dir, cookie) = served_env().await;
        let _release = release_with(&pool, b"newer", Duration::ZERO).await;
        let updates = data_dir.join("updates");
        std::fs::create_dir_all(&updates).expect("updates dir");
        std::fs::write(updates.join("install-request.json"), "{}").expect("request");

        let (status, body) = post(addr, &cookie, "/admin/updates/download").await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap_or_default()
                .contains("already being installed"),
            "{body}"
        );
        pool.close().await;
    });
}

/// Two downloads at once would write the same part file.
#[cfg(any(not(windows), feature = "test-installers"))]
#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_second_download_waits_for_the_first() {
    common::runtime().block_on(async {
        let (addr, pool, _data_dir, cookie) = served_env().await;
        let _release = release_with(&pool, b"installer", Duration::from_secs(2)).await;

        let (first, second) = tokio::join!(post(addr, &cookie, "/admin/updates/download"), async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            post(addr, &cookie, "/admin/updates/download").await
        });

        assert_eq!(first.0, StatusCode::OK, "{}", first.1);
        assert_eq!(second.0, StatusCode::CONFLICT, "{}", second.1);
        // Once the first is done, the next one runs.
        let (status, body) = post(addr, &cookie, "/admin/updates/download").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        pool.close().await;
    });
}
