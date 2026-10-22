//! Shared mouse and keyboard: one event type, and one backend per OS.
//!
//! Every backend module offers the same items:
//! - `start(handler) -> Result<Capture, String>` captures local input on its own thread and calls
//!   `handler` for each event. The handler returns true to swallow the event here (control is on
//!   another device). It must not block, and must not drop its own `Capture`. Dropping the
//!   `Capture` stops capturing.
//! - `Injector::default()` and `inject(&mut self, InputEvent)` replay events. Dropping an
//!   `Injector` releases every key and button it still holds.
//! - `permissions()` lists what the OS requires; `request_permission()` asks for the first one
//!   that is missing.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))] // until Tasks 12-13 add Linux

use serde::Serialize;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as backend;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as backend;

#[cfg(not(any(target_os = "macos", windows)))]
mod backend {
    use super::{InputEvent, Permission};

    pub struct Capture;

    pub fn start(_: impl FnMut(InputEvent) -> bool + Send + 'static) -> Result<Capture, String> {
        Err("Sharing the mouse and keyboard isn't supported on this OS yet".into())
    }

    #[derive(Default)]
    pub struct Injector {}

    impl Injector {
        pub fn inject(&mut self, _: InputEvent) {}
    }

    pub fn permissions() -> Vec<Permission> {
        Vec::new()
    }

    pub fn request_permission() {}
}

/// One input event. Positions are global desktop points, origin at the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    /// The absolute position plus the raw motion, which keeps coming while the cursor is pinned.
    MouseMove { x: f64, y: f64, dx: f64, dy: f64 },
    Button { button: Button, down: bool },
    /// In pixels; dy > 0 scrolls up.
    Scroll { dx: i32, dy: i32 },
    /// `code` is a Linux evdev key code (input-event-codes.h): X11, Wayland and libei use it as is.
    /// Modifiers are keys too, so their state travels as key presses.
    Key { code: u16, down: bool },
}

/// In the order of the OS button numbers (0 = left).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

/// The evdev code of Esc.
pub const KEY_ESC: u16 = 1;

impl InputEvent {
    /// The same key or button pressed (`down`) or released; None for moves and scrolls.
    fn with_down(self, down: bool) -> Option<Self> {
        match self {
            Self::Key { code, .. } => Some(Self::Key { code, down }),
            Self::Button { button, .. } => Some(Self::Button { button, down }),
            _ => None,
        }
    }
}

/// Keys and buttons currently down, so none is ever left stuck.
#[derive(Default)]
struct Held(Vec<InputEvent>);

impl Held {
    /// Records a press or release. Returns true when `ev` releases something that was held.
    fn update(&mut self, ev: InputEvent) -> bool {
        let Some(press) = ev.with_down(true) else {
            return false;
        };
        if ev == press {
            if !self.0.contains(&press) {
                self.0.push(press);
            }
            return false;
        }
        let before = self.0.len();
        self.0.retain(|e| *e != press);
        self.0.len() != before
    }

    /// Release events for everything still held, which is then forgotten.
    fn release_all(&mut self) -> Vec<InputEvent> {
        self.0.drain(..).filter_map(|e| e.with_down(false)).collect()
    }
}

/// What the OS needs before mDesk can share the mouse and keyboard.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Permission {
    pub name: &'static str,
    pub granted: bool,
    pub settings_url: &'static str,
}

/// Lists the input permissions; with `request`, first asks for the next missing one.
#[tauri::command]
pub fn input_permissions(request: bool) -> Vec<Permission> {
    if request {
        backend::request_permission();
    }
    backend::permissions()
}

static TEST: Mutex<Option<backend::Capture>> = Mutex::new(None);
const TEST_LIMIT: Duration = Duration::from_secs(30);

/// Test mode: swallows local input and injects it back, with left/right mouse motion mirrored so
/// the moving cursor is visibly the injected one. Esc, `input_test_stop` or 30 seconds end it.
/// Prints event counts and the slowest injection to stdout once a second.
#[tauri::command]
pub fn input_test_start() -> Result<(), String> {
    let mut test = TEST.lock().unwrap_or_else(PoisonError::into_inner);
    *test = None;
    let mut injector = backend::Injector::default();
    let started = Instant::now();
    let (mut window, mut events, mut slowest, mut stopping) = (started, 0, Duration::ZERO, false);
    *test = Some(backend::start(move |ev| {
        if stopping {
            return false;
        }
        if ev == (InputEvent::Key { code: KEY_ESC, down: true }) || started.elapsed() > TEST_LIMIT {
            stopping = true;
            // Stopping joins this capture thread, so it has to happen on another one.
            thread::spawn(input_test_stop);
            return true;
        }
        let t = Instant::now();
        injector.inject(match ev {
            InputEvent::MouseMove { x, y, dx, dy } => InputEvent::MouseMove { x: x - 2.0 * dx, y, dx: -dx, dy },
            ev => ev,
        });
        slowest = slowest.max(t.elapsed());
        events += 1;
        if window.elapsed() >= Duration::from_secs(1) {
            println!("input test: {events} events in the last second, slowest inject {slowest:?}");
            (window, events, slowest) = (Instant::now(), 0, Duration::ZERO);
        }
        true
    })?);
    println!("input test on: left/right mouse motion is mirrored; Esc ends it");
    Ok(())
}

/// Stops test mode and releases every key and button it injected.
#[tauri::command]
pub fn input_test_stop() {
    if TEST.lock().unwrap_or_else(PoisonError::into_inner).take().is_some() {
        println!("input test off");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_tracks_presses_and_releases_everything() {
        let key = |down| InputEvent::Key { code: 30, down };
        let left = |down| InputEvent::Button { button: Button::Left, down };
        let mut held = Held::default();
        held.update(key(true));
        held.update(key(true)); // autorepeat
        held.update(left(true));
        held.update(InputEvent::Scroll { dx: 0, dy: 1 });
        assert!(held.update(left(false)));
        assert!(!held.update(left(false)), "a release of nothing held");
        held.update(left(true));
        assert_eq!(held.release_all(), vec![key(false), left(false)]);
        assert!(held.release_all().is_empty());
    }
}
