use std::net::SocketAddr;

use axum_server::tls_rustls::RustlsConfig;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use towncompute_service::{build_app, Config};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("create-staff") {
        return create_staff_command(&args[2..]).await;
    }
    if args.get(1).map(String::as_str) == Some("reset-test-db") {
        return reset_test_db_command().await;
    }

    let config = Config::from_env()?;
    let crypto = towncompute_service::crypto::Crypto::from_base64(&config.key_enc_key)?;

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&config.database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    tracing::info!("migrations applied");

    // HTTPS: env names win; otherwise the wizard's saved choice is used.
    type TlsRow = (Option<String>, Option<String>, Option<String>);
    let saved_tls: Option<TlsRow> =
        sqlx::query_as("SELECT tls_mode, tls_cert_path, tls_key_path FROM org_settings WHERE id")
            .fetch_optional(&pool)
            .await?;
    let (mode, cert_path, key_path) = saved_tls.unwrap_or((None, None, None));
    let tls = towncompute_service::choose_tls(
        config.tls_cert_path.clone(),
        config.tls_key_path.clone(),
        mode.as_deref(),
        cert_path.as_deref(),
        key_path.as_deref(),
        &config.data_dir,
    );

    let state = towncompute_service::AppState {
        pool,
        crypto,
        default_model: config.default_model.clone(),
        cookie_secure: config.cookie_secure || tls.files().is_some(),
        http: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()?,
        lucid_base_url: config.lucid_base_url.clone(),
        local_only_forced: config.local_only_forced,
        dashboard_dir: config.dashboard_dir.clone(),
        lucid_admin: towncompute_service::lucid_admin::LucidAdmin::from_env(),
        data_dir: config.data_dir.clone(),
    };

    // Daily metrics and guest expiry at 00:05 local, checked every five minutes.
    let scheduler_state = state.clone();
    tokio::spawn(async move {
        towncompute_service::metrics::run_scheduler(scheduler_state).await;
    });

    let app = build_app(state);
    let addr: SocketAddr = config.bind_addr.parse()?;
    match tls.files() {
        Some((cert, key)) => {
            towncompute_service::install_crypto_provider();
            let tls = RustlsConfig::from_pem_file(cert, key).await?;
            tracing::info!(%addr, "towncompute-service listening with TLS");
            axum_server::bind_rustls(addr, tls)
                .serve(app.into_make_service())
                .await?;
        }
        _ => {
            let listener = TcpListener::bind(addr).await?;
            tracing::info!(%addr, "towncompute-service listening");
            axum::serve(listener, app).await?;
        }
    }
    Ok(())
}

/// `towncompute-service reset-test-db`
///
/// Test harness only: empties every app table in a *test* database so an
/// end-to-end run starts from a clean database. Refuses any other database.
async fn reset_test_db_command() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    let database = config
        .database_url
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default();
    if !database.contains("test") {
        return Err(format!("refusing to reset non-test database {database}").into());
    }
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&config.database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    sqlx::query(
        "TRUNCATE password_resets, staff_invites, member_invites, member_credentials, \
         sessions, staff_credentials, encrypted_keys, accounts, guest_ledger, guests, \
         tool_api_keys, usage_receipts, allowance_log, credit_ledger, allowance_decisions, \
         chat_messages, chats, overflow_providers, router_events, daily_metrics, people \
         RESTART IDENTITY CASCADE",
    )
    .execute(&pool)
    .await?;
    // A previous test may have pointed the local engine at a fake provider.
    // Put it back to the real local engine so end-to-end chats reach LUCID.
    let lucid_url = std::env::var("TOWNCOMPUTE_LUCID_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:11435/v1".to_string());
    sqlx::query(
        "UPDATE org_settings SET org_name = 'TownCompute', keep_chat_history = true, \
             chat_retention_days = NULL, local_only = false, \
             monthly_allowance_cents = 0, mode = 'report_only', \
             reminder_at_pct = 80, grace_days = 3, lucid_base_url = $1, \
             setup_step = 1, setup_completed_at = now(), public_host = NULL, \
             public_port = NULL, tls_mode = NULL, tls_cert_path = NULL, \
             tls_key_path = NULL, support_contact = NULL, \
             smtp_host = NULL, smtp_port = NULL, smtp_security = NULL, \
             smtp_username = NULL, smtp_password_ciphertext = NULL, \
             smtp_password_nonce = NULL, smtp_from_address = NULL, \
             smtp_from_name = NULL, updated_at = now()",
    )
    .bind(&lucid_url)
    .execute(&pool)
    .await?;
    println!("reset test database {database}");
    Ok(())
}

/// `towncompute-service create-staff --email <e> --name <n>`
///
/// The password is read from `TOWNCOMPUTE_NEW_STAFF_PASSWORD`, never from argv.
async fn create_staff_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut email = None;
    let mut display_name = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--email" => email = iter.next().cloned(),
            "--name" => display_name = iter.next().cloned(),
            other => return Err(format!("unexpected argument {other}").into()),
        }
    }
    let email = email.ok_or("create-staff requires --email")?;
    let display_name = display_name.ok_or("create-staff requires --name")?;
    let password = std::env::var("TOWNCOMPUTE_NEW_STAFF_PASSWORD")
        .map_err(|_| "create-staff requires TOWNCOMPUTE_NEW_STAFF_PASSWORD in the environment")?;
    if password.is_empty() {
        return Err("TOWNCOMPUTE_NEW_STAFF_PASSWORD must not be empty".into());
    }

    let config = Config::from_env()?;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&config.database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;

    let person_id =
        towncompute_service::auth::create_staff(&pool, &email, &display_name, &password).await?;
    println!("created staff person {person_id} ({email})");
    Ok(())
}
