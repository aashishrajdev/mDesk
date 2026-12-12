#!/bin/sh
# Xcode runs this before it links the app: the mDesk core, built by cargo for an iPhone or the simulator.
set -e
cd "$SRCROOT/../.."
export PATH="$HOME/.cargo/bin:$PATH"
# Cargo finds the iPhone's SDK itself. With this one, its build scripts would be built for the phone too.
unset SDKROOT
# Error messages name source files. Without this, the app would carry the builder's home folder.
export RUSTFLAGS="--remap-path-prefix=$HOME=~"
target=aarch64-apple-ios
[ "$PLATFORM_NAME" = iphonesimulator ] && target=aarch64-apple-ios-sim
cargo rustc --target-dir target --release --package mdesk-phone --lib --crate-type staticlib --target $target
cp "target/$target/release/libmdesk_phone.a" "$BUILT_PRODUCTS_DIR/"
