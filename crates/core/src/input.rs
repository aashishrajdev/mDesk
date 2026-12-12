//! Mouse and keyboard events, and their way to the device they control.
//!
//! Moves travel as datagrams, so a lost one never holds up the next. Everything else goes over one
//! stream per turn of control, and carries the pointer position it happened at: a click can't land
//! before the pointer got there. When that stream ends, for whatever reason, the controlled device
//! lets go of everything that is still pressed.

use std::{
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use quinn::{Connection, RecvStream};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::{Error, Node, Result, desk::Remote, phone::OneWay, proto};

/// One input event. Positions are global desktop points, origin at the top left.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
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
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl InputEvent {
    /// The same key or button pressed (`down`) or released; None for moves and scrolls.
    pub fn with_down(self, down: bool) -> Option<Self> {
        match self {
            Self::Key { code, .. } => Some(Self::Key { code, down }),
            Self::Button { button, .. } => Some(Self::Button { button, down }),
            _ => None,
        }
    }
}

/// Keys and buttons currently down, so none is ever left stuck.
#[derive(Default)]
pub struct Held(pub Vec<InputEvent>);

impl Held {
    /// Records a press or release. Returns true when `ev` releases something that was held.
    pub fn update(&mut self, ev: InputEvent) -> bool {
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
    pub fn release_all(&mut self) -> Vec<InputEvent> {
        self.0.drain(..).filter_map(|e| e.with_down(false)).collect()
    }
}

/// Input from a device that controls this one.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    /// Its fingerprint.
    pub from: Arc<str>,
    /// None ends its turn. By then everything it pressed has been released.
    pub event: Option<InputEvent>,
}

/// Where the pointer is. `seq` counts up over the whole life of a connection, so a position that
/// was overtaken on the way can be told from a new one.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
struct Pointer {
    seq: u64,
    x: f64,
    y: f64,
}

impl Pointer {
    fn is_valid(&self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    fn go(&mut self, to: Self) -> InputEvent {
        let (dx, dy) = (to.x - self.x, to.y - self.y);
        *self = to;
        InputEvent::MouseMove { x: to.x, y: to.y, dx, dy }
    }
}

/// Anything but a move, and the pointer position it happened at.
#[derive(Serialize, Deserialize)]
struct Frame {
    pointer: Pointer,
    event: InputEvent,
}

/// Frames are a few dozen bytes.
const MAX_FRAME: usize = 256;
/// With no sign of life for this long, control comes back rather than leaving the user stuck.
const STALLED: Duration = Duration::from_secs(1);

/// A device in use says something at least this often: 128 times a second.
const TICK: Duration = Duration::from_nanos(1_000_000_000 / 128);
/// And at most this often: 256 times a second. A fast mouse moves more, and would only fill the air.
pub const SOONEST: Duration = Duration::from_nanos(1_000_000_000 / 256);
/// For this long after a move its place is repeated. One that got lost doesn't matter then, and Wi-Fi
/// doesn't doze off between two moves, which would hold up the next one by up to a tenth of a second.
const AWAKE: u32 = 3 * 128; // ticks

/// Sends the newest place, at least on every tick, until `places` ends. The first one after a break goes at
/// once. A thread of its own, because timers of the async runtime are too coarse: 1 ms, or 16 ms on Windows.
pub(crate) fn tick<P>(places: &mpsc::Receiver<P>, mut send: impl FnMut(&P)) {
    let Ok(mut newest) = places.recv() else { return };
    let (mut last, mut quiet) = (Instant::now(), 0);
    loop {
        send(&newest);
        if quiet == 0 {
            thread::sleep(last + SOONEST - Instant::now());
        }
        let wait = if quiet < AWAKE { last + TICK - Instant::now() } else { Duration::MAX };
        let step = match places.recv_timeout(wait) {
            Ok(place) => {
                (newest, quiet) = (places.try_iter().last().unwrap_or(place), 0);
                SOONEST
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                quiet += 1;
                TICK
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        // From when it was due, so that a timer that is always a little late doesn't slow this down.
        last = (last + step).max(Instant::now() - SOONEST);
    }
}

/// Our mouse and keyboard work a peer until this is dropped.
pub struct Control {
    conn: Connection,
    seq: Arc<AtomicU64>,
    pointer: Pointer,
    moves: mpsc::Sender<Pointer>,
    frames: UnboundedSender<Frame>,
    /// How many acknowledgements had arrived, and since when no new one has.
    acks: u64,
    waiting: Option<Instant>,
}

impl Remote for Control {
    fn send(&mut self, event: InputEvent) -> bool {
        if let InputEvent::MouseMove { x, y, .. } = event {
            self.pointer = Pointer { seq: self.seq.fetch_add(1, Relaxed) + 1, x, y };
            let _ = self.moves.send(self.pointer);
        } else {
            let _ = self.frames.send(Frame { pointer: self.pointer, event });
        }
        let acks = self.conn.stats().frame_rx.acks;
        if acks != self.acks {
            (self.acks, self.waiting) = (acks, None);
        }
        let waiting = self.waiting.get_or_insert_with(Instant::now).elapsed();
        self.conn.close_reason().is_none() && waiting < STALLED
    }
}

/// Opens the stream with the pointer's first position, then passes the frames on.
async fn write(conn: Connection, enter: Pointer, mut frames: UnboundedReceiver<Frame>) -> Result<()> {
    let mut stream = conn.open_uni().await?;
    // Before files and clipboard content, which wait in streams of priority 0.
    stream.set_priority(1)?;
    proto::write(&mut stream, &OneWay::Input(enter)).await?;
    while let Some(frame) = frames.recv().await {
        proto::write(&mut stream, &frame).await?;
    }
    let _ = stream.finish();
    Ok(())
}

impl Node {
    /// Takes control of a connected peer, with its pointer at `x`, `y`. Never blocks, and works from
    /// any thread.
    pub fn control(&self, fingerprint: &str, x: f64, y: f64) -> Result<Control> {
        let (conn, seq) = {
            let s = self.state();
            let link = s.links.get(fingerprint).ok_or(Error::NotConnected)?;
            (link.conn.clone(), link.seq.clone())
        };
        let pointer = Pointer { seq: seq.fetch_add(1, Relaxed) + 1, x, y };
        let (frames, queue) = unbounded_channel();
        self.runtime().spawn(write(conn.clone(), pointer, queue));
        let (moves, places) = mpsc::channel();
        let to = conn.clone();
        thread::spawn(move || {
            tick(&places, |place| {
                if let Ok(bytes) = postcard::to_stdvec(place) {
                    let _ = to.send_datagram(bytes.into());
                }
            });
        });
        let acks = conn.stats().frame_rx.acks;
        Ok(Control { conn, seq, pointer, moves, frames, acks, waiting: None })
    }

    /// The input of devices that control this one. Until this is called, none can.
    pub fn inputs(&self) -> mpsc::Receiver<Input> {
        let (tx, rx) = mpsc::channel();
        self.state().inputs = Some(tx);
        rx
    }

    /// Passes on what `conn` sends to control us, one turn after another.
    pub(crate) async fn receive_input(self, peer: String, conn: Connection) {
        let from: Arc<str> = peer.into();
        while let Ok(mut stream) = conn.accept_uni().await {
            let mut at = match proto::read_max::<OneWay<Pointer>>(&mut stream, MAX_FRAME).await {
                Ok(OneWay::Input(at)) => at,
                Ok(OneWay::Screen) => {
                    tokio::spawn(self.clone().receive_screen(from.clone(), stream));
                    continue;
                }
                Ok(OneWay::Sound) => {
                    tokio::spawn(self.clone().receive_sound(from.clone(), stream));
                    continue;
                }
                Err(_) => continue,
            };
            let Some(inputs) = self.state().inputs.clone() else { continue };
            let emit = |event| _ = inputs.send(Input { from: from.clone(), event });
            if !at.is_valid() {
                continue;
            }
            let mut held = Held::default();
            emit(Some(at.go(at)));
            // A position that isn't newer than the last was overtaken by it.
            let follow = |at: &mut Pointer, to: Pointer| {
                if to.seq > at.seq && to.is_valid() {
                    emit(Some(at.go(to)));
                }
            };
            while let Ok(frame) = next_frame(&conn, &mut stream, |to| follow(&mut at, to)).await {
                if !frame.pointer.is_valid() {
                    break;
                }
                // Moves can overtake a click. It still has to land where it was made.
                let newest = if at.seq > frame.pointer.seq { at } else { frame.pointer };
                if at.seq != frame.pointer.seq {
                    emit(Some(at.go(frame.pointer)));
                }
                // Drops releases of what was pressed before the pointer came over, and moves, which
                // don't belong here.
                let press = frame.event.with_down(true) == Some(frame.event);
                if held.update(frame.event) || press || matches!(frame.event, InputEvent::Scroll { .. }) {
                    emit(Some(frame.event));
                }
                if at.seq != newest.seq {
                    emit(Some(at.go(newest)));
                }
            }
            held.release_all().into_iter().for_each(|ev| emit(Some(ev)));
            emit(None);
        }
    }
}

/// Waits for the next frame, and meanwhile follows the pointer.
async fn next_frame(conn: &Connection, stream: &mut RecvStream, mut move_to: impl FnMut(Pointer)) -> Result<Frame> {
    // Kept across datagrams: starting over would lose the part that was already read.
    let mut frame = pin!(proto::read_max::<Frame>(stream, MAX_FRAME));
    loop {
        tokio::select! {
            frame = &mut frame => return frame,
            Ok(datagram) = conn.read_datagram() => {
                if let Ok(pointer) = postcard::from_bytes(&datagram) {
                    move_to(pointer);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{node, paired};

    const KEY: InputEvent = InputEvent::Key { code: 30, down: true };

    fn at(ev: &InputEvent) -> Option<(f64, f64)> {
        if let InputEvent::MouseMove { x, y, .. } = ev { Some((*x, *y)) } else { None }
    }

    fn go(x: f64) -> InputEvent {
        InputEvent::MouseMove { x, y: 5.0, dx: 1.0, dy: 0.0 }
    }

    /// Everything up to the end of the turn.
    async fn turn(inputs: mpsc::Receiver<Input>) -> (Vec<InputEvent>, mpsc::Receiver<Input>) {
        let read = move || {
            let mut events = Vec::new();
            while let Some(ev) = inputs.recv_timeout(Duration::from_secs(5)).expect("the turn never ended").event {
                events.push(ev);
            }
            (events, inputs)
        };
        tokio::task::spawn_blocking(read).await.unwrap()
    }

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

    #[test]
    fn places_go_out_steadily_and_the_last_one_again() {
        let (moves, places) = mpsc::channel();
        let mouse = thread::spawn(move || {
            for i in 0..500 {
                moves.send(i).unwrap();
                thread::sleep(Duration::from_millis(1));
            }
            thread::sleep(TICK * 8);
        });
        let (began, mut sent) = (Instant::now(), Vec::new());
        tick(&places, |i| sent.push((began.elapsed(), *i)));
        mouse.join().unwrap();

        assert_eq!(sent[0].1, 0, "the first one doesn't wait");
        assert!(sent.windows(2).all(|w| w[0].1 <= w[1].1));
        assert!(sent.iter().filter(|s| s.1 == 499).count() >= 2);
        let moving = sent.iter().filter(|s| s.1 < 499).map(|s| s.0).collect::<Vec<_>>();
        let (time, ticks) = (*moving.last().unwrap(), moving.len() as u32);
        assert!(ticks <= time.div_duration_f64(SOONEST) as u32 + 2, "{ticks} in {time:?}");
        let mut gaps: Vec<_> = moving.windows(2).map(|w| w[1] - w[0]).collect();
        gaps.sort();
        eprintln!("{ticks} in {time:?}, gaps {:?} to {:?}, median {:?}", gaps[0], gaps[gaps.len() - 1], gaps[gaps.len() / 2]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn clicks_land_where_the_pointer_was_and_nothing_stays_pressed() {
        let ((a, _a_rx), (b, _b_rx)) = paired().await;
        let inputs = b.inputs();
        let click = |down| InputEvent::Button { button: Button::Left, down };

        let mut control = a.control(b.fingerprint(), 0.0, 5.0).unwrap();
        for i in 1..=200 {
            assert!(control.send(go(f64::from(i))));
            if i % 50 == 0 {
                control.send(click(true));
                control.send(click(false));
            }
        }
        control.send(InputEvent::Key { code: 99, down: false }); // pressed before it came over
        control.send(KEY);
        drop(control); // without letting go of the key
        let (events, inputs) = turn(inputs).await;

        let (mut clicked, mut x) = (Vec::new(), 0.0);
        for (i, ev) in events.iter().enumerate() {
            let to = at(ev).map_or(x, |p| p.0);
            assert!(to >= x || at(&events[i + 1]).is_none(), "went back to {to}, and not for a click");
            x = to;
            if *ev == click(true) {
                clicked.push(x);
            }
        }
        assert_eq!(clicked, [50.0, 100.0, 150.0, 200.0]);
        assert_eq!(x, 200.0, "ends at the newest position");
        assert_eq!(events[events.len() - 2..], [KEY, InputEvent::Key { code: 30, down: false }]);
        assert!(!events.contains(&InputEvent::Key { code: 99, down: false }));

        // The next turn starts fresh, wherever the pointer enters.
        let mut control = a.control(b.fingerprint(), 7.0, 8.0).unwrap();
        control.send(KEY);
        drop(control);
        let (events, _) = turn(inputs).await;
        assert_eq!(at(&events[0]), Some((7.0, 8.0)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lost_link_releases_keys_and_gives_control_back() {
        let ((a, _a_rx), (b, _b_rx)) = paired().await;
        let inputs = b.inputs();
        let mut control = a.control(b.fingerprint(), 0.0, 0.0).unwrap();
        control.send(KEY);
        // Only cut the link once the key has arrived.
        let first = tokio::task::spawn_blocking(move || {
            while inputs.recv_timeout(Duration::from_secs(5)).unwrap().event != Some(KEY) {}
            inputs
        });
        let inputs = first.await.unwrap();
        a.conn(b.fingerprint()).unwrap().close(0u32.into(), b"");
        assert_eq!(turn(inputs).await.0, [InputEvent::Key { code: 30, down: false }]);
        assert!(!control.send(go(1.0)), "control of a closed link");
    }

    #[tokio::test]
    async fn only_connected_devices_can_be_controlled() {
        let (a, _rx) = node("A").await;
        assert!(matches!(a.control("nobody", 0.0, 0.0), Err(Error::NotConnected)));
    }
}
