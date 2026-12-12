//! shortcut: only a Mac can add a screen so far; Windows and Linux are Task 33.

use mdesk_core::{Screen, ScreenSender};

pub enum Extra {}

pub fn warm() {}

impl Extra {
    pub fn start(_: &str, _: u32, _: (u16, u16), _: ScreenSender, _: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        Err("Only a Mac can add a screen so far.".into())
    }

    pub fn size(&self) -> (u16, u16) {
        match *self {}
    }

    pub fn refresh(&self) {
        match *self {}
    }

    pub fn bounds(&self) -> Screen {
        match *self {}
    }
}
