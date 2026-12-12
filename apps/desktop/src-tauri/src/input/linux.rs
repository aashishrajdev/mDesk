//! Linux: picks Wayland or X11, whichever the desktop runs on.

use super::{InputEvent, Permission, Verdict, linux_wayland as wayland, linux_x11 as x11};

/// Captures local input until dropped.
pub type Capture = Box<dyn Send>;

/// An X11 server also runs under Wayland, but it only sees the input of X11 apps.
fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty())
}

pub fn start(handler: impl FnMut(InputEvent) -> Verdict + Send + 'static) -> Result<Capture, String> {
    Ok(if is_wayland() { Box::new(wayland::start(handler)?) } else { Box::new(x11::start(handler)?) })
}

pub enum Injector {
    Wayland(wayland::Injector),
    X11(Box<x11::Injector>),
}

impl Default for Injector {
    fn default() -> Self {
        if is_wayland() { Self::Wayland(Default::default()) } else { Self::X11(Default::default()) }
    }
}

impl Injector {
    pub fn inject(&mut self, ev: InputEvent) {
        match self {
            Self::Wayland(i) => i.inject(ev),
            Self::X11(i) => i.inject(ev),
        }
    }
}

/// X11 asks no permission. Wayland desktops ask by themselves when capture or injection starts.
pub fn permissions() -> Vec<Permission> {
    Vec::new()
}

pub fn request_permission() {}
