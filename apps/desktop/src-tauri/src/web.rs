//! mDesk in a phone's browser: a small page on the local network, for phones and tablets without
//! the app.
//!
//! Everything is an ordinary HTTPS request. Safari is unreliable with WebSockets on a certificate
//! that the user accepted by hand, so the page asks for news with a request that waits.

use std::{
    collections::HashMap,
    convert::Infallible,
    error::Error as StdError,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use bytes::Bytes;
use futures_util::stream;
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    HeaderMap, Request, Response, StatusCode,
    body::{Body, Frame},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use mdesk_core::{Act, Clip, Error, Held, InputEvent, Node, Screen, web_tls};
use qrcode::{QrCode, render::svg};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, Url, async_runtime::JoinHandle};
use tokio::{
    io::AsyncReadExt,
    net::TcpStream,
    sync::watch,
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_rustls::TlsAcceptor;

use crate::{
    clipboard::Clipboard,
    input::{self, Injector, KEY_SHIFT, us_key},
    net, saved,
    sharing::{desktop, lock},
};

const INDEX: &str = include_str!("../phone/index.html");
const LOGO: &str = include_str!("../../static/icon.svg");
const ICON: &[u8] = include_bytes!("../icons/icon.png");
const SCRIPT: &str = include_str!("../phone/phone.js");
const STYLE: &str = concat!(include_str!("../../src/lib/tokens.css"), include_str!("../phone/phone.css"));
/// The page only ever talks to us, and no other page can frame it.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                      img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const COOKIE: &str = "__Host-mdesk";
/// How long a request for news waits. Phones and routers drop silent connections after longer.
const WAIT: Duration = Duration::from_secs(25);
/// The page asks again at once, so after this long without a request it is gone.
const GONE: Duration = Duration::from_secs(5);
/// A phone that went silent must not leave a mouse button down.
const SILENT: Duration = Duration::from_secs(3);
const MAX_OPEN: usize = 64;
const MAX_TEXT: usize = 4 << 20;
const CHUNK: usize = 256 << 10;

type Reply = Response<UnsyncBoxBody<Bytes, io::Error>>;
/// What went wrong, in words for the person with the phone.
type Fail = (StatusCode, String);

pub struct Web {
    /// None in tests.
    app: Option<AppHandle>,
    node: Node,
    name: String,
    dir: PathBuf,
    state: Mutex<State>,
    /// Counts up whenever the page has something new to show.
    changed: watch::Sender<u64>,
    acts: mpsc::Sender<Vec<Act>>,
}

#[derive(Default)]
struct State {
    devices: Vec<Device>,
    live: HashMap<String, Live>,
    pairing: bool,
    server: Option<JoinHandle<()>>,
}

/// A phone or tablet that typed the code.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Device {
    id: String,
    name: String,
    kind: Kind,
    /// SHA-256 of the token in its cookie. The token itself is only on the phone.
    token: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Iphone,
    Ipad,
    Android,
    Browser,
}

#[derive(Default)]
struct Live {
    requests: usize,
    seen: Option<Instant>,
    addr: Option<IpAddr>,
    offers: Vec<Offer>,
}

/// A file that waits for a tap on the phone.
#[derive(Serialize, Clone)]
struct Offer {
    id: String,
    name: String,
    size: u64,
    taken: bool,
    #[serde(skip)]
    path: PathBuf,
}

/// Lets phones in that paired before, and waits for new ones while a code is shown.
pub fn start(app: &AppHandle, node: &Node, name: &str) {
    let (acts, queue) = mpsc::channel();
    let opened = || -> Result<_, Box<dyn StdError + Send + Sync>> {
        Web::open(Some(app.clone()), node.clone(), name, app.path().app_data_dir()?, acts)
    };
    let web = match opened() {
        Ok(web) => web,
        Err(e) => return eprintln!("phones can't join: {e}"),
    };
    if let Err(e) = web.update() {
        eprintln!("phones can't join: {e}");
    }
    app.manage(web);
    let app = app.clone();
    thread::spawn(move || play(&queue, || desktop(&app)));
}

/// The server, when `id` is a phone that uses the page.
pub fn serving(app: &AppHandle, id: &str) -> Option<Arc<Web>> {
    let web = app.try_state::<Arc<Web>>()?;
    let known = lock(&web.state).devices.iter().any(|d| d.id == id);
    known.then(|| web.inner().clone())
}

impl Web {
    fn open(
        app: Option<AppHandle>,
        node: Node,
        name: &str,
        dir: PathBuf,
        acts: mpsc::Sender<Vec<Act>>,
    ) -> Result<Arc<Self>, Box<dyn StdError + Send + Sync>> {
        let state = State { devices: saved::load(&dir.join("web-devices.json"))?, ..Default::default() };
        // Not from 0: a page that stayed open over a restart would think it knows the news.
        let rev = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_millis() as u64;
        let (changed, _) = watch::channel(rev);
        Ok(Arc::new(Self { app, node, name: name.into(), dir, state: Mutex::new(state), changed, acts }))
    }

    /// Starts accepting phones, and returns the page's address and a QR code that also has `code`.
    pub fn show(self: &Arc<Self>, code: &str) -> Result<Value, String> {
        lock(&self.state).pairing = true;
        self.update()?;
        let ip = net::lan_ip().ok_or("Connect this computer to a network first.")?;
        let url = format!("https://{}", SocketAddr::new(ip, self.node.port()));
        // After the #, so the browser keeps the code to itself until the page sends it.
        let qr = QrCode::new(format!("{url}/#{code}")).map_err(|e| e.to_string())?;
        Ok(json!({ "url": url, "qr": qr.render::<svg::Color>().min_dimensions(168, 168).build() }))
    }

    pub fn hide(self: &Arc<Self>) {
        lock(&self.state).pairing = false;
        let _ = self.update();
    }

    /// Nobody can even connect unless a phone is paired or a code is shown.
    fn update(self: &Arc<Self>) -> Result<(), String> {
        let mut s = lock(&self.state);
        if !s.pairing && s.devices.is_empty() {
            if let Some(server) = s.server.take() {
                server.abort();
            }
        } else if s.server.is_none() {
            let port = self.node.port();
            let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
                .and_then(|l| l.set_nonblocking(true).map(|()| l))
                .map_err(|e| format!("Phones can't connect: port {port} is not free ({e})."))?;
            s.server = Some(tauri::async_runtime::spawn(self.clone().serve(listener)));
        }
        Ok(())
    }

    async fn serve(self: Arc<Self>, listener: TcpListener) {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
        // Goes with this task, so stopping it also ends the connections.
        let mut open = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept(), if open.len() < MAX_OPEN => match accepted {
                    Ok((stream, from)) => _ = open.spawn(self.clone().connection(stream, from.ip())),
                    // Out of file handles, say. It passes.
                    Err(_) => sleep(Duration::from_millis(100)).await,
                },
                Some(_) = open.join_next() => {}
            }
        }
    }

    async fn connection(self: Arc<Self>, stream: TcpStream, from: IpAddr) {
        let secure = async {
            let _ = stream.set_nodelay(true);
            let tls = web_tls(&self.dir, stream.local_addr()?.ip()).map_err(io::Error::other)?;
            TlsAcceptor::from(tls).accept(stream).await
        };
        let Ok(Ok(stream)) = timeout(Duration::from_secs(10), secure).await else { return };
        let service = service_fn(|req| {
            let web = self.clone();
            async move { Ok::<_, Infallible>(web.handle(req, from).await) }
        });
        let mut http = http1::Builder::new();
        http.timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(60));
        let _ = http.serve_connection(TokioIo::new(stream), service).await;
    }

    async fn handle<B>(self: Arc<Self>, req: Request<B>, from: IpAddr) -> Reply
    where
        B: Body<Data = Bytes> + Unpin,
        B::Error: Into<Box<dyn StdError + Send + Sync>>,
    {
        let mut reply = self.route(req, from).await.unwrap_or_else(|(status, why)| {
            let mut reply = full("text/plain; charset=utf-8", why);
            *reply.status_mut() = status;
            reply
        });
        for (name, value) in [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_SECURITY_POLICY, POLICY),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ] {
            reply.headers_mut().insert(name, header::HeaderValue::from_static(value));
        }
        reply
    }

    async fn route<B>(self: &Arc<Self>, req: Request<B>, from: IpAddr) -> Result<Reply, Fail>
    where
        B: Body<Data = Bytes> + Unpin,
        B::Error: Into<Box<dyn StdError + Send + Sync>>,
    {
        let (head, body) = req.into_parts();
        let query = |name: &str| {
            let url = Url::parse(&format!("https://mdesk{}", head.uri)).ok()?;
            url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned())
        };
        let (method, path) = (head.method.as_str(), head.uri.path());
        match (method, path) {
            ("GET", "/") => return Ok(full("text/html; charset=utf-8", INDEX)),
            ("GET", "/icon.svg") => return Ok(full("image/svg+xml", LOGO)),
            ("GET", "/icon.png") => return Ok(full("image/png", ICON)),
            ("GET", "/phone.js") => return Ok(full("text/javascript; charset=utf-8", SCRIPT)),
            ("GET", "/phone.css") => return Ok(full("text/css; charset=utf-8", STYLE)),
            // Only a script of our own page can send this header. Other sites can't make the phone do it.
            ("POST", _) if !head.headers.contains_key("x-mdesk") => return Err((StatusCode::FORBIDDEN, String::new())),
            ("POST", "/pair") => return self.pair(read_json(body, 1 << 10).await?).await,
            _ => {}
        }
        let device = self.device(&head.headers)?;
        let _here = self.here(&device.id, from);
        match (method, path) {
            ("GET", "/state") => {
                let mut changed = self.changed.subscribe();
                if query("rev") == Some(changed.borrow_and_update().to_string()) {
                    let _ = timeout(WAIT, changed.changed()).await;
                }
                // Again, because it may have been removed or renamed meanwhile.
                Ok(json_reply(&self.news(&self.device(&head.headers)?)))
            }
            ("POST", "/input") => {
                self.act(read_json(body, 64 << 10).await?);
                Ok(done())
            }
            ("POST", "/files") => {
                self.receive(&device.id, &query("name").unwrap_or_default(), body).await?;
                Ok(done())
            }
            ("GET", _) if path.starts_with("/files/") => self.hand_out(device.id, &path["/files/".len()..]).await,
            ("GET", "/text") => {
                let text = self.with_clipboard(&device.id, |c| Ok(c.text())).await?;
                Ok(full("text/plain; charset=utf-8", text.unwrap_or_default()))
            }
            ("POST", "/text") => {
                let text = String::from_utf8(read(body, MAX_TEXT).await?.into()).map_err(bad_request)?;
                self.with_clipboard(&device.id, |c| c.write(Clip::Text(text)).map_err(|e| e.to_string())).await?;
                Ok(done())
            }
            ("POST", "/forget") => {
                self.remove(&device.id).map_err(internal)?;
                Ok(done())
            }
            _ => Err((StatusCode::NOT_FOUND, "Not found".into())),
        }
    }

    async fn pair(self: &Arc<Self>, ask: Ask) -> Result<Reply, Fail> {
        self.node.use_code(&ask.code).map_err(|e| match e {
            Error::Locked => (StatusCode::TOO_MANY_REQUESTS, "3 wrong codes. Try again in a minute.".into()),
            Error::NotPairing => (StatusCode::FORBIDDEN, "That code has expired. Show a new one on the computer.".into()),
            _ => (StatusCode::FORBIDDEN, "That is not the code on the computer.".into()),
        })?;
        let token = hex(&rand::random::<[u8; 32]>());
        let id = format!("web-{}", hex(&rand::random::<[u8; 8]>()));
        {
            let mut s = lock(&self.state);
            let name: String = ask.name.chars().filter(|c| !c.is_control()).take(40).collect();
            let name = if name.trim().is_empty() { "Phone" } else { name.trim() };
            let name = (1..)
                .map(|n| if n == 1 { name.to_owned() } else { format!("{name} {n}") })
                .find(|n| s.devices.iter().all(|d| d.name != *n))
                .expect("some name is free");
            let mut devices = s.devices.clone();
            devices.push(Device { id: id.clone(), name, kind: ask.kind, token: hex(&Sha256::digest(&token)) });
            self.save(&mut s, devices).map_err(internal)?;
        }
        self.tell("paired", &id);
        let mut reply = done();
        // A year. `__Host-` ties it to this address, and no script can read it.
        let cookie = format!("{COOKIE}={token}; Path=/; Max-Age=31536000; Secure; HttpOnly; SameSite=Strict");
        reply.headers_mut().insert(header::SET_COOKIE, cookie.parse().map_err(internal)?);
        Ok(reply)
    }

    /// Whose cookie this is.
    fn device(&self, headers: &HeaderMap) -> Result<Device, Fail> {
        let cookies = headers.get_all(header::COOKIE).iter().filter_map(|c| c.to_str().ok()).flat_map(|c| c.split(';'));
        let token = cookies.filter_map(|c| c.trim().split_once('=')).find(|(name, _)| *name == COOKIE);
        let hash = token.map(|(_, token)| hex(&Sha256::digest(token)));
        let found = lock(&self.state).devices.iter().find(|d| Some(&d.token) == hash.as_ref()).cloned();
        found.ok_or((StatusCode::UNAUTHORIZED, "Not paired".into()))
    }

    /// Counts the phone as connected until this is dropped, and a moment longer.
    fn here(self: &Arc<Self>, id: &str, from: IpAddr) -> impl Drop + use<> {
        struct Here(Arc<Web>, String);
        impl Drop for Here {
            fn drop(&mut self) {
                if let Some(live) = lock(&self.0.state).live.get_mut(&self.1) {
                    live.requests -= 1;
                    live.seen = Some(Instant::now());
                }
            }
        }
        let mut s = lock(&self.state);
        let live = s.live.entry(id.to_owned()).or_default();
        live.requests += 1;
        live.addr = Some(from);
        Here(self.clone(), id.to_owned())
    }

    /// What the page shows.
    fn news(&self, device: &Device) -> Value {
        let s = lock(&self.state);
        json!({
            "rev": *self.changed.borrow(),
            "computer": self.name,
            "system": net::KIND,
            "name": device.name,
            "input": can_type(),
            "clipboard": self.clipboard_on(&device.id),
            "files": s.live.get(&device.id).map(|l| &l.offers),
        })
    }

    /// For the desk: the phones, in the shape of the other devices.
    pub fn json(&self) -> Vec<Value> {
        let s = lock(&self.state);
        let phone = |d: &Device| {
            let live = s.live.get(&d.id);
            let connected = live.is_some_and(|l| l.requests > 0 || l.seen.is_some_and(|t| t.elapsed() < GONE));
            let waiting = live.map_or(0, |l| l.offers.iter().filter(|o| !o.taken).count());
            json!({
                "name": d.name, "kind": d.kind, "fingerprint": d.id, "addr": live.and_then(|l| l.addr), "rtt": null,
                "clipboard": self.clipboard_on(&d.id), "input": null,
                "web": { "connected": connected, "waiting": waiting },
            })
        };
        s.devices.iter().map(phone).collect()
    }

    /// Does what fingers did on a phone, in the order they arrive.
    pub fn act(&self, acts: Vec<Act>) {
        let _ = self.acts.send(acts);
    }

    /// Puts files on the phone's page, where a tap saves each.
    pub fn offer(&self, id: &str, paths: Vec<PathBuf>) -> Result<(), String> {
        let offer = |path: PathBuf| {
            let meta = path.metadata().map_err(|e| e.to_string())?;
            let name = path.file_name().filter(|_| meta.is_file()).ok_or("only files can be sent, not folders")?;
            let name = name.to_string_lossy().into_owned();
            Ok(Offer { id: hex(&rand::random::<[u8; 16]>()), name, size: meta.len(), taken: false, path })
        };
        let offers = paths.into_iter().map(offer).collect::<Result<Vec<_>, String>>()?;
        lock(&self.state).live.entry(id.to_owned()).or_default().offers.extend(offers);
        self.touch();
        Ok(())
    }

    /// Takes back every file that was put on the phone's page.
    pub fn clear_offers(&self, id: &str) {
        if let Some(live) = lock(&self.state).live.get_mut(id) {
            live.offers.clear();
        }
        self.touch();
    }

    pub fn remove(self: &Arc<Self>, id: &str) -> Result<(), String> {
        {
            let mut s = lock(&self.state);
            let devices = s.devices.iter().filter(|d| d.id != id).cloned().collect();
            self.save(&mut s, devices)?;
            s.live.remove(id);
        }
        self.touch();
        self.tell("unpaired", id);
        let web = self.clone();
        tauri::async_runtime::spawn(async move {
            // The page still has to hear that it was removed.
            sleep(Duration::from_secs(1)).await;
            web.update()
        });
        Ok(())
    }

    /// Makes the page look again.
    pub fn touch(&self) {
        self.changed.send_modify(|rev| *rev += 1);
    }

    fn save(&self, s: &mut State, devices: Vec<Device>) -> Result<(), String> {
        saved::save(&self.dir.join("web-devices.json"), &devices).map_err(|e| e.to_string())?;
        s.devices = devices;
        Ok(())
    }

    fn tell(&self, event: &str, id: &str) {
        if let Some(app) = &self.app {
            let _ = app.emit("net", json!({ "type": event, "fingerprint": id }));
        }
    }

    fn clipboard_on(&self, id: &str) -> bool {
        self.app.as_ref().and_then(|app| app.try_state::<Clipboard>()).is_some_and(|c| c.shared_with(id))
    }

    /// Uses the clipboard, unless the user switched that off for this phone.
    async fn with_clipboard<T: Send + 'static>(
        &self,
        id: &str,
        work: impl FnOnce(&Clipboard) -> Result<T, String> + Send + 'static,
    ) -> Result<T, Fail> {
        let Some(app) = self.app.clone().filter(|_| self.clipboard_on(id)) else {
            return Err((StatusCode::FORBIDDEN, "Clipboard sharing is off on the computer.".into()));
        };
        // Away from the async threads, because another app may hold the clipboard for a while.
        let work = move || work(&app.state::<Clipboard>());
        tauri::async_runtime::spawn_blocking(work).await.map_err(internal)?.map_err(internal)
    }

    /// Saves a file from the phone in the download folder.
    async fn receive<B>(&self, id: &str, name: &str, mut body: B) -> Result<(), Fail>
    where
        B: Body<Data = Bytes> + Unpin,
    {
        let size = body.size_hint().exact().ok_or((StatusCode::LENGTH_REQUIRED, "How big is it?".to_owned()))?;
        let mut transfer = self.node.transfer(id, name, true, size);
        let cancelled = transfer.cancelled();
        let save = async {
            let (mut file, mut done) = (self.node.new_file().await?, 0);
            while let Some(frame) = body.frame().await {
                let Ok(data) = frame.map_err(|_| Error::PeerFailed)?.into_data() else { continue };
                file.write(&data).await?;
                done += data.len() as u64;
                transfer.progress(done);
            }
            if done == size { file.finish(name).await } else { Err(Error::PeerFailed) }
        };
        let saved = tokio::select! {
            _ = cancelled => Err(Error::Cancelled),
            saved = save => saved,
        };
        let failed = saved.as_ref().err().map(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Not saved: {e}")));
        transfer.end(saved);
        failed.map_or(Ok(()), Err)
    }

    /// Sends the phone a file it was offered.
    async fn hand_out(self: &Arc<Self>, device: String, id: &str) -> Result<Reply, Fail> {
        let offers = lock(&self.state).live.get(&device).map(|l| l.offers.clone()).unwrap_or_default();
        let gone = || (StatusCode::NOT_FOUND, "The computer took that file back, or moved it.".to_owned());
        let Offer { id, name, path, .. } = offers.into_iter().find(|o| o.id == id).ok_or_else(gone)?;
        let file = tokio::fs::File::open(&path).await.map_err(|_| gone())?;
        let size = file.metadata().await.map_err(|_| gone())?.len();

        let transfer = self.node.transfer(&device, &name, false, size);
        let web = self.clone();
        let finish = move |transfer: &mut mdesk_core::Transfer| {
            transfer.end(Ok(path.clone()));
            if let Some(live) = lock(&web.state).live.get_mut(&device) {
                live.offers.iter_mut().filter(|o| o.id == id).for_each(|o| o.taken = true);
            }
            web.touch();
        };
        // Dropped when the phone hangs up, which ends the transfer as failed.
        let start = (file, transfer, 0);
        let body = stream::try_unfold(start, move |(mut file, mut transfer, mut done)| {
            let finish = finish.clone();
            async move {
                if done == size {
                    finish(&mut transfer);
                    return Ok(None);
                }
                let mut chunk = vec![0; CHUNK.min(usize::try_from(size - done).unwrap_or(CHUNK))];
                let n = tokio::select! {
                    _ = transfer.cancelled() => return Err(io::Error::other("cancelled")),
                    n = file.read(&mut chunk) => n?,
                };
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                chunk.truncate(n);
                done += n as u64;
                transfer.progress(done);
                if done == size {
                    // Nobody asks for more once the promised size is out.
                    finish(&mut transfer);
                }
                Ok(Some((Frame::data(Bytes::from(chunk)), (file, transfer, done))))
            }
        });
        let mut reply = Response::new(BodyExt::boxed_unsync(StreamBody::new(body)));
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
        let name: String =
            name.bytes().map(|b| if plain(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
        for (header, value) in [
            (header::CONTENT_LENGTH, size.to_string()),
            (header::CONTENT_TYPE, "application/octet-stream".into()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{name}")),
        ] {
            reply.headers_mut().insert(header, value.parse().map_err(internal)?);
        }
        Ok(reply)
    }
}

#[derive(Deserialize)]
struct Ask {
    code: String,
    name: String,
    kind: Kind,
}

/// macOS drops what we type and click until the user allows it. The others don't ask, or ask then.
pub fn can_type() -> bool {
    input::permissions().iter().all(|p| p.granted || p.name != "Accessibility")
}

async fn read<B>(body: B, max: usize) -> Result<Bytes, Fail>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn StdError + Send + Sync>>,
{
    let body = timeout(WAIT, Limited::new(body, max).collect()).await.map_err(bad_request)?;
    Ok(body.map_err(|_| (StatusCode::PAYLOAD_TOO_LARGE, "That is too long.".to_owned()))?.to_bytes())
}

async fn read_json<B, T: DeserializeOwned>(body: B, max: usize) -> Result<T, Fail>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn StdError + Send + Sync>>,
{
    serde_json::from_slice(&read(body, max).await?).map_err(bad_request)
}

fn bad_request(e: impl ToString) -> Fail {
    (StatusCode::BAD_REQUEST, e.to_string())
}

fn internal(e: impl ToString) -> Fail {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

fn full(kind: &'static str, body: impl Into<Bytes>) -> Reply {
    let mut reply = Response::new(Full::new(body.into()).map_err(|e| match e {}).boxed_unsync());
    reply.headers_mut().insert(header::CONTENT_TYPE, header::HeaderValue::from_static(kind));
    reply
}

fn json_reply(value: &Value) -> Reply {
    full("application/json", value.to_string())
}

fn done() -> Reply {
    let mut reply = full("text/plain", "");
    *reply.status_mut() = StatusCode::NO_CONTENT;
    reply
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Does here what the fingers do. Has its own injector, so that keys held on another computer don't
/// mix with a phone's.
fn play(acts: &mpsc::Receiver<Vec<Act>>, desktop: impl Fn() -> Option<Screen>) {
    // Made on first use, because Linux may ask the user then.
    let mut injector: Option<Injector> = None;
    let mut pointer = Pointer::default();
    let mut held = Held::default();
    loop {
        let wait = if held.0.is_empty() { Duration::MAX } else { SILENT };
        let batch = match acts.recv_timeout(wait) {
            Ok(batch) => batch,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                let injector = injector.get_or_insert_default();
                held.release_all().into_iter().for_each(|ev| injector.inject(ev));
                continue;
            }
        };
        if batch.is_empty() {
            continue; // Only says that the finger is still down.
        }
        let injector = injector.get_or_insert_default();
        for act in batch {
            if let Act::Text(text) = act {
                injector.text(&text);
                continue;
            }
            if let Act::At(x, y) = act {
                pointer.aim = Some((x, y, Instant::now())); // a trackpad's next move starts there
            }
            for ev in events(act, |dx, dy| pointer.go(dx, dy, || injector.position(), &desktop)) {
                held.update(ev);
                injector.inject(ev);
            }
        }
    }
}

/// `go` turns a motion into the position it leads to.
fn events(act: Act, go: impl FnOnce(f64, f64) -> InputEvent) -> Vec<InputEvent> {
    match act {
        Act::Move(dx, dy) => vec![go(dx, dy)],
        Act::Scroll(dx, dy) => vec![InputEvent::Scroll { dx, dy }],
        Act::Down(button) => vec![InputEvent::Button { button, down: true }],
        Act::Up(button) => vec![InputEvent::Button { button, down: false }],
        Act::Keys(codes) => {
            let press = codes.iter().map(|&code| InputEvent::Key { code, down: true });
            let release = codes.iter().rev().map(|&code| InputEvent::Key { code, down: false });
            press.chain(release).collect()
        }
        Act::Combo(mut codes, c) => match us_key(c) {
            Some((code, shift)) => {
                codes.extend(shift.then_some(KEY_SHIFT));
                codes.push(code);
                events(Act::Keys(codes), go)
            }
            None => Vec::new(),
        },
        Act::At(x, y) => vec![InputEvent::MouseMove { x, y, dx: 0.0, dy: 0.0 }],
        Act::Text(_) => Vec::new(),
    }
}

/// Where the phone's moves lead.
#[derive(Default)]
struct Pointer {
    /// The last position we asked for, since the OS takes a moment to get there.
    aim: Option<(f64, f64, Instant)>,
    screen: Option<Screen>,
}

impl Pointer {
    // shortcut: this moves the pointer on this computer only. At an edge it stops instead of going on
    // to the next computer; feed it to the desk when someone wants that.
    fn go(
        &mut self,
        dx: f64,
        dy: f64,
        position: impl FnOnce() -> Option<(f64, f64)>,
        desktop: impl Fn() -> Option<Screen>,
    ) -> InputEvent {
        let recent = self.aim.filter(|(_, _, at)| at.elapsed() < Duration::from_millis(300));
        let from = match recent {
            Some((x, y, _)) => Some((x, y)),
            None => {
                self.screen = desktop();
                position()
            }
        };
        let Some((mut x, mut y)) = from else {
            return InputEvent::MouseMove { x: f64::NAN, y: f64::NAN, dx, dy };
        };
        (x, y) = (x + dx, y + dy);
        if let Some(s) = self.screen {
            (x, y) = (x.clamp(s.x, s.x + s.width - 1.0), y.clamp(s.y, s.y + s.height - 1.0));
        }
        self.aim = Some((x, y, Instant::now()));
        InputEvent::MouseMove { x, y, dx, dy }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, process::Command};

    use mdesk_core::Button;

    use super::*;

    /// A server without an app, its download folder, and what the phones did.
    async fn web() -> (Arc<Web>, PathBuf, mpsc::Receiver<Vec<Act>>) {
        let dir = std::env::temp_dir().join(format!("mdesk-web-{}", hex(&rand::random::<[u8; 8]>())));
        let (node, _) = Node::start(&dir, "Desk", 0).await.unwrap();
        node.set_download_dir(dir.join("in"));
        let (acts, queue) = mpsc::channel();
        let web = Web::open(None, node, "Desk", dir.clone(), acts).unwrap();
        (web, dir, queue)
    }

    /// The status, the body, and a cookie when one was set.
    async fn ask(web: &Arc<Web>, method: &str, uri: &str, cookie: &str, body: &str) -> (u16, Bytes, String) {
        let req = Request::builder().method(method).uri(uri).header("x-mdesk", "1").header("cookie", cookie);
        let reply = web.clone().handle(req.body(body.to_owned()).unwrap(), Ipv4Addr::LOCALHOST.into()).await;
        let (status, cookie) = (reply.status().as_u16(), reply.headers().get("set-cookie").cloned());
        let cookie = cookie.map(|c| c.to_str().unwrap().split(';').next().unwrap().to_owned());
        (status, reply.into_body().collect().await.unwrap().to_bytes(), cookie.unwrap_or_default())
    }

    async fn pair(web: &Arc<Web>) -> String {
        let code = web.node.open_pairing();
        let (status, _, cookie) =
            ask(web, "POST", "/pair", "", &json!({ "code": code, "name": "iPhone", "kind": "iphone" }).to_string()).await;
        assert_eq!(status, 204);
        cookie
    }

    #[tokio::test]
    async fn only_a_phone_that_knew_the_code_gets_in() {
        let (web, dir, acts) = web().await;
        for (method, uri) in [("GET", "/state"), ("POST", "/input"), ("POST", "/files"), ("GET", "/text"), ("POST", "/text")] {
            for cookie in ["", "__Host-mdesk=", "__Host-mdesk=00"] {
                assert_eq!(ask(&web, method, uri, cookie, "[]").await.0, 401, "{method} {uri} {cookie}");
            }
        }
        let cookie = pair(&web).await;
        assert_eq!(ask(&web, "POST", "/input", &cookie, r#"[{"move":[1,2]},{"down":"Left"}]"#).await.0, 204);
        assert!(matches!(acts.try_recv().unwrap()[..], [Act::Move(1.0, 2.0), Act::Down(Button::Left)]));
        assert_eq!(ask(&web, "POST", "/text", &cookie, "hi").await.0, 403, "no clipboard here");

        // Another site can make the phone send a form, but not this header.
        let forged = Request::post("/input").header("cookie", &cookie).body("[]".to_owned()).unwrap();
        assert_eq!(web.clone().handle(forged, Ipv4Addr::LOCALHOST.into()).await.status(), 403);

        let saved = fs::read_to_string(dir.join("web-devices.json")).unwrap();
        assert!(!saved.contains(cookie.split_once('=').unwrap().1), "a copy of the file must not let anyone in");
        let id = web.json()[0]["fingerprint"].as_str().unwrap().to_owned();
        assert_eq!((&web.json()[0]["web"]["connected"], &web.json()[0]["name"]), (&json!(true), &json!("iPhone")));
        web.remove(&id).unwrap();
        assert_eq!(ask(&web, "GET", "/state", &cookie, "").await.0, 401, "removed on the computer");
    }

    #[tokio::test]
    async fn three_wrong_codes_lock_it() {
        let (web, ..) = web().await;
        let code = web.node.open_pairing();
        let body = |code: &str| json!({ "code": code, "name": "x", "kind": "ipad" }).to_string();
        for status in [403, 403, 403, 429] {
            assert_eq!(ask(&web, "POST", "/pair", "", &body("1")).await.0, status);
        }
        assert_eq!(ask(&web, "POST", "/pair", "", &body(&code)).await.0, 429, "now even the right one");
    }

    #[tokio::test]
    async fn files_go_both_ways() {
        let (web, dir, _) = web().await;
        let (cookie, other) = (pair(&web).await, pair(&web).await);
        assert_eq!(ask(&web, "POST", "/files?name=..%2F..%2Fphoto%20%C3%A9.jpg", &cookie, "pixels").await.0, 204);
        assert_eq!(fs::read_to_string(dir.join("in/.._.._photo é.jpg")).unwrap(), "pixels");

        fs::write(dir.join("out é.txt"), "hello").unwrap();
        let id = web.json()[0]["fingerprint"].as_str().unwrap().to_owned();
        assert!(web.offer(&id, vec![dir.clone()]).is_err(), "a folder");
        web.offer(&id, vec![dir.join("out é.txt")]).unwrap();
        let news: Value = serde_json::from_slice(&ask(&web, "GET", "/state?rev=0", &cookie, "").await.1).unwrap();
        assert_eq!((&news["files"][0]["name"], &news["files"][0]["taken"]), (&json!("out é.txt"), &json!(false)));
        let uri = format!("/files/{}", news["files"][0]["id"].as_str().unwrap());
        assert_eq!(ask(&web, "GET", &uri, &other, "").await.0, 404, "it was offered to the first phone only");
        assert_eq!(ask(&web, "GET", &uri, &cookie, "").await.1, "hello");
        assert_eq!(web.json()[0]["web"]["waiting"], 0);

        // The page waits for news with the number it was given, and hears a change at once.
        let rev = serde_json::from_slice::<Value>(&ask(&web, "GET", "/state", &cookie, "").await.1).unwrap()["rev"].clone();
        let uri = format!("/state?rev={rev}");
        let (later, _) = tokio::join!(ask(&web, "GET", &uri, &cookie, ""), async {
            sleep(Duration::from_millis(50)).await;
            web.clear_offers(&id);
        });
        assert_eq!(serde_json::from_slice::<Value>(&later.1).unwrap()["files"], json!([]));
    }

    /// The way a browser does it: a real connection, encrypted, with a file of many chunks.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_big_file_downloads_over_the_network() {
        let (web, dir, _) = web().await;
        let cookie = pair(&web).await;
        web.update().unwrap();
        let file = dir.join("IMG 2041 (copy).jpg");
        let bytes: Vec<u8> = (0..5_000_000_u32).map(|i| (i % 251) as u8).collect();
        fs::write(&file, &bytes).unwrap();
        let id = web.json()[0]["fingerprint"].as_str().unwrap().to_owned();
        web.offer(&id, vec![file]).unwrap();
        let offer = lock(&web.state).live[&id].offers[0].id.clone();

        let (url, saved) = (format!("https://127.0.0.1:{}/files/{offer}", web.node.port()), dir.join("saved"));
        let out = saved.clone();
        let curl = move || {
            let mut curl = Command::new("curl");
            curl.args(["-sSk", "--max-time", "30", "-D", "-", "-H", &format!("Cookie: {cookie}"), "-o"]);
            curl.arg(out).arg(url).output().unwrap()
        };
        let answer = tokio::task::spawn_blocking(curl).await.unwrap();
        let head = String::from_utf8_lossy(&answer.stdout).to_lowercase();
        assert!(head.starts_with("http/1.1 200"), "{head}{}", String::from_utf8_lossy(&answer.stderr));
        assert!(head.contains("content-length: 5000000"), "{head}");
        assert!(fs::read(saved).unwrap() == bytes, "the file arrived damaged");
        assert_eq!(web.json()[0]["web"]["waiting"], 0);
    }

    #[test]
    fn fingers_become_input() {
        let keys = |act| events(act, |_, _| unreachable!());
        let key = |code, down| InputEvent::Key { code, down };
        let copy = [key(29, true), key(46, true), key(46, false), key(29, false)];
        assert_eq!(keys(Act::Combo(vec![29], 'c')), copy, "Ctrl goes down first and up last");
        assert_eq!(keys(Act::Combo(vec![29], 'é')), []);

        let (mut p, screen) = (Pointer::default(), Screen { x: -100.0, y: 0.0, width: 200.0, height: 100.0 });
        let mut go = |dx, dy| match p.go(dx, dy, || Some((10.0, 10.0)), || Some(screen)) {
            InputEvent::MouseMove { x, y, .. } => (x, y),
            _ => unreachable!(),
        };
        assert_eq!(go(5.0, -50.0), (15.0, 0.0));
        assert_eq!(go(1.0, 3.0), (16.0, 3.0), "from where the last move led, not where the OS still is");
        assert_eq!(go(-900.0, 900.0), (-100.0, 99.0));
    }

    /// To try the page without the app: `cargo test -p mdesk --lib serves_the_page -- --ignored --nocapture`.
    /// It moves nothing on this computer, and prints what the fingers do.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "runs for 10 minutes"]
    async fn serves_the_page() {
        let (web, dir, acts) = web().await;
        let code = web.node.open_pairing();
        let page = web.show(&code).unwrap();
        fs::write(dir.join("qr.svg"), page["qr"].as_str().unwrap()).unwrap();
        println!("{}/#{code}\nQR code: {}", page["url"].as_str().unwrap(), dir.join("qr.svg").display());
        thread::spawn(move || acts.iter().for_each(|acts| println!("{acts:?}")));
        fs::write(dir.join("Plan for the holidays.pdf"), vec![7; 3_000_000]).unwrap();
        let end = Instant::now() + Duration::from_secs(600);
        while Instant::now() < end {
            sleep(Duration::from_millis(200)).await;
            for phone in web.json().iter().filter(|p| p["web"]["waiting"] == 0) {
                let id = phone["fingerprint"].as_str().unwrap();
                if lock(&web.state).live.get(id).is_some_and(|l| l.offers.is_empty()) {
                    web.offer(id, vec![dir.join("Plan for the holidays.pdf")]).unwrap();
                }
            }
        }
    }
}
