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

    let state = towncompute_service::AppState {
        pool,
        litellm: towncompute_service::litellm::LitellmClient::new(
            &config.litellm_base_url,
            &config.litellm_master_key,
        ),
        crypto,
        default_model: config.default_model.clone(),
        cookie_secure: config.cookie_secure,
        http: reqwest::Client::new(),
        litellm_base_url: config.litellm_base_url.clone(),
        app_token: config.app_token.clone(),
        litellm_prefix: config.litellm_prefix.clone(),
        local_only_forced: config.local_only_forced,
    };

    // Local-only mode removes the backup deployments this instance owns.
    if towncompute_service::local_only::enabled(&state).await {
        if let Err(error) = towncompute_service::local_only::enforce(&state).await {
            tracing::warn!(%error, "local-only startup sync failed");
        }
    }

    // Self-check: re-create enabled provider deployments that went missing, at
    // startup and every five minutes. The gateway may start after the service,
    // so a failure is logged and retried rather than fatal.
    let sync_state = state.clone();
    tokio::spawn(async move {
        loop {
            if let Err(error) = towncompute_service::overflow::ensure_models(&sync_state).await {
                tracing::warn!(%error, "gateway model self-check failed");
            }
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
    });

    // Daily metrics and guest expiry at 00:05 local, checked every five minutes.
    let scheduler_state = state.clone();
    tokio::spawn(async move {
        towncompute_service::metrics::run_scheduler(scheduler_state).await;
    });

    let listener = TcpListener::bind(&config.bind_addr).await?;
    tracing::info!(addr = %config.bind_addr, "towncompute-service listening");
    axum::serve(listener, build_app(state)).await?;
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
        "TRUNCATE staff_invites, sessions, staff_credentials, encrypted_keys, accounts, \
         guest_ledger, guests, tool_api_keys, usage_receipts, allowance_log, credit_ledger, \
         allowance_decisions, overflow_providers, daily_metrics, people \
         RESTART IDENTITY CASCADE",
    )
    .execute(&pool)
    .await?;
    sqlx::query("UPDATE org_settings SET org_name = 'TownCompute', updated_at = now()")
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
