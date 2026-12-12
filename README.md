# mDesk

Your computers and phone as one desk: shared mouse and keyboard, clipboard, files, and your phone's
screen, texts and calls. Devices talk directly over your own network. No account, no server, no cloud.

> **Early development.** There are no installers yet, and nothing has been tested between two real
> devices. Expect rough edges.

## What works

| Feature | Status |
| --- | --- |
| Find devices on the same network and pair them with a 6-digit code | Built |
| Share the clipboard (text and images), with a switch for each device | Built |
| Send files: drop them on a device, see progress, cancel | Built |
| Share one mouse and keyboard | In progress: macOS, Windows and Linux can read and replay input, but not across devices yet |
| Android app: clipboard, files, notifications, texts, calls, screen | Planned |

"Built" means it compiles and passes its automated tests. Progress is tracked in
[tasks/todo.md](tasks/todo.md), and the full plan is in [tasks/plan.md](tasks/plan.md).

## Run it

You need [Rust](https://rustup.rs) and Node 22 or newer.

On Linux, sharing the mouse and keyboard needs X11, GNOME 45 or newer, or KDE Plasma 6.1 or newer.
On Debian or Ubuntu, install these first:

```sh
sudo apt-get install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev
```

Then, on each computer:

```sh
cd apps/desktop
npm install
npm run tauri dev
```

To pair two computers:

1. Open mDesk on both. They need to be on the same network.
2. Click **Pair a device** on both.
3. On one of them, type the 6-digit code the other one shows.

They reconnect by themselves after that. If they can't find each other, allow UDP port 47123 through
the firewall, or type the other computer's address by hand.

## Privacy and security

- Everything between devices is encrypted (QUIC with TLS 1.3). A device only accepts the ones you paired.
- Three wrong codes lock pairing for 60 seconds.
- Received files are checked against their BLAKE3 hash and saved in `Downloads/mDesk`.
- **Clipboard sharing is on by default and includes copied passwords.** Switch it off for a device in
  its panel.

## Layout

- `crates/core`: discovery, pairing, encrypted link, clipboard and files (Rust, shared by every device)
- `apps/desktop`: the Mac, Windows and Linux app (Tauri 2 and Svelte)
- `docs/design.md`: design rules

## Test

```sh
cargo test --workspace
cd apps/desktop && npm run check
```

## License

[MIT](LICENSE). mDesk is inspired by [TwinDesk](https://github.com/InukaAsith/TwinDesk) and shares no
code with it.
