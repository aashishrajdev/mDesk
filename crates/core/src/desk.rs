//! Decides which device the mouse and keyboard belong to: the pointer leaves over a screen edge, and
//! comes back the same way.

use serde::{Deserialize, Serialize};

use crate::input::{Held, InputEvent};

/// The rectangle around all screens of a device, in the units of its `InputEvent` positions.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Where a device sits, seen from another one.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

/// A device next to this one.
#[derive(Clone, Debug, PartialEq)]
pub struct Neighbour {
    pub fingerprint: String,
    pub side: Side,
    pub screen: Screen,
}

/// Takes our input while the pointer is on another device. Dropping it releases all keys there.
pub trait Remote {
    /// Must not block. Returns false once the device can't be reached any more.
    fn send(&mut self, event: InputEvent) -> bool;
}

/// Who gets an event of our own mouse or keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// This computer.
    Here,
    /// Another device.
    There,
    /// Nobody: the pointer just came back, to this position.
    Back(f64, f64),
}

pub struct Desk<R> {
    away: Option<Away<R>>,
    /// Everything pressed on our own keyboard and mouse.
    held: Held,
}

struct Away<R> {
    remote: R,
    to: Neighbour,
    /// Where the pointer is on the other device, and where it left this one.
    x: f64,
    y: f64,
    left: (f64, f64),
}

/// Evdev codes: either Ctrl, either Alt, and Esc.
const CTRL: [u16; 2] = [29, 97];
const ALT: [u16; 2] = [56, 100];
const ESC: u16 = 1;

impl Side {
    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Above => Self::Below,
            Self::Below => Self::Above,
        }
    }
}

impl Screen {
    fn right(&self) -> f64 {
        self.x + self.width - 1.0
    }

    fn bottom(&self) -> f64 {
        self.y + self.height - 1.0
    }

    /// Whether a pointer that came to `x`, `y` by moving `dx`, `dy` pushes against this side.
    fn pushes(&self, side: Side, (x, y): (f64, f64), (dx, dy): (f64, f64)) -> bool {
        match side {
            Side::Left => x < self.x + 1.0 && dx < 0.0,
            Side::Right => x >= self.right() && dx > 0.0,
            Side::Above => y < self.y + 1.0 && dy < 0.0,
            Side::Below => y >= self.bottom() && dy > 0.0,
        }
    }

    /// The point on our `side` that is level with `x`, `y` on the facing side of `other`. Screens of
    /// different sizes are stretched to match, so no part of an edge leads nowhere.
    fn entry(&self, side: Side, other: &Self, (x, y): (f64, f64)) -> (f64, f64) {
        let across = self.clamp(self.x + (x - other.x) / other.width * self.width, self.y);
        let down = self.clamp(self.x, self.y + (y - other.y) / other.height * self.height);
        match side {
            Side::Left => (self.x, down.1),
            Side::Right => (self.right(), down.1),
            Side::Above => (across.0, self.y),
            Side::Below => (across.0, self.bottom()),
        }
    }

    fn clamp(&self, x: f64, y: f64) -> (f64, f64) {
        (x.min(self.right()).max(self.x), y.min(self.bottom()).max(self.y))
    }
}

impl<R> Default for Desk<R> {
    fn default() -> Self {
        Self { away: None, held: Held::default() }
    }
}

impl<R: Remote> Desk<R> {
    /// Handles one event of our own mouse or keyboard. `mine` is this computer's desktop, and
    /// `enter` takes control of a neighbour with its pointer at the given position.
    pub fn on_event(
        &mut self,
        ev: InputEvent,
        mine: &Screen,
        neighbours: &[Neighbour],
        enter: impl FnOnce(&Neighbour, (f64, f64)) -> Option<R>,
    ) -> Verdict {
        let repeat = self.held.0.contains(&ev);
        self.held.update(ev);
        // Dragging stays on one device.
        let dragging = self.held.0.iter().any(|h| matches!(h, InputEvent::Button { .. }));

        let Some(away) = &mut self.away else {
            let InputEvent::MouseMove { x, y, dx, dy } = ev else { return Verdict::Here };
            let next = neighbours.iter().find(|n| !dragging && mine.pushes(n.side, (x, y), (dx, dy)));
            let Some(to) = next.cloned() else { return Verdict::Here };
            let left = (x, y);
            let (x, y) = to.screen.entry(to.side.opposite(), mine, left);
            let Some(remote) = enter(&to, (x, y)) else { return Verdict::Here };
            self.away = Some(Away { remote, to, x, y, left });
            return Verdict::There;
        };

        let (left_x, left_y) = away.left;
        let pressed = |codes: &[u16]| codes.iter().any(|&code| self.held.0.contains(&InputEvent::Key { code, down: true }));
        let hotkey = ev == (InputEvent::Key { code: ESC, down: true }) && pressed(&CTRL) && pressed(&ALT);
        if hotkey || !neighbours.contains(&away.to) {
            self.away = None;
            return Verdict::Back(left_x, left_y);
        }
        let ev = if let InputEvent::MouseMove { dx, dy, .. } = ev {
            let at = (away.x + dx, away.y + dy);
            let home = away.to.side.opposite();
            if !dragging && away.to.screen.pushes(home, at, (dx, dy)) {
                let (x, y) = mine.entry(away.to.side, &away.to.screen, at);
                self.away = None;
                return Verdict::Back(x, y);
            }
            (away.x, away.y) = away.to.screen.clamp(at.0, at.1);
            InputEvent::MouseMove { x: away.x, y: away.y, dx, dy }
        } else {
            ev
        };
        // Held keys repeat on the device they are pressed on, not over the network.
        if !repeat && !away.remote.send(ev) {
            self.away = None;
            return Verdict::Back(left_x, left_y);
        }
        Verdict::There
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use super::*;
    use crate::input::Button;

    const MINE: Screen = Screen { x: 0.0, y: 0.0, width: 1000.0, height: 500.0 };

    type Sent = Rc<RefCell<Vec<InputEvent>>>;

    /// What was sent, and whether the link is broken.
    #[derive(Default)]
    struct Log(Sent, Rc<RefCell<bool>>);

    impl Remote for Log {
        fn send(&mut self, event: InputEvent) -> bool {
            self.0.borrow_mut().push(event);
            !*self.1.borrow()
        }
    }

    fn right() -> Vec<Neighbour> {
        let screen = Screen { x: -100.0, y: 0.0, width: 2000.0, height: 1000.0 };
        vec![Neighbour { fingerprint: "b".into(), side: Side::Right, screen }]
    }

    fn go(x: f64, y: f64, dx: f64, dy: f64) -> InputEvent {
        InputEvent::MouseMove { x, y, dx, dy }
    }

    fn key(code: u16, down: bool) -> InputEvent {
        InputEvent::Key { code, down }
    }

    /// A desk whose pointer just went over to the device on the right.
    fn away() -> (Desk<Log>, Sent, Rc<RefCell<bool>>) {
        let (mut desk, log) = (Desk::default(), Log::default());
        let (sent, broken) = (log.0.clone(), log.1.clone());
        let mut entry = None;
        let verdict = desk.on_event(go(999.0, 250.0, 4.0, 0.0), &MINE, &right(), |_, at| {
            entry = Some(at);
            Some(log)
        });
        assert_eq!(verdict, Verdict::There);
        assert_eq!(entry, Some((-100.0, 500.0)), "half way down the left edge");
        (desk, sent, broken)
    }

    fn send(desk: &mut Desk<Log>, ev: InputEvent) -> Verdict {
        desk.on_event(ev, &MINE, &right(), |_, _| panic!("entered again"))
    }

    #[test]
    fn crosses_over_and_back_at_the_same_height() {
        let (mut desk, sent, _) = away();
        assert_eq!(send(&mut desk, go(999.0, 250.0, 10.0, -100.0)), Verdict::There);
        assert_eq!(sent.borrow().last(), Some(&go(-90.0, 400.0, 10.0, -100.0)));
        send(&mut desk, go(999.0, 250.0, 9999.0, 9999.0));
        assert_eq!(sent.borrow().last(), Some(&go(1899.0, 999.0, 9999.0, 9999.0)), "stops at the far corner");
        send(&mut desk, go(999.0, 250.0, -1900.0, -799.0));
        assert_eq!(send(&mut desk, go(999.0, 250.0, -200.0, 0.0)), Verdict::Back(999.0, 100.0));
        assert_eq!(send(&mut desk, go(900.0, 100.0, -99.0, 0.0)), Verdict::Here);
    }

    #[test]
    fn only_a_free_pointer_at_an_edge_with_a_neighbour_crosses() {
        let mut desk = Desk::<Log>::default();
        for ev in [go(998.0, 250.0, 5.0, 0.0), go(999.0, 250.0, -1.0, 0.0), go(999.0, 0.0, 0.0, -5.0), go(0.0, 9.0, -5.0, 0.0)] {
            assert_eq!(send(&mut desk, ev), Verdict::Here, "{ev:?}");
        }
        send(&mut desk, InputEvent::Button { button: Button::Left, down: true });
        assert_eq!(send(&mut desk, go(999.0, 250.0, 5.0, 0.0)), Verdict::Here, "while dragging");
    }

    #[test]
    fn dragging_on_the_other_device_stays_there() {
        let (mut desk, ..) = away();
        let left = |down| InputEvent::Button { button: Button::Left, down };
        send(&mut desk, left(true));
        assert_eq!(send(&mut desk, go(999.0, 250.0, -50.0, 0.0)), Verdict::There);
        send(&mut desk, left(false));
        assert!(matches!(send(&mut desk, go(999.0, 250.0, -50.0, 0.0)), Verdict::Back(..)));
    }

    #[test]
    fn repeats_stay_here_and_the_hotkey_comes_back() {
        let (mut desk, sent, _) = away();
        for _ in 0..3 {
            send(&mut desk, key(30, true));
        }
        send(&mut desk, key(30, false));
        assert_eq!(*sent.borrow(), [key(30, true), key(30, false)]);
        send(&mut desk, key(ESC, true));
        send(&mut desk, key(ESC, false));
        send(&mut desk, key(97, true));
        send(&mut desk, key(56, true));
        assert_eq!(send(&mut desk, key(ESC, true)), Verdict::Back(999.0, 250.0), "where it left");
        assert_eq!(Rc::strong_count(&sent), 1, "control is dropped, which releases Ctrl and Alt there");
    }

    #[test]
    fn a_lost_or_removed_device_gives_the_pointer_back() {
        let (mut desk, _, broken) = away();
        *broken.borrow_mut() = true;
        assert_eq!(send(&mut desk, go(999.0, 250.0, 1.0, 0.0)), Verdict::Back(999.0, 250.0));
        let (mut desk, ..) = away();
        let gone = desk.on_event(go(999.0, 250.0, 1.0, 0.0), &MINE, &[], |_, _| None);
        assert_eq!(gone, Verdict::Back(999.0, 250.0));
    }
}
