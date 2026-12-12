//! Windows: low-level hooks capture (and can swallow) local input; SendInput injects.

use super::{Button, Held, InputEvent, KEY_ENTER, Permission, Verdict};
use std::cell::RefCell;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_SWITCHDESKTOP, OpenInputDesktop,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP,
    MOUSEINPUT, SendInput, VIRTUAL_KEY, VK_PACKET,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, GetPhysicalCursorPos, GetSystemMetrics, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SYSTEM_METRICS_INDEX, SetPhysicalCursorPos, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
};

/// Tags the events we send, so our own hooks let them through instead of capturing them.
const MARK: usize = 0x6d44_6573; // "mDes"
/// A wheel notch (120) scrolls 3 lines of 10 px, as on macOS.
const WHEEL_PER_PIXEL: i32 = 4;
/// How often the capture thread checks that the input still comes to this desktop.
const DESKTOP_CHECK_MS: u32 = 250;

/// Windows asks no permission to capture or inject input. It does keep a normal app away from
/// elevated (admin) windows: injected input doesn't reach them, and the hooks likely miss what is
/// typed into them, unless mDesk runs elevated too or as a signed UIAccess app.
pub fn permissions() -> Vec<Permission> {
    Vec::new()
}

pub fn request_permission() {}

/// Captures local input until dropped.
pub struct Capture {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        // The thread made its message queue before start() returned, so this can't get lost.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn start(handler: impl FnMut(InputEvent) -> Verdict + Send + 'static) -> Result<Capture, String> {
    let (ready, started) = mpsc::channel();
    let thread = thread::spawn(move || run_hooks(Box::new(handler), ready));
    match started.recv().unwrap_or_else(|_| Err("the capture thread stopped".into())) {
        Ok(thread_id) => Ok(Capture { thread_id, thread: Some(thread) }),
        Err(e) => {
            let _ = thread.join();
            Err(format!("Can't capture input: {e}"))
        }
    }
}

type Handler = Box<dyn FnMut(InputEvent) -> Verdict>;

thread_local! {
    /// The hooks' state: their callbacks run on the thread that set them, and take no context.
    static TAP: RefCell<Option<Tap<Handler>>> = const { RefCell::new(None) };
}

fn run_hooks(handler: Handler, ready: mpsc::Sender<Result<u32, String>>) {
    TAP.set(Some(Tap { handler, swallowing: false, local: Held::default(), pressed: Held::default() }));
    let mut msg = MSG::default();
    let hooks = unsafe {
        // Makes this thread's message queue, which Capture posts WM_QUIT to.
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        [
            SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0),
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), None, 0),
        ]
    };
    let hooked = match &hooks {
        [Ok(_), Ok(_)] => Ok(unsafe { GetCurrentThreadId() }),
        [Err(e), _] | [_, Err(e)] => Err(e.message()),
    };
    let ok = hooked.is_ok();
    if ready.send(hooked).is_ok() && ok {
        unsafe { SetTimer(None, 0, DESKTOP_CHECK_MS, None) };
        // The hooks run inside GetMessageW. It returns 0 for WM_QUIT and -1 on error.
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            if msg.message == WM_TIMER && !input_desktop_is_ours() {
                TAP.with_borrow_mut(|tap| {
                    if let Some(tap) = tap {
                        tap.release_all();
                    }
                });
            }
        }
    }
    for hook in hooks.into_iter().flatten() {
        let _ = unsafe { UnhookWindowsHookEx(hook) };
    }
    if let Some(mut tap) = TAP.take() {
        tap.release_all();
    }
}

/// False while another desktop takes the input: the lock screen, Ctrl+Alt+Del or a UAC prompt.
/// The hooks see nothing there, not even the releases of keys held when it came up.
fn input_desktop_is_ours() -> bool {
    match unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_SWITCHDESKTOP) } {
        Ok(desktop) => {
            let _ = unsafe { CloseDesktop(desktop) };
            true
        }
        Err(_) => false,
    }
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: with code >= 0, lparam points at the event.
        let m = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let ours = m.flags & LLMHF_INJECTED != 0 && m.dwExtraInfo == MARK;
        // The cursor hasn't moved yet, so its position is the previous one.
        if !ours && swallowed(from_mouse(wparam.0 as u32, m, cursor_pos().unwrap_or(m.pt))) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: with code >= 0, lparam points at the event.
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let ours = k.flags.contains(LLKHF_INJECTED) && k.dwExtraInfo == MARK;
        if !ours && swallowed(from_key(k)) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Hands a hook event to the tap; returns true when this computer must not get it.
fn swallowed(ev: Option<InputEvent>) -> bool {
    // Busy means the handler re-entered the hooks; let those events through.
    TAP.with(|tap| match tap.try_borrow_mut().as_deref_mut() {
        Ok(Some(tap)) => match ev {
            Some(ev) => !tap.deliver(ev),
            None => tap.swallowing, // keys and messages mDesk doesn't share
        },
        _ => false,
    })
}

struct Tap<F> {
    handler: F,
    swallowing: bool,
    /// Presses that reached this computer, so their releases do too.
    local: Held,
    /// Every press the hooks saw, to release if the hooks can't see its release.
    pressed: Held,
}

impl<F: FnMut(InputEvent) -> Verdict> Tap<F> {
    /// Hands `ev` to the handler; returns whether this computer should still get it.
    fn deliver(&mut self, ev: InputEvent) -> bool {
        self.pressed.update(ev);
        let verdict = (self.handler)(ev);
        let was_swallowing = std::mem::replace(&mut self.swallowing, verdict == Verdict::There);
        match verdict {
            Verdict::Here => {
                self.local.update(ev);
                return true;
            }
            // Windows reports no motion past an edge, so the cursor waits far from all of them.
            Verdict::There if !was_swallowing => {
                let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
                warp(width / 2, height / 2); // of the main screen, which starts at 0, 0
            }
            Verdict::There => {}
            Verdict::Back(x, y) => warp(x.round() as i32, y.round() as i32),
        }
        // A release whose press went to this computer must reach it too, or the key sticks here.
        ev.with_down(false) == Some(ev) && self.local.update(ev)
    }

    /// Hands the handler a release for every key and button still down.
    fn release_all(&mut self) {
        for ev in self.pressed.release_all() {
            self.deliver(ev);
        }
    }
}

/// `prev` is where the cursor was before this event.
fn from_mouse(msg: u32, m: &MSLLHOOKSTRUCT, prev: POINT) -> Option<InputEvent> {
    let data = (m.mouseData >> 16) as i16 as i32; // the wheel delta or X button number
    let button = |button, down| Some(InputEvent::Button { button, down });
    match msg {
        WM_MOUSEMOVE => Some(InputEvent::MouseMove {
            x: m.pt.x.into(),
            y: m.pt.y.into(),
            dx: (m.pt.x - prev.x).into(),
            dy: (m.pt.y - prev.y).into(),
        }),
        WM_LBUTTONDOWN | WM_LBUTTONUP => button(Button::Left, msg == WM_LBUTTONDOWN),
        WM_RBUTTONDOWN | WM_RBUTTONUP => button(Button::Right, msg == WM_RBUTTONDOWN),
        WM_MBUTTONDOWN | WM_MBUTTONUP => button(Button::Middle, msg == WM_MBUTTONDOWN),
        WM_XBUTTONDOWN | WM_XBUTTONUP => match data as u16 {
            XBUTTON1 => button(Button::Back, msg == WM_XBUTTONDOWN),
            XBUTTON2 => button(Button::Forward, msg == WM_XBUTTONDOWN),
            _ => None,
        },
        WM_MOUSEWHEEL => Some(InputEvent::Scroll { dx: 0, dy: data / WHEEL_PER_PIXEL }),
        // Windows counts right as positive; dx > 0 scrolls left, as on macOS.
        WM_MOUSEHWHEEL => Some(InputEvent::Scroll { dx: -data / WHEEL_PER_PIXEL, dy: 0 }),
        _ => None,
    }
}

fn from_key(k: &KBDLLHOOKSTRUCT) -> Option<InputEvent> {
    // Typed text from other apps carries a character in the scan code field.
    if k.vkCode == u32::from(VK_PACKET.0) {
        return None;
    }
    // Scan codes above 0xFF are made up by Windows, such as the left Ctrl that AltGr adds (0x21D).
    let scan = (k.scanCode <= 0xFF).then_some(k.scanCode as u16)?;
    let ext = if k.flags.contains(LLKHF_EXTENDED) { 0xE000 } else { 0 };
    Some(InputEvent::Key { code: to_evdev(scan | ext)?, down: !k.flags.contains(LLKHF_UP) })
}

fn warp(x: i32, y: i32) {
    let _ = unsafe { SetPhysicalCursorPos(x, y) };
}

fn cursor_pos() -> Option<POINT> {
    let mut p = POINT::default();
    // Physical pixels, like the hook's positions, whatever this thread's DPI awareness.
    unsafe { GetPhysicalCursorPos(&mut p) }.ok().map(|_| p)
}

/// Sends events as if they came from this computer's own mouse and keyboard.
#[derive(Default)]
pub struct Injector {
    held: Held,
}

impl Injector {
    pub fn inject(&mut self, ev: InputEvent) {
        self.held.update(ev);
        unsafe { SendInput(&to_inputs(ev), size_of::<INPUT>() as i32) };
    }

    pub fn position(&self) -> Option<(f64, f64)> {
        cursor_pos().map(|p| (p.x.into(), p.y.into()))
    }

    pub fn text(&mut self, text: &str) {
        for line in text.split_inclusive('\n') {
            let typed: Vec<INPUT> = line.trim_end_matches('\n').encode_utf16().flat_map(to_unicode).collect();
            if !typed.is_empty() {
                unsafe { SendInput(&typed, size_of::<INPUT>() as i32) };
            }
            if line.ends_with('\n') {
                // As the key, because apps ignore a line break that is typed as text.
                self.inject(InputEvent::Key { code: KEY_ENTER, down: true });
                self.inject(InputEvent::Key { code: KEY_ENTER, down: false });
            }
        }
    }
}

/// Types half or all of a character, without any key.
fn to_unicode(unit: u16) -> [INPUT; 2] {
    [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|flags| {
        let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: MARK };
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
    })
}

impl Drop for Injector {
    fn drop(&mut self) {
        for ev in self.held.release_all() {
            self.inject(ev);
        }
    }
}

/// Press flag, release flag and mouseData, in Button order.
const BUTTONS: [(MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS, u32); 5] = [
    (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
    (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
    (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
    (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1 as u32),
    (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2 as u32),
];

fn to_inputs(ev: InputEvent) -> Vec<INPUT> {
    let mouse = |flags, dx, dy, data| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: data, dwFlags: flags, time: 0, dwExtraInfo: MARK },
        },
    };
    match ev {
        InputEvent::MouseMove { x, y, .. } => {
            // Absolute positions run from 0 to 65535 across the whole virtual desktop.
            let scale = |v: f64, start: SYSTEM_METRICS_INDEX, size: SYSTEM_METRICS_INDEX| {
                let (start, size) = unsafe { (GetSystemMetrics(start), GetSystemMetrics(size)) };
                ((v - f64::from(start)) * 65535.0 / f64::from((size - 1).max(1))).round() as i32
            };
            let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
            let x = scale(x, SM_XVIRTUALSCREEN, SM_CXVIRTUALSCREEN);
            vec![mouse(flags, x, scale(y, SM_YVIRTUALSCREEN, SM_CYVIRTUALSCREEN), 0)]
        }
        InputEvent::Button { button, down } => {
            let (press, release, data) = BUTTONS[button as usize];
            vec![mouse(if down { press } else { release }, 0, 0, data)]
        }
        InputEvent::Scroll { dx, dy } => [(MOUSEEVENTF_WHEEL, dy), (MOUSEEVENTF_HWHEEL, -dx)]
            .into_iter()
            .filter(|&(_, d)| d != 0)
            .map(|(flag, d)| mouse(flag, 0, 0, (d * WHEEL_PER_PIXEL) as u32))
            .collect(),
        InputEvent::Key { code, down } => {
            let Some(scan) = to_win(code) else { return Vec::new() };
            // Scan codes, so the keyboard layout of the app in front applies.
            let mut flags = KEYEVENTF_SCANCODE;
            if scan > 0xFF {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !down {
                flags |= KEYEVENTF_KEYUP;
            }
            let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan & 0xFF, dwFlags: flags, time: 0, dwExtraInfo: MARK };
            vec![INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }]
        }
    }
}

/// Windows scan code (0xE0.. when extended) to evdev code.
fn to_evdev(scan: u16) -> Option<u16> {
    match scan {
        // Most scan codes are evdev codes as is. Windows reports Pause as 0x45, and Num Lock as 0xE045.
        0x01..=0x53 | 0x56..=0x58 if scan != 0x45 => Some(scan),
        _ => KEYS.iter().find(|k| k.0 == scan).map(|k| k.1),
    }
}

fn to_win(code: u16) -> Option<u16> {
    match code {
        0x01..=0x53 | 0x56..=0x58 if code != 0x45 => Some(code),
        _ => KEYS.iter().find(|k| k.1 == code).map(|k| k.0),
    }
}

/// (Windows scan code, evdev code) for the keys whose codes differ.
#[rustfmt::skip]
const KEYS: &[(u16, u16)] = &[
    (0x45, 119), (0xE045, 69), (0x59, 117), (0x7E, 121),                    // Pause NumLock KP= KP,
    (0xE01C, 96), (0xE01D, 97), (0xE035, 98), (0xE037, 99), (0xE038, 100),  // KPEnter RCtrl KP/ PrtSc RAlt
    (0xE047, 102), (0xE048, 103), (0xE049, 104), (0xE04B, 105),             // Home ↑ PgUp ←
    (0xE04D, 106), (0xE04F, 107), (0xE050, 108), (0xE051, 109),             // → End ↓ PgDn
    (0xE052, 110), (0xE053, 111), (0xE05B, 125), (0xE05C, 126), (0xE05D, 127), // Insert Delete LWin RWin Menu
    (0xE020, 113), (0xE02E, 114), (0xE030, 115),                            // Mute VolDown VolUp
    (0xE019, 163), (0xE022, 164), (0xE010, 165), (0xE024, 166),             // Next Play Previous Stop
    (0x70, 93), (0x73, 89), (0x79, 92), (0x7B, 94), (0x7D, 124),            // Kana Ro Henkan Muhenkan Yen
    (0x72, 122), (0x71, 123),                                               // Lang1 Lang2 (Mac Kana Eisu)
    (0x64, 183), (0x65, 184), (0x66, 185), (0x67, 186), (0x68, 187), (0x69, 188), // F13-F18
    (0x6A, 189), (0x6B, 190), (0x6C, 191), (0x6D, 192), (0x6E, 193), (0x76, 194), // F19-F24
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn keymap_is_one_to_one() {
        for scan in 0..=u16::MAX {
            if let Some(code) = to_evdev(scan) {
                assert_eq!(to_win(code), Some(scan), "scan {scan:#x}");
            }
        }
        for code in 0..0x300 {
            if let Some(scan) = to_win(code) {
                assert_eq!(to_evdev(scan), Some(code), "evdev {code}");
            }
        }
        assert_eq!(to_evdev(0x1E), Some(30)); // A
        assert_eq!(to_evdev(0xE01D), Some(97)); // right Ctrl
        assert_eq!(to_evdev(0xE04B), Some(105)); // left arrow
        assert_eq!(to_evdev(0xE05B), Some(125)); // left Windows = left Meta
        assert_eq!(to_win(119), Some(0x45)); // Pause
        assert_eq!(to_win(69), Some(0xE045)); // Num Lock
        assert_eq!(to_evdev(0x54), None); // Alt+Print Screen
    }

    #[test]
    fn converts_keys() {
        let key = |scan, flags| KBDLLHOOKSTRUCT { scanCode: scan, flags, ..Default::default() };
        let none = Default::default();
        assert_eq!(from_key(&key(0x1E, none)), Some(InputEvent::Key { code: 30, down: true }));
        assert_eq!(from_key(&key(0x1D, LLKHF_EXTENDED | LLKHF_UP)), Some(InputEvent::Key { code: 97, down: false }));
        assert_eq!(from_key(&key(0x21D, none)), None, "AltGr's made-up left Ctrl");
        let text = KBDLLHOOKSTRUCT { vkCode: VK_PACKET.0.into(), scanCode: 'B'.into(), ..Default::default() };
        assert_eq!(from_key(&text), None, "a typed character, not F8");
    }

    #[test]
    fn converts_mouse() {
        let at = |x, y, data: i32| MSLLHOOKSTRUCT { pt: POINT { x, y }, mouseData: (data << 16) as u32, ..Default::default() };
        let prev = POINT { x: 100, y: 200 };
        assert_eq!(
            from_mouse(WM_MOUSEMOVE, &at(103, 196, 0), prev),
            Some(InputEvent::MouseMove { x: 103.0, y: 196.0, dx: 3.0, dy: -4.0 })
        );
        assert_eq!(
            from_mouse(WM_XBUTTONUP, &at(0, 0, 2), prev),
            Some(InputEvent::Button { button: Button::Forward, down: false })
        );
        assert_eq!(from_mouse(WM_MOUSEWHEEL, &at(0, 0, -120), prev), Some(InputEvent::Scroll { dx: 0, dy: -30 }));
        assert_eq!(from_mouse(WM_MOUSEHWHEEL, &at(0, 0, 120), prev), Some(InputEvent::Scroll { dx: -30, dy: 0 }));
    }

    #[test]
    fn injects_tagged_scan_codes() {
        let [input] = to_inputs(InputEvent::Key { code: 97, down: false })[..] else { panic!("one input") };
        let ki = unsafe { input.Anonymous.ki };
        assert_eq!(ki.wScan, 0x1D);
        assert_eq!(ki.dwFlags, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);
        assert_eq!(ki.dwExtraInfo, MARK);
        let [_, _] = to_inputs(InputEvent::Scroll { dx: 1, dy: 1 })[..] else { panic!("both wheels") };
    }

    #[test]
    fn releases_are_never_lost() {
        let remote = Rc::new(Cell::new(false));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let (on_remote, log) = (remote.clone(), seen.clone());
        let mut tap = Tap {
            handler: move |ev| {
                log.borrow_mut().push(ev);
                if on_remote.get() { Verdict::There } else { Verdict::Here }
            },
            swallowing: false,
            local: Held::default(),
            pressed: Held::default(),
        };
        let a = |down| InputEvent::Key { code: 30, down };
        let b = |down| InputEvent::Key { code: 48, down };
        assert!(tap.deliver(a(true)));
        remote.set(true); // control moves to another device while A is held
        assert!(!tap.deliver(b(true)));
        assert!(tap.deliver(a(false)), "A went down here, so its release must reach here");
        tap.release_all(); // the lock screen came up before B's release
        assert_eq!(seen.borrow().last(), Some(&b(false)));
        assert!(tap.pressed.release_all().is_empty() && tap.local.release_all().is_empty());
    }

    #[test]
    fn capture_starts_and_stops() {
        drop(start(|_| Verdict::Here).expect("hooks"));
    }

    /// Moves the mouse of this computer for real, so only CI runs it:
    /// `cargo test -p mdesk --lib windows -- --ignored`
    #[test]
    #[ignore = "moves the mouse"]
    fn motion_goes_on_past_the_edge_and_comes_back() {
        use std::sync::{Arc, Mutex};
        // Untagged, like a real mouse.
        let push = |dx, dy| {
            let mi = MOUSEINPUT { dx, dy, dwFlags: MOUSEEVENTF_MOVE, ..Default::default() };
            let input = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } };
            assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1, "no desktop to move a mouse on");
            thread::sleep(std::time::Duration::from_millis(50));
        };
        let verdict = Arc::new(Mutex::new(Verdict::Here));
        let moved = Arc::new(Mutex::new(Vec::new()));
        let (answer, log) = (verdict.clone(), moved.clone());
        warp(5, 300);
        let capture = start(move |ev| {
            if let InputEvent::MouseMove { dx, .. } = ev {
                log.lock().unwrap().push(dx);
            }
            *answer.lock().unwrap()
        })
        .unwrap();
        push(-50, 0);
        assert_eq!(cursor_pos().unwrap().x, 0, "works as usual");
        *verdict.lock().unwrap() = Verdict::There;
        for _ in 0..4 {
            push(-50, 0);
        }
        let parked = cursor_pos().unwrap();
        assert!(parked.x > 100, "still at the edge: {parked:?}");
        {
            let moved = moved.lock().unwrap();
            assert!(moved.len() == 5 && moved[2..].iter().all(|dx| *dx < 0.0 && *dx == moved[2]), "lost motion: {moved:?}");
        }
        *verdict.lock().unwrap() = Verdict::Back(7.0, 400.0);
        push(-50, 0);
        assert_eq!(cursor_pos().unwrap(), POINT { x: 7, y: 400 });
        drop(capture);
    }
}
