//! Live check helper for redesign step R1 (not shipped with the service).
//!
//! Usage:
//!   cargo run --example r1_live -- gen-cert
//!   cargo run --example r1_live -- setup
//!   cargo run --example r1_live -- report
//!
//! `setup` creates the throwaway `towncompute_r1` database, applies migrations
//! and makes one staff admin. `gen-cert` writes a self-signed certificate for
//! local names into `C:\dev\phase-logs\r1\certs`.

use std::path::Path;

use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection};

const DB_NAME: &str = "towncompute_r1";
const CERT_DIR: &str = r"C:\dev\phase-logs\r1\certs";

fn base_url() -> String {
    std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL (load .env first)")
}

fn with_db(url: &str, name: &str) -> String {
    let base = url.rsplit_once('/').expect("URL has a /database").0;
    format!("{base}/{name}")
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    match std::env::args().nth(1).as_deref() {
        Some("gen-cert") => gen_cert(),
        Some("setup") => setup().await,
        Some("report") => report().await,
        Some("drop") => drop_db().await,
        other => Err(format!("unknown command {other:?}").into()),
    }
}

fn gen_cert() -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(CERT_DIR)?;
    let params = rcgen::CertificateParams::new(vec![
        "localhost".into(),
        "halo".into(),
        "halo.local".into(),
        "127.0.0.1".into(),
    ])?;
    let key = rcgen::KeyPair::generate()?;
    let cert = params.self_signed(&key)?;
    std::fs::write(Path::new(CERT_DIR).join("cert.pem"), cert.pem())?;
    std::fs::write(Path::new(CERT_DIR).join("key.pem"), key.serialize_pem())?;
    println!("wrote {CERT_DIR}\\cert.pem and key.pem");
    Ok(())
}

async fn setup() -> Result<(), Box<dyn std::error::Error>> {
    let base = base_url();
    let admin_url = with_db(&base, "postgres");
    let mut admin = PgConnection::connect(&admin_url).await?;
    sqlx::query(&format!("DROP DATABASE IF EXISTS {DB_NAME} WITH (FORCE)"))
        .execute(&mut admin)
        .await?;
    sqlx::query(&format!("CREATE DATABASE {DB_NAME}"))
        .execute(&mut admin)
        .await?;
    drop(admin);

    let url = with_db(&base, DB_NAME);
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;

    let password = std::env::var("TOWNCOMPUTE_NEW_STAFF_PASSWORD")
        .unwrap_or_else(|_| "r1 live password".into());
    let id = towncompute_service::auth::create_staff(
        &pool,
        "r1-admin@example.test",
        "R1 Admin",
        &password,
    )
    .await?;
    println!("setup {DB_NAME}; staff admin {id}");
    Ok(())
}

async fn drop_db() -> Result<(), Box<dyn std::error::Error>> {
    let admin_url = with_db(&base_url(), "postgres");
    let mut admin = PgConnection::connect(&admin_url).await?;
    sqlx::query(&format!("DROP DATABASE IF EXISTS {DB_NAME} WITH (FORCE)"))
        .execute(&mut admin)
        .await?;
    println!("dropped {DB_NAME}");
    Ok(())
}

#[allow(clippy::type_complexity)]
async fn report() -> Result<(), Box<dyn std::error::Error>> {
    let url = with_db(&base_url(), DB_NAME);
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await?;
    let rows: Vec<(String, String, String, i32, i32, Option<String>)> = sqlx::query_as(
        "SELECT request_id, model, served_by, tokens_in, tokens_out, x_lucid_routed_via \
         FROM usage_receipts ORDER BY created_at DESC LIMIT 5",
    )
    .fetch_all(&pool)
    .await?;
    for (request_id, model, served_by, tokens_in, tokens_out, routed) in rows {
        println!(
            "request_id={request_id} model={model} served_by={served_by} tokens_in={tokens_in} tokens_out={tokens_out} x_lucid_routed_via={routed:?}"
        );
    }
    Ok(())
}
