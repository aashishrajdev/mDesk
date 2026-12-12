//! The node: one QUIC endpoint that serves pairing and one pinned, mutually authenticated
//! connection per paired peer, kept alive and redialed on its own.

use std::{
    collections::{HashMap, VecDeque},
    fs,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, atomic::AtomicU64, mpsc},
    thread,
    time::{Duration, Instant},
};

use quinn::{
    AckFrequencyConfig, Connection, Endpoint, Incoming, RecvStream, SendStream, TransportConfig, congestion::CubicConfig,
    crypto::rustls::HandshakeData,
};
use tokio::{
    runtime::Handle,
    sync::{
        Notify,
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    },
    time::{sleep, sleep_until, timeout},
};

use crate::{
    DeviceKind, Error, Input, MAX_CLIP, NearbyDevice, Picture, Result,
    discovery::{self, Discovery},
    identity::{ALPN_PAIR, ALPN_SESSION, Allow, Identity, peer_fingerprint},
    input::tick,
    pairing,
    proto::{self, Message, PROTOCOL_VERSION},
    store::{Peer, Store, write_atomic},
};

/// UDP port to listen on. Fixed, so a peer paired by IP:port finds us again after a restart.
pub const DEFAULT_PORT: u16 = 47_123;

const KEEP_ALIVE: Duration = Duration::from_secs(15);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const PAIR_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A device appeared on the LAN, or its details changed.
    Nearby(NearbyDevice),
    /// A nearby device left. Carries its fingerprint.
    NearbyGone(String),
    Paired(Peer),
    /// Forgotten, by us or by the peer. Carries its fingerprint.
    Unpaired(String),
    Connected(String),
    Disconnected(String),
    /// The peer runs another protocol version: tell the user to update mDesk.
    VersionMismatch { fingerprint: String, ours: u32, theirs: u32 },
    /// A connected peer sent a message, such as its clipboard.
    Message { from: String, message: Message },
    /// A file transfer moved: once at the start (`done` = 0), then at most every 100 ms.
    /// `incoming` is a file we receive; its `name` is then the sanitized one.
    TransferProgress { id: u64, peer: String, name: String, incoming: bool, done: u64, total: u64 },
    /// Another device's screen, frame by frame. None ends it.
    Picture { from: String, picture: Option<Picture> },
    /// What another device plays, to be heard here: see `SoundSender`.
    Sound { from: String, sound: Vec<u8> },
    /// A file transfer ended. `Ok` holds the file's path: where it was saved, when incoming.
    TransferEnded { id: u64, result: Result<PathBuf, String> },
}

/// Cheap to clone; every clone is the same node.
#[derive(Clone)]
pub struct Node(Arc<Inner>);

struct Inner {
    id: Identity,
    name: Mutex<String>,
    /// Where the name is kept once the user chose one.
    name_file: PathBuf,
    endpoint: Endpoint,
    discovery: Option<Discovery>,
    state: Arc<Mutex<State>>,
    events: UnboundedSender<Event>,
    runtime: Handle,
}

pub(crate) struct State {
    store: Store,
    pairing: pairing::Host,
    nearby: HashMap<String, NearbyDevice>,
    /// Running dial loops, by peer fingerprint. Removing an entry stops its loop.
    dialers: HashMap<String, Arc<Notify>>,
    /// Hashes of the clipboard items peers sent us since our own last copy, newest first: never
    /// sent back. Several, because the app may echo one only after the next has arrived.
    clips_in: VecDeque<blake3::Hash>,
    /// Where received files go; `None` refuses them.
    pub(crate) downloads: Option<PathBuf>,
    /// Running file transfers, by id. Notifying one cancels it.
    pub(crate) transfers: HashMap<u64, Arc<Notify>>,
    /// Where the input of controlling devices goes; `None` refuses it.
    pub(crate) inputs: Option<mpsc::Sender<Input>>,
    pub(crate) links: HashMap<String, Link>,
}

pub(crate) struct Link {
    pub(crate) conn: Connection,
    control: Arc<tokio::sync::Mutex<SendStream>>,
    /// Numbers the pointer positions we send.
    pub(crate) seq: Arc<AtomicU64>,
    /// Keeps the link ticking for a while.
    awake: mpsc::Sender<()>,
}

impl Node {
    /// Loads (or on first run creates) this device's identity and paired peers in `dir`, listens
    /// on UDP `port` (0 = any free port), advertises on mDNS and connects to paired peers.
    /// Must run inside a tokio runtime. It is called `name` until the user chooses another with `rename`.
    pub async fn start(dir: &Path, name: &str, port: u16) -> Result<(Self, UnboundedReceiver<Event>)> {
        let id = Identity::load_or_create(dir)?;
        let name_file = dir.join("name");
        let name = fs::read_to_string(&name_file).ok().and_then(|n| clean(&n)).unwrap_or_else(|| name.to_owned());
        let state = Arc::new(Mutex::new(State {
            store: Store::load(dir)?,
            pairing: pairing::Host::default(),
            nearby: HashMap::new(),
            links: HashMap::new(),
            dialers: HashMap::new(),
            clips_in: VecDeque::new(),
            downloads: None,
            transfers: HashMap::new(),
            inputs: None,
        }));
        // Unknown certificates get past TLS only while we show a pairing code, and even then
        // `accept` lets them into pairing only.
        let known = state.clone();
        let allow: Allow = Arc::new(move |fp| {
            let s = known.lock().unwrap();
            s.store.get(fp).is_some() || s.pairing.is_open()
        });
        let mut server = id.server_config(allow)?;
        server.transport_config(transport(false));
        let endpoint = Endpoint::server(server, (Ipv4Addr::UNSPECIFIED, port).into())?;

        // Without mDNS (blocked network, tests) everything still works through IP:port.
        let (found_tx, mut found_rx) = unbounded_channel();
        let port = endpoint.local_addr()?.port();
        // On iOS only the system may use multicast: the app asks it, and says what it hears with `found`.
        let discovery = (!cfg!(test) && !cfg!(target_os = "ios")).then(|| Discovery::start(&name, &id.fingerprint, port, found_tx).ok()).flatten();

        let (events, rx) = unbounded_channel();
        let runtime = Handle::current();
        let node = Self(Arc::new(Inner { id, name: name.into(), name_file, endpoint, discovery, state, events, runtime }));
        let n = node.clone();
        tokio::spawn(async move {
            while let Some(e) = found_rx.recv().await {
                n.on_discovery(e);
            }
        });
        let n = node.clone();
        tokio::spawn(async move {
            while let Some(incoming) = n.0.endpoint.accept().await {
                tokio::spawn(n.clone().accept(incoming));
            }
        });
        for peer in node.peers() {
            node.ensure_dialer(&peer.fingerprint);
        }
        Ok((node, rx))
    }

    pub fn fingerprint(&self) -> &str {
        &self.0.id.fingerprint
    }

    /// The UDP port we listen on, for typing in as IP:port on another device.
    pub fn port(&self) -> u16 {
        self.0.endpoint.local_addr().map_or(0, |a| a.port())
    }

    pub fn peers(&self) -> Vec<Peer> {
        self.state().store.list().to_vec()
    }

    pub fn nearby(&self) -> Vec<NearbyDevice> {
        self.state().nearby.values().cloned().collect()
    }

    /// Round-trip time to a paired peer, or `None` when it is not connected.
    pub fn rtt(&self, fingerprint: &str) -> Option<Duration> {
        self.state().links.get(fingerprint).map(|l| l.conn.rtt())
    }

    /// Shows a new 6-digit code and accepts one pairing with it. The code is spent on success.
    pub fn open_pairing(&self) -> String {
        self.state().pairing.open()
    }

    pub fn close_pairing(&self) {
        self.state().pairing.close();
    }

    /// Spends the code we show on something that can't pair over QUIC, such as a phone's browser.
    /// Wrong codes count towards the same lock.
    pub fn use_code(&self, code: &str) -> Result<()> {
        let pairing = &mut self.state().pairing;
        let ours = pairing.begin().map_err(|why| if why == pairing::LOCKED { Error::Locked } else { Error::NotPairing })?;
        let right = ours == digits(code);
        pairing.end(right);
        if right { Ok(()) } else { Err(Error::WrongCode) }
    }

    /// Pairs with the device at `addr` that shows `code`. Spaces in the code are fine.
    pub async fn pair(&self, addr: SocketAddr, code: &str) -> Result<Peer> {
        let code = digits(code);
        if code.len() != 6 {
            return Err(Error::WrongCode);
        }
        let attempt = async {
            // Any certificate is fine here: SPAKE2 binds the one we saw to the code.
            let conn = self.connect(addr, ALPN_PAIR, Arc::new(|_| true)).await.map_err(|e| match e {
                Error::Connection(reason) => pairing::refusal(reason),
                e => e,
            })?;
            let fingerprint = peer_fingerprint(&conn).ok_or(Error::Protocol)?;
            let offer = pairing::join(&conn, &code, &self.name(), self.fingerprint(), &fingerprint)
                .await
                .map_err(|e| conn.close_reason().map_or(e, pairing::refusal))?;
            conn.close(0u32.into(), b"paired");
            Ok::<_, Error>(Peer { name: offer.name, kind: offer.kind, fingerprint, addr })
        };
        let peer = timeout(PAIR_TIMEOUT, attempt).await??;
        self.add_peer(peer.clone())?;
        Ok(peer)
    }

    /// Forgets the peer here and, if it is connected, on its side too.
    pub async fn unpair(&self, fingerprint: &str) -> Result<()> {
        let link = self.state().links.remove(fingerprint);
        if let Some(l) = link {
            // Wait for the peer to hang up, so closing doesn't cut our message off.
            if proto::write(&mut *l.control.lock().await, &Message::Unpair).await.is_ok() {
                let _ = timeout(CONNECT_TIMEOUT, l.conn.closed()).await;
            }
            l.conn.close(0u32.into(), b"unpaired");
        }
        self.forget(fingerprint)
    }

    /// Sends `message` to a connected peer. Clipboard content that a peer just sent us is skipped
    /// without an error, so a copy never echoes between devices.
    pub async fn send(&self, fingerprint: &str, message: &Message) -> Result<()> {
        match message {
            Message::Hello { .. } | Message::Unpair => return Err(Error::Protocol),
            Message::Clipboard(clip) => {
                if clip.len() > MAX_CLIP {
                    return Err(Error::TooLarge);
                }
                let hash = clip.hash();
                let mut s = self.state();
                if s.clips_in.contains(&hash) {
                    return Ok(());
                }
                // A copy made here, so what arrived before it can no longer come back as an echo.
                s.clips_in.clear();
            }
            _ => {}
        }
        self.write_control(fingerprint, message).await
    }

    pub(crate) async fn write_control(&self, fingerprint: &str, message: &Message) -> Result<()> {
        let control = {
            let s = self.state();
            let link = s.links.get(fingerprint).ok_or(Error::NotConnected)?;
            if let Message::Acts(_) = message {
                let _ = link.awake.send(());
            }
            link.control.clone()
        };
        proto::write(&mut *control.lock().await, message).await
    }

    pub(crate) fn conn(&self, fingerprint: &str) -> Option<Connection> {
        self.state().links.get(fingerprint).map(|l| l.conn.clone())
    }

    /// Says goodbye on mDNS and closes every connection. Call before the app quits.
    pub async fn shutdown(&self) {
        self.0.endpoint.close(0u32.into(), b"quit");
        if let Some(d) = &self.0.discovery {
            d.shutdown().await;
        }
        let _ = timeout(Duration::from_secs(1), self.0.endpoint.wait_idle()).await;
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap()
    }

    pub(crate) fn runtime(&self) -> &Handle {
        &self.0.runtime
    }

    pub(crate) fn emit(&self, event: Event) {
        let _ = self.0.events.send(event);
    }

    /// What this device has to say about itself on mDNS, where the app does that: its TXT record.
    pub fn txt(&self) -> [(&'static str, String); 4] {
        discovery::txt(&self.name(), self.fingerprint())
    }

    /// What other devices call this one.
    pub fn name(&self) -> String {
        self.0.name.lock().unwrap().clone()
    }

    /// Keeps the name, and tells it to everyone: those that are linked now, and the others when they link.
    pub fn rename(&self, name: &str) -> Result<()> {
        let name = clean(name).ok_or(Error::NoName)?;
        write_atomic(&self.0.name_file, name.as_bytes())?;
        *self.0.name.lock().unwrap() = name.clone();
        if let Some(discovery) = &self.0.discovery {
            discovery.announce(&name)?;
        }
        let linked: Vec<_> = self.state().links.keys().cloned().collect();
        linked.into_iter().for_each(|fp| self.tell_name(fp));
        Ok(())
    }

    fn tell_name(&self, fp: String) {
        let node = self.clone();
        self.0.runtime.spawn(async move { _ = node.write_control(&fp, &Message::Name(node.name())).await });
    }

    /// The app found a device on mDNS.
    pub fn found(&self, txt: &HashMap<String, String>, addr: SocketAddr) {
        if let Some(d) = NearbyDevice::read(|key| txt.get(key).map(String::as_str), addr)
            && d.fingerprint != self.fingerprint()
        {
            self.on_discovery(Event::Nearby(d));
        }
    }

    /// A device that the app found has left.
    pub fn gone(&self, fingerprint: &str) {
        self.on_discovery(Event::NearbyGone(fingerprint.to_owned()));
    }

    fn on_discovery(&self, event: Event) {
        let mut s = self.state();
        match &event {
            Event::Nearby(d) => {
                s.nearby.insert(d.fingerprint.clone(), d.clone());
                // A paired peer showed up (again): dial now rather than at the next retry.
                if let Some(wake) = s.dialers.get(&d.fingerprint) {
                    wake.notify_one();
                }
            }
            Event::NearbyGone(fp) => {
                s.nearby.remove(fp);
            }
            _ => {}
        }
        drop(s);
        self.emit(event);
    }

    fn add_peer(&self, peer: Peer) -> Result<()> {
        self.state().store.upsert(peer.clone())?;
        self.ensure_dialer(&peer.fingerprint);
        self.emit(Event::Paired(peer));
        Ok(())
    }

    fn forget(&self, fingerprint: &str) -> Result<()> {
        let mut s = self.state();
        let removed = s.store.remove(fingerprint)?;
        let link = s.links.remove(fingerprint);
        if let Some(wake) = s.dialers.remove(fingerprint) {
            wake.notify_one();
        }
        drop(s);
        if let Some(l) = link {
            l.conn.close(0u32.into(), b"unpaired");
        }
        if removed {
            self.emit(Event::Unpaired(fingerprint.to_owned()));
        }
        Ok(())
    }

    async fn accept(self, incoming: Incoming) {
        let Ok(conn) = incoming.await else { return };
        let Some(fp) = peer_fingerprint(&conn) else { return };
        let alpn = conn.handshake_data().and_then(|h| h.downcast::<HandshakeData>().ok()).and_then(|h| h.protocol);
        if alpn.as_deref() == Some(ALPN_PAIR) {
            self.host_pairing(conn, fp).await;
        } else if alpn.as_deref() == Some(ALPN_SESSION) && self.state().store.get(&fp).is_some() {
            if let Ok(Ok(control)) = timeout(CONNECT_TIMEOUT, conn.accept_bi()).await {
                let _ = self.hello(conn, fp, control, false).await;
            }
        } else {
            // An unknown certificate that got through TLS because a pairing code is showing.
            conn.close(0u32.into(), b"unknown peer");
        }
    }

    async fn host_pairing(&self, conn: Connection, fp: String) {
        let code = match self.state().pairing.begin() {
            Ok(code) => code,
            Err(reason) => return conn.close(reason, b""),
        };
        let name = self.name();
        let attempt = pairing::respond(&conn, &code, &name, self.fingerprint(), &fp);
        let result = timeout(PAIR_TIMEOUT, attempt).await.unwrap_or_else(|e| Err(e.into())).and_then(
            |(offer, send, reply)| {
                let peer = Peer { name: offer.name, kind: offer.kind, fingerprint: fp, addr: conn.remote_address() };
                self.add_peer(peer)?;
                Ok((send, reply))
            },
        );
        // Count the attempt before the joiner hears the verdict, so it can't retry ahead of the lock.
        self.state().pairing.end(result.is_ok());
        match result {
            Ok((mut send, reply)) => {
                // The joiner hangs up once it has our confirmation.
                if proto::write(&mut send, &reply).await.is_ok() {
                    let _ = timeout(CONNECT_TIMEOUT, conn.closed()).await;
                }
            }
            Err(Error::WrongCode) => conn.close(pairing::WRONG_CODE, b""),
            Err(_) => conn.close(0u32.into(), b""),
        }
    }

    async fn connect(&self, addr: SocketAddr, alpn: &[u8], allow: Allow) -> Result<Connection> {
        let mut config = self.0.id.client_config(alpn, allow)?;
        config.transport_config(transport(true));
        Ok(timeout(CONNECT_TIMEOUT, self.0.endpoint.connect_with(config, addr, "mdesk")?).await??)
    }

    /// Exchanges `Message::Hello` on the control stream; both sides learn the other's version.
    async fn hello(&self, conn: Connection, fp: String, control: (SendStream, RecvStream), dialer: bool) -> Result<()> {
        let (mut send, mut recv) = control;
        let ours = Message::Hello { version: PROTOCOL_VERSION };
        if dialer {
            proto::write(&mut send, &ours).await?;
        }
        let Message::Hello { version } = proto::read(&mut recv).await? else { return Err(Error::Protocol) };
        if !dialer {
            proto::write(&mut send, &ours).await?;
        }
        if version != PROTOCOL_VERSION {
            // The dialer hangs up once it has both Hellos; waiting for that keeps ours from being cut off.
            if !dialer {
                let _ = timeout(CONNECT_TIMEOUT, conn.closed()).await;
            }
            conn.close(0u32.into(), b"version mismatch");
            self.emit(Event::VersionMismatch { fingerprint: fp, ours: PROTOCOL_VERSION, theirs: version });
            return Err(Error::VersionMismatch { ours: PROTOCOL_VERSION, theirs: version });
        }
        self.register(conn, fp, send, recv);
        Ok(())
    }

    fn register(&self, conn: Connection, fp: String, send: SendStream, mut recv: RecvStream) {
        let mut s = self.state();
        // Checked again under the lock: the peer may have been unpaired while we connected.
        let Some(peer) = s.store.get(&fp).cloned() else { return conn.close(0u32.into(), b"unpaired") };
        if peer.addr != conn.remote_address() {
            // Only a hint for the next dial; the old address is still a fine fallback.
            let _ = s.store.upsert(Peer { addr: conn.remote_address(), ..peer });
        }
        let (awake, calls) = mpsc::channel();
        let to = conn.clone();
        // An empty one means nothing to the other side. The thread ends with the link.
        thread::spawn(move || tick(&calls, |()| _ = to.send_datagram(Default::default())));
        let link = Link { conn: conn.clone(), control: Arc::new(send.into()), seq: Arc::default(), awake };
        let old = s.links.insert(fp.clone(), link);
        drop(s);
        // Newest wins: a fresh dial after a network drop or a restart replaces the stalled connection.
        if let Some(old) = old {
            old.conn.close(0u32.into(), b"replaced");
            self.emit(Event::Disconnected(fp.clone()));
        }
        self.emit(Event::Connected(fp.clone()));
        self.tell_name(fp.clone());
        tokio::spawn(self.clone().receive_input(fp.clone(), conn.clone()));
        // Every other stream that goes both ways carries one file.
        let (node, files, peer) = (self.clone(), conn.clone(), fp.clone());
        tokio::spawn(async move {
            while let Ok(streams) = files.accept_bi().await {
                tokio::spawn(node.clone().receive_file(peer.clone(), streams));
            }
        });
        let node = self.clone();
        tokio::spawn(async move {
            // A frame can hold one full clipboard item; a broken one, or a stray Hello, ends the link.
            loop {
                match proto::read_max(&mut recv, MAX_CLIP + 1024).await {
                    Ok(Message::Unpair) => {
                        let _ = node.forget(&fp);
                        return;
                    }
                    Ok(Message::Name(name)) => {
                        let mut s = node.state();
                        let old = s.store.get(&fp).cloned();
                        if let (Some(name), Some(old)) = (clean(&name), old)
                            && name != old.name
                        {
                            let _ = s.store.upsert(Peer { name: name.clone(), ..old });
                            drop(s);
                            node.emit(Event::Message { from: fp.clone(), message: Message::Name(name) });
                        }
                    }
                    // Checked here too: a peer's build may not cap what it sends.
                    Ok(Message::Clipboard(clip)) if clip.len() > MAX_CLIP => {}
                    Ok(Message::Clipboard(clip)) => {
                        let mut s = node.state();
                        s.clips_in.push_front(clip.hash());
                        s.clips_in.truncate(16);
                        drop(s);
                        node.emit(Event::Message { from: fp.clone(), message: Message::Clipboard(clip) });
                    }
                    Ok(Message::Hello { .. }) | Err(_) => break,
                    Ok(message) => node.emit(Event::Message { from: fp.clone(), message }),
                }
            }
            let mut s = node.state();
            if s.links.get(&fp).is_some_and(|l| l.conn.stable_id() == conn.stable_id()) {
                s.links.remove(&fp);
                drop(s);
                conn.close(0u32.into(), b"");
                node.emit(Event::Disconnected(fp));
            }
        });
    }

    /// Only one side dials, so the two never race to build two links: the one with the smaller
    /// fingerprint. An iPhone always does, because it knows best when it is there.
    fn ensure_dialer(&self, fp: &str) {
        let mut s = self.state();
        let Some(peer) = s.store.get(fp) else { return };
        let (ours, theirs) = (DeviceKind::this().is_ios(), peer.kind.is_ios());
        let dials = if ours == theirs { self.fingerprint() < fp } else { ours };
        if !dials || s.dialers.contains_key(fp) {
            return;
        }
        let wake = Arc::new(Notify::new());
        s.dialers.insert(fp.to_owned(), wake.clone());
        tokio::spawn(self.clone().dial_loop(fp.to_owned(), wake));
    }

    async fn dial_loop(self, fp: String, wake: Arc<Notify>) {
        let mut lost = Instant::now();
        loop {
            let addr = {
                let s = self.state();
                let mine = s.dialers.get(&fp).is_some_and(|w| Arc::ptr_eq(w, &wake));
                let Some(peer) = s.store.get(&fp).filter(|_| mine) else { return };
                s.nearby.get(&fp).map_or(peer.addr, |d| d.addr)
            };
            let started = tokio::time::Instant::now();
            let result = self.dial(&fp, addr).await;
            match &result {
                Ok(conn) => {
                    watch(conn).await;
                    lost = Instant::now();
                }
                Err(Error::Connect(quinn::ConnectError::EndpointStopping)) => return,
                Err(_) => {}
            }
            // An attempt every second for a minute after losing the peer, then every 10 s.
            let slow = lost.elapsed() > Duration::from_secs(60) || matches!(result, Err(Error::VersionMismatch { .. }));
            tokio::select! {
                _ = sleep_until(started + Duration::from_secs(if slow { 10 } else { 1 })) => {}
                _ = wake.notified() => {}
            }
        }
    }

    async fn dial(&self, fp: &str, addr: SocketAddr) -> Result<Connection> {
        let pinned = fp.to_owned();
        let conn = self.connect(addr, ALPN_SESSION, Arc::new(move |seen| seen == pinned)).await?;
        let control = conn.open_bi().await?;
        timeout(CONNECT_TIMEOUT, self.hello(conn.clone(), fp.to_owned(), control, true)).await??;
        Ok(conn)
    }
}

/// A name that fits on a tile, or None when nothing is left of it.
fn clean(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    Some(name.trim().to_owned()).filter(|n| !n.is_empty())
}

fn transport(keep_alive: bool) -> Arc<TransportConfig> {
    let mut t = TransportConfig::default();
    t.max_idle_timeout(Some(IDLE_TIMEOUT.try_into().expect("30 s is a valid idle timeout")));
    // LAN round trips take milliseconds. The 333 ms default spaces handshake retries 1 s and then
    // 2 s apart, which is how long a redial could miss the network coming back.
    t.initial_rtt(Duration::from_millis(100));
    // Only the dialer pings, so an idle link costs one packet each way per 15 s.
    t.keep_alive_interval(keep_alive.then_some(KEEP_ALIVE));
    // Wi-Fi takes turns, so an answer to every second packet holds up the pictures it answers.
    let mut acks = AckFrequencyConfig::default();
    acks.ack_eliciting_threshold(10u32.into()).max_ack_delay(Some(Duration::from_millis(5)));
    t.ack_frequency_config(Some(acks));
    // The first picture of a screen goes in one go, instead of 15 KB and then waiting for an answer.
    let mut start = CubicConfig::default();
    start.initial_window(512 << 10);
    t.congestion_controller_factory(Arc::new(start));
    // What is on its way and not confirmed. Enough for 100 MB/s at 5 ms. With more, a weak link would show
    // pictures of a second ago, and the pointer would queue behind a file in the router.
    t.send_window(512 << 10);
    // Room for a few pointer positions. On a busy link old ones are dropped, not queued up.
    t.datagram_send_buffer_size(256);
    Arc::new(t)
}

/// Returns when `conn` closes, or once nothing we sent has been acked for 2 s (Wi-Fi dropped).
/// QUIC backs its retransmits off exponentially, so after a long outage the old connection can
/// take many seconds to notice the network is back; a fresh dial gets there within a second or two.
async fn watch(conn: &Connection) {
    let (mut acks, mut sent_by_then, mut since) = (0, 0, None::<Instant>);
    loop {
        tokio::select! {
            _ = conn.closed() => return,
            _ = sleep(Duration::from_secs(1)) => {}
        }
        let s = conn.stats();
        let sent = s.frame_tx.stream + s.frame_tx.ping + s.frame_tx.datagram + s.frame_tx.immediate_ack;
        if s.frame_rx.acks != acks {
            (acks, sent_by_then, since) = (s.frame_rx.acks, sent, None);
        } else if sent > sent_by_then && since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(2) {
            return;
        }
    }
}

fn digits(code: &str) -> String {
    code.chars().filter(char::is_ascii_digit).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    use tokio::net::UdpSocket;

    use super::*;
    use crate::test_util::{addr, next, node, paired, test_dir};

    fn link(node: &Node, fp: &str) -> Connection {
        node.state().links[fp].conn.clone()
    }

    #[tokio::test]
    async fn hello_connects_and_idle_link_is_quiet() {
        let ((a, _a_rx), (b, _b_rx)) = paired().await;
        assert!(a.rtt(b.fingerprint()).is_some() && b.rtt(a.fingerprint()).is_some());
        let (ab, ba) = (link(&a, b.fingerprint()), link(&b, a.fingerprint()));
        assert!(ab.max_datagram_size().is_some(), "datagrams are on");

        sleep(Duration::from_secs(1)).await;
        let sent = |c: &Connection| c.stats().udp_tx.datagrams;
        let before = (sent(&ab), sent(&ba));
        sleep(Duration::from_secs(3)).await;
        assert_eq!((sent(&ab), sent(&ba)), before, "an idle link only sends the 15 s keep-alive");

        a.send(b.fingerprint(), &Message::Acts(Vec::new())).await.unwrap();
        sleep(Duration::from_secs(1)).await;
        let ticks = sent(&ab) - before.0;
        assert!(ticks >= 60, "{ticks} in the second after a finger moved"); // 128, on a computer with nothing else to do
        eprintln!("{ticks} in a second, {:?} there and back", ab.rtt());
    }

    #[tokio::test]
    async fn the_app_can_do_the_finding() {
        let ((a, _a_rx), (b, mut b_rx)) = (node("A").await, node("B").await);
        let txt = HashMap::from(a.txt().map(|(key, value)| (key.to_owned(), value)));
        b.found(&txt, addr(&a));
        next(&mut b_rx, |e| matches!(e, Event::Nearby(d) if d.name == "A")).await;
        a.found(&txt, addr(&a));
        assert!(a.nearby().is_empty(), "itself");
        b.found(&HashMap::from([("fp".to_owned(), "../x".to_owned())]), addr(&a));
        assert_eq!(b.nearby().len(), 1, "garbage");
        b.gone(a.fingerprint());
        assert!(b.nearby().is_empty());
    }

    #[tokio::test]
    async fn a_new_name_stays_and_reaches_the_others() {
        let ((a, _a_rx), (b, mut b_rx)) = paired().await;
        assert!(matches!(a.rename(" \n "), Err(Error::NoName)));
        a.rename(" Studio\n ").unwrap();
        next(&mut b_rx, |e| matches!(e, Event::Message { message: Message::Name(n), .. } if n == "Studio")).await;
        assert_eq!((a.name().as_str(), b.peers()[0].name.as_str()), ("Studio", "Studio"));
        assert_eq!(a.txt()[0].1, "Studio");

        let dir = test_dir();
        drop(Node::start(&dir, "Mac", 0).await.unwrap().0.rename("Desk"));
        assert_eq!(Node::start(&dir, "Mac", 0).await.unwrap().0.name(), "Desk");
    }

    #[tokio::test]
    async fn version_mismatch_is_a_typed_error_both_ways() {
        let (a, mut a_rx) = node("A").await;
        let fake = Identity::load_or_create(&test_dir()).unwrap();
        let any: Allow = Arc::new(|_| true);
        let ep = Endpoint::server(fake.server_config(any).unwrap(), (Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        let fake_addr = ep.local_addr().unwrap();
        let peer = Peer { name: "new".into(), kind: DeviceKind::Linux, fingerprint: fake.fingerprint.clone(), addr: fake_addr };
        a.state().store.upsert(peer).unwrap();

        // A newer peer dials A: A answers with its own version, then reports the mismatch.
        let a_fp = a.fingerprint().to_owned();
        let config = fake.client_config(ALPN_SESSION, Arc::new(move |fp| fp == a_fp)).unwrap();
        let conn = ep.connect_with(config, addr(&a), "mdesk").unwrap().await.unwrap();
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        proto::write(&mut send, &Message::Hello { version: 99 }).await.unwrap();
        assert_eq!(proto::read::<Message>(&mut recv).await.unwrap(), Message::Hello { version: PROTOCOL_VERSION });
        conn.close(0u32.into(), b"");
        next(&mut a_rx, |e| matches!(e, Event::VersionMismatch { theirs: 99, .. })).await;

        // A dials the newer peer: the dial fails with a typed error, not a panic.
        tokio::spawn(async move {
            let conn = ep.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            proto::read::<Message>(&mut recv).await.unwrap();
            proto::write(&mut send, &Message::Hello { version: 99 }).await.unwrap();
            conn.closed().await;
        });
        let err = a.dial(&fake.fingerprint, fake_addr).await.unwrap_err();
        assert!(matches!(err, Error::VersionMismatch { ours: PROTOCOL_VERSION, theirs: 99 }), "{err}");
        assert!(err.to_string().contains("update mDesk"));
    }

    #[tokio::test]
    async fn a_computer_waits_for_iphones() {
        let (a, _a_rx) = node("A").await;
        for (fingerprint, kind) in [("f".repeat(64), DeviceKind::Iphone), ("g".repeat(64), DeviceKind::Windows)] {
            a.add_peer(Peer { name: "x".into(), kind, fingerprint, addr: addr(&a) }).unwrap();
        }
        assert_eq!(a.state().dialers.keys().collect::<Vec<_>>(), [&"g".repeat(64)]);
    }

    #[tokio::test]
    async fn unknown_certificate_refused_even_from_known_ip() {
        let ((a, _a_rx), (b, _b_rx)) = paired().await;
        // S shares 127.0.0.1 with B, a paired peer, but has its own certificate.
        let (s, _s_rx) = node("S").await;
        assert!(s.dial(a.fingerprint(), addr(&a)).await.is_err(), "TLS refuses it");
        a.open_pairing();
        assert!(s.dial(a.fingerprint(), addr(&a)).await.is_err(), "past TLS while pairing, but no session");
        assert!(a.rtt(s.fingerprint()).is_none());
        // And the dialing side pins too: S answering at "A's" address is refused.
        assert!(b.dial(a.fingerprint(), addr(&s)).await.is_err());
    }

    #[tokio::test]
    async fn unpair_forgets_on_both_sides() {
        let ((a, mut a_rx), (b, mut b_rx)) = paired().await;
        a.unpair(b.fingerprint()).await.unwrap();
        next(&mut a_rx, |e| *e == Event::Unpaired(b.fingerprint().to_owned())).await;
        next(&mut b_rx, |e| *e == Event::Unpaired(a.fingerprint().to_owned())).await;
        assert!(a.peers().is_empty() && b.peers().is_empty());
        assert!(a.rtt(b.fingerprint()).is_none() && b.rtt(a.fingerprint()).is_none());
    }

    #[tokio::test]
    async fn reconnects_after_peer_restarts_without_code() {
        let (dirs, names) = ([test_dir(), test_dir()], ["A", "B"]);
        let (a, mut a_rx) = Node::start(&dirs[0], names[0], 0).await.unwrap();
        let (b, mut b_rx) = Node::start(&dirs[1], names[1], 0).await.unwrap();
        b.pair(addr(&a), &a.open_pairing()).await.unwrap();
        next(&mut a_rx, |e| matches!(e, Event::Connected(_))).await;
        next(&mut b_rx, |e| matches!(e, Event::Connected(_))).await;

        // Restart the side that only accepts, so the other's redial has to find it.
        let a_dials = a.fingerprint() < b.fingerprint();
        let ((dialer, mut dialer_rx), (acceptor, _)) = if a_dials { ((a, a_rx), (b, b_rx)) } else { ((b, b_rx), (a, a_rx)) };
        let (dir, name, port, fp) = (&dirs[usize::from(a_dials)], names[usize::from(a_dials)], acceptor.port(), acceptor.fingerprint().to_owned());
        acceptor.shutdown().await;
        drop(acceptor);
        next(&mut dialer_rx, |e| *e == Event::Disconnected(fp.clone())).await;

        let restarted = Instant::now();
        let (back, mut back_rx) = loop {
            match Node::start(dir, name, port).await {
                Ok(node) => break node,
                Err(_) => sleep(Duration::from_millis(20)).await, // old socket still closing
            }
        };
        assert_eq!(back.fingerprint(), fp);
        next(&mut back_rx, |e| *e == Event::Connected(dialer.fingerprint().to_owned())).await;
        next(&mut dialer_rx, |e| *e == Event::Connected(fp.clone())).await;
        assert!(restarted.elapsed() < Duration::from_secs(3), "took {:?}", restarted.elapsed());
    }

    /// A peer that restarts at once is back before its old link times out here. It has forgotten what we
    /// told it, so the app has to hear that this is a new link.
    #[tokio::test]
    async fn a_replaced_link_is_a_new_connection() {
        let ((a, _a_rx), (b, mut b_rx)) = paired().await;
        while b_rx.try_recv().is_ok() {}
        a.dial(b.fingerprint(), addr(&b)).await.unwrap();
        next(&mut b_rx, |e| *e == Event::Disconnected(a.fingerprint().to_owned())).await;
        next(&mut b_rx, |e| *e == Event::Connected(a.fingerprint().to_owned())).await;
        assert!(b.rtt(a.fingerprint()).is_some());
    }

    #[tokio::test]
    async fn reconnects_within_3s_after_network_returns() {
        let ((a, _a_rx), (b, _b_rx)) = paired().await;
        let (dialer, acceptor) = if a.fingerprint() < b.fingerprint() { (a, b) } else { (b, a) };
        let fp = acceptor.fingerprint().to_owned();

        // Route the dialer through a UDP relay we can cut, then make it redial through it.
        let cut = Arc::new(AtomicBool::new(false));
        let relay = relay(addr(&acceptor), cut.clone()).await;
        let peer = Peer { addr: relay, ..dialer.peers()[0].clone() };
        dialer.state().store.upsert(peer).unwrap();
        link(&dialer, &fp).close(0u32.into(), b"");
        let deadline = Instant::now() + Duration::from_secs(5);
        while dialer.state().links.get(&fp).is_none_or(|l| l.conn.remote_address() != relay) {
            assert!(Instant::now() < deadline, "no link through the relay");
            sleep(Duration::from_millis(50)).await;
        }

        // Wi-Fi drops for 6 s while we have something to send.
        let old = link(&dialer, &fp);
        cut.store(true, Relaxed);
        old.open_uni().await.unwrap().write_all(b"x").await.unwrap();
        sleep(Duration::from_secs(6)).await;
        cut.store(false, Relaxed);

        let back = Instant::now();
        while dialer.state().links.get(&fp).is_none_or(|l| l.conn.stable_id() == old.stable_id()) {
            assert!(back.elapsed() < Duration::from_secs(3), "not reconnected within 3 s");
            sleep(Duration::from_millis(50)).await;
        }
        eprintln!("reconnected {:?} after the network returned", back.elapsed());
    }

    /// Forwards UDP between one client and `upstream`, dropping everything while `cut` is set.
    async fn relay(upstream: SocketAddr, cut: Arc<AtomicBool>) -> SocketAddr {
        let front = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let back = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        back.connect(upstream).await.unwrap();
        let addr = front.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut up, mut down, mut client) = ([0; 2048], [0; 2048], None);
            loop {
                tokio::select! {
                    Ok((n, from)) = front.recv_from(&mut up) => {
                        client = Some(from);
                        if !cut.load(Relaxed) { let _ = back.send(&up[..n]).await; }
                    }
                    Ok(n) = back.recv(&mut down) => {
                        if let (Some(c), false) = (client, cut.load(Relaxed)) { let _ = front.send_to(&down[..n], c).await; }
                    }
                }
            }
        });
        addr
    }

    #[tokio::test]
    async fn a_code_works_once_and_three_wrong_ones_lock_it() {
        let (a, _rx) = node("A").await;
        assert!(matches!(a.use_code("123456"), Err(Error::NotPairing)));
        let code = a.open_pairing();
        assert!(a.use_code(&format!("{} {}", &code[..3], &code[3..])).is_ok());
        assert!(matches!(a.use_code(&code), Err(Error::NotPairing)), "spent");

        let code = a.open_pairing();
        for _ in 0..3 {
            assert!(matches!(a.use_code(""), Err(Error::WrongCode)));
        }
        assert!(matches!(a.use_code(&code), Err(Error::Locked)), "even the right one, for a minute");
    }
}
