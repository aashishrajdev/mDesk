//! The mDesk core inside the Android app. Kotlin calls it with a command and JSON, and hears events
//! as JSON. See `Core.kt` for the other side.

use std::{
    error::Error,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JClass, JString, JValue},
    sys::jstring,
};
use mdesk_core::{Clip, DEFAULT_PORT, Event, Message, Node, PROTOCOL_VERSION};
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

/// Kotlin gets it as an exception with this message.
fn throw(env: &mut JNIEnv, e: &dyn Error) {
    if !env.exception_check().unwrap_or(true) {
        let _ = env.throw_new("java/lang/RuntimeException", e.to_string());
    }
}

fn tell(vm: &JavaVM, class: &GlobalRef, event: &Value) -> jni::errors::Result<()> {
    // Stays attached: these are the runtime's own threads, and there are only two.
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
        // shortcut: copied pictures are not passed on; hand them out with a FileProvider when someone asks.
        Event::Message { .. } => return None,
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
}
