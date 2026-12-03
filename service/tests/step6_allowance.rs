//! Plan step 6: the allowance engine.
//!
//! The pure-policy tests use a fixed clock and no database. The database and
//! injector tests need Postgres at TEST_DATABASE_URL and are ignored by
//! default; run them with `-- --include-ignored`.
//!
//! The `allowance` module keeps every test name visible to the `allowance`
//! filter used by the step's done-when check.

mod allowance {
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::OnceLock;

    use chrono::{Datelike, Duration, NaiveDate, Utc};
    use serde_json::json;
    use sqlx::postgres::PgPoolOptions;
    use sqlx::{Connection, PgConnection, PgPool};
    use tokio::net::TcpListener;
    use towncompute_service::allowance::{
        evaluate, period_start_for, record_topup, AccountState, AllowanceError, DecisionKind,
        OffsetDateTime, Settings, SpendError, SpendSource,
    };
    use towncompute_service::crypto::Crypto;
    use towncompute_service::litellm::LitellmClient;
    use towncompute_service::{build_app, AppState};
    use uuid::Uuid;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const APP_TOKEN: &str = "test-app-token";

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

        // Before the join day the current period is the previous month's.
        let decision = evaluate(state(15), &policy, at(2026, 3, 10));
        assert_eq!(decision.period_start, date(2026, 2, 15));
        assert!(decision.renewed, "a new period starts");
        assert_eq!(decision.allowance_cents, 1000);
        assert!(decision.events.contains(&DecisionKind::Renewed));

        // On the join day the new period starts.
        let decision = evaluate(state(15), &policy, at(2026, 3, 15));
        assert_eq!(decision.period_start, date(2026, 3, 15));
        assert!(decision.renewed);

        // Later in that same period there is no second renewal.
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

        // February 2026 has 28 days; a join day of 31 renews on the 28th.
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
            // Carried over from an earlier period plus this period's top-up.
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
        // Last period had 1000 cents of which nothing was spent; the new period
        // must start at the organization's current 700, not 1700.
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

    // ------------------------------------------------------------ database ----

    static SETTINGS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
            _account_id: Uuid,
            _key: Option<&str>,
            _period_start: NaiveDate,
            _now: OffsetDateTime,
        ) -> Result<i64, SpendError> {
            Ok(self.spend.load(Ordering::SeqCst))
        }
    }

    struct TestEnv {
        addr: SocketAddr,
        db_url: String,
        litellm: MockServer,
    }

    static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

    fn runtime() -> &'static tokio::runtime::Runtime {
        RUNTIME.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("test runtime")
        })
    }

    async fn test_pool(env: &TestEnv) -> PgPool {
        PgPoolOptions::new()
            .max_connections(2)
            .connect(&env.db_url)
            .await
            .expect("connect to towncompute_test")
    }

    fn env_var(name: &str) -> String {
        std::env::var(name).unwrap_or_else(|_| panic!("missing env var {name} (load .env first)"))
    }

    fn with_database(url: &str, database: &str) -> String {
        let base = url.rsplit_once('/').expect("URL has a /database").0;
        format!("{base}/{database}")
    }

    async fn test_env() -> &'static TestEnv {
        ENV.get_or_init(|| async {
            runtime()
                .spawn(init())
                .await
                .expect("test environment initialized")
        })
        .await
    }

    async fn init() -> TestEnv {
        dotenvy::dotenv().ok();
        let test_url = env_var("TEST_DATABASE_URL");

        let admin_url = with_database(&test_url, "postgres");
        let mut admin = PgConnection::connect(&admin_url)
            .await
            .expect("connect to postgres database");
        sqlx::query("DROP DATABASE IF EXISTS towncompute_test WITH (FORCE)")
            .execute(&mut admin)
            .await
            .expect("drop towncompute_test");
        sqlx::query("CREATE DATABASE towncompute_test")
            .execute(&mut admin)
            .await
            .expect("create towncompute_test");
        drop(admin);

        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect(&test_url)
            .await
            .expect("connect to towncompute_test");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("migrations run");

        let litellm = MockServer::start().await;
        let state = AppState {
            pool: pool.clone(),
            litellm: LitellmClient::new(litellm.uri(), "test-master-key"),
            crypto: Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY"))
                .expect("valid enc key"),
            default_model: "lucid-phi4-mini".into(),
            cookie_secure: false,
            http: reqwest::Client::new(),
            litellm_base_url: litellm.uri(),
            app_token: APP_TOKEN.into(),
            local_only_forced: false,
            litellm_prefix: String::new(),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let app = build_app(state);
        runtime().spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        TestEnv {
            addr,
            db_url: test_url,
            litellm,
        }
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

    async fn seed_patron(pool: &PgPool) -> (Uuid, String) {
        let email = format!("patron-{}@example.test", Uuid::new_v4());
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO people (display_name, email, role) VALUES ('Patron', $1, 'patron') \
             RETURNING id",
        )
        .bind(&email)
        .fetch_one(pool)
        .await
        .expect("insert patron");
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

        let (person_id, _email) = seed_patron(&pool).await;
        let account_id: Uuid = sqlx::query_scalar(
            "INSERT INTO accounts (person_id, kind, status, created_at) \
             VALUES ($1, 'patron', 'active', '2026-01-15T12:00:00Z') RETURNING id",
        )
        .bind(person_id)
        .fetch_one(&pool)
        .await
        .expect("insert account");

        let source = FakeSpend::new(100);
        let now = Utc::now().fixed_offset();

        // Renewal inside the current period.
        let decision =
            towncompute_service::allowance::evaluate_account(&pool, &source, account_id, None, now)
                .await
                .expect("evaluate renewal");
        assert!(decision.renewed);
        assert!(decision.allowed);

        // Spend past the allowance: grace starts.
        let grace_time = now + Duration::minutes(1);
        source.set(2000);
        let decision = towncompute_service::allowance::evaluate_account(
            &pool, &source, account_id, None, grace_time,
        )
        .await
        .expect("evaluate grace");
        assert!(decision.grace_started);
        assert!(decision.events.contains(&DecisionKind::GraceStarted));

        // Grace expires: report-only records would_block but still allows.
        let after_grace = grace_time + Duration::days(4);
        let decision = towncompute_service::allowance::evaluate_account(
            &pool,
            &source,
            account_id,
            None,
            after_grace,
        )
        .await
        .expect("evaluate would_block");
        assert!(decision.allowed);
        assert!(decision.events.contains(&DecisionKind::WouldBlock));

        // A staff top-up is recorded too.
        record_topup(
            &pool,
            &source,
            account_id,
            500,
            None,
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

        let (person_id, email) = seed_patron(&pool).await;
        let now = Utc::now().fixed_offset();
        let join_day = now.day();
        let period_start = period_start_for(join_day, now);
        let account_id: Uuid = sqlx::query_scalar(
            "INSERT INTO accounts (person_id, kind, status, created_at, grace_started_at) \
             VALUES ($1, 'patron', 'active', $2, $3) RETURNING id",
        )
        .bind(person_id)
        .bind(now)
        .bind(now - Duration::days(10))
        .fetch_one(&pool)
        .await
        .expect("insert account");

        // The current period already has its allowance, so this request is not
        // a renewal (a renewal would clear the expired grace).
        sqlx::query(
            "INSERT INTO allowance_log (account_id, period_start, amount_cents, reason) \
             VALUES ($1, $2, 100, 'monthly')",
        )
        .bind(account_id)
        .bind(period_start)
        .execute(&pool)
        .await
        .expect("insert allowance");

        let key = format!("sk-cutoff-{}", Uuid::new_v4());
        let crypto = Crypto::from_base64(&env_var("TOWNCOMPUTE_KEY_ENC_KEY")).expect("enc key");
        let (ciphertext, nonce) = crypto.encrypt(key.as_bytes()).expect("encrypt");
        sqlx::query(
            "INSERT INTO encrypted_keys \
             (person_id, account_id, litellm_key_alias, ciphertext, nonce) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(person_id)
        .bind(account_id)
        .bind(format!("tc-person-{person_id}"))
        .bind(&ciphertext)
        .bind(&nonce)
        .execute(&pool)
        .await
        .expect("insert key");

        // LiteLLM reports far more spend than the allowance.
        Mock::given(method("GET"))
            .and(path("/key/info"))
            .and(header("authorization", "Bearer test-master-key"))
            .and(query_param("key", key.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "key": key,
                "info": { "spend": 5.0 },
            })))
            .mount(&env.litellm)
            .await;

        let marker = format!("marker-{}", Uuid::new_v4());
        let response = reqwest::Client::new()
            .post(format!("http://{}/v1/chat/completions", env.addr))
            .header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {APP_TOKEN}"),
            )
            .header("X-TownCompute-User", &email)
            .json(&json!({
                "model": "lucid-phi4-mini",
                "messages": [{ "role": "user", "content": marker }],
            }))
            .send()
            .await
            .expect("POST /v1/chat/completions");
        let status = response.status();
        let body = response.text().await.expect("cutoff body");
        assert_eq!(status, 402, "cutoff answers 402: {body}");
        assert!(body.contains("allowance"), "reason is explained: {body}");

        let forwarded = env
            .litellm
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .any(|request| {
                request.url.path() == "/v1/chat/completions"
                    && String::from_utf8_lossy(&request.body).contains(&marker)
            });
        assert!(!forwarded, "a cut-off request is not forwarded");

        let kinds = decisions_for(&pool, account_id).await;
        assert!(
            kinds.iter().any(|kind| kind == "cutoff"),
            "cutoff decision logged: {kinds:?}"
        );
    }

    // Keep the error type exercised so unused-import lints stay honest.
    #[allow(dead_code)]
    fn _error_is_debug(error: AllowanceError) -> String {
        format!("{error:?}")
    }
}
