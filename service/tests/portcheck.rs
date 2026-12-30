//! The service follows the LUCID port the installer picked.
//!
//! The installer starts LUCID on a free port and passes that URL in
//! `TOWNCOMPUTE_LUCID_URL`. A fresh database still holds the old default, so on
//! start the service must replace it. A URL a staff member saved is kept.

mod common;

use common::{env_var, fresh_database};
use sqlx::PgPool;

const OLD_DEFAULT: &str = "http://127.0.0.1:11435/v1";
const INSTALLER_PORT: &str = "http://127.0.0.1:11436/v1";
const CUSTOM: &str = "http://127.0.0.1:9000/v1";

async fn saved_url(pool: &PgPool) -> String {
    sqlx::query_scalar("SELECT lucid_base_url FROM org_settings WHERE id")
        .fetch_one(pool)
        .await
        .expect("read lucid_base_url")
}

async fn test_pool() -> PgPool {
    dotenvy::dotenv().ok();
    std::env::set_var("TC_TEST_DB_PREFIX", "towncompute_test_portcheck");
    let test_url = env_var("TEST_DATABASE_URL");
    let (pool, _url) = fresh_database(&test_url).await;
    pool
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn the_default_is_replaced_with_the_installer_port() {
    let pool = test_pool().await;
    assert_eq!(saved_url(&pool).await, OLD_DEFAULT, "migration default");

    let changed = towncompute_service::adopt_installer_lucid_url(&pool, INSTALLER_PORT)
        .await
        .expect("adopt installer URL");

    assert!(changed, "the old default is replaced");
    assert_eq!(saved_url(&pool).await, INSTALLER_PORT);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_empty_saved_value_is_filled_in() {
    let pool = test_pool().await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = '' WHERE id")
        .execute(&pool)
        .await
        .expect("empty the saved URL");

    let changed = towncompute_service::adopt_installer_lucid_url(&pool, INSTALLER_PORT)
        .await
        .expect("adopt installer URL");

    assert!(changed, "an empty value is filled in");
    assert_eq!(saved_url(&pool).await, INSTALLER_PORT);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_staff_chosen_url_is_kept() {
    let pool = test_pool().await;
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(CUSTOM)
        .execute(&pool)
        .await
        .expect("save a custom URL");

    let changed = towncompute_service::adopt_installer_lucid_url(&pool, INSTALLER_PORT)
        .await
        .expect("adopt installer URL");

    assert!(!changed, "a custom URL is left alone");
    assert_eq!(saved_url(&pool).await, CUSTOM);
}
