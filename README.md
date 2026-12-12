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
  <img alt="Android 10 or newer" src="https://img.shields.io/badge/Android-10%2B-ff5a1f?labelColor=0b0c0e">
  <img alt="iOS and iPadOS 17 or newer, or any browser" src="https://img.shields.io/badge/iPhone%20%26%20iPad-17%2B%20or%20the%20browser-ff5a1f?labelColor=0b0c0e">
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
> **mDesk is in early development.** Everything below marked "Built" passes its automated tests, but has
> had little time on real devices. If you try it, please
> [tell us what happened](https://github.com/aashishrajdev/mDesk/issues).

<table>
<tr>
<td width="25%" valign="top"><b>Any pairing</b><br>Mac, Windows and Linux in any mix. Every computer runs the same app, and none of them is the boss.</td>
<td width="25%" valign="top"><b>Connects by itself</b><br>Pair once with a 6-digit code. After that, devices find each other whenever they share a network.</td>
<td width="25%" valign="top"><b>Stays home</b><br>Devices talk straight to each other, encrypted. There is no server to trust, or to go down.</td>
<td width="25%" valign="top"><b>Stays small</b><br>Rust inside, and the system's own web view outside. The Windows installer is about 3 MB, the Mac one under 4 MB.</td>
</tr>
</table>

## What it does

### One mouse and keyboard

Tell mDesk where the other computer stands: left, right, above or below. Push the pointer past that edge
and it keeps going on the next screen, with your keyboard following along. Push it back to come home.

- Clicks land where you aimed them, even when the network hiccups.
- If the connection drops, no key stays stuck, and you get your mouse back within about a second.
- Shortcuts follow your hands. On a Mac keyboard, `Cmd` + `C` copies on Windows too. On a PC keyboard,
  `Ctrl` + `C` copies on the Mac. `Cmd` + `Tab` and `Alt` + `Tab` switch windows on either one.
- `Ctrl` + `Alt` + `Esc` brings the pointer back from anywhere.

### One clipboard

Copy on one computer, paste on the other. Text and images both work. Each device has its own switch.

### Files that land where you drop them

Drag files onto a device on your desk, or pick them with the **Send files** button. You see the progress, you can
cancel, and each file is checked on arrival before it shows up in `Downloads/mDesk`.

### Your Android phone, on your desk

The [Android app](#get-mdesk) pairs by scanning a code, and stays linked while it's closed:

- **The computer's mouse and keyboard work on the phone.** Push the pointer past the edge of the screen and it's on the
  phone. Click, drag, scroll and type there, then push it back. A right click or `Esc` goes back, the middle button
  goes home.
- **Notifications** show up on the computer, with the logo of their app. Answer right in the notification on a Mac or
  Windows, or in mDesk on any computer. What makes no sound on the phone stays quiet there, too.
- **The phone's screen** opens in a window on the computer. Click to tap, drag to swipe, type to write. The phone
  asks you first, every time. **Dim phone** makes its own screen as dark as it goes meanwhile; Android can't switch it
  off and still share it.
- **Choose where its sound plays:** on the phone, or on the computer with **Sound here**. Some apps don't let others
  hear them, and those stay quiet.
- **Photos, files and copied text** go both ways. **Share** in any app sends to the computer.
- **The phone is a trackpad and keyboard** for the computer.
- **The phone or tablet is an extra touch screen for a Mac,** the same way as [an iPad](#your-iphone-and-ipad).

### Your iPhone and iPad

The [iPhone and iPad app](#get-mdesk) pairs by scanning a code, and links again about a second after you open it:

- **A trackpad and keyboard** for the computer.
- **Photos and files** go both ways. What arrives stays in the Files app, in the mDesk folder.
- **Copied text** goes both ways with a tap. What you copy on the computer while mDesk is open on the phone is ready to
  paste by itself.
- **On an iPad** the trackpad sits next to everything else.
- **An iPad or iPhone is an extra screen for a Mac.** Tap **Extra screen**, then drag windows over. It's as sharp as the
  device, upright or sideways, and you can touch it: one finger clicks and drags, two scroll, and holding still is a
  right click. The logo in the corner has the keyboard, and the way out.
- **The Mac's sound can play there too.** Switch on **Play sound here** behind the same logo. The Mac is quiet
  meanwhile.

iOS pauses apps you leave, so mDesk is linked only while it's open. It also lets no app read other apps' notifications
or move a pointer, so those stay with Android.

### No app? Use the browser

Scan the same code with the camera, and mDesk opens in the browser, on any phone or tablet:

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

**For Android,** download the APK from the [releases](https://github.com/aashishrajdev/mDesk/releases) on your phone
and open it. It needs Android 10 or newer. Install the same version on the phone and the computers.

**For an iPhone or iPad** there is no download yet, because Apple only lets paid developer accounts hand out apps. You
can [build it yourself](#build-the-iphone-app) with Xcode and a free Apple account, or [use the browser](#no-app-use-the-browser).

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

<a id="build-the-iphone-app"></a>
<details>
<summary><b>Build the iPhone and iPad app</b></summary>

You need a Mac with Xcode 16 or newer, and Rust with both iPhone targets:

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
open apps/ios/mDesk.xcodeproj
```

In Xcode, pick a simulator and press Run. For your own iPhone or iPad:

1. Open the **mDesk** target, then **Signing & Capabilities**, and choose your team.
2. Change the bundle identifier to one of your own. Each one belongs to a single account.
3. Connect the device, pick it at the top, and press Run. On the device, allow **Developer Mode** and trust your
   account when iOS asks.

With a free account the app works for 7 days. After that, press Run again.

</details>

## Set up your desk

1. Open mDesk on both computers, on the same network.
2. Click **Pair a device** on both, and type the code from one into the other.
3. Click the other computer and choose its place under **Share mouse and keyboard**. A Mac also needs
   the Accessibility and Input Monitoring permissions; the panel has a button that takes you there. On macOS 27,
   Accessibility is called Device Control and Data Access. After an update, remove mDesk there and add it again.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/pair-light.png">
  <img src="docs/images/pair-dark.png" width="100%" alt="The pairing panel, with a QR code for a phone to scan and a 6-digit code to type on another computer.">
</picture>

**For an Android phone,** install the app, open it and scan the QR code under **Pair a device**. Then
choose on the phone what goes to the computer. For notifications, and for the computer's mouse and
keyboard, Android asks you to allow mDesk in its settings. If that switch is greyed out, open **App info** for mDesk,
then the three dots, then **Allow restricted settings**. To push the pointer onto the phone, click the phone on the
computer and choose its place under **Share mouse and keyboard**.

**For the iPhone or iPad app,** open it, allow the camera and the local network, and scan the same code.

**For the extra screen,** your Mac needs macOS 12.3 or newer, and macOS 13 for its sound. The first time, allow mDesk in System Settings, under
**Privacy & Security**: **Screen & System Audio Recording** for the picture, and **Accessibility** for touches. Then quit
mDesk and open it again. Where the new screen sits next to the others is under **Displays**. mDesk only ever sends that
screen, never what's on your other ones.

**Without the app:**

1. Click **Pair a device** on the computer, and scan the QR code with the phone's camera.
2. The browser warns you once, because your computer made its own certificate. On an iPhone or iPad, tap
   **Show Details**, then **visit this website**. On Android, tap **Advanced**, then **Proceed**.
3. To use it as a trackpad with a Mac, allow mDesk under **Accessibility**. The phone's panel has a button for that.

Keep the page in your bookmarks. If the computer gets a new network address, pair again.

**Can't find the other computer?** Allow port 47123 through its firewall (UDP for computers, TCP for phones), or type its address by hand
in the pairing panel.

**On Linux,** sharing the mouse and keyboard needs X11, GNOME 45 or newer, or KDE Plasma 6.1 or newer.

**To change a device's name,** click it under **Your desk**, then **Edit name**. On a phone or tablet, tap the logo at
the top. The others hear the new name at once.

**To update mDesk,** click the logo at the top, then **Check for updates**. On a computer or an Android phone it
downloads the new version from this page, checks it and installs it. Apple lets only the App Store do that, so on an
iPhone or iPad it just tells you.

## Private by design

- **Encrypted end to end,** with TLS 1.3. A device only talks to devices you paired with it.
- **The pairing code works once,** expires after two minutes, and three wrong guesses lock pairing for 60
  seconds. Between computers it never travels over the network.
- **Phones are the exception to check.** A browser can't prove that the page comes from your computer the
  first time, which is why it warns you. So pair phones on a network you trust. After that, a new warning
  means something is wrong: don't go on.
- **Notifications are private.** They go only to computers you paired, only while the switch for that computer is on,
  and no computer stores them. Android hides one-time codes from apps like this one.
- **Nothing is collected.** No account, no analytics.

> [!IMPORTANT]
> Clipboard sharing is on as soon as you pair, and that includes passwords you copy. You can switch it
> off for each device in its panel.

## How it works

1. **They find each other.** Every device running mDesk says "I'm here" on your own network.
2. **They connect directly.** Paired devices open one encrypted link, with nothing in between.
3. **Your mouse goes first.** Moves, clicks and keys skip ahead of files and the clipboard, so a big file
   shouldn't slow your pointer down.
4. **Fast in use, asleep otherwise.** While you move or touch something, devices talk 128 to 256 times a second, and
   an extra screen draws as often as the device can, up to 120 times a second. Three seconds later the link is
   silent again. A phone in battery saver gets 60 pictures a second. When Wi-Fi gets weak, the picture gets
   simpler instead of late.

<sub>For the technically curious: mDNS to find devices, and one QUIC connection per pair. Mouse moves are
datagrams, everything else uses reliable streams.</sub>

| Part | Made with |
| --- | --- |
| [`crates/core`](crates/core): discovery, pairing, the encrypted link, input, clipboard, files | Rust, [quinn](https://github.com/quinn-rs/quinn) |
| [`apps/desktop`](apps/desktop): the app for Mac, Windows and Linux | [Tauri 2](https://tauri.app), Svelte |
| [`apps/android`](apps/android): the app for Android phones and tablets | Kotlin, Jetpack Compose |
| [`apps/ios`](apps/ios): the app for iPhone and iPad | Swift, SwiftUI |
| [`crates/phone`](crates/phone): what both phone apps share | Rust |

The look is described in [docs/design.md](docs/design.md).

## Roadmap

| | Status |
| --- | --- |
| Find and pair devices on the same network | Built |
| Share the clipboard: text and images | Built |
| Send files, with progress and cancel | Built |
| Share one mouse and keyboard across Mac, Windows and Linux | Built |
| iPhone, iPad and Android in the browser: files, text, trackpad | Built |
| Android app: files, copied text, trackpad, notifications with answers | Built |
| The phone's screen on the computer, with mouse and keyboard | Built |
| The computer's pointer and keyboard on the phone itself | Built |
| Test it all on real desks | **Next** |
| iPhone and iPad app: files, copied text, trackpad | Built, tested in the simulator only |
| Its share button and its screen on the computer | Planned |
| Texts and calls on the computer | Planned |
| The iPad or iPhone as an extra touch screen for a Mac | Built, tested in the simulator only |
| The same on an Android phone or tablet | Works on one phone (Android 17) |
| The same from Windows and Linux | **Next** |
| Choose which device plays the sound of a shared screen | Built |
| Updates from inside the app | Built, waiting for the first full release |
| Camera and microphone between devices | Planned |

The full plan is in [tasks/plan.md](tasks/plan.md), and the details of every step in [tasks/todo.md](tasks/todo.md).

## Contributing

The most useful thing right now is trying mDesk on two real computers and
[reporting what breaks](https://github.com/aashishrajdev/mDesk/issues). To check a change before you send it:

```sh
cargo test --workspace
cd apps/desktop && npm run check
```

## License

[MIT](LICENSE).
