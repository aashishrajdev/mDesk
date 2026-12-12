//! What only phones have: a touch screen to use as a trackpad, notifications, and a screen, to mirror or
//! to use as an extra one.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use quinn::{Connection, RecvStream};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{Receiver, Sender, channel, error::TrySendError};

use crate::{Button, Error, Event, Node, Result, proto};

/// What a finger did on a phone that is a trackpad and keyboard for a computer.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Act {
    Move(f64, f64),
    Scroll(i32, i32),
    Down(Button),
    Up(Button),
    /// Evdev codes, pressed in this order, then let go of.
    Keys(Vec<u16>),
    /// The same, ending with the key of a character.
    Combo(Vec<u16>, char),
    Text(String),
    /// The pointer to this place on the extra screen, as shares of its width and height.
    At(f64, f64),
}

/// A notification on a phone.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Notice {
    /// The phone's name for it. The same key again replaces it.
    pub key: String,
    pub app: String,
    pub title: String,
    pub text: String,
    /// Milliseconds since 1970.
    pub time: u64,
    /// Whether it can be answered with text.
    pub reply: bool,
    /// It appeared just now. False for what was there when the link came up.
    pub fresh: bool,
    /// A small PNG.
    pub icon: Vec<u8>,
}

/// A finger on the mirrored screen. Positions are shares of its width and height.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Touch {
    /// Down at the first point, along the others, then up. Takes this many milliseconds.
    Stroke(Vec<(f32, f32)>, u32),
    Text(String),
    Backspace,
    Enter,
    Back,
    Home,
    Recents,
    /// The phone's own screen at its darkest, or back as it was.
    Dim(bool),
}

/// One compressed frame of a screen: H.264 with start codes (Annex B).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u16,
    pub height: u16,
    /// Can be decoded without the ones before it.
    pub key: bool,
    /// Microseconds, from any start.
    pub time: u64,
    pub data: Vec<u8>,
}

/// Every stream that goes one way starts with this.
#[derive(Serialize, Deserialize)]
pub(crate) enum OneWay<P> {
    /// A turn of mouse and keyboard, and where the pointer starts.
    Input(P),
    Screen,
    Sound,
}

/// Enough for what comes while a key picture is on its way. More would only make pictures older.
const WAITING: usize = 8;

/// A screen of ours, on its way to one device. Dropping it ends the stream.
pub struct ScreenSender {
    pictures: Sender<Picture>,
    /// Pictures were left out, so the next one has to be a key picture.
    broken: AtomicBool,
    conn: Connection,
    pace: Mutex<Pace>,
}

/// How much of the full quality the link takes. Packets that wait in a router are answered late, and that shows
/// long before any get lost.
struct Pace {
    share: f32,
    quickest: Duration,
    next: Instant,
}

impl Pace {
    fn new(rtt: Duration) -> Self {
        Self { share: 1.0, quickest: rtt, next: Instant::now() }
    }

    fn update(&mut self, rtt: Duration, behind: bool, now: Instant) {
        if now < self.next {
            return;
        }
        // Creeps up, in case the way there is longer for good now.
        self.quickest = (self.quickest + Duration::from_micros(50)).min(rtt);
        let late = behind || rtt > self.quickest + Duration::from_millis(15);
        self.share = if late { (self.share * 0.7).max(0.1) } else { (self.share + 0.02).min(1.0) };
        // What is smaller now takes a moment to show.
        self.next = now + Duration::from_millis(if late { 150 } else { 50 });
    }
}

impl ScreenSender {
    /// The quality that the link takes now, in percent of the full bit rate.
    pub fn percent(&self) -> u8 {
        (self.pace.lock().unwrap().share * 100.0) as u8
    }

    /// Never blocks. False asks for a key picture soon: the link was too slow for this one.
    pub fn send(&self, picture: Picture) -> Result<bool> {
        let behind = self.pictures.capacity() + 1 < self.pictures.max_capacity();
        self.pace.lock().unwrap().update(self.conn.rtt(), behind, Instant::now());
        if self.broken.load(Relaxed) && !picture.key {
            return Ok(false);
        }
        match self.pictures.try_send(picture) {
            Ok(()) => {
                self.broken.store(false, Relaxed);
                Ok(true)
            }
            Err(TrySendError::Full(_)) => {
                self.broken.store(true, Relaxed);
                Ok(false)
            }
            Err(TrySendError::Closed(_)) => Err(Error::NotConnected),
        }
    }
}

/// What we play, on its way to one device: 48,000 times a second left and right, as 16 bit, low byte first.
/// Dropping it ends the stream.
pub struct SoundSender(Sender<Vec<u8>>);

impl SoundSender {
    /// Never blocks. Leaves out silence, and what the link is too slow for.
    pub fn send(&self, sound: Vec<u8>) -> Result<()> {
        if sound.iter().all(|b| *b == 0) {
            return if self.0.is_closed() { Err(Error::NotConnected) } else { Ok(()) };
        }
        match self.0.try_send(sound) {
            Err(TrySendError::Closed(_)) => Err(Error::NotConnected),
            _ => Ok(()),
        }
    }
}

impl Node {
    /// Starts sending a screen of ours to a connected device.
    pub fn share_screen(&self, fingerprint: &str) -> Result<ScreenSender> {
        // After clicks and messages, before files.
        let pictures = self.one_way(fingerprint, OneWay::Screen, 0)?;
        let conn = self.conn(fingerprint).ok_or(Error::NotConnected)?;
        Ok(ScreenSender { pictures, broken: AtomicBool::new(false), pace: Pace::new(conn.rtt()).into(), conn })
    }

    /// Starts sending what we play to a connected device.
    pub fn share_sound(&self, fingerprint: &str) -> Result<SoundSender> {
        // Before pictures: a late one is seen less than a gap is heard.
        Ok(SoundSender(self.one_way(fingerprint, OneWay::Sound, 1)?))
    }

    fn one_way<T: Serialize + Send + Sync + 'static>(&self, fingerprint: &str, what: OneWay<()>, priority: i32) -> Result<Sender<T>> {
        let conn = self.conn(fingerprint).ok_or(Error::NotConnected)?;
        let (parts, mut queue): (_, Receiver<T>) = channel(WAITING);
        self.runtime().spawn(async move {
            let mut stream = conn.open_uni().await?;
            stream.set_priority(priority)?;
            proto::write(&mut stream, &what).await?;
            loop {
                let part = tokio::select! {
                    // The other side closed it.
                    _ = stream.stopped() => return Ok(()),
                    part = queue.recv() => part,
                };
                let Some(part) = part else { break };
                proto::write(&mut stream, &part).await?;
            }
            let _ = stream.finish();
            Ok::<_, Error>(())
        });
        Ok(parts)
    }

    /// Passes on what a device plays until it ends.
    pub(crate) async fn receive_sound(self, from: Arc<str>, mut stream: RecvStream) {
        while let Ok(sound) = proto::read_max::<Vec<u8>>(&mut stream, 64 << 10).await {
            self.emit(Event::Sound { from: from.to_string(), sound });
        }
    }

    /// Passes on a device's screen until it ends.
    pub(crate) async fn receive_screen(self, from: Arc<str>, mut stream: RecvStream) {
        while let Ok(picture) = proto::read_max::<Picture>(&mut stream, 4 << 20).await {
            self.emit(Event::Picture { from: from.to_string(), picture: Some(picture) });
        }
        self.emit(Event::Picture { from: from.to_string(), picture: None });
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use tokio::net::UdpSocket;

    use super::*;
    use crate::{
        Message,
        test_util::{addr, next, node, paired},
    };

    fn picture(key: bool, time: u64) -> Picture {
        Picture { width: 1080, height: 2400, key, time, data: vec![7; 20_000] }
    }

    #[tokio::test]
    async fn a_screen_arrives_in_order_and_ends() {
        let ((a, _a_rx), (b, mut b_rx)) = paired().await;
        let screen = a.share_screen(b.fingerprint()).unwrap();
        for i in 0..5 {
            assert!(screen.send(picture(i == 0, i)).unwrap());
        }
        for i in 0..5 {
            let e = next(&mut b_rx, |e| matches!(e, Event::Picture { .. })).await;
            assert!(matches!(e, Event::Picture { picture: Some(p), .. } if p == picture(i == 0, i)));
        }
        drop(screen);
        next(&mut b_rx, |e| matches!(e, Event::Picture { picture: None, .. })).await;

        let sound = a.share_sound(b.fingerprint()).unwrap();
        sound.send(vec![0; 1920]).unwrap(); // nobody hears silence
        sound.send(vec![1, 2, 3, 4]).unwrap();
        let e = next(&mut b_rx, |e| matches!(e, Event::Sound { .. })).await;
        assert!(matches!(e, Event::Sound { sound, .. } if sound == [1, 2, 3, 4]));

        // The mouse and keyboard use the same kind of stream.
        let inputs = b.inputs();
        drop(a.control(b.fingerprint(), 3.0, 4.0).unwrap());
        let first = tokio::task::spawn_blocking(move || inputs.recv().unwrap()).await.unwrap();
        assert!(first.event.is_some());
    }

    /// Passes packets between two nodes as slowly as weak Wi-Fi: `rate` bytes a second, and no more than 256 KB waiting.
    async fn weak_wifi(to: SocketAddr, rate: f64) -> SocketAddr {
        let (near, far) = (UdpSocket::bind("127.0.0.1:0").await.unwrap(), UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let (addr, ends) = (near.local_addr().unwrap(), Arc::new([near, far]));
        let from = Arc::new(Mutex::new(None));
        for side in [0, 1] {
            let (ends, from) = (ends.clone(), from.clone());
            let (tx, mut rx) = channel::<(Instant, Vec<u8>)>(1000);
            let out = ends.clone();
            let back = from.clone();
            tokio::spawn(async move {
                while let Some((due, packet)) = rx.recv().await {
                    tokio::time::sleep_until(due.into()).await;
                    let to = if side == 0 { Some(to) } else { *back.lock().unwrap() };
                    let _ = out[1 - side].send_to(&packet, to.unwrap()).await;
                }
            });
            tokio::spawn(async move {
                let (mut buf, mut free) = ([0; 2000], Instant::now());
                loop {
                    let Ok((n, sender)) = ends[side].recv_from(&mut buf).await else { return };
                    if side == 0 {
                        *from.lock().unwrap() = Some(sender);
                    }
                    let now = Instant::now();
                    if free > now + Duration::from_secs_f64(256e3 / rate) {
                        continue; // no room
                    }
                    free = free.max(now) + Duration::from_secs_f64(n as f64 / rate);
                    let _ = tx.send((free + Duration::from_millis(2), buf[..n].to_vec())).await;
                }
            });
        }
        addr
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pictures_do_not_get_old_on_weak_wifi() {
        let ((a, mut a_rx), (b, _b_rx)) = (node("A").await, node("B").await);
        let wifi = weak_wifi(addr(&b), 2e6).await; // 16 Mbit/s
        a.pair(wifi, &b.open_pairing()).await.unwrap();
        next(&mut a_rx, |e| matches!(e, Event::Connected(_))).await;
        let (began, (a, fp, mut b_rx)) = (Instant::now(), (a, b.fingerprint().to_owned(), _b_rx));
        let screen = a.share_screen(&fp).unwrap();
        // 24 Mbit/s: more than goes through.
        let sender = tokio::spawn(async move {
            let (mut every, mut key) = (tokio::time::interval(Duration::from_micros(16_667)), true);
            for _ in 0..300 {
                every.tick().await;
                let data = vec![7; if key { 200_000 } else { 500 * usize::from(screen.percent()) }];
                let time = began.elapsed().as_micros() as u64;
                key = !screen.send(Picture { width: 1, height: 1, key, time, data }).unwrap();
            }
        });
        let mut ages = Vec::new();
        while let Event::Picture { picture: Some(p), .. } = next(&mut b_rx, |e| matches!(e, Event::Picture { .. })).await {
            ages.push(began.elapsed().as_micros() as u64 - p.time);
        }
        sender.await.unwrap();
        ages.sort();
        let (n, median, worst) = (ages.len(), ages[ages.len() / 2] / 1000, ages[ages.len() - 1] / 1000);
        eprintln!("{n} of 300 arrived, {median} ms old, at worst {worst} ms");
        assert!(n > 150 && median < 200, "{n} of 300 arrived, {median} ms old");
    }

    #[test]
    fn quality_follows_the_link() {
        let (ms, mut now) = (Duration::from_millis, Instant::now());
        let mut pace = Pace::new(ms(4));
        let mut run = |pace: &mut Pace, rtt, behind, time: u32| {
            for _ in 0..time / 10 {
                now += ms(10);
                pace.update(ms(rtt), behind, now);
            }
            pace.share
        };
        assert_eq!(run(&mut pace, 10, false, 1000), 1.0, "a little slower is fine");
        assert!(run(&mut pace, 40, false, 1000) < 0.2, "packets queue up");
        assert_eq!(run(&mut pace, 5, false, 3000), 1.0, "and back");
        assert_eq!(run(&mut pace, 5, true, 5000), 0.1, "never nothing");
    }

    #[tokio::test]
    async fn a_slow_link_skips_to_the_next_key_picture() {
        let ((a, _a_rx), (b, _b_rx)) = paired().await;
        let conn = a.conn(b.fingerprint()).unwrap();
        let (pictures, mut queue) = channel(1);
        let screen = ScreenSender { pictures, broken: AtomicBool::new(false), pace: Pace::new(conn.rtt()).into(), conn };
        assert!(screen.send(picture(true, 0)).unwrap());
        assert!(!screen.send(picture(false, 1)).unwrap(), "no room");
        queue.recv().await.unwrap();
        assert!(!screen.send(picture(false, 2)).unwrap(), "room, but it builds on the one that was left out");
        assert!(screen.send(picture(true, 3)).unwrap());
        assert_eq!(queue.recv().await.unwrap().time, 3);
        drop(queue);
        assert!(screen.send(picture(true, 4)).is_err());
    }

    #[tokio::test]
    async fn phone_messages_arrive() {
        let ((a, _a_rx), (b, mut b_rx)) = paired().await;
        let notice = Notice {
            key: "0|chat|1".into(), app: "Chat".into(), title: "Ana".into(), text: "Lunch?".into(),
            time: 1, reply: true, fresh: true, icon: vec![1, 2],
        };
        for message in [
            Message::Notice(notice),
            Message::Acts(vec![Act::Move(1.0, -2.5), Act::Combo(vec![29], 'c'), Act::At(0.5, 1.0)]),
            Message::Extend { size: Some((2360, 1640)), rate: 120, sound: true },
            Message::Mirror { on: true, sound: false },
            Message::NoScreen("Not allowed".into()),
            Message::Touch(Touch::Stroke(vec![(0.5, 0.5), (0.5, 0.1)], 200)),
            Message::Touch(Touch::Dim(true)),
            Message::Answer { key: "0|chat|1".into(), text: Some("Yes!".into()) },
        ] {
            a.send(b.fingerprint(), &message).await.unwrap();
            next(&mut b_rx, |e| matches!(e, Event::Message { message: m, .. } if *m == message)).await;
        }
    }
}
