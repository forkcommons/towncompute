//! The installer is checked again after the backup, which can take minutes,
//! directly before the task that runs it.
//!
//! Its own test program: it names its stand-in `pg_dump` for the whole process.
//! Requires Postgres at TEST_DATABASE_URL.
#![cfg(all(windows, feature = "test-installers"))]

mod common;

use axum::http::StatusCode;
use reqwest::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use towncompute_service::auth::create_staff;
use towncompute_service::TlsChoice;

const PASSWORD: &str = "correct horse battery staple";

/// A `pg_dump` that changes the file named in TC_TEST_CHANGE, then fails, as a
/// backup that takes long enough for the file to be swapped.
const STAND_IN: &str = r#"
class P {
    static int Main() {
        System.IO.File.AppendAllText(System.Environment.GetEnvironmentVariable("TC_TEST_CHANGE"), "x");
        return 1;
    }
}
"#;

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn install_refuses_an_installer_changed_during_the_backup() {
    common::runtime().block_on(async {
        dotenvy::dotenv().ok();
        let root = std::env::temp_dir().join(format!("towncompute-recheck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data_dir = root.join("data");
        let updates = data_dir.join("updates");
        std::fs::create_dir_all(&updates).expect("updates dir");

        let source = root.join("pg_dump.cs");
        std::fs::write(&source, STAND_IN).expect("source");
        let windir = std::env::var("SystemRoot").expect("SystemRoot");
        let built = std::process::Command::new(format!(
            r"{windir}\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
        ))
        .arg("/nologo")
        .arg(format!("/out:{}", root.join("pg_dump.exe").display()))
        .arg(&source)
        .status()
        .expect("csc");
        assert!(built.success());

        let name = "TownCompute-999.0.0.exe";
        let installer = updates.join(name);
        std::fs::write(&installer, b"installer").expect("installer");
        let sha256: String = Sha256::digest(b"installer")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        std::fs::write(
            updates.join(format!("{name}.verified.json")),
            json!({ "file": name, "sha256": sha256, "version": "v999.0.0",
                    "verified_at": "2026-12-06T12:00:00Z" })
            .to_string(),
        )
        .expect("sidecar");
        // The hub looks for both programs; only pg_dump runs.
        std::fs::copy(root.join("pg_dump.exe"), root.join("pg_restore.exe")).expect("pg_restore");
        std::env::set_var("TOWNCOMPUTE_PG_BIN_DIR", &root);
        std::env::set_var("TC_TEST_CHANGE", &installer);

        let (pool, db_url) = common::fresh_database(&common::env_var("TEST_DATABASE_URL")).await;
        // A backup is taken only when a folder is chosen.
        sqlx::query("UPDATE org_settings SET backup_folder = $1 WHERE id")
            .bind(root.join("backups").to_string_lossy().to_string())
            .execute(&pool)
            .await
            .expect("backup folder");
        // What "Go back" knew before this update was tried.
        sqlx::query(
            "UPDATE org_settings SET previous_version = '0.1.1', \
                 previous_installer = 'kept.exe', previous_installer_sha256 = 'abc' WHERE id",
        )
        .execute(&pool)
        .await
        .expect("go back");
        let mut state = common::state(&pool, "http://127.0.0.1:1/v1");
        state.data_dir = data_dir.clone();
        state.database_url = Some(db_url);
        state.tls = TlsChoice::None;
        let addr = common::serve(state).await;
        create_staff(&pool, "boss@example.test", "Boss", PASSWORD)
            .await
            .expect("create staff");
        let login = Client::new()
            .post(format!("http://{addr}/auth/login"))
            .json(&json!({ "email": "boss@example.test", "password": PASSWORD }))
            .send()
            .await
            .expect("sign in");
        let cookie = login.headers()[reqwest::header::SET_COOKIE]
            .to_str()
            .expect("cookie")
            .split(';')
            .next()
            .expect("cookie pair")
            .to_string();

        let response = Client::new()
            .post(format!("http://{addr}/admin/updates/install"))
            .header(reqwest::header::COOKIE, cookie)
            .send()
            .await
            .expect("install");

        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        assert_eq!(
            std::fs::read(&installer).expect("read"),
            b"installerx",
            "the backup ran"
        );
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let said = body["error"].as_str().unwrap_or_default();
        assert!(said.contains("no longer matches its checksum"), "{body}");
        // The update never started, so "Go back" is as it was.
        let kept: (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT previous_version, previous_installer, previous_installer_sha256 \
             FROM org_settings WHERE id",
        )
        .fetch_one(&pool)
        .await
        .expect("go back");
        let before = ("0.1.1", "kept.exe", "abc");
        assert_eq!(
            (kept.0.as_deref(), kept.1.as_deref(), kept.2.as_deref()),
            (Some(before.0), Some(before.1), Some(before.2))
        );
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    });
}
