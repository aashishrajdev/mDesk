//! Linux with Wayland: the desktop keeps all input to itself and hands it out on request.
//!
//! The InputCapture portal gives us the mouse and keyboard once the pointer pushes against an outer
//! screen edge, until we give them back. The RemoteDesktop portal lets us inject. Both ask the user
//! first. The events themselves travel over a socket that speaks the libei protocol.

use super::{Button, Held, InputEvent, Verdict};
use ashpd::desktop::input_capture::{Barrier, Capabilities, CreateSessionOptions, InputCapture, ReleaseOptions};
use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::{PersistMode, Session};
use futures_util::{Stream, StreamExt};
use reis::ei;
use reis::ei::button::ButtonState;
use reis::ei::handshake::ContextType;
use reis::ei::keyboard::KeyState;
use reis::event::{Device, DeviceCapability, EiEvent};
use std::error::Error;
use std::io::Write;
use std::num::NonZero;
use std::os::unix::{fs::OpenOptionsExt, net::UnixStream};
use std::path::PathBuf;
use std::pin::pin;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
type Handler = Box<dyn FnMut(InputEvent) -> Verdict + Send>;

const UNSUPPORTED: &str = "Wayland input needs GNOME 45+ / Plasma 6.1+, or log in with X11";
/// The evdev codes of mouse buttons follow each other from here, in the order of `Button`.
const BTN_LEFT: u32 = 0x110;
const BUTTONS: [Button; 5] = [Button::Left, Button::Right, Button::Middle, Button::Back, Button::Forward];
/// A wheel notch is 120 units, and scrolls 3 lines of 10 px.
const WHEEL_PER_PIXEL: f64 = 4.0;

/// Captures local input until dropped. Events only come once the pointer pushes against an outer
/// screen edge, and stop when the handler returns anything but `Verdict::There`.
pub struct Capture {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn start(handler: impl FnMut(InputEvent) -> Verdict + Send + 'static) -> std::result::Result<Capture, String> {
    let portal = tauri::async_runtime::block_on(InputCapture::new()).map_err(|e| {
        eprintln!("no input capture portal: {e}");
        UNSUPPORTED.to_string()
    })?;
    let (stop, stopped) = oneshot::channel();
    // Its own thread, because the event stream can't move between threads.
    let thread = thread::spawn(move || {
        if let Err(e) = tauri::async_runtime::block_on(capture(portal, Box::new(handler), stopped)) {
            eprintln!("input capture stopped: {e}");
        }
    });
    Ok(Capture { stop: Some(stop), thread: Some(thread) })
}

async fn capture(portal: InputCapture, mut handler: Handler, mut stopped: oneshot::Receiver<()>) -> Result<()> {
    let wanted = CreateSessionOptions::default().set_capabilities(Capabilities::KEYBOARD | Capabilities::POINTER);
    // shortcut: the desktop may ask the user at every start; newer portals can remember the answer.
    let (session, _) = tokio::select! {
        session = portal.create_session(None, wanted) => session?,
        _ = &mut stopped => return Ok(()),
    };
    let result = tokio::select! {
        result = follow(&portal, &session, &mut handler) => result,
        _ = &mut stopped => Ok(()),
    };
    // Always, or the desktop would keep handing us the input.
    let _ = session.close().await;
    result
}

async fn follow(portal: &InputCapture, session: &Session<InputCapture>, handler: &mut Handler) -> Result<()> {
    let activated = portal.receive_activated().await?.map(|a| (a.activation_id(), a.cursor_position()));
    let mut screens_changed = pin!(portal.receive_zones_changed().await?);
    let mut closed = pin!(session.receive_closed().await?);
    let socket = UnixStream::from(portal.connect_to_eis(session, Default::default()).await?);
    watch_edges(portal, session).await?;
    let release = async |id: Option<u32>, at: (f64, f64)| -> Result<()> {
        let options = ReleaseOptions::default().set_activation_id(id).set_cursor_position(at);
        Ok(portal.release(session, options).await?)
    };
    let mut events = pin!(receive(socket, activated, release, handler));
    loop {
        tokio::select! {
            result = &mut events => return result,
            Some(_) = screens_changed.next() => {
                let _ = portal.disable(session, Default::default()).await;
                watch_edges(portal, session).await?;
            }
            _ = closed.next() => return Err("the desktop ended it".into()),
        }
    }
}

/// Asks for the input when the pointer pushes against an outer edge of the desktop.
async fn watch_edges(portal: &InputCapture, session: &Session<InputCapture>) -> Result<()> {
    let zones = portal.zones(session, Default::default()).await?.response()?;
    let screens: Vec<_> =
        zones.regions().iter().map(|r| (r.x_offset(), r.y_offset(), r.width() as i32, r.height() as i32)).collect();
    let edges: Vec<Barrier> =
        edges(&screens).into_iter().zip(1..).filter_map(|(e, n)| Some(Barrier::new(NonZero::new(n)?, e))).collect();
    let set = portal.set_pointer_barriers(session, &edges, zones.zone_set(), Default::default()).await?.response()?;
    if set.failed_barriers().len() >= edges.len() {
        return Err("the desktop accepted none of its screen edges".into());
    }
    Ok(portal.enable(session, Default::default()).await?)
}

/// The four sides of each screen (x, y, width, height), as lines. The desktop turns down the ones
/// between two screens.
/// shortcut: every outer edge takes the pointer for a moment, also those that lead nowhere; pass
/// the sides that have a device if people notice.
fn edges(screens: &[(i32, i32, i32, i32)]) -> Vec<(i32, i32, i32, i32)> {
    let sides = |&(x, y, w, h): &(i32, i32, i32, i32)| {
        let (right, bottom) = (x + w, y + h);
        [(x, y, x, bottom - 1), (right, y, right, bottom - 1), (x, y, right - 1, y), (x, bottom, right - 1, bottom)]
    };
    screens.iter().flat_map(sides).collect()
}

/// Hands captured events to `handler` until the desktop closes the socket. `activated` tells the
/// id and pointer position of each time the input becomes ours; `release` gives it back.
async fn receive(
    socket: UnixStream,
    activated: impl Stream<Item = (Option<u32>, Option<(f32, f32)>)>,
    mut release: impl AsyncFnMut(Option<u32>, (f64, f64)) -> Result<()>,
    handler: &mut Handler,
) -> Result<()> {
    let context = ei::Context::new(socket)?;
    let (_connection, mut events) = context.handshake_tokio("mDesk", ContextType::Receiver).await?;
    let mut activated = pin!(activated);
    let (mut ours, mut id, mut at) = (false, None, (0.0, 0.0));
    let (mut pressed, mut rest) = (Held::default(), (0.0, 0.0));
    while let Some(ev) = events.next().await {
        match ev? {
            EiEvent::SeatAdded(s) => {
                use DeviceCapability::{Button, Keyboard, Pointer, Scroll};
                s.seat.bind_capabilities(Pointer | Button | Scroll | Keyboard);
                context.flush()?;
            }
            EiEvent::DeviceStartEmulating(s) => {
                // The position comes another way, so it can be late. Never wait long: the user's
                // input goes nowhere meanwhile.
                let position = async {
                    while id != Some(s.sequence) {
                        let Some((new, position)) = activated.next().await else { break };
                        id = new.or(Some(s.sequence));
                        at = position.map_or(at, |(x, y)| (x.into(), y.into()));
                    }
                };
                let _ = tokio::time::timeout(Duration::from_millis(500), position).await;
                ours = true;
            }
            EiEvent::DeviceStopEmulating(_) | EiEvent::DevicePaused(_) | EiEvent::DeviceRemoved(_) => {
                ours = false;
                // We won't see these keys come up any more.
                pressed.release_all().into_iter().for_each(|ev| _ = handler(ev));
            }
            ev if ours => {
                let Some(ev) = from_ei(&ev, at, &mut rest) else { continue };
                pressed.update(ev);
                let to = match handler(ev) {
                    Verdict::There => None,
                    Verdict::Here => Some(at),
                    Verdict::Back(x, y) => Some((x, y)),
                };
                if let Some(to) = to {
                    ours = false;
                    release(id, to).await?;
                    pressed.release_all().into_iter().for_each(|ev| _ = handler(ev));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `at` is where the pointer rests while its input is ours, and `rest` what is left of scrolling
/// after whole pixels.
/// Held keys don't repeat here. The computer that gets them repeats them.
fn from_ei(ev: &EiEvent, at: (f64, f64), rest: &mut (f64, f64)) -> Option<InputEvent> {
    // Wayland counts down and right as positive; we count up and left, as macOS does.
    let mut scroll = |dx: f64, dy: f64| {
        *rest = (rest.0 - dx, rest.1 - dy);
        let whole = (rest.0.trunc(), rest.1.trunc());
        *rest = (rest.0 - whole.0, rest.1 - whole.1);
        (whole != (0.0, 0.0)).then_some(InputEvent::Scroll { dx: whole.0 as i32, dy: whole.1 as i32 })
    };
    match ev {
        EiEvent::PointerMotion(m) => {
            let (dx, dy) = (f64::from(m.dx), f64::from(m.dy));
            Some(InputEvent::MouseMove { x: at.0 + dx, y: at.1 + dy, dx, dy })
        }
        EiEvent::Button(b) => {
            let button = *BUTTONS.get(b.button.checked_sub(BTN_LEFT)? as usize)?;
            Some(InputEvent::Button { button, down: b.state == ButtonState::Press })
        }
        EiEvent::ScrollDelta(s) => scroll(s.dx.into(), s.dy.into()),
        EiEvent::ScrollDiscrete(s) => {
            scroll(f64::from(s.discrete_dx) / WHEEL_PER_PIXEL, f64::from(s.discrete_dy) / WHEEL_PER_PIXEL)
        }
        EiEvent::KeyboardKey(k) => {
            Some(InputEvent::Key { code: k.key.try_into().ok()?, down: k.state == KeyState::Press })
        }
        _ => None,
    }
}

/// Sends events as if they came from this computer's own mouse and keyboard, once the user agrees.
pub struct Injector {
    queue: mpsc::UnboundedSender<InputEvent>,
    held: Held,
}

impl Default for Injector {
    fn default() -> Self {
        let (queue, events) = mpsc::unbounded_channel();
        thread::spawn(move || {
            if let Err(e) = tauri::async_runtime::block_on(control(events)) {
                eprintln!("can't inject input: {e}");
            }
        });
        Self { queue, held: Held::default() }
    }
}

impl Injector {
    pub fn inject(&mut self, ev: InputEvent) {
        // The desktop repeats held keys by itself; passing the sender's repeats on would double them.
        if self.held.0.contains(&ev) {
            return;
        }
        self.held.update(ev);
        let _ = self.queue.send(ev);
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        // The thread sends these on, and then finds the queue closed and ends.
        for ev in self.held.release_all() {
            self.inject(ev);
        }
    }
}

async fn control(mut events: mpsc::UnboundedReceiver<InputEvent>) -> Result<()> {
    let portal = RemoteDesktop::new().await?;
    if portal.version() < 2 {
        return Err(UNSUPPORTED.into());
    }
    let session = portal.create_session(Default::default()).await?;
    let result = async {
        let saved = token_file().and_then(|f| std::fs::read_to_string(f).ok());
        let options = SelectDevicesOptions::default()
            .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
            .set_persist_mode(PersistMode::ExplicitlyRevoked)
            .set_restore_token(saved.as_deref());
        portal.select_devices(&session, options).await?.response()?;
        let allowed = portal.start(&session, None, Default::default()).await?.response()?;
        if let Some(token) = allowed.restore_token()
            && let Err(e) = save_token(token)
        {
            eprintln!("the desktop will ask again next time: {e}");
        }
        let socket = UnixStream::from(portal.connect_to_eis(&session, Default::default()).await?);
        // What came in while the user was still deciding must not be typed now, all at once.
        while events.try_recv().is_ok() {}
        send(socket, events).await
    }
    .await;
    let _ = session.close().await;
    result
}

/// Lets the desktop recognize mDesk, so it asks the user only once. Every token works one time.
fn token_file() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|d| d.is_absolute());
    let data = data.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
    Some(data.join("dev.mdesk.app/remote-desktop-token"))
}

fn save_token(token: &str) -> Result<()> {
    let file = token_file().ok_or("no home folder")?;
    std::fs::create_dir_all(file.parent().ok_or("no folder")?)?;
    let mut options = std::fs::OpenOptions::new();
    Ok(options.write(true).create(true).truncate(true).mode(0o600).open(file)?.write_all(token.as_bytes())?)
}

/// Passes events on to the desktop until the queue or the socket closes.
async fn send(socket: UnixStream, mut queue: mpsc::UnboundedReceiver<InputEvent>) -> Result<()> {
    let context = ei::Context::new(socket)?;
    let (connection, mut events) = context.handshake_tokio("mDesk", ContextType::Sender).await?;
    // The devices that take input right now.
    let mut devices: Vec<Device> = Vec::new();
    let mut sequence = 0;
    loop {
        tokio::select! {
            // In this order, so nothing is sent to a device that is already gone.
            biased;
            ev = events.next() => match ev.transpose()? {
                None => return Ok(()),
                Some(EiEvent::SeatAdded(s)) => {
                    use DeviceCapability::{Button, Keyboard, Pointer, PointerAbsolute, Scroll};
                    s.seat.bind_capabilities(Pointer | PointerAbsolute | Button | Scroll | Keyboard);
                }
                Some(EiEvent::DeviceResumed(d)) => {
                    sequence += 1;
                    d.device.device().start_emulating(d.serial, sequence);
                    devices.push(d.device);
                }
                Some(EiEvent::DevicePaused(d)) => devices.retain(|x| *x != d.device),
                Some(EiEvent::DeviceRemoved(d)) => devices.retain(|x| *x != d.device),
                Some(_) => {}
            },
            ev = queue.recv() => match ev {
                None => return Ok(()),
                Some(ev) => if let Some(device) = emit(&devices, ev) {
                    device.device().frame(connection.serial(), now());
                },
            },
        }
        match context.flush() {
            // The desktop is busy. What is left goes out with the next event.
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            flushed => flushed?,
        }
    }
}

/// Sends `ev` through the device that can, and returns it. None when the desktop offers none.
fn emit(devices: &[Device], ev: InputEvent) -> Option<&Device> {
    fn with<T: ei::Interface>(devices: &[Device]) -> Option<(&Device, T)> {
        devices.iter().find_map(|d| Some((d, d.interface()?)))
    }
    Some(match ev {
        InputEvent::MouseMove { x, y, dx, dy } => {
            let inside = |start: u32, size: u32, v: f64| v >= f64::from(start) && v < f64::from(start) + f64::from(size);
            let on_screen = devices.iter().find_map(|d| {
                let pointer = d.interface::<ei::PointerAbsolute>()?;
                let inside = d.regions().iter().any(|r| inside(r.x, r.width, x) && inside(r.y, r.height, y));
                inside.then_some((d, pointer))
            });
            if let Some((device, pointer)) = on_screen {
                pointer.motion_absolute(x as f32, y as f32);
                device
            } else {
                // shortcut: without a device for positions the pointer moves from wherever it is, so it
                // can drift from where the sender thinks; check on real desktops.
                let (device, pointer) = with::<ei::Pointer>(devices)?;
                pointer.motion_relative(dx as f32, dy as f32);
                device
            }
        }
        InputEvent::Button { button, down } => {
            let (device, buttons) = with::<ei::Button>(devices)?;
            buttons.button(BTN_LEFT + button as u32, if down { ButtonState::Press } else { ButtonState::Released });
            device
        }
        InputEvent::Scroll { dx, dy } => {
            let (device, scroll) = with::<ei::Scroll>(devices)?;
            scroll.scroll(-dx as f32, -dy as f32);
            device
        }
        InputEvent::Key { code, down } => {
            let (device, keyboard) = with::<ei::Keyboard>(devices)?;
            keyboard.key(code.into(), if down { KeyState::Press } else { KeyState::Released });
            device
        }
    })
}

/// Microseconds on the clock that the desktop uses for input.
fn now() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use reis::PendingRequestResult;
    use reis::eis;
    use reis::handshake::EisHandshaker;
    use reis::request::{Connection, DeviceCapability as Cap, EisRequest, EisRequestConverter};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    /// Plays the desktop's side of the socket on its own thread. `react` gets each request.
    fn desktop(socket: UnixStream, mut react: impl FnMut(&Connection, EisRequest) -> bool + Send + 'static) -> JoinHandle<()> {
        thread::spawn(move || {
            let context = eis::Context::new(socket).unwrap();
            let mut handshaker = EisHandshaker::new(&context, 1);
            let mut converter: Option<EisRequestConverter> = None;
            let started = Instant::now();
            loop {
                assert!(started.elapsed() < Duration::from_secs(5), "the fake desktop waited too long");
                let open = !context.read().is_err_and(|e| e.kind() == std::io::ErrorKind::UnexpectedEof);
                while let Some(request) = context.pending_request() {
                    let PendingRequestResult::Request(request) = request else { panic!("a broken request") };
                    if let Some(converter) = &mut converter {
                        converter.handle_request(request).expect("a valid request");
                    } else if let Some(done) = handshaker.handle_request(request).unwrap() {
                        let new = EisRequestConverter::new(&context, done, 1);
                        let all = Cap::Pointer | Cap::PointerAbsolute | Cap::Button | Cap::Scroll | Cap::Keyboard;
                        let _ = new.handle().add_seat(Some("seat"), all);
                        converter = Some(new);
                    }
                }
                while let Some((on, request)) = converter.as_mut().and_then(|c| Some((c.handle().clone(), c.next_request()?))) {
                    if !react(&on, request) {
                        let _ = context.flush();
                        return;
                    }
                }
                let _ = context.flush();
                if !open {
                    return;
                }
                thread::sleep(Duration::from_millis(1));
            }
        })
    }

    fn run<T>(test: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(test)
    }

    #[test]
    fn edges_surround_every_screen() {
        assert_eq!(
            edges(&[(1920, 0, 100, 50)]),
            [(1920, 0, 1920, 49), (2020, 0, 2020, 49), (1920, 0, 2019, 0), (1920, 50, 2019, 50)]
        );
    }

    #[test]
    fn captures_until_the_handler_gives_the_input_back() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let fake = desktop(theirs, |_, request| {
            let EisRequest::Bind(bind) = request else { return true };
            let mouse = bind.seat.add_device(Some("mouse"), eis::device::DeviceType::Virtual, Cap::Pointer | Cap::Button | Cap::Scroll, |_| {});
            let keyboard = bind.seat.add_device(Some("keys"), eis::device::DeviceType::Virtual, Cap::Keyboard.into(), |_| {});
            let key = |code, state| {
                keyboard.interface::<eis::Keyboard>().unwrap().key(code, state);
                keyboard.frame(1);
            };
            mouse.resumed();
            keyboard.resumed();
            mouse.start_emulating(7);
            keyboard.start_emulating(7);
            mouse.interface::<eis::Pointer>().unwrap().motion_relative(5.0, -3.0);
            mouse.frame(1);
            mouse.interface::<eis::Scroll>().unwrap().scroll_discrete(0, 120);
            mouse.frame(1);
            mouse.interface::<eis::Button>().unwrap().button(0x111, eis::button::ButtonState::Press);
            mouse.frame(1);
            key(30, eis::keyboard::KeyState::Press);
            key(1, eis::keyboard::KeyState::Press); // the handler lets go at this one
            key(1, eis::keyboard::KeyState::Released); // already on its way, and no longer ours
            false
        });
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let esc = |down| InputEvent::Key { code: 1, down };
        let mut handler: Handler = Box::new(move |ev| {
            log.lock().unwrap().push(ev);
            if ev == esc(true) { Verdict::Back(1900.0, 400.0) } else { Verdict::There }
        });
        let mut released = Vec::new();
        // An old activation still waits in line; then comes the one the events belong to.
        let activated = stream::iter([(Some(6), Some((1.0, 1.0))), (Some(7), Some((1919.0, 500.0)))]).chain(stream::pending());
        let release = async |id, at| {
            released.push((id, at));
            Ok(())
        };
        run(receive(ours, activated, release, &mut handler)).unwrap();
        fake.join().unwrap();
        let right = |down| InputEvent::Button { button: Button::Right, down };
        let a = |down| InputEvent::Key { code: 30, down };
        assert_eq!(
            *seen.lock().unwrap(),
            [
                InputEvent::MouseMove { x: 1924.0, y: 497.0, dx: 5.0, dy: -3.0 },
                InputEvent::Scroll { dx: 0, dy: -30 },
                right(true),
                a(true),
                esc(true),
                // Nothing stays pressed on the other computer.
                right(false),
                a(false),
                esc(false),
            ]
        );
        assert_eq!(released, [(Some(7), (1900.0, 400.0))]);
    }

    #[test]
    fn a_missing_position_never_locks_the_user_out() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let fake = desktop(theirs, |_, request| {
            let EisRequest::Bind(bind) = request else { return true };
            let keyboard = bind.seat.add_device(None, eis::device::DeviceType::Virtual, Cap::Keyboard.into(), |_| {});
            keyboard.resumed();
            keyboard.start_emulating(3);
            keyboard.interface::<eis::Keyboard>().unwrap().key(30, eis::keyboard::KeyState::Press);
            keyboard.frame(1);
            false
        });
        let mut handler: Handler = Box::new(|_| Verdict::Here);
        let mut released = 0;
        let release = async |_, _| {
            released += 1;
            Ok(())
        };
        run(receive(ours, stream::pending(), release, &mut handler)).unwrap();
        fake.join().unwrap();
        assert_eq!(released, 1);
    }

    #[test]
    fn injects_positions_keys_and_scrolling() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let log = got.clone();
        let (ready, is_ready) = oneshot::channel();
        let mut ready = Some(ready);
        let fake = desktop(theirs, move |_, request| {
            let entry = match request {
                EisRequest::Bind(bind) => {
                    let screen = |d: &reis::request::Device| d.device().region(0, 0, 1920, 1080, 1.0);
                    let caps = Cap::Pointer | Cap::PointerAbsolute | Cap::Button | Cap::Scroll;
                    bind.seat.add_device(Some("mouse"), eis::device::DeviceType::Virtual, caps, screen).resumed();
                    bind.seat.add_device(Some("keys"), eis::device::DeviceType::Virtual, Cap::Keyboard.into(), |_| {}).resumed();
                    return true;
                }
                EisRequest::DeviceStartEmulating(s) => {
                    if s.device.name() == Some("keys") {
                        let _ = ready.take().unwrap().send(());
                    }
                    return true;
                }
                EisRequest::PointerMotionAbsolute(m) => format!("at {} {}", m.dx_absolute, m.dy_absolute),
                EisRequest::PointerMotion(m) => format!("by {} {}", m.dx, m.dy),
                EisRequest::Button(b) => format!("button {:#x} {:?}", b.button, b.state),
                EisRequest::ScrollDelta(s) => format!("scroll {} {}", s.dx, s.dy),
                EisRequest::KeyboardKey(k) => format!("key {} {:?}", k.key, k.state),
                _ => return true,
            };
            log.lock().unwrap().push(entry);
            true
        });
        let (queue, events) = mpsc::unbounded_channel();
        let mut injector = Injector { queue, held: Held::default() };
        run(async {
            let typing = async {
                is_ready.await.unwrap();
                injector.inject(InputEvent::MouseMove { x: 300.0, y: 200.0, dx: 1.0, dy: 2.0 });
                injector.inject(InputEvent::MouseMove { x: 5000.0, y: 200.0, dx: 1.0, dy: 2.0 });
                injector.inject(InputEvent::Button { button: Button::Forward, down: true });
                injector.inject(InputEvent::Scroll { dx: 0, dy: 30 });
                injector.inject(InputEvent::Key { code: 30, down: true });
                injector.inject(InputEvent::Key { code: 30, down: true }); // a repeat
                drop(injector); // lets go of what is still held
            };
            let (sent, ()) = tokio::join!(send(ours, events), typing);
            sent.unwrap();
        });
        fake.join().unwrap();
        assert_eq!(
            *got.lock().unwrap(),
            [
                "at 300 200",
                "by 1 2", // off every screen it knows
                "button 0x114 Press",
                "scroll 0 -30",
                "key 30 Press",
                "button 0x114 Released",
                "key 30 Released",
            ]
        );
    }
}
