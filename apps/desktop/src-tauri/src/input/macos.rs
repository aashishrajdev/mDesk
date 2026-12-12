//! macOS: a CGEventTap captures (and can swallow) local input; CGEventPost injects.

use super::{Button, Held, InputEvent, KEY_ENTER, Permission, Verdict};
use core_foundation::base::{Boolean, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::runloop::{CFRunLoop, CFRunLoopRunResult, kCFRunLoopDefaultMode};
use core_foundation::string::CFString;
use core_graphics::display::CGDisplay;
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventType, CGMouseButton, CallbackResult, EventField, ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const ACCESSIBILITY_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
const INPUT_MONITORING_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent";

/// Tags the events we post, so our own tap lets them through instead of capturing them.
const MARK: i64 = 0x006d_4465_736b; // "mDesk"
const CAPS_LOCK_VK: i64 = 0x39;
const KEY_CAPSLOCK: u16 = 58;
// shortcut: fixed at the macOS default; read the user's double-click speed if someone changes it.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    safe fn AXIsProcessTrusted() -> Boolean;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> Boolean;
    safe fn CGPreflightListenEventAccess() -> bool;
    safe fn CGRequestListenEventAccess() -> bool;
}

pub fn permissions() -> Vec<Permission> {
    vec![
        Permission {
            name: "Accessibility",
            granted: AXIsProcessTrusted() != 0,
            settings_url: ACCESSIBILITY_URL,
        },
        Permission {
            name: "Input Monitoring",
            granted: CGPreflightListenEventAccess(),
            settings_url: INPUT_MONITORING_URL,
        },
    ]
}

/// Asks for the first missing permission, which also lists mDesk in its Settings pane, and opens
/// that pane.
pub fn request_permission() {
    let url = if AXIsProcessTrusted() == 0 {
        // The key is the value of kAXTrustedCheckOptionPrompt.
        let prompt = CFDictionary::from_CFType_pairs(&[(
            CFString::from_static_string("AXTrustedCheckOptionPrompt"),
            CFBoolean::true_value(),
        )]);
        unsafe { AXIsProcessTrustedWithOptions(prompt.as_concrete_TypeRef()) };
        ACCESSIBILITY_URL
    } else if !CGPreflightListenEventAccess() {
        CGRequestListenEventAccess();
        INPUT_MONITORING_URL
    } else {
        return;
    };
    // The system prompt shows only once per app; the pane works every time.
    let _ = std::process::Command::new("open").arg(url).status();
}

/// Captures local input until dropped.
pub struct Capture {
    run_loop: CFRunLoop,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.run_loop.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn start(handler: impl FnMut(InputEvent) -> Verdict + Send + 'static) -> Result<Capture, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready, started) = mpsc::channel();
    let thread = thread::spawn({
        let stop = stop.clone();
        move || run_tap(handler, &stop, ready)
    });
    match started.recv() {
        Ok(run_loop) => Ok(Capture { run_loop, stop, thread: Some(thread) }),
        Err(_) => {
            let _ = thread.join();
            Err("Can't capture input. In System Settings > Privacy & Security, allow mDesk under Accessibility (Device Control and Data Access on macOS 27) and under Input Monitoring. Is it on already? Remove it with the minus button and add it again, because macOS asks again after an update.".into())
        }
    }
}

fn run_tap(
    handler: impl FnMut(InputEvent) -> Verdict + Send + 'static,
    stop: &AtomicBool,
    ready: mpsc::Sender<CFRunLoop>,
) {
    use CGEventType::*;
    let state = RefCell::new(Tap { handler, swallowing: false, local: Held::default(), last_pos: cursor_pos() });
    let Ok(tap) = CGEventTap::new(
        CGEventTapLocation::HID,
        CGEventTapPlacement::HeadInsertEventTap,
        CGEventTapOptions::Default, // an active tap, so it can swallow events
        vec![
            MouseMoved, LeftMouseDragged, RightMouseDragged, OtherMouseDragged, LeftMouseDown,
            LeftMouseUp, RightMouseDown, RightMouseUp, OtherMouseDown, OtherMouseUp, ScrollWheel,
            KeyDown, KeyUp, FlagsChanged,
        ],
        move |_, ty, e| state.borrow_mut().on_event(ty, e),
    ) else {
        return;
    };
    let Ok(source) = tap.mach_port().create_runloop_source(0) else {
        return;
    };
    let mode = unsafe { kCFRunLoopDefaultMode };
    let run_loop = CFRunLoop::get_current();
    run_loop.add_source(&source, mode);
    if ready.send(run_loop).is_err() {
        return;
    }
    while !stop.load(Ordering::Relaxed) {
        // Enabling here also turns the tap back on after the OS disabled it (see on_event).
        tap.enable();
        // The timeout covers a stop() that lands just before the loop starts running.
        if let CFRunLoopRunResult::Finished = CFRunLoop::run_in_mode(mode, Duration::from_secs(1), false) {
            break;
        }
    }
}

struct Tap<F> {
    handler: F,
    swallowing: bool,
    /// Presses that reached this computer, so their releases do too.
    local: Held,
    /// Where the cursor was after the last event this computer got.
    last_pos: CGPoint,
}

impl<F: FnMut(InputEvent) -> Verdict> Tap<F> {
    fn on_event(&mut self, ty: CGEventType, e: &CGEvent) -> CallbackResult {
        use CGEventType::*;
        if let TapDisabledByTimeout | TapDisabledByUserInput = ty {
            CFRunLoop::get_current().stop(); // the capture loop re-enables the tap
            return CallbackResult::Keep;
        }
        let keep = if e.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA) == MARK {
            true
        } else if let Some(ev) = from_cg(ty, e) {
            let keep = self.deliver(ev);
            // Caps Lock sends one FlagsChanged per press, so the release is implied.
            if let FlagsChanged = ty
                && ev == (InputEvent::Key { code: KEY_CAPSLOCK, down: true })
            {
                self.deliver(InputEvent::Key { code: KEY_CAPSLOCK, down: false });
            }
            keep
        } else {
            !self.swallowing
        };
        if keep {
            self.last_pos = e.location();
            return CallbackResult::Keep;
        }
        if let MouseMoved | LeftMouseDragged | RightMouseDragged | OtherMouseDragged = ty {
            // The window server moves the cursor before taps see the event, so put it back.
            warp(self.last_pos);
        }
        CallbackResult::Drop
    }

    /// Hands `ev` to the handler; returns whether this computer should still get it.
    fn deliver(&mut self, ev: InputEvent) -> bool {
        let verdict = (self.handler)(ev);
        self.swallowing = verdict == Verdict::There;
        match verdict {
            Verdict::Here => {
                self.local.update(ev);
                return true;
            }
            Verdict::There => {}
            Verdict::Back(x, y) => {
                self.last_pos = CGPoint::new(x, y);
                warp(self.last_pos);
            }
        }
        // A release whose press went to this computer must reach it too, or the key sticks here.
        ev.with_down(false) == Some(ev) && self.local.update(ev)
    }
}

fn warp(to: CGPoint) {
    let _ = CGDisplay::warp_mouse_cursor_position(to);
    // Cancels the short freeze of local input that follows a warp.
    let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(true);
}

/// Index = macOS button number.
const BUTTONS: [Button; 5] = [Button::Left, Button::Right, Button::Middle, Button::Back, Button::Forward];

fn from_cg(ty: CGEventType, e: &CGEvent) -> Option<InputEvent> {
    use CGEventType::*;
    let field = |f| e.get_integer_value_field(f);
    let vk = field(EventField::KEYBOARD_EVENT_KEYCODE);
    let key = |down| Some(InputEvent::Key { code: to_evdev(vk as u16)?, down });
    match ty {
        MouseMoved | LeftMouseDragged | RightMouseDragged | OtherMouseDragged => {
            let p = e.location();
            Some(InputEvent::MouseMove {
                x: p.x,
                y: p.y,
                dx: e.get_double_value_field(EventField::MOUSE_EVENT_DELTA_X),
                dy: e.get_double_value_field(EventField::MOUSE_EVENT_DELTA_Y),
            })
        }
        LeftMouseDown | RightMouseDown | OtherMouseDown | LeftMouseUp | RightMouseUp | OtherMouseUp => {
            Some(InputEvent::Button {
                button: *BUTTONS.get(field(EventField::MOUSE_EVENT_BUTTON_NUMBER) as usize)?,
                down: matches!(ty, LeftMouseDown | RightMouseDown | OtherMouseDown),
            })
        }
        ScrollWheel => Some(InputEvent::Scroll {
            dx: field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2) as i32,
            dy: field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1) as i32,
        }),
        KeyDown => key(true),
        KeyUp => key(false),
        // Left and right modifiers share one flag; the device bit tells which key changed.
        FlagsChanged => key(
            vk == CAPS_LOCK_VK
                || MODIFIERS.iter().any(|m| i64::from(m.0) == vk && e.get_flags().bits() & m.2 != 0),
        ),
        _ => None,
    }
}

/// Posts events as if they came from this computer's own mouse and keyboard.
#[derive(Default)]
pub struct Injector {
    held: Held,
    last_press: Option<(Button, Instant)>,
    clicks: i64,
}

impl Injector {
    pub fn inject(&mut self, ev: InputEvent) {
        let repeat = self.held.0.contains(&ev);
        self.held.update(ev);
        let _ = self.post(ev, repeat);
    }

    pub fn position(&self) -> Option<(f64, f64)> {
        let at = cursor_pos();
        Some((at.x, at.y))
    }

    pub fn text(&mut self, text: &str) {
        for c in text.chars() {
            if c == '\n' {
                // As the key, because apps tell it from a line break that is typed as text.
                self.inject(InputEvent::Key { code: KEY_ENTER, down: true });
                self.inject(InputEvent::Key { code: KEY_ENTER, down: false });
                continue;
            }
            for down in [true, false] {
                let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
                let Ok(e) = source.and_then(|s| CGEvent::new_keyboard_event(s, 0, down)) else { return };
                e.set_string(c.encode_utf8(&mut [0; 4]));
                e.set_flags(CGEventFlags::CGEventFlagNull);
                e.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, MARK);
                e.post(CGEventTapLocation::HID);
            }
        }
    }

    fn post(&mut self, ev: InputEvent, repeat: bool) -> Result<(), ()> {
        use CGEventType::*;
        let source = || CGEventSource::new(CGEventSourceStateID::HIDSystemState);
        let e = match ev {
            InputEvent::MouseMove { x, y, dx, dy } => {
                // Moves with a button down must be drags, or apps never see the drag.
                let button = self.held.0.iter().find_map(|k| match k {
                    InputEvent::Button { button, .. } => Some(*button),
                    _ => None,
                });
                let ty = match button {
                    None => MouseMoved,
                    Some(b) => [LeftMouseDragged, RightMouseDragged, OtherMouseDragged][(b as usize).min(2)],
                };
                let e = mouse_event(source()?, ty, CGPoint::new(x, y), button.unwrap_or(Button::Left))?;
                e.set_double_value_field(EventField::MOUSE_EVENT_DELTA_X, dx);
                e.set_double_value_field(EventField::MOUSE_EVENT_DELTA_Y, dy);
                e
            }
            InputEvent::Button { button, down } => {
                if down {
                    let again = self.last_press.is_some_and(|(b, t)| b == button && t.elapsed() < DOUBLE_CLICK);
                    self.clicks = if again { self.clicks + 1 } else { 1 };
                    self.last_press = Some((button, Instant::now()));
                }
                let i = (button as usize).min(2);
                let ty = if down {
                    [LeftMouseDown, RightMouseDown, OtherMouseDown][i]
                } else {
                    [LeftMouseUp, RightMouseUp, OtherMouseUp][i]
                };
                let e = mouse_event(source()?, ty, cursor_pos(), button)?;
                // Apps count double clicks from this field, not from timing.
                e.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, self.clicks);
                e
            }
            InputEvent::Scroll { dx, dy } => {
                CGEvent::new_scroll_event(source()?, ScrollEventUnit::PIXEL, 2, dy, dx, 0)?
            }
            InputEvent::Key { code, down } => {
                let e = CGEvent::new_keyboard_event(source()?, to_mac(code).ok_or(())?, down)?;
                e.set_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT, repeat.into());
                e
            }
        };
        // Injected modifier presses don't reliably reach later events, so stamp them on each one.
        let keep = CGEventFlags::CGEventFlagAlphaShift
            | CGEventFlags::CGEventFlagNumericPad
            | CGEventFlags::CGEventFlagSecondaryFn;
        e.set_flags((e.get_flags() & keep) | modifier_flags(&self.held));
        e.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, MARK);
        e.post(CGEventTapLocation::HID);
        Ok(())
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        for ev in self.held.release_all() {
            self.inject(ev);
        }
    }
}

fn mouse_event(source: CGEventSource, ty: CGEventType, at: CGPoint, button: Button) -> Result<CGEvent, ()> {
    // CGMouseButton only names three buttons; the number field names them all.
    let e = CGEvent::new_mouse_event(source, ty, at, CGMouseButton::Center)?;
    e.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, button as i64);
    Ok(e)
}

fn cursor_pos() -> CGPoint {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .and_then(CGEvent::new)
        .map_or(CGPoint::new(0.0, 0.0), |e| e.location())
}

/// (virtual key, flag, device bit that tells left from right).
const MODIFIERS: [(u16, CGEventFlags, u64); 9] = [
    (0x38, CGEventFlags::CGEventFlagShift, 0x02),
    (0x3C, CGEventFlags::CGEventFlagShift, 0x04),
    (0x3B, CGEventFlags::CGEventFlagControl, 0x01),
    (0x3E, CGEventFlags::CGEventFlagControl, 0x2000),
    (0x3A, CGEventFlags::CGEventFlagAlternate, 0x20),
    (0x3D, CGEventFlags::CGEventFlagAlternate, 0x40),
    (0x37, CGEventFlags::CGEventFlagCommand, 0x08),
    (0x36, CGEventFlags::CGEventFlagCommand, 0x10),
    (0x3F, CGEventFlags::CGEventFlagSecondaryFn, 0x80_0000), // fn: one key, its flag is its bit
];

fn modifier_flags(held: &Held) -> CGEventFlags {
    let bits = held
        .0
        .iter()
        .filter_map(|k| match k {
            InputEvent::Key { code, .. } => to_mac(*code),
            _ => None,
        })
        .filter_map(|vk| MODIFIERS.iter().find(|m| m.0 == vk))
        .fold(0, |bits, m| bits | m.1.bits() | m.2);
    CGEventFlags::from_bits_retain(bits)
}

fn to_evdev(vk: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.0 == vk).map(|k| k.1)
}

fn to_mac(code: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.1 == code).map(|k| k.0)
}

/// (macOS virtual key, evdev code), by physical key position.
#[rustfmt::skip]
const KEYS: &[(u16, u16)] = &[
    (0x00, 30), (0x01, 31), (0x02, 32), (0x03, 33), (0x04, 35), (0x05, 34), // A S D F H G
    (0x06, 44), (0x07, 45), (0x08, 46), (0x09, 47), (0x0A, 86), (0x0B, 48), // Z X C V ISO§ B
    (0x0C, 16), (0x0D, 17), (0x0E, 18), (0x0F, 19), (0x10, 21), (0x11, 20), // Q W E R Y T
    (0x12, 2), (0x13, 3), (0x14, 4), (0x15, 5), (0x16, 7), (0x17, 6),       // 1 2 3 4 6 5
    (0x18, 13), (0x19, 10), (0x1A, 8), (0x1B, 12), (0x1C, 9), (0x1D, 11),   // = 9 7 - 8 0
    (0x1E, 27), (0x1F, 24), (0x20, 22), (0x21, 26), (0x22, 23), (0x23, 25), // ] O U [ I P
    (0x24, 28), (0x25, 38), (0x26, 36), (0x27, 40), (0x28, 37), (0x29, 39), // Return L J ' K ;
    (0x2A, 43), (0x2B, 51), (0x2C, 53), (0x2D, 49), (0x2E, 50), (0x2F, 52), // \ , / N M .
    (0x30, 15), (0x31, 57), (0x32, 41), (0x33, 14), (0x35, 1),              // Tab Space ` Delete Esc
    (0x36, 126), (0x37, 125), (0x38, 42), (0x39, 58), (0x3A, 56),           // RCmd Cmd Shift Caps Option
    (0x3B, 29), (0x3C, 54), (0x3D, 100), (0x3E, 97), (0x3F, 464),           // Ctrl RShift ROption RCtrl fn
    (0x40, 187), (0x41, 83), (0x43, 55), (0x45, 78), (0x47, 69),            // F17 KP. KP* KP+ Clear=NumLock
    (0x48, 115), (0x49, 114), (0x4A, 113), (0x4B, 98), (0x4C, 96),          // VolUp VolDown Mute KP/ KPEnter
    (0x4E, 74), (0x4F, 188), (0x50, 189), (0x51, 117), (0x52, 82),          // KP- F18 F19 KP= KP0
    (0x53, 79), (0x54, 80), (0x55, 81), (0x56, 75), (0x57, 76), (0x58, 77), // KP1-6
    (0x59, 71), (0x5A, 190), (0x5B, 72), (0x5C, 73),                        // KP7 F20 KP8 KP9
    (0x5D, 124), (0x5E, 89), (0x5F, 95), (0x66, 123), (0x68, 122),          // JIS Yen _ KP, Eisu Kana
    (0x60, 63), (0x61, 64), (0x62, 65), (0x63, 61), (0x64, 66), (0x65, 67), // F5 F6 F7 F3 F8 F9
    (0x67, 87), (0x69, 183), (0x6A, 186), (0x6B, 184), (0x6D, 68),          // F11 F13 F16 F14 F10
    (0x6E, 127), (0x6F, 88), (0x71, 185), (0x72, 110), (0x73, 102),         // Menu F12 F15 Help=Insert Home
    (0x74, 104), (0x75, 111), (0x76, 62), (0x77, 107), (0x78, 60),          // PgUp FwdDelete F4 End F2
    (0x79, 109), (0x7A, 59), (0x7B, 105), (0x7C, 106), (0x7D, 108), (0x7E, 103), // PgDn F1 ← → ↓ ↑
];

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> CGEventSource {
        CGEventSource::new(CGEventSourceStateID::Private).unwrap()
    }

    #[test]
    fn keymap_is_one_to_one() {
        for (i, &(vk, code)) in KEYS.iter().enumerate() {
            assert!(!KEYS[i + 1..].iter().any(|k| k.0 == vk || k.1 == code), "duplicate {vk:#x}/{code}");
            assert_eq!((to_evdev(vk), to_mac(code)), (Some(code), Some(vk)));
        }
        assert_eq!(to_evdev(0x00), Some(30)); // A
        assert_eq!(to_evdev(0x24), Some(28)); // Return
        assert_eq!(to_mac(125), Some(0x37)); // left Meta = Command
        assert_eq!(to_mac(99), None); // SysRq has no Mac key
    }

    #[test]
    fn converts_keys_and_modifiers() {
        let a = CGEvent::new_keyboard_event(source(), 0x00, true).unwrap();
        assert_eq!(from_cg(CGEventType::KeyDown, &a), Some(InputEvent::Key { code: 30, down: true }));
        assert_eq!(from_cg(CGEventType::KeyUp, &a), Some(InputEvent::Key { code: 30, down: false }));

        let rshift = CGEvent::new_keyboard_event(source(), 0x3C, true).unwrap();
        rshift.set_flags(CGEventFlags::CGEventFlagShift | CGEventFlags::from_bits_retain(0x04));
        assert_eq!(from_cg(CGEventType::FlagsChanged, &rshift), Some(InputEvent::Key { code: 54, down: true }));
        // Left shift still held, right one released: the shared flag stays, the device bit goes.
        rshift.set_flags(CGEventFlags::CGEventFlagShift | CGEventFlags::from_bits_retain(0x02));
        assert_eq!(from_cg(CGEventType::FlagsChanged, &rshift), Some(InputEvent::Key { code: 54, down: false }));

        let caps = CGEvent::new_keyboard_event(source(), 0x39, true).unwrap();
        caps.set_flags(CGEventFlags::empty());
        assert_eq!(from_cg(CGEventType::FlagsChanged, &caps), Some(InputEvent::Key { code: KEY_CAPSLOCK, down: true }));
    }

    #[test]
    fn converts_mouse() {
        let at = CGPoint::new(100.0, 200.0);
        let moved = CGEvent::new_mouse_event(source(), CGEventType::MouseMoved, at, CGMouseButton::Left).unwrap();
        moved.set_double_value_field(EventField::MOUSE_EVENT_DELTA_X, 3.0);
        moved.set_double_value_field(EventField::MOUSE_EVENT_DELTA_Y, -4.0);
        assert_eq!(
            from_cg(CGEventType::MouseMoved, &moved),
            Some(InputEvent::MouseMove { x: 100.0, y: 200.0, dx: 3.0, dy: -4.0 })
        );

        let right = CGEvent::new_mouse_event(source(), CGEventType::RightMouseDown, at, CGMouseButton::Right).unwrap();
        assert_eq!(
            from_cg(CGEventType::RightMouseDown, &right),
            Some(InputEvent::Button { button: Button::Right, down: true })
        );
        let back = mouse_event(source(), CGEventType::OtherMouseUp, at, Button::Back).unwrap();
        assert_eq!(
            from_cg(CGEventType::OtherMouseUp, &back),
            Some(InputEvent::Button { button: Button::Back, down: false })
        );

        let scroll = CGEvent::new_scroll_event(source(), ScrollEventUnit::PIXEL, 2, 5, -3, 0).unwrap();
        assert_eq!(from_cg(CGEventType::ScrollWheel, &scroll), Some(InputEvent::Scroll { dx: -3, dy: 5 }));
    }

    #[test]
    fn held_modifiers_become_flags() {
        let mut held = Held::default();
        held.update(InputEvent::Key { code: 54, down: true }); // right shift
        held.update(InputEvent::Key { code: 125, down: true }); // left command
        held.update(InputEvent::Key { code: 30, down: true }); // A
        let expected = CGEventFlags::CGEventFlagShift.bits() | 0x04 | CGEventFlags::CGEventFlagCommand.bits() | 0x08;
        assert_eq!(modifier_flags(&held).bits(), expected);
    }

    #[test]
    fn permission_check_does_not_prompt_or_crash() {
        let p = permissions();
        assert_eq!(p.iter().map(|p| p.name).collect::<Vec<_>>(), ["Accessibility", "Input Monitoring"]);
        assert!(p.iter().all(|p| p.settings_url.starts_with("x-apple.systempreferences:")));
    }

    #[test]
    fn releases_of_local_presses_are_never_swallowed() {
        let remote = std::rc::Rc::new(std::cell::Cell::new(false));
        let on_remote = remote.clone();
        let mut tap = Tap {
            handler: move |_| if on_remote.get() { Verdict::There } else { Verdict::Here },
            swallowing: false,
            local: Held::default(),
            last_pos: CGPoint::new(0.0, 0.0),
        };
        let a = |down| InputEvent::Key { code: 30, down };
        let b = |down| InputEvent::Key { code: 48, down };
        assert!(tap.deliver(a(true)));
        remote.set(true); // control moves to another device while A is held
        assert!(!tap.deliver(b(true)));
        assert!(tap.deliver(a(false)), "A went down here, so its release must reach here");
        assert!(!tap.deliver(b(false)));
    }

    #[test]
    fn capture_fails_or_stops_cleanly() {
        // Without Accessibility the tap can't be created; with it, a pass-through tap must stop.
        match start(|_| Verdict::Here) {
            Ok(capture) => drop(capture),
            Err(e) => assert!(e.contains("Accessibility")),
        }
    }
}
