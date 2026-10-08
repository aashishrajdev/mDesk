# Implementation Plan: mDesk

Source spec: none. Built from a study of TwinDesk v3.3.4 and the decisions below (2026-12-12).
Detailed tasks: [todo.md](todo.md).

## Overview

mDesk turns a person's Mac, Windows PC, Linux machine and Android phone into one desk. It covers
shared mouse and keyboard, clipboard, files, the phone's notifications, texts and calls, and the
phone's screen on the computer. You install the app on each device and pair the devices. There is
no account, no server and no cloud. mDesk is a clean rewrite inspired by TwinDesk (GPL-3.0) and
copies none of its code. The goal is to be lighter and faster than TwinDesk, which Task 3
(baseline) and Task 29 (benchmark) measure.

## Decisions made with the user (2026-12-12)

- **Devices in v1:** Mac, Windows, Linux and Android, in any pairing. iPhone comes later.
- **Features in v1:**
  - shared mouse and keyboard
  - clipboard and files
  - phone screen mirroring and control
  - notifications, texts and calls
  - new ideas go to the backlog
- **Stack:** Tauri 2 and Rust.
- **License:** clean rewrite. The user picks mDesk's license (see Open Questions).

## Architecture decisions

- **One Rust core (`crates/core`) shared by every device.** It handles discovery, pairing,
  encryption, the wire protocol and the file engine, written once. TwinDesk has three separate
  desktop apps (`windows/`, `mac/`, `linux/`, about 45k lines each) on top of 122k shared lines.
- **Desktop app: Tauri 2 with a Svelte UI.** Tauri uses the system's built-in webview (WebKit on
  macOS and Linux, WebView2 on Windows) and doesn't ship Chromium. When the window closes, the
  webview is destroyed and only the Rust tray process keeps running.
- **Android app: a Kotlin and Jetpack Compose shell, with the same Rust core called through UniFFI.**
  Notifications, SMS, calls, screen capture, accessibility control and an always-on connection are
  Android system services that run in Kotlin without a visible window. Tauri's Android mode is
  built around a webview screen. The logic stays shared Rust.
- **One connection per device pair: QUIC (`quinn`).** It replaces TwinDesk's three transports
  (a TLS-over-TCP session, a separate UDP input lane and a separate HTTPS file server):
  - TLS 1.3 encryption is built in.
  - Independent streams mean a file transfer never delays a click.
  - Unreliable datagrams carry mouse moves, so a lost packet is simply replaced by the next one.
- **Discovery: mDNS (`mdns-sd`).** Entering an IP address by hand works when a network blocks
  mDNS.
- **Pairing: a 6-digit code using SPAKE2,** a protocol that turns a short code into a secure key
  exchange. Each device then pins the other's certificate fingerprint, so no account or server is
  needed.
- **Wire format:** `serde` and `postcard`, a compact binary encoding. A version handshake opens
  every connection.
- **File checks: BLAKE3,** a fast hash computed while the data streams.
- **Phone screen:** Android's hardware H.264 encoder sends video over a QUIC stream. The webview
  decodes it with WebCodecs, which is hardware decoding, and draws it to a canvas.
- **Links:** Wi-Fi first. With no shared Wi-Fi, the phone's hotspot or USB tethering gives an
  ordinary network, so the same code works at full speed.
  - Bluetooth is deliberately left out of v1. At about 1–2 Mbit/s it's too slow for screen video
    and files.
- **Input, a separate module per OS in the desktop app:**
  - macOS: CGEventTap and CGEvent
  - Windows: low-level hooks and SendInput
  - Linux X11: XInput2 and XTest
  - Linux Wayland: the InputCapture and RemoteDesktop portals (`ashpd`) with libei (`reis`)
- **Nothing leaves the user's devices:** no server, no cloud and no telemetry.

## Frontend: a new design, different from TwinDesk

TwinDesk copies macOS System Settings: a sidebar of 13 pages with colored icons, gray grouped cards
full of toggle rows, Apple's default blue (`#0a84ff`) and the system font. mDesk drops all of that.

| | TwinDesk | mDesk |
|---|---|---|
| Home screen | Settings pages in a sidebar | **The desk:** a canvas showing your devices where they physically sit. Drag them to arrange them, and that arrangement is also the mouse-crossing layout (Task 14). |
| Doing things | Turn feature toggles on and off for each direction | **Act on the devices:** drop a file on a device to send it. Click the phone for its screen, texts and notifications. |
| Navigation | Click through sidebar pages | **Command palette** (Cmd+K / Ctrl+K) for everything, plus a right-click menu on each device |
| Everyday surface | The main window | **Tray or menu-bar popover.** The main window is optional. |
| Connection status | The word "Connected" and a ms number | **A live line between devices** whose look shows link quality. Exact numbers appear on hover. |
| Look | A System Settings clone | **mDesk's own identity:** one custom typeface, one signature accent (not system blue), no gray toggle cards, and motion that shows state |

- Task 4 produces the visual system (colors, type, spacing and motion as CSS variables) and mockups
  of the key screens. You approve them before any UI is built.
- The Android app uses the same colors, typeface and shapes in Jetpack Compose.
- Accessibility is required, not optional: full keyboard control, screen-reader labels, WCAG AA
  contrast and a reduced-motion mode.

## Targets (to adjust once Task 3 measures TwinDesk)

| Metric | Target |
|---|---|
| Desktop installer | ≤ 15 MB |
| Idle RAM, tray only (whole process tree) | ≤ 60 MB |
| Extra mouse latency, same Wi-Fi | p95 ≤ 15 ms (wired ≤ 5 ms) |
| 10,000 small files, PC to Mac | ≤ 30 s (TwinDesk publishes "under 48 s") |
| One 1 GB file | ≥ 80% of link speed |
| Phone screen | 1080p, ≤ 100 ms from phone screen to computer screen on Wi-Fi 5 |
| Phone battery, connected and idle | < 2% per hour |

## Task list

### Phase 0: Foundation
- [x] Task 1: Scaffold the workspace (core crate, Tauri desktop app, tray)
- [ ] Task 2: CI builds installers for Mac, Windows and Linux
- [ ] Task 3: Measure TwinDesk's baseline numbers
- [x] Task 4: Design mDesk's frontend: visual system and key screens (you approve before UI work)

### Checkpoint A: The empty app installs on all three desktops, and you have approved the design

### Phase 1: Two computers connect
- [ ] Task 5: Device identity and LAN discovery
- [ ] Task 6: Pairing with a 6-digit code, plus manual IP entry
- [ ] Task 7: Encrypted QUIC session with auto-reconnect
- [ ] Task 8: Clipboard sync (text and images)
- [ ] Task 9: Send files (parallel, verified)

### Checkpoint B: Mac ↔ Windows ↔ Linux share the clipboard and files

### Phase 2: Shared mouse and keyboard (computers)
- [ ] Task 10: Input capture and injection on macOS
- [ ] Task 11: Input capture and injection on Windows
- [ ] Task 12: Input capture and injection on Linux X11
- [ ] Task 13: Input capture and injection on Linux Wayland
- [ ] Task 14: Screen layout and edge crossing over QUIC datagrams

### Checkpoint C: One mouse and keyboard drives all the computers

### Phase 3: Android joins
- [ ] Task 15: Android shell (Rust core via UniFFI, always-on service, pairing)
- [ ] Task 16: Clipboard between phone and computer
- [ ] Task 17: Files between phone and computer (share sheet)

### Checkpoint D: The phone pairs with Mac, Windows and Linux and shares the clipboard and files

### Phase 4: Phone notifications, texts and calls
- [ ] Task 18: Phone notifications appear on the computer
- [ ] Task 19: Reply to notifications from the computer
- [ ] Task 20: Read and send texts from the computer
- [ ] Task 21: Calls: alert, answer, decline and dial from the computer

### Checkpoint E: You can work for a day without picking up the phone

### Phase 5: Phone screen on the computer
- [ ] Task 22: Decode test: WebCodecs H.264 in all three webviews
- [ ] Task 23: Stream the phone screen (MediaProjection and hardware H.264)
- [ ] Task 24: Control the phone from the computer
- [ ] Task 25: Adaptive quality, and stop when the window is hidden

### Checkpoint F: The phone's screen is usable from the computer

### Phase 6: Polish and proof
- [ ] Task 26: Works without shared Wi-Fi (phone hotspot or USB tethering)
- [ ] Task 27: First-run setup: permissions walkthrough, autostart and tray menu
- [ ] Task 28: Release installers for every desktop, plus the Android APK
- [ ] Task 29: Benchmark against TwinDesk

### Checkpoint: Done. Every target in the table is met or explained.

## Running work in parallel or early (to find failures sooner)

- Tasks 10–13 (input on each OS) need no network and can run alongside Phase 1. Task 13 (Wayland)
  is the riskiest desktop task, so start it early.
- Task 22 (decode test) needs only Task 1. Run it early, because its result picks the video path.

## Time estimate

There are 29 tasks. One task is about one focused session: 1–3 hours of agent work, plus your
testing on the real devices. At one task a day that is 6–8 weeks. Task 4 (design) can run
alongside Tasks 2–3. Expect Wayland input (Task 13)
and the screen stream (Task 23) to take about twice their share.

## Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Wayland input capture needs the InputCapture portal (GNOME 45+, KDE Plasma 6.1+) | High | X11 path in Task 12. List supported desktops in the README. Start Task 13 early. |
| Android 10+ blocks reading the clipboard in the background | Med | Phone → computer needs one tap: share sheet, Quick Settings tile or notification button. Computer → phone stays automatic. |
| Unsigned macOS app: a warning on first launch, and the Accessibility permission may be asked again after each update | Med | Apple Developer ID ($99 a year). Otherwise, document the steps. |
| WebCodecs may be missing in Linux's WebKitGTK | Med | Task 22 decides. Fallback: decode natively in Rust (GStreamer). |
| Phone makers' battery savers (Xiaomi, Samsung and others) kill the background service | Med | Task 27 walks the user through the battery exemption. |
| The network blocks mDNS (guest or office Wi-Fi with client isolation) | Med | Manual IP entry (Task 6). Phone hotspot (Task 26). |
| The Play Store doesn't allow SMS and call permissions for apps like this | Low | Distribute the APK directly, which fits "install on your device". |
| Large scope | High | Every checkpoint leaves a usable app. Stop at any checkpoint and still have something that works. |

## Open questions

1. Test devices: a Windows PC, a Linux machine and an Android phone are available (2026-12-12). Still
   open: which Linux desktop (GNOME or KDE, Wayland or X11), and which phone and Android version?
2. ~~A GitHub repo for CI~~ Done: aashishrajdev/mDesk, public.
3. Apple Developer ID ($99 a year) for signing: yes or no?
4. Android shell in Kotlin with the Rust core, instead of Tauri's Android mode: OK?
5. mDesk's license: MIT, Apache-2.0, GPL-3.0, or closed source?

## Backlog (after v1)

**New ideas:**
1. **Auto-copy 2FA codes:** a 2FA code that arrives by SMS lands on the computer's clipboard. Cheap
   once Tasks 8 and 20 exist.
2. **Proximity lock:** the computer locks itself when your phone leaves the room (Bluetooth signal
   strength).
3. **Ring my phone:** find a lost phone from the tray, even when it's on silent.
4. **Phone as a touchpad and presentation remote.**
5. **Clipboard history across devices:** searchable, and it never leaves your devices.

**From TwinDesk's feature list:**
1. Drag a file across the screen edge onto another computer.
2. Push the mouse onto the phone's screen.
3. Call audio through the computer's mic and speakers (the computer acts as a Bluetooth headset).
4. Use the phone's camera as the computer's webcam.
5. Pick up where you left off: open the same tab or document on another device.

**Platforms and infrastructure:** iPhone and iPad, Bluetooth link, auto-update.
