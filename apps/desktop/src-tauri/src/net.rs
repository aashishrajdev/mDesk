//! Runs the mDesk core node for the app and exposes it to the frontend.

use std::net::{IpAddr, SocketAddr, UdpSocket};

use mdesk_core::{DEFAULT_PORT, Error, Event, Node, PROTOCOL_VERSION};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};

pub struct Net {
    /// Or why it could not start, say another mDesk already holds the port.
    node: Result<Node, String>,
    name: String,
}

impl Net {
    fn node(&self) -> Result<&Node, String> {
        self.node.as_ref().map_err(|e| format!("Networking is off: {e}"))
    }
}

/// Starts the node and forwards each of its events to the frontend as a `net` event.
pub fn start(app: &AppHandle) {
    let name = computer_name();
    let started = tauri::async_runtime::block_on(async {
        let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
        Node::start(&dir, &name, DEFAULT_PORT).await.map_err(|e| e.to_string())
    });
    let node = match started {
        Ok((node, mut events)) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                while let Some(e) = events.recv().await {
                    let _ = app.emit("net", event_json(e));
                }
            });
            Ok(node)
        }
        Err(e) => {
            eprintln!("mDesk networking is off: {e}");
            Err(e)
        }
    };
    app.manage(Net { node, name });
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

/// This device: what the other device needs to pair with it by hand.
#[tauri::command]
pub fn device_info(net: State<Net>) -> Result<Value, String> {
    let node = net.node()?;
    // Connecting a UDP socket sends nothing: it only asks the OS which local address faces the LAN.
    let ip = UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("192.0.2.1:9")?;
            s.local_addr()
        })
        .ok();
    let kind = if cfg!(target_os = "macos") { "mac" } else if cfg!(windows) { "windows" } else { "linux" };
    Ok(json!({
        "name": net.name,
        "kind": kind,
        "fingerprint": node.fingerprint(),
        "version": PROTOCOL_VERSION,
        "addr": ip.map(|a| SocketAddr::new(a.ip(), node.port())),
    }))
}

/// Paired peers with their round-trip time in ms (null when not connected), and nearby devices.
#[tauri::command]
pub fn devices(net: State<Net>) -> Result<Value, String> {
    let node = net.node()?;
    let peers: Vec<Value> = node
        .peers()
        .into_iter()
        .map(|p| {
            let rtt = node.rtt(&p.fingerprint).map(|d| d.as_secs_f64() * 1000.0);
            json!({ "name": p.name, "kind": p.kind, "fingerprint": p.fingerprint, "addr": p.addr, "rtt": rtt })
        })
        .collect();
    let mut nearby = node.nearby();
    // A stable order, so tiles don't jump around between polls.
    nearby.sort_by(|a, b| (&a.name, &a.fingerprint).cmp(&(&b.name, &b.fingerprint)));
    let nearby: Vec<Value> = nearby
        .into_iter()
        .map(|d| json!({ "name": d.name, "kind": d.kind, "fingerprint": d.fingerprint, "addr": d.addr, "version": d.version }))
        .collect();
    Ok(json!({ "peers": peers, "nearby": nearby }))
}

/// Shows a new 6-digit code for the other device to type.
#[tauri::command]
pub fn open_pairing(net: State<Net>) -> Result<String, String> {
    net.node().map(Node::open_pairing)
}

#[tauri::command]
pub fn close_pairing(net: State<Net>) -> Result<(), String> {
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
pub async fn unpair(net: State<'_, Net>, fingerprint: String) -> Result<(), String> {
    let node = net.node()?.clone();
    node.unpair(&fingerprint).await.map_err(|e| e.to_string())
}
