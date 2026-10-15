//! Paired peers, kept in `peers.json` in the app's data folder.

use std::{
    fs,
    io::{self, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{DeviceKind, Result};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Peer {
    pub name: String,
    pub kind: DeviceKind,
    /// SHA-256 of the peer's certificate, lowercase hex. The only thing we trust it by.
    pub fingerprint: String,
    /// Where we last reached it.
    pub addr: SocketAddr,
}

pub(crate) struct Store {
    path: PathBuf,
    peers: Vec<Peer>,
}

impl Store {
    pub(crate) fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("peers.json");
        // A corrupt file is an error, not an empty list: silently dropping it would unpair everything.
        let peers = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { path, peers })
    }

    pub(crate) fn get(&self, fingerprint: &str) -> Option<&Peer> {
        self.peers.iter().find(|p| p.fingerprint == fingerprint)
    }

    pub(crate) fn list(&self) -> &[Peer] {
        &self.peers
    }

    pub(crate) fn upsert(&mut self, peer: Peer) -> Result<()> {
        self.peers.retain(|p| p.fingerprint != peer.fingerprint);
        self.peers.push(peer);
        self.save()
    }

    /// Returns whether the peer was there.
    pub(crate) fn remove(&mut self, fingerprint: &str) -> Result<bool> {
        let before = self.peers.len();
        self.peers.retain(|p| p.fingerprint != fingerprint);
        if self.peers.len() == before {
            return Ok(false);
        }
        self.save()?;
        Ok(true)
    }

    fn save(&self) -> Result<()> {
        Ok(write_atomic(&self.path, &serde_json::to_vec_pretty(&self.peers)?)?)
    }
}

/// Writes via a synced temp file and a rename, so a crash leaves the old file or the new one,
/// never half of one. Owner-only on Unix, since it is also used for the private key.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = fs::OpenOptions::new();
    file.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
    let mut file = file.open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::test_dir;

    #[test]
    fn peers_persist_and_unpair_removes() {
        let dir = test_dir();
        fs::create_dir_all(&dir).unwrap();
        let peer = Peer {
            name: "Mac".into(),
            kind: DeviceKind::Mac,
            fingerprint: "ab".repeat(32),
            addr: "192.168.1.2:47123".parse().unwrap(),
        };
        Store::load(&dir).unwrap().upsert(peer.clone()).unwrap();
        let mut store = Store::load(&dir).unwrap();
        assert_eq!((store.list().len(), store.get(&peer.fingerprint)), (1, Some(&peer)));
        assert!(store.remove(&peer.fingerprint).unwrap());
        assert!(Store::load(&dir).unwrap().list().is_empty());
    }
}
