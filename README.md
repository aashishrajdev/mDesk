<p align="center"><img src="docs/images/icon.svg" width="104" alt=""></p>

<h1 align="center">mDesk</h1>

<p align="center">
  <b>Your Mac, PC and Linux box, working as one desk.</b><br>
  One mouse and keyboard. One clipboard. Drop a file on a computer and it's there.<br>
  <sub>Free and open source. No account, no server, no cloud.</sub>
</p>

<p align="center">
  <a href="https://github.com/aashishrajdev/mDesk/actions/workflows/build.yml"><img alt="Build" src="https://img.shields.io/github/actions/workflow/status/aashishrajdev/mDesk/build.yml?branch=main&label=build&labelColor=0b0c0e"></a>
  <img alt="macOS" src="https://img.shields.io/badge/macOS-Apple%20silicon%20%7C%20Intel-ff5a1f?labelColor=0b0c0e">
  <img alt="Windows" src="https://img.shields.io/badge/Windows-x64-ff5a1f?labelColor=0b0c0e">
  <img alt="Linux" src="https://img.shields.io/badge/Linux-X11%20%7C%20Wayland-ff5a1f?labelColor=0b0c0e">
  <img alt="Phones and tablets join in their browser" src="https://img.shields.io/badge/phones%20%26%20tablets-in%20the%20browser-5c6068?labelColor=0b0c0e">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-5c6068?labelColor=0b0c0e"></a>
</p>

<p align="center">
  <a href="#what-it-does"><b>What it does</b></a> ·
  <a href="#get-mdesk"><b>Get mDesk</b></a> ·
  <a href="#set-up-your-desk"><b>Set up</b></a> ·
  <a href="#private-by-design"><b>Privacy</b></a> ·
  <a href="#how-it-works"><b>How it works</b></a> ·
  <a href="#roadmap"><b>Roadmap</b></a>
</p>

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/desk-light.png">
  <img src="docs/images/desk-dark.png" width="100%" alt="The mDesk window: a MacBook in the middle, a Linux box on its left and a Windows PC on its right. The panel of the PC has a place picker for the mouse and keyboard, a clipboard switch and a button to send files.">
</picture>
<p align="center"><sub>Your devices, placed the way they stand on your real desk. Shown with sample devices.</sub></p>

> [!NOTE]
> **mDesk is in early development.** Everything below marked "Built" passes its automated tests on Windows
> and Linux, but has not been tried between two real computers, or on a real phone, yet. If you try it, please
> [tell us what happened](https://github.com/aashishrajdev/mDesk/issues).

<table>
<tr>
<td width="25%" valign="top"><b>Any pairing</b><br>Mac, Windows and Linux in any mix. Every computer runs the same app, and none of them is the boss.</td>
<td width="25%" valign="top"><b>Connects by itself</b><br>Pair once with a 6-digit code. After that, devices find each other whenever they share a network.</td>
<td width="25%" valign="top"><b>Stays home</b><br>Devices talk straight to each other, encrypted. There is no server to trust, or to go down.</td>
<td width="25%" valign="top"><b>Stays small</b><br>Rust inside, and the system's own web view outside. The Windows installer is under 3 MB, the Mac one under 4 MB.</td>
</tr>
</table>

## What it does

### One mouse and keyboard

Tell mDesk where the other computer stands: left, right, above or below. Push the pointer past that edge
and it keeps going on the next screen, with your keyboard following along. Push it back to come home.

- Clicks land where you aimed them, even when the network hiccups.
- If the connection drops, no key stays stuck, and you get your mouse back within about a second.
- `Ctrl` + `Alt` + `Esc` brings the pointer back from anywhere.

### One clipboard

Copy on one computer, paste on the other. Text and images both work. Each device has its own switch.

### Files that land where you drop them

Drag files onto a device on your desk, or pick them with the **Send files** button. You see the progress, you can
cancel, and each file is checked on arrival before it shows up in `Downloads/mDesk`.

### Your phone and tablet, with nothing to install

Scan a code with an iPhone, an iPad or an Android phone, and mDesk opens in its browser:

- The screen becomes a **trackpad**: tap to click, two fingers to scroll. What you type shows up on the
  computer.
- **Photos and files** go to the computer in two taps. Files you drop on the phone's tile wait on its page.
- **Text** goes from one to the other with a button.

<table>
<tr>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset="docs/images/phone-touch-light.png"><img src="docs/images/phone-touch-dark.png" alt="The trackpad page on a phone: a large dotted touch area, left and right buttons, special keys, and a field to type in."></picture></td>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset="docs/images/phone-share-light.png"><img src="docs/images/phone-share-dark.png" alt="The files and text page on a phone: a button to choose photos or files, two files to save, and a text box to copy to and from the computer."></picture></td>
</tr>
</table>

An Android app comes next, for what a web page can't do: notifications, texts, calls, and the phone's screen
on your computer.

## Get mDesk

Every change to the code builds fresh installers for all systems:

1. Open the [list of successful builds](https://github.com/aashishrajdev/mDesk/actions/workflows/build.yml?query=branch%3Amain+is%3Asuccess) and click the top one. You need to be signed in to GitHub.
2. Scroll down to **Artifacts** and download the one for your system:

| System | Artifact | Inside |
| --- | --- | --- |
| Mac with Apple silicon | `mdesk-mac-arm64` | `.dmg` |
| Mac with Intel | `mdesk-mac-x64` | `.dmg` |
| Windows | `mdesk-windows-x64` | installer |
| Linux | `mdesk-linux-x64` | `.deb` and `.AppImage` |

The apps aren't signed yet, so your system warns you the first time:

- **macOS:** open mDesk once, then go to **System Settings › Privacy & Security** and click **Open Anyway**.
- **Windows:** click **More info**, then **Run anyway**.

<details>
<summary><b>Or build it yourself</b></summary>

You need [Rust](https://rustup.rs) and Node 22 or newer. On Debian or Ubuntu, also install:

```sh
sudo apt-get install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev
```

Then:

```sh
git clone https://github.com/aashishrajdev/mDesk
cd mDesk/apps/desktop
npm install
npm run tauri dev      # run it
npm run tauri build    # make an installer
```

</details>

## Set up your desk

1. Open mDesk on both computers, on the same network.
2. Click **Pair a device** on both, and type the code from one into the other.
3. Click the other computer and choose its place under **Share mouse and keyboard**. A Mac also needs
   the Accessibility and Input Monitoring permissions; the panel has a button that takes you there.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/pair-light.png">
  <img src="docs/images/pair-dark.png" width="100%" alt="The pairing panel, with a large 6-digit code that expires in 60 seconds, a QR code for phones, and a field to type the code from the other computer.">
</picture>

**For a phone or tablet:**

1. Click **Pair a device** on the computer, and scan the QR code with the phone's camera.
2. The browser warns you once, because your computer made its own certificate. On an iPhone or iPad, tap
   **Show Details**, then **visit this website**. On Android, tap **Advanced**, then **Proceed**.
3. To use it as a trackpad with a Mac, allow mDesk under **Accessibility**. The phone's panel has a button for that.

Keep the page in your bookmarks. If the computer gets a new network address, pair again.

**Can't find the other computer?** Allow port 47123 through its firewall (UDP for computers, TCP for phones), or type its address by hand
in the pairing panel.

**On Linux,** sharing the mouse and keyboard needs X11, GNOME 45 or newer, or KDE Plasma 6.1 or newer.

## Private by design

- **Encrypted end to end,** with TLS 1.3. A device only talks to devices you paired with it.
- **The pairing code works once,** expires after a minute, and three wrong guesses lock pairing for 60
  seconds. Between computers it never travels over the network.
- **Phones are the exception to check.** A browser can't prove that the page comes from your computer the
  first time, which is why it warns you. So pair phones on a network you trust. After that, a new warning
  means something is wrong: don't go on.
- **Nothing is collected.** No account, no analytics.

> [!IMPORTANT]
> Clipboard sharing is on as soon as you pair, and that includes passwords you copy. You can switch it
> off for each device in its panel.

## How it works

1. **They find each other.** Every device running mDesk says "I'm here" on your own network.
2. **They connect directly.** Paired devices open one encrypted link, with nothing in between.
3. **Your mouse goes first.** Moves, clicks and keys skip ahead of files and the clipboard, so a big file
   shouldn't slow your pointer down.

<sub>For the technically curious: mDNS to find devices, and one QUIC connection per pair. Mouse moves are
datagrams, everything else uses reliable streams.</sub>

| Part | Made with |
| --- | --- |
| [`crates/core`](crates/core): discovery, pairing, the encrypted link, input, clipboard, files | Rust, [quinn](https://github.com/quinn-rs/quinn) |
| [`apps/desktop`](apps/desktop): the app for Mac, Windows and Linux | [Tauri 2](https://tauri.app), Svelte |

The look is described in [docs/design.md](docs/design.md).

## Roadmap

| | Status |
| --- | --- |
| Find and pair devices on the same network | Built |
| Share the clipboard: text and images | Built |
| Send files, with progress and cancel | Built |
| Share one mouse and keyboard across Mac, Windows and Linux | Built |
| iPhone, iPad and Android in the browser: files, text, trackpad | Built |
| Test it all on real desks | **Next** |
| Android app: clipboard, files, notifications, texts and calls | Planned |
| Screens: use another device's screen, or make it an extra monitor | Planned |
| Sound, camera and microphone between devices | Planned |

The full plan is in [tasks/plan.md](tasks/plan.md), and the details of every step in [tasks/todo.md](tasks/todo.md).

## Contributing

The most useful thing right now is trying mDesk on two real computers and
[reporting what breaks](https://github.com/aashishrajdev/mDesk/issues). To check a change before you send it:

```sh
cargo test --workspace
cd apps/desktop && npm run check
```

## License

[MIT](LICENSE). Inspired by [TwinDesk](https://github.com/InukaAsith/TwinDesk), and built from scratch
without its code.
