//! A phone or tablet as an extra screen: it asks for one of its own size, and touches what it shows.

#[cfg_attr(target_os = "macos", path = "mac.rs")]
#[cfg_attr(not(target_os = "macos"), path = "none.rs")]
mod system;

use std::{
    collections::HashMap,
    sync::{Mutex, mpsc},
    thread,
};

use mdesk_core::{Act, Event, Message, Node, Screen};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::sharing::lock;
use system::Extra;

/// A device, the screen it wants, how many pictures a second, and whether it plays the sound. Without a size,
/// the screen goes away.
type Job = (String, Option<(u16, u16)>, u8, bool);

pub struct Extras {
    /// By device.
    on: Mutex<HashMap<String, Extra>>,
    /// Adding a screen takes a moment, so a thread does it, in the order that it was asked for.
    jobs: mpsc::Sender<Job>,
}

pub fn start(app: &AppHandle, node: &Node) {
    let (jobs, queue) = mpsc::channel();
    app.manage(Extras { on: Mutex::default(), jobs });
    let (app, node) = (app.clone(), node.clone());
    thread::spawn(move || {
        for (device, size, rate, sound) in queue {
            change(&app, &node, &device, size, rate, sound);
            let _ = app.emit("net", json!({ "type": "extra", "fingerprint": device }));
        }
    });
}

fn change(app: &AppHandle, node: &Node, device: &str, size: Option<(u16, u16)>, rate: u8, sound: bool) {
    let extras = app.state::<Extras>();
    let size = size.map(fitting);
    let hear = |extra: &Extra| {
        if extra.has_sound() != sound {
            extra.play_on(if sound { node.share_sound(device).ok() } else { None });
        }
    };
    if let (Some(size), Some(extra)) = (size, lock(&extras.on).get(device))
        && extra.size() == size
    {
        hear(extra);
        return extra.refresh();
    }
    // Let go of outside the lock, which fingers on another device wait for.
    let old = lock(&extras.on).remove(device);
    drop(old);
    let Some(size) = size else { return };
    let Some(peer) = node.peers().into_iter().find(|p| p.fingerprint == device) else { return };
    let Ok(screen) = node.share_screen(device) else { return };
    let (jobs, gone) = (extras.jobs.clone(), device.to_owned());
    let ended = move || _ = jobs.send((gone.clone(), None, 0, false));
    // The same number each time, so that the system remembers where the user put this screen.
    let serial = u32::from_str_radix(&device[..8], 16).unwrap_or(1);
    match Extra::start(&peer.name, serial, size, rate.clamp(30, 120), screen, ended) {
        Ok(extra) => {
            hear(&extra);
            lock(&extras.on).insert(device.to_owned(), extra);
        }
        Err(why) => tell(node, device, why),
    }
}

/// What every encoder takes: even, not tiny, and not more than 4096.
fn fitting((width, height): (u16, u16)) -> (u16, u16) {
    (width.clamp(640, 4096) & !1, height.clamp(640, 4096) & !1)
}

fn tell(node: &Node, device: &str, why: String) {
    let (node, device) = (node.clone(), device.to_owned());
    tauri::async_runtime::spawn(async move { _ = node.send(&device, &Message::NoScreen(why)).await });
}

/// Returns false for events that others want, too.
pub fn on_event(app: &AppHandle, node: &Node, e: &Event) -> bool {
    let extras = app.state::<Extras>();
    // Another computer has screens of its own.
    let handheld = |from: &String| node.peers().iter().any(|p| p.fingerprint == *from && p.kind.is_handheld());
    match e {
        Event::Message { from, message: Message::Extend { size, rate, sound } } => {
            if handheld(from) {
                let _ = extras.jobs.send((from.clone(), *size, *rate, *sound));
            }
            true
        }
        Event::Connected(from) => {
            if handheld(from) {
                thread::spawn(system::warm);
            }
            false
        }
        Event::Disconnected(from) | Event::Unpaired(from) => {
            let _ = extras.jobs.send((from.clone(), None, 0, false));
            false
        }
        _ => false,
    }
}

impl Extras {
    pub fn has(&self, device: &str) -> bool {
        lock(&self.on).contains_key(device)
    }

    /// Turns places on the device's screen into places on this computer's desktop.
    pub fn place(&self, device: &str, acts: &mut Vec<Act>) {
        let screen = lock(&self.on).get(device).map(Extra::bounds);
        place(screen, acts);
    }
}

fn place(screen: Option<Screen>, acts: &mut Vec<Act>) {
    acts.retain_mut(|act| {
        let Act::At(x, y) = act else { return true };
        // Too late: the screen is gone already.
        let Some(s) = screen else { return false };
        // The last point is still on it.
        *x = s.x + x.clamp(0.0, 1.0) * (s.width - 1.0);
        *y = s.y + y.clamp(0.0, 1.0) * (s.height - 1.0);
        true
    });
}

/// Takes the screen away from a device, which hears why.
#[tauri::command]
pub fn stop_extra(net: State<crate::net::Net>, extras: State<Extras>, fingerprint: String) -> Result<(), String> {
    tell(net.node()?, &fingerprint, "Stopped on the computer.".into());
    extras.jobs.send((fingerprint, None, 0, false)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use mdesk_core::Button;

    use super::*;

    #[test]
    fn touches_land_on_the_extra_screen() {
        let screen = Screen { x: -1180.0, y: 100.0, width: 1180.0, height: 820.0 };
        let mut acts = vec![Act::At(0.0, 0.0), Act::Down(Button::Left), Act::At(1.0, 0.5), Act::At(9.0, f64::NEG_INFINITY)];
        place(Some(screen), &mut acts);
        assert_eq!(acts, [Act::At(-1180.0, 100.0), Act::Down(Button::Left), Act::At(-1.0, 509.5), Act::At(-1.0, 100.0)]);
        place(None, &mut acts);
        assert_eq!(acts, [Act::Down(Button::Left)]);
    }

    #[test]
    fn odd_sizes_are_made_to_fit() {
        assert_eq!(fitting((2360, 1640)), (2360, 1640));
        assert_eq!(fitting((1179, 0)), (1178, 640));
        assert_eq!(fitting((u16::MAX, 2557)), (4096, 2556));
    }
}
