//! Sends files, and sums up the transfers of each device for the UI.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::{net::Net, web};

/// Files that start this soon after the last one ended count as the same batch. A sender's files
/// arrive one by one, with small gaps.
const SAME_BATCH: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Transfers(Mutex<Batches>);

#[derive(Default)]
struct Batches {
    batches: Vec<Batch>,
    running: HashMap<u64, Running>,
}

/// The files going one way between us and one device.
struct Batch {
    peer: String,
    incoming: bool,
    files: usize,
    ended: usize,
    failed: usize,
    error: Option<String>,
    ended_at: Instant,
}

struct Running {
    peer: String,
    incoming: bool,
    /// How much of it is done, 0 to 1.
    share: f64,
}

impl Transfers {
    fn lock(&self) -> MutexGuard<'_, Batches> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns whether the device was idle until now, so the UI should look.
    pub fn progress(&self, id: u64, peer: &str, incoming: bool, done: u64, total: u64) -> bool {
        let mut b = self.lock();
        let woke = b.start(id, peer, incoming);
        if let Some(r) = b.running.get_mut(&id) {
            r.share = if total == 0 { 0.0 } else { done as f64 / total as f64 };
        }
        woke
    }

    pub fn end(&self, id: u64, error: Option<String>) {
        let mut b = self.lock();
        let Some(r) = b.running.remove(&id) else { return };
        let Some(batch) = b.batch(&r.peer, r.incoming) else { return };
        batch.ended += 1;
        batch.ended_at = Instant::now();
        if error.is_some() {
            batch.failed += 1;
            batch.error = error;
        }
    }

    pub fn json(&self) -> Vec<Value> {
        let b = self.lock();
        b.batches
            .iter()
            .map(|t| {
                let running = b.running.values().filter(|r| r.peer == t.peer && r.incoming == t.incoming);
                let done = t.ended as f64 + running.map(|r| r.share).sum::<f64>();
                // Nobody tells us how many files are still to come, so only one file has a percentage.
                let known = !t.incoming || t.files == 1;
                json!({
                    "peer": t.peer, "incoming": t.incoming, "files": t.files, "failed": t.failed, "error": t.error,
                    "running": t.ended < t.files,
                    "percent": known.then(|| (done / t.files as f64 * 100.0) as u8),
                })
            })
            .collect()
    }

    fn send(&self, net: &Net, fingerprint: &str, paths: Vec<PathBuf>) -> Result<(), String> {
        // Locked until every id is known, so no transfer can end before it is counted.
        let mut b = self.lock();
        for id in net.node()?.send_files(fingerprint, paths).map_err(|e| e.to_string())? {
            b.start(id, fingerprint, false);
        }
        Ok(())
    }
}

impl Batches {
    fn batch(&mut self, peer: &str, incoming: bool) -> Option<&mut Batch> {
        self.batches.iter_mut().find(|b| b.peer == peer && b.incoming == incoming)
    }

    /// Counts a transfer once. Returns whether nothing was running in its batch.
    fn start(&mut self, id: u64, peer: &str, incoming: bool) -> bool {
        if self.running.contains_key(&id) {
            return false;
        }
        self.running.insert(id, Running { peer: peer.into(), incoming, share: 0.0 });
        self.batches.retain(|b| {
            b.peer != peer || b.incoming != incoming || b.ended < b.files || b.ended_at.elapsed() < SAME_BATCH
        });
        if let Some(batch) = self.batch(peer, incoming) {
            let idle = batch.ended == batch.files;
            batch.files += 1;
            return idle;
        }
        self.batches.push(Batch {
            peer: peer.into(),
            incoming,
            files: 1,
            ended: 0,
            failed: 0,
            error: None,
            ended_at: Instant::now(),
        });
        true
    }
}

/// Sends dropped files to a device. Async, because the core needs the async runtime to start them.
#[tauri::command]
pub async fn send_files(
    app: AppHandle,
    net: State<'_, Net>,
    transfers: State<'_, Transfers>,
    fingerprint: String,
    paths: Vec<PathBuf>,
) -> Result<(), String> {
    match web::serving(&app, &fingerprint) {
        Some(web) => web.offer(&fingerprint, paths),
        None => transfers.send(&net, &fingerprint, paths),
    }
}

/// Asks which files to send, for anyone who can't or won't drag them.
#[tauri::command]
pub async fn pick_files(
    app: AppHandle,
    window: WebviewWindow,
    net: State<'_, Net>,
    transfers: State<'_, Transfers>,
    fingerprint: String,
) -> Result<(), String> {
    let dialog = app.dialog().file().set_parent(&window);
    let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_files()).await;
    let Some(files) = picked.map_err(|e| e.to_string())? else { return Ok(()) };
    let paths = files.into_iter().filter_map(|f| f.into_path().ok()).collect();
    send_files(app, net, transfers, fingerprint, paths).await
}

/// Cancels what is running with a device and clears what is finished.
#[tauri::command]
pub async fn stop_transfers(
    app: AppHandle,
    net: State<'_, Net>,
    transfers: State<'_, Transfers>,
    fingerprint: String,
) -> Result<(), String> {
    let ids: Vec<u64> = {
        let mut b = transfers.lock();
        b.batches.retain(|t| t.peer != fingerprint || t.ended < t.files);
        b.running.iter().filter(|(_, r)| r.peer == fingerprint).map(|(id, _)| *id).collect()
    };
    if let Some(web) = web::serving(&app, &fingerprint) {
        web.clear_offers(&fingerprint);
    }
    let node = net.node()?;
    ids.into_iter().for_each(|id| node.cancel_transfer(id));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_up_a_batch() {
        let t = Transfers::default();
        assert!(t.progress(1, "a", false, 0, 100));
        assert!(!t.progress(2, "a", false, 50, 100), "already busy");
        assert!(t.progress(3, "a", true, 0, 0), "the other direction is its own batch");
        t.end(1, None);
        t.end(99, None); // never started: ignored
        let j = t.json();
        assert_eq!((&j[0]["files"], &j[0]["percent"], &j[0]["running"]), (&json!(2), &json!(75), &json!(true)));
        assert_eq!((&j[1]["incoming"], &j[1]["percent"]), (&json!(true), &json!(0)), "an empty file is fine");

        t.end(2, Some("disk full".into()));
        let j = t.json();
        assert_eq!((&j[0]["running"], &j[0]["percent"]), (&json!(false), &json!(100)));
        assert_eq!((&j[0]["failed"], &j[0]["error"]), (&json!(1), &json!("disk full")));
    }

    #[test]
    fn a_short_gap_continues_the_batch_and_a_long_one_starts_over() {
        let t = Transfers::default();
        t.progress(1, "a", true, 0, 9);
        t.end(1, None);
        assert!(t.progress(2, "a", true, 0, 9));
        assert_eq!((&t.json()[0]["files"], &t.json()[0]["percent"]), (&json!(2), &json!(null)));
        t.end(2, Some("cancelled".into()));
        t.lock().batches[0].ended_at = Instant::now().checked_sub(SAME_BATCH).unwrap();
        t.progress(3, "a", true, 0, 9);
        assert_eq!((&t.json()[0]["files"], &t.json()[0]["failed"]), (&json!(1), &json!(0)));
    }
}
