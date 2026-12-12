#!/bin/sh
# Pair a real iPhone: make a one-time invite, bake it into a signed build, install, launch.
# usage: PAO_RELAY_URL=ws://<mac-lan-ip>:8787 scripts/ios-device.sh <device-udid>
# Needs: pao-relay running and reachable (macOS firewall must allow it), pao-host serve
# running with the same PAO_RELAY_URL, Xcode signed in to the development team.
set -eu
export PATH="$HOME/.cargo/bin:$PATH"
cd "$(dirname "$0")/.."
udid="$1"
: "${PAO_RELAY_URL:?set PAO_RELAY_URL}"
echo "Running PAO UI UX regression gate..."
cargo test -p pao-ui --lib --quiet
cargo check --target aarch64-apple-ios -p pao-mobile --quiet
invite="$(./target/release/pao-host pair | grep '^{')"
village_host="$(printf '%s' "$PAO_RELAY_URL" | sed -E 's#^[a-zA-Z]+://([^/:]+).*#\1#')"
village_url="${PAO_VILLAGE_URL:-http://${village_host}:7878/village/}"
out="target/ios-device"
PAO_INVITE="$invite" PAO_WORKSPACE="${PAO_WORKSPACE:-}" PAO_VILLAGE_URL="$village_url" \
    xcodebuild -project ios/AgentOS.xcodeproj -target AgentOS -configuration Release -sdk iphoneos \
    -destination "id=$udid" -allowProvisioningUpdates -allowProvisioningDeviceRegistration \
    SYMROOT="$(pwd)/$out" PAO_VILLAGE_URL="$village_url" build -quiet
xcrun devicectl device install app --device "$udid" "$out/Release-iphoneos/AgentOS.app"
xcrun devicectl device process launch --device "$udid" dev.pao.mobile
