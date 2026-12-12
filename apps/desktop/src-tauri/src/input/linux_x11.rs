//! Linux with X11: XInput2 raw events capture local input; XTest injects.
//!
//! X11 can't swallow a single event. Grabbing a real mouse or keyboard does the job instead: the
//! server then detaches it from the cursor and the focused window and sends its events only to us.
//! The XTest devices stay attached, so injected input keeps working meanwhile.

use super::{Button, Held, InputEvent, Verdict};
use std::error::Error;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xinput::{
    ConnectionExt as _, Device, DeviceClassData, DeviceType, EventMask, GrabOwner, RawMotionEvent, ValuatorMode,
    XIDeviceInfo, XIEventMask,
};
use x11rb::protocol::xproto::{
    BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ClientMessageEvent, ConnectionExt as _, CreateWindowAux,
    EventMask as CoreMask, GrabMode, GrabStatus, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT, Window,
    WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
type Handler = Box<dyn FnMut(InputEvent) -> Verdict + Send>;

/// X11 key codes are evdev codes plus 8.
const KEY_OFFSET: u16 = 8;
/// A wheel notch, which X11 reports as a click of button 4 to 7, scrolls 3 lines of 10 px.
/// shortcut: touchpads also scroll in whole notches; read the scroll axes if that feels rough.
const NOTCH: i32 = 30;
const BUTTONS: [(u8, Button); 5] =
    [(1, Button::Left), (3, Button::Right), (2, Button::Middle), (8, Button::Back), (9, Button::Forward)];

/// Captures local input until dropped.
pub struct Capture {
    conn: Arc<RustConnection>,
    window: Window,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Wakes the thread, which waits for events on this same connection.
        let stop = ClientMessageEvent::new(8, self.window, NONE, [0u8; 20]);
        let _ = self.conn.send_event(false, self.window, CoreMask::NO_EVENT, stop);
        let _ = self.conn.flush();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn start(handler: impl FnMut(InputEvent) -> Verdict + Send + 'static) -> std::result::Result<Capture, String> {
    open(Box::new(handler)).map_err(|e| format!("Can't capture input: {e}"))
}

fn open(handler: Handler) -> Result<Capture> {
    let (conn, screen) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen];
    let (root, size) = (screen.root, [f64::from(screen.width_in_pixels), f64::from(screen.height_in_pixels)]);
    // From 2.1 on, raw events keep coming while another app, such as a game, grabs the mouse.
    let version = conn.xinput_xi_query_version(2, 2)?.reply()?;
    if (version.major_version, version.minor_version) < (2, 1) {
        return Err("this X11 server is too old (it needs XInput 2.1)".into());
    }
    let mask = EventMask { deviceid: Device::ALL.into(), mask: vec![raw_events() | XIEventMask::HIERARCHY] };
    conn.xinput_xi_select_events(root, &[mask])?.check()?;
    // Never shown: it only receives the message that stops the thread.
    let window = conn.generate_id()?;
    let aux = CreateWindowAux::new();
    let class = WindowClass::INPUT_ONLY;
    conn.create_window(COPY_DEPTH_FROM_PARENT, window, root, 0, 0, 1, 1, 0, class, COPY_FROM_PARENT, &aux)?.check()?;

    let conn = Arc::new(conn);
    let mut tap = Tap {
        conn: conn.clone(),
        root,
        size,
        window,
        handler,
        devices: Vec::new(),
        grabbed: Vec::new(),
        swallowing: false,
        local: Held::default(),
    };
    tap.refresh()?;
    let thread = thread::spawn(move || {
        if let Err(e) = tap.run() {
            eprintln!("input capture stopped: {e}");
        }
    });
    Ok(Capture { conn, window, thread: Some(thread) })
}

fn raw_events() -> XIEventMask {
    XIEventMask::RAW_KEY_PRESS
        | XIEventMask::RAW_KEY_RELEASE
        | XIEventMask::RAW_BUTTON_PRESS
        | XIEventMask::RAW_BUTTON_RELEASE
        | XIEventMask::RAW_MOTION
}

/// A real mouse or keyboard.
struct Source {
    id: u16,
    /// The range of the x and y axes, for pointers that report positions instead of motion:
    /// tablets, and the mouse of most virtual machines.
    range: Option<[(f64, f64); 2]>,
    /// Where such a pointer last was, in pixels.
    last: Option<[f64; 2]>,
}

struct Tap {
    conn: Arc<RustConnection>,
    root: Window,
    /// The size of the desktop in pixels.
    size: [f64; 2],
    window: Window,
    handler: Handler,
    devices: Vec<Source>,
    /// The devices that are ours alone, by id.
    grabbed: Vec<u16>,
    swallowing: bool,
    /// Presses that reached this computer.
    local: Held,
}

impl Tap {
    fn run(&mut self) -> Result<()> {
        loop {
            let ev = match self.conn.wait_for_event()? {
                Event::ClientMessage(m) if m.window == self.window => return self.ungrab(),
                Event::XinputHierarchy(_) => {
                    self.refresh()?;
                    None
                }
                Event::XinputRawMotion(e) if self.is_source(e.deviceid, e.sourceid) => self.motion(&e)?,
                Event::XinputRawButtonPress(e) if self.is_source(e.deviceid, e.sourceid) => from_button(e.detail, true),
                Event::XinputRawButtonRelease(e) if self.is_source(e.deviceid, e.sourceid) => {
                    from_button(e.detail, false)
                }
                Event::XinputRawKeyPress(e) if self.is_source(e.deviceid, e.sourceid) => from_key(e.detail, true),
                Event::XinputRawKeyRelease(e) if self.is_source(e.deviceid, e.sourceid) => from_key(e.detail, false),
                _ => None,
            };
            if let Some(ev) = ev {
                self.deliver(ev)?;
            }
        }
    }

    /// Every event comes twice, from the device itself and from the cursor or focus it drives. Takes
    /// the first, and nothing from XTest: that is injected input.
    fn is_source(&self, device: u16, source: u16) -> bool {
        device == source && self.devices.iter().any(|d| d.id == device)
    }

    fn deliver(&mut self, ev: InputEvent) -> Result<()> {
        let verdict = (self.handler)(ev);
        let swallow = verdict == Verdict::There;
        if !self.swallowing {
            self.local.update(ev);
        }
        // What was pressed here has to be released here before the devices go, or it sticks.
        if swallow && !self.swallowing && self.local.0.is_empty() {
            self.swallowing = true;
            self.grab()?;
        } else if !swallow && self.swallowing {
            self.swallowing = false;
            self.ungrab()?;
        }
        if let Verdict::Back(x, y) = verdict {
            self.conn.warp_pointer(NONE, self.root, 0, 0, 0, 0, x.round() as i16, y.round() as i16)?;
            self.conn.flush()?;
        }
        Ok(())
    }

    /// Lists the real mice and keyboards again, after one came or went.
    fn refresh(&mut self) -> Result<()> {
        let infos = self.conn.xinput_xi_query_device(Device::ALL)?.reply()?.infos;
        self.devices = infos.iter().filter_map(|d| source(d, &self.grabbed)).collect();
        self.grabbed.retain(|id| self.devices.iter().any(|d| d.id == *id));
        if self.swallowing { self.grab() } else { Ok(()) }
    }

    fn grab(&mut self) -> Result<()> {
        for id in self.devices.iter().map(|d| d.id) {
            if self.grabbed.contains(&id) {
                continue;
            }
            let (mode, mask) = (GrabMode::ASYNC, [raw_events().into()]);
            let request =
                self.conn.xinput_xi_grab_device(self.root, CURRENT_TIME, NONE, id, mode, mode, GrabOwner::NO_OWNER, &mask)?;
            // A device can vanish, or another app can hold it. The others still have to be grabbed.
            match request.reply() {
                Ok(r) if r.status == GrabStatus::SUCCESS => self.grabbed.push(id),
                Ok(r) => eprintln!("input device {id} stays on this computer: {:?}", r.status),
                Err(e) => eprintln!("input device {id} stays on this computer: {e}"),
            }
        }
        Ok(())
    }

    fn ungrab(&mut self) -> Result<()> {
        for id in self.grabbed.drain(..) {
            self.conn.xinput_xi_ungrab_device(CURRENT_TIME, id)?;
        }
        Ok(self.conn.flush()?)
    }

    fn motion(&mut self, e: &RawMotionEvent) -> Result<Option<InputEvent>> {
        let axes = [axis(e, 0), axis(e, 1)];
        let Some(device) = self.devices.iter_mut().find(|d| d.id == e.deviceid) else { return Ok(None) };
        if axes == [None, None] {
            return Ok(None); // only a scroll axis moved; the wheel buttons report that
        }
        let [dx, dy] = device.motion(axes, self.size);
        let at = self.conn.query_pointer(self.root)?.reply()?;
        let (x, y) = (f64::from(at.root_x), f64::from(at.root_y));
        // A grabbed mouse doesn't move the cursor, so add where it would have gone.
        let (x, y) = if self.swallowing { (x + dx, y + dy) } else { (x, y) };
        Ok(Some(InputEvent::MouseMove { x, y, dx, dy }))
    }
}

impl Source {
    /// How far the pointer went, in pixels. An axis that didn't move is None.
    fn motion(&mut self, axes: [Option<f64>; 2], size: [f64; 2]) -> [f64; 2] {
        let Some(range) = self.range else { return axes.map(Option::unwrap_or_default) };
        let last = self.last;
        let now = [0, 1].map(|i| {
            let (min, max) = range[i];
            axes[i].map(|v| (v - min) / (max - min) * size[i]).or(last.map(|l| l[i]))
        });
        let [Some(x), Some(y)] = now else { return [0.0, 0.0] };
        self.last = Some([x, y]);
        last.map_or([0.0, 0.0], |l| [x - l[0], y - l[1]])
    }
}

/// Keeps real devices: attached to the desktop, or taken off it by our own grab.
fn source(d: &XIDeviceInfo, grabbed: &[u16]) -> Option<Source> {
    let attached = [DeviceType::SLAVE_POINTER, DeviceType::SLAVE_KEYBOARD].contains(&d.type_);
    let xtest = d.name.ends_with(b"XTEST pointer") || d.name.ends_with(b"XTEST keyboard");
    if !d.enabled || xtest || !(attached || grabbed.contains(&d.deviceid)) {
        return None;
    }
    let range = |n| {
        d.classes.iter().find_map(|c| match &c.data {
            DeviceClassData::Valuator(v) if v.number == n && v.mode == ValuatorMode::ABSOLUTE => {
                let (min, max) = (float(v.min), float(v.max));
                (max > min).then_some((min, max))
            }
            _ => None,
        })
    };
    Some(Source { id: d.deviceid, range: range(0).zip(range(1)).map(|(x, y)| [x, y]), last: None })
}

fn float(v: x11rb::protocol::xinput::Fp3232) -> f64 {
    f64::from(v.integral) + f64::from(v.frac) / 4_294_967_296.0
}

/// The value of axis `n` (below 32), if the event carries it. Only axes that moved have a value.
fn axis(e: &RawMotionEvent, n: u32) -> Option<f64> {
    let mask = *e.valuator_mask.first()?;
    let index = (mask & ((1 << n) - 1)).count_ones() as usize;
    if mask & (1 << n) == 0 { None } else { e.axisvalues.get(index).copied().map(float) }
}

fn from_button(detail: u32, down: bool) -> Option<InputEvent> {
    let scroll = |dx, dy| down.then_some(InputEvent::Scroll { dx, dy });
    match detail {
        4 => scroll(0, NOTCH),
        5 => scroll(0, -NOTCH),
        6 => scroll(NOTCH, 0), // dx > 0 scrolls left, as on macOS
        7 => scroll(-NOTCH, 0),
        _ => {
            let (_, button) = *BUTTONS.iter().find(|(n, _)| u32::from(*n) == detail)?;
            Some(InputEvent::Button { button, down })
        }
    }
}

/// Held keys don't repeat in raw events. The computer that gets them repeats them.
fn from_key(detail: u32, down: bool) -> Option<InputEvent> {
    Some(InputEvent::Key { code: u16::try_from(detail).ok()?.checked_sub(KEY_OFFSET)?, down })
}

/// Sends events as if they came from this computer's own mouse and keyboard.
pub struct Injector {
    /// None when there is no X11 server to send to.
    target: Option<(RustConnection, Window)>,
    held: Held,
    /// Scrolled pixels that don't make a whole notch yet.
    rest: (i32, i32),
}

impl Default for Injector {
    fn default() -> Self {
        let target = x11rb::connect(None).map(|(conn, screen)| {
            let root = conn.setup().roots[screen].root;
            (conn, root)
        });
        if let Err(e) = &target {
            eprintln!("can't inject input: {e}");
        }
        Self { target: target.ok(), held: Held::default(), rest: (0, 0) }
    }
}

impl Injector {
    pub fn inject(&mut self, ev: InputEvent) {
        // X11 repeats held keys by itself; passing the sender's repeats on would double them.
        if self.held.0.contains(&ev) {
            return;
        }
        self.held.update(ev);
        if let Err(e) = self.send(ev) {
            eprintln!("input not injected: {e}");
        }
    }

    pub fn position(&self) -> Option<(f64, f64)> {
        let (conn, root) = self.target.as_ref()?;
        let at = conn.query_pointer(*root).ok()?.reply().ok()?;
        Some((at.root_x.into(), at.root_y.into()))
    }

    fn send(&mut self, ev: InputEvent) -> Result<()> {
        let Some((conn, root)) = &self.target else { return Ok(()) };
        let fake = |kind, detail, x, y| conn.xtest_fake_input(kind, detail, CURRENT_TIME, *root, x, y, 0).map(drop);
        match ev {
            // `as` stops at the limits of i16, which are the limits of an X11 desktop.
            InputEvent::MouseMove { x, y, .. } => fake(MOTION_NOTIFY_EVENT, 0, x.round() as i16, y.round() as i16)?,
            InputEvent::Button { button, down } => {
                let kind = if down { BUTTON_PRESS_EVENT } else { BUTTON_RELEASE_EVENT };
                for (n, _) in BUTTONS.iter().filter(|(_, b)| *b == button) {
                    fake(kind, *n, 0, 0)?;
                }
            }
            InputEvent::Key { code, down } => {
                // X11 has no codes above 255, so a few rare media keys can't be typed.
                let Ok(detail) = u8::try_from(code + KEY_OFFSET) else { return Ok(()) };
                fake(if down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT }, detail, 0, 0)?;
            }
            InputEvent::Scroll { dx, dy } => {
                for button in notches(&mut self.rest, dx, dy) {
                    fake(BUTTON_PRESS_EVENT, button, 0, 0)?;
                    fake(BUTTON_RELEASE_EVENT, button, 0, 0)?;
                }
            }
        }
        Ok(conn.flush()?)
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        for ev in self.held.release_all() {
            self.inject(ev);
        }
        // The server may skip what it hasn't read when a connection closes, so wait for an answer first.
        let _ = self.position();
    }
}

/// The wheel buttons to click for this much scrolling, keeping what is left over for next time.
fn notches(rest: &mut (i32, i32), dx: i32, dy: i32) -> Vec<u8> {
    let mut clicks = Vec::new();
    for (rest, d, plus, minus) in [(&mut rest.1, dy, 4, 5), (&mut rest.0, dx, 6, 7)] {
        *rest = rest.saturating_add(d);
        let button = if *rest > 0 { plus } else { minus };
        clicks.extend(std::iter::repeat_n(button, (*rest / NOTCH).unsigned_abs() as usize));
        *rest %= NOTCH;
    }
    clicks
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::time::{Duration, Instant};
    use x11rb::connection::RequestConnection;
    use x11rb::protocol::xinput::{Fp3232, X11_EXTENSION_NAME};

    #[test]
    fn reads_only_the_axes_that_moved() {
        let mut e = RawMotionEvent { valuator_mask: vec![0b10], ..Default::default() };
        e.axisvalues = vec![Fp3232 { integral: -3, frac: 1 << 31 }];
        assert_eq!((axis(&e, 0), axis(&e, 1)), (None, Some(-2.5)));
        e.valuator_mask = vec![0b1000];
        assert_eq!((axis(&e, 0), axis(&e, 1)), (None, None), "a scroll axis");
    }

    #[test]
    fn positions_become_motion() {
        let mut vm = Source { id: 9, range: Some([(0.0, 1000.0); 2]), last: None };
        let size = [2000.0, 1000.0];
        assert_eq!(vm.motion([Some(500.0), Some(500.0)], size), [0.0, 0.0], "the first one has no start");
        assert_eq!(vm.motion([Some(510.0), None], size), [20.0, 0.0]);
        let mut mouse = Source { id: 8, range: None, last: None };
        assert_eq!(mouse.motion([None, Some(-4.0)], size), [0.0, -4.0]);
    }

    #[test]
    fn scrolling_adds_up_to_notches() {
        let mut rest = (0, 0);
        assert!(notches(&mut rest, 0, 20).is_empty());
        assert_eq!(notches(&mut rest, 0, 45), [4, 4]);
        assert_eq!(notches(&mut rest, 30, -35), [5, 6]);
        assert_eq!(from_button(4, true), Some(InputEvent::Scroll { dx: 0, dy: NOTCH }));
        assert_eq!(from_button(4, false), None);
    }

    /// Types on this computer for real, so only CI runs it, on a virtual screen:
    /// `xvfb-run -a cargo test -p mdesk --lib -- --ignored`
    #[test]
    #[ignore = "types and moves the mouse"]
    fn captures_swallows_and_injects() {
        fn until(what: &str, ok: impl Fn() -> bool) {
            let t = Instant::now();
            while !ok() {
                assert!(t.elapsed() < Duration::from_secs(5), "{what}");
                thread::sleep(Duration::from_millis(5));
            }
        }
        let (conn, screen) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[screen].root;
        conn.xinput_xi_query_version(2, 2).unwrap().reply().unwrap();
        let infos = conn.xinput_xi_query_device(Device::ALL).unwrap().reply().unwrap().infos;
        let keyboard = infos.iter().find(|d| d.type_ == DeviceType::SLAVE_KEYBOARD && source(d, &[]).is_some()).unwrap();
        // XTest can also press a key on the real keyboard: events 1 and 2 of the XInput extension.
        let first = conn.extension_information(X11_EXTENSION_NAME).unwrap().unwrap().first_event;
        let press = |code: u8, down: bool| {
            let kind = first + if down { 1 } else { 2 };
            conn.xtest_fake_input(kind, code + 8, CURRENT_TIME, root, 0, 0, keyboard.deviceid as u8).unwrap().check().unwrap();
        };
        // What the desktop, and so every other app, thinks is pressed.
        let is_down = |code: u8| {
            let keys = conn.query_keymap().unwrap().reply().unwrap().keys;
            keys[usize::from(code + 8) / 8] & (1 << ((code + 8) % 8)) != 0
        };
        let key = |code, down| InputEvent::Key { code, down };

        let (remote, seen) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::new())));
        let back = Arc::new(Mutex::new(None));
        let (on_remote, log, came_back) = (remote.clone(), seen.clone(), back.clone());
        let capture = start(move |ev| {
            log.lock().unwrap().push(ev);
            if on_remote.load(Relaxed) { Verdict::There } else { came_back.lock().unwrap().unwrap_or(Verdict::Here) }
        })
        .unwrap();
        let saw = |ev| until(&format!("{ev:?} not captured"), || seen.lock().unwrap().last() == Some(&ev));

        press(30, true);
        saw(key(30, true));
        assert!(is_down(30), "a key that isn't swallowed works as usual");

        remote.store(true, Relaxed);
        press(48, true); // both keys went down here, so both have to come up here
        press(48, false);
        press(30, false);
        saw(key(30, false));
        assert!(!is_down(30) && !is_down(48), "a key is stuck");
        let is_grabbed = || {
            let infos = conn.xinput_xi_query_device(keyboard.deviceid).unwrap().reply().unwrap().infos;
            infos[0].type_ == DeviceType::FLOATING_SLAVE
        };
        until("the keyboard is not grabbed", is_grabbed);
        press(46, true);
        saw(key(46, true));
        assert!(!is_down(46), "a swallowed key reached this computer");

        let mut injector = Injector::default();
        injector.inject(key(32, true));
        injector.inject(InputEvent::MouseMove { x: 123.0, y: 45.0, dx: 0.0, dy: 0.0 });
        until("injected key", || is_down(32));
        let at = || conn.query_pointer(root).unwrap().reply().unwrap();
        until("injected move", || (at().root_x, at().root_y) == (123, 45));
        drop(injector);
        until("a dropped injector lets go", || !is_down(32));

        *back.lock().unwrap() = Some(Verdict::Back(77.0, 88.0));
        remote.store(false, Relaxed);
        press(46, false);
        saw(key(46, false));
        until("the keyboard is given back", || !is_grabbed());
        until("the cursor is put back", || (at().root_x, at().root_y) == (77, 88));
        *back.lock().unwrap() = None;
        assert!(!seen.lock().unwrap().contains(&key(32, true)), "injected input was captured");
        press(30, true);
        until("the keyboard works again", || is_down(30));
        press(30, false);
        drop(capture);
    }
}
