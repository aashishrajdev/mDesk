//! Desktops on Linux have no field to answer in that works everywhere, so Reply opens mDesk with one.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
    thread,
};

use mdesk_core::Notice;
use notify_rust::Notification;

/// The desktop's own numbers for them, which replace one by another.
static SHOWN: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

pub fn start() {}

pub fn show(id: &str, n: &Notice) {
    let mut note = Notification::new();
    note.appname("mDesk").summary(super::title(n)).body(&n.text).action("default", "Open");
    if n.reply {
        note.action("reply", "Reply");
    }
    if let Some(logo) = super::logo(n) {
        note.icon(&logo.display().to_string());
    }
    let id = id.to_owned();
    // Waits there for a click. Some desktops take it away when its sender is gone.
    thread::spawn(move || {
        let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
        let shown_now = shown.get_or_insert_default();
        if let Some(number) = shown_now.get(&id) {
            note.id(*number);
        }
        let handle = match note.show() {
            Ok(handle) => handle,
            Err(e) => return eprintln!("a notification was not shown: {e}"),
        };
        shown_now.insert(id.clone(), handle.id());
        drop(shown);
        handle.wait_for_action(|action| {
            if action != "__closed" {
                super::answered(&id, None);
            }
        });
    });
}

/// shortcut: one that was read on the phone stays until the desktop clears it; close it over D-Bus when
/// someone minds.
pub fn gone(id: &str) {
    if let Some(shown) = &mut *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) {
        shown.remove(id);
    }
}
