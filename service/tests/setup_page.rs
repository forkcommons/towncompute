//! `GET /setup` serves the dashboard's setup page.
//!
//! The installer opens `http://localhost:8090/setup` after a silent install.
//! The same path accepts the first-run POST, so without an explicit GET route
//! axum answers 405 and the page never loads.

use std::path::PathBuf;

use sqlx::postgres::PgPoolOptions;
use towncompute_service::crypto::Crypto;
use towncompute_service::{build_app, AppState, TlsChoice};

fn test_state(dashboard_dir: PathBuf) -> AppState {
    AppState {
        // A lazy pool: these routes are checked before any query runs.
        pool: PgPoolOptions::new()
            .connect_lazy("postgres://towncompute:unused@127.0.0.1:1/towncompute")
            .expect("lazy pool"),
        crypto: Crypto::from_base64("MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=")
            .expect("valid key"),
        default_model: "phi4-mini:latest".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        lucid_base_url: "http://127.0.0.1:11435/v1".into(),
        search_url: None,
        search_plan_model: None,
        local_only_forced: false,
        dashboard_dir: Some(dashboard_dir),
        lucid_admin: towncompute_service::lucid_admin::LucidAdmin::from_env(),
        database_url: None,
        data_dir: std::env::temp_dir(),
        trusted_proxies: Vec::new(),
        tls: TlsChoice::None,
        acme: towncompute_service::acme::AcmeSlot::new(None),
    }
}

#[tokio::test]
async fn get_setup_serves_the_dashboard_and_post_still_works() {
    let dir = std::env::temp_dir().join(format!("towncompute-setup-page-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(
        dir.join("index.html"),
        "<!doctype html><html><body><div id=\"root\"></div></body></html>",
    )
    .expect("write index");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app = build_app(test_state(dir.clone()));
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .expect("serve");
    });

    let get = reqwest::get(format!("http://{addr}/setup"))
        .await
        .expect("GET /setup");
    assert_eq!(get.status(), 200, "GET /setup must serve the dashboard");
    let body = get.text().await.expect("body");
    assert!(body.contains("id=\"root\""), "index.html served: {body}");

    // The POST on the same path must still reach the setup handler. An empty
    // body fails validation before the database is touched.
    let post = reqwest::Client::new()
        .post(format!("http://{addr}/setup"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .expect("POST /setup");
    assert_ne!(post.status(), 405, "POST /setup reaches the handler");
    assert!(post.status().is_client_error(), "bad body is rejected");

    let _ = std::fs::remove_dir_all(&dir);
}
