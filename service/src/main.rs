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
    };

    let listener = TcpListener::bind(&config.bind_addr).await?;
    tracing::info!(addr = %config.bind_addr, "towncompute-service listening");
    axum::serve(listener, build_app(state)).await?;
    Ok(())
}
