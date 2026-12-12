//! What phones with the app bring to this computer: their notifications, their screen, and fingers
//! on their trackpad.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use mdesk_core::{Event, Message, Node, Notice, Picture, Touch};
use serde_json::json;
use tauri::{
    AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder,
    ipc::{Channel, InvokeResponseBody},
};

use crate::{
    extra::Extras,
    net::Net,
    notes,
    sharing::lock,
    web::{Web, can_type},
};

/// The oldest go when a phone has more.
const MAX_NOTICES: usize = 50;

#[derive(Default)]
pub struct Phones {
    /// By phone, the newest last.
    notices: Mutex<HashMap<String, Vec<Notice>>>,
    /// The screens that are shown here, by phone.
    screens: Mutex<HashMap<String, Shown>>,
    /// When a phone last heard that this computer can't be controlled yet.
    blocked: Mutex<Option<Instant>>,
    /// The notification that the user wants to answer in the window, and what is typed already.
    asked: Mutex<Option<(String, String, String)>>,
}

#[derive(Default)]
struct Shown {
    window: bool,
    /// Where its pictures go, once the page in the window is ready.
    page: Option<Channel<InvokeResponseBody>>,
    /// Pictures are arriving. They do for a moment after the window closed.
    live: bool,
}

impl Shown {
    /// Returns whether a window has to open: the phone started by itself.
    fn arrives(&mut self) -> bool {
        let began = !std::mem::replace(&mut self.live, true);
        began && !self.window
    }
}

/// Returns false for events that are not about phones.
pub fn on_event(app: &AppHandle, node: &Node, e: &Event) -> bool {
    let phones = app.state::<Phones>();
    match e {
        Event::Message { from, message: Message::Notice(notice) } => {
            if notice.fresh && !app.get_webview_window("main").is_some_and(|w| w.is_focused().unwrap_or(false)) {
                notes::show(from, notice);
            }
            let mut all = lock(&phones.notices);
            add(all.entry(from.clone()).or_default(), notice.clone());
        }
        Event::Message { from, message: Message::NoticeGone(key) } => {
            notes::gone(from, key);
            if let Some(notices) = lock(&phones.notices).get_mut(from) {
                notices.retain(|n| n.key != *key);
            }
        }
        Event::Message { from, message: Message::Acts(acts) } => {
            // Computers ask for a place next to this one first. Phones are only ever paired for this.
            if node.peers().iter().any(|p| p.fingerprint == *from && p.kind.is_handheld()) {
                if can_type() {
                    let mut acts = acts.clone();
                    app.state::<Extras>().place(from, &mut acts);
                    app.state::<std::sync::Arc<Web>>().act(acts);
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
        Event::Sound { from, sound } => {
            if let Some(page) = lock(&phones.screens).get(from).and_then(|s| s.page.as_ref()) {
                let _ = page.send(InvokeResponseBody::Raw([&[2], &sound[..]].concat()));
            }
            return true;
        }
        Event::Disconnected(from) | Event::Unpaired(from) => {
            lock(&phones.notices).remove(from);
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

    pub fn ask(&self, from: String, key: String, text: String) {
        *lock(&self.asked) = Some((from, key, text));
    }

    /// Passes a frame to the phone's window, and opens that when the phone started by itself.
    fn show(&self, app: &AppHandle, from: &str, picture: Option<&Picture>) {
        let mut screens = lock(&self.screens);
        let shown = screens.entry(from.to_owned()).or_default();
        if let Some(page) = &shown.page {
            let _ = page.send(InvokeResponseBody::Raw(picture.map_or_else(Vec::new, pack)));
        }
        if picture.is_none() {
            shown.live = false;
            if !shown.window {
                screens.remove(from);
            }
        } else if shown.arrives() {
            let (app, from) = (app.clone(), from.to_owned());
            tauri::async_runtime::spawn_blocking(move || open(&app, &from));
        }
    }

    /// The window is gone, so the phone can stop.
    pub fn closed(&self, app: &AppHandle, label: &str) {
        let mut screens = lock(&self.screens);
        let Some(phone) = screens.keys().find(|fp| label_of(fp) == label).cloned() else { return };
        let live = screens.remove(&phone).is_some_and(|s| s.live);
        if live {
            screens.insert(phone.clone(), Shown { live, ..Default::default() });
        }
        if let Ok(node) = app.state::<Net>().node() {
            tell(node, &phone, Message::Mirror { on: false, sound: false });
        }
    }
}

/// One flag byte (1: key picture, 2: not a picture but sound, with nothing else in front), width, height, time, then the H.264 data. Big endian.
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
    lock(&app.state::<Phones>().screens).entry(peer.fingerprint.clone()).or_default().window = true;
    let page = WebviewUrl::App(format!("screen?{fingerprint}").into());
    let window = WebviewWindowBuilder::new(app, label_of(fingerprint), page).title(&peer.name).inner_size(430.0, 860.0);
    if let Err(e) = window.build() {
        eprintln!("the window for a phone's screen did not open: {e}");
        lock(&app.state::<Phones>().screens).remove(fingerprint);
    }
}

/// Opens a window for the phone's screen. The page in it then asks the phone for pictures.
#[tauri::command]
pub async fn open_screen(app: AppHandle, fingerprint: String) {
    open(&app, &fingerprint);
}

/// Sends the phone's screen to `screen`, frame by frame, as `pack` lays it out. An empty one ends
/// it. The phone's user has to agree first. Called again, it asks for a key picture. With `sound`, the
/// phone's sound goes there, too, and the phone is quiet.
#[tauri::command]
pub async fn watch_screen(
    net: State<'_, Net>,
    phones: State<'_, Phones>,
    fingerprint: String,
    screen: Channel<InvokeResponseBody>,
    sound: bool,
) -> Result<(), String> {
    lock(&phones.screens).entry(fingerprint.clone()).or_default().page = Some(screen);
    net.node()?.send(&fingerprint, &Message::Mirror { on: true, sound }).await.map_err(|e| e.to_string())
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

/// The notification that was clicked, once: the phone, the key, and what was typed but not sent.
#[tauri::command]
pub fn asked_answer(phones: State<Phones>) -> Option<(String, String, String)> {
    lock(&phones.asked).take()
}

#[tauri::command]
pub async fn answer_notice(app: AppHandle, fingerprint: String, key: String, text: Option<String>) -> Result<(), String> {
    answer(&app, &fingerprint, &key, text).await
}

/// Answers a notification, or swipes it away when there is no text.
pub async fn answer(app: &AppHandle, from: &str, key: &str, text: Option<String>) -> Result<(), String> {
    let gone = text.is_none();
    let message = Message::Answer { key: key.to_owned(), text };
    app.state::<Net>().node()?.send(from, &message).await.map_err(|e| e.to_string())?;
    // Some can't be swiped away on the phone. They still go from here.
    if gone {
        notes::gone(from, key);
        if let Some(notices) = lock(&app.state::<Phones>().notices).get_mut(from) {
            notices.retain(|n| n.key != key);
        }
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
    fn a_window_opens_once_and_not_again_after_it_was_closed() {
        let mut shown = Shown::default();
        assert!(shown.arrives(), "the phone started by itself");
        shown.window = true;
        assert!(!shown.arrives());
        shown = Shown { live: true, ..Default::default() }; // what `closed` leaves
        assert!(!shown.arrives(), "late pictures");
        assert!(!Shown { window: true, ..Default::default() }.arrives(), "asked for from here");
    }

    #[test]
    fn pictures_are_packed_as_the_page_reads_them() {
        let p = Picture { width: 1080, height: 2400, key: true, time: 258, data: vec![9, 8] };
        assert_eq!(pack(&p), [1, 4, 56, 9, 96, 0, 0, 0, 0, 0, 0, 1, 2, 9, 8]);
    }
}
