//! Files: each on its own QUIC stream, up to 16 leaving at once, BLAKE3-hashed while they stream.
//!
//! On a stream the sender writes an `Offer` frame, exactly `size` bytes, then their BLAKE3 hash.
//! The receiver writes to a temp file it names itself, renames it once the hash matches, then
//! answers `OK`. Either side ends a transfer early by stopping and resetting the stream with
//! `CANCEL` or `FAIL`.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use quinn::{Connection, ReadError, ReadExactError, RecvStream, SendStream, VarInt, WriteError};
use serde::{Deserialize, Serialize};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Notify, Semaphore},
};

use crate::{Error, Event, Node, Result, proto};

const CHUNK: usize = 256 << 10;
const OK: u8 = 1;
const CANCEL: VarInt = VarInt::from_u32(1);
const FAIL: VarInt = VarInt::from_u32(2);

/// At most 16 files leave this device at once.
static SENDING: Semaphore = Semaphore::const_new(16);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// Finding a free name and renaming into it is one step. Otherwise two files with the same name
/// could both pick the same free name, and the second rename would replace the first file.
static NAMING: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize)]
struct Offer {
    name: String,
    size: u64,
}

impl Node {
    /// Saves received files in `dir`, created when needed. Until this is called, files are refused.
    pub fn set_download_dir(&self, dir: PathBuf) {
        self.state().downloads = Some(dir);
    }

    /// Sends files (not folders) to a connected peer, at most 16 at a time. Returns one transfer
    /// id per path, in order; each ends with an `Event::TransferEnded`.
    pub fn send_files(&self, fingerprint: &str, paths: Vec<PathBuf>) -> Result<Vec<u64>> {
        let conn = self.conn(fingerprint).ok_or(Error::NotConnected)?;
        let send = |path| {
            let (id, cancel) = self.start_transfer();
            tokio::spawn(self.clone().send_file(id, cancel, conn.clone(), fingerprint.to_owned(), path));
            id
        };
        Ok(paths.into_iter().map(send).collect())
    }

    /// Cancels a transfer, sending or receiving, on both sides. A partly received file is removed.
    pub fn cancel_transfer(&self, id: u64) {
        if let Some(cancel) = self.state().transfers.get(&id) {
            cancel.notify_one();
        }
    }

    async fn send_file(self, id: u64, cancel: Arc<Notify>, conn: Connection, peer: String, path: PathBuf) {
        let result = async {
            let _turn = tokio::select! {
                _ = cancel.notified() => return Err(Error::Cancelled),
                turn = SENDING.acquire() => turn,
            };
            // Checked before opening: Windows answers "access denied" when asked to open a folder.
            if !tokio::fs::metadata(&path).await?.is_file() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "only files can be sent, not folders").into());
            }
            let mut file = File::open(&path).await?;
            let size = file.metadata().await?.len();
            let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let mut tick = self.progress(id, &peer, &name, false, size);
            let (mut send, mut recv) = conn.open_bi().await?;
            let result = tokio::select! {
                _ = cancel.notified() => Err(Error::Cancelled),
                r = upload(&mut file, Offer { name, size }, &mut send, &mut recv, &mut tick) => r,
            };
            settle(result, &mut send, &mut recv)
        }
        .await;
        self.end_transfer(id, result.map(|()| path));
    }

    pub(crate) async fn receive_file(self, peer: String, (mut send, mut recv): (SendStream, RecvStream)) {
        let dir = self.state().downloads.clone();
        // An offer is a name and a size: a few hundred bytes, not the megabytes other frames may take.
        let offer = proto::read_max::<Offer>(&mut recv, 4096).await;
        let (Some(dir), Ok(offer)) = (dir, offer) else {
            let _ = settle::<()>(Err(Error::Protocol), &mut send, &mut recv);
            return;
        };
        let name = sanitize(&offer.name);
        let (id, cancel) = self.start_transfer();
        let mut tick = self.progress(id, &peer, &name, true, offer.size);
        let result = tokio::select! {
            _ = cancel.notified() => Err(Error::Cancelled),
            r = download(&mut recv, &dir, &name, offer.size, &mut tick) => r,
        };
        if result.is_ok() {
            // The file is saved. If this answer gets lost, the sender reports it; we are done.
            let _ = send.write_all(&[OK]).await;
            let _ = send.finish();
        }
        let result = settle(result, &mut send, &mut recv);
        self.end_transfer(id, result);
    }

    fn start_transfer(&self) -> (u64, Arc<Notify>) {
        let (id, cancel) = (NEXT_ID.fetch_add(1, Relaxed), Arc::new(Notify::new()));
        self.state().transfers.insert(id, cancel.clone());
        (id, cancel)
    }

    fn end_transfer(&self, id: u64, result: Result<PathBuf>) {
        self.state().transfers.remove(&id);
        self.emit(Event::TransferEnded { id, result: result.map_err(|e| e.to_string()) });
    }

    /// Emits `TransferProgress` now, then returns a ticker that emits at most every 100 ms.
    fn progress(&self, id: u64, peer: &str, name: &str, incoming: bool, total: u64) -> impl FnMut(u64) + Send + use<> {
        let (node, peer, name) = (self.clone(), peer.to_owned(), name.to_owned());
        let mut last = None::<Instant>;
        let mut tick = move |done| {
            if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(100)) {
                last = Some(Instant::now());
                node.emit(Event::TransferProgress { id, peer: peer.clone(), name: name.clone(), incoming, done, total });
            }
        };
        tick(0);
        tick
    }
}

/// A file that moves some other way than over a session, such as to a phone's browser. It is
/// reported like any other. Dropped before its end, it counts as failed.
pub struct Transfer {
    node: Node,
    id: u64,
    cancel: Arc<Notify>,
    tick: Box<dyn FnMut(u64) + Send>,
    ended: bool,
}

impl Node {
    pub fn transfer(&self, peer: &str, name: &str, incoming: bool, size: u64) -> Transfer {
        let (id, cancel) = self.start_transfer();
        let tick = Box::new(self.progress(id, peer, name, incoming, size));
        Transfer { node: self.clone(), id, cancel, tick, ended: false }
    }

    /// A new file in the download folder.
    pub async fn new_file(&self) -> Result<NewFile> {
        let dir = self.state().downloads.clone().ok_or(Error::Protocol)?;
        NewFile::create(&dir).await
    }
}

impl Transfer {
    pub fn progress(&mut self, done: u64) {
        (self.tick)(done);
    }

    /// Waits until the user cancels it with `Node::cancel_transfer`.
    pub fn cancelled(&self) -> impl Future<Output = ()> + Send + use<> {
        let cancel = self.cancel.clone();
        async move { cancel.notified().await }
    }

    pub fn end(&mut self, result: Result<PathBuf>) {
        if !std::mem::replace(&mut self.ended, true) {
            self.node.end_transfer(self.id, result);
        }
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.end(Err(Error::PeerFailed));
    }
}

/// Streams the offer, then `offer.size` bytes of `file` and their hash, and waits for `OK`.
async fn upload(
    file: &mut File,
    offer: Offer,
    send: &mut SendStream,
    recv: &mut RecvStream,
    tick: &mut impl FnMut(u64),
) -> Result<()> {
    proto::write(send, &offer).await?;
    let (mut hasher, mut buf, mut done) = (blake3::Hasher::new(), vec![0; CHUNK], 0);
    while done < offer.size {
        let n = file.read(&mut buf[..chunk(offer.size - done)]).await?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the file shrank while sending").into());
        }
        hasher.update(&buf[..n]);
        send.write_all(&buf[..n]).await?;
        done += n as u64;
        tick(done);
    }
    send.write_all(hasher.finalize().as_bytes()).await?;
    send.finish()?;
    let mut answer = [0];
    recv.read_exact(&mut answer).await?;
    if answer == [OK] { Ok(()) } else { Err(Error::Protocol) }
}

/// Streams exactly `size` bytes into a new file in `dir`, and checks their hash before the file gets
/// its name.
async fn download(recv: &mut RecvStream, dir: &Path, name: &str, size: u64, tick: &mut impl FnMut(u64)) -> Result<PathBuf> {
    let mut file = NewFile::create(dir).await?;
    let (mut hasher, mut buf, mut done) = (blake3::Hasher::new(), vec![0; CHUNK], 0);
    while done < size {
        let n = recv.read(&mut buf[..chunk(size - done)]).await?.ok_or(Error::Protocol)?;
        hasher.update(&buf[..n]);
        file.write(&buf[..n]).await?;
        done += n as u64;
        tick(done);
    }
    let mut hash = [0; 32];
    recv.read_exact(&mut hash).await?;
    // The file stops at the size it was offered with: anything after the hash is an overrun.
    if recv.read(&mut [0]).await?.is_some() {
        return Err(Error::Protocol);
    }
    if hasher.finalize() != hash {
        return Err(Error::HashMismatch);
    }
    file.finish(name).await
}

/// A file that is still being written, under a temp name. On any error, or when dropped by a
/// cancel, it goes.
pub struct NewFile {
    // Closed before `temp` removes it: Windows can't remove an open file.
    file: File,
    temp: Temp,
    dir: PathBuf,
}

impl NewFile {
    async fn create(dir: &Path) -> Result<Self> {
        tokio::fs::create_dir_all(dir).await?;
        // The temp name is ours alone: the sender's name only ever reaches `free_name`.
        let temp = Temp(dir.join(format!(".mdesk-{:016x}.part", rand::random::<u64>())));
        // Opened in one step: an async open that a cancel drops can still create the file after `temp` is gone.
        let file = File::from_std(fs::OpenOptions::new().write(true).create_new(true).open(&temp.0)?);
        Ok(Self { file, temp, dir: dir.to_owned() })
    }

    pub async fn write(&mut self, bytes: &[u8]) -> Result<()> {
        Ok(self.file.write_all(bytes).await?)
    }

    /// Renames it to a free name based on `name`, made safe.
    pub async fn finish(self, name: &str) -> Result<PathBuf> {
        let Self { mut file, temp, dir } = self;
        // Surfaces the last write's error, such as a full disk, before the file gets its name, and makes
        // sure a power cut can't leave a "received" file short (~2 ms a file on macOS).
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        let _naming = NAMING.lock().unwrap();
        let path = free_name(&dir, &sanitize(name));
        fs::rename(&temp.0, &path)?;
        Ok(path)
    }
}

fn chunk(left: u64) -> usize {
    left.min(CHUNK as u64) as usize
}

/// A temp file, removed when dropped unless it was renamed away first.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Passes `Ok` through. On an error, tells the other side through the stream's stop and reset
/// codes whether it was a cancel, and turns the other side's codes into `Cancelled` or `PeerFailed`.
fn settle<T>(result: Result<T>, send: &mut SendStream, recv: &mut RecvStream) -> Result<T> {
    let error = match result {
        Ok(value) => return Ok(value),
        Err(
            Error::Write(WriteError::Stopped(code))
            | Error::Recv(ReadError::Reset(code))
            | Error::Read(ReadExactError::ReadError(ReadError::Reset(code))),
        ) => {
            if code == CANCEL { Error::Cancelled } else { Error::PeerFailed }
        }
        Err(e) => e,
    };
    let code = if matches!(error, Error::Cancelled) { CANCEL } else { FAIL };
    let _ = send.reset(code);
    let _ = recv.stop(code);
    Err(error)
}

/// A sender's file name made safe to save on any OS: one plain path component, so never `.`, `..`,
/// a separator or an absolute path; no control, bidi or Windows-reserved characters; and no
/// Windows device name such as `CON`.
fn sanitize(name: &str) -> String {
    let bad = |c: char| {
        c.is_control() || r#"/\:*?"<>|"#.contains(c) || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let name: String = name.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    // Windows drops trailing dots and spaces, which would make "x." land as "x". Also ends "." and "..".
    let name = name.trim_end_matches(['.', ' ']);
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let numbered = |n: &str| (n.len() == 1 && n.as_bytes()[0].is_ascii_digit()) || ["¹", "²", "³"].contains(&n);
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|p| stem.strip_prefix(p).is_some_and(numbered));
    match name {
        "" => "file".to_owned(),
        name if device => format!("_{name}"),
        name => name.to_owned(),
    }
}

/// `name`, else `name (1)`, `name (2)`… before the extension: never the name of anything in `dir`.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    // Any error, not only "not found", counts as free: a name we can't even look up can't be renamed onto.
    (0..)
        .map(|i| if i == 0 { dir.join(name) } else { dir.join(format!("{stem} ({i}){ext}")) })
        .find(|path| fs::symlink_metadata(path).is_err())
        .expect("some name is free")
}

#[cfg(test)]
mod tests {
    use std::path::Component;

    use super::*;
    use crate::test_util::{Rx, next, paired, test_dir};

    #[test]
    fn hostile_names_are_sanitized() {
        for (hostile, safe) in [
            ("../../x", ".._.._x"),
            (r"..\..\x", ".._.._x"),
            ("/etc/passwd", "_etc_passwd"),
            (r"C:\Windows\win.ini", "C__Windows_win.ini"),
            (r"\\server\share", "__server_share"),
            ("..", "file"),
            (".", "file"),
            (" . ", "file"),
            ("", "file"),
            ("report. .", "report"),
            ("a\0b\nc\u{7f}d", "a_b_c_d"),
            ("photo\u{202e}gpj.exe", "photo_gpj.exe"),
            ("CON", "_CON"),
            ("con.txt", "_con.txt"),
            ("Nul .tar.gz", "_Nul .tar.gz"),
            ("COM1", "_COM1"),
            ("lpt9.log", "_lpt9.log"),
            ("COM¹", "_COM¹"),
            ("CONSOLE.txt", "CONSOLE.txt"),
            ("COM10", "COM10"),
            (".bashrc", ".bashrc"),
            ("résumé (final) #2.pdf", "résumé (final) #2.pdf"),
        ] {
            let got = sanitize(hostile);
            assert_eq!(got, safe, "{hostile:?}");
            let parts: Vec<_> = Path::new(&got).components().collect();
            assert!(matches!(parts[..], [Component::Normal(p)] if p == got.as_str()), "{got:?} is one plain component");
        }
    }

    #[test]
    fn free_name_never_replaces_a_file() {
        let dir = test_dir();
        fs::create_dir_all(&dir).unwrap();
        for name in ["a.txt", "a (1).txt", "noext"] {
            fs::write(dir.join(name), b"keep").unwrap();
        }
        assert_eq!(free_name(&dir, "a.txt"), dir.join("a (2).txt"));
        assert_eq!(free_name(&dir, "noext"), dir.join("noext (1)"));
        assert_eq!(free_name(&dir, ".bashrc"), dir.join(".bashrc"));
    }

    /// A paired A and B, where B saves into a fresh folder.
    async fn setup() -> ((Node, Rx), (Node, Rx), PathBuf) {
        let ((a, a_rx), (b, b_rx)) = paired().await;
        let dir = test_dir();
        b.set_download_dir(dir.clone());
        ((a, a_rx), (b, b_rx), dir)
    }

    /// Opens a file stream from `a` to `b` as a hostile sender could, writing `offer` and `body`.
    async fn raw(a: &Node, b: &Node, name: &str, size: u64, body: &[u8]) -> (SendStream, RecvStream) {
        let (mut send, recv) = a.conn(b.fingerprint()).unwrap().open_bi().await.unwrap();
        proto::write(&mut send, &Offer { name: name.into(), size }).await.unwrap();
        send.write_all(body).await.unwrap();
        (send, recv)
    }

    async fn ended(rx: &mut Rx) -> Result<PathBuf, String> {
        let wait = async {
            loop {
                if let Event::TransferEnded { result, .. } = rx.recv().await.unwrap() {
                    return result;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(60), wait).await.expect("transfer did not end")
    }

    fn files_in(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir).map(|d| d.map(|e| e.unwrap().path()).collect()).unwrap_or_default()
    }

    fn src_file(name: &str, len: usize) -> PathBuf {
        let dir = test_dir();
        fs::create_dir_all(&dir).unwrap();
        let mut body = vec![0; len];
        rand::fill(&mut body[..]);
        fs::write(dir.join(name), body).unwrap();
        dir.join(name)
    }

    #[tokio::test]
    async fn traversal_name_lands_inside_target_folder() {
        let ((a, _a_rx), (b, mut b_rx), dir) = setup().await;
        let (mut send, mut recv) = raw(&a, &b, "../../mdesk-escaped", 2, b"hi").await;
        send.write_all(blake3::hash(b"hi").as_bytes()).await.unwrap();
        send.finish().unwrap();
        assert_eq!(ended(&mut b_rx).await, Ok(dir.join(".._.._mdesk-escaped")));
        assert_eq!(files_in(&dir), [dir.join(".._.._mdesk-escaped")]);
        assert!(!dir.join("../../mdesk-escaped").exists());
        let mut answer = [0];
        recv.read_exact(&mut answer).await.unwrap();
        assert_eq!(answer, [OK]);
    }

    #[tokio::test]
    async fn bad_hash_overrun_and_short_stream_leave_nothing() {
        let ((a, _a_rx), (b, mut b_rx), dir) = setup().await;

        let (mut send, _recv1) = raw(&a, &b, "bad-hash", 5, b"hello").await;
        send.write_all(&[0; 32]).await.unwrap();
        send.finish().unwrap();
        assert_eq!(ended(&mut b_rx).await, Err(Error::HashMismatch.to_string()));

        // More bytes than offered, even with the right hash for the offered ones.
        let (mut send, _recv2) = raw(&a, &b, "overrun", 4, b"hell").await;
        send.write_all(blake3::hash(b"hell").as_bytes()).await.unwrap();
        send.write_all(b"o, and much more").await.unwrap();
        send.finish().unwrap();
        assert_eq!(ended(&mut b_rx).await, Err(Error::Protocol.to_string()));

        let (mut send, _recv3) = raw(&a, &b, "short", 100, b"only this").await;
        send.finish().unwrap();
        assert_eq!(ended(&mut b_rx).await, Err(Error::Protocol.to_string()));

        assert_eq!(files_in(&dir), Vec::<PathBuf>::new(), "no temp or final files");
    }

    #[tokio::test]
    async fn cancel_by_either_side_leaves_nothing() {
        let ((a, mut a_rx), (b, mut b_rx), dir) = setup().await;
        let big = test_dir();
        fs::create_dir_all(&big).unwrap();
        let big = big.join("big.bin");
        // Sparse, so it takes no disk here, and far too big to finish before the cancel.
        fs::File::create(&big).unwrap().set_len(1 << 30).unwrap();

        for receiver_cancels in [false, true] {
            let id = a.send_files(b.fingerprint(), vec![big.clone()]).unwrap()[0];
            let incoming = next(&mut b_rx, |e| matches!(e, Event::TransferProgress { incoming: true, .. })).await;
            let Event::TransferProgress { id: b_id, .. } = incoming else { unreachable!() };
            if receiver_cancels { b.cancel_transfer(b_id) } else { a.cancel_transfer(id) }
            assert_eq!(ended(&mut a_rx).await, Err("cancelled".into()));
            assert_eq!(ended(&mut b_rx).await, Err("cancelled".into()));
            assert_eq!(files_in(&dir), Vec::<PathBuf>::new());
        }

        // Cancelled before it starts: never reaches the peer.
        let id = a.send_files(b.fingerprint(), vec![big]).unwrap()[0];
        a.cancel_transfer(id);
        assert_eq!(ended(&mut a_rx).await, Err("cancelled".into()));
    }

    #[tokio::test]
    async fn refused_without_download_folder_and_folders_not_sent() {
        let ((a, mut a_rx), (b, _b_rx)) = paired().await;
        let file = src_file("x.bin", 10);
        a.send_files(b.fingerprint(), vec![file.clone()]).unwrap();
        assert_eq!(ended(&mut a_rx).await, Err(Error::PeerFailed.to_string()));

        b.set_download_dir(test_dir());
        a.send_files(b.fingerprint(), vec![file.parent().unwrap().to_owned()]).unwrap();
        assert!(ended(&mut a_rx).await.unwrap_err().contains("not folders"));
    }

    async fn many_files(n: usize) {
        let ((a, mut a_rx), (b, mut b_rx), dir) = setup().await;
        let src = test_dir();
        fs::create_dir_all(&src).unwrap();
        let paths: Vec<_> = (0..n)
            .map(|i| {
                let mut body = vec![0; rand::random_range(0..8192)];
                rand::fill(&mut body[..]);
                fs::write(src.join(format!("{i:05}.bin")), body).unwrap();
                src.join(format!("{i:05}.bin"))
            })
            .collect();
        let bytes: u64 = paths.iter().map(|p| fs::metadata(p).unwrap().len()).sum();

        let started = Instant::now();
        a.send_files(b.fingerprint(), paths.clone()).unwrap();
        for _ in 0..n {
            ended(&mut a_rx).await.unwrap();
        }
        let took = started.elapsed();
        for _ in 0..n {
            ended(&mut b_rx).await.unwrap();
        }
        for path in &paths {
            assert_eq!(fs::read(dir.join(path.file_name().unwrap())).unwrap(), fs::read(path).unwrap());
        }
        eprintln!("{n} files, {} KB, in {took:.2?}: {:.0} files/s", bytes >> 10, n as f64 / took.as_secs_f64());
        let _ = (fs::remove_dir_all(src), fs::remove_dir_all(dir));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn thousand_small_files_arrive_intact() {
        many_files(1_000).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "benchmark: cargo test --release -p mdesk-core -- --ignored --nocapture"]
    async fn ten_thousand_small_files_arrive_intact() {
        many_files(10_000).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "benchmark: cargo test --release -p mdesk-core -- --ignored --nocapture"]
    async fn large_file_arrives_intact() {
        let ((a, _a_rx), (b, mut b_rx), dir) = setup().await;
        let path = src_file("big.bin", 200 << 20);
        let started = Instant::now();
        a.send_files(b.fingerprint(), vec![path.clone()]).unwrap();
        let saved = ended(&mut b_rx).await.unwrap();
        let took = started.elapsed();
        assert_eq!(blake3::hash(&fs::read(&saved).unwrap()), blake3::hash(&fs::read(&path).unwrap()));
        eprintln!("200 MB in {took:.2?}: {:.0} MB/s", 200.0 / took.as_secs_f64());
        let _ = (fs::remove_dir_all(path.parent().unwrap()), fs::remove_dir_all(dir));
    }

    #[tokio::test]
    async fn saves_a_file_that_comes_some_other_way() {
        let (node, mut rx) = crate::test_util::node("A").await;
        assert!(node.new_file().await.is_err(), "no folder yet");
        let dir = test_dir();
        node.set_download_dir(dir.clone());
        let mut file = node.new_file().await.unwrap();
        file.write(b"hello").await.unwrap();
        let path = file.finish("../hi.txt").await.unwrap();
        assert_eq!((path.parent(), fs::read(&path).unwrap()), (Some(&*dir), b"hello".to_vec()));
        drop(node.new_file().await.unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "an unfinished file goes");

        // A phone that leaves in the middle must not look busy forever.
        drop(node.transfer("phone", "x", true, 9));
        next(&mut rx, |e| matches!(e, Event::TransferEnded { result: Err(_), .. })).await;
    }
}
