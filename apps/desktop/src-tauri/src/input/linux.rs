//! Linux: picks Wayland or X11, whichever the desktop runs on.

use super::{InputEvent, KEY_SHIFT, Permission, Verdict, linux_wayland as wayland, linux_x11 as x11, us_key};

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

    pub fn position(&self) -> Option<(f64, f64)> {
        match self {
            Self::Wayland(_) => None,
            Self::X11(i) => i.position(),
        }
    }

    pub fn text(&mut self, text: &str) {
        for (code, shift) in text.chars().filter_map(us_key) {
            let mut key = |code, down| self.inject(InputEvent::Key { code, down });
            if shift {
                key(KEY_SHIFT, true);
            }
            key(code, true);
            key(code, false);
            if shift {
                key(KEY_SHIFT, false);
            }
        }
    }
}

/// X11 asks no permission. Wayland desktops ask by themselves when capture or injection starts.
pub fn permissions() -> Vec<Permission> {
    Vec::new()
}

pub fn request_permission() {}
