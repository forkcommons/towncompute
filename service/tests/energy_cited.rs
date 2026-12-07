//! The energy estimate is cited (later-list item 33): migration 0032 replaces
//! the placeholder factor with the published figure, and a factor an admin
//! already changed is kept.

mod common;

use sqlx::PgPool;

const MIGRATION: &str = include_str!("../migrations/0032_energy_factor_cited.sql");

async fn pool() -> PgPool {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (pool, _url) = common::fresh_database(&test_url).await;
    pool
}

async fn factor(pool: &PgPool) -> (f64, String, chrono::NaiveDate) {
    sqlx::query_as(
        "SELECT wh_per_1k_output_tokens::float8, source_url, as_of \
         FROM energy_factors WHERE model_pattern = '*'",
    )
    .fetch_one(pool)
    .await
    .expect("energy factor row")
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn placeholder_factor_becomes_the_cited_figure() {
    let pool = pool().await;
    sqlx::query(
        "UPDATE energy_factors \
         SET wh_per_1k_output_tokens = 0.3, \
             source_url = 'placeholder, needs review', as_of = CURRENT_DATE \
         WHERE model_pattern = '*'",
    )
    .execute(&pool)
    .await
    .expect("restore the placeholder row");

    sqlx::raw_sql(MIGRATION)
        .execute(&pool)
        .await
        .expect("migration 0032 runs");

    let (value, source_url, as_of) = factor(&pool).await;
    assert!((value - 0.525).abs() < 1e-9, "factor {value}");
    assert_eq!(source_url, "https://arxiv.org/abs/2407.16893");
    let today: chrono::NaiveDate = sqlx::query_scalar("SELECT CURRENT_DATE")
        .fetch_one(&pool)
        .await
        .expect("database date");
    assert_eq!(as_of, today, "the adoption date is recorded");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_factor_an_admin_changed_is_kept() {
    let pool = pool().await;
    sqlx::query(
        "UPDATE energy_factors \
         SET wh_per_1k_output_tokens = 0.9, source_url = 'https://example.org/admin' \
         WHERE model_pattern = '*'",
    )
    .execute(&pool)
    .await
    .expect("admin-set factor");

    sqlx::raw_sql(MIGRATION)
        .execute(&pool)
        .await
        .expect("migration 0032 runs");

    let (value, source_url, _as_of) = factor(&pool).await;
    assert!((value - 0.9).abs() < 1e-9, "factor {value}");
    assert_eq!(source_url, "https://example.org/admin", "admin source kept");
}
