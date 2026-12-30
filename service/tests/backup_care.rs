//! Clean-up of old backups and of left-over backup-check databases. Its own
//! test binary, run one test at a time, because the clean-up looks at the whole
//! database server. Needs Postgres at `TEST_DATABASE_URL` and the PostgreSQL
//! tools on PATH or in `TOWNCOMPUTE_PG_BIN_DIR`.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use sqlx::PgPool;
use towncompute_service::{backups, AppState};
use uuid::Uuid;

static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn run<F: std::future::Future<Output = ()> + Send + 'static>(test: F) {
    common::runtime().block_on(async {
        let _one = ONE.lock().await;
        common::runtime().spawn(test).await.expect("test");
    });
}

async fn env() -> (AppState, PgPool, PathBuf) {
    dotenvy::dotenv().ok();
    let test_url = common::env_var("TEST_DATABASE_URL");
    let (_, url) = common::fresh_database(&test_url).await;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .expect("test database");
    let folder = std::env::temp_dir().join(format!("tc-backup-care-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&folder).unwrap();
    sqlx::query(
        "UPDATE org_settings SET backup_folder = $1, backup_keep_days = 14, \
         backup_daily_time = '00:00', backup_enabled = false",
    )
    .bind(folder.to_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let mut state = common::state(&pool, "http://127.0.0.1:1/v1");
    state.database_url = Some(url);
    (state, pool, folder)
}

async fn databases(pool: &PgPool, pattern: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT datname::text FROM pg_database WHERE datname ~ $1 ORDER BY 1")
        .bind(pattern)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn wait_for(mut done: impl FnMut() -> bool) {
    for _ in 0..100 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Put a real dump under each of `names`, as if it had been made long ago.
async fn real_dumps(state: &AppState, pool: &PgPool, folder: &std::path::Path, names: &[&str]) {
    let row = backups::run_backup(state).await.expect("backup");
    assert!(row.ok, "{}", row.message.unwrap_or_default());
    let made = folder.join(&row.file_name);
    for name in names {
        std::fs::copy(&made, folder.join(name)).unwrap();
    }
    std::fs::remove_file(made).unwrap();
    sqlx::query("DELETE FROM backups")
        .execute(pool)
        .await
        .unwrap();
}

async fn record_good(pool: &PgPool, name: &str) {
    sqlx::query(
        "INSERT INTO backups (file_name, started_at, finished_at, ok) \
         VALUES ($1, to_timestamp(substr($1, 13, 15), 'YYYYMMDD-HH24MISS'), now(), true)",
    )
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
}

const OLD: &str = "towncompute-20200101-000000.dump";
const NEWEST_GOOD: &str = "towncompute-20200102-000000.dump";

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn old_backups_go_after_a_failed_backup_but_the_newest_good_one_stays() {
    run(async {
        let (mut state, pool, folder) = env().await;
        real_dumps(&state, &pool, &folder, &[OLD, NEWEST_GOOD]).await;
        for name in [OLD, NEWEST_GOOD] {
            record_good(&pool, name).await;
        }
        state.database_url = Some(common::with_database(
            state.database_url.as_deref().unwrap(),
            "tc_no_such_database",
        ));
        let row = backups::run_backup(&state).await.expect("recorded");
        assert!(!row.ok, "the backup was meant to fail");
        assert!(!folder.join(OLD).exists(), "old one cleaned up");
        assert!(folder.join(NEWEST_GOOD).exists(), "newest good one kept");
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn the_scheduled_clean_up_runs_with_nightly_backups_off() {
    run(async {
        let (state, pool, folder) = env().await;
        real_dumps(&state, &pool, &folder, &[OLD, NEWEST_GOOD]).await;
        record_good(&pool, NEWEST_GOOD).await;
        let scheduler = tokio::spawn(backups::run_scheduler(state));
        wait_for(|| !folder.join(OLD).exists()).await;
        scheduler.abort();
        assert!(!folder.join(OLD).exists(), "old one cleaned up");
        assert!(folder.join(NEWEST_GOOD).exists(), "newest good one kept");
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn after_a_restore_the_newer_backups_are_kept() {
    run(async {
        let (state, pool, folder) = env().await;
        // The restored database only knows the older backup: the newer file's
        // own row was still unfinished when it was dumped.
        real_dumps(&state, &pool, &folder, &[OLD, NEWEST_GOOD]).await;
        record_good(&pool, OLD).await;
        backups::clean_old_backups(&pool).await.expect("clean up");
        assert!(folder.join(NEWEST_GOOD).exists(), "the newer one is kept");
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn the_newest_backup_that_can_be_read_is_never_deleted() {
    run(async {
        let (state, pool, folder) = env().await;
        real_dumps(&state, &pool, &folder, &[OLD]).await;
        // Recorded as good, but the file is damaged.
        std::fs::write(folder.join(NEWEST_GOOD), b"x").unwrap();
        record_good(&pool, NEWEST_GOOD).await;
        backups::clean_old_backups(&pool).await.expect("clean up");
        assert!(folder.join(OLD).exists(), "the only readable one is kept");
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_backup_that_was_cut_off_does_not_count_as_readable() {
    run(async {
        let (state, pool, folder) = env().await;
        real_dumps(&state, &pool, &folder, &[OLD, NEWEST_GOOD]).await;
        // The newest file starts well and stops half way.
        let whole = std::fs::read(folder.join(NEWEST_GOOD)).unwrap();
        std::fs::write(folder.join(NEWEST_GOOD), &whole[..whole.len() / 2]).unwrap();
        record_good(&pool, NEWEST_GOOD).await;
        backups::clean_old_backups(&pool).await.expect("clean up");
        assert!(folder.join(OLD).exists(), "the only whole one is kept");
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn left_over_check_databases_are_dropped_at_start() {
    run(async {
        let (state, pool, folder) = env().await;
        let tag = &Uuid::new_v4().simple().to_string()[..12];
        let left = format!("towncompute_restore_check_{tag}");
        let other = format!("towncompute_restore_check_keep{}", &tag[..6]);
        for name in [&left, &other] {
            sqlx::raw_sql(&format!("CREATE DATABASE {name}"))
                .execute(&pool)
                .await
                .unwrap();
        }
        let scheduler = tokio::spawn(backups::run_scheduler(state));
        for _ in 0..100 {
            if databases(&pool, &left).await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        scheduler.abort();
        let left_now = databases(&pool, &left).await;
        let other_now = databases(&pool, &other).await;
        for name in [&left, &other] {
            sqlx::raw_sql(&format!("DROP DATABASE IF EXISTS {name}"))
                .execute(&pool)
                .await
                .unwrap();
        }
        assert!(left_now.is_empty(), "the left-over one is gone");
        assert_eq!(other_now.len(), 1, "another name is not touched");
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_check_that_is_given_up_on_still_drops_its_database() {
    run(async {
        const CHECKS: &str = "^towncompute_restore_check_[0-9a-f]{12}$";
        let (state, pool, folder) = env().await;
        let row = backups::run_backup(&state).await.expect("backup");
        assert!(row.ok, "{:?}", row.message);
        let before = databases(&pool, CHECKS).await;
        let check = {
            let state = state.clone();
            tokio::spawn(async move { backups::check_backup(&state, row.id).await })
        };
        // Give up as soon as the throwaway database exists, as a closed
        // browser does.
        while databases(&pool, CHECKS).await == before && !check.is_finished() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            !check.is_finished(),
            "the check ended before it was given up on"
        );
        check.abort();
        let mut now = databases(&pool, CHECKS).await;
        for _ in 0..300 {
            if now == before {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            now = databases(&pool, CHECKS).await;
        }
        for name in now.iter().filter(|name| !before.contains(name)) {
            sqlx::raw_sql(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
                .execute(&pool)
                .await
                .ok();
        }
        assert_eq!(now, before, "no copy of the database is left behind");
        std::fs::remove_dir_all(&folder).ok();
    });
}
