# mDesk

Your computers and phone as one desk: shared mouse and keyboard, clipboard, files, and your phone's
screen, texts and calls. Devices talk directly over your own network. No account, no cloud.

**Status:** early development. See [tasks/plan.md](tasks/plan.md) for the plan and
[tasks/todo.md](tasks/todo.md) for progress.

## Run it

Needs [Rust](https://rustup.rs) and Node 22+.

```sh
cd apps/desktop
npm install
npm run tauri dev
```

## Layout

- `crates/core`: discovery, pairing, encrypted link, clipboard and files (Rust, shared by every device)
- `apps/desktop`: the Mac, Windows and Linux app (Tauri 2 and Svelte)

## Test

```sh
cargo test -p mdesk-core
cargo test -p mdesk --lib
```
