//! DNS-01 challenge support (ACME plan step 7, part B).
//!
//! A hub on a private network has no open port for http-01, so it proves
//! domain control with a TXT record at `_acme-challenge.<domain>` instead. A
//! `DnsProvider` writes and removes that record; a resolver wait makes sure
//! the record is visible in public DNS before the certificate authority is
//! asked to validate it.
//!
//! Only Hostinger is built. The provider token is held in a wrapper whose
//! `Debug` redacts it, and every request is checked against the rule that the
//! service may only ever touch `_acme-challenge` records: this code cannot
//! rewrite (or wipe) any other DNS record, and it never calls Hostinger's
//! zone-reset or snapshot-restore endpoints.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration as StdDuration;

use serde_json::{json, Value};

/// The default Hostinger API base URL. Tests point this at a mock server.
pub const HOSTINGER_API_BASE: &str = "https://developers.hostinger.com";
/// The record name prefix ACME DNS-01 uses. Nothing else may be written.
pub const ACME_PREFIX: &str = "_acme-challenge";
/// Seconds between public-DNS lookups while waiting for a TXT record.
pub const PROPAGATION_INTERVAL_SECS: u64 = 10;
/// Give up waiting for public DNS after this many seconds.
pub const PROPAGATION_TIMEOUT_SECS: u64 = 300;

#[derive(Debug, thiserror::Error)]
pub enum DnsError {
    /// The request would touch something this service must never change.
    #[error("{0}")]
    Refused(String),
    /// The DNS provider could not write or delete the record.
    #[error("{0}")]
    Provider(String),
    /// The TXT record never showed up in public DNS.
    #[error("{0}")]
    Propagation(String),
}

/// Writes and removes the `_acme-challenge` TXT record for one domain.
#[async_trait::async_trait]
pub trait DnsProvider: Send + Sync {
    async fn create_txt(&self, fqdn: &str, value: &str) -> Result<(), DnsError>;
    /// Remove only `value` from the TXT set at `fqdn`, leaving any other
    /// values there (a wildcard and an apex share one name).
    async fn delete_txt(&self, fqdn: &str, value: &str) -> Result<(), DnsError>;
}

/// The API token. `Debug` never prints it, so it cannot leak through a log line
/// or a `{:?}` of a settings struct.
#[derive(Clone)]
pub struct ApiToken(String);

impl ApiToken {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The plain token, for the `Authorization` header only.
    fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiToken(<redacted>)")
    }
}

/// Trim a domain and drop a trailing dot, so `hub.example.com.` and
/// `hub.example.com` are the same name.
fn normalized(domain: &str) -> String {
    domain.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// The last two labels: `towncompute.net` for `hub.towncompute.net`.
fn last_two_labels(domain: &str) -> Option<String> {
    let labels: Vec<&str> = domain
        .split('.')
        .filter(|label| !label.is_empty())
        .collect();
    if labels.len() < 2 {
        return None;
    }
    Some(labels[labels.len() - 2..].join("."))
}

/// The zone (registered domain, `towncompute.net`) and the record name relative
/// to it (`_acme-challenge.hub`) for `hub.towncompute.net`.
///
/// `configured_zone` is the `acme_dns_zone` setting; when empty the last two
/// labels of `domain` are used. A multi-label name such as
/// `a.b.towncompute.net` gives `_acme-challenge.a.b`; the apex gives
/// `_acme-challenge`.
pub fn zone_and_name(
    domain: &str,
    configured_zone: Option<&str>,
) -> Result<(String, String), DnsError> {
    let domain = normalized(domain);
    if domain.is_empty() {
        return Err(DnsError::Refused("the domain is empty".into()));
    }
    let zone = match configured_zone
        .map(normalized)
        .filter(|zone| !zone.is_empty())
    {
        Some(zone) => zone,
        None => last_two_labels(&domain).ok_or_else(|| {
            DnsError::Refused(format!(
                "{domain} needs at least two labels, or set the DNS zone in Settings"
            ))
        })?,
    };
    let relative = if domain == zone {
        String::new()
    } else if let Some(rest) = domain.strip_suffix(&format!(".{zone}")) {
        rest.to_string()
    } else {
        return Err(DnsError::Refused(format!(
            "{domain} is not inside the DNS zone {zone}"
        )));
    };
    let name = if relative.is_empty() {
        ACME_PREFIX.to_string()
    } else {
        format!("{ACME_PREFIX}.{relative}")
    };
    check_acme_name(&name)?;
    Ok((zone, name))
}

/// The zone and the record name relative to it for a full record name such as
/// `_acme-challenge.hub.towncompute.net`. Unlike [`zone_and_name`], the name is
/// already the record to write, so the `_acme-challenge` prefix is not added
/// again. Refuses a name outside the zone.
pub fn zone_and_record_name(
    record: &str,
    configured_zone: Option<&str>,
) -> Result<(String, String), DnsError> {
    let record = normalized(record);
    if record.is_empty() {
        return Err(DnsError::Refused("the DNS record name is empty".into()));
    }
    let zone = match configured_zone
        .map(normalized)
        .filter(|zone| !zone.is_empty())
    {
        Some(zone) => zone,
        None => last_two_labels(&record).ok_or_else(|| {
            DnsError::Refused(format!(
                "{record} needs at least two labels, or set the DNS zone in Settings"
            ))
        })?,
    };
    let name = if record == zone {
        String::new()
    } else if let Some(rest) = record.strip_suffix(&format!(".{zone}")) {
        rest.to_string()
    } else {
        return Err(DnsError::Refused(format!(
            "{record} is not inside the DNS zone {zone}"
        )));
    };
    check_acme_name(&name)?;
    Ok((zone, name))
}

/// Refuse anything that is not an `_acme-challenge` record. Every provider call
/// goes through this, so a bug elsewhere cannot rewrite other DNS records.
pub fn check_acme_name(name: &str) -> Result<(), DnsError> {
    let name = name.trim_end_matches('.');
    let allowed = name == ACME_PREFIX
        || name
            .strip_prefix(ACME_PREFIX)
            .is_some_and(|rest| rest.starts_with('.') && rest.len() > 1);
    if !allowed {
        return Err(DnsError::Refused(format!(
            "refusing to change {name:?}: only _acme-challenge records may be changed"
        )));
    }
    if name.contains("..") || name.split('.').any(|label| label.is_empty()) {
        return Err(DnsError::Refused(format!(
            "{name:?} is not a valid DNS name"
        )));
    }
    Ok(())
}

/// The exact `PUT` body. `overwrite` must stay `false` so a second TXT value
/// (or any other record with the same name) is never wiped.
pub fn create_body(name: &str, value: &str) -> Value {
    json!({
        "overwrite": false,
        "zone": [{
            "name": name,
            "type": "TXT",
            "ttl": 300,
            "records": [{ "content": value }],
        }],
    })
}

/// The exact `DELETE` body. Hostinger can only delete a whole (name, type)
/// set, so this is used only after the last value has been removed.
pub fn delete_body(name: &str) -> Value {
    json!({
        "filters": [{ "name": name, "type": "TXT" }],
    })
}

/// The `PUT` body that writes back a TXT set with one value removed.
pub fn update_body(name: &str, ttl: i64, contents: &[String]) -> Value {
    json!({
        "overwrite": true,
        "zone": [{
            "name": name,
            "type": "TXT",
            "ttl": ttl,
            "records": contents.iter().map(|content| json!({ "content": content })).collect::<Vec<_>>(),
        }],
    })
}

/// One record set as the Hostinger zone list returns it.
#[derive(Debug, serde::Deserialize)]
struct ZoneRecordSet {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    ttl: Option<i64>,
    #[serde(default)]
    records: Vec<ZoneRecordValue>,
}

#[derive(Debug, serde::Deserialize)]
struct ZoneRecordValue {
    content: String,
}

/// Turn a Hostinger status code into a plain-words error. Never includes the
/// token or the request headers.
fn provider_error(status: u16, body: &str) -> DnsError {
    let detail: String = body.chars().take(300).collect();
    match status {
        401 | 403 => DnsError::Provider(
            "Hostinger rejected the API token (401). Check the token in Settings.".into(),
        ),
        422 => DnsError::Provider(format!(
            "Hostinger did not accept the DNS record (422): {detail}"
        )),
        429 => {
            DnsError::Provider("Hostinger is rate limiting this hub (429). Try again later.".into())
        }
        other => DnsError::Provider(format!(
            "Hostinger DNS request failed with status {other}: {detail}"
        )),
    }
}

/// The Hostinger DNS API implementation.
pub struct HostingerProvider {
    http: reqwest::Client,
    base_url: String,
    token: ApiToken,
    /// The registered domain (`towncompute.net`), or empty to use the last two
    /// labels of each request's name.
    zone: Option<String>,
}

impl fmt::Debug for HostingerProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostingerProvider")
            .field("base_url", &self.base_url)
            .field("zone", &self.zone)
            .field("token", &self.token)
            .finish()
    }
}

impl HostingerProvider {
    /// Build from the saved settings. The base URL can be overridden by
    /// `TOWNCOMPUTE_HOSTINGER_API_BASE` (tests use this).
    pub fn new(token: ApiToken, zone: Option<String>) -> Self {
        Self::with_base_url(token, zone, hostinger_base_from_env())
    }

    pub fn with_base_url(
        token: ApiToken,
        zone: Option<String>,
        base_url: impl Into<String>,
    ) -> Self {
        Self {
            http: reqwest::Client::new(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            token,
            zone: zone
                .map(|zone| normalized(&zone))
                .filter(|zone| !zone.is_empty()),
        }
    }

    /// `https://developers.hostinger.com/api/dns/v1/zones/towncompute.net`
    fn zone_url(&self, zone: &str) -> String {
        format!("{}/api/dns/v1/zones/{}", self.base_url, zone)
    }

    fn prepare(&self, fqdn: &str) -> Result<(String, String), DnsError> {
        zone_and_record_name(fqdn, self.zone.as_deref())
    }

    async fn send(&self, request: reqwest::RequestBuilder, action: &str) -> Result<(), DnsError> {
        let response = request
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(|error| {
                DnsError::Provider(format!("Hostinger DNS {action} failed: {error}"))
            })?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(());
        }
        let body = response.text().await.unwrap_or_default();
        Err(provider_error(status, &body))
    }

    /// Read every record set in the zone. Used to strip one TXT value without
    /// deleting the other values that share the challenge name.
    async fn get_zone(&self, zone: &str) -> Result<Vec<ZoneRecordSet>, DnsError> {
        let response = self
            .http
            .get(self.zone_url(zone))
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(|error| DnsError::Provider(format!("Hostinger DNS read failed: {error}")))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let body = response.text().await.unwrap_or_default();
            return Err(provider_error(status, &body));
        }
        response
            .json::<Vec<ZoneRecordSet>>()
            .await
            .map_err(|error| DnsError::Provider(format!("Hostinger DNS read failed: {error}")))
    }
}

#[async_trait::async_trait]
impl DnsProvider for HostingerProvider {
    async fn create_txt(&self, fqdn: &str, value: &str) -> Result<(), DnsError> {
        let (zone, name) = self.prepare(fqdn)?;
        let request = self
            .http
            .put(self.zone_url(&zone))
            .json(&create_body(&name, value));
        self.send(request, "record create").await
    }

    async fn delete_txt(&self, fqdn: &str, value: &str) -> Result<(), DnsError> {
        let (zone, name) = self.prepare(fqdn)?;
        let sets = self.get_zone(&zone).await?;
        let Some(set) = sets
            .iter()
            .find(|set| set.name == name && set.kind.eq_ignore_ascii_case("TXT"))
        else {
            return Ok(());
        };
        // Hostinger may store a TXT value quoted. Keep every value that is not
        // the one this order created.
        let quoted = format!("\"{value}\"");
        let remaining: Vec<String> = set
            .records
            .iter()
            .map(|record| record.content.clone())
            .filter(|content| content != value && content != &quoted)
            .collect();
        if remaining.len() == set.records.len() {
            return Ok(());
        }
        if remaining.is_empty() {
            let request = self
                .http
                .delete(self.zone_url(&zone))
                .json(&delete_body(&name));
            return self.send(request, "record delete").await;
        }
        let ttl = set.ttl.unwrap_or(300);
        let request = self
            .http
            .put(self.zone_url(&zone))
            .json(&update_body(&name, ttl, &remaining));
        self.send(request, "record update").await
    }
}

fn hostinger_base_from_env() -> String {
    std::env::var("TOWNCOMPUTE_HOSTINGER_API_BASE")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| HOSTINGER_API_BASE.to_string())
}

/// Poll `lookup` until `value` appears among the TXT strings at `fqdn`, or the
/// attempt budget runs out. Kept generic so the timeout path needs no network.
pub async fn wait_for_txt_with<F, Fut>(
    fqdn: &str,
    value: &str,
    interval: StdDuration,
    attempts: u32,
    lookup: F,
) -> Result<(), DnsError>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<String>, String>>,
{
    let mut last_error = None;
    for attempt in 1..=attempts.max(1) {
        match lookup(fqdn.to_string()).await {
            Ok(values) if values.iter().any(|found| found == value) => return Ok(()),
            Ok(_) => {}
            Err(error) => {
                tracing::debug!(%fqdn, %error, "TXT lookup failed while waiting for DNS");
                last_error = Some(error);
            }
        }
        if attempt < attempts {
            tokio::time::sleep(interval).await;
        }
    }
    let seconds = interval.as_secs().saturating_mul(u64::from(attempts));
    let suffix = last_error
        .map(|error| format!(" (last lookup error: {error})"))
        .unwrap_or_default();
    Err(DnsError::Propagation(format!(
        "the TXT record at {fqdn} was not visible in public DNS after {seconds} seconds{suffix}"
    )))
}

/// Wait the standard 10 s / 5 min for the record to reach public DNS.
pub async fn wait_for_txt(fqdn: &str, value: &str) -> Result<(), DnsError> {
    let resolver = public_resolver()?;
    wait_for_txt_with(
        fqdn,
        value,
        StdDuration::from_secs(PROPAGATION_INTERVAL_SECS),
        (PROPAGATION_TIMEOUT_SECS / PROPAGATION_INTERVAL_SECS) as u32,
        move |name| {
            let resolver = resolver.clone();
            async move { lookup_txt(&resolver, &name).await }
        },
    )
    .await
}

/// The public resolvers to ask. `TOWNCOMPUTE_ACME_DNS_RESOLVERS` (comma
/// separated `ip` or `ip:port`) overrides the defaults, for tests.
fn resolver_config() -> hickory_resolver::config::ResolverConfig {
    use hickory_resolver::config::{ConnectionConfig, NameServerConfig, ResolverConfig};

    let configured = std::env::var("TOWNCOMPUTE_ACME_DNS_RESOLVERS")
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .filter_map(|part| {
                    part.parse::<SocketAddr>().ok().or_else(|| {
                        part.parse::<IpAddr>()
                            .ok()
                            .map(|ip| SocketAddr::new(ip, 53))
                    })
                })
                .collect::<Vec<_>>()
        })
        .filter(|servers| !servers.is_empty())
        .unwrap_or_else(|| {
            vec![
                SocketAddr::new(IpAddr::from([1, 1, 1, 1]), 53),
                SocketAddr::new(IpAddr::from([8, 8, 8, 8]), 53),
            ]
        });

    let name_servers = configured
        .into_iter()
        .map(|server| {
            let mut udp = ConnectionConfig::udp();
            udp.port = server.port();
            let mut tcp = ConnectionConfig::tcp();
            tcp.port = server.port();
            NameServerConfig::new(server.ip(), true, vec![udp, tcp])
        })
        .collect();
    ResolverConfig::from_name_servers(name_servers)
}

fn public_resolver() -> Result<hickory_resolver::TokioResolver, DnsError> {
    use hickory_resolver::net::runtime::TokioRuntimeProvider;
    hickory_resolver::TokioResolver::builder_with_config(
        resolver_config(),
        TokioRuntimeProvider::default(),
    )
    .build()
    .map_err(|error| DnsError::Propagation(format!("could not make a DNS resolver: {error}")))
}

async fn lookup_txt(
    resolver: &hickory_resolver::TokioResolver,
    fqdn: &str,
) -> Result<Vec<String>, String> {
    use hickory_resolver::proto::rr::RData;

    let lookup = resolver
        .txt_lookup(format!("{}.", fqdn.trim_end_matches('.')))
        .await
        .map_err(|error| error.to_string())?;
    let mut values = Vec::new();
    for record in lookup.answers() {
        if let RData::TXT(txt) = &record.data {
            let joined: String = txt
                .txt_data
                .iter()
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect();
            values.push(joined);
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apex_name_is_just_the_prefix() {
        assert_eq!(
            zone_and_name("towncompute.net", None).unwrap(),
            ("towncompute.net".into(), "_acme-challenge".into())
        );
    }

    #[test]
    fn one_label_sits_under_the_apex() {
        assert_eq!(
            zone_and_name("hub.towncompute.net", None).unwrap(),
            ("towncompute.net".into(), "_acme-challenge.hub".into())
        );
    }

    #[test]
    fn many_labels_are_kept_whole() {
        assert_eq!(
            zone_and_name("a.b.towncompute.net", None).unwrap(),
            ("towncompute.net".into(), "_acme-challenge.a.b".into())
        );
    }

    #[test]
    fn a_configured_zone_wins() {
        assert_eq!(
            zone_and_name("hub.towncompute.net", Some("towncompute.net")).unwrap(),
            ("towncompute.net".into(), "_acme-challenge.hub".into())
        );
        assert_eq!(
            zone_and_name("a.b.towncompute.net", Some("b.towncompute.net")).unwrap(),
            ("b.towncompute.net".into(), "_acme-challenge.a".into())
        );
    }

    #[test]
    fn a_domain_outside_the_zone_is_refused() {
        assert!(zone_and_name("hub.other.net", Some("towncompute.net")).is_err());
    }

    #[test]
    fn a_trailing_dot_and_case_do_not_matter() {
        assert_eq!(
            zone_and_name("Hub.TownCompute.NET.", None).unwrap(),
            ("towncompute.net".into(), "_acme-challenge.hub".into())
        );
    }

    #[test]
    fn a_single_label_domain_needs_a_zone() {
        assert!(zone_and_name("localhost", None).is_err());
        assert_eq!(
            zone_and_name("a.b", None).unwrap(),
            ("a.b".into(), "_acme-challenge".into())
        );
    }

    #[test]
    fn only_acme_challenge_names_are_allowed() {
        assert!(check_acme_name("_acme-challenge").is_ok());
        assert!(check_acme_name("_acme-challenge.hub").is_ok());
        assert!(check_acme_name("_acme-challenge.a.b").is_ok());
        for bad in [
            "",
            "hub",
            "www",
            "_acme-challengeevil.hub",
            "_acme",
            "acme-challenge.hub",
            "_acme-challenge..hub",
        ] {
            assert!(check_acme_name(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn create_body_never_overwrites() {
        let body = create_body("_acme-challenge.hub", "token-value");
        assert_eq!(
            body,
            json!({
                "overwrite": false,
                "zone": [{
                    "name": "_acme-challenge.hub",
                    "type": "TXT",
                    "ttl": 300,
                    "records": [{ "content": "token-value" }],
                }],
            })
        );
        assert_eq!(body["overwrite"], json!(false));
    }

    #[test]
    fn delete_body_filters_to_the_txt_name_only() {
        assert_eq!(
            delete_body("_acme-challenge.hub"),
            json!({ "filters": [{ "name": "_acme-challenge.hub", "type": "TXT" }] })
        );
    }

    #[test]
    fn update_body_keeps_only_the_surviving_values() {
        assert_eq!(
            update_body("_acme-challenge.hub", 300, &["value-to-keep".to_string()]),
            json!({
                "overwrite": true,
                "zone": [{
                    "name": "_acme-challenge.hub",
                    "type": "TXT",
                    "ttl": 300,
                    "records": [{ "content": "value-to-keep" }],
                }],
            })
        );
    }

    #[test]
    fn provider_error_messages_are_plain_words() {
        let unauthorized = provider_error(401, "").to_string();
        assert!(unauthorized.contains("API token"), "{unauthorized}");
        assert!(!unauthorized.contains("Bearer"));
        let rejected = provider_error(422, "bad record").to_string();
        assert!(rejected.contains("422"), "{rejected}");
        assert!(rejected.contains("bad record"), "{rejected}");
    }

    #[test]
    fn the_token_is_never_printed_by_debug() {
        let provider = HostingerProvider::with_base_url(
            ApiToken::new("hostinger-secret-token"),
            Some("towncompute.net".into()),
            "http://127.0.0.1:1",
        );
        let printed = format!("{provider:?}");
        assert!(!printed.contains("hostinger-secret-token"), "{printed}");
        assert!(printed.contains("redacted"), "{printed}");
    }

    #[test]
    fn a_name_outside_acme_challenge_never_reaches_the_provider() {
        // `prepare` is what both provider calls run before any request.
        let provider = HostingerProvider::with_base_url(
            ApiToken::new("token"),
            Some("towncompute.net".into()),
            "http://127.0.0.1:1",
        );
        assert!(matches!(
            provider.prepare("evil.towncompute.net"),
            Err(DnsError::Refused(_))
        ));
        // The full record name keeps its one `_acme-challenge` prefix.
        assert_eq!(
            provider
                .prepare("_acme-challenge.hub.towncompute.net")
                .unwrap(),
            ("towncompute.net".into(), "_acme-challenge.hub".into())
        );
        assert_eq!(
            provider
                .prepare("_acme-challenge.a.b.towncompute.net")
                .unwrap(),
            ("towncompute.net".into(), "_acme-challenge.a.b".into())
        );
    }

    #[test]
    fn a_record_name_outside_the_zone_is_refused() {
        assert!(matches!(
            zone_and_record_name("_acme-challenge.hub.other.net", Some("towncompute.net")),
            Err(DnsError::Refused(_))
        ));
        // The apex record is directly under the zone.
        assert_eq!(
            zone_and_record_name("_acme-challenge.towncompute.net", Some("towncompute.net"))
                .unwrap(),
            ("towncompute.net".into(), "_acme-challenge".into())
        );
    }

    #[tokio::test]
    async fn propagation_succeeds_when_the_value_appears() {
        let result = wait_for_txt_with(
            "_acme-challenge.hub.example",
            "the-value",
            StdDuration::from_millis(1),
            3,
            |_| async { Ok(vec!["other".to_string(), "the-value".to_string()]) },
        )
        .await;
        assert!(result.is_ok(), "{result:?}");
    }

    #[tokio::test]
    async fn propagation_times_out_with_a_clear_message() {
        let result = wait_for_txt_with(
            "_acme-challenge.hub.example",
            "the-value",
            StdDuration::from_millis(1),
            3,
            |_| async { Ok(vec!["other".to_string()]) },
        )
        .await;
        let error = result.expect_err("must time out").to_string();
        assert!(error.contains("was not visible"), "{error}");
        assert!(error.contains("_acme-challenge.hub.example"), "{error}");
    }

    #[tokio::test]
    async fn propagation_survives_lookup_errors_until_the_last_attempt() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let result = wait_for_txt_with(
            "_acme-challenge.hub.example",
            "the-value",
            StdDuration::from_millis(1),
            3,
            move |_| {
                let seen = seen.clone();
                async move {
                    if seen.fetch_add(1, Ordering::SeqCst) == 2 {
                        Ok(vec!["the-value".to_string()])
                    } else {
                        Err("resolver busy".to_string())
                    }
                }
            },
        )
        .await;
        assert!(result.is_ok(), "{result:?}");
    }
}
