//! One join code: everything a helper needs to join a hub.
//!
//! The hub's "Invite a computer" box makes one string,
//! `tcjoin1.<base64url JSON>`, holding:
//!
//! - `invitation`: the LUCID invitation the helper enrolls with,
//! - `bootstrap`: one multiaddress per LAN address of the hub, so LUCID dials
//!   the hub directly instead of waiting for a local-network discovery,
//! - `hub_url`: how the helper reaches the hub's dashboard service,
//! - `back_token`: a single-use secret a helper before 0.2.0 presents when it
//!   asks the hub to enroll back; newer ones trust both ways in the join itself,
//! - `hub_pin` and `hub_cert`: with HTTPS, which certificate the hub serves. The
//!   helper checks it before it sends `back_token`: the certificate is usually
//!   the hub's own, so the system cannot check it.
//!
//! Only the token's SHA-256 hash is stored, with the invitation's own expiry.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};

use base64::Engine;
use rustls::pki_types::{pem::PemObject, CertificateDer};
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
    /// `sha256//<base64>` of the certificate's public key, as `curl
    /// --pinnedpubkey` takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_pin: Option<String>,
    /// SHA-256 of the certificate, lowercase hex, for Windows PowerShell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_cert: Option<String>,
}

/// The prints of the certificate that the hub serves now. With automatic HTTPS
/// that is its own fallback until the real one has arrived.
pub fn served_prints(tls: &crate::TlsChoice) -> (Option<String>, Option<String>) {
    tls.serving_files()
        .and_then(|(cert, _)| std::fs::read(cert).ok())
        .and_then(|pem| certificate_prints(&pem))
        .unzip()
}

/// `(hub_pin, hub_cert)` of the first certificate in a PEM file: the one that
/// the server presents.
pub fn certificate_prints(pem: &[u8]) -> Option<(String, String)> {
    let der = CertificateDer::pem_slice_iter(pem).next()?.ok()?;
    let (_, certificate) = x509_parser::parse_x509_certificate(&der).ok()?;
    let key = Sha256::digest(certificate.public_key().raw);
    let pin = base64::engine::general_purpose::STANDARD.encode(key);
    let cert = Sha256::digest(&der);
    let cert = cert.iter().map(|byte| format!("{byte:02x}")).collect();
    Some((format!("sha256//{pin}"), cert))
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

/// The addresses of this computer that other computers may reach, the most
/// likely one first. The hub puts each one in the join code.
pub fn lan_ipv4s() -> Vec<String> {
    let networks = sysinfo::Networks::new_with_refreshed_list();
    let mut found: Vec<(String, Ipv4Addr)> = Vec::new();
    for (name, data) in networks.list() {
        for network in data.ip_networks() {
            let IpAddr::V4(addr) = network.addr else {
                continue;
            };
            if addr.is_loopback() || addr.is_link_local() || addr.is_unspecified() {
                continue;
            }
            found.push((name.clone(), addr));
        }
    }
    reachable(found, default_route())
}

/// The address this computer uses to reach other networks. No packet is sent:
/// the system only picks the address it would send from.
fn default_route() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(addr) if !addr.is_unspecified() => Some(addr),
        _ => None,
    }
}

/// Adapters that lead only to virtual machines and containers are left out,
/// unless the computer goes out through one (a Hyper-V external switch) or has
/// nothing else. VPN addresses come last.
fn reachable(found: Vec<(String, Ipv4Addr)>, default: Option<Ipv4Addr>) -> Vec<String> {
    let own: Vec<_> = found
        .iter()
        .filter(|(name, addr)| Some(*addr) == default || !host_only(name, *addr))
        .cloned()
        .collect();
    let mut list = if own.is_empty() { found } else { own };
    list.sort_by_key(|(name, addr)| (vpn(name), Some(*addr) != default, !is_private(*addr), *addr));
    let mut out: Vec<String> = Vec::new();
    for (_, addr) in list {
        let addr = addr.to_string();
        if !out.contains(&addr) {
            out.push(addr);
        }
    }
    out
}

/// Hyper-V, WSL, VirtualBox, VMware and Docker, by the adapter's name, or by
/// the range they usually use (Windows often calls them just "Ethernet 3").
fn host_only(name: &str, addr: Ipv4Addr) -> bool {
    let name = name.to_ascii_lowercase();
    let inside = [
        "vethernet",
        "hyper-v",
        "wsl",
        "virtualbox",
        "vmware",
        "vmnet",
        "docker",
        "podman",
    ];
    let start = [
        "br-", "veth", "virbr", "vboxnet", "cni", "flannel", "bridge1",
    ];
    inside.iter().any(|known| name.contains(known))
        || start.iter().any(|known| name.starts_with(known))
        || matches!(addr.octets(), [192, 168, 56 | 64, _] | [172, 17, _, _])
}

fn vpn(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let inside = ["vpn", "tailscale", "wireguard", "nordlynx", "zerotier"];
    let start = ["tun", "tap", "utun", "wg", "ppp", "zt"];
    inside.iter().any(|known| name.contains(known))
        || start.iter().any(|known| name.starts_with(known))
}

fn is_private(addr: Ipv4Addr) -> bool {
    let octets = addr.octets();
    octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168)
        || (octets[0] == 169 && octets[1] == 254)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(found: &[(&str, &str)], default: &str) -> Vec<String> {
        let found = found.iter();
        let found = found.map(|(name, addr)| (name.to_string(), addr.parse().unwrap()));
        reachable(found.collect(), default.parse().ok())
    }

    #[test]
    fn virtual_adapters_are_not_given_to_other_computers() {
        let here = [
            ("Ethernet 3", "192.168.64.1"),
            ("vEthernet (WSL)", "172.20.0.1"),
            ("docker0", "172.17.0.1"),
            ("Tailscale", "100.101.1.2"),
            ("Ethernet", "192.168.1.9"),
            ("Wi-Fi", "10.0.0.4"),
        ];
        assert_eq!(
            order(&here, "192.168.1.9"),
            ["192.168.1.9", "10.0.0.4", "100.101.1.2"]
        );
        // A VPN that carries everything still comes after the home network.
        assert_eq!(order(&here, "100.101.1.2")[2], "100.101.1.2");
        // A Hyper-V external switch is the real network.
        let switch = [("vEthernet (LAN)", "192.168.1.9"), ("Wi-Fi", "10.0.0.4")];
        assert_eq!(order(&switch, "192.168.1.9"), ["192.168.1.9", "10.0.0.4"]);
        // Never nothing.
        assert_eq!(order(&[("docker0", "172.17.0.1")], ""), ["172.17.0.1"]);
    }

    fn sample() -> JoinCode {
        JoinCode {
            invitation: "lucid://join/abc-DEF_123".into(),
            bootstrap: vec![
                "/ip4/192.168.0.12/tcp/4002/p2p/12D3KooWHUB".into(),
                "/ip4/10.0.0.5/tcp/4002/p2p/12D3KooWHUB".into(),
            ],
            hub_url: "http://192.168.0.12:8090".into(),
            back_token: "k3Jv9_token-value".into(),
            hub_pin: None,
            hub_cert: None,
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

    /// The two values the join scripts compare, made by openssl from this
    /// certificate:
    /// `openssl x509 -pubkey -noout | openssl pkey -pubin -outform der |
    /// openssl dgst -sha256 -binary | base64` and
    /// `openssl x509 -outform der | openssl dgst -sha256`.
    #[test]
    fn a_code_pins_the_fallback_until_the_real_certificate_is_there() {
        let root = std::env::temp_dir().join(format!("tc-prints-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let make = |file: &str| {
            let made = rcgen::generate_simple_self_signed(["hub.local".to_string()]).unwrap();
            let pem = made.cert.pem();
            std::fs::write(root.join(file), &pem).unwrap();
            certificate_prints(pem.as_bytes()).unwrap().1
        };
        let tls = crate::TlsChoice::Automatic {
            domain: "hub.local".into(),
            cert: root.join("real.pem"),
            key: root.join("real.key"),
            fallback_cert: root.join("fallback.pem"),
            fallback_key: root.join("fallback.key"),
            staging: true,
        };
        let fallback = make("fallback.pem");
        assert_eq!(served_prints(&tls).1, Some(fallback));
        let real = make("real.pem");
        std::fs::write(root.join("real.key"), "").unwrap();
        assert_eq!(served_prints(&tls).1, Some(real));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_prints_are_those_that_openssl_makes() {
        let pem = "-----BEGIN CERTIFICATE-----\n\
            MIIBcTCCARegAwIBAgIUOvWu5CoFMi74KPLeUZHeUAKRE8AwCgYIKoZIzj0EAwIw\n\
            DjEMMAoGA1UEAwwDaHViMB4XDTI2MTIzMDEzMjAxM1oXDTM2MTIyNzEzMjAxM1ow\n\
            DjEMMAoGA1UEAwwDaHViMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAED2A/c3zS\n\
            R8DVN2byongGUB71hhjKdMCTg+Cn24d7bdi7gOvmMZ21RmXK2Nw5sRaLYE7zu9br\n\
            Is3xc1qBmxgWqKNTMFEwHQYDVR0OBBYEFKLnC1hMiWMg8U7EAg31zPUVHLxpMB8G\n\
            A1UdIwQYMBaAFKLnC1hMiWMg8U7EAg31zPUVHLxpMA8GA1UdEwEB/wQFMAMBAf8w\n\
            CgYIKoZIzj0EAwIDSAAwRQIgTzd3zMH60NN0/j8F29hEc9utxO+HHz9EP9r8ehll\n\
            7/ICIQC1LUX/L30DhFV4fBwp5KxSCHQfp4Din4IuKE4d6z0HXA==\n\
            -----END CERTIFICATE-----\n";
        let (pin, cert) = certificate_prints(pem.as_bytes()).unwrap();
        assert_eq!(pin, "sha256//8a9SagiRJ0MokUynwCYcydZUN7qnb0fUbqrajHmlpjg=");
        assert_eq!(
            cert,
            "d5edbe54547df1d17fdbd935eafec1adc7259e1204ca947d5f05aca509f324a1"
        );
    }

    #[test]
    fn a_code_names_the_certificate_that_the_hub_serves() {
        let made = rcgen::generate_simple_self_signed(["hub.local".to_string()]).unwrap();
        let (pin, cert) = certificate_prints(made.cert.pem().as_bytes()).unwrap();
        let key = Sha256::digest(made.key_pair.public_key_der());
        let key = base64::engine::general_purpose::STANDARD.encode(key);
        assert_eq!(pin, format!("sha256//{key}"));
        assert_eq!(cert, token_hex(&Sha256::digest(made.cert.der())));
        assert_eq!(certificate_prints(b"not a certificate"), None);
        // A code from an older hub has neither.
        let old = JoinCode::decode(&sample().encode()).unwrap();
        assert_eq!((old.hub_pin, old.hub_cert), (None, None));
    }

    fn token_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}
