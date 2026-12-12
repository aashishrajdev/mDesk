//! Runs the mDesk core node for the app and exposes it to the frontend.

use std::{
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::Arc,
};

use mdesk_core::{Clip, DEFAULT_PORT, Error, Event, Message, Node, PROTOCOL_VERSION};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{
    clipboard::Clipboard,
    extra::{self, Extras},
    phones::{self, Phones},
    sharing::{self, Sharing},
    transfers::Transfers,
    web::{self, Web, can_type},
};

pub const KIND: &str = if cfg!(target_os = "macos") { "mac" } else if cfg!(windows) { "windows" } else { "linux" };

pub struct Net {
    /// Or why it could not start, say another mDesk already holds the port.
    node: Result<Node, String>,
}

impl Net {
    pub fn node(&self) -> Result<&Node, String> {
        self.node.as_ref().map_err(|e| format!("Networking is off: {e}"))
    }
}

/// Starts the node and forwards each of its events to the frontend as a `net` event.
pub fn start(app: &AppHandle) {
    let started = tauri::async_runtime::block_on(async {
        let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
        Node::start(&dir, &computer_name(), DEFAULT_PORT).await.map_err(|e| e.to_string())
    });
    let node = match started {
        Ok((node, mut events)) => {
            // Linux may have no Downloads folder set up.
            match app.path().download_dir().or_else(|_| app.path().home_dir().map(|h| h.join("Downloads"))) {
                Ok(dir) => node.set_download_dir(dir.join("mDesk")),
                Err(e) => eprintln!("files can't be received: {e}"),
            }
            sharing::start(app, &node);
            web::start(app, &node);
            extra::start(app, &node);
            let (app, link) = (app.clone(), node.clone());
            tauri::async_runtime::spawn(async move {
                while let Some(e) = events.recv().await {
                    if extra::on_event(&app, &link, &e) || phones::on_event(&app, &link, &e) {
                        continue;
                    }
                    sharing::on_event(&app, &e).await;
                    match e {
                        Event::Message { from, message: Message::Clipboard(clip) } => {
                            let app = app.clone();
                            // Awaited, so two quick copies land in order.
                            let _ = tauri::async_runtime::spawn_blocking(move || {
                                let Some(clipboard) = app.try_state::<Clipboard>() else { return };
                                if clipboard.shared_with(&from)
                                    && let Err(e) = clipboard.write(clip)
                                {
                                    eprintln!("clipboard not received: {e}");
                                }
                            })
                            .await;
                        }
                        Event::Message { from, message: Message::WantClipboard } => {
                            let (app, link) = (app.clone(), link.clone());
                            tauri::async_runtime::spawn(async move {
                                let clip = tauri::async_runtime::spawn_blocking({
                                    let from = from.clone();
                                    move || app.try_state::<Clipboard>().filter(|c| c.shared_with(&from))?.text()
                                });
                                if let Ok(Some(text)) = clip.await
                                    && let Err(e) = link.send(&from, &Message::Clipboard(Clip::Text(text))).await
                                {
                                    eprintln!("clipboard not sent: {e}");
                                }
                            });
                        }
                        // Not passed on one by one: there can be thousands. The UI polls while any run.
                        Event::TransferProgress { id, peer, incoming, done, total, .. } => {
                            if app.state::<Transfers>().progress(id, &peer, incoming, done, total) {
                                let _ = app.emit("net", json!({ "type": "transfer", "fingerprint": peer }));
                            }
                        }
                        Event::TransferEnded { id, result } => app.state::<Transfers>().end(id, result.err()),
                        e => {
                            let _ = app.emit("net", event_json(e));
                        }
                    }
                }
            });
            Ok(node)
        }
        Err(e) => {
            eprintln!("mDesk networking is off: {e}");
            Err(e)
        }
    };
    app.manage(Net { node });
}

/// Says goodbye on the LAN, so peers drop this device at once, then exits.
pub fn quit(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Ok(node) = app.state::<Net>().node.clone() {
            node.shutdown().await;
        }
        app.exit(0);
    });
}

#[allow(unreachable_patterns)] // the core may gain events; they still reach the UI as "other"
fn event_json(e: Event) -> Value {
    match e {
        Event::Nearby(d) => json!({ "type": "nearby", "fingerprint": d.fingerprint }),
        Event::NearbyGone(fp) => json!({ "type": "nearbyGone", "fingerprint": fp }),
        Event::Paired(p) => json!({ "type": "paired", "fingerprint": p.fingerprint }),
        Event::Unpaired(fp) => json!({ "type": "unpaired", "fingerprint": fp }),
        Event::Connected(fp) => json!({ "type": "connected", "fingerprint": fp }),
        Event::Disconnected(fp) => json!({ "type": "disconnected", "fingerprint": fp }),
        Event::VersionMismatch { fingerprint, theirs, .. } => {
            json!({ "type": "versionMismatch", "fingerprint": fingerprint, "theirs": theirs })
        }
        _ => json!({ "type": "other" }),
    }
}

/// The user-visible computer name where it is cheap to get, else the host name.
fn computer_name() -> String {
    #[cfg(target_os = "macos")]
    let name = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok();
    #[cfg(not(any(target_os = "macos", windows)))]
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").ok();
    name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Computer".into())
}

/// Connecting a UDP socket sends nothing: it only asks the OS which local address faces the LAN.
pub fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// This device: what the other device needs to pair with it by hand.
#[tauri::command]
pub fn device_info(net: State<Net>) -> Result<Value, String> {
    let node = net.node()?;
    Ok(json!({
        "name": node.name(),
        "kind": KIND,
        "fingerprint": node.fingerprint(),
        "version": PROTOCOL_VERSION,
        "addr": lan_ip().map(|ip| SocketAddr::new(ip, node.port())),
    }))
}

/// What other devices call this one. Returns the name as it was kept.
#[tauri::command]
pub fn rename_device(net: State<Net>, name: String) -> Result<String, String> {
    let node = net.node()?;
    node.rename(&name).map_err(|e| e.to_string())?;
    Ok(node.name())
}

/// Paired peers with their round-trip time in ms (null when not connected), nearby devices, file
/// transfers, why the mouse and keyboard can't be shared, and whether phones can move the pointer.
#[tauri::command]
pub fn devices(app: AppHandle, net: State<Net>, transfers: State<Transfers>) -> Result<Value, String> {
    let node = net.node()?;
    let clipboard = app.try_state::<Clipboard>();
    let sharing = app.try_state::<Sharing>();
    let mut peers: Vec<Value> = node
        .peers()
        .into_iter()
        .map(|p| {
            let rtt = node.rtt(&p.fingerprint).map(|d| d.as_secs_f64() * 1000.0);
            let shared = clipboard.as_ref().is_some_and(|c| c.shared_with(&p.fingerprint));
            json!({
                "name": p.name, "kind": p.kind, "fingerprint": p.fingerprint, "addr": p.addr, "rtt": rtt,
                "notices": app.state::<Phones>().waiting(&p.fingerprint),
                "clipboard": shared,
                "extra": app.state::<Extras>().has(&p.fingerprint),
                // iOS lets no app move a pointer.
                "input": sharing.as_ref().filter(|_| !p.kind.is_ios()).map(|s| s.json(&p.fingerprint)),
            })
        })
        .collect();
    peers.extend(app.try_state::<Arc<Web>>().iter().flat_map(|web| web.json()));
    let mut nearby = node.nearby();
    // A stable order, so tiles don't jump around between polls.
    nearby.sort_by(|a, b| (&a.name, &a.fingerprint).cmp(&(&b.name, &b.fingerprint)));
    let nearby: Vec<Value> = nearby
        .into_iter()
        .map(|d| json!({ "name": d.name, "kind": d.kind, "fingerprint": d.fingerprint, "addr": d.addr, "version": d.version }))
        .collect();
    let input_error = sharing.and_then(|s| s.error());
    Ok(json!({ "peers": peers, "nearby": nearby, "transfers": transfers.json(), "inputError": input_error, "canType": can_type() }))
}

/// Shows a new 6-digit code for the other device to type. `web` is the page for phones, or why it
/// can't be opened.
#[tauri::command]
pub fn open_pairing(app: AppHandle, net: State<Net>) -> Result<Value, String> {
    let code = net.node()?.open_pairing();
    let web = app.try_state::<Arc<Web>>().ok_or("Phones can't join right now.".to_owned());
    let web = web.and_then(|web| web.show(&code)).unwrap_or_else(|e| json!({ "error": e }));
    Ok(json!({ "code": code, "web": web }))
}

#[tauri::command]
pub fn close_pairing(app: AppHandle, net: State<Net>) -> Result<(), String> {
    if let Some(web) = app.try_state::<Arc<Web>>() {
        web.hide();
    }
    net.node().map(Node::close_pairing)
}

/// Pairs with the device at `addr` ("192.168.1.20" or "192.168.1.20:47123") that shows `code`.
#[tauri::command]
pub async fn pair(net: State<'_, Net>, addr: String, code: String) -> Result<(), String> {
    let addr = addr.trim();
    let addr: SocketAddr = addr
        .parse()
        .or_else(|_| addr.parse::<IpAddr>().map(|ip| SocketAddr::new(ip, DEFAULT_PORT)))
        .map_err(|_| format!("\"{addr}\" is not an address like 192.168.1.20 or 192.168.1.20:{DEFAULT_PORT}"))?;
    let node = net.node()?.clone();
    match node.pair(addr, &code).await {
        Ok(_) => Ok(()),
        Err(Error::Timeout(_)) => Err(format!("No answer from {addr}. Is mDesk open there?")),
        Err(e) => Err(e.to_string()),
    }
}

/// Forgets the peer here and, if it is connected, on its side too.
#[tauri::command]
pub async fn unpair(app: AppHandle, net: State<'_, Net>, fingerprint: String) -> Result<(), String> {
    if let Some(web) = web::serving(&app, &fingerprint) {
        return web.remove(&fingerprint);
    }
    let node = net.node()?.clone();
    node.unpair(&fingerprint).await.map_err(|e| e.to_string())
}
