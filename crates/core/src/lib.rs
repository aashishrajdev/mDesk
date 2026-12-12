//! Shared logic for every mDesk device: discovery, pairing, session, protocol, files.

mod clipboard;
mod desk;
mod discovery;
mod files;
mod identity;
mod input;
mod pairing;
mod phone;
mod proto;
mod session;
mod store;
mod update;

pub use clipboard::{Clip, MAX_CLIP};
pub use desk::{Desk, Neighbour, Remote, Screen, Side, Verdict};
pub use discovery::NearbyDevice;
pub use files::{NewFile, Transfer};
pub use identity::web_tls;
pub use input::{Button, Control, Held, Input, InputEvent, SOONEST};
pub use phone::{Act, Notice, Picture, ScreenSender, SoundSender, Touch};
#[cfg(target_os = "ios")]
pub use proto::IPAD;
pub use proto::{DeviceKind, Message, PROTOCOL_VERSION};
pub use session::{DEFAULT_PORT, Event, Node};
pub use store::Peer;
pub use update::{Update, newer};

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("wrong pairing code")]
    WrongCode,
    #[error("pairing is locked after 3 wrong codes, try again in a minute")]
    Locked,
    #[error("that device is not showing a pairing code")]
    NotPairing,
    #[error("the other device runs mDesk protocol v{theirs} and this one v{ours}: update mDesk")]
    VersionMismatch { ours: u32, theirs: u32 },
    #[error("the peer broke the protocol")]
    Protocol,
    #[error("that device is not connected")]
    NotConnected,
    #[error("clipboard items over 32 MB are not sent")]
    TooLarge,
    #[error("type a name first")]
    NoName,
    #[error("cancelled")]
    Cancelled,
    #[error("the transfer failed on the other device")]
    PeerFailed,
    #[error("the file arrived damaged (hash mismatch)")]
    HashMismatch,
    #[error("timed out")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Connect(#[from] quinn::ConnectError),
    #[error(transparent)]
    Connection(#[from] quinn::ConnectionError),
    #[error(transparent)]
    Read(#[from] quinn::ReadExactError),
    #[error(transparent)]
    Write(#[from] quinn::WriteError),
    #[error(transparent)]
    Recv(#[from] quinn::ReadError),
    #[error(transparent)]
    Closed(#[from] quinn::ClosedStream),
    #[error(transparent)]
    Encoding(#[from] postcard::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Tls(#[from] rustls::Error),
    #[error(transparent)]
    Cert(#[from] rcgen::Error),
    #[error(transparent)]
    Mdns(#[from] mdns_sd::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), "0.3.0");
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use std::{
        net::{Ipv4Addr, SocketAddr},
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use tokio::sync::mpsc::UnboundedReceiver;

    use crate::{Event, Node};

    pub type Rx = UnboundedReceiver<Event>;

    pub fn test_dir() -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("mdesk-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    pub async fn node(name: &str) -> (Node, Rx) {
        Node::start(&test_dir(), name, 0).await.unwrap()
    }

    pub fn addr(node: &Node) -> SocketAddr {
        (Ipv4Addr::LOCALHOST, node.port()).into()
    }

    /// Pairs `b` with `a` and waits until both are connected.
    pub async fn pair((a, a_rx): (&Node, &mut Rx), (b, b_rx): (&Node, &mut Rx)) {
        b.pair(addr(a), &a.open_pairing()).await.unwrap();
        next(a_rx, |e| matches!(e, Event::Connected(fp) if fp == b.fingerprint())).await;
        next(b_rx, |e| matches!(e, Event::Connected(fp) if fp == a.fingerprint())).await;
    }

    pub async fn paired() -> ((Node, Rx), (Node, Rx)) {
        let ((a, mut a_rx), (b, mut b_rx)) = (node("A").await, node("B").await);
        pair((&a, &mut a_rx), (&b, &mut b_rx)).await;
        ((a, a_rx), (b, b_rx))
    }

    /// Waits up to 5 s for an event matching `pred`, skipping others.
    pub async fn next(rx: &mut Rx, pred: impl Fn(&Event) -> bool) -> Event {
        let wait = async {
            loop {
                let e = rx.recv().await.expect("events closed");
                if pred(&e) {
                    return e;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), wait).await.expect("event did not arrive")
    }
}
