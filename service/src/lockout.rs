//! Lockout after repeated wrong passwords.
//!
//! Five wrong passwords for one account within 15 minutes lock that account
//! for 15 minutes. Twenty failures from one address within 15 minutes lock
//! that address for 15 minutes. Counters are rows in Postgres, so a restart
//! does not clear them. Unknown email addresses are counted too, so a locked
//! account and a locked made-up address answer the same way.

use axum::http::HeaderMap;
use chrono::{DateTime, Duration, Utc};
use sqlx::PgPool;

pub const ACCOUNT_LIMIT: i64 = 5;
pub const IP_LIMIT: i64 = 20;
pub const WINDOW_MINUTES: i64 = 15;
pub const LOCK_MINUTES: i64 = 15;

/// How the sign-in route should treat this account and address right now.
#[derive(Debug, Clone, Copy)]
pub struct Lock {
    pub until: DateTime<Utc>,
    pub minutes_left: i64,
}

pub fn minutes_left(until: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    let seconds = (until - now).num_seconds().max(1);
    (seconds + 59) / 60
}

/// The caller's address: `X-Forwarded-For` when a reverse proxy sets it,
/// otherwise `X-Real-IP`, otherwise the shared key `local`. The headers are
/// only useful behind a proxy the organization controls; a direct visitor on
/// the local network falls back to `local`, which still limits a flood.
pub fn request_ip(headers: &HeaderMap) -> String {
    if let Some(value) = headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
    {
        if let Some(first) = value.split(',').next() {
            let first = first.trim();
            if !first.is_empty() {
                return first.to_string();
            }
        }
    }
    if let Some(value) = headers
        .get("x-real-ip")
        .and_then(|value| value.to_str().ok())
    {
        let value = value.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    "local".to_string()
}

/// Any lock that applies to this sign-in. The account lock is reported first.
pub async fn check(
    pool: &PgPool,
    account_key: &str,
    ip_key: &str,
    now: DateTime<Utc>,
) -> Result<Option<Lock>, sqlx::Error> {
    for (scope, key) in [("account", account_key), ("ip", ip_key)] {
        let until: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT until FROM login_lockouts WHERE scope = $1 AND key = $2 AND until > $3",
        )
        .bind(scope)
        .bind(key)
        .bind(now)
        .fetch_optional(pool)
        .await?;
        if let Some(until) = until {
            return Ok(Some(Lock {
                until,
                minutes_left: minutes_left(until, now),
            }));
        }
    }
    Ok(None)
}

/// Count one failure and lock the account or address when its limit is
/// reached. Returns `(failures_in_window, Some(until))` when this failure
/// locked it.
pub async fn record_failure(
    pool: &PgPool,
    scope: &str,
    key: &str,
    limit: i64,
    now: DateTime<Utc>,
) -> Result<(i64, Option<DateTime<Utc>>), sqlx::Error> {
    sqlx::query("INSERT INTO login_failures (scope, key, created_at) VALUES ($1, $2, $3)")
        .bind(scope)
        .bind(key)
        .bind(now)
        .execute(pool)
        .await?;
    let failures: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM login_failures \
         WHERE scope = $1 AND key = $2 AND created_at > $3",
    )
    .bind(scope)
    .bind(key)
    .bind(now - Duration::minutes(WINDOW_MINUTES))
    .fetch_one(pool)
    .await?;
    if failures >= limit {
        let until = now + Duration::minutes(LOCK_MINUTES);
        sqlx::query(
            "INSERT INTO login_lockouts (scope, key, until) VALUES ($1, $2, $3) \
             ON CONFLICT (scope, key) DO UPDATE SET until = EXCLUDED.until",
        )
        .bind(scope)
        .bind(key)
        .bind(until)
        .execute(pool)
        .await?;
        return Ok((failures, Some(until)));
    }
    Ok((failures, None))
}

/// Clear one counter and any lock on it. Called after a successful sign-in
/// (the account counter) and by an admin unlocking an account.
pub async fn clear(pool: &PgPool, scope: &str, key: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM login_failures WHERE scope = $1 AND key = $2")
        .bind(scope)
        .bind(key)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM login_lockouts WHERE scope = $1 AND key = $2")
        .bind(scope)
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

/// The account key: a normalized email address.
pub fn account_key(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minutes_left_rounds_up() {
        let now = Utc::now();
        assert_eq!(minutes_left(now + Duration::seconds(1), now), 1);
        assert_eq!(minutes_left(now + Duration::seconds(60), now), 1);
        assert_eq!(minutes_left(now + Duration::seconds(61), now), 2);
        assert_eq!(minutes_left(now + Duration::minutes(15), now), 15);
    }

    #[test]
    fn request_ip_prefers_forwarded_for() {
        let mut headers = HeaderMap::new();
        assert_eq!(request_ip(&headers), "local");
        headers.insert("x-real-ip", "10.0.0.9".parse().unwrap());
        assert_eq!(request_ip(&headers), "10.0.0.9");
        headers.insert("x-forwarded-for", "203.0.113.4, 10.0.0.1".parse().unwrap());
        assert_eq!(request_ip(&headers), "203.0.113.4");
    }
}
