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
    };

    let listener = TcpListener::bind(&config.bind_addr).await?;
    tracing::info!(addr = %config.bind_addr, "towncompute-service listening");
    axum::serve(listener, build_app(state)).await?;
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
