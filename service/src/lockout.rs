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

/// The caller's address.
///
/// `X-Forwarded-For` / `X-Real-IP` are trusted only when the socket peer is a
/// configured trusted proxy (see `TOWNCOMPUTE_TRUSTED_PROXIES`). A direct
/// visitor cannot rotate or spoof them to evade the per-address limit or lock
/// somebody else out. Without a peer address (a bare test request) the shared
/// key `local` still limits a flood.
pub fn request_ip(
    headers: &HeaderMap,
    peer: Option<std::net::IpAddr>,
    trusted_proxies: &[std::net::IpAddr],
) -> String {
    let peer_is_trusted = peer
        .map(|address| trusted_proxies.contains(&address))
        .unwrap_or(false);
    if peer_is_trusted {
        // Each proxy adds the address it was reached from on the right, so the
        // visitor is the right-most address that is not one of our proxies.
        // Anything further left is whatever the visitor chose to send.
        let lines: Vec<_> = headers
            .get_all("x-forwarded-for")
            .iter()
            .map(|value| String::from_utf8_lossy(value.as_bytes()))
            .collect();
        let mut items = lines
            .iter()
            .flat_map(|line| line.split(','))
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .rev()
            .peekable();
        if items.peek().is_some() {
            let visitor = items
                .map(|item| item.parse::<std::net::IpAddr>().ok())
                .find(|address| address.is_none_or(|ip| !trusted_proxies.contains(&ip)))
                .flatten();
            if let Some(address) = visitor.or(peer) {
                return address.to_string();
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
    }
    match peer {
        Some(address) => address.to_string(),
        None => "local".to_string(),
    }
}

/// Count one request against `scope`/`key` and say whether it is allowed.
/// Rows older than `window_minutes` are ignored; cleanup deletes them later.
pub async fn allow(
    pool: &PgPool,
    scope: &str,
    key: &str,
    limit: i64,
    window_minutes: i64,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM request_throttles \
         WHERE scope = $1 AND key = $2 AND created_at > $3",
    )
    .bind(scope)
    .bind(key)
    .bind(now - Duration::minutes(window_minutes))
    .fetch_one(pool)
    .await?;
    if count >= limit {
        return Ok(false);
    }
    sqlx::query("INSERT INTO request_throttles (scope, key, created_at) VALUES ($1, $2, $3)")
        .bind(scope)
        .bind(key)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(true)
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
    fn request_ip_prefers_forwarded_for_only_from_a_trusted_proxy() {
        let mut headers = HeaderMap::new();
        assert_eq!(request_ip(&headers, None, &[]), "local");
        headers.insert("x-real-ip", "10.0.0.9".parse().unwrap());
        assert_eq!(request_ip(&headers, None, &[]), "local");
        headers.insert("x-forwarded-for", "203.0.113.4, 10.0.0.1".parse().unwrap());

        let proxy: std::net::IpAddr = "10.0.0.1".parse().unwrap();
        let visitor: std::net::IpAddr = "192.0.2.7".parse().unwrap();
        // A direct visitor cannot use the headers.
        assert_eq!(request_ip(&headers, Some(visitor), &[proxy]), "192.0.2.7");
        // A configured proxy's header is honored.
        assert_eq!(request_ip(&headers, Some(proxy), &[proxy]), "203.0.113.4");
    }

    #[test]
    fn request_ip_ignores_addresses_the_visitor_wrote_themselves() {
        let proxy: std::net::IpAddr = "10.0.0.1".parse().unwrap();
        let inner: std::net::IpAddr = "10.0.0.2".parse().unwrap();
        let trusted = [proxy, inner];
        let mut headers = HeaderMap::new();
        // The visitor sent the first item; the proxy added the second.
        headers.insert("x-forwarded-for", "1.2.3.4, 203.0.113.4".parse().unwrap());
        assert_eq!(request_ip(&headers, Some(proxy), &trusted), "203.0.113.4");
        // Trusted proxies in the chain are skipped.
        headers.insert(
            "x-forwarded-for",
            "1.2.3.4, 203.0.113.4, 10.0.0.2".parse().unwrap(),
        );
        assert_eq!(request_ip(&headers, Some(proxy), &trusted), "203.0.113.4");
        // A proxy that adds its own header line instead of extending the first.
        headers.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
        headers.append("x-forwarded-for", "203.0.113.9".parse().unwrap());
        assert_eq!(request_ip(&headers, Some(proxy), &trusted), "203.0.113.9");
        // Anything that is not an address falls back to the proxy itself.
        headers.insert("x-forwarded-for", "1.2.3.4, nonsense".parse().unwrap());
        assert_eq!(request_ip(&headers, Some(proxy), &trusted), "10.0.0.1");
    }
}
