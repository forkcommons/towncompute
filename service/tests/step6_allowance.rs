//! Plan step 6: the allowance engine (updated for the R1 router).
//!
//! Spend now comes from the service's own `usage_receipts`, not a gateway.

mod common;

mod allowance {
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicI64, Ordering};

    use chrono::{Datelike, Duration, NaiveDate, Utc};
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use sqlx::PgPool;
    use towncompute_service::allowance::{
        evaluate, evaluate_account, period_start_for, record_topup, AccountState, AllowanceError,
        DbSpendSource, DecisionKind, OffsetDateTime, Settings, SpendError, SpendSource,
    };
    use uuid::Uuid;

    // ---------------------------------------------------------------- pure ----

    fn at(year: i32, month: u32, day: u32) -> OffsetDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .expect("valid date")
            .and_hms_opt(12, 0, 0)
            .expect("valid time")
            .and_utc()
            .fixed_offset()
    }

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).expect("valid date")
    }

    fn settings(mode: &str, monthly_cents: i64) -> Settings {
        Settings {
            monthly_allowance_cents: monthly_cents,
            mode: mode.into(),
            reminder_at_pct: 80,
            grace_days: 3,
        }
    }

    fn state(join_day: u32) -> AccountState {
        AccountState {
            join_day,
            last_period_start: None,
            allowance_cents: 0,
            topup_cents: 0,
            spend_cents: 0,
            reminder_sent_period: None,
            grace_started_at: None,
        }
    }

    #[test]
    fn renews_on_join_day() {
        let policy = settings("report_only", 1000);
        let decision = evaluate(state(15), &policy, at(2026, 3, 10));
        assert_eq!(decision.period_start, date(2026, 2, 15));
        assert!(decision.renewed, "a new period starts");
        assert_eq!(decision.allowance_cents, 1000);
        assert!(decision.events.contains(&DecisionKind::Renewed));

        let decision = evaluate(state(15), &policy, at(2026, 3, 15));
        assert_eq!(decision.period_start, date(2026, 3, 15));
        assert!(decision.renewed);

        let same_period = AccountState {
            last_period_start: Some(date(2026, 3, 15)),
            allowance_cents: 1000,
            ..state(15)
        };
        let decision = evaluate(same_period, &policy, at(2026, 3, 20));
        assert!(!decision.renewed, "already renewed this period");
        assert_eq!(decision.allowance_cents, 1000);
        assert!(!decision.events.contains(&DecisionKind::Renewed));
    }

    #[test]
    fn renews_on_short_month_last_day() {
        let policy = settings("report_only", 1000);
        let decision = evaluate(state(31), &policy, at(2026, 2, 27));
        assert_eq!(decision.period_start, date(2026, 1, 31));

        let decision = evaluate(state(31), &policy, at(2026, 2, 28));
        assert_eq!(decision.period_start, date(2026, 2, 28));
        assert!(decision.renewed);
    }

    #[test]
    fn topup_adds_balance_and_carries_over() {
        let policy = settings("report_only", 1000);
        let with_topup = AccountState {
            last_period_start: Some(date(2026, 3, 15)),
            allowance_cents: 1000,
            topup_cents: 500,
            spend_cents: 200,
            ..state(15)
        };
        let decision = evaluate(with_topup, &policy, at(2026, 3, 20));
        assert_eq!(decision.balance_cents, 1300, "allowance + top-up - spend");
        assert_eq!(decision.topup_cents, 500);
        assert!(decision.allowed);
    }

    #[test]
    fn allowance_does_not_carry_over() {
        let policy = settings("report_only", 700);
        let old_period = AccountState {
            last_period_start: Some(date(2026, 2, 15)),
            allowance_cents: 1000,
            ..state(15)
        };
        let decision = evaluate(old_period, &policy, at(2026, 3, 15));
        assert!(decision.renewed);
        assert_eq!(decision.allowance_cents, 700);
        assert_eq!(decision.balance_cents, 700);
    }

    #[test]
    fn reminder_once_per_period() {
        let policy = settings("report_only", 1000);
        let used = AccountState {
            last_period_start: Some(date(2026, 3, 15)),
            allowance_cents: 1000,
            spend_cents: 800,
            ..state(15)
        };
        let first = evaluate(used.clone(), &policy, at(2026, 3, 20));
        assert!(first.events.contains(&DecisionKind::ReminderSent));
        assert!(first.reminder_sent);
        assert_eq!(first.reminder_sent_period, Some(date(2026, 3, 15)));

        let already = AccountState {
            reminder_sent_period: Some(date(2026, 3, 15)),
            ..used
        };
        let second = evaluate(already, &policy, at(2026, 3, 21));
        assert!(!second.events.contains(&DecisionKind::ReminderSent));
        assert!(second.reminder_sent);
    }

    #[test]
    fn grace_starts_at_zero_balance() {
        let policy = settings("report_only", 1000);
        let now = at(2026, 3, 20);
        let broke = AccountState {
            last_period_start: Some(date(2026, 3, 15)),
            allowance_cents: 1000,
            spend_cents: 1000,
            ..state(15)
        };
        let decision = evaluate(broke, &policy, now);
        assert_eq!(decision.balance_cents, 0);
        assert!(decision.grace_started);
        assert!(decision.events.contains(&DecisionKind::GraceStarted));
        assert_eq!(decision.next_grace_started_at, Some(now));
        assert!(decision.allowed, "zero balance still gets a grace period");
    }

    #[test]
    fn cutoff_after_grace_in_enforce() {
        let policy = settings("enforce", 1000);
        let now = at(2026, 3, 20);
        let broke = AccountState {
            last_period_start: Some(date(2026, 3, 15)),
            allowance_cents: 1000,
            spend_cents: 1500,
            grace_started_at: Some(now - Duration::days(4)),
            ..state(15)
        };
        let decision = evaluate(broke, &policy, now);
        assert_eq!(decision.balance_cents, -500);
        assert!(!decision.allowed, "enforce mode cuts off after grace");
        assert!(decision.events.contains(&DecisionKind::Cutoff));
        assert!(!decision.events.contains(&DecisionKind::WouldBlock));
    }

    #[test]
    fn report_only_never_blocks_logs_would_block() {
        let policy = settings("report_only", 1000);
        let now = at(2026, 3, 20);
        let broke = AccountState {
            last_period_start: Some(date(2026, 3, 15)),
            allowance_cents: 1000,
            spend_cents: 1500,
            grace_started_at: Some(now - Duration::days(4)),
            ..state(15)
        };
        let decision = evaluate(broke, &policy, now);
        assert!(decision.allowed, "report-only never blocks");
        assert!(decision.events.contains(&DecisionKind::WouldBlock));
        assert!(!decision.events.contains(&DecisionKind::Cutoff));
    }

    #[test]
    fn topup_clears_grace() {
        let policy = settings("enforce", 1000);
        let now = at(2026, 3, 20);
        let recovering = AccountState {
            last_period_start: Some(date(2026, 3, 15)),
            allowance_cents: 1000,
            spend_cents: 500,
            grace_started_at: Some(now - Duration::days(1)),
            ..state(15)
        };
        let decision = evaluate(recovering, &policy, now);
        assert!(decision.balance_cents > 0);
        assert!(decision.grace_cleared, "positive balance clears grace");
        assert_eq!(decision.next_grace_started_at, None);
        assert!(decision.allowed);
    }

    /// Item 30: a zero monthly allowance with zero top-up means no limit, even
    /// once spend goes past any old limit and long after grace would have run
    /// out.
    #[test]
    fn zero_allowance_and_zero_topup_is_unlimited() {
        let policy = settings("enforce", 0);
        let now = at(2026, 3, 20);
        let spent = AccountState {
            last_period_start: Some(date(2026, 3, 15)),
            allowance_cents: 0,
            topup_cents: 0,
            spend_cents: 5000,
            ..state(15)
        };

        let decision = evaluate(spent.clone(), &policy, now);
        assert!(decision.unlimited);
        assert!(decision.allowed, "no limit never blocks");
        assert!(!decision.grace_started, "no grace for a no-limit org");
        assert!(!decision.events.contains(&DecisionKind::GraceStarted));
        assert!(!decision.events.contains(&DecisionKind::Cutoff));
        assert!(!decision.events.contains(&DecisionKind::ReminderSent));
        assert_eq!(decision.next_grace_started_at, None);

        // A grace period left over from an earlier allowance is cleared, and
        // the cutoff still never happens however long it has been running.
        let lingering = AccountState {
            grace_started_at: Some(now - Duration::days(30)),
            ..spent
        };
        let decision = evaluate(lingering, &policy, now);
        assert!(decision.unlimited);
        assert!(decision.allowed);
        assert!(decision.grace_cleared);
        assert_eq!(decision.next_grace_started_at, None);
        assert!(!decision.events.contains(&DecisionKind::Cutoff));

        // Renewing into a zero allowance is unlimited too.
        let new_period = AccountState {
            last_period_start: None,
            allowance_cents: 0,
            topup_cents: 0,
            spend_cents: 5000,
            ..state(15)
        };
        let decision = evaluate(new_period, &policy, now);
        assert!(decision.renewed);
        assert!(decision.unlimited);
        assert!(decision.allowed);
        assert!(!decision.events.contains(&DecisionKind::GraceStarted));
    }

    /// A zero allowance is only unlimited when there is no credit either: any
    /// top-up brings the normal grace-then-cutoff rules back.
    #[test]
    fn zero_allowance_with_topup_still_limits() {
        let policy = settings("enforce", 0);
        let now = at(2026, 3, 20);
        let broke = AccountState {
            last_period_start: Some(date(2026, 3, 15)),
            allowance_cents: 0,
            topup_cents: 100,
            spend_cents: 200,
            grace_started_at: Some(now - Duration::days(4)),
            ..state(15)
        };
        let decision = evaluate(broke, &policy, now);
        assert!(!decision.unlimited);
        assert!(!decision.allowed, "a top-up keeps the limit in force");
        assert!(decision.events.contains(&DecisionKind::Cutoff));
    }

    // ------------------------------------------------------------ database ----

    struct FakeSpend {
        spend: AtomicI64,
    }

    impl FakeSpend {
        fn new(spend: i64) -> Self {
            Self {
                spend: AtomicI64::new(spend),
            }
        }

        fn set(&self, spend: i64) {
            self.spend.store(spend, Ordering::SeqCst);
        }
    }

    impl SpendSource for FakeSpend {
        async fn spend_cents(
            &self,
            _conn: &mut sqlx::PgConnection,
            _account_id: Uuid,
            _period_start: NaiveDate,
            _now: OffsetDateTime,
        ) -> Result<i64, SpendError> {
            Ok(self.spend.load(Ordering::SeqCst))
        }
    }

    struct TestEnv {
        addr: SocketAddr,
        db_url: String,
        lucid: crate::common::FakeProvider,
    }

    static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
    static SETTINGS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn test_env() -> &'static TestEnv {
        ENV.get_or_init(|| async {
            crate::common::runtime()
                .spawn(init())
                .await
                .expect("test environment initialized")
        })
        .await
    }

    async fn init() -> TestEnv {
        dotenvy::dotenv().ok();
        let test_url = crate::common::env_var("TEST_DATABASE_URL");
        let (pool, db_url) = crate::common::fresh_database(&test_url).await;
        let lucid = crate::common::fake_provider(crate::common::Reply::chat_reply("hello")).await;
        sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
            .bind(lucid.url())
            .execute(&pool)
            .await
            .expect("point lucid at the fake");
        let addr = crate::common::serve(crate::common::state(&pool, &lucid.url())).await;
        TestEnv {
            addr,
            db_url,
            lucid,
        }
    }

    async fn test_pool(env: &TestEnv) -> PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect(&env.db_url)
            .await
            .expect("connect to towncompute_test")
    }

    async fn set_settings(pool: &PgPool, mode: &str, monthly_cents: i64, grace_days: i32) {
        sqlx::query(
            "UPDATE org_settings SET monthly_allowance_cents = $1, mode = $2, \
             reminder_at_pct = 80, grace_days = $3, updated_at = now()",
        )
        .bind(monthly_cents)
        .bind(mode)
        .bind(grace_days)
        .execute(pool)
        .await
        .expect("update org_settings");
    }

    async fn seed_member(pool: &PgPool) -> (Uuid, String) {
        let email = format!("member-{}@example.test", Uuid::new_v4());
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO people (display_name, email, role) VALUES ('Member', $1, 'member') \
             RETURNING id",
        )
        .bind(&email)
        .fetch_one(pool)
        .await
        .expect("insert member");
        sqlx::query(
            "UPDATE people SET notice_accepted_version =                  (SELECT member_notice_version FROM org_settings WHERE id),                  notice_accepted_at = now() WHERE id = $1",
        )
        .bind(id)
        .execute(pool)
        .await
        .expect("accept notice");
        (id, email)
    }

    async fn decisions_for(pool: &PgPool, account_id: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT kind FROM allowance_decisions WHERE account_id = $1 ORDER BY decided_at, kind",
        )
        .bind(account_id)
        .fetch_all(pool)
        .await
        .expect("read allowance_decisions")
    }

    #[tokio::test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    async fn every_decision_logged() {
        let _lock = SETTINGS_LOCK.lock().await;
        let env = test_env().await;
        let pool = test_pool(env).await;
        set_settings(&pool, "report_only", 1000, 3).await;

        let (person_id, _email) = seed_member(&pool).await;
        let now = Utc::now().fixed_offset();
        // Join 10 days ago so the next period start is weeks ahead: the
        // evaluations below (up to now + 4 days) never cross a period start.
        let joined = now - Duration::days(10);
        let account_id: Uuid = sqlx::query_scalar(
            "INSERT INTO accounts (person_id, kind, status, created_at) \
             VALUES ($1, 'member', 'active', $2) RETURNING id",
        )
        .bind(person_id)
        .bind(joined)
        .fetch_one(&pool)
        .await
        .expect("insert account");

        let source = FakeSpend::new(100);

        let decision =
            towncompute_service::allowance::evaluate_account(&pool, &source, account_id, now)
                .await
                .expect("evaluate renewal");
        assert!(decision.renewed);
        assert!(decision.allowed);

        let grace_time = now + Duration::minutes(1);
        source.set(2000);
        let decision = towncompute_service::allowance::evaluate_account(
            &pool, &source, account_id, grace_time,
        )
        .await
        .expect("evaluate grace");
        assert!(decision.grace_started);
        assert!(decision.events.contains(&DecisionKind::GraceStarted));

        let after_grace = grace_time + Duration::days(4);
        let decision = towncompute_service::allowance::evaluate_account(
            &pool,
            &source,
            account_id,
            after_grace,
        )
        .await
        .expect("evaluate would_block");
        assert!(decision.allowed);
        assert!(decision.events.contains(&DecisionKind::WouldBlock));

        record_topup(
            &pool,
            &source,
            account_id,
            500,
            after_grace + Duration::minutes(1),
        )
        .await
        .expect("record top-up");

        let kinds = decisions_for(&pool, account_id).await;
        for expected in ["renewed", "grace_started", "would_block", "topped_up"] {
            assert!(
                kinds.iter().any(|kind| kind == expected),
                "decision {expected} logged; saw {kinds:?}"
            );
        }
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM allowance_decisions WHERE account_id = $1 \
             AND detail->>'balance_cents' IS NOT NULL",
        )
        .bind(account_id)
        .fetch_one(&pool)
        .await
        .expect("count detailed decisions");
        assert!(rows >= 3, "decisions carry a detail payload");
    }

    #[tokio::test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    async fn injector_returns_402_on_cutoff_in_enforce() {
        let _lock = SETTINGS_LOCK.lock().await;
        let env = test_env().await;
        let pool = test_pool(env).await;
        set_settings(&pool, "enforce", 100, 3).await;
        env.lucid
            .set_reply(crate::common::Reply::chat_reply("should not happen"));
        env.lucid.clear();

        let (person_id, _email) = seed_member(&pool).await;
        let now = Utc::now().fixed_offset();
        let join_day = now.day();
        let period_start = period_start_for(join_day, now);
        let account_id: Uuid = sqlx::query_scalar(
            "INSERT INTO accounts (person_id, kind, status, created_at, grace_started_at) \
             VALUES ($1, 'member', 'active', $2, $3) RETURNING id",
        )
        .bind(person_id)
        .bind(now)
        .bind(now - Duration::days(10))
        .fetch_one(&pool)
        .await
        .expect("insert account");

        sqlx::query(
            "INSERT INTO allowance_log (account_id, period_start, amount_cents, reason) \
             VALUES ($1, $2, 100, 'monthly')",
        )
        .bind(account_id)
        .bind(period_start)
        .execute(&pool)
        .await
        .expect("insert allowance");

        sqlx::query(
            "INSERT INTO usage_receipts (account_id, request_id, model, spend_cents, served_by) \
             VALUES ($1, $2, 'phi4-mini:latest', 500, 'lucid')",
        )
        .bind(account_id)
        .bind(format!("spend-{}", Uuid::new_v4()))
        .execute(&pool)
        .await
        .expect("insert spend");

        let key = format!("tc_{}", Uuid::new_v4());
        let hash: String = Sha256::digest(key.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        sqlx::query("INSERT INTO tool_api_keys (person_id, key_hash, last4) VALUES ($1, $2, $3)")
            .bind(person_id)
            .bind(hash)
            .bind(&key[key.len() - 4..])
            .execute(&pool)
            .await
            .expect("insert tool key");

        let marker = format!("marker-{}", Uuid::new_v4());
        let response = reqwest::Client::new()
            .post(format!("http://{}/v1/chat/completions", env.addr))
            .bearer_auth(&key)
            .json(&json!({
                "model": "phi4-mini:latest",
                "messages": [{ "role": "user", "content": marker }],
            }))
            .send()
            .await
            .expect("POST /v1/chat/completions");
        let status = response.status();
        let body = response.text().await.expect("cutoff body");
        assert_eq!(status, 402, "cutoff answers 402: {body}");
        assert!(body.contains("allowance"), "reason is explained: {body}");
        assert_eq!(
            env.lucid.chat_count(),
            0,
            "a cut-off request is not forwarded"
        );

        let kinds = decisions_for(&pool, account_id).await;
        assert!(
            kinds.iter().any(|kind| kind == "cutoff"),
            "cutoff decision logged: {kinds:?}"
        );
    }

    /// COR-1: a top-up is credit, not a fresh monthly grant. Spend past a
    /// completed period's allowance draws it down once.
    #[tokio::test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    async fn topup_credit_is_consumed_by_overage_once() {
        let _lock = SETTINGS_LOCK.lock().await;
        let env = test_env().await;
        let pool = test_pool(env).await;
        set_settings(&pool, "report_only", 1000, 3).await;

        let (person_id, _email) = seed_member(&pool).await;
        let account_id: Uuid = sqlx::query_scalar(
            "INSERT INTO accounts (person_id, kind, status, created_at) \
             VALUES ($1, 'member', 'active', '2026-01-15T12:00:00Z') RETURNING id",
        )
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("insert account");

        // $5 added on 1 February; February allowance $10, spend $15 on 20 Feb.
        sqlx::query(
            "INSERT INTO credit_ledger (account_id, delta_cents, reason, created_at) \
             VALUES ($1, 500, 'topup', '2026-02-01T10:00:00Z')",
        )
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("top-up");
        sqlx::query(
            "INSERT INTO allowance_log (account_id, period_start, amount_cents, reason) \
             VALUES ($1, '2026-02-15', 1000, 'monthly')",
        )
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("allowance row");
        sqlx::query(
            "INSERT INTO usage_receipts (account_id, request_id, model, spend_cents, created_at) \
             VALUES ($1, $2, 'm', 1500, '2026-02-20T12:00:00Z')",
        )
        .bind(account_id)
        .bind(format!("r-{}", Uuid::new_v4()))
        .execute(&pool)
        .await
        .expect("receipt");

        let source = DbSpendSource::new(pool.clone());
        // March period: the $10 February overage consumed the whole top-up.
        let decision = evaluate_account(&pool, &source, account_id, at(2026, 3, 20))
            .await
            .expect("evaluate March");
        assert_eq!(decision.topup_cents, 0, "the top-up was used in February");
        assert_eq!(decision.spend_cents, 0, "March has no spend yet");
        assert_eq!(decision.balance_cents, 1000, "only the March allowance");

        // And it does not come back in April either.
        let credit = towncompute_service::allowance::topup_credit(
            &pool,
            account_id,
            15,
            date(2026, 4, 15),
            1000,
        )
        .await
        .expect("top-up credit");
        assert_eq!(credit, 0, "one top-up is not granted again");
    }

    /// COR-4: a spend lookup failure is an error, never a free chat.
    #[tokio::test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    async fn failed_spend_lookup_fails_closed() {
        let _lock = SETTINGS_LOCK.lock().await;
        let env = test_env().await;
        let pool = test_pool(env).await;
        set_settings(&pool, "enforce", 1000, 0).await;
        let (person_id, _email) = seed_member(&pool).await;
        let account_id: Uuid = sqlx::query_scalar(
            "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active') \
             RETURNING id",
        )
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("insert account");

        struct BrokenSpend;
        impl SpendSource for BrokenSpend {
            async fn spend_cents(
                &self,
                _conn: &mut sqlx::PgConnection,
                _account_id: Uuid,
                _period_start: NaiveDate,
                _now: OffsetDateTime,
            ) -> Result<i64, SpendError> {
                Err(SpendError::Lookup("database is down".into()))
            }
        }

        let error = evaluate_account(&pool, &BrokenSpend, account_id, Utc::now().fixed_offset())
            .await
            .expect_err("a failed lookup must refuse, not allow");
        assert!(matches!(error, AllowanceError::Spend(_)), "{error:?}");

        let receipts: i64 =
            sqlx::query_scalar("SELECT count(*) FROM usage_receipts WHERE account_id = $1")
                .bind(account_id)
                .fetch_one(&pool)
                .await
                .expect("count receipts");
        assert_eq!(receipts, 0, "the member is not charged");
    }

    /// Item 30: a 0/0 organization's account with spend above zero is allowed
    /// and never enters grace, even weeks later.
    #[tokio::test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    async fn unlimited_org_is_allowed_above_zero_and_never_graces() {
        let _lock = SETTINGS_LOCK.lock().await;
        let env = test_env().await;
        let pool = test_pool(env).await;
        set_settings(&pool, "enforce", 0, 3).await;
        let (person_id, _email) = seed_member(&pool).await;
        let account_id: Uuid = sqlx::query_scalar(
            "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active') \
             RETURNING id",
        )
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("insert account");

        let source = FakeSpend::new(5000);
        let now = Utc::now().fixed_offset();
        let decision =
            towncompute_service::allowance::evaluate_account(&pool, &source, account_id, now)
                .await
                .expect("evaluate unlimited");
        assert!(decision.unlimited);
        assert!(decision.allowed);
        assert!(!decision.grace_started);
        assert!(!decision.events.contains(&DecisionKind::GraceStarted));

        let later = now + Duration::days(40);
        let decision =
            towncompute_service::allowance::evaluate_account(&pool, &source, account_id, later)
                .await
                .expect("evaluate unlimited after grace would have ended");
        assert!(decision.allowed, "no cutoff however long the org is at 0/0");
        assert!(!decision.events.contains(&DecisionKind::Cutoff));

        let kinds = decisions_for(&pool, account_id).await;
        assert!(
            !kinds
                .iter()
                .any(|kind| kind == "grace_started" || kind == "cutoff"),
            "no grace or cutoff for a no-limit org; saw {kinds:?}"
        );
    }

    /// Fail-closed still wins: the spend lookup is attempted before the policy
    /// runs, so an unlimited org does not turn a database failure into a chat.
    #[tokio::test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    async fn unlimited_org_still_fails_closed_on_lookup_error() {
        let _lock = SETTINGS_LOCK.lock().await;
        let env = test_env().await;
        let pool = test_pool(env).await;
        set_settings(&pool, "enforce", 0, 3).await;
        let (person_id, _email) = seed_member(&pool).await;
        let account_id: Uuid = sqlx::query_scalar(
            "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active') \
             RETURNING id",
        )
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("insert account");

        struct BrokenSpend;
        impl SpendSource for BrokenSpend {
            async fn spend_cents(
                &self,
                _conn: &mut sqlx::PgConnection,
                _account_id: Uuid,
                _period_start: NaiveDate,
                _now: OffsetDateTime,
            ) -> Result<i64, SpendError> {
                Err(SpendError::Lookup("database is down".into()))
            }
        }

        let error = evaluate_account(&pool, &BrokenSpend, account_id, Utc::now().fixed_offset())
            .await
            .expect_err("a failed lookup must refuse even for a no-limit org");
        assert!(matches!(error, AllowanceError::Spend(_)), "{error:?}");
    }

    /// COR-2: two chats starting at the same moment cannot both spend the same
    /// balance. The first reserves it; the second is cut off (enforce, no
    /// grace).
    #[tokio::test]
    #[ignore = "requires Postgres at TEST_DATABASE_URL"]
    async fn concurrent_reservations_cannot_both_pass() {
        let _lock = SETTINGS_LOCK.lock().await;
        let env = test_env().await;
        let pool = test_pool(env).await;
        set_settings(&pool, "enforce", 1000, 0).await;

        let (person_id, _email) = seed_member(&pool).await;
        let account_id: Uuid = sqlx::query_scalar(
            "INSERT INTO accounts (person_id, kind, status) VALUES ($1, 'member', 'active') \
             RETURNING id",
        )
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("insert account");

        let now = Utc::now().fixed_offset();
        let source = DbSpendSource::new(pool.clone());
        let (first, second) = tokio::join!(
            towncompute_service::allowance::evaluate_and_reserve(
                &pool, &source, account_id, now, 60
            ),
            towncompute_service::allowance::evaluate_and_reserve(
                &pool, &source, account_id, now, 60
            ),
        );
        let first = first.expect("first evaluation");
        let second = second.expect("second evaluation");
        let allowed = [first.0.allowed, second.0.allowed]
            .iter()
            .filter(|allowed| **allowed)
            .count();
        assert_eq!(allowed, 1, "only one chat may hold the balance");

        let reserved: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(amount_cents), 0)::bigint FROM allowance_reservations \
             WHERE account_id = $1 AND expires_at > now()",
        )
        .bind(account_id)
        .fetch_one(&pool)
        .await
        .expect("reserved total");
        assert!(reserved <= 1000, "reservations never exceed the balance");

        sqlx::query("DELETE FROM allowance_reservations WHERE account_id = $1")
            .bind(account_id)
            .execute(&pool)
            .await
            .expect("clean up reservations");
    }

    #[allow(dead_code)]
    fn _error_is_debug(error: AllowanceError) -> String {
        format!("{error:?}")
    }
}
