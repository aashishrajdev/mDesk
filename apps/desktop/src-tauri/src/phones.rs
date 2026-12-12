//! What phones with the app bring to this computer: their notifications, their screen, and fingers
//! on their trackpad.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use mdesk_core::{DeviceKind, Event, Message, Node, Notice, Picture, Touch};
use serde_json::json;
use tauri::{
    AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder,
    ipc::{Channel, InvokeResponseBody},
};
use tauri_plugin_notification::NotificationExt;

use crate::{
    net::Net,
    sharing::lock,
    web::{Web, can_type},
};

/// The oldest go when a phone has more.
const MAX_NOTICES: usize = 50;

#[derive(Default)]
pub struct Phones {
    /// By phone, the newest last.
    notices: Mutex<HashMap<String, Vec<Notice>>>,
    /// The windows that show a phone's screen. None until the page in it is ready.
    screens: Mutex<HashMap<String, Option<Channel<InvokeResponseBody>>>>,
    /// When a phone last heard that this computer can't be controlled yet.
    blocked: Mutex<Option<Instant>>,
}

/// Returns false for events that are not about phones.
pub fn on_event(app: &AppHandle, node: &Node, e: &Event) -> bool {
    let phones = app.state::<Phones>();
    match e {
        Event::Message { from, message: Message::Notice(notice) } => {
            if notice.fresh && !app.get_webview_window("main").is_some_and(|w| w.is_focused().unwrap_or(false)) {
                let title = if notice.title.is_empty() { &notice.app } else { &notice.title };
                let _ = app.notification().builder().title(title).body(&notice.text).show();
            }
            let mut all = lock(&phones.notices);
            add(all.entry(from.clone()).or_default(), notice.clone());
        }
        Event::Message { from, message: Message::NoticeGone(key) } => {
            if let Some(notices) = lock(&phones.notices).get_mut(from) {
                notices.retain(|n| n.key != *key);
            }
        }
        Event::Message { from, message: Message::Acts(acts) } => {
            // Computers ask for a place next to this one first. Phones are only ever paired for this.
            if node.peers().iter().any(|p| p.fingerprint == *from && p.kind == DeviceKind::Android) {
                if can_type() {
                    app.state::<std::sync::Arc<Web>>().act(acts.clone());
                } else {
                    let mut told = lock(&phones.blocked);
                    if told.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                        *told = Some(Instant::now());
                        tell(node, from, Message::Blocked);
                    }
                }
            }
            return true;
        }
        Event::Picture { from, picture } => {
            phones.show(app, from, picture.as_ref());
            return true;
        }
        Event::Disconnected(from) | Event::Unpaired(from) => {
            lock(&phones.notices).remove(from);
            if let Some(Some(screen)) = lock(&phones.screens).get(from) {
                let _ = screen.send(InvokeResponseBody::Raw(Vec::new()));
            }
            return false;
        }
        _ => return false,
    }
    let Event::Message { from, .. } = e else { return true };
    let _ = app.emit("net", json!({ "type": "notices", "fingerprint": from }));
    true
}

fn add(notices: &mut Vec<Notice>, notice: Notice) {
    notices.retain(|n| n.key != notice.key);
    notices.push(notice);
    notices.sort_by_key(|n| n.time);
    let extra = notices.len().saturating_sub(MAX_NOTICES);
    notices.drain(..extra);
}

fn tell(node: &Node, peer: &str, message: Message) {
    let (node, peer) = (node.clone(), peer.to_owned());
    tauri::async_runtime::spawn(async move { _ = node.send(&peer, &message).await });
}

impl Phones {
    pub fn waiting(&self, fingerprint: &str) -> usize {
        lock(&self.notices).get(fingerprint).map_or(0, Vec::len)
    }

    /// Passes a frame to the phone's window, and opens that when the phone started by itself.
    fn show(&self, app: &AppHandle, from: &str, picture: Option<&Picture>) {
        let mut screens = lock(&self.screens);
        match (screens.get(from), picture) {
            (Some(Some(screen)), picture) => _ = screen.send(InvokeResponseBody::Raw(picture.map_or_else(Vec::new, pack))),
            (None, Some(_)) => {
                screens.insert(from.to_owned(), None);
                let (app, from) = (app.clone(), from.to_owned());
                tauri::async_runtime::spawn_blocking(move || open(&app, &from));
            }
            _ => {}
        }
    }

    /// The window is gone, so the phone can stop.
    pub fn closed(&self, app: &AppHandle, label: &str) {
        let mut screens = lock(&self.screens);
        let Some(phone) = screens.keys().find(|fp| label_of(fp) == label).cloned() else { return };
        screens.remove(&phone);
        if let Ok(node) = app.state::<Net>().node() {
            tell(node, &phone, Message::Mirror(false));
        }
    }
}

/// One flag byte (1: key picture), width, height, time, then the H.264 data. Big endian.
fn pack(p: &Picture) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(13 + p.data.len());
    bytes.push(p.key.into());
    bytes.extend(p.width.to_be_bytes());
    bytes.extend(p.height.to_be_bytes());
    bytes.extend(p.time.to_be_bytes());
    bytes.extend(&p.data);
    bytes
}

fn label_of(fingerprint: &str) -> String {
    format!("screen-{}", fingerprint.get(..16).unwrap_or(fingerprint))
}

fn open(app: &AppHandle, fingerprint: &str) {
    if let Some(w) = app.get_webview_window(&label_of(fingerprint)) {
        let _ = w.set_focus();
        return;
    }
    let peers = app.state::<Net>().node().map(Node::peers).unwrap_or_default();
    let Some(peer) = peers.into_iter().find(|p| p.fingerprint == fingerprint) else { return };
    lock(&app.state::<Phones>().screens).entry(peer.fingerprint.clone()).or_default();
    let page = WebviewUrl::App(format!("screen?{fingerprint}").into());
    let window = WebviewWindowBuilder::new(app, label_of(fingerprint), page).title(&peer.name).inner_size(380.0, 860.0);
    if let Err(e) = window.build() {
        eprintln!("the window for a phone's screen did not open: {e}");
    }
}

/// Opens a window for the phone's screen. The page in it then asks the phone for pictures.
#[tauri::command]
pub async fn open_screen(app: AppHandle, fingerprint: String) {
    open(&app, &fingerprint);
}

/// Sends the phone's screen to `screen`, frame by frame, as `pack` lays it out. An empty one ends
/// it. The phone's user has to agree first. Called again, it asks for a key picture.
#[tauri::command]
pub async fn watch_screen(
    net: State<'_, Net>,
    phones: State<'_, Phones>,
    fingerprint: String,
    screen: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    lock(&phones.screens).insert(fingerprint.clone(), Some(screen));
    net.node()?.send(&fingerprint, &Message::Mirror(true)).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn touch_screen(net: State<'_, Net>, fingerprint: String, touch: Touch) -> Result<(), String> {
    net.node()?.send(&fingerprint, &Message::Touch(touch)).await.map_err(|e| e.to_string())
}

/// A phone's notifications, the newest first.
#[tauri::command]
pub fn notices(phones: State<Phones>, fingerprint: String) -> Vec<Notice> {
    lock(&phones.notices).get(&fingerprint).map(|n| n.iter().rev().cloned().collect()).unwrap_or_default()
}

/// Answers a notification, or swipes it away when there is no text.
#[tauri::command]
pub async fn answer_notice(
    net: State<'_, Net>,
    phones: State<'_, Phones>,
    fingerprint: String,
    key: String,
    text: Option<String>,
) -> Result<(), String> {
    let gone = text.is_none();
    net.node()?.send(&fingerprint, &Message::Answer { key: key.clone(), text }).await.map_err(|e| e.to_string())?;
    // Some can't be swiped away on the phone. They still go from here.
    if gone && let Some(notices) = lock(&phones.notices).get_mut(&fingerprint) {
        notices.retain(|n| n.key != key);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_notification_replaces_the_old_one() {
        let notice = |key: u64, time| Notice {
            key: key.to_string(), app: String::new(), title: String::new(), text: String::new(),
            time, reply: false, fresh: true, icon: Vec::new(),
        };
        let mut all = Vec::new();
        for i in 0..60 {
            add(&mut all, notice(i, i));
        }
        assert_eq!((all.len(), all[0].time), (MAX_NOTICES, 10), "the oldest go");
        add(&mut all, notice(20, 99));
        assert_eq!((all.len(), all.last().unwrap().time), (MAX_NOTICES, 99));
        assert_eq!(all.iter().filter(|n| n.key == "20").count(), 1);
    }

    #[test]
    fn pictures_are_packed_as_the_page_reads_them() {
        let p = Picture { width: 1080, height: 2400, key: true, time: 258, data: vec![9, 8] };
        assert_eq!(pack(&p), [1, 4, 56, 9, 96, 0, 0, 0, 0, 0, 0, 1, 2, 9, 8]);
    }
}
