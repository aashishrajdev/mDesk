# Implementation Plan: mDesk

Source spec: none. Built from a study of TwinDesk v3.3.4 and the decisions below (2026-12-12).
Detailed tasks: [todo.md](todo.md).

## Overview

mDesk turns a person's Mac, Windows PC, Linux machine, phones and tablets into one desk. It covers
shared mouse and keyboard, clipboard, files, the phone's notifications, texts and calls, and the
phone's screen on the computer. You install the app on each device and pair the devices. There is
no account, no server and no cloud. mDesk is a clean rewrite inspired by TwinDesk (GPL-3.0) and
copies none of its code. The goal is to be lighter and faster than TwinDesk, which Task 3
(baseline) and Task 29 (benchmark) measure.

## Decisions made with the user (2026-12-12)

- **Devices:** Mac, Windows, Linux, and Android phones and tablets. iPhone and iPad join through a web
  page that the computer serves. A real iPhone app comes later: it needs Xcode and an Apple account.
- **Scope:** everything TwinDesk does that the systems allow (phases 6 to 9), in a look and structure
  of our own (see "Not a copy").
- **Features first:**
  - shared mouse and keyboard
  - clipboard and files
  - phone screen mirroring and control
  - notifications, texts and calls
  - new ideas go to the backlog
- **Stack:** Tauri 2 and Rust.
- **License:** MIT. Clean rewrite, so TwinDesk's GPL-3.0 doesn't apply.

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

### Not a copy

What an app can do is free to build. How TwinDesk does it is not ours to take:

- **No code, text, names, icons or pictures from TwinDesk.** Its features get our own names.
- **No sidebar with a page per feature.** TwinDesk has about 20 pages. In mDesk every feature lives on
  the device it belongs to: click the device, and its panel shows what you can do with it right now.
- **One panel, few switches.** A feature only shows up when that device can do it. Settings sit next to
  the action they change. The command palette reaches everything else.
- Every new screen is checked side by side with TwinDesk's before it ships.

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

A tick means built and passing its automated tests. Checkpoints need real devices, and none has been
passed yet.

### Phase 0: Foundation
- [x] Task 1: Scaffold the workspace (core crate, Tauri desktop app, tray)
- [x] Task 2: CI builds installers for Mac, Windows and Linux
- [ ] Task 3: Measure TwinDesk's baseline numbers
- [x] Task 4: Design mDesk's frontend: visual system and key screens (you approve before UI work)

### Checkpoint A: The empty app installs on all three desktops, and you have approved the design

### Phase 1: Two computers connect
- [x] Task 5: Device identity and LAN discovery
- [x] Task 6: Pairing with a 6-digit code, plus manual IP entry
- [x] Task 7: Encrypted QUIC session with auto-reconnect
- [x] Task 8: Clipboard sync (text and images)
- [x] Task 9: Send files (parallel, verified)

### Checkpoint B: Mac ↔ Windows ↔ Linux share the clipboard and files

### Phase 2: Shared mouse and keyboard (computers)
- [x] Task 10: Input capture and injection on macOS
- [x] Task 11: Input capture and injection on Windows
- [x] Task 12: Input capture and injection on Linux X11
- [x] Task 13: Input capture and injection on Linux Wayland
- [x] Task 14: Screen layout and edge crossing over QUIC datagrams

### Checkpoint C: One mouse and keyboard drives all the computers

### Phase 3: Phones and tablets join
- [x] Task 30: mDesk in a phone's browser: scan a QR code, swap files and text, use it as a trackpad
      (iPhone, iPad, Android, anything with a browser)
- [ ] Task 15: Android app for phones and tablets (Rust core via UniFFI, always-on service, pairing)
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

### Phase 6: Screens
- [ ] Task 31: See and use another computer's screen in a window
- [ ] Task 32: A computer's screen on a phone or tablet
- [ ] Task 33: A phone, tablet or computer as an extra monitor

### Phase 7: Sound and camera
- [ ] Task 34: Hear one device's sound on another
- [ ] Task 35: A phone's camera and microphone on the computer
- [ ] Task 36: That camera as a webcam in other apps

### Phase 8: Everyday comfort between computers
- [ ] Task 37: Clipboard: skip passwords, and a searchable history
- [ ] Task 38: Pointer: lock it to one screen, choose the shortcut, swap Ctrl and Cmd, speed
- [ ] Task 39: Drag files across the screen edge, and a folder kept the same everywhere
- [ ] Task 40: See each other's notifications
- [ ] Task 41: Lock, sleep and wake another computer, and change its volume
- [ ] Task 42: Open the tab or document from the other computer here
- [ ] Task 43: A terminal on the other computer (off until switched on there)

### Phase 9: More from the phone
- [ ] Task 44: Browse the phone's photos and files on the computer
- [ ] Task 45: Push the pointer onto the phone, and type there
- [ ] Task 46: Media controls both ways
- [ ] Task 47: Phone as presenter, gamepad and a board of shortcut buttons
- [ ] Task 48: One app in a window of its own, from a phone or another computer

### Phase 10: Polish and proof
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

There are 48 tasks, and 13 are built. One task is about one focused session: 1–3 hours of agent work,
plus your testing on the real devices. At one task a day the rest is 7–10 weeks. Task 4 (design) can run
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
| An extra monitor (Task 33) needs a virtual display driver on Windows, and an unofficial macOS interface | High | Use an existing signed open-source driver on Windows. Try both before building the rest. |
| A webcam for other apps (Task 36) needs a signed system extension on macOS | High | Wait for the Apple Developer ID. Windows 11 and Linux work without one. |
| A web page that types on your computer is a target on shared Wi-Fi | High | Only HTTPS, a one-time code, a token per phone, and nothing listens unless a phone is paired or the code is showing. What is left: on the very first visit the browser can't tell our certificate from an impostor's, so the README says to pair on a network you trust. |
| iOS lets no app read texts, calls or other apps' notifications | Med | Say so in the app. It affects every app like this. |
| Large scope | High | Every checkpoint leaves a usable app. Stop at any checkpoint and still have something that works. |

## Open questions

1. Test devices: a Windows PC, a Linux machine and an Android phone are available (2026-12-12). Still
   open: which Linux desktop (GNOME or KDE, Wayland or X11), and which phone and Android version?
2. ~~A GitHub repo for CI~~ Done: aashishrajdev/mDesk, public.
3. Apple Developer ID ($99 a year) for signing: yes or no?
4. Android shell in Kotlin with the Rust core, instead of Tauri's Android mode: OK?
5. ~~mDesk's license~~ Done: MIT.

## Backlog (after v1)

**New ideas:**
1. **Auto-copy 2FA codes:** a 2FA code that arrives by SMS lands on the computer's clipboard. Cheap
   once Tasks 8 and 20 exist.
2. **Proximity lock:** the computer locks itself when your phone leaves the room (Bluetooth signal
   strength).
3. **Ring my phone:** find a lost phone from the tray, even when it's on silent.

**From TwinDesk's feature list, not planned yet:** phone apps' calls through the computer's speakers,
Bluetooth and Wi-Fi Direct links, control of the Windows login screen and admin prompts, an AirPlay
receiver, phone to phone, control of many computers at once, TV.

**Platforms and infrastructure:** a real iPhone and iPad app, auto-update.
