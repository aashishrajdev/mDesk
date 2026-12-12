//! Shared mouse and keyboard: one event type, and one backend per OS.
//!
//! Every backend module offers the same items:
//! - `start(handler) -> Result<Capture, String>` captures local input on its own thread and calls
//!   `handler` for each event. With `Verdict::There` and `Verdict::Back` the event is swallowed
//!   here, and `Back` also puts the cursor at that position. The handler must not block, and must
//!   not drop its own `Capture`. Dropping the `Capture` stops capturing.
//!   On Wayland events only come after the pointer pushes against an outer screen edge, and until
//!   the handler returns something else than `There`.
//! - `Injector::default()` and `inject(&mut self, InputEvent)` replay events. Dropping an
//!   `Injector` releases every key and button it still holds.
//! - `Injector::position()` is where the cursor is now, or None where the OS doesn't tell (Wayland).
//!   There, a move to NaN goes by its `dx` and `dy` instead.
//! - `Injector::text(&mut self, &str)` types text whatever the keyboard layout (on Linux: a US one).
//! - `permissions()` lists what the OS requires; `request_permission()` asks for the first one
//!   that is missing.

use mdesk_core::{Button, Held, InputEvent, Verdict};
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

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod linux_wayland;
#[cfg(target_os = "linux")]
mod linux_x11;
#[cfg(target_os = "linux")]
use linux as backend;
pub use backend::{Capture, Injector, permissions, start};

/// The evdev code of Esc.
pub const KEY_ESC: u16 = 1;

pub const KEY_ENTER: u16 = 28;
pub const KEY_SHIFT: u16 = 42;

/// The key that types `c`, and whether it takes Shift.
// shortcut: a US layout, so on others some shortcuts (all systems) and letters (Linux) come out as
// their neighbours; ask the OS for the layout when someone uses another one.
pub fn us_key(c: char) -> Option<(u16, bool)> {
    const ROWS: [(u16, &str, &str); 5] = [
        (2, "1234567890-=", "!@#$%^&*()_+"),
        (16, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (43, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
        (57, " ", ""),
    ];
    match c {
        '\n' => return Some((KEY_ENTER, false)),
        '\t' => return Some((15, false)),
        _ => {}
    }
    ROWS.iter().find_map(|(first, plain, shifted)| {
        let at = |row: &str| row.chars().position(|k| k == c).map(|i| first + i as u16);
        at(plain).map(|code| (code, false)).or_else(|| at(shifted).map(|code| (code, true)))
    })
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
    permissions()
}

static TEST: Mutex<Option<Capture>> = Mutex::new(None);
const TEST_LIMIT: Duration = Duration::from_secs(30);

/// Test mode: swallows local input and injects it back, with left/right mouse motion mirrored so
/// the moving cursor is visibly the injected one. Esc, `input_test_stop` or 30 seconds end it.
/// Prints event counts and the slowest injection to stdout once a second.
#[tauri::command]
pub fn input_test_start() -> Result<(), String> {
    let mut test = TEST.lock().unwrap_or_else(PoisonError::into_inner);
    *test = None;
    let mut injector = Injector::default();
    let started = Instant::now();
    let (mut window, mut events, mut slowest, mut stopping) = (started, 0, Duration::ZERO, false);
    *test = Some(start(move |ev| {
        if stopping {
            return Verdict::Here;
        }
        if ev == (InputEvent::Key { code: KEY_ESC, down: true }) || started.elapsed() > TEST_LIMIT {
            stopping = true;
            // Stopping joins this capture thread, so it has to happen on another one.
            thread::spawn(input_test_stop);
            return Verdict::There;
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
        Verdict::There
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
    use super::us_key;

    #[test]
    fn finds_the_key_of_a_character() {
        for (c, key) in [('a', (30, false)), ('A', (30, true)), ('z', (44, false)), ('?', (53, true)), ('0', (11, false))] {
            assert_eq!(us_key(c), Some(key), "{c}");
        }
        assert_eq!((us_key(' '), us_key('`'), us_key('é')), (Some((57, false)), Some((41, false)), None));
    }
}
