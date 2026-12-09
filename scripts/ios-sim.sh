#!/bin/sh
# Build the iOS app for the simulator, install and launch it on the booted simulator.
# usage: PAO_INVITE='<pairing JSON>' scripts/ios-sim.sh
set -eu
export PATH="$HOME/.cargo/bin:$PATH"
cd "$(dirname "$0")/.."
# The simulator reads entitlements from a __TEXT,__entitlements section (as Xcode does).
ent="$(pwd)/apps/mobile/sim.entitlements"
IPHONEOS_DEPLOYMENT_TARGET=16.0 RUSTFLAGS="-C link-arg=-Wl,-sectcreate,__TEXT,__entitlements,$ent" \
    cargo build --release -p pao-mobile --target aarch64-apple-ios-sim
app=target/ios-sim/AgentOS.app
rm -rf "$app" && mkdir -p "$app"
cp target/aarch64-apple-ios-sim/release/pao-mobile "$app/"
sed 's/$(PRODUCT_BUNDLE_IDENTIFIER)/dev.pao.mobile/' apps/mobile/Info.plist > "$app/Info.plist"
if [ -d ios/Assets.xcassets ]; then
    partial="$(mktemp -t pao-icon-plist)"
    xcrun actool ios/Assets.xcassets --compile "$app" --platform iphonesimulator \
        --minimum-deployment-target 16.0 --app-icon AppIcon \
        --output-partial-info-plist "$partial" >/dev/null
    /usr/libexec/PlistBuddy -c "Merge $partial" "$app/Info.plist" >/dev/null
    rm -f "$partial"
fi
codesign --force --sign - "$app"
xcrun simctl install booted "$app"
xcrun simctl launch booted dev.pao.mobile
