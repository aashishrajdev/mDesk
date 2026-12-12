//! Shares the mouse and keyboard with the devices that sit next to this computer.

use std::{
    collections::HashMap,
    error::Error,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use mdesk_core::{Desk, DeviceKind, Event, Input, InputEvent, Message, Neighbour, Node, Remote, Screen, Side, Verdict};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use crate::{
    input::{self, Capture, Injector},
    saved,
};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// shortcut: a new screen layout or permission takes up to this long to be noticed; listen for the
/// system's own events if that ever bothers anyone.
const CHECK: Duration = Duration::from_secs(2);

pub struct Sharing {
    app: AppHandle,
    node: Node,
    sides_file: PathBuf,
    setup: Mutex<Setup>,
    view: Arc<Mutex<View>>,
}

#[derive(Default)]
struct Setup {
    /// Where each device sits, by fingerprint. Saved, and the same on both computers.
    sides: HashMap<String, Side>,
    /// The desktops of connected devices that are ready to share.
    screens: HashMap<String, Screen>,
    /// Runs while any device has a side.
    capture: Option<Capture>,
    /// Why capture can't run.
    error: Option<String>,
}

/// What the capture and input threads look at for every event. Never locked for long.
#[derive(Default)]
struct View {
    mine: Option<Screen>,
    neighbours: Vec<Neighbour>,
    /// Another device is using this computer right now.
    controlled: bool,
}

/// Reads the saved sides, then shares with the devices that have one.
pub fn start(app: &AppHandle, node: &Node) {
    let opened = || -> Result<_> {
        let sides_file = app.path().app_data_dir()?.join("sides.json");
        Ok((saved::load(&sides_file)?, sides_file))
    };
    let (mut sides, sides_file): (HashMap<String, Side>, _) = match opened() {
        Ok(opened) => opened,
        Err(e) => return eprintln!("mouse and keyboard sharing is off: {e}"),
    };
    // Version 0.1.0 let a phone have a side, though it can't take the mouse.
    sides.retain(|fp, _| !node.peers().iter().any(|p| p.fingerprint == *fp && p.kind == DeviceKind::Android));
    let view = Arc::new(Mutex::new(View::default()));
    let inputs = node.inputs();
    thread::spawn({
        let view = view.clone();
        move || replay(&inputs, &view)
    });
    let setup = Mutex::new(Setup { sides, ..Default::default() });
    app.manage(Sharing { app: app.clone(), node: node.clone(), sides_file, setup, view });
    let app = app.clone();
    // Its own thread: asking for the screens waits for the main one.
    thread::spawn(move || {
        loop {
            app.state::<Sharing>().check();
            thread::sleep(CHECK);
        }
    });
}

/// Follows what happens on the network. Awaited, so that changes land in order.
pub async fn on_event(app: &AppHandle, e: &Event) {
    match e {
        Event::Connected(fp) => {
            let fp = fp.clone();
            run(app, move |s| s.connected(&fp)).await;
        }
        Event::Disconnected(fp) => {
            let fp = fp.clone();
            run(app, move |s| s.disconnected(&fp)).await;
        }
        Event::Unpaired(fp) => set(app, fp, None).await,
        Event::Message { from, message: Message::Side(side) } => set(app, from, *side).await,
        Event::Message { from, message: Message::Screen(screen) } => {
            let (from, screen) = (from.clone(), *screen);
            run(app, move |s| s.screen(from, screen)).await;
        }
        _ => {}
    }
}

async fn set(app: &AppHandle, peer: &str, side: Option<Side>) {
    let peer = peer.to_owned();
    if let Some(Err(e)) = run(app, move |s| s.set(&peer, side)).await {
        eprintln!("the place of a device was not saved: {e}");
    }
}

/// Runs something that may wait for a lock, a file or the OS, away from the async threads.
async fn run<T: Send + 'static>(app: &AppHandle, work: impl FnOnce(&Sharing) -> T + Send + 'static) -> Option<T> {
    let app = app.clone();
    let run = move || app.try_state::<Sharing>().map(|s| work(&s));
    tauri::async_runtime::spawn_blocking(run).await.ok()?
}

impl Sharing {
    /// Agrees with a device on whether it has a side.
    fn connected(&self, peer: &str) {
        let setup = lock(&self.setup);
        if setup.sides.contains_key(peer) {
            self.tell_screen(&setup, peer);
        } else {
            // It may have been taken off its side while the two were apart.
            self.tell(peer, Message::Side(None));
        }
    }

    fn disconnected(&self, peer: &str) {
        let mut setup = lock(&self.setup);
        setup.screens.remove(peer);
        self.update_view(&setup);
    }

    fn screen(&self, peer: String, screen: Screen) {
        let numbers = [screen.x, screen.y, screen.width, screen.height];
        if numbers.iter().all(|n| n.is_finite()) && screen.width >= 1.0 && screen.height >= 1.0 {
            let mut setup = lock(&self.setup);
            setup.screens.insert(peer, screen);
            self.update_view(&setup);
        }
    }

    /// Puts a device on a side of this computer, or takes it off with None.
    fn set(&self, peer: &str, side: Option<Side>) -> Result<()> {
        if side.is_some() {
            self.measure();
        }
        let mut setup = lock(&self.setup);
        let mut sides = setup.sides.clone();
        // Only one device fits on a side.
        sides.retain(|fp, s| fp != peer && Some(*s) != side);
        sides.extend(side.map(|s| (peer.to_owned(), s)));
        if sides != setup.sides {
            saved::save(&self.sides_file, &sides)?;
            let old = std::mem::replace(&mut setup.sides, sides);
            for fp in old.keys().filter(|fp| *fp != peer && !setup.sides.contains_key(*fp)) {
                self.tell(fp, Message::Side(None));
            }
        }
        self.apply(&mut setup);
        if side.is_some() {
            self.tell_screen(&setup, peer);
        }
        Ok(())
    }

    /// For the UI: the side of a device, and whether it is ready to share.
    pub fn json(&self, peer: &str) -> Value {
        let setup = lock(&self.setup);
        json!({ "side": setup.sides.get(peer), "ready": setup.screens.contains_key(peer) })
    }

    pub fn error(&self) -> Option<String> {
        lock(&self.setup).error.clone()
    }

    /// Notices a new screen layout, and a permission that was given meanwhile.
    fn check(&self) {
        if lock(&self.setup).sides.is_empty() {
            return;
        }
        let changed = self.measure();
        let mut setup = lock(&self.setup);
        let permissions = input::permissions();
        let allowed = setup.error.is_none() || (!permissions.is_empty() && permissions.iter().all(|p| p.granted));
        let was_running = setup.capture.is_some();
        if allowed {
            self.apply(&mut setup);
        }
        if changed || setup.capture.is_some() != was_running {
            for peer in setup.sides.keys() {
                self.tell_screen(&setup, peer);
            }
        }
    }

    /// Measures the desktop, and returns whether it changed. Waits for the main thread, which may
    /// itself wait for `setup`: never call it with that locked.
    fn measure(&self) -> bool {
        let mine = desktop(&self.app);
        std::mem::replace(&mut lock(&self.view).mine, mine) != mine
    }

    /// Starts or stops capture, as the sides ask for.
    fn apply(&self, setup: &mut Setup) {
        self.update_view(setup);
        if setup.sides.is_empty() {
            (setup.capture, setup.error) = (None, None);
        } else if setup.capture.is_none() {
            match self.capture() {
                Ok(capture) => (setup.capture, setup.error) = (Some(capture), None),
                Err(e) => setup.error = Some(e),
            }
        }
    }

    fn capture(&self) -> std::result::Result<Capture, String> {
        let (node, view, mut desk) = (self.node.clone(), self.view.clone(), Desk::default());
        input::start(move |ev| {
            let view = lock(&view);
            let Some(mine) = &view.mine else { return Verdict::Here };
            desk.on_event(ev, mine, &view.neighbours, |to, (x, y)| {
                // Two computers that use each other at once would only confuse.
                if view.controlled {
                    return None;
                }
                let theirs = node.peers().into_iter().find(|p| p.fingerprint == to.fingerprint)?.kind;
                let remote = node.control(&to.fingerprint, x, y).ok()?;
                Some(Keys::new(remote, cfg!(target_os = "macos"), theirs == DeviceKind::Mac))
            })
        })
    }

    fn update_view(&self, setup: &Setup) {
        let neighbour = |(fp, side): (&String, &Side)| {
            Some(Neighbour { fingerprint: fp.clone(), side: *side, screen: *setup.screens.get(fp)? })
        };
        lock(&self.view).neighbours = setup.sides.iter().filter_map(neighbour).collect();
    }

    /// Tells a device how big our desktop is. It only lets its pointer over once it knows, so it
    /// has to wait until input works here.
    fn tell_screen(&self, setup: &Setup, peer: &str) {
        let mine = lock(&self.view).mine;
        if let (Some(mine), Some(_)) = (mine, &setup.capture) {
            self.tell(peer, Message::Screen(mine));
        }
    }

    /// Sends without waiting. An unreachable device hears it when it connects again.
    fn tell(&self, peer: &str, message: Message) {
        let (node, peer) = (self.node.clone(), peer.to_owned());
        tauri::async_runtime::spawn(async move { _ = node.send(&peer, &message).await });
    }
}

/// Puts a connected device on a side of this computer ("left", "right", "above" or "below"), or
/// stops sharing the mouse and keyboard with it.
#[tauri::command]
pub async fn set_side(app: AppHandle, fingerprint: String, side: Option<Side>) -> std::result::Result<(), String> {
    let node = app.try_state::<Sharing>().ok_or("mouse and keyboard sharing is off")?.node.clone();
    let told = node.send(&fingerprint, &Message::Side(side.map(Side::opposite))).await;
    // Taking it off works at any time: the other one hears it when it connects again.
    if side.is_some() {
        told.map_err(|e| e.to_string())?;
    }
    let set = run(&app, move |s| s.set(&fingerprint, side).map_err(|e| e.to_string())).await;
    set.unwrap_or_else(|| Err("mouse and keyboard sharing is off".into()))
}

const TAB: u16 = 15;
/// Left and right, as evdev codes.
const ALT: [u16; 2] = [56, 100];
/// Cmd on a Mac, Win on a PC.
const META: [u16; 2] = [125, 126];

/// Makes shortcuts work by habit between a Mac and a PC: Cmd+C on a Mac keyboard copies on Windows,
/// and Ctrl+C on a PC keyboard copies on a Mac.
struct Keys<R> {
    remote: R,
    /// The keys that switch between windows with Tab, here and there. None between two of a kind.
    switch: Option<([u16; 2], [u16; 2])>,
    /// The one of ours that is down, and whether it went on to switch windows there.
    held: Option<(u16, bool)>,
}

impl<R: Remote> Keys<R> {
    fn new(remote: R, from_mac: bool, to_mac: bool) -> Self {
        let switch = match (from_mac, to_mac) {
            (true, false) => Some((META, ALT)),
            (false, true) => Some((ALT, META)),
            _ => None,
        };
        Self { remote, switch, held: None }
    }
}

impl<R: Remote> Remote for Keys<R> {
    fn send(&mut self, event: InputEvent) -> bool {
        let (Some((ours, theirs)), InputEvent::Key { code, down }) = (self.switch, event) else {
            return self.remote.send(event);
        };
        // What Cmd does on a Mac, Ctrl does on a PC.
        let swap = |code: u16| match code {
            29 => 125,
            97 => 126,
            125 => 29,
            126 => 97,
            code => code,
        };
        let mut key = |code, down| self.remote.send(InputEvent::Key { code, down });
        match self.held {
            // Cmd+Tab here is Alt+Tab there, so that key changes while it is held.
            Some((held, false)) if code == TAB && down => {
                self.held = Some((held, true));
                key(swap(held), false) && key(theirs[0], true) && key(TAB, true)
            }
            Some((held, true)) if code == held && !down => {
                self.held = None;
                key(theirs[0], false)
            }
            _ => {
                if ours.contains(&code) {
                    self.held = down.then_some((code, false));
                }
                key(swap(code), down)
            }
        }
    }
}

/// The rectangle around all screens, in the units of `InputEvent` positions.
/// shortcut: with screens of different sizes part of it is empty, and the edges there can't be
/// reached; compare with each screen when someone has such a setup.
pub fn desktop(app: &AppHandle) -> Option<Screen> {
    // Physical pixels on Windows and X11. macOS and Wayland count in points.
    let points = cfg!(target_os = "macos") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
    let around = app.available_monitors().ok()?.into_iter().map(|m| {
        let scale = if points { m.scale_factor() } else { 1.0 };
        let (x, y) = (f64::from(m.position().x) / scale, f64::from(m.position().y) / scale);
        (x, y, x + f64::from(m.size().width) / scale, y + f64::from(m.size().height) / scale)
    });
    let (x, y, right, bottom) = around.reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))?;
    Some(Screen { x, y, width: right - x, height: bottom - y })
}

/// macOS and Windows repeat a held key only when it is a real one. Linux repeats any.
const REPEATS: bool = cfg!(any(target_os = "macos", windows));
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(33);
/// Ctrl, Shift, Alt, Meta, the lock keys and fn.
const NEVER_REPEAT: [u16; 12] = [29, 97, 42, 54, 56, 100, 125, 126, 58, 69, 70, 464];

/// Does here what the devices next to this computer do with their mouse and keyboard.
fn replay(inputs: &Receiver<Input>, view: &Mutex<View>) {
    // Made on first use, because Linux may ask the user then.
    let mut injector: Option<Injector> = None;
    let mut repeat: Option<(InputEvent, Instant)> = None;
    loop {
        let input = match repeat {
            None => inputs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some((_, at)) => inputs.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        let ev = match input {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                let Some((key, at)) = &mut repeat else { continue };
                *at = Instant::now() + REPEAT_EVERY;
                *key
            }
            Ok(Input { from, event }) => {
                let Some(ev) = event else {
                    lock(view).controlled = false;
                    repeat = None;
                    continue;
                };
                // A device that was just taken off its side still gets to let go of its keys.
                let release = ev.with_down(false) == Some(ev);
                let mut view = lock(view);
                if !release && !view.neighbours.iter().any(|n| *n.fingerprint == *from) {
                    continue;
                }
                view.controlled = true;
                drop(view);
                repeat = next_repeat(repeat, ev);
                ev
            }
        };
        injector.get_or_insert_default().inject(ev);
    }
}

/// The key to repeat after `ev`, and when.
fn next_repeat(current: Option<(InputEvent, Instant)>, ev: InputEvent) -> Option<(InputEvent, Instant)> {
    match ev {
        InputEvent::Key { code, down: true } if REPEATS && !NEVER_REPEAT.contains(&code) => {
            Some((ev, Instant::now() + REPEAT_DELAY))
        }
        _ => current.filter(|(key, _)| key.with_down(false) != Some(ev)),
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What arrives there when these keys are pressed here. A minus lets go.
    fn typed(from_mac: bool, to_mac: bool, keys: &[i32]) -> Vec<i32> {
        struct Sent(Vec<i32>);
        impl Remote for &mut Sent {
            fn send(&mut self, event: InputEvent) -> bool {
                let InputEvent::Key { code, down } = event else { return true };
                self.0.push(if down { i32::from(code) } else { -i32::from(code) });
                true
            }
        }
        let mut sent = Sent(Vec::new());
        let mut remote = Keys::new(&mut sent, from_mac, to_mac);
        for key in keys {
            remote.send(InputEvent::Key { code: key.unsigned_abs() as u16, down: *key > 0 });
        }
        sent.0
    }

    #[test]
    fn shortcuts_follow_the_hands_between_a_mac_and_a_pc() {
        let [ctrl, alt, meta, tab, c] = [29, ALT[0], META[0], TAB, 46].map(i32::from);
        let (mac, pc) = (true, false);
        assert_eq!(typed(mac, pc, &[meta, c, -c, -meta]), [ctrl, c, -c, -ctrl], "Cmd+C copies on a PC");
        assert_eq!(typed(pc, mac, &[ctrl, c, -c, -ctrl]), [meta, c, -c, -meta], "Ctrl+C copies on a Mac");
        assert_eq!(typed(mac, pc, &[126, -126, 97, -97]), [97, -97, 126, -126], "the right keys too");

        let switched = typed(mac, pc, &[meta, tab, -tab, tab, -tab, -meta, meta, c]);
        assert_eq!(switched, [ctrl, -ctrl, alt, tab, -tab, tab, -tab, -alt, ctrl, c], "Cmd+Tab, then Cmd+C");
        let switched = typed(pc, mac, &[alt, tab, -tab, -alt]);
        assert_eq!(switched, [alt, -alt, meta, tab, -tab, -meta], "Alt+Tab");
        assert_eq!(typed(mac, mac, &[meta, tab, -tab, -meta]), [meta, tab, -tab, -meta], "two Macs");
        assert_eq!(typed(pc, pc, &[ctrl, c]), [ctrl, c]);
    }

    #[test]
    fn only_the_last_real_key_repeats() {
        let key = |code, down| InputEvent::Key { code, down };
        let repeating = |r: Option<(InputEvent, Instant)>| r.map(|r| r.0);
        let a = next_repeat(None, key(30, true));
        assert_eq!(repeating(a), REPEATS.then_some(key(30, true)));
        assert_eq!(next_repeat(a, key(42, true)), a, "Shift changes nothing");
        assert_eq!(next_repeat(a, key(48, false)), a);
        assert_eq!(next_repeat(a, key(30, false)), None);
        assert_eq!(repeating(next_repeat(a, key(48, true))), REPEATS.then_some(key(48, true)));
    }
}
