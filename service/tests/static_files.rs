//! The dashboard file handler serves files from the dashboard folder only, and
//! `index.html` for the single-page app's own addresses.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use sqlx::postgres::PgPoolOptions;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use towncompute_service::crypto::Crypto;
use towncompute_service::{build_app, AppState, TlsChoice};

const INDEX: &str = "<!doctype html><div id=\"root\"></div>";
const SECRET: &str = "outside-the-dashboard";

fn test_state(dashboard_dir: PathBuf) -> AppState {
    AppState {
        // A lazy pool: these routes never query it.
        pool: PgPoolOptions::new()
            .connect_lazy("postgres://towncompute:unused@127.0.0.1:1/towncompute")
            .expect("lazy pool"),
        crypto: Crypto::from_base64("MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=")
            .expect("valid key"),
        default_model: "phi4-mini:latest".into(),
        cookie_secure: false,
        http: reqwest::Client::new(),
        lucid_base_url: "http://127.0.0.1:9/v1".into(),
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

/// Send the path exactly as written; an HTTP client library would tidy it.
async fn raw_get(addr: SocketAddr, path: &str) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
    let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.expect("send");
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.expect("read");
    let text = String::from_utf8_lossy(&bytes).to_string();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse().ok())
        .expect("status");
    (status, text)
}

fn url_form(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[tokio::test]
async fn only_dashboard_files_are_served() {
    let root = std::env::temp_dir().join(format!("towncompute-static-{}", std::process::id()));
    let dir = root.join("dashboard");
    std::fs::create_dir_all(dir.join("assets")).expect("temp dir");
    std::fs::write(dir.join("index.html"), INDEX).expect("index");
    std::fs::write(
        dir.join("assets/libsodium-wrappers-C05a_Sj-.js"),
        "script()",
    )
    .expect("asset");
    let secret = root.join("secret.txt");
    std::fs::write(&secret, SECRET).expect("secret");
    let secret = secret.canonicalize().expect("real path");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, dir.join("assets/link.txt")).expect("link");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app = build_app(test_state(dir.clone()));
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });

    let (status, text) = raw_get(addr, "/assets/libsodium-wrappers-C05a_Sj-.js").await;
    assert_eq!(status, 200);
    assert!(text.ends_with("script()"), "{text}");
    assert!(text.contains("text/javascript"), "{text}");

    for page in [
        "/",
        "/setup",
        "/activity",
        "/activity/",
        "/settings/coop",
        "/accept-invite/AbC-123_x",
        "/reset-password/AbC-123_x?lang=es",
        "/guest/AbC-123_x",
        "/assets/missing.js",
    ] {
        let (status, text) = raw_get(addr, page).await;
        assert_eq!(status, 200, "{page}");
        assert!(text.ends_with(INDEX), "{page}: {text}");
    }

    let plain = url_form(&secret).replace("//?/", "");
    let outside = [
        format!("/{plain}"),
        format!("/{}", plain.replace('/', "\\")),
        format!("//{plain}"),
        "/../secret.txt".to_string(),
        "/assets/..\\..\\secret.txt".to_string(),
        "/..%2fsecret.txt".to_string(),
        "/assets/link.txt".to_string(),
    ];
    for path in outside {
        let (_, text) = raw_get(addr, &path).await;
        assert!(!text.contains(SECRET), "{path} must not leave the folder");
    }

    let _ = std::fs::remove_dir_all(&root);
}
