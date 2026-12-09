#!/bin/sh
# Generate macOS (.icns), iOS (Assets.xcassets/AppIcon.appiconset), and Android (mipmap-*) icons
# from a single 1024x1024+ square source image using macOS built-in sips & python3 stdlib.
# Usage: scripts/setup-app-icon.sh [path/to/source-icon.jpeg]
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="${1:-$ROOT/assets/app-icon.jpeg}"

if [ ! -f "$SRC" ]; then
    echo "Source icon not found: $SRC" >&2
    echo "Place your icon image at $ROOT/assets/app-icon.jpeg or pass its path as an argument." >&2
    exit 1
fi

mkdir -p "$ROOT/assets/icon"

# 1. iOS AppIcon.appiconset (single universal 1024x1024 PNG)
IOS_ASSETS="$ROOT/ios/Assets.xcassets"
IOS_ICONSET="$IOS_ASSETS/AppIcon.appiconset"
mkdir -p "$IOS_ICONSET"
sips -s format png -z 1024 1024 "$SRC" --out "$IOS_ICONSET/AppIcon-1024.png" >/dev/null

cat > "$IOS_ASSETS/Contents.json" <<'EOF'
{
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
EOF

cat > "$IOS_ICONSET/Contents.json" <<'EOF'
{
  "images" : [
    {
      "filename" : "AppIcon-1024.png",
      "idiom" : "universal",
      "platform" : "ios",
      "size" : "1024x1024"
    }
  ],
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
EOF

# 2. macOS .icns (standard PNG-backed ICNS chunks via sips + python3 stdlib)
MAC_TMP="$(mktemp -d)"
for sz in 32 64 128 256 512 1024; do
    sips -s format png -z "$sz" "$sz" "$SRC" --out "$MAC_TMP/${sz}.png" >/dev/null
done
python3 - "$MAC_TMP" "$ROOT/assets/icon/AgentOS.icns" <<'PY'
import os, struct, sys

tmp_dir, out_path = sys.argv[1], sys.argv[2]
chunks = [
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic13", 256),
    (b"ic09", 512),
    (b"ic14", 512),
    (b"ic10", 1024),
]
body = bytearray()
for tag, sz in chunks:
    with open(os.path.join(tmp_dir, f"{sz}.png"), "rb") as f:
        data = f.read()
    body += tag + struct.pack(">I", len(data) + 8) + data

with open(out_path, "wb") as f:
    f.write(b"icns" + struct.pack(">I", len(body) + 8) + body)
PY
rm -rf "$MAC_TMP"

# 3. Android launcher mipmaps + Play Store 512px
AND_DIR="$ROOT/assets/icon/android"
for spec in "mdpi:48" "hdpi:72" "xhdpi:96" "xxhdpi:144" "xxxhdpi:192"; do
    dpi="${spec%%:*}"
    px="${spec##*:}"
    mkdir -p "$AND_DIR/mipmap-$dpi"
    sips -s format png -z "$px" "$px" "$SRC" --out "$AND_DIR/mipmap-$dpi/ic_launcher.png" >/dev/null
done
sips -s format png -z 512 512 "$SRC" --out "$AND_DIR/playstore-512.png" >/dev/null

echo "Generated icons:"
echo "  iOS:     $IOS_ICONSET/AppIcon-1024.png"
echo "  macOS:   $ROOT/assets/icon/AgentOS.icns"
echo "  Android: $AND_DIR/mipmap-*/ic_launcher.png (+ playstore-512.png)"
