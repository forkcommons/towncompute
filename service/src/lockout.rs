//! Lockout after repeated wrong passwords.
//!
//! Five wrong passwords for one account within 15 minutes lock that account
//! for 15 minutes. Twenty failures from one address within 15 minutes lock
//! that address for 15 minutes. Counters are rows in Postgres, so a restart
//! does not clear them. Unknown email addresses are counted too, so a locked
//! account and a locked made-up address answer the same way.

use std::net::{IpAddr, SocketAddr};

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
///
/// Behind a trusted proxy that does not say who the visitor is, the answer is
/// `unknown`: not an address, so the routes for local computers refuse it, and
/// one shared key for the limits.
pub fn request_ip(headers: &HeaderMap, peer: Option<IpAddr>, trusted_proxies: &[IpAddr]) -> String {
    let Some(peer) = peer.map(|address| address.to_canonical()) else {
        return "local".to_string();
    };
    let trusted = |ip: IpAddr| {
        trusted_proxies
            .iter()
            .any(|proxy| proxy.to_canonical() == ip)
    };
    if !trusted(peer) {
        return peer.to_string();
    }
    forwarded_visitor(headers, trusted)
        .map(|address| address.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// The visitor a trusted proxy names. Each proxy adds the address it was
/// reached from on the right, so this is the right-most address that is not one
/// of our proxies; anything further left is whatever the visitor chose to send.
fn forwarded_visitor(headers: &HeaderMap, trusted: impl Fn(IpAddr) -> bool) -> Option<IpAddr> {
    let lines: Vec<_> = headers
        .get_all("x-forwarded-for")
        .iter()
        .map(|value| String::from_utf8_lossy(value.as_bytes()))
        .collect();
    if lines.is_empty() {
        let value = headers.get("x-real-ip")?.to_str().ok()?;
        return forwarded_address(value);
    }
    let mut first = None;
    for item in lines.iter().flat_map(|line| line.split(',')).rev() {
        let address = forwarded_address(item)?;
        if !trusted(address) {
            return Some(address);
        }
        first = Some(address);
    }
    // Every hop is one of the proxies, so the first of them is who asked.
    first
}

/// One forwarded item: an address, with or without a port.
fn forwarded_address(item: &str) -> Option<IpAddr> {
    let item = item.trim();
    let bare = item
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(item);
    bare.parse::<IpAddr>()
        .ok()
        .or_else(|| item.parse::<SocketAddr>().ok().map(|socket| socket.ip()))
        .map(|address| address.to_canonical())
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
        // An address with a port is that address.
        for (item, address) in [
            ("203.0.113.7:51234", "203.0.113.7"),
            ("[2001:db8::1]:443", "2001:db8::1"),
            ("[2001:db8::1]", "2001:db8::1"),
            ("::ffff:203.0.113.8", "203.0.113.8"),
        ] {
            headers.insert("x-forwarded-for", item.parse().unwrap());
            assert_eq!(request_ip(&headers, Some(proxy), &trusted), address);
        }
        // Text that is not an address is never read as the proxy or as an
        // address further left.
        for items in ["1.2.3.4, unknown", "nonsense", "192.168.1.5, ", ""] {
            headers.insert("x-forwarded-for", items.parse().unwrap());
            assert_eq!(request_ip(&headers, Some(proxy), &trusted), "unknown");
        }
        // A proxy that names no visitor at all.
        headers.clear();
        assert_eq!(request_ip(&headers, Some(proxy), &trusted), "unknown");
        headers.insert("x-real-ip", "203.0.113.7:51234".parse().unwrap());
        assert_eq!(request_ip(&headers, Some(proxy), &trusted), "203.0.113.7");
        // Every hop is one of the proxies: the first of them asked.
        headers.clear();
        headers.insert("x-forwarded-for", "10.0.0.2".parse().unwrap());
        assert_eq!(request_ip(&headers, Some(proxy), &trusted), "10.0.0.2");
        // IPv4 written as IPv6 is the same address, for the peer and the list.
        let mapped: std::net::IpAddr = "::ffff:10.0.0.1".parse().unwrap();
        headers.insert(
            "x-forwarded-for",
            "203.0.113.4, ::ffff:10.0.0.2".parse().unwrap(),
        );
        assert_eq!(request_ip(&headers, Some(mapped), &trusted), "203.0.113.4");
        assert_eq!(
            request_ip(&headers, Some(proxy), &[mapped, inner]),
            "203.0.113.4"
        );
    }
}
