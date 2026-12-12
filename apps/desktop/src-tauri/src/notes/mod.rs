//! A phone's notifications as notifications of this computer: with the logo of the app that they come from,
//! and a way to answer. `key` is the phone's name for one, `from` the phone's fingerprint.

#[cfg_attr(target_os = "macos", path = "mac.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(any(target_os = "macos", windows)), path = "linux.rs")]
mod system;

use std::sync::OnceLock;

use mdesk_core::Notice;
use tauri::{AppHandle, Emitter, Manager};

use crate::phones::{self, Phones};

static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn start(app: &AppHandle) {
    let _ = APP.set(app.clone());
    system::start();
}

/// The same key again replaces the one before.
pub fn show(from: &str, notice: &Notice) {
    system::show(&id(from, &notice.key), notice);
}

pub fn gone(from: &str, key: &str) {
    system::gone(&id(from, key));
}

fn id(from: &str, key: &str) -> String {
    format!("{from}/{key}")
}

fn title(notice: &Notice) -> &str {
    if notice.title.is_empty() { &notice.app } else { &notice.title }
}

/// The logo as a file, which the system reads in its own time.
#[cfg(not(target_os = "macos"))]
fn logo(notice: &Notice) -> Option<std::path::PathBuf> {
    if notice.icon.is_empty() {
        return None;
    }
    let file = std::env::temp_dir().join(format!("mdesk-{}.png", short(&notice.icon)));
    if !file.exists() {
        std::fs::write(&file, &notice.icon).ok()?;
    }
    Some(file)
}

/// A name for any bytes that fits where systems allow only short ones.
#[cfg(not(target_os = "macos"))]
fn short(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// The user answered, or only clicked: then there is no text, and mDesk opens with a field for it.
fn answered(id: &str, text: Option<String>) {
    let Some((app, (from, key))) = APP.get().zip(id.split_once('/')) else { return };
    let (app, from, key) = (app.clone(), from.to_owned(), key.to_owned());
    tauri::async_runtime::spawn(async move {
        if let Some(text) = &text
            && phones::answer(&app, &from, &key, Some(text.clone())).await.is_ok()
        {
            return;
        }
        // What couldn't be sent is in the field then.
        app.state::<Phones>().ask(from, key, text.unwrap_or_default());
        crate::open_window(&app);
        let _ = app.emit("net", serde_json::json!({ "type": "answer" }));
    });
}
