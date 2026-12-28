//! One encrypted link per helper.
//!
//! The helper dials the hub over TLS 1.3 and accepts only the hub key that its
//! invitation named. Both sides show a certificate. A computer the hub does
//! not know may do one thing only: send the secret of an unused invitation.
//! After that the roles turn around: the hub asks and the helper answers, with
//! HTTP/2 on the same connection. A helper needs no open port.

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use axum::body::Body;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use futures_util::StreamExt;
use http_body_util::BodyExt;
use hyper::client::conn::http2::SendRequest;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{ring, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, PeerIncompatible,
    ServerConfig, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::state::{
    hash, lock, now, random_secret, write_private, HelperRef, HubRef, Invite, Seldom,
};
use super::Engine;

const ALPN: &[u8] = b"towncompute-link/1";
/// One limit for the TLS handshake and one for the first message.
const HANDSHAKE: Duration = Duration::from_secs(10);
/// A computer that vanished is noticed after at most 10 seconds.
const PING: Duration = Duration::from_secs(5);
/// Computers that have not proved who they are yet: in total and per address.
const STRANGERS: usize = 64;
const STRANGERS_PER_ADDRESS: usize = 8;
/// How long a new invitation is tried before the old hub gets its turn again.
const GIVE_UP_JOIN: Duration = Duration::from_secs(10 * 60);
const SHOW_REFUSED: Duration = Duration::from_secs(5 * 60);
/// So long without a link, a helper looks for its hub at other addresses, and
/// again after each longer time.
const SEARCH_AFTER: Duration = Duration::from_secs(5 * 60);
const SEARCH_AGAIN: Duration = Duration::from_secs(20 * 60);
const STREAM_WINDOW: u32 = 1024 * 1024;
const LINK_WINDOW: u32 = 8 * 1024 * 1024;

// --- Keys --------------------------------------------------------------------

pub struct Identity {
    cert: CertificateDer<'static>,
    key: Vec<u8>,
    /// The hash of the certificate, in the letters peer ids use.
    pub id: String,
}

const LETTERS: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

fn base58(bytes: &[u8]) -> String {
    let mut digits: Vec<u8> = Vec::new();
    for byte in bytes {
        let mut carry = u32::from(*byte);
        for digit in &mut digits {
            carry += u32::from(*digit) << 8;
            *digit = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
    std::iter::repeat_n(b'1', zeros)
        .chain(
            digits
                .iter()
                .rev()
                .map(|digit| LETTERS[usize::from(*digit)]),
        )
        .map(char::from)
        .collect()
}

pub fn key_id(cert: &[u8]) -> String {
    base58(&Sha256::digest(cert))
}

/// Enough of an id to tell the computers of one group apart.
pub fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

impl Identity {
    pub fn load_or_make(dir: &Path) -> Result<Self> {
        let (cert_path, key_path) = (dir.join("link-cert.der"), dir.join("link-key.der"));
        if !key_path.exists() {
            let made = rcgen::generate_simple_self_signed(vec!["towncompute-link".to_string()])?;
            // The key comes last: with no key, both files are made again.
            let _ = std::fs::remove_file(&cert_path);
            write_private(&cert_path, made.cert.der())?;
            write_private(&key_path, &made.key_pair.serialize_der())?;
        }
        let cert = std::fs::read(&cert_path).context("read link-cert.der")?;
        let identity = Self {
            id: key_id(&cert),
            cert: cert.into(),
            key: std::fs::read(&key_path).context("read link-key.der")?,
        };
        // A damaged key must stop the start, not every link later.
        identity.hub_config().context("link-key.der is damaged")?;
        Ok(identity)
    }

    /// Sign what this computer answered.
    pub fn sign(&self, commitment: &[u8; 32]) -> Option<String> {
        super::receipt::sign(&self.key(), commitment)
    }

    fn key(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.key.clone()).into()
    }

    fn hub_config(&self) -> Result<Arc<ServerConfig>> {
        let provider = Arc::new(ring::default_provider());
        let check = Arc::new(KeyCheck {
            only: None,
            provider: provider.clone(),
        });
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(check)
            .with_single_cert(vec![self.cert.clone()], self.key())?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        // No resumption: every link shows its key again.
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        config.send_tls13_tickets = 0;
        Ok(Arc::new(config))
    }

    fn helper_config(&self, hub: &str) -> Result<Arc<ClientConfig>> {
        let provider = Arc::new(ring::default_provider());
        let check = Arc::new(KeyCheck {
            only: Some(hub.to_string()),
            provider: provider.clone(),
        });
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(check)
            .with_client_auth_cert(vec![self.cert.clone()], self.key())?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.resumption = rustls::client::Resumption::disabled();
        Ok(Arc::new(config))
    }
}

/// Checks the other side's key. TLS also proves that the other side HAS the
/// key. The hub (`only: None`) lets every key finish the handshake and then
/// looks it up in `welcome`, because a new helper is unknown at this point.
#[derive(Debug)]
struct KeyCheck {
    only: Option<String>,
    provider: Arc<CryptoProvider>,
}

impl KeyCheck {
    fn check(&self, cert: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        match &self.only {
            Some(id) if *id != key_id(cert) => Err(rustls::Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            )),
            _ => Ok(()),
        }
    }
    fn signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, signed, algorithms)
    }
}

const ONLY_TLS13: rustls::Error =
    rustls::Error::PeerIncompatible(PeerIncompatible::Tls12NotOffered);

impl ServerCertVerifier for KeyCheck {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.check(cert).map(|()| ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(ONLY_TLS13)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signature(message, cert, signed)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl ClientCertVerifier for KeyCheck {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        self.check(cert).map(|()| ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(ONLY_TLS13)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signature(message, cert, signed)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

// --- Invitations -------------------------------------------------------------

/// What an invitation string holds.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Invitation {
    /// From a hub: "you may join me".
    Join {
        hub: String,
        secret: String,
        addresses: Vec<String>,
    },
    /// From a helper. The join steps send one back to the hub because LUCID
    /// needs it. Here it gives no rights; it only names the helper.
    Back { helper: String },
}

const INVITATION: &str = "tcengine1.";

impl Invitation {
    pub fn encode(&self) -> String {
        let json = serde_json::to_vec(self).unwrap_or_default();
        format!("{INVITATION}{}", URL_SAFE_NO_PAD.encode(json))
    }
    pub fn decode(text: &str) -> Option<Self> {
        let body = text.trim().strip_prefix(INVITATION)?;
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()
    }
}

/// Make a secret that lets one computer join, once, until it expires.
pub fn invite(engine: &Engine, seconds: i64) -> Result<(String, i64)> {
    let secret = random_secret();
    let expires_at = now() + seconds;
    engine.saved.change(|saved| {
        saved.invites.retain(|invite| invite.expires_at > now());
        // Enough for a whole room of computers; an endless list is a fault.
        let extra = saved.invites.len().saturating_sub(99);
        saved.invites.drain(..extra);
        saved.invites.push(Invite {
            hash: hash(&secret),
            expires_at,
        });
    })?;
    let addresses = crate::join_code::lan_ipv4s()
        .into_iter()
        .map(|address| format!("{address}:{}", engine.options.link_port))
        .collect();
    let invitation = Invitation::Join {
        hub: engine.identity.id.clone(),
        secret,
        addresses,
    };
    Ok((invitation.encode(), expires_at))
}

// --- The first message -------------------------------------------------------

/// The helper's first line, before the roles turn around.
#[derive(Serialize, Deserialize)]
struct Hello {
    secret: Option<String>,
    name: String,
    os: String,
}

async fn read_line(stream: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        // One byte at a time: what follows belongs to HTTP/2.
        match stream.read_u8().await? {
            b'\n' => return Ok(line),
            byte => line.push(byte),
        }
        ensure!(line.len() <= 2048, "the first message is too long");
    }
}

fn plain(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}

/// The ONLY place that lets a computer in or adds one to the trusted list.
fn welcome(engine: &Engine, id: &str, hello: &Hello) -> Result<bool> {
    engine.saved.change(|saved| {
        // Also a known computer uses its invitation up, so nobody else can.
        let place = hello.secret.as_deref().map(hash).and_then(|wanted| {
            let invites = saved.invites.iter();
            invites
                .clone()
                .position(|invite| invite.hash == wanted && invite.expires_at > now())
        });
        if let Some(place) = place {
            saved.invites.remove(place);
        }
        let hub_key = Some(engine.identity.id.clone());
        if let Some(helper) = saved.helpers.get_mut(id) {
            helper.hub_key = hub_key;
            return true;
        }
        if place.is_none() {
            return false;
        }
        let helper = HelperRef {
            name: plain(&hello.name, 80),
            os: plain(&hello.os, 20),
            joined_at: now(),
            hub_key,
        };
        saved.helpers.insert(id.to_string(), helper);
        true
    })
}

// --- Hub side ----------------------------------------------------------------

/// Questions at one helper at the same time, for all its models together. A
/// helper is often a slower computer that somebody works on, and a full one
/// makes every answer late. LUCID uses the same number on installed computers.
pub const JOBS: usize = 4;

/// What a helper says about itself every few seconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub paused: Option<String>,
    pub models: Vec<Offer>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub name: String,
    pub size: u64,
    pub slots: usize,
}

struct Helper {
    serial: usize,
    /// Its key, to check what it signs.
    cert: Arc<Vec<u8>>,
    sender: SendRequest<Body>,
    report: Report,
    /// Questions now running there, per model.
    busy: HashMap<String, Arc<AtomicUsize>>,
    /// It said "busy"; ask again after this moment.
    rest_until: Instant,
}

#[derive(Default)]
pub struct Helpers {
    linked: Mutex<BTreeMap<String, Helper>>,
    /// The newest connection of each helper: a new one closes the old one.
    newest: Mutex<HashMap<String, (usize, Arc<Notify>)>>,
    serial: AtomicUsize,
    refused: Seldom,
}

/// A place at a helper. Dropping it frees the place.
/// Busy count there, then what a place needs.
type Best = (
    usize,
    Arc<AtomicUsize>,
    String,
    SendRequest<Body>,
    Arc<Vec<u8>>,
);

pub struct Place {
    pub id: String,
    pub cert: Arc<Vec<u8>>,
    pub sender: SendRequest<Body>,
    busy: Arc<AtomicUsize>,
    engine: Arc<Engine>,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.busy.fetch_sub(1, Ordering::SeqCst);
        self.engine.runner.freed.notify_waiters();
    }
}

pub enum Pick {
    Go(Place),
    Busy,
    Nobody,
}

impl Helpers {
    /// Staff removed a computer: its link ends now, and it needs a new
    /// invitation to come back. False when it is not known here.
    pub fn remove(&self, engine: &Engine, id: &str) -> Result<bool> {
        let known = engine.saved.change(|saved| {
            let known = saved.helpers.remove(id).is_some();
            if known {
                // Its owner may still have a code that nobody used.
                saved.invites.clear();
            }
            known
        })?;
        // First the list, then the link: `serve_helper` does it the other way
        // round, so a computer that links at this moment is seen by one of us.
        if let Some((_, close)) = lock(&self.newest).get(id) {
            close.notify_one();
        }
        Ok(known)
    }

    pub fn reports(&self) -> BTreeMap<String, Report> {
        lock(&self.linked)
            .iter()
            .map(|(id, helper)| (id.clone(), helper.report.clone()))
            .collect()
    }

    /// (open links, links ever made)
    #[cfg(all(test, unix))]
    pub fn links(&self) -> (usize, usize) {
        let open = lock(&self.newest).len();
        (open, self.serial.load(Ordering::SeqCst))
    }

    pub fn active(&self) -> usize {
        lock(&self.linked)
            .values()
            .flat_map(|helper| helper.busy.values())
            .map(|busy| busy.load(Ordering::SeqCst))
            .sum()
    }

    /// The least busy helper that offers the model and was not tried yet.
    pub fn pick(&self, engine: &Arc<Engine>, model: &str, tried: &[String]) -> Pick {
        let mut linked = lock(&self.linked);
        let mut found = Pick::Nobody;
        let mut best: Option<Best> = None;
        for (id, helper) in linked.iter_mut() {
            if tried.contains(id) || helper.report.paused.is_some() || helper.sender.is_closed() {
                continue;
            }
            let offers = &helper.report.models;
            let Some(offer) = offers.iter().find(|o| super::models::same(&o.name, model)) else {
                continue;
            };
            found = Pick::Busy;
            let all: usize = helper.busy.values().map(|b| b.load(Ordering::SeqCst)).sum();
            let busy = helper.busy.entry(offer.name.clone()).or_default();
            let count = busy.load(Ordering::SeqCst);
            let free = count < offer.slots && all < JOBS && helper.rest_until <= Instant::now();
            if free && best.as_ref().is_none_or(|(least, ..)| count < *least) {
                let (cert, sender) = (helper.cert.clone(), helper.sender.clone());
                best = Some((count, busy.clone(), id.clone(), sender, cert));
            }
        }
        // A helper that dials again is away for a moment: wait for it.
        let coming = |id: &String| !linked.contains_key(id) && !tried.contains(id);
        if matches!(found, Pick::Nobody) && lock(&self.newest).keys().any(coming) {
            found = Pick::Busy;
        }
        match best {
            None => found,
            Some((_, busy, id, sender, cert)) => {
                // Still under the lock, so nobody else takes this place.
                busy.fetch_add(1, Ordering::SeqCst);
                Pick::Go(Place {
                    id,
                    cert,
                    sender,
                    busy,
                    engine: engine.clone(),
                })
            }
        }
    }

    pub fn rest(&self, id: &str, time: Duration) {
        if let Some(helper) = lock(&self.linked).get_mut(id) {
            helper.rest_until = helper.rest_until.max(Instant::now() + time);
        }
    }
}

/// A connection that has not proved who it is, in the order of arrival.
struct Waiting {
    serial: u64,
    address: IpAddr,
    leave: Arc<Notify>,
}

type WaitingList = Arc<Mutex<Vec<Waiting>>>;

/// Takes its connection off the list when dropped.
struct Stranger {
    serial: u64,
    list: WaitingList,
}

impl Drop for Stranger {
    fn drop(&mut self) {
        lock(&self.list).retain(|waiting| waiting.serial != self.serial);
    }
}

/// When the list is full, the OLDEST connection leaves. A real helper needs
/// only a moment to prove who it is, so silent strangers cannot keep it out.
fn make_room(list: &mut Vec<Waiting>, address: IpAddr) {
    let from_there = list.iter().filter(|w| w.address == address).count();
    let oldest = if from_there >= STRANGERS_PER_ADDRESS {
        list.iter().position(|w| w.address == address)
    } else {
        (list.len() >= STRANGERS).then_some(0)
    };
    if let Some(oldest) = oldest {
        list.remove(oldest).leave.notify_one();
    }
}

pub async fn accept_helpers(engine: Arc<Engine>, listener: TcpListener) {
    let acceptor = match engine.identity.hub_config() {
        Ok(config) => TlsAcceptor::from(config),
        Err(error) => return tracing::error!("helpers cannot join: {error:#}"),
    };
    let list = WaitingList::default();
    let mut serial = 0;
    let failed = Seldom::default();
    loop {
        let (tcp, from) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                // Too many open files, or the caller left. Never stop for it.
                if let Some(skipped) = failed.now() {
                    tracing::warn!(skipped, "could not accept a connection: {error}");
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let address = from.ip();
        let leave = Arc::new(Notify::new());
        serial += 1;
        {
            let mut list = lock(&list);
            make_room(&mut list, address);
            list.push(Waiting {
                serial,
                address,
                leave: leave.clone(),
            });
        }
        let stranger = Stranger {
            serial,
            list: list.clone(),
        };
        let (engine, acceptor) = (engine.clone(), acceptor.clone());
        tokio::spawn(async move {
            tokio::select! {
                end = serve_helper(engine, acceptor, tcp, stranger) => {
                    if let Err(error) = end {
                        tracing::debug!(%address, "helper link: {error:#}");
                    }
                }
                () = leave.notified() => {}
            }
        });
    }
}

async fn serve_helper(
    engine: Arc<Engine>,
    acceptor: TlsAcceptor,
    tcp: TcpStream,
    stranger: Stranger,
) -> Result<()> {
    tcp.set_nodelay(true)?;
    let mut tls = tokio::time::timeout(HANDSHAKE, acceptor.accept(tcp)).await??;
    ensure!(
        tls.get_ref().1.alpn_protocol() == Some(ALPN),
        "wrong program"
    );
    let id = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certs| certs.first())
        .map(|cert| key_id(cert))
        .context("no key")?;
    let line = tokio::time::timeout(HANDSHAKE, read_line(&mut tls)).await??;
    let hello: Hello = serde_json::from_slice(&line).context("bad first message")?;
    if !welcome(&engine, &id, &hello)? {
        let _ = tokio::time::timeout(HANDSHAKE, async {
            tls.write_all(b"no\n").await?;
            tls.shutdown().await
        })
        .await;
        if let Some(skipped) = engine.helpers.refused.now() {
            tracing::info!(helper = %id, skipped, "refused: not a helper of this hub, and no good invitation");
        }
        bail!("refused");
    }
    tls.write_all(b"ok\n").await?;
    tls.flush().await?;
    drop(stranger);

    let replaced = Arc::new(Notify::new());
    let (serial, before) = {
        let mut newest = lock(&engine.helpers.newest);
        let serial = engine.helpers.serial.fetch_add(1, Ordering::SeqCst);
        (
            serial,
            newest.insert(id.clone(), (serial, replaced.clone())),
        )
    };
    if let Some((_, before)) = before {
        before.notify_one();
    }
    let end = if engine.saved.get().helpers.contains_key(&id) {
        tokio::select! {
            end = run_link(&engine, &id, serial, tls) => end,
            () = replaced.notified() => Ok("it dialed again, or staff removed it".into()),
        }
    } else {
        Ok("staff removed it".into())
    };
    lock(&engine.helpers.newest).retain(|known, (at, _)| *known != id || *at != serial);
    let mut linked = lock(&engine.helpers.linked);
    if linked.get(&id).is_some_and(|h| h.serial == serial) {
        linked.remove(&id);
    }
    drop(linked);
    tracing::info!(helper = %id, "helper link ended: {}", end?);
    Ok(())
}

/// Stops the task of a link when its owner goes away.
struct Stop(tokio::task::AbortHandle);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn run_link(
    engine: &Arc<Engine>,
    id: &str,
    serial: usize,
    tls: tokio_rustls::server::TlsStream<TcpStream>,
) -> Result<String> {
    let cert = tls.get_ref().1.peer_certificates();
    let cert = cert.and_then(|certs| certs.first()).context("no key")?;
    let cert = Arc::new(cert.to_vec());
    let (mut sender, link) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .timer(TokioTimer::new())
        .keep_alive_interval(PING)
        .keep_alive_timeout(PING)
        .keep_alive_while_idle(true)
        .initial_stream_window_size(STREAM_WINDOW)
        .initial_connection_window_size(LINK_WINDOW)
        .handshake::<_, Body>(TokioIo::new(tls))
        .await?;
    let mut link = tokio::spawn(link);
    let _stop = Stop(link.abort_handle());
    let mut misses = 0;
    loop {
        match report(&mut sender).await {
            Ok(report) => {
                misses = 0;
                let mut linked = lock(&engine.helpers.linked);
                match linked.get_mut(id) {
                    Some(helper) if helper.serial == serial => helper.report = report,
                    // The same helper dialed again: the newest link wins.
                    Some(helper) if helper.serial > serial => return Ok("replaced".into()),
                    _ => {
                        tracing::info!(helper = %id, "helper linked");
                        let helper = Helper {
                            serial,
                            sender: sender.clone(),
                            cert: cert.clone(),
                            report,
                            busy: HashMap::new(),
                            rest_until: Instant::now(),
                        };
                        linked.insert(id.to_string(), helper);
                    }
                }
                drop(linked);
                engine.runner.freed.notify_waiters();
            }
            Err(error) => {
                misses += 1;
                if misses == 3 {
                    return Ok(format!("it does not report: {error:#}"));
                }
            }
        }
        tokio::select! {
            end = &mut link => return Ok(format!("{end:?}")),
            () = tokio::time::sleep(PING) => {}
        }
    }
}

async fn report(sender: &mut SendRequest<Body>) -> Result<Report> {
    let ask = async {
        sender.ready().await?;
        let request = hyper::Request::get("http://helper/report").body(Body::empty())?;
        let answer = sender.send_request(request).await?;
        ensure!(answer.status().is_success(), "status {}", answer.status());
        let body = http_body_util::Limited::new(answer.into_body(), 256 * 1024)
            .collect()
            .await
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        let mut report: Report = serde_json::from_slice(&body.to_bytes())?;
        // The names reach web pages, consoles and scripts.
        report.models.retain(|offer| {
            let bad = |c: char| c.is_control() || "{}\"\\".contains(c);
            (1..=200).contains(&offer.name.len()) && !offer.name.contains(bad)
        });
        report.models.truncate(500);
        for offer in &mut report.models {
            offer.slots = offer.slots.min(32);
        }
        report.paused = report.paused.map(|why| plain(&why, 200));
        Ok(report)
    };
    tokio::time::timeout(HANDSHAKE, ask).await?
}

// --- Helper side -------------------------------------------------------------

#[derive(Clone)]
struct Pending {
    hub: HubRef,
    secret: String,
    since: Instant,
}

#[derive(Default)]
struct JoinState {
    pending: Option<Pending>,
    linked_to: Option<String>,
    /// When a hub said no, or never answered.
    refused: Option<Instant>,
    /// The hub that let this computer in before does not know it any more.
    removed: bool,
}

#[derive(Default)]
pub struct Join {
    state: Mutex<JoinState>,
    changed: Notify,
}

impl Join {
    /// (state, message) in the words the join scripts know.
    pub fn status(&self, engine: &Engine) -> (&'static str, String) {
        let state = lock(&self.state);
        let saved = engine.saved.get();
        if state.pending.is_some() {
            ("pending", "Asked the hub to join.".into())
        } else if state.refused.is_some_and(|at| at.elapsed() < SHOW_REFUSED) {
            // Say it, also when an older link to another hub works: the join
            // script must not take that link for the new one.
            ("idle", "The hub did not accept the invitation.".into())
        } else if state.removed {
            let message = "The hub removed this computer. Join again with a new code.";
            ("idle", message.into())
        } else if state.linked_to.is_some() {
            ("connected", "This computer is linked to its hub.".into())
        } else if saved.hub.is_some() {
            (
                "authorized",
                "Joined. The hub cannot be reached now.".into(),
            )
        } else {
            ("idle", "Not joined to a hub.".into())
        }
    }

    /// The answer to the newest invitation was no. The join scripts stop then.
    pub fn refused(&self) -> bool {
        let state = lock(&self.state);
        state.pending.is_none() && state.refused.is_some_and(|at| at.elapsed() < SHOW_REFUSED)
    }

    pub fn hub(&self) -> Option<String> {
        lock(&self.state).linked_to.clone()
    }

    pub fn ask(&self, hub: HubRef, secret: String) {
        let mut state = lock(&self.state);
        state.refused = None;
        state.removed = false;
        state.pending = Some(Pending {
            hub,
            secret,
            since: Instant::now(),
        });
        drop(state);
        self.changed.notify_one();
    }
}

pub async fn dial_hub(engine: Arc<Engine>) {
    let no_link = Seldom::default();
    // When this computer last had a link, and when it last searched.
    let mut away = Instant::now();
    let mut searched: Option<Instant> = None;
    loop {
        let pending = {
            let mut state = lock(&engine.join.state);
            // Nobody answered: go back to the hub from before.
            let old = |p: &Pending| p.since.elapsed() > GIVE_UP_JOIN;
            if state.pending.as_ref().is_some_and(old) {
                state.pending = None;
                state.refused = Some(Instant::now());
            }
            state.pending.clone()
        };
        let hub = pending
            .as_ref()
            .map(|pending| pending.hub.clone())
            .or_else(|| engine.saved.get().hub);
        let Some(hub) = hub else {
            engine.join.changed.notified().await;
            continue;
        };
        let secret = pending.map(|pending| pending.secret);
        let mut wait = Duration::from_secs(2);
        for address in &hub.addresses {
            let link = dial(&engine, &hub, address, secret.as_deref());
            tokio::select! {
                end = link => match (lock(&engine.join.state), end) {
                    (mut state, Ok(true)) => {
                        tracing::info!("the link to the hub ended");
                        state.linked_to = None;
                        away = Instant::now();
                        break;
                    }
                    (mut state, Ok(false)) => {
                        tracing::warn!("the hub refused this computer");
                        if secret.is_some() {
                            state.pending = None;
                            state.refused = Some(Instant::now());
                        } else {
                            state.removed = true;
                            wait = Duration::from_secs(30);
                        }
                        away = Instant::now();
                        break;
                    }
                    (mut state, Err(error)) => {
                        if let Some(skipped) = no_link.now() {
                            tracing::info!(%address, skipped, "no link to the hub: {error:#}");
                        }
                        if state.linked_to.take().is_some() {
                            away = Instant::now();
                        }
                    }
                },
                // A new invitation arrived: use it at once.
                () = engine.join.changed.notified() => {
                    wait = Duration::ZERO;
                    break;
                }
            }
        }
        lock(&engine.join.state).linked_to = None;
        let search = secret.is_none()
            && away.elapsed() > SEARCH_AFTER
            && searched.is_none_or(|at| at.elapsed() > SEARCH_AGAIN);
        if search && !wait.is_zero() {
            searched = Some(Instant::now());
            let places = neighbours(&crate::join_code::lan_ipv4s(), &hub);
            tracing::info!(
                places = places.len(),
                "searching the local network for the hub"
            );
            tokio::select! {
                found = find_hub(&engine, &hub, places) => {
                    if let Some(address) = found {
                        tracing::info!(%address, "the hub has a new address");
                        if let Err(error) = remember(&engine, &hub, &address) {
                            tracing::error!("could not save it: {error:#}");
                        }
                        continue;
                    }
                    tracing::info!("the hub was not found on the local network");
                }
                () = engine.join.changed.notified() => continue,
            }
        }
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = engine.join.changed.notified() => {}
        }
    }
}

/// Every address on the small networks of this computer, with the hub's port.
/// Only home and office networks, never the internet.
pub fn neighbours(own: &[String], hub: &HubRef) -> Vec<String> {
    let port = hub.addresses.first().and_then(|a| a.rsplit_once(':'));
    let Some((_, port)) = port else {
        return Vec::new();
    };
    let own: Vec<Ipv4Addr> = own.iter().filter_map(|a| a.parse().ok()).collect();
    let network = |address: &Ipv4Addr| {
        let [a, b, c, _] = address.octets();
        [a, b, c]
    };
    let mut networks: Vec<[u8; 3]> = Vec::new();
    for address in own.iter().filter(|address| address.is_private()) {
        if !networks.contains(&network(address)) {
            networks.push(network(address));
        }
    }
    // At most 16 are searched. A computer with containers or virtual machines has
    // many, so the networks the hub was known on come first.
    let known: Vec<[u8; 3]> = (hub.addresses.iter())
        .filter_map(|a| a.rsplit_once(':')?.0.parse().ok())
        .map(|a: Ipv4Addr| network(&a))
        .collect();
    networks.sort_by_key(|n| !known.contains(n));
    networks.truncate(16);
    let all = networks
        .into_iter()
        .flat_map(|[a, b, c]| (1..=254).map(move |d| Ipv4Addr::new(a, b, c, d)));
    all.filter(|address| !own.contains(address))
        .map(|address| format!("{address}:{port}"))
        .collect()
}

/// Look for the computer that HAS the hub's key. The others learn nothing: TLS
/// ends before this computer says anything.
pub async fn find_hub(engine: &Engine, hub: &HubRef, places: Vec<String>) -> Option<String> {
    let connector = TlsConnector::from(engine.identity.helper_config(&hub.id).ok()?);
    let name = ServerName::try_from("towncompute-link").ok()?;
    let look = move |address: String| {
        let (connector, name) = (connector.clone(), name.clone());
        async move {
            let dial = TcpStream::connect(&address);
            let tcp = tokio::time::timeout(Duration::from_secs(2), dial).await;
            let shake = connector.connect(name, tcp.ok()?.ok()?);
            let tls = tokio::time::timeout(HANDSHAKE, shake).await.ok()?.ok()?;
            (tls.get_ref().1.alpn_protocol() == Some(ALPN)).then_some(address)
        }
    };
    let found = futures_util::stream::iter(places)
        .map(look)
        .buffer_unordered(32)
        .filter_map(std::future::ready);
    std::pin::pin!(found).next().await
}

/// Save the hub with the address that works now as the first one to try.
fn remember(engine: &Engine, hub: &HubRef, address: &str) -> Result<()> {
    let mut hub = hub.clone();
    hub.addresses.retain(|known| known != address);
    hub.addresses.insert(0, address.to_string());
    hub.addresses.truncate(16);
    engine.saved.change(|saved| saved.hub = Some(hub))
}

/// `Ok(true)`: the link worked and ended. `Ok(false)`: the hub said no.
async fn dial(
    engine: &Arc<Engine>,
    hub: &HubRef,
    address: &str,
    secret: Option<&str>,
) -> Result<bool> {
    let tcp = tokio::time::timeout(HANDSHAKE, TcpStream::connect(address)).await??;
    tcp.set_nodelay(true)?;
    let connector = TlsConnector::from(engine.identity.helper_config(&hub.id)?);
    let name = ServerName::try_from("towncompute-link")?;
    let mut tls = tokio::time::timeout(HANDSHAKE, connector.connect(name, tcp)).await??;
    ensure!(
        tls.get_ref().1.alpn_protocol() == Some(ALPN),
        "wrong program"
    );
    // From here on the other side has proved that it is our hub.
    let hello = Hello {
        secret: secret.map(str::to_string),
        name: sysinfo::System::host_name().unwrap_or_default(),
        os: std::env::consts::OS.into(),
    };
    let mut line = serde_json::to_vec(&hello)?;
    line.push(b'\n');
    tls.write_all(&line).await?;
    tls.flush().await?;
    if tokio::time::timeout(HANDSHAKE, read_line(&mut tls)).await?? != b"ok" {
        return Ok(false);
    }
    remember(engine, hub, address)?;
    engine
        .saved
        .change(|saved| saved.own_id = Some(engine.identity.id.clone()))?;
    {
        let mut state = lock(&engine.join.state);
        state.removed = false;
        // Keep an invitation that arrived in the meantime.
        if state
            .pending
            .as_ref()
            .is_some_and(|p| Some(p.secret.as_str()) == secret)
        {
            state.pending = None;
        }
        state.linked_to = Some(hub.id.clone());
    }
    tracing::info!(%address, "linked to the hub");
    let service = TowerToHyperService::new(super::chat::link_router(engine.clone()));
    hyper::server::conn::http2::Builder::new(TokioExecutor::new())
        .timer(TokioTimer::new())
        .keep_alive_interval(PING)
        .keep_alive_timeout(PING)
        .initial_stream_window_size(STREAM_WINDOW)
        .initial_connection_window_size(LINK_WINDOW)
        // One more, for the report.
        .max_concurrent_streams(JOBS as u32 + 1)
        .serve_connection(TokioIo::new(tls), service)
        .await?;
    Ok(true)
}
