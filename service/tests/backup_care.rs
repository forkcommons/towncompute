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
/// Made with `pg_dump` directly: the service's own backup also starts a clean-up.
async fn real_dumps(state: &AppState, _pool: &PgPool, folder: &std::path::Path, names: &[&str]) {
    let made = folder.join("made.tmp");
    let status = std::process::Command::new(pg_tool("pg_dump"))
        .arg("-Fc")
        .arg("-f")
        .arg(&made)
        .arg("-d")
        .arg(state.database_url.as_deref().unwrap())
        .status()
        .expect("pg_dump");
    assert!(status.success());
    for name in names {
        std::fs::copy(&made, folder.join(name)).unwrap();
    }
    std::fs::remove_file(made).unwrap();
}

fn pg_tool(name: &str) -> PathBuf {
    match std::env::var_os("TOWNCOMPUTE_PG_BIN_DIR") {
        Some(dir) => PathBuf::from(dir).join(name),
        None => PathBuf::from(name),
    }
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

const OLDEST: &str = "towncompute-20190101-000000.dump";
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
        wait_for(|| !folder.join(OLD).exists()).await;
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
        for name in [OLD, NEWEST_GOOD] {
            record_good(&pool, name).await;
        }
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
        real_dumps(&state, &pool, &folder, &[OLDEST, OLD, NEWEST_GOOD]).await;
        record_good(&pool, OLDEST).await;
        record_good(&pool, OLD).await;
        backups::clean_old_backups(&pool).await.expect("clean up");
        assert!(!folder.join(OLDEST).exists(), "older ones still go");
        assert!(folder.join(OLD).exists(), "the newest known one stays");
        assert!(folder.join(NEWEST_GOOD).exists(), "the newer one is kept");
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn the_newest_backup_that_can_be_read_is_never_deleted() {
    run(async {
        let (state, pool, folder) = env().await;
        real_dumps(&state, &pool, &folder, &[OLDEST, OLD]).await;
        record_good(&pool, OLDEST).await;
        record_good(&pool, OLD).await;
        // Recorded as good, but the file is damaged.
        std::fs::write(folder.join(NEWEST_GOOD), b"x").unwrap();
        record_good(&pool, NEWEST_GOOD).await;
        backups::clean_old_backups(&pool).await.expect("clean up");
        assert!(!folder.join(OLDEST).exists(), "older ones still go");
        assert!(folder.join(OLD).exists(), "the only readable one is kept");
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_backup_that_was_cut_off_does_not_count_as_readable() {
    run(async {
        let (state, pool, folder) = env().await;
        // Enough data that half a dump still has its whole list of contents.
        sqlx::query(
            "CREATE TABLE filler AS SELECT md5(g::text) x FROM generate_series(1,100000) g",
        )
        .execute(&pool)
        .await
        .unwrap();
        real_dumps(&state, &pool, &folder, &[OLDEST, OLD, NEWEST_GOOD]).await;
        record_good(&pool, OLDEST).await;
        record_good(&pool, OLD).await;
        // The newest file starts well and stops half way.
        let whole = std::fs::read(folder.join(NEWEST_GOOD)).unwrap();
        std::fs::write(folder.join(NEWEST_GOOD), &whole[..whole.len() / 2]).unwrap();
        record_good(&pool, NEWEST_GOOD).await;
        backups::clean_old_backups(&pool).await.expect("clean up");
        assert!(!folder.join(OLDEST).exists(), "older ones still go");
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

const FOREIGN_OLD: &str = "towncompute-20180101-000000.dump";
const FOREIGN_NEW: &str = "towncompute-20200103-000000.dump";

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn files_this_hub_did_not_make_are_neither_deleted_nor_counted() {
    run(async {
        let (state, pool, folder) = env().await;
        // Another hub writes to the same folder. Only OLDEST and OLD are ours.
        real_dumps(
            &state,
            &pool,
            &folder,
            &[FOREIGN_OLD, OLDEST, OLD, FOREIGN_NEW],
        )
        .await;
        record_good(&pool, OLDEST).await;
        record_good(&pool, OLD).await;
        let other = [
            "towncompute-notes.dump",
            "towncompute-20200101-000000.dump.bak",
        ];
        for name in other {
            std::fs::write(folder.join(name), b"x").unwrap();
        }
        backups::clean_old_backups(&pool).await.expect("clean up");
        assert!(!folder.join(OLDEST).exists(), "our older one goes");
        assert!(folder.join(OLD).exists(), "our newest stays");
        for name in [FOREIGN_OLD, FOREIGN_NEW, other[0], other[1]] {
            assert!(folder.join(name).exists(), "{name} stays");
        }
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_name_from_the_future_is_neither_the_newest_nor_deleted() {
    run(async {
        let (state, pool, folder) = env().await;
        let ahead = "towncompute-20990101-000000.dump";
        real_dumps(&state, &pool, &folder, &[OLDEST, OLD, ahead]).await;
        for name in [OLDEST, OLD, ahead] {
            record_good(&pool, name).await;
        }
        backups::clean_old_backups(&pool).await.expect("clean up");
        assert!(!folder.join(OLDEST).exists(), "older ones still go");
        assert!(folder.join(OLD).exists(), "the newest real one is kept");
        assert!(folder.join(ahead).exists(), "the future one is kept");
        std::fs::remove_dir_all(&folder).ok();
    });
}

#[test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
fn a_held_lock_does_not_hold_the_backup_for_ever() {
    run(async {
        let (state, pool, folder) = env().await;
        let mut lock = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE usage_receipts IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *lock)
            .await
            .unwrap();
        let row = tokio::time::timeout(
            Duration::from_secs(30),
            backups::run_backup_within(&state, Duration::from_secs(8)),
        )
        .await
        .expect("the backup gives up")
        .expect("recorded");
        assert!(!row.ok);
        let message = row.message.unwrap_or_default();
        assert!(message.contains("stayed locked"), "{message}");
        lock.rollback().await.unwrap();
        std::fs::remove_dir_all(&folder).ok();
    });
}

/// Stand-ins for `pg_dump` and `pg_restore`, as shell scripts.
#[cfg(unix)]
mod stand_ins {
    use super::*;

    struct Tools {
        dir: PathBuf,
        before: Option<std::ffi::OsString>,
    }

    impl Tools {
        fn new(dump: Option<&str>, restore: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("tc-tools-{}", Uuid::new_v4().simple()));
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(dump) = dump {
                script(&dir, "pg_dump", dump);
                script(&dir, "pg_restore", restore);
            }
            let before = std::env::var_os("TOWNCOMPUTE_PG_BIN_DIR");
            std::env::set_var("TOWNCOMPUTE_PG_BIN_DIR", &dir);
            Self { dir, before }
        }
    }

    impl Drop for Tools {
        fn drop(&mut self) {
            match &self.before {
                Some(value) => std::env::set_var("TOWNCOMPUTE_PG_BIN_DIR", value),
                None => std::env::remove_var("TOWNCOMPUTE_PG_BIN_DIR"),
            }
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    fn script(dir: &std::path::Path, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The path after `-f` is the last argument.
    const WRITES: &str = "for a; do f=$a; done; printf x > \"$f\"";

    async fn backup_within(state: &AppState, stall: u64) -> backups::BackupRow {
        tokio::time::timeout(
            Duration::from_secs(30),
            backups::run_backup_within(state, Duration::from_secs(stall)),
        )
        .await
        .expect("the backup ends")
        .expect("recorded")
    }

    fn files(folder: &std::path::Path) -> usize {
        std::fs::read_dir(folder).unwrap().count()
    }

    #[test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    fn a_dump_that_stops_writing_is_stopped_and_its_part_removed() {
        run(async {
            let (state, _pool, folder) = env().await;
            let _tools = Tools::new(Some(&format!("{WRITES}; exec sleep 60")), "exit 0");
            let row = backup_within(&state, 2).await;
            assert!(!row.ok);
            let message = row.message.unwrap_or_default();
            assert!(message.contains("stopped writing"), "{message}");
            assert_eq!(files(&folder), 0, "no part file is left");
            // The next one can start.
            tokio::time::sleep(Duration::from_millis(1100)).await;
            assert!(!backup_within(&state, 2).await.ok);
            std::fs::remove_dir_all(&folder).ok();
        });
    }

    #[test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    fn a_slow_dump_that_keeps_writing_is_not_stopped() {
        run(async {
            let (state, _pool, folder) = env().await;
            let slow =
                format!("{WRITES}; for i in 1 2 3 4 5 6; do sleep 1; printf x >> \"$f\"; done");
            let _tools = Tools::new(Some(&slow), "exit 0");
            let row = backup_within(&state, 3).await;
            assert!(row.ok, "{}", row.message.unwrap_or_default());
            std::fs::remove_dir_all(&folder).ok();
        });
    }

    async fn status_says(state: &AppState) -> String {
        let report = towncompute_service::health::collect(state).await;
        let part = report
            .parts
            .into_iter()
            .find(|p| p.key == "backups")
            .unwrap();
        format!("{} {}", part.message, part.detail.unwrap_or_default())
    }

    async fn two_old_files(pool: &PgPool, folder: &std::path::Path) {
        for name in [OLD, NEWEST_GOOD] {
            std::fs::write(folder.join(name), b"x").unwrap();
            record_good(pool, name).await;
        }
    }

    async fn clean_within(pool: &PgPool) {
        tokio::time::timeout(
            Duration::from_secs(20),
            backups::clean_old_backups_within(pool, Duration::from_secs(2)),
        )
        .await
        .expect("the clean-up ends")
        .expect("clean up");
    }

    #[test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    fn a_read_check_that_hangs_deletes_nothing_and_staff_are_told() {
        run(async {
            let (state, pool, folder) = env().await;
            two_old_files(&pool, &folder).await;
            {
                let _tools = Tools::new(Some("exit 0"), "exec sleep 60");
                clean_within(&pool).await;
                assert_eq!(files(&folder), 2, "nothing is deleted");
                let said = backups::cleanup_problem(&pool).await.unwrap_or_default();
                assert!(said.contains("took too long"), "{said}");
                let status = status_says(&state).await;
                assert!(
                    status.contains("Old backups are not cleaned up"),
                    "{status}"
                );
                // What the line already warned about is still said.
                assert!(status.contains("turned off"), "{status}");
            }
            // A clean-up of the old folder that ends after the change must not
            // bring its warning to the new one.
            let folder_is = "UPDATE org_settings SET backup_folder = $1";
            let other = folder.join("moved").display().to_string();
            sqlx::query(folder_is)
                .bind(&other)
                .execute(&pool)
                .await
                .unwrap();
            assert_eq!(backups::cleanup_problem(&pool).await, None, "other folder");
            let back = folder.display().to_string();
            sqlx::query(folder_is)
                .bind(&back)
                .execute(&pool)
                .await
                .unwrap();
            // Another folder: what was said about the old one no longer holds.
            let elsewhere = backups::BackupSettings {
                folder: Some(folder.join("elsewhere").display().to_string()),
                keep_days: 14,
                daily_time: "00:00".into(),
                enabled: false,
            };
            let saved = backups::settings(&pool).await.unwrap();
            backups::save_settings(&pool, &saved).await.unwrap();
            assert!(
                backups::cleanup_problem(&pool).await.is_some(),
                "same folder"
            );
            backups::save_settings(&pool, &elsewhere).await.unwrap();
            assert_eq!(
                backups::cleanup_problem(&pool).await,
                None,
                "folder changed"
            );
            backups::save_settings(&pool, &saved).await.unwrap();
            // The next clean-up that works takes the message away.
            let _tools = Tools::new(Some("exit 0"), "exit 0");
            clean_within(&pool).await;
            assert_eq!(backups::cleanup_problem(&pool).await, None);
            assert_eq!(files(&folder), 1);
            std::fs::remove_dir_all(&folder).ok();
        });
    }

    #[test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    fn missing_tools_are_said_and_not_passed_over() {
        run(async {
            let (_state, pool, folder) = env().await;
            two_old_files(&pool, &folder).await;
            let _tools = Tools::new(None, "");
            clean_within(&pool).await;
            assert_eq!(files(&folder), 2);
            let said = backups::cleanup_problem(&pool).await.unwrap_or_default();
            assert!(said.contains("not found"), "{said}");
            std::fs::remove_dir_all(&folder).ok();
        });
    }

    #[test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    fn with_nothing_past_the_limit_no_backup_is_read() {
        run(async {
            let (_state, pool, folder) = env().await;
            let recent = chrono::Local::now().format("towncompute-%Y%m%d-%H%M%S.dump");
            let recent = recent.to_string();
            std::fs::write(folder.join(&recent), b"x").unwrap();
            record_good(&pool, &recent).await;
            let marker = folder.join("was-read");
            let _tools = Tools::new(Some("exit 0"), &format!("touch {}", marker.display()));
            clean_within(&pool).await;
            assert!(!marker.exists(), "pg_restore was not run");
            std::fs::remove_dir_all(&folder).ok();
        });
    }

    #[test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    fn back_up_now_does_not_wait_for_the_clean_up() {
        run(async {
            let (state, pool, folder) = env().await;
            std::fs::write(folder.join(OLD), b"x").unwrap();
            record_good(&pool, OLD).await;
            let _tools = Tools::new(Some(WRITES), "exec sleep 8");
            let row = tokio::time::timeout(Duration::from_secs(5), backups::run_backup(&state))
                .await
                .expect("the backup does not wait")
                .expect("backup");
            assert!(row.ok);
            std::fs::remove_dir_all(&folder).ok();
        });
    }
}
