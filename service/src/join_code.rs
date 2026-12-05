//! One join code: everything a helper needs to join a hub.
//!
//! The hub's "Invite a computer" box makes one string,
//! `tcjoin1.<base64url JSON>`, holding:
//!
//! - `invitation`: the LUCID invitation the helper enrolls with,
//! - `bootstrap`: one multiaddress per LAN address of the hub, so LUCID dials
//!   the hub directly instead of waiting for a local-network discovery,
//! - `hub_url`: how the helper reaches the hub's dashboard service,
//! - `back_token`: a single-use secret the helper presents when it asks the
//!   hub to enroll back, so trust works both ways.
//!
//! Only the token's SHA-256 hash is stored, with the invitation's own expiry.

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PREFIX: &str = "tcjoin1.";

/// The JSON carried inside a join code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinCode {
    pub invitation: String,
    pub bootstrap: Vec<String>,
    pub hub_url: String,
    pub back_token: String,
}

impl JoinCode {
    /// `tcjoin1.<base64url JSON>` (no padding).
    pub fn encode(&self) -> String {
        let json = serde_json::to_vec(self).unwrap_or_default();
        let body = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json);
        format!("{PREFIX}{body}")
    }

    /// Decode a code someone pasted. Plain errors only: the person on the
    /// helper computer sees this text.
    pub fn decode(code: &str) -> Result<Self, String> {
        let code = code.trim();
        let body = code.strip_prefix(PREFIX).ok_or_else(not_a_join_code)?;
        if body.is_empty() {
            return Err(not_a_join_code());
        }
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| not_a_join_code())?;
        let parsed: JoinCode = serde_json::from_slice(&bytes).map_err(|_| not_a_join_code())?;
        if parsed.invitation.trim().is_empty() || parsed.back_token.trim().is_empty() {
            return Err(not_a_join_code());
        }
        Ok(parsed)
    }
}

fn not_a_join_code() -> String {
    format!("That is not a TownCompute join code. It should start with {PREFIX}")
}

/// The stored form of a back token: SHA-256 hex, never the token itself.
pub fn token_hash(token: &str) -> String {
    let digest = Sha256::digest(token.trim().as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// LAN IPv4 addresses of this computer, private ranges first. The hub puts
/// each one in the join code so a helper on any of its networks can dial it.
pub fn lan_ipv4s() -> Vec<String> {
    let networks = sysinfo::Networks::new_with_refreshed_list();
    let mut private: Vec<std::net::Ipv4Addr> = Vec::new();
    let mut other: Vec<std::net::Ipv4Addr> = Vec::new();
    for data in networks.list().values() {
        for network in data.ip_networks() {
            let std::net::IpAddr::V4(addr) = network.addr else {
                continue;
            };
            if addr.is_loopback() || addr.is_link_local() || addr.is_unspecified() {
                continue;
            }
            if is_private(addr) {
                if !private.contains(&addr) {
                    private.push(addr);
                }
            } else if !other.contains(&addr) {
                other.push(addr);
            }
        }
    }
    private.extend(other);
    private.into_iter().map(|addr| addr.to_string()).collect()
}

fn is_private(addr: std::net::Ipv4Addr) -> bool {
    let octets = addr.octets();
    octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168)
        || (octets[0] == 169 && octets[1] == 254)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> JoinCode {
        JoinCode {
            invitation: "lucid://join/abc-DEF_123".into(),
            bootstrap: vec![
                "/ip4/192.168.0.12/tcp/4002/p2p/12D3KooWHUB".into(),
                "/ip4/10.0.0.5/tcp/4002/p2p/12D3KooWHUB".into(),
            ],
            hub_url: "http://192.168.0.12:8090".into(),
            back_token: "k3Jv9_token-value".into(),
        }
    }

    #[test]
    fn round_trips() {
        let code = sample();
        let text = code.encode();
        assert!(text.starts_with("tcjoin1."));
        assert!(!text.contains('='), "no base64 padding");
        assert!(
            !text.contains('+') && !text.contains('/'),
            "url-safe alphabet"
        );
        assert_eq!(JoinCode::decode(&text).expect("decodes"), code);
    }

    #[test]
    fn joins_a_pasted_code_with_whitespace() {
        let text = format!("  {}\n", sample().encode());
        assert_eq!(JoinCode::decode(&text).expect("decodes"), sample());
    }

    #[test]
    fn rejects_anything_else() {
        for bad in [
            "",
            "lucid://join/example-code",
            "tcjoin1.",
            "tcjoin1.not-base64!!",
            "tcjoin1.bm90IGpzb24",
        ] {
            let error = JoinCode::decode(bad).expect_err("must be refused");
            assert!(
                error.contains("tcjoin1."),
                "plain error for {bad:?}: {error}"
            );
        }
        // Right envelope, missing fields.
        let body = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"invitation":"x","bootstrap":[],"hub_url":"http://h","back_token":""}"#);
        assert!(JoinCode::decode(&format!("tcjoin1.{body}")).is_err());
    }

    #[test]
    fn token_hash_is_stable_and_hides_the_token() {
        let hash = token_hash("secret-token");
        assert_eq!(hash, token_hash("  secret-token  "));
        assert_eq!(hash.len(), 64);
        assert!(!hash.contains("secret"));
    }
}
