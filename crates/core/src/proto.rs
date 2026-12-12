//! Wire format: postcard-encoded values, each framed by a 4-byte big-endian length.
//! Never change the framing or `Message::Hello`, or older peers can't even say they're out of date.

#[cfg(target_os = "ios")]
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use quinn::{RecvStream, SendStream};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    Clip, Error, Result, Screen, Side,
    phone::{Act, Notice, Touch},
};

/// Bump on any incompatible wire change. Peers on another version get `Error::VersionMismatch`.
pub const PROTOCOL_VERSION: u32 = 4;

/// Caps what a peer can make us allocate for one frame.
const MAX_FRAME: usize = 16 << 20;

/// Whether this is an iPad. Only the app can tell, so it says so before it starts the node.
#[cfg(target_os = "ios")]
pub static IPAD: AtomicBool = AtomicBool::new(false);

/// Sent by its place in this list, so add at the end. Devices before 0.3 don't know iPhones and iPads.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    Mac,
    Windows,
    Linux,
    Android,
    Iphone,
    Ipad,
}

impl DeviceKind {
    /// Phones and tablets from Apple: mDesk runs there only while it is open, and can't move a pointer.
    pub fn is_ios(self) -> bool {
        matches!(self, Self::Iphone | Self::Ipad)
    }

    /// Phones and tablets: what a person holds next to a computer.
    pub fn is_handheld(self) -> bool {
        self == Self::Android || self.is_ios()
    }

    pub(crate) fn this() -> Self {
        #[cfg(target_os = "ios")]
        return if IPAD.load(Relaxed) { Self::Ipad } else { Self::Iphone };
        #[cfg(not(target_os = "ios"))]
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "android") {
            Self::Android
        } else {
            Self::Linux
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Mac => "mac",
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Android => "android",
            Self::Iphone => "iphone",
            Self::Ipad => "ipad",
        }
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        [Self::Mac, Self::Windows, Self::Linux, Self::Android, Self::Iphone, Self::Ipad].into_iter().find(|k| k.as_str() == s)
    }
}

/// Messages on a session's control stream.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Message {
    /// First frame each way. Must stay variant 0 with `version` first: postcard ignores trailing
    /// fields, so every version can read every other version's Hello.
    Hello { version: u32 },
    /// The sender unpaired us: forget it too.
    Unpair,
    /// Clipboard content, up to `MAX_CLIP`.
    Clipboard(Clip),
    /// Where the sender now sits, seen from the receiver. None stops sharing mouse and keyboard.
    Side(Option<Side>),
    /// The size of the sender's desktop. An empty one says that it can't take the mouse any more.
    Screen(Screen),
    /// Phone to computer: what fingers do on its trackpad. An empty list says they are still down.
    Acts(Vec<Act>),
    /// Computer to phone: its system doesn't let mDesk click and type yet.
    Blocked,
    /// Phone to computer: a notification appeared, or changed.
    Notice(Notice),
    /// Phone to computer: the notification with this key is gone.
    NoticeGone(String),
    /// Computer to phone: answer a notification, or swipe it away when there is no text.
    Answer { key: String, text: Option<String> },
    /// Computer to phone: show me your screen, or stop. With `sound`, what it plays is heard here instead.
    Mirror { on: bool, sound: bool },
    /// Computer to phone: a finger, or a key, on the mirrored screen.
    Touch(Touch),
    /// iPhone or iPad to computer: send what you copied last. It heard nothing while it was closed.
    WantClipboard,
    /// Phone or tablet to computer: use me as an extra screen, this many pixels wide and high, with up to `rate`
    /// pictures a second. The same again asks for a key picture. None stops it. With `sound`, what the computer plays
    /// is heard on it instead.
    Extend { size: Option<(u16, u16)>, rate: u8, sound: bool },
    /// Computer to phone or tablet: why it has no screen for it.
    NoScreen(String),
    /// What the sender is called: after every Hello, and when its user changes it.
    Name(String),
}

pub(crate) async fn write<T: Serialize>(send: &mut SendStream, msg: &T) -> Result<()> {
    let mut frame = postcard::to_extend(msg, vec![0; 4])?;
    let len = u32::try_from(frame.len() - 4).map_err(|_| Error::Protocol)?;
    frame[..4].copy_from_slice(&len.to_be_bytes());
    Ok(send.write_all(&frame).await?)
}

pub(crate) async fn read<T: DeserializeOwned>(recv: &mut RecvStream) -> Result<T> {
    read_max(recv, MAX_FRAME).await
}

/// Reads one frame of at most `max` bytes.
pub(crate) async fn read_max<T: DeserializeOwned>(recv: &mut RecvStream, max: usize) -> Result<T> {
    let mut len = [0; 4];
    recv.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > max {
        return Err(Error::Protocol);
    }
    let mut body = vec![0; len];
    recv.read_exact(&mut body).await?;
    Ok(postcard::from_bytes(&body)?)
}
