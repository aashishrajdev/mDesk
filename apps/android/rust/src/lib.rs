//! The mDesk core inside the Android app. Kotlin calls it with a command and JSON, and hears events
//! as JSON. See `Core.kt` for the other side.

use std::{
    error::Error,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError, mpsc::Receiver},
};

use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JByteArray, JClass, JString, JValue},
    sys::{jboolean, jint, jlong, jstring},
};
use mdesk_core::{
    Act, Clip, DEFAULT_PORT, Event, Input, InputEvent, Message, Node, Notice, PROTOCOL_VERSION, Picture, Screen, ScreenSender,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::runtime::Runtime;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Core {
    node: Node,
    name: String,
    runtime: Runtime,
}

static CORE: Mutex<Option<Core>> = Mutex::new(None);
/// This device's screen, while a computer shows it.
static SCREEN: Mutex<Option<ScreenSender>> = Mutex::new(None);

fn core() -> MutexGuard<'static, Option<Core>> {
    CORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `Core.start(dir, name, downloads)`: does nothing when it already runs.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_start<'a>(
    mut env: JNIEnv<'a>,
    class: JClass<'a>,
    dir: JString<'a>,
    name: JString<'a>,
    downloads: JString<'a>,
) {
    let mut start = || -> Result<()> {
        let mut core = core();
        if core.is_some() {
            return Ok(());
        }
        let dir: String = env.get_string(&dir)?.into();
        let name: String = env.get_string(&name)?.into();
        let downloads: String = env.get_string(&downloads)?.into();
        let (vm, class) = (env.get_java_vm()?, env.new_global_ref(&class)?);
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        let (node, mut events) = runtime.block_on(Node::start(Path::new(&dir), &name, DEFAULT_PORT))?;
        node.set_download_dir(downloads.into());
        let (inputs, input_vm, input_class) = (node.inputs(), env.get_java_vm()?, class.clone());
        std::thread::spawn(move || {
            each_input(&inputs, |Input { from, event }| {
                let json = json!({ "type": "input", "fingerprint": &*from, "input": event });
                if let Err(e) = tell(&input_vm, &input_class, &json) {
                    eprintln!("the app did not hear the mouse: {e}");
                }
            });
        });
        runtime.spawn(async move {
            while let Some(event) = events.recv().await {
                if let Some(json) = event_json(event)
                    && let Err(e) = tell(&vm, &class, &json)
                {
                    eprintln!("the app did not hear an event: {e}");
                }
            }
        });
        *core = Some(Core { node, name, runtime });
        Ok(())
    };
    if let Err(e) = start() {
        throw(&mut env, &*e);
    }
}

/// `Core.stop()`: says goodbye on the network, so that computers drop this device at once.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_stop<'a>(_env: JNIEnv<'a>, _class: JClass<'a>) {
    if let Some(Core { node, runtime, .. }) = core().take() {
        runtime.block_on(node.shutdown());
        runtime.shutdown_background();
    }
}

/// `Core.call(command, args)`: waits for the answer, so never call it on the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_call<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    command: JString<'a>,
    args: JString<'a>,
) -> jstring {
    let mut call = || -> Result<jstring> {
        let command: String = env.get_string(&command)?.into();
        let args: String = env.get_string(&args)?.into();
        // Not locked while it runs: pairing takes seconds.
        let (node, name, handle) = {
            let core = core();
            let core = core.as_ref().ok_or("mDesk is not running")?;
            (core.node.clone(), core.name.clone(), core.runtime.handle().clone())
        };
        let answer = handle.block_on(run(&node, &name, &command, serde_json::from_str(&args)?))?;
        Ok(env.new_string(answer.to_string())?.into_raw())
    };
    call().unwrap_or_else(|e| {
        throw(&mut env, &*e);
        std::ptr::null_mut()
    })
}

/// `Core.picture(data, width, height, key, time)`: sends a frame of this screen. Returns 1 when it is
/// on its way, 0 when a key picture is needed next, and -1 when nobody watches any more.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_picture<'a>(
    env: JNIEnv<'a>,
    _class: JClass<'a>,
    data: JByteArray<'a>,
    width: jint,
    height: jint,
    key: jboolean,
    time: jlong,
) -> jint {
    let screen = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
    let (Some(screen), Ok(data)) = (&*screen, env.convert_byte_array(&data)) else { return -1 };
    let picture = Picture { width: width as u16, height: height as u16, key: key != 0, time: time as u64, data };
    screen.send(picture).map_or(-1, jint::from)
}

/// `Core.qr(luma, stride, width, height)`: the text of a QR code in a camera picture, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_mdesk_Core_qr<'a>(
    env: JNIEnv<'a>,
    _class: JClass<'a>,
    luma: JByteArray<'a>,
    stride: jint,
    width: jint,
    height: jint,
) -> jstring {
    let found = env.convert_byte_array(&luma).ok().and_then(|l| read_qr(&l, stride as usize, width as usize, height as usize));
    found.and_then(|text| env.new_string(text).ok()).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

fn read_qr(luma: &[u8], stride: usize, width: usize, height: usize) -> Option<String> {
    // The last row may be shorter than the others.
    let at = |x, y| luma.get(y * stride + x).copied().unwrap_or(255);
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(width, height, at);
    image.detect_grids().iter().find_map(|grid| grid.decode().ok()).map(|(_, text)| text)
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

/// Kotlin gets it as an exception with this message.
fn throw(env: &mut JNIEnv, e: &dyn Error) {
    if !env.exception_check().unwrap_or(true) {
        let _ = env.throw_new("java/lang/RuntimeException", e.to_string());
    }
}

fn tell(vm: &JavaVM, class: &GlobalRef, event: &Value) -> jni::errors::Result<()> {
    // Stays attached: only the runtime's two threads and the one for the mouse get here.
    let mut env = vm.attach_current_thread_permanently()?;
    env.with_local_frame(4, |env| {
        let json = env.new_string(event.to_string())?;
        let class = <&JClass>::from(class.as_obj());
        let told = env.call_static_method(class, "onEvent", "(Ljava/lang/String;)V", &[JValue::Object(&json)]);
        if told.is_err() && env.exception_check()? {
            env.exception_describe()?;
            env.exception_clear()?;
        }
        told.map(drop)
    })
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
}

async fn run(node: &Node, name: &str, command: &str, args: Args) -> Result<Value> {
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
            Ok(json!({ "name": name, "peers": peers, "nearby": nearby }))
        }
        "pair" => {
            let addr = address(&args.addr)?;
            match node.pair(addr, &args.code).await {
                Ok(peer) => Ok(json!({ "fingerprint": peer.fingerprint })),
                Err(mdesk_core::Error::Timeout(_)) => Err(format!("No answer from {addr}. Is mDesk open there?").into()),
                Err(e) => Err(e.into()),
            }
        }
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
        Event::Message { from, message: Message::Blocked } => json!({ "type": "blocked", "fingerprint": from }),
        Event::Message { from, message: Message::Answer { key, text } } => {
            json!({ "type": "answer", "fingerprint": from, "key": key, "text": text })
        }
        Event::Message { from, message: Message::Mirror(on) } => json!({ "type": "mirror", "fingerprint": from, "on": on }),
        Event::Message { from, message: Message::Touch(touch) } => {
            json!({ "type": "touch", "fingerprint": from, "touch": touch })
        }
        // shortcut: copied pictures are not passed on; hand them out with a FileProvider when someone asks.
        Event::Message { .. } | Event::Picture { .. } => return None,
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
            r#"{"fingerprint":"f","acts":[{"move":[1.5,-2]},{"down":"Left"},{"keys":[29,46]},{"combo":[[125],"c"]},{"text":"é"}],
                "notice":{"key":"k","app":"Chat","title":"Ana","text":"Hi","time":5,"reply":true,"fresh":false,"icon":[137,80]}}"#,
        )
        .unwrap();
        assert_eq!(args.acts[0], Act::Move(1.5, -2.0));
        assert_eq!(args.acts[3], Act::Combo(vec![125], 'c'));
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

    /// The same code that the desktop app shows, drawn into a camera picture with wider rows.
    #[test]
    fn reads_the_pairing_code() {
        let link = "https://192.168.43.121:47123/#482915";
        let code = qrcode::QrCode::new(link).unwrap();
        let (modules, width) = (code.to_colors(), code.width());
        let (dot, edge, stride, w, h) = (6, 80, 704, 640, 480);
        let mut luma = vec![230_u8; stride * h];
        for (i, _) in modules.iter().enumerate().filter(|(_, m)| **m == qrcode::Color::Dark) {
            for (dx, dy) in (0..dot * dot).map(|n| (n % dot, n / dot)) {
                luma[(edge + i / width * dot + dy) * stride + edge + i % width * dot + dx] = 30;
            }
        }
        assert_eq!(read_qr(&luma, stride, w, h).as_deref(), Some(link));
        assert_eq!(read_qr(&[200; 640 * 480], 640, 640, 480), None);
    }
}
