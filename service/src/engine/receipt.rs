//! A helper signs what it answered; the hub checks the signature. So "receipt
//! verified" means: the enrolled computer signed this answer to this question.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::SignatureScheme;
use sha2::{Digest, Sha256};

/// The header of an answer in one piece.
pub const HEADER: &str = "x-tc-receipt";
/// The line of a streamed answer, before its end mark. A comment to every
/// reader of the stream.
pub const LINE: &str = ": tc-receipt ";

/// What is signed: this question and this answer.
pub fn commitment(question: &[u8], answer: &Sha256) -> [u8; 32] {
    let mut all = Sha256::new();
    all.update(b"towncompute-receipt/1");
    all.update(Sha256::digest(question));
    all.update(answer.clone().finalize());
    all.finalize().into()
}

pub fn sign(key: &PrivateKeyDer<'_>, commitment: &[u8; 32]) -> Option<String> {
    let key = rustls::crypto::ring::sign::any_ecdsa_type(key).ok()?;
    let signer = key.choose_scheme(&[SignatureScheme::ECDSA_NISTP256_SHA256])?;
    Some(STANDARD.encode(signer.sign(commitment).ok()?))
}

pub fn verify(cert: &[u8], commitment: &[u8; 32], signature: &str) -> bool {
    let Ok(signature) = STANDARD.decode(signature.trim()) else {
        return false;
    };
    let cert = CertificateDer::from(cert);
    let Ok(cert) = webpki::EndEntityCert::try_from(&cert) else {
        return false;
    };
    cert.verify_signature(webpki::ring::ECDSA_P256_SHA256, commitment, &signature)
        .is_ok()
}
