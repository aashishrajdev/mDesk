//! Pairing with a 6-digit code over SPAKE2, on a QUIC connection where neither side knows the
//! other's certificate yet. The fingerprints each side saw at TLS are the SPAKE2 identities, so a
//! relay that terminates TLS with its own certificate derives a different key and fails the
//! confirmation even when the user typed the right code.

use std::time::{Duration, Instant};

use quinn::{Connection, ConnectionError, SendStream, VarInt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity as SpakeId, Password, Spake2};

use crate::{DeviceKind, Error, Result, proto};

const MAX_FAILURES: u32 = 3;
const LOCK_FOR: Duration = Duration::from_secs(60);

// QUIC close codes that tell the joiner why the host turned it away.
pub(crate) const WRONG_CODE: VarInt = VarInt::from_u32(1);
pub(crate) const LOCKED: VarInt = VarInt::from_u32(2);
pub(crate) const NOT_PAIRING: VarInt = VarInt::from_u32(3);

/// First message each way: a SPAKE2 message plus who we are, trusted only once the key confirms.
#[derive(Serialize, Deserialize)]
pub(crate) struct Offer {
    spake: Vec<u8>,
    pub(crate) name: String,
    pub(crate) kind: DeviceKind,
}

/// The side showing the code.
#[derive(Default)]
pub(crate) struct Host {
    code: Option<String>,
    busy: bool,
    failures: u32,
    locked_until: Option<Instant>,
}

impl Host {
    pub(crate) fn open(&mut self) -> String {
        let code = format!("{:06}", rand::random_range(0..1_000_000u32));
        self.code = Some(code.clone());
        code
    }

    pub(crate) fn close(&mut self) {
        self.code = None;
    }

    pub(crate) fn is_open(&self) -> bool {
        self.code.is_some()
    }

    /// Starts an attempt and returns the code, or the close code to refuse it with.
    /// One attempt at a time, so parallel connections can't get extra guesses past the lockout.
    pub(crate) fn begin(&mut self) -> Result<String, VarInt> {
        if self.busy || self.locked_until.is_some_and(|t| Instant::now() < t) {
            return Err(LOCKED);
        }
        let code = self.code.clone().ok_or(NOT_PAIRING)?;
        self.busy = true;
        Ok(code)
    }

    pub(crate) fn end(&mut self, paired: bool) {
        self.busy = false;
        if paired {
            self.code = None;
            self.failures = 0;
            return;
        }
        self.failures += 1;
        if self.failures >= MAX_FAILURES {
            self.failures = 0;
            self.locked_until = Some(Instant::now() + LOCK_FOR);
        }
    }
}

fn start(code: &str, host_fp: &str, joiner_fp: &str, host: bool, name: &str) -> (Spake2<Ed25519Group>, Offer) {
    let (pw, a, b) = (Password::new(code), SpakeId::new(host_fp.as_bytes()), SpakeId::new(joiner_fp.as_bytes()));
    let (state, spake) =
        if host { Spake2::start_a(&pw, &a, &b) } else { Spake2::start_b(&pw, &a, &b) };
    (state, Offer { spake, name: name.to_owned(), kind: DeviceKind::this() })
}

/// Key confirmation: proves the sender derived the same key, without revealing it.
fn confirmation(key: &[u8], side: &[u8]) -> [u8; 32] {
    Sha256::new().chain_update(b"mdesk pair confirm ").chain_update(side).chain_update(key).finalize().into()
}

/// Host side, up to checking the joiner's confirmation. The caller saves the peer and then sends
/// the returned reply, so the joiner never hears "paired" before we have stored it.
pub(crate) async fn respond(
    conn: &Connection,
    code: &str,
    name: &str,
    my_fp: &str,
    their_fp: &str,
) -> Result<(Offer, SendStream, [u8; 32])> {
    let (mut send, mut recv) = conn.accept_bi().await?;
    let theirs: Offer = proto::read(&mut recv).await?;
    let (state, ours) = start(code, my_fp, their_fp, true, name);
    proto::write(&mut send, &ours).await?;
    let key = state.finish(&theirs.spake).map_err(|_| Error::WrongCode)?;
    let tag: [u8; 32] = proto::read(&mut recv).await?;
    if tag != confirmation(&key, b"joiner") {
        return Err(Error::WrongCode);
    }
    Ok((theirs, send, confirmation(&key, b"host")))
}

/// Joiner side: proves it knows `code` and checks that the host does too.
pub(crate) async fn join(conn: &Connection, code: &str, name: &str, my_fp: &str, their_fp: &str) -> Result<Offer> {
    let (mut send, mut recv) = conn.open_bi().await?;
    let (state, ours) = start(code, their_fp, my_fp, false, name);
    proto::write(&mut send, &ours).await?;
    let theirs: Offer = proto::read(&mut recv).await?;
    let key = state.finish(&theirs.spake).map_err(|_| Error::WrongCode)?;
    proto::write(&mut send, &confirmation(&key, b"joiner")).await?;
    let tag: [u8; 32] = proto::read(&mut recv).await?;
    if tag != confirmation(&key, b"host") {
        return Err(Error::WrongCode);
    }
    Ok(theirs)
}

/// Turns how the host closed the connection into a typed error.
pub(crate) fn refusal(reason: ConnectionError) -> Error {
    match &reason {
        ConnectionError::ApplicationClosed(c) if c.error_code == WRONG_CODE => Error::WrongCode,
        ConnectionError::ApplicationClosed(c) if c.error_code == LOCKED => Error::Locked,
        ConnectionError::ApplicationClosed(c) if c.error_code == NOT_PAIRING => Error::NotPairing,
        // Its TLS layer turned our unknown certificate away: it is not showing a code.
        ConnectionError::ConnectionClosed(_) => Error::NotPairing,
        _ => Error::Connection(reason),
    }
}

#[cfg(test)]
mod tests {
    use std::{net::Ipv4Addr, sync::Arc};

    use quinn::Endpoint;

    use crate::{
        Event,
        identity::{ALPN_PAIR, Identity},
        test_util::{addr, next, node, test_dir},
    };

    use super::*;

    fn other(code: &str) -> String {
        format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000)
    }

    #[tokio::test]
    async fn right_code_pairs_once() {
        let (a, mut a_rx) = node("A").await;
        let (b, _b_rx) = node("B").await;
        let code = a.open_pairing();

        let peer = b.pair(addr(&a), &format!("{} {}", &code[..3], &code[3..])).await.unwrap();
        assert_eq!((peer.name.as_str(), peer.fingerprint.as_str()), ("A", a.fingerprint()));
        assert_eq!(b.peers(), [peer]);
        let Event::Paired(on_a) = next(&mut a_rx, |e| matches!(e, Event::Paired(_))).await else { unreachable!() };
        assert_eq!((on_a.name.as_str(), on_a.fingerprint.as_str()), ("B", b.fingerprint()));
        assert_eq!(a.peers(), [on_a]);

        // The code is spent: a third device can't use it.
        let (c, _c_rx) = node("C").await;
        assert!(matches!(c.pair(addr(&a), &code).await, Err(Error::NotPairing)));
    }

    #[tokio::test]
    async fn wrong_code_fails_and_three_lock() {
        let (a, _a_rx) = node("A").await;
        let (b, _b_rx) = node("B").await;
        let code = a.open_pairing();
        for _ in 0..3 {
            assert!(matches!(b.pair(addr(&a), &other(&code)).await, Err(Error::WrongCode)));
        }
        assert!(matches!(b.pair(addr(&a), &code).await, Err(Error::Locked)));
        assert!(a.peers().is_empty() && b.peers().is_empty());
    }

    /// M sits between B and A with its own certificate and relays the pairing stream byte for byte.
    /// B types the right code, yet A rejects B's confirmation because they saw different certs.
    #[tokio::test]
    async fn relay_with_swapped_certificate_fails() {
        let (a, _a_rx) = node("A").await;
        let (b, _b_rx) = node("B").await;
        let code = a.open_pairing();

        let m = Identity::load_or_create(&test_dir()).unwrap();
        let any: crate::identity::Allow = Arc::new(|_: &str| true);
        let mitm = Endpoint::server(m.server_config(any.clone()).unwrap(), (Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        let m_addr = mitm.local_addr().unwrap();
        let a_addr = addr(&a);
        tokio::spawn(async move {
            let down = mitm.accept().await.unwrap().await.unwrap();
            let up = mitm.connect_with(m.client_config(ALPN_PAIR, any).unwrap(), a_addr, "mdesk").unwrap().await.unwrap();
            let (mut down_send, mut down_recv) = down.accept_bi().await.unwrap();
            let (mut up_send, mut up_recv) = up.open_bi().await.unwrap();
            tokio::spawn(async move { tokio::io::copy(&mut down_recv, &mut up_send).await });
            tokio::spawn(async move { tokio::io::copy(&mut up_recv, &mut down_send).await });
            // Pass A's verdict on to B.
            if let ConnectionError::ApplicationClosed(c) = up.closed().await {
                down.close(c.error_code, b"");
            }
            down.closed().await;
        });

        assert!(matches!(b.pair(m_addr, &code).await, Err(Error::WrongCode)));
        assert!(a.peers().is_empty() && b.peers().is_empty());
    }
}
