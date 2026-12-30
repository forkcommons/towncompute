//! Daily metrics and energy estimates (plan step 10).
//!
//! A daily row is built from `usage_receipts`: request and token counts, spend,
//! how many requests the peers answered, per-provider counts, and an *estimated*
//! energy figure (output tokens x a published factor). Real power draw is not
//! measured here; the estimate is labelled as such everywhere it is shown.

use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::{AppError, AppState};

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct DailyMetricRow {
    pub day: NaiveDate,
    pub requests: i64,
    pub tokens: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub spend_cents: f64,
    pub peer_routed: i64,
    pub energy_wh_est: f64,
    pub served_by: Value,
    /// The published factor behind `energy_wh_est`, in Wh per 1,000 output
    /// tokens. Shown on the Activity page so the estimate is traceable.
    #[sqlx(default)]
    pub energy_factor_wh_per_1k: Option<f64>,
    /// Where that factor comes from.
    #[sqlx(default)]
    pub energy_source_url: Option<String>,
    /// Who answered. None when the day's receipts are not all there any more.
    #[sqlx(skip)]
    pub answered_by: Option<AnsweredBy>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnsweredBy {
    pub this_computer: i64,
    /// Another computer here, including one model split over several.
    pub other_computer: i64,
    /// A backup service.
    pub backup: i64,
    /// Answered here, but the receipt does not say by which computer.
    pub unknown: i64,
}

async fn answered_by(
    pool: &PgPool,
    day: NaiveDate,
    requests: i64,
) -> Result<Option<AnsweredBy>, sqlx::Error> {
    let (start, end) = day_bounds_utc(day);
    let (total, this_computer, other_computer, backup): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), \
                count(*) FILTER (WHERE served_by IN ('lucid', 'strata') \
                    AND x_lucid_routed_via = 'local'), \
                count(*) FILTER (WHERE served_by IN ('lucid', 'strata') \
                    AND x_lucid_routed_via IN ('peer', 'coop', 'trusted-circle-sharded')), \
                count(*) FILTER (WHERE served_by NOT IN ('lucid', 'strata')) \
         FROM usage_receipts WHERE created_at >= $1 AND created_at < $2",
    )
    .bind(start)
    .bind(end)
    .fetch_one(pool)
    .await?;
    Ok((total == requests).then(|| AnsweredBy {
        this_computer,
        other_computer,
        backup,
        unknown: total - this_computer - other_computer - backup,
    }))
}

/// The reviewed published figure, used when the factors table has no `*` row.
///
/// Husom et al., "The Price of Prompting: Profiling Energy Use in Large
/// Language Models Inference" (MELODI), arXiv 2407.16893, Table III: llama3-8b
/// averages 1.34e-4 kWh per response over 255.2 response tokens, i.e. 0.525Wh
/// per 1,000 output tokens.
const DEFAULT_WH_PER_1K_OUTPUT_TOKENS: f64 = 0.525;
const DEFAULT_ENERGY_SOURCE_URL: &str = "https://arxiv.org/abs/2407.16893";

struct Factor {
    model_pattern: String,
    wh_per_1k_output_tokens: f64,
}

/// Pick the factor for a model: an exact match, then a `prefix*` pattern, then
/// the `*` default. Falls back to the cited published figure if the table is
/// empty.
fn factor_for(model: &str, factors: &[Factor]) -> f64 {
    if let Some(factor) = factors.iter().find(|f| f.model_pattern == model) {
        return factor.wh_per_1k_output_tokens;
    }
    if let Some(factor) = factors.iter().find(|f| {
        f.model_pattern
            .strip_suffix('*')
            .map(|prefix| !prefix.is_empty() && model.starts_with(prefix))
            .unwrap_or(false)
    }) {
        return factor.wh_per_1k_output_tokens;
    }
    factors
        .iter()
        .find(|f| f.model_pattern == "*")
        .map(|f| f.wh_per_1k_output_tokens)
        .unwrap_or(DEFAULT_WH_PER_1K_OUTPUT_TOKENS)
}

/// The factor and source shown next to the estimate: the `*` row when present,
/// otherwise the cited fallback.
async fn energy_source(pool: &PgPool) -> Result<(f64, String), AppError> {
    let row: Option<(f64, String)> = sqlx::query_as(
        "SELECT wh_per_1k_output_tokens::float8, source_url FROM energy_factors \
         WHERE model_pattern = '*'",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.unwrap_or_else(|| {
        (
            DEFAULT_WH_PER_1K_OUTPUT_TOKENS,
            DEFAULT_ENERGY_SOURCE_URL.to_string(),
        )
    }))
}

/// Convert a calendar day in the machine's local time zone to UTC bounds.
fn day_bounds_utc(day: NaiveDate) -> (DateTime<Utc>, DateTime<Utc>) {
    fn to_utc(day: NaiveDate) -> DateTime<Utc> {
        let naive = day.and_hms_opt(0, 0, 0).expect("midnight");
        Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|local| local.with_timezone(&Utc))
            .unwrap_or_else(|| DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc))
    }
    let next = day + Duration::days(1);
    (to_utc(day), to_utc(next))
}

/// Yesterday in local time, used by the scheduler and the default admin run.
pub fn yesterday_local() -> NaiveDate {
    Local::now().date_naive() - Duration::days(1)
}

/// Rebuild (or create) the daily row for `day` from usage receipts.
pub async fn run_for_day(pool: &PgPool, day: NaiveDate) -> Result<DailyMetricRow, AppError> {
    let (start, end) = day_bounds_utc(day);

    let (requests, tokens_in, tokens_out, spend_cents, peer_routed): (i64, i64, i64, i64, i64) =
        sqlx::query_as(
            "SELECT count(*)::bigint, \
                    COALESCE(sum(tokens_in), 0)::bigint, \
                    COALESCE(sum(tokens_out), 0)::bigint, \
                    COALESCE(ROUND(sum(spend_cents)), 0)::bigint, \
                    count(*) FILTER (WHERE served_by IS NOT NULL \
                        AND served_by NOT IN ('lucid', 'strata'))::bigint \
             FROM usage_receipts WHERE created_at >= $1 AND created_at < $2",
        )
        .bind(start)
        .bind(end)
        .fetch_one(pool)
        .await?;

    let provider_rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT COALESCE(served_by, 'unknown') AS provider, count(*)::bigint \
         FROM usage_receipts WHERE created_at >= $1 AND created_at < $2 \
         GROUP BY 1",
    )
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await?;
    let mut served_by = serde_json::Map::new();
    for (provider, count) in provider_rows {
        served_by.insert(provider, json!(count));
    }

    let factors: Vec<(String, f64)> =
        sqlx::query_as("SELECT model_pattern, wh_per_1k_output_tokens::float8 FROM energy_factors")
            .fetch_all(pool)
            .await?;
    let factors: Vec<Factor> = factors
        .into_iter()
        .map(|(model_pattern, wh_per_1k_output_tokens)| Factor {
            model_pattern,
            wh_per_1k_output_tokens,
        })
        .collect();

    let model_tokens: Vec<(String, i64)> = sqlx::query_as(
        "SELECT model, COALESCE(sum(tokens_out), 0)::bigint FROM usage_receipts \
         WHERE created_at >= $1 AND created_at < $2 GROUP BY model",
    )
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await?;
    let energy_wh_est: f64 = model_tokens
        .iter()
        .map(|(model, tokens_out)| (*tokens_out as f64 / 1000.0) * factor_for(model, &factors))
        .sum();

    let tokens = tokens_in + tokens_out;
    let mut row: DailyMetricRow = sqlx::query_as(
        "INSERT INTO daily_metrics \
         (day, requests, tokens, tokens_in, tokens_out, spend_cents, peer_routed, \
          energy_wh_est, served_by, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6::numeric, $7, $8::numeric, $9, now()) \
         ON CONFLICT (day) DO UPDATE SET \
             requests = EXCLUDED.requests, tokens = EXCLUDED.tokens, \
             tokens_in = EXCLUDED.tokens_in, tokens_out = EXCLUDED.tokens_out, \
             spend_cents = EXCLUDED.spend_cents, peer_routed = EXCLUDED.peer_routed, \
             energy_wh_est = EXCLUDED.energy_wh_est, served_by = EXCLUDED.served_by, \
             updated_at = now() \
         RETURNING day, requests, tokens, tokens_in, tokens_out, \
                   spend_cents::float8 AS spend_cents, peer_routed, \
                   energy_wh_est::float8 AS energy_wh_est, served_by",
    )
    .bind(day)
    .bind(requests)
    .bind(tokens)
    .bind(tokens_in)
    .bind(tokens_out)
    .bind(spend_cents)
    .bind(peer_routed)
    .bind(energy_wh_est)
    .bind(Value::Object(served_by))
    .fetch_one(pool)
    .await?;
    let (factor, source_url) = energy_source(pool).await?;
    row.energy_factor_wh_per_1k = Some(factor);
    row.energy_source_url = Some(source_url);
    row.answered_by = answered_by(pool, day, row.requests).await?;
    Ok(row)
}

/// The last `days` daily rows, newest first.
pub async fn list_daily(pool: &PgPool, days: i64) -> Result<Vec<DailyMetricRow>, AppError> {
    let rows = sqlx::query_as::<_, DailyMetricRow>(
        "SELECT day, requests, tokens, tokens_in, tokens_out, \
                spend_cents::float8 AS spend_cents, peer_routed, \
                energy_wh_est::float8 AS energy_wh_est, served_by \
         FROM daily_metrics ORDER BY day DESC LIMIT $1",
    )
    .bind(days.clamp(1, 90))
    .fetch_all(pool)
    .await?;
    let (factor, source_url) = energy_source(pool).await?;
    let mut listed = Vec::with_capacity(rows.len());
    for mut row in rows {
        row.energy_factor_wh_per_1k = Some(factor);
        row.energy_source_url = Some(source_url.clone());
        row.answered_by = answered_by(pool, row.day, row.requests).await?;
        listed.push(row);
    }
    Ok(listed)
}

const TICK_SECS: u64 = 300;

/// Daily at 00:05 local: write yesterday's metrics and expire guests.
///
/// The loop ticks every five minutes. The daily work runs once per local day
/// after 00:05; the extra ticks are cheap and keep the scheduler dependency-free.
pub async fn run_scheduler(state: AppState) {
    let mut ticker = tokio::time::interval(StdDuration::from_secs(TICK_SECS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_run: Option<NaiveDate> = None;
    loop {
        ticker.tick().await;
        let now = Local::now();
        let today = now.date_naive();
        if now.time() < chrono::NaiveTime::from_hms_opt(0, 5, 0).expect("valid time") {
            continue;
        }
        if last_run == Some(today) {
            continue;
        }
        let day = today - Duration::days(1);
        match run_for_day(&state.pool, day).await {
            Ok(row) => tracing::info!(%day, requests = row.requests, "daily metrics written"),
            Err(error) => tracing::error!(%error, %day, "daily metrics failed"),
        }
        match crate::guests::expire_due(&state, Utc::now()).await {
            Ok(count) => tracing::info!(count, "guest expiry sweep finished"),
            Err(error) => tracing::error!(%error, "guest expiry sweep failed"),
        }
        last_run = Some(today);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_factor_table_uses_the_cited_figure() {
        assert_eq!(factor_for("some-model", &[]), 0.525);
    }

    #[test]
    fn a_configured_default_row_wins_over_the_fallback() {
        let factors = vec![Factor {
            model_pattern: "*".to_string(),
            wh_per_1k_output_tokens: 0.4,
        }];
        assert_eq!(factor_for("some-model", &factors), 0.4);
    }
}
