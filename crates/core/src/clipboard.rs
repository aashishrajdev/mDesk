//! Clipboard content as it travels between devices. Reading and writing the OS clipboard is the
//! app's job; `Node::send` and the session's reader hold the size cap and the echo guard.

use serde::{Deserialize, Serialize};

/// The largest clipboard item sent or accepted: a big screenshot as PNG fits, a stray video doesn't.
pub const MAX_CLIP: usize = 32 << 20;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Clip {
    Text(String),
    /// A PNG, and its size in pixels.
    Image { png: Vec<u8>, width: u32, height: u32 },
}

impl Clip {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Image { png, .. } => png.len(),
        }
    }

    /// Identifies the content for the echo guard.
    pub(crate) fn hash(&self) -> blake3::Hash {
        match self {
            Self::Text(text) => blake3::hash(text.as_bytes()),
            Self::Image { png, .. } => blake3::hash(png),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering::Relaxed},
        },
        time::Duration,
    };

    use super::*;
    use crate::{
        Error, Event, Message,
        test_util::{next, node, pair, paired},
    };

    fn is_clip(e: &Event) -> bool {
        matches!(e, Event::Message { message: Message::Clipboard(_), .. })
    }

    #[tokio::test]
    async fn text_and_image_round_trip() {
        let ((a, _a_rx), (b, mut b_rx)) = paired().await;
        let image = Clip::Image { png: b"\x89PNG\r\n\x1a\n fake pixels".to_vec(), width: 3, height: 2 };
        for clip in [Clip::Text("héllo 👋".into()), image] {
            a.send(b.fingerprint(), &Message::Clipboard(clip.clone())).await.unwrap();
            let got = next(&mut b_rx, is_clip).await;
            assert_eq!(got, Event::Message { from: a.fingerprint().into(), message: Message::Clipboard(clip) });
        }
    }

    #[tokio::test]
    async fn oversize_rejected_by_sender_and_receiver() {
        let ((a, _a_rx), (b, mut b_rx)) = paired().await;
        let huge = Message::Clipboard(Clip::Text("x".repeat(MAX_CLIP + 1)));
        assert!(matches!(a.send(b.fingerprint(), &huge).await, Err(Error::TooLarge)));

        // A peer that skips its own check: the receiver drops the item and keeps the link.
        a.write_control(b.fingerprint(), &huge).await.unwrap();
        let small = Message::Clipboard(Clip::Text("small".into()));
        a.send(b.fingerprint(), &small).await.unwrap();
        assert_eq!(next(&mut b_rx, is_clip).await, Event::Message { from: a.fingerprint().into(), message: small });
    }

    #[tokio::test]
    async fn no_echo_across_three_devices() {
        let ((a, mut a_rx), (b, mut b_rx), (c, mut c_rx)) = (node("A").await, node("B").await, node("C").await);
        pair((&a, &mut a_rx), (&b, &mut b_rx)).await;
        pair((&a, &mut a_rx), (&c, &mut c_rx)).await;
        pair((&b, &mut b_rx), (&c, &mut c_rx)).await;

        // Each "app" writes what it receives to its clipboard, and its clipboard watcher then
        // offers that copy to every peer, exactly as a real clipboard watcher would.
        let received = Arc::new([const { AtomicUsize::new(0) }; 3]);
        for (i, (node, mut rx)) in [(a.clone(), a_rx), (b.clone(), b_rx), (c.clone(), c_rx)].into_iter().enumerate() {
            let received = received.clone();
            tokio::spawn(async move {
                while let Some(e) = rx.recv().await {
                    if let Event::Message { message, .. } = e {
                        received[i].fetch_add(1, Relaxed);
                        for peer in node.peers() {
                            node.send(&peer.fingerprint, &message).await.unwrap();
                        }
                    }
                }
            });
        }

        let copy = Message::Clipboard(Clip::Text("copied on A".into()));
        for peer in a.peers() {
            a.send(&peer.fingerprint, &copy).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let counts: Vec<_> = received.iter().map(|n| n.load(Relaxed)).collect();
        assert_eq!(counts, [0, 1, 1], "B and C get the copy once; nothing comes back");

        // A fresh copy of the same content on B is a real copy, not an echo.
        b.send(c.fingerprint(), &Message::Clipboard(Clip::Text("other".into()))).await.unwrap();
        b.send(c.fingerprint(), &copy).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let counts: Vec<_> = received.iter().map(|n| n.load(Relaxed)).collect();
        assert_eq!(counts, [0, 1, 3]);
    }
}
