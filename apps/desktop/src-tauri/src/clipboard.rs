//! Shares this computer's clipboard with connected devices, and puts theirs on it.

use std::{
    collections::HashSet,
    error::Error,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use arboard::ImageData;
use clipboard_master::{CallbackResult, ClipboardHandler, Master};
use image::{
    ExtendedColorType, ImageEncoder, ImageFormat,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use mdesk_core::{Clip, Message};
use tauri::{AppHandle, Manager};

use crate::net::Net;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

pub struct Clipboard {
    board: Mutex<Board>,
    /// Fingerprints of the devices it is not shared with, and the file they are kept in.
    off: Mutex<HashSet<String>>,
    off_file: PathBuf,
}

struct Board {
    /// Kept open: on Linux the app that copied something has to stay around to hand it out.
    os: arboard::Clipboard,
    /// Hash of the content last sent or received. The core can't spot an image coming back, since
    /// the OS stores pixels and they make a different PNG each time.
    last: Option<u64>,
}

#[derive(Hash)]
enum Content {
    Text(String),
    Image { width: usize, height: usize, rgba: Vec<u8> },
}

/// Opens the clipboard and watches it on its own thread.
pub fn start(app: &AppHandle) {
    let opened = app.path().app_data_dir().map_err(Into::into).and_then(|dir| Clipboard::open(dir.join("clipboard-off.json")));
    match opened {
        Ok(clipboard) => app.manage(clipboard),
        Err(e) => return eprintln!("clipboard sharing is off: {e}"),
    };
    let watcher = Watcher(app.clone());
    std::thread::spawn(move || {
        if let Err(e) = Master::new(watcher).and_then(|mut m| m.run()) {
            eprintln!("clipboard sharing stopped: {e}");
        }
    });
}

impl Clipboard {
    fn open(off_file: PathBuf) -> Result<Self> {
        // An unreadable file is an error: sharing with a device that was switched off would leak.
        let off = match fs::read(&off_file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => HashSet::new(),
            Err(e) => return Err(e.into()),
        };
        let board = Board { os: arboard::Clipboard::new()?, last: None };
        Ok(Self { board: Mutex::new(board), off: Mutex::new(off), off_file })
    }

    pub fn shared_with(&self, fingerprint: &str) -> bool {
        !lock(&self.off).contains(fingerprint)
    }

    fn share_with(&self, fingerprint: String, on: bool) -> Result<()> {
        let mut off = lock(&self.off);
        let mut new = off.clone();
        if on { new.remove(&fingerprint) } else { new.insert(fingerprint) };
        let tmp = self.off_file.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(&new)?)?;
        fs::rename(tmp, &self.off_file)?;
        *off = new;
        Ok(())
    }

    /// Puts a device's copy on this computer's clipboard.
    pub fn write(&self, clip: Clip) -> Result<()> {
        let image = match &clip {
            Clip::Text(_) => None,
            // `image` refuses to allocate more than 512 MB, so a small PNG can't unpack into all our RAM.
            Clip::Image { png, .. } => Some(image::load_from_memory_with_format(png, ImageFormat::Png)?.into_rgba8()),
        };
        let mut board = lock(&self.board);
        match (clip, image) {
            (Clip::Text(text), _) => board.os.set_text(text)?,
            (_, Some(image)) => {
                let (width, height) = (image.width() as usize, image.height() as usize);
                board.os.set_image(ImageData { width, height, bytes: image.into_raw().into() })?;
            }
            _ => {}
        }
        // Read back, because the OS may hand out something slightly different from what it was given.
        board.last = board.read().map(|c| hash(&c));
        Ok(())
    }

    /// What is on the clipboard, unless it is what was last sent or received.
    fn fresh(&self) -> Result<Option<Clip>> {
        let mut board = lock(&self.board);
        let Some(content) = board.read() else { return Ok(None) };
        let hash = Some(hash(&content));
        if board.last == hash {
            return Ok(None);
        }
        board.last = hash;
        drop(board);
        Ok(Some(match content {
            Content::Text(text) => Clip::Text(text),
            Content::Image { width, height, rgba } => {
                let (width, height) = (width.try_into()?, height.try_into()?);
                Clip::Image { png: to_png(&rgba, width, height)?, width, height }
            }
        }))
    }
}

impl Board {
    fn read(&mut self) -> Option<Content> {
        // Copying files also puts their names on the clipboard as text. That isn't a text copy.
        if self.os.get().file_list().is_ok_and(|files| !files.is_empty()) {
            return None;
        }
        // Text first: office apps add a picture of the text they copy.
        match self.os.get_text() {
            Ok(text) if !text.is_empty() => Some(Content::Text(text)),
            _ => self.os.get_image().ok().map(|i| Content::Image {
                width: i.width,
                height: i.height,
                rgba: i.bytes.into_owned(),
            }),
        }
    }
}

struct Watcher(AppHandle);

impl Watcher {
    /// Sends a new copy to every connected device that shares the clipboard.
    fn share(&self) -> Result<()> {
        let (net, clipboard) = (self.0.state::<Net>(), self.0.state::<Clipboard>());
        let Ok(node) = net.node() else { return Ok(()) };
        let to: Vec<String> = node
            .peers()
            .into_iter()
            .map(|p| p.fingerprint)
            .filter(|fp| node.rtt(fp).is_some() && clipboard.shared_with(fp))
            .collect();
        if to.is_empty() {
            // Nobody to send to, so don't read it. Forget the last one: the same copy later is a new one.
            lock(&clipboard.board).last = None;
            return Ok(());
        }
        let Some(clip) = clipboard.fresh()? else { return Ok(()) };
        let message = Arc::new(Message::Clipboard(clip));
        for fp in to {
            let (node, message) = (node.clone(), message.clone());
            tauri::async_runtime::spawn(async move {
                if let Err(e) = node.send(&fp, &message).await {
                    eprintln!("clipboard not sent: {e}");
                }
            });
        }
        Ok(())
    }
}

impl ClipboardHandler for Watcher {
    fn on_clipboard_change(&mut self) -> CallbackResult {
        if let Err(e) = self.share() {
            eprintln!("clipboard not shared: {e}");
        }
        CallbackResult::Next
    }

    fn on_clipboard_error(&mut self, e: io::Error) -> CallbackResult {
        eprintln!("clipboard watcher: {e}");
        CallbackResult::Next
    }

    /// Only macOS polls, and only a counter. Windows and Linux report changes.
    fn sleep_interval(&self) -> Duration {
        Duration::from_millis(100)
    }
}

fn to_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)?;
    Ok(png)
}

fn hash(content: &Content) -> u64 {
    let mut h = DefaultHasher::new();
    content.hash(&mut h);
    h.finish()
}

/// A panic elsewhere while holding the lock can't leave this data half-changed, so carry on.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Switches clipboard sharing with a device on or off, in both directions.
#[tauri::command]
pub fn share_clipboard(app: AppHandle, fingerprint: String, on: bool) -> std::result::Result<(), String> {
    let clipboard = app.try_state::<Clipboard>().ok_or("The clipboard is not available")?;
    clipboard.share_with(fingerprint, on).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RGBA: [u8; 8] = [255, 0, 0, 255, 0, 0, 255, 255];

    /// Replaces this computer's clipboard, so only CI runs it: `cargo test -p mdesk -- --ignored`.
    #[test]
    #[ignore = "replaces the clipboard"]
    fn received_content_is_not_sent_back() {
        let dir = std::env::temp_dir().join(format!("mdesk-clip-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("off.json");
        let c = Clipboard::open(file.clone()).unwrap();

        let image = Clip::Image { png: to_png(&RGBA, 2, 1).unwrap(), width: 2, height: 1 };
        for clip in [Clip::Text("from a peer 👋".into()), image] {
            c.write(clip).unwrap();
            assert_eq!(c.fresh().unwrap(), None, "a received copy comes back");
        }

        arboard::Clipboard::new().unwrap().set_text("copied here").unwrap();
        assert_eq!(c.fresh().unwrap(), Some(Clip::Text("copied here".into())));
        assert_eq!(c.fresh().unwrap(), None, "one copy is sent twice");

        c.share_with("abc".into(), false).unwrap();
        assert!(!Clipboard::open(file.clone()).unwrap().shared_with("abc"), "the switch survives a restart");
        c.share_with("abc".into(), true).unwrap();
        assert!(Clipboard::open(file.clone()).unwrap().shared_with("abc"));
        fs::write(&file, "broken").unwrap();
        assert!(Clipboard::open(file).is_err(), "a broken file must not switch sharing back on");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn png_round_trip() {
        let png = to_png(&RGBA, 2, 1).unwrap();
        let back = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap().into_rgba8();
        assert_eq!((back.width(), back.height(), back.into_raw()), (2, 1, RGBA.to_vec()));
    }
}
