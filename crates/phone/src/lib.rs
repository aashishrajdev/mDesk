//! The mDesk core inside the phone apps. They call it with a command and JSON, and hear events as
//! JSON. `android.rs` and `ios.rs` are the two ways in.

#[cfg(not(target_os = "ios"))]
mod android;
#[cfg(not(target_os = "android"))]
mod ios;

use std::{
    collections::HashMap,
    error::Error,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc::Receiver},
};

use mdesk_core::{
    Act, Clip, DEFAULT_PORT, Event, Input, InputEvent, Message, Node, Notice, PROTOCOL_VERSION, Picture, Screen, ScreenSender, SoundSender, SOONEST,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    runtime::Runtime,
    time::{Interval, MissedTickBehavior},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Core {
    node: Node,
    runtime: Runtime,
    /// When fingers may send again.
    ticks: Arc<tokio::sync::Mutex<Interval>>,
}

static CORE: Mutex<Option<Core>> = Mutex::new(None);
/// This device's screen, while a computer shows it.
static SCREEN: Mutex<Option<ScreenSender>> = Mutex::new(None);
/// What it plays, while that is heard on the computer.
static SOUND: Mutex<Option<SoundSender>> = Mutex::new(None);

fn core() -> MutexGuard<'static, Option<Core>> {
    CORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Does nothing when it already runs. `tell` hears events, on a few threads. `show` gets the pictures of a
/// computer's extra screen, and None when they end. `hear` gets what the computer plays.
fn start(
    dir: &Path,
    name: String,
    downloads: PathBuf,
    tell: Arc<dyn Fn(&Value) + Send + Sync>,
    show: impl Fn(Option<&Picture>) + Send + 'static,
    hear: impl Fn(&[u8]) + Send + 'static,
) -> Result<()> {
    let mut core = core();
    if core.is_some() {
        return Ok(());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let started = match runtime.block_on(Node::start(dir, &name, DEFAULT_PORT)) {
        // Another mDesk has it: in a simulator, the one on the Mac. Others find this port on mDNS.
        Err(mdesk_core::Error::Io(e)) if e.kind() == io::ErrorKind::AddrInUse => runtime.block_on(Node::start(dir, &name, 0)),
        started => started,
    };
    let (node, mut events) = started?;
    node.set_download_dir(downloads);
    let (inputs, tell_input) = (node.inputs(), tell.clone());
    std::thread::spawn(move || {
        each_input(&inputs, |Input { from, event }| {
            tell_input(&json!({ "type": "input", "fingerprint": &*from, "input": event }));
        });
    });
    runtime.spawn(async move {
        while let Some(event) = events.recv().await {
            match &event {
                Event::Picture { picture, .. } => show(picture.as_ref()),
                Event::Sound { sound, .. } => hear(sound),
                _ => _ = event_json(event).map(|json| tell(&json)),
            }
        }
    });
    let mut ticks = {
        let _in = runtime.enter();
        tokio::time::interval(SOONEST)
    };
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    *core = Some(Core { node, runtime, ticks: Arc::new(ticks.into()) });
    Ok(())
}

/// Says goodbye on the network, so that computers drop this device at once.
fn stop() {
    if let Some(Core { node, runtime, .. }) = core().take() {
        runtime.block_on(node.shutdown());
        runtime.shutdown_background();
    }
}

/// Waits for the answer.
fn call(command: &str, args: &str) -> Result<Value> {
    // Not locked while it runs: pairing takes seconds.
    let (node, ticks, handle) = {
        let core = core();
        let core = core.as_ref().ok_or("mDesk is not running")?;
        (core.node.clone(), core.ticks.clone(), core.runtime.handle().clone())
    };
    handle.block_on(async {
        let answer = run(&node, command, serde_json::from_str(args)?).await;
        if command == "acts" {
            // The apps send one at a time, and put together what fingers do until this returns.
            ticks.lock().await.tick().await;
        }
        answer
    })
}

/// Passes on what a computer's mouse and keyboard do here, until the node is gone. A mouse can move a
/// thousand times a second, so of the moves that are waiting only the last counts.
fn each_input(inputs: &Receiver<Input>, mut pass: impl FnMut(Input)) {
    let is_move = |i: &Input| matches!(i.event, Some(InputEvent::MouseMove { .. }));
    while let Ok(mut input) = inputs.recv() {
        while let Ok(next) = inputs.try_recv() {
            if !(is_move(&input) && is_move(&next)) {
                pass(input);
            }
            input = next;
        }
        pass(input);
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Args {
    fingerprint: String,
    addr: String,
    code: String,
    text: String,
    paths: Vec<PathBuf>,
    id: u64,
    key: String,
    acts: Vec<Act>,
    notice: Option<Notice>,
    width: f64,
    height: f64,
    rate: u8,
    sound: bool,
    txt: HashMap<String, String>,
    addrs: Vec<Ipv4Addr>,
    port: u16,
}

async fn run(node: &Node, command: &str, args: Args) -> Result<Value> {
    match command {
        "devices" => {
            let peer = |p: mdesk_core::Peer| {
                let rtt = node.rtt(&p.fingerprint).map(|d| d.as_secs_f64() * 1000.0);
                json!({ "name": p.name, "kind": p.kind, "fingerprint": p.fingerprint, "addr": p.addr, "rtt": rtt })
            };
            let peers: Vec<Value> = node.peers().into_iter().map(peer).collect();
            let mut nearby = node.nearby();
            nearby.retain(|d| peers.iter().all(|p| p["fingerprint"] != *d.fingerprint));
            // A stable order, so tiles don't jump around.
            nearby.sort_by(|a, b| (&a.name, &a.fingerprint).cmp(&(&b.name, &b.fingerprint)));
            let nearby: Vec<Value> = nearby
                .into_iter()
                .map(|d| {
                    json!({
                        "name": d.name, "kind": d.kind, "fingerprint": d.fingerprint, "addr": d.addr,
                        "outdated": d.version != PROTOCOL_VERSION,
                    })
                })
                .collect();
            Ok(json!({ "name": node.name(), "peers": peers, "nearby": nearby }))
        }
        "pair" => {
            let addr = address(&args.addr)?;
            match node.pair(addr, &args.code).await {
                Ok(peer) => Ok(json!({ "fingerprint": peer.fingerprint })),
                Err(mdesk_core::Error::Timeout(_)) => Err(format!("No answer from {addr}. Is mDesk open there?").into()),
                // A computer with mDesk 0.2 doesn't know what an iPhone is, and hangs up.
                Err(mdesk_core::Error::Connection(_) | mdesk_core::Error::Read(_)) => {
                    Err("The computer ended the pairing. Install the newest mDesk on both.".into())
                }
                Err(e) => Err(e.into()),
            }
        }
        "rename" => Ok(json!(node.rename(&args.text)?)),
        "unpair" => Ok(json!(node.unpair(&args.fingerprint).await?)),
        "sendText" => {
            Ok(json!(node.send(&args.fingerprint, &Message::Clipboard(Clip::Text(args.text))).await?))
        }
        "sendFiles" => Ok(json!({ "ids": node.send_files(&args.fingerprint, args.paths)? })),
        "acts" => Ok(json!(node.send(&args.fingerprint, &Message::Acts(args.acts)).await?)),
        "notice" => {
            let notice = args.notice.ok_or("no notification")?;
            Ok(json!(node.send(&args.fingerprint, &Message::Notice(notice)).await?))
        }
        "noticeGone" => Ok(json!(node.send(&args.fingerprint, &Message::NoticeGone(args.key)).await?)),
        "screen" => {
            let screen = Screen { x: 0.0, y: 0.0, width: args.width, height: args.height };
            Ok(json!(node.send(&args.fingerprint, &Message::Screen(screen)).await?))
        }
        "shareScreen" => {
            *SCREEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(node.share_screen(&args.fingerprint)?);
            Ok(Value::Null)
        }
        "stopScreen" => {
            *SCREEN.lock().unwrap_or_else(PoisonError::into_inner) = None;
            Ok(Value::Null)
        }
        "shareSound" => {
            let sound = args.sound.then(|| node.share_sound(&args.fingerprint)).transpose()?;
            *SOUND.lock().unwrap_or_else(PoisonError::into_inner) = sound;
            Ok(Value::Null)
        }
        // Again for a key picture. Without a size it stops.
        "extend" => {
            let size = (args.width > 0.0).then_some((args.width as u16, args.height as u16));
            Ok(json!(node.send(&args.fingerprint, &Message::Extend { size, rate: args.rate, sound: args.sound }).await?))
        }
        "wantText" => Ok(json!(node.send(&args.fingerprint, &Message::WantClipboard).await?)),
        // What to say about this device on mDNS, where the app does that.
        "service" => Ok(json!({ "port": node.port(), "txt": HashMap::from(node.txt()) })),
        "found" => {
            // Any of them works; the same one each time, so that it doesn't look like a change.
            let ip = args.addrs.iter().min().ok_or("no address")?;
            Ok(json!(node.found(&args.txt, SocketAddr::new((*ip).into(), args.port))))
        }
        "gone" => Ok(json!(node.gone(&args.fingerprint))),
        // With what GitHub says about the latest release.
        "update" => {
            let ending = if cfg!(target_os = "ios") { "" } else { ".apk" };
            Ok(json!(mdesk_core::newer(&args.text, mdesk_core::version(), ending)?))
        }
        "cancel" => Ok(json!(node.cancel_transfer(args.id))),
        _ => Err(format!("unknown command {command}").into()),
    }
}

/// "192.168.1.20" or "192.168.1.20:47123".
fn address(addr: &str) -> Result<SocketAddr> {
    let addr = addr.trim();
    addr.parse()
        .or_else(|_| addr.parse::<IpAddr>().map(|ip| SocketAddr::new(ip, DEFAULT_PORT)))
        .map_err(|_| format!("\"{addr}\" is not an address like 192.168.1.20").into())
}

/// None for what the app has no use for.
fn event_json(event: Event) -> Option<Value> {
    Some(match event {
        Event::Nearby(_) | Event::NearbyGone(_) => json!({ "type": "changed" }),
        Event::Connected(fp) => json!({ "type": "connected", "fingerprint": fp }),
        Event::Disconnected(fp) => json!({ "type": "changed", "fingerprint": fp }),
        Event::Paired(p) => json!({ "type": "paired", "fingerprint": p.fingerprint }),
        Event::Unpaired(fp) => json!({ "type": "unpaired", "fingerprint": fp }),
        Event::VersionMismatch { fingerprint, .. } => json!({ "type": "outdated", "fingerprint": fingerprint }),
        Event::Message { from, message: Message::Clipboard(Clip::Text(text)) } => {
            json!({ "type": "text", "fingerprint": from, "text": text })
        }
        Event::Message { from, message: Message::Name(_) } => json!({ "type": "changed", "fingerprint": from }),
        Event::Message { from, message: Message::NoScreen(why) } => json!({ "type": "noScreen", "fingerprint": from, "why": why }),
        Event::Message { from, message: Message::Blocked } => json!({ "type": "blocked", "fingerprint": from }),
        Event::Message { from, message: Message::Answer { key, text } } => {
            json!({ "type": "answer", "fingerprint": from, "key": key, "text": text })
        }
        Event::Message { from, message: Message::Mirror { on, sound } } => {
            json!({ "type": "mirror", "fingerprint": from, "on": on, "sound": sound })
        }
        Event::Message { from, message: Message::Touch(touch) } => {
            json!({ "type": "touch", "fingerprint": from, "touch": touch })
        }
        // shortcut: copied pictures are not passed on; hand them out with a FileProvider when someone asks.
        Event::Message { .. } | Event::Picture { .. } | Event::Sound { .. } => return None,
        Event::TransferProgress { id, peer, name, incoming, done, total } => json!({
            "type": "progress", "id": id, "fingerprint": peer, "name": name, "incoming": incoming, "done": done, "total": total,
        }),
        Event::TransferEnded { id, result } => match result {
            Ok(path) => json!({ "type": "ended", "id": id, "path": path }),
            Err(error) => json!({ "type": "ended", "id": id, "error": error }),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addresses() {
        assert_eq!(address(" 192.168.1.20 ").unwrap().to_string(), "192.168.1.20:47123");
        assert_eq!(address("10.0.0.5:9").unwrap().port(), 9);
        assert!(address("mac").is_err());
    }

    #[test]
    fn reads_what_kotlin_sends() {
        let args: Args = serde_json::from_str(
            r#"{"fingerprint":"f","acts":[{"move":[1.5,-2]},{"down":"Left"},{"keys":[29,46]},{"combo":[[125],"c"]},{"text":"é"},{"at":[0.5,1]}],
                "notice":{"key":"k","app":"Chat","title":"Ana","text":"Hi","time":5,"reply":true,"fresh":false,"icon":[137,80]}}"#,
        )
        .unwrap();
        assert_eq!(args.acts[0], Act::Move(1.5, -2.0));
        assert_eq!(args.acts[3], Act::Combo(vec![125], 'c'));
        assert_eq!(args.acts[5], Act::At(0.5, 1.0));
        assert_eq!(args.notice.unwrap().icon, [137, 80]);
    }

    #[test]
    fn only_the_last_waiting_move_counts() {
        let (tx, rx) = std::sync::mpsc::channel();
        let go = |x| Some(InputEvent::MouseMove { x, y: 2.0, dx: 1.0, dy: 0.0 });
        let click = |down| Some(InputEvent::Button { button: mdesk_core::Button::Left, down });
        for event in [go(1.0), go(2.0), click(true), go(3.0), go(4.0), click(false), None] {
            tx.send(Input { from: "mac".into(), event }).unwrap();
        }
        drop(tx);
        let mut seen = Vec::new();
        each_input(&rx, |i| seen.push(i.event));
        assert_eq!(seen, [go(2.0), click(true), go(4.0), click(false), None]);
        // What Kotlin reads, in Mouse.kt.
        let json = json!([go(2.5), click(true), InputEvent::Key { code: 30, down: true }, InputEvent::Scroll { dx: 0, dy: -3 }]);
        let read = r#"[{"MouseMove":{"dx":1.0,"dy":0.0,"x":2.5,"y":2.0}},{"Button":{"button":"Left","down":true}},{"Key":{"code":30,"down":true}},{"Scroll":{"dx":0,"dy":-3}}]"#;
        assert_eq!(json.to_string(), read);
    }
}
