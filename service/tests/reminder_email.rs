//! Allowance reminder email: one plain message when a member crosses the
//! reminder threshold, in their language, and only once per period.

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use common::{env_var, fresh_database, state};
use sqlx::PgPool;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use towncompute_service::allowance::{
    email_reminder, evaluate_account, reminder_copy, Decision, SpendError, SpendSource,
};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// A tiny SMTP server: enough of ESMTP for lettre with no TLS and no auth.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct FakeSmtp {
    addr: SocketAddr,
    messages: Arc<Mutex<Vec<String>>>,
}

impl FakeSmtp {
    fn messages(&self) -> Vec<String> {
        self.messages.lock().unwrap().clone()
    }
}

async fn fake_smtp() -> FakeSmtp {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind smtp");
    let addr = listener.local_addr().expect("smtp addr");
    let messages = Arc::new(Mutex::new(Vec::new()));
    let store = messages.clone();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let store = store.clone();
            tokio::spawn(async move {
                let _ = smtp_session(socket, store).await;
            });
        }
    });
    FakeSmtp { addr, messages }
}

async fn smtp_session(socket: TcpStream, messages: Arc<Mutex<Vec<String>>>) -> std::io::Result<()> {
    let (read, mut write) = socket.into_split();
    let mut reader = BufReader::new(read);
    write.write_all(b"220 fake-smtp ready\r\n").await?;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let upper = line.trim_end().to_ascii_uppercase();
        if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            write
                .write_all(b"250-fake-smtp\r\n250 SIZE 10485760\r\n")
                .await?;
        } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") {
            write.write_all(b"250 OK\r\n").await?;
        } else if upper == "DATA" {
            write
                .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                .await?;
            let mut message = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).await? == 0 {
                    break;
                }
                if line.trim_end() == "." {
                    break;
                }
                message.push_str(&line);
            }
            messages.lock().unwrap().push(message);
            write.write_all(b"250 OK queued\r\n").await?;
        } else if upper == "QUIT" {
            write.write_all(b"221 Bye\r\n").await?;
            return Ok(());
        } else {
            write.write_all(b"250 OK\r\n").await?;
        }
    }
}

// ---------------------------------------------------------------------------
// Test setup
// ---------------------------------------------------------------------------

struct FixedSpend(i64);

impl SpendSource for FixedSpend {
    async fn spend_cents(
        &self,
        _conn: &mut sqlx::PgConnection,
        _account_id: Uuid,
        _period_start: chrono::NaiveDate,
        _now: towncompute_service::allowance::OffsetDateTime,
    ) -> Result<i64, SpendError> {
        Ok(self.0)
    }
}

struct TestEnv {
    pool: PgPool,
    app_state: towncompute_service::AppState,
}

static ENV: tokio::sync::OnceCell<TestEnv> = tokio::sync::OnceCell::const_new();

/// Every test here shares one database and truncates `people`, so they run one
/// at a time even when cargo runs the test binary in parallel.
static DB_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn test_env() -> &'static TestEnv {
    ENV.get_or_init(|| async {
        common::runtime()
            .spawn(async {
                dotenvy::dotenv().ok();
                let test_url = env_var("TEST_DATABASE_URL");
                let (pool, _url) = fresh_database(&test_url).await;
                let app_state = state(&pool, "http://127.0.0.1:9/v1");
                TestEnv { pool, app_state }
            })
            .await
            .expect("test environment initialized")
    })
    .await
}

/// One member with an account that joined today, a 1000-cent allowance and the
/// given spend so far. `language` is stored on the person when set.
async fn member(pool: &PgPool, language: Option<&str>, smtp: Option<&FakeSmtp>) -> (Uuid, String) {
    sqlx::query("TRUNCATE people CASCADE")
        .execute(pool)
        .await
        .expect("clear people");
    sqlx::query(
        "UPDATE org_settings SET monthly_allowance_cents = 1000, mode = 'enforce', \
             reminder_at_pct = 80, grace_days = 3, \
             smtp_host = NULL, smtp_port = NULL, smtp_security = NULL, \
             smtp_username = NULL, smtp_password_ciphertext = NULL, \
             smtp_password_nonce = NULL, smtp_from_address = NULL, smtp_from_name = NULL",
    )
    .execute(pool)
    .await
    .expect("reset allowance and email settings");
    if let Some(smtp) = smtp {
        sqlx::query(
            "UPDATE org_settings SET smtp_host = '127.0.0.1', smtp_port = $1, \
                 smtp_security = 'none', smtp_from_address = 'ai@example.test', \
                 smtp_from_name = 'Test Organization'",
        )
        .bind(i32::from(smtp.addr.port()))
        .execute(pool)
        .await
        .expect("save email settings");
    }

    let email = format!("member-{}@example.test", Uuid::new_v4());
    let person_id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (display_name, email, role, language) \
         VALUES ('Test Member', $1, 'member', $2) RETURNING id",
    )
    .bind(&email)
    .bind(language)
    .fetch_one(pool)
    .await
    .expect("insert member");
    let created_at: DateTime<Utc> = Utc::now();
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO accounts (person_id, kind, status, created_at) \
         VALUES ($1, 'member', 'active', $2) RETURNING id",
    )
    .bind(person_id)
    .bind(created_at)
    .fetch_one(pool)
    .await
    .expect("insert account");
    sqlx::query(
        "INSERT INTO allowance_log (account_id, period_start, amount_cents, reason) \
         VALUES ($1, $2, 1000, 'monthly')",
    )
    .bind(account_id)
    .bind(created_at.date_naive())
    .execute(pool)
    .await
    .expect("record this period's allowance");
    (account_id, email)
}

async fn evaluate(env: &TestEnv, account_id: Uuid, spend: i64) -> Decision {
    let source = FixedSpend(spend);
    evaluate_account(&env.pool, &source, account_id, Utc::now().fixed_offset())
        .await
        .expect("evaluate allowance")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn reminder_copy_is_english_by_default_and_spanish_when_known() {
    let english = reminder_copy(None);
    assert!(english.subject.contains("allowance"), "{}", english.subject);
    assert!(english.text.contains("monthly AI allowance"));

    let spanish = reminder_copy(Some("es"));
    assert!(
        spanish.subject.contains("asignación"),
        "{}",
        spanish.subject
    );
    assert!(spanish.text.contains("asignación mensual"));
    assert_ne!(english.text, spanish.text);

    assert_eq!(reminder_copy(Some("ES-mx")), spanish, "region is ignored");
    assert_eq!(reminder_copy(Some("fr")), english, "unknown is English");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn reminder_email_is_sent_once_per_period() {
    let _guard = DB_LOCK.lock().await;
    let env = test_env().await;
    let smtp = fake_smtp().await;
    let (account_id, email) = member(&env.pool, None, Some(&smtp)).await;

    let first = evaluate(env, account_id, 900).await;
    assert!(
        first
            .events
            .contains(&towncompute_service::allowance::DecisionKind::ReminderSent),
        "the threshold was crossed"
    );
    email_reminder(&env.app_state, account_id, &first).await;
    let messages = smtp.messages();
    assert_eq!(messages.len(), 1, "one reminder");
    assert!(messages[0].contains(&email), "sent to the member");
    assert!(
        messages[0].contains("monthly AI allowance"),
        "{}",
        messages[0]
    );

    // A later request in the same period does not cross the threshold again.
    let second = evaluate(env, account_id, 950).await;
    assert!(
        !second
            .events
            .contains(&towncompute_service::allowance::DecisionKind::ReminderSent),
        "already reminded this period"
    );
    email_reminder(&env.app_state, account_id, &second).await;
    assert_eq!(smtp.messages().len(), 1, "still one reminder");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn reminder_is_recorded_but_not_emailed_without_email_settings() {
    let _guard = DB_LOCK.lock().await;
    let env = test_env().await;
    let (account_id, _email) = member(&env.pool, None, None).await;

    let decision = evaluate(env, account_id, 900).await;
    assert!(decision
        .events
        .contains(&towncompute_service::allowance::DecisionKind::ReminderSent));
    email_reminder(&env.app_state, account_id, &decision).await;

    let recorded: Option<chrono::NaiveDate> =
        sqlx::query_scalar("SELECT reminder_sent_period FROM accounts WHERE id = $1")
            .bind(account_id)
            .fetch_one(&env.pool)
            .await
            .expect("read account");
    assert!(
        recorded.is_some(),
        "the reminder is recorded even with no email"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn reminder_email_uses_the_members_language() {
    let _guard = DB_LOCK.lock().await;
    let env = test_env().await;
    let smtp = fake_smtp().await;
    let (account_id, _email) = member(&env.pool, Some("es"), Some(&smtp)).await;

    let decision = evaluate(env, account_id, 900).await;
    email_reminder(&env.app_state, account_id, &decision).await;
    let messages = smtp.messages();
    assert_eq!(messages.len(), 1);
    // The body is quoted-printable, so check a phrase that stays ASCII.
    assert!(
        messages[0].contains("Ha usado la mayor parte"),
        "Spanish reminder, got {}",
        messages[0]
    );
}
