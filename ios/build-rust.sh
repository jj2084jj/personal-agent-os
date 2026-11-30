#!/bin/sh
# Xcode build phase: compile the Rust app for the device and place it as the bundle's executable.
# PAO_INVITE / PAO_WORKSPACE are baked into the binary (see apps/mobile/src/main.rs).
set -eu
cd "$SRCROOT/.."
export PATH="$HOME/.cargo/bin:$PATH"
IPHONEOS_DEPLOYMENT_TARGET=16.0 cargo build --release -p pao-mobile --target aarch64-apple-ios
mkdir -p "$TARGET_BUILD_DIR/$WRAPPER_NAME"
cp target/aarch64-apple-ios/release/pao-mobile "$TARGET_BUILD_DIR/$EXECUTABLE_PATH"
