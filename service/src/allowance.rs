//! Monthly allowance engine (plan step 6).
//!
//! The policy lives in [`evaluate`]: a pure function of the account state, the
//! organization settings and the current time. The database layer below only
//! loads the state, calls it, persists the resulting state and records every
//! decision in `allowance_decisions`.

use std::future::Future;

use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, Utc};

/// A timestamp with a fixed offset (chrono's `DateTime<FixedOffset>`).
pub type OffsetDateTime = DateTime<FixedOffset>;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{email, AppState};

/// Organization-wide allowance policy (the single `org_settings` row).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Settings {
    pub monthly_allowance_cents: i64,
    pub mode: String,
    pub reminder_at_pct: i32,
    pub grace_days: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ReportOnly,
    Enforce,
}

impl Settings {
    pub fn mode(&self) -> Mode {
        if self.mode == "enforce" {
            Mode::Enforce
        } else {
            Mode::ReportOnly
        }
    }

    pub async fn load(pool: &PgPool) -> Result<Self, AllowanceError> {
        Ok(sqlx::query_as(
            "SELECT monthly_allowance_cents, mode, reminder_at_pct, grace_days \
             FROM org_settings WHERE id",
        )
        .fetch_one(pool)
        .await?)
    }
}

/// Everything the pure policy needs to know about one account.
#[derive(Debug, Clone)]
pub struct AccountState {
    /// Day of the month the account joined; renewals follow this day.
    pub join_day: u32,
    /// Start of the period an allowance is already recorded for, if any.
    pub last_period_start: Option<NaiveDate>,
    /// Allowance recorded for the current period (0 when not renewed yet).
    pub allowance_cents: i64,
    /// Top-up credit still available, including unused earlier top-ups.
    pub topup_cents: i64,
    /// Spend already made in the current period.
    pub spend_cents: i64,
    pub reminder_sent_period: Option<NaiveDate>,
    pub grace_started_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionKind {
    Renewed,
    ToppedUp,
    ReminderSent,
    GraceStarted,
    Cutoff,
    Allowed,
    WouldBlock,
}

impl DecisionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DecisionKind::Renewed => "renewed",
            DecisionKind::ToppedUp => "topped_up",
            DecisionKind::ReminderSent => "reminder_sent",
            DecisionKind::GraceStarted => "grace_started",
            DecisionKind::Cutoff => "cutoff",
            DecisionKind::Allowed => "allowed",
            DecisionKind::WouldBlock => "would_block",
        }
    }
}

/// What the policy decided, plus the state the caller must persist.
#[derive(Debug, Clone)]
pub struct Decision {
    pub period_start: NaiveDate,
    pub allowance_cents: i64,
    pub topup_cents: i64,
    pub spend_cents: i64,
    pub balance_cents: i64,
    pub renewed: bool,
    pub reminder_sent: bool,
    pub grace_started: bool,
    pub grace_cleared: bool,
    /// False only for a cutoff in enforce mode.
    pub allowed: bool,
    /// A configured zero allowance with zero top-up: chats are never limited.
    pub unlimited: bool,
    pub reason: String,
    /// Decision rows to write, in order.
    pub events: Vec<DecisionKind>,
    pub next_grace_started_at: Option<OffsetDateTime>,
    pub reminder_sent_period: Option<NaiveDate>,
}

/// First day of the current allowance period.
///
/// The period starts on the account's join day each month. When the month is
/// shorter than the join day, it starts on the last day of that month.
pub fn period_start_for(join_day: u32, now: OffsetDateTime) -> NaiveDate {
    let today = now.date_naive();
    let join_day = join_day.clamp(1, 31);
    let (year, month) = (today.year(), today.month());
    let candidate = effective_day(year, month, join_day);
    if today >= candidate {
        candidate
    } else {
        let (year, month) = previous_month(year, month);
        effective_day(year, month, join_day)
    }
}

fn effective_day(year: i32, month: u32, join_day: u32) -> NaiveDate {
    let day = join_day.min(last_day_of_month(year, month));
    NaiveDate::from_ymd_opt(year, month, day).expect("valid year/month/day")
}

fn last_day_of_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .expect("valid first of month")
        .pred_opt()
        .expect("a day before the first")
        .day()
}

fn previous_month(year: i32, month: u32) -> (i32, u32) {
    if month == 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    }
}

/// An organization that sets the monthly allowance to zero and has no top-up
/// credit means "no limit": chats are never limited. The dashboard's Allowance
/// page uses the same rule to show "No limit".
pub fn is_unlimited(allowance_cents: i64, topup_cents: i64) -> bool {
    allowance_cents == 0 && topup_cents == 0
}

/// The pure allowance policy. No database, no clock: `now` is passed in.
pub fn evaluate(state: AccountState, settings: &Settings, now: OffsetDateTime) -> Decision {
    let period_start = period_start_for(state.join_day, now);
    let renewed = state.last_period_start != Some(period_start);
    let allowance_cents = if renewed {
        settings.monthly_allowance_cents
    } else {
        state.allowance_cents
    };
    let topup_cents = state.topup_cents;
    let spend_cents = state.spend_cents;
    let balance_cents = allowance_cents + topup_cents - spend_cents;

    let unlimited = is_unlimited(allowance_cents, topup_cents);

    let mut events = Vec::new();
    if renewed {
        events.push(DecisionKind::Renewed);
    }

    // One reminder per period, once spend reaches the configured percentage of
    // everything available this period. A zero allowance with no top-up is
    // unlimited: there is no limit to warn about.
    let available = allowance_cents + topup_cents;
    let mut reminder_sent_period = if renewed {
        None
    } else {
        state.reminder_sent_period
    };
    let already_reminded = reminder_sent_period == Some(period_start);
    if !unlimited && !already_reminded && available > 0 && spend_cents > 0 {
        let threshold = (available * i64::from(settings.reminder_at_pct) + 99) / 100; // round up
        if spend_cents >= threshold {
            events.push(DecisionKind::ReminderSent);
            reminder_sent_period = Some(period_start);
        }
    }

    // Renewal also resets grace; otherwise keep whatever grace already runs.
    let mut grace_started_at = if renewed {
        None
    } else {
        state.grace_started_at
    };
    let mut grace_started = false;
    let mut grace_cleared = false;
    let mut allowed = true;
    let mut reason = "within allowance".to_string();

    if unlimited {
        // No limit: never start grace, never cut off, and clear any grace a
        // previous allowance left behind.
        if grace_started_at.is_some() {
            grace_started_at = None;
            grace_cleared = true;
        }
        reason = "no limit: allowance and top-up are zero".to_string();
    } else if balance_cents > 0 {
        if grace_started_at.is_some() {
            grace_started_at = None;
            grace_cleared = true;
        }
    } else {
        let started = match grace_started_at {
            Some(started) => started,
            None => {
                grace_started_at = Some(now);
                grace_started = true;
                events.push(DecisionKind::GraceStarted);
                now
            }
        };
        let grace_end = started + Duration::days(i64::from(settings.grace_days));
        if now >= grace_end {
            match settings.mode() {
                Mode::Enforce => {
                    allowed = false;
                    events.push(DecisionKind::Cutoff);
                    reason = "allowance exhausted and grace period ended".into();
                }
                Mode::ReportOnly => {
                    events.push(DecisionKind::WouldBlock);
                    reason = "would block: allowance exhausted and grace period ended".into();
                }
            }
        } else {
            reason = "allowance exhausted; grace period".into();
        }
    }

    Decision {
        period_start,
        allowance_cents,
        topup_cents,
        spend_cents,
        balance_cents,
        renewed,
        reminder_sent: reminder_sent_period == Some(period_start),
        grace_started,
        grace_cleared,
        allowed,
        unlimited,
        reason,
        events,
        next_grace_started_at: grace_started_at,
        reminder_sent_period,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SpendError {
    #[error("spend lookup failed: {0}")]
    Lookup(String),
}

#[derive(Debug, thiserror::Error)]
pub enum AllowanceError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("spend lookup failed: {0}")]
    Spend(#[from] SpendError),
    #[error("account not found")]
    AccountNotFound,
    #[error("invalid top-up: {0}")]
    BadTopup(String),
}

/// Where the engine gets the period's spend. The service's own usage rows are
/// the source; tests may substitute a fake.
///
/// The read happens on the caller's connection, inside the same transaction
/// that holds the account lock. A separate connection here could deadlock a
/// small pool against that lock (one chat waiting for a connection the other
/// chat holds while it waits for the lock).
pub trait SpendSource {
    fn spend_cents(
        &self,
        conn: &mut sqlx::PgConnection,
        account_id: Uuid,
        period_start: NaiveDate,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<i64, SpendError>> + Send;
}

/// Spend read from the service's own `usage_receipts` rows for the period.
/// The pool argument is kept so callers do not change; the read itself uses
/// the transaction connection passed to [`SpendSource::spend_cents`].
#[derive(Clone)]
pub struct DbSpendSource;

impl DbSpendSource {
    pub fn new(_pool: PgPool) -> Self {
        Self
    }
}

impl SpendSource for DbSpendSource {
    async fn spend_cents(
        &self,
        conn: &mut sqlx::PgConnection,
        account_id: Uuid,
        period_start: NaiveDate,
        now: OffsetDateTime,
    ) -> Result<i64, SpendError> {
        let start = period_start
            .and_hms_opt(0, 0, 0)
            .map(|naive| DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc))
            .ok_or_else(|| SpendError::Lookup("bad period start".into()))?;
        // Money is `numeric`; sum it as numeric and round once, in cents.
        // Reservations for chats that are still streaming count as spend, so a
        // burst of concurrent requests cannot each pass on the same balance.
        let total: i64 = sqlx::query_scalar(
            "SELECT (COALESCE(ROUND(SUM(spend_cents)), 0) + \
                     COALESCE((SELECT SUM(amount_cents) FROM allowance_reservations \
                               WHERE account_id = $1 AND expires_at > $3), 0))::bigint \
             FROM usage_receipts \
             WHERE account_id = $1 AND created_at >= $2 AND created_at <= $3",
        )
        .bind(account_id)
        .bind(start)
        .bind(now)
        .fetch_one(&mut *conn)
        .await
        .map_err(|error| SpendError::Lookup(error.to_string()))?;
        Ok(total)
    }
}

/// SQL that maps each usage receipt to the allowance period it falls in,
/// using the account's join day. Mirrors [`period_start_for`].
const PERIOD_SPEND_SQL: &str = "\
SELECT period_start, ROUND(SUM(spend_cents))::bigint \
FROM ( \
    SELECT spend_cents, \
           CASE \
             WHEN EXTRACT(DAY FROM (created_at AT TIME ZONE 'UTC'))::int >= \
                  LEAST($2, EXTRACT(DAY FROM (date_trunc('month', created_at AT TIME ZONE 'UTC') \
                      + interval '1 month - 1 day'))::int) \
             THEN (date_trunc('month', created_at AT TIME ZONE 'UTC')::date \
                   + (LEAST($2, EXTRACT(DAY FROM (date_trunc('month', created_at AT TIME ZONE 'UTC') \
                      + interval '1 month - 1 day'))::int) - 1)) \
             ELSE ((date_trunc('month', created_at AT TIME ZONE 'UTC') - interval '1 month')::date \
                   + (LEAST($2, EXTRACT(DAY FROM (date_trunc('month', created_at AT TIME ZONE 'UTC') \
                      - interval '1 day'))::int) - 1)) \
           END AS period_start \
    FROM usage_receipts \
    WHERE account_id = $1 AND created_at >= $3 AND created_at < $4 \
) s \
GROUP BY period_start";

/// Top-up credit still available at the start of the current period.
///
/// Top-up credit does not expire, but it is not a fresh monthly grant either:
/// it is drawn down by spend that went past a *completed* period's allowance.
/// Summing the ledger alone made one top-up cover every later month forever.
pub async fn topup_credit(
    pool: &PgPool,
    account_id: Uuid,
    join_day: u32,
    period_start: NaiveDate,
    monthly_allowance_cents: i64,
) -> Result<i64, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    topup_credit_conn(
        &mut conn,
        account_id,
        join_day,
        period_start,
        monthly_allowance_cents,
    )
    .await
}

async fn topup_credit_conn(
    conn: &mut sqlx::PgConnection,
    account_id: Uuid,
    join_day: u32,
    period_start: NaiveDate,
    monthly_allowance_cents: i64,
) -> Result<i64, sqlx::Error> {
    let topups: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(delta_cents), 0)::bigint FROM credit_ledger WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_one(&mut *conn)
    .await?;
    if topups <= 0 {
        return Ok(0);
    }
    let first_topup: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT MIN(created_at) FROM credit_ledger \
         WHERE account_id = $1 AND delta_cents > 0",
    )
    .bind(account_id)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    let Some(first_topup) = first_topup else {
        return Ok(topups);
    };

    let period_start_of = period_start
        .and_hms_opt(0, 0, 0)
        .map(|naive| DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc))
        .ok_or_else(|| sqlx::Error::Protocol("bad period start".into()))?;
    let spends: Vec<(NaiveDate, i64)> = sqlx::query_as(PERIOD_SPEND_SQL)
        .bind(account_id)
        .bind(join_day as i32)
        .bind(first_topup)
        .bind(period_start_of)
        .fetch_all(&mut *conn)
        .await?;
    let allowances: Vec<(NaiveDate, i64)> = sqlx::query_as(
        "SELECT period_start, amount_cents FROM allowance_log WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_all(&mut *conn)
    .await?;
    let allowances: std::collections::HashMap<NaiveDate, i64> = allowances.into_iter().collect();

    let mut consumed = 0i64;
    for (period, spend) in spends {
        // Only completed periods draw on credit; the current one is already
        // reflected by `spend_cents` in the balance.
        if period >= period_start {
            continue;
        }
        let allowance = allowances
            .get(&period)
            .copied()
            .unwrap_or(monthly_allowance_cents);
        consumed += (spend - allowance).max(0);
    }
    Ok((topups - consumed).max(0))
}

type AccountRow = (DateTime<Utc>, Option<DateTime<Utc>>, Option<NaiveDate>);

/// Load an account's state, run the policy, and persist the outcome.
pub async fn evaluate_account<S: SpendSource>(
    pool: &PgPool,
    source: &S,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<Decision, AllowanceError> {
    Ok(evaluate_core(pool, source, account_id, now, None).await?.0)
}

/// Evaluate the allowance and, when the chat is allowed, reserve this
/// request's share of the balance in the same transaction. The reservation id
/// is returned so the chat can release it or turn it into a usage receipt.
pub async fn evaluate_and_reserve<S: SpendSource>(
    pool: &PgPool,
    source: &S,
    account_id: Uuid,
    now: OffsetDateTime,
    ttl_secs: i64,
) -> Result<(Decision, Option<Uuid>), AllowanceError> {
    evaluate_core(pool, source, account_id, now, Some(ttl_secs)).await
}

async fn evaluate_core<S: SpendSource>(
    pool: &PgPool,
    source: &S,
    account_id: Uuid,
    now: OffsetDateTime,
    reserve_ttl_secs: Option<i64>,
) -> Result<(Decision, Option<Uuid>), AllowanceError> {
    let settings = Settings::load(pool).await?;
    let mut tx = pool.begin().await?;
    // One evaluation at a time per account: the row lock makes concurrent
    // prechecks serial, so each sees the reservation the one before it made.
    let account: Option<AccountRow> = sqlx::query_as(
        "SELECT created_at, grace_started_at, reminder_sent_period \
             FROM accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((created_at, grace_started_at, reminder_sent_period)) = account else {
        return Err(AllowanceError::AccountNotFound);
    };

    let join_day = created_at.date_naive().day();
    let period_start = period_start_for(join_day, now);
    let existing_allowance: Option<i64> = sqlx::query_scalar(
        "SELECT amount_cents FROM allowance_log WHERE account_id = $1 AND period_start = $2",
    )
    .bind(account_id)
    .bind(period_start)
    .fetch_optional(&mut *tx)
    .await?;
    let topup_cents = topup_credit_conn(
        &mut tx,
        account_id,
        join_day,
        period_start,
        settings.monthly_allowance_cents,
    )
    .await?;
    // A failed spend lookup must fail closed: treating it as zero would let an
    // exhausted member chat for free during a database wobble (audit COR-4).
    let spend_cents = source
        .spend_cents(&mut tx, account_id, period_start, now)
        .await?;

    let state = AccountState {
        join_day,
        last_period_start: existing_allowance.map(|_| period_start),
        allowance_cents: existing_allowance.unwrap_or(0),
        topup_cents,
        spend_cents,
        reminder_sent_period,
        grace_started_at: grace_started_at.map(|time| time.fixed_offset()),
    };
    let decision = evaluate(state, &settings, now);
    persist(
        &mut tx,
        account_id,
        &decision,
        &settings,
        now,
        grace_started_at,
        reminder_sent_period,
    )
    .await?;

    let reservation = match reserve_ttl_secs {
        Some(ttl) if decision.allowed => {
            let expires_at = now + Duration::seconds(ttl);
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO allowance_reservations (account_id, amount_cents, expires_at) \
                 VALUES ($1, $2, $3) RETURNING id",
            )
            .bind(account_id)
            .bind(decision.balance_cents.max(0))
            .bind(expires_at.with_timezone(&Utc))
            .fetch_one(&mut *tx)
            .await?;
            Some(id)
        }
        _ => None,
    };
    tx.commit().await?;
    Ok((decision, reservation))
}

#[allow(clippy::too_many_arguments)]
async fn persist(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    decision: &Decision,
    settings: &Settings,
    now: OffsetDateTime,
    previous_grace: Option<DateTime<Utc>>,
    previous_reminder: Option<NaiveDate>,
) -> Result<(), AllowanceError> {
    let detail = json!({
        "period_start": decision.period_start.to_string(),
        "allowance_cents": decision.allowance_cents,
        "topup_cents": decision.topup_cents,
        "spend_cents": decision.spend_cents,
        "balance_cents": decision.balance_cents,
        "mode": settings.mode,
        "reason": decision.reason,
    });

    if decision.renewed {
        sqlx::query(
            "INSERT INTO allowance_log (account_id, period_start, amount_cents, reason) \
             VALUES ($1, $2, $3, 'monthly') \
             ON CONFLICT (account_id, period_start) DO NOTHING",
        )
        .bind(account_id)
        .bind(decision.period_start)
        .bind(decision.allowance_cents)
        .execute(&mut **tx)
        .await?;
    }
    // Only write the account row when grace or the reminder actually moved.
    // Rewriting it on every chat serialized unrelated writes and let
    // concurrent top-up and chat writes flap the grace flag (audit COR-18).
    let grace_now = decision
        .next_grace_started_at
        .map(|time| time.with_timezone(&Utc));
    if grace_now != previous_grace || decision.reminder_sent_period != previous_reminder {
        sqlx::query(
            "UPDATE accounts SET grace_started_at = $2, reminder_sent_period = $3 WHERE id = $1",
        )
        .bind(account_id)
        .bind(decision.next_grace_started_at)
        .bind(decision.reminder_sent_period)
        .execute(&mut **tx)
        .await?;
    }
    for kind in &decision.events {
        insert_decision(tx, account_id, now, *kind, &detail).await?;
    }
    Ok(())
}

async fn insert_decision(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    now: OffsetDateTime,
    kind: DecisionKind,
    detail: &Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO allowance_decisions (account_id, decided_at, kind, detail) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(account_id)
    .bind(now)
    .bind(kind.as_str())
    .bind(detail)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The plain reminder email, in English or Spanish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderCopy {
    pub subject: String,
    pub text: String,
}

const REMINDER_TEXT_EN: &str = "\
Hello,

You have used most of your monthly AI allowance.

Your allowance starts again at the beginning of your next allowance period. If \
you need more before then, ask your organization's staff for a top-up.

You can see your balance on the Allowance page.

TownCompute
";

const REMINDER_TEXT_ES: &str = "\
Hola:

Ha usado la mayor parte de su asignación mensual de IA.

Su asignación se renueva al comenzar el próximo periodo. Si necesita más antes, \
pida una recarga al personal de su organización.

Puede ver su saldo en la página Asignación.

TownCompute
";

/// Choose the reminder wording. Only a known Spanish preference gets Spanish;
/// everything else, including an unknown language, gets English.
pub fn reminder_copy(language: Option<&str>) -> ReminderCopy {
    let spanish = language
        .map(|value| value.trim().to_ascii_lowercase())
        .map(|value| value == "es" || value.starts_with("es-") || value.starts_with("es_"))
        .unwrap_or(false);
    if spanish {
        ReminderCopy {
            subject: "TownCompute: casi ha usado su asignación mensual de IA".into(),
            text: REMINDER_TEXT_ES.into(),
        }
    } else {
        ReminderCopy {
            subject: "TownCompute: your monthly AI allowance is nearly used".into(),
            text: REMINDER_TEXT_EN.into(),
        }
    }
}

/// Email the member a reminder when this evaluation crossed the threshold.
///
/// The reminder itself is already recorded in `reminder_sent_period`, so it is
/// sent once per period even when email is not set up: sending is simply
/// skipped in that case.
pub async fn email_reminder(state: &AppState, account_id: Uuid, decision: &Decision) {
    if !decision.events.contains(&DecisionKind::ReminderSent) {
        return;
    }
    let recipient: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT p.email, p.language FROM accounts a \
         JOIN people p ON p.id = a.person_id WHERE a.id = $1",
    )
    .bind(account_id)
    .fetch_optional(&state.pool)
    .await
    .unwrap_or(None);
    let Some((Some(address), language)) = recipient else {
        return;
    };
    let copy = reminder_copy(language.as_deref());
    match email::send(state, &address, &copy.subject, &copy.text).await {
        Ok(()) => {}
        Err(email::EmailError::NotConfigured) => {}
        Err(error) => tracing::warn!(%error, "an allowance reminder email did not go out"),
    }
}

/// Send the reminder without making the request wait on the mail server.
pub fn spawn_reminder_email(state: &AppState, account_id: Uuid, decision: &Decision) {
    if !decision.events.contains(&DecisionKind::ReminderSent) {
        return;
    }
    let state = state.clone();
    let decision = decision.clone();
    tokio::spawn(async move {
        email_reminder(&state, account_id, &decision).await;
    });
}

/// Add top-up credit, then re-evaluate. Clears grace when the balance is back
/// above zero.
pub async fn record_topup<S: SpendSource>(
    pool: &PgPool,
    source: &S,
    account_id: Uuid,
    amount_cents: i64,
    now: OffsetDateTime,
) -> Result<Decision, AllowanceError> {
    if amount_cents <= 0 {
        return Err(AllowanceError::BadTopup(
            "amount_cents must be positive".into(),
        ));
    }
    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await?;
    if exists.is_none() {
        return Err(AllowanceError::AccountNotFound);
    }

    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO credit_ledger (account_id, delta_cents, reason) VALUES ($1, $2, 'topup')",
    )
    .bind(account_id)
    .bind(amount_cents)
    .execute(&mut *tx)
    .await?;
    insert_decision(
        &mut tx,
        account_id,
        now,
        DecisionKind::ToppedUp,
        &json!({ "amount_cents": amount_cents }),
    )
    .await?;
    tx.commit().await?;

    evaluate_account(pool, source, account_id, now).await
}
