//! Time-based one-time passwords (RFC 6238) for staff two-step sign-in.
//!
//! Six digits, 30-second steps, SHA-1, with one step of clock drift allowed in
//! either direction. Secrets are base32; only the encrypted form is stored.

use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha1::Sha1;
use sha2::{Digest, Sha256};

pub const STEP_SECONDS: i64 = 30;
pub const DIGITS: u32 = 6;
/// Recovery codes shown once when two-step sign-in is turned on.
pub const RECOVERY_CODE_COUNT: usize = 10;
/// The characters a recovery code is made from. Ambiguous characters (0/O,
/// 1/I/L) are left out so a person can read one off a printed list.
const RECOVERY_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const RECOVERY_LENGTH: usize = 12;

/// A fresh 160-bit secret, base32 encoded (32 characters, no padding).
pub fn generate_secret() -> String {
    let mut bytes = [0u8; 20];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    BASE32_NOPAD.encode(&bytes)
}

/// The code for one time step. `None` when the secret is not valid base32.
fn code_for_step(secret: &str, step: u64) -> Option<u32> {
    let key = BASE32_NOPAD
        .decode(secret.trim().to_ascii_uppercase().as_bytes())
        .ok()?;
    let mut mac = Hmac::<Sha1>::new_from_slice(&key).ok()?;
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    // Dynamic truncation from RFC 4226 section 5.3.
    let offset = (digest[19] & 0x0f) as usize;
    let value = ((u32::from(digest[offset]) & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    Some(value % 10u32.pow(DIGITS))
}

/// The six-digit code a person's authenticator app shows at `unix_time`.
pub fn code_at(secret: &str, unix_time: i64) -> Option<String> {
    let step = u64::try_from(unix_time.div_euclid(STEP_SECONDS)).ok()?;
    code_for_step(secret, step).map(|code| format!("{code:06}"))
}

/// Check a code against the current step and one step either side.
///
/// Returns the matched time step so the caller can refuse a step it has
/// already accepted (a replay inside the same 30-second window), or `None`.
pub fn verify(secret: &str, code: &str, unix_time: i64) -> Option<i64> {
    let code = normalize_code(code);
    if code.len() != DIGITS as usize || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let step = unix_time.div_euclid(STEP_SECONDS);
    for delta in [-1i64, 0, 1] {
        let Some(candidate) = step.checked_add(delta) else {
            continue;
        };
        let Ok(candidate) = u64::try_from(candidate) else {
            continue;
        };
        if code_for_step(secret, candidate).map(|value| format!("{value:06}")) == Some(code.clone())
        {
            return Some(candidate as i64);
        }
    }
    None
}

/// Keep only digits, so "123 456" and "123-456" work.
pub fn normalize_code(code: &str) -> String {
    code.chars().filter(char::is_ascii_digit).collect()
}

/// The `otpauth://` URI an authenticator app understands.
pub fn otpauth_uri(secret: &str, account: &str, issuer: &str) -> String {
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={}&period={}",
        percent_encode(issuer),
        percent_encode(account),
        secret,
        percent_encode(issuer),
        DIGITS,
        STEP_SECONDS
    )
}

/// Split a secret into groups of four for reading out loud or typing.
pub fn group_secret(secret: &str) -> String {
    secret
        .as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk).to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Ten one-time recovery codes, each 12 characters in four groups of three.
pub fn new_recovery_codes() -> Vec<String> {
    let mut codes = Vec::with_capacity(RECOVERY_CODE_COUNT);
    let mut bytes = [0u8; RECOVERY_LENGTH];
    while codes.len() < RECOVERY_CODE_COUNT {
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let code: String = bytes
            .iter()
            .map(|byte| RECOVERY_ALPHABET[usize::from(*byte) % RECOVERY_ALPHABET.len()] as char)
            .collect();
        let grouped = code
            .as_bytes()
            .chunks(3)
            .map(|chunk| String::from_utf8_lossy(chunk).to_string())
            .collect::<Vec<_>>()
            .join("-");
        if !codes.contains(&grouped) {
            codes.push(grouped);
        }
    }
    codes
}

/// The canonical form a recovery code is compared and hashed in.
pub fn normalize_recovery_code(code: &str) -> String {
    code.chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Recovery codes are hashed with SHA-256; only the hash is stored.
pub fn hash_recovery_code(code: &str) -> Vec<u8> {
    Sha256::digest(normalize_recovery_code(code).as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 Appendix B, the SHA-1 seed "12345678901234567890".
    const RFC_SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    fn rfc_code(unix_time: i64) -> String {
        code_at(RFC_SECRET, unix_time).expect("valid secret")
    }

    #[test]
    fn rfc6238_sha1_vectors() {
        // The RFC prints eight digits; the six-digit code is the same value
        // modulo 10^6.
        for (time, expected) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(rfc_code(time), expected, "code at T={time}");
        }
    }

    #[test]
    fn accepts_one_step_either_side() {
        let now = 1_700_000_000;
        let previous = code_at(RFC_SECRET, now - STEP_SECONDS).unwrap();
        let current = code_at(RFC_SECRET, now).unwrap();
        let next = code_at(RFC_SECRET, now + STEP_SECONDS).unwrap();
        assert_eq!(
            verify(RFC_SECRET, &previous, now),
            Some(now / STEP_SECONDS - 1)
        );
        assert_eq!(verify(RFC_SECRET, &current, now), Some(now / STEP_SECONDS));
        assert_eq!(verify(RFC_SECRET, &next, now), Some(now / STEP_SECONDS + 1));
    }

    #[test]
    fn rejects_codes_outside_the_window() {
        let now = 1_700_000_000;
        let old = code_at(RFC_SECRET, now - 2 * STEP_SECONDS).unwrap();
        let future = code_at(RFC_SECRET, now + 2 * STEP_SECONDS).unwrap();
        assert_eq!(verify(RFC_SECRET, &old, now), None);
        assert_eq!(verify(RFC_SECRET, &future, now), None);
    }

    #[test]
    fn rejects_malformed_codes() {
        let now = 1_700_000_000;
        let current = code_at(RFC_SECRET, now).unwrap();
        assert_eq!(verify(RFC_SECRET, "", now), None);
        assert_eq!(verify(RFC_SECRET, "12345", now), None);
        assert_eq!(verify(RFC_SECRET, "1234567", now), None);
        assert_eq!(verify(RFC_SECRET, "abcdef", now), None);
        assert!(verify(RFC_SECRET, &current, now).is_some());
        // Spaces and dashes are ignored for typing.
        let spaced = format!("{} {}", &current[..3], &current[3..]);
        assert!(verify(RFC_SECRET, &spaced, now).is_some());
    }

    #[test]
    fn recovery_codes_are_unique_and_hash_canonically() {
        let codes = new_recovery_codes();
        assert_eq!(codes.len(), RECOVERY_CODE_COUNT);
        let unique: std::collections::HashSet<_> = codes.iter().collect();
        assert_eq!(unique.len(), RECOVERY_CODE_COUNT);
        let first = &codes[0];
        assert!(first.contains('-'));
        // Case, spaces and dashes do not change the stored hash.
        let noisy = format!(" {} ", first.to_ascii_lowercase().replace('-', " "));
        assert_eq!(hash_recovery_code(first), hash_recovery_code(&noisy));
    }

    #[test]
    fn otpauth_uri_and_grouping() {
        let uri = otpauth_uri("ABCDEF", "admin@example.org", "Riverton Library");
        assert!(uri.starts_with("otpauth://totp/Riverton%20Library:admin%40example.org?"));
        assert!(uri.contains("secret=ABCDEF"));
        assert!(uri.contains("algorithm=SHA1"));
        assert_eq!(group_secret("ABCDEFGHIJ"), "ABCD EFGH IJ");
    }
}
