#!/bin/sh
# Mac: bundle pao-relay as a standalone source package (crates.io deps only, pinned
# by the workspace Cargo.lock) → dist/pao-relay-src.tar.gz. Copy it to the server.
set -eu
root="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d)"
pkg="$work/pao-relay"
mkdir -p "$pkg"
cp -R "$root/apps/relay/src" "$pkg/src"
cp "$root/Cargo.lock" "$pkg/Cargo.lock"
cp "$root/deploy/relay/install.sh" "$root/deploy/relay/pao-relay.service" \
   "$root/deploy/relay/Caddyfile" "$root/deploy/relay/Dockerfile" "$pkg/"
# Detach from the workspace: inline the inherited package fields.
sed -e 's/^edition.workspace = true/edition = "2024"/' \
    -e 's/^version.workspace = true/version = "0.1.0"/' \
    -e 's/^license.workspace = true/license = "UNLICENSED"/' \
    -e 's/^publish.workspace = true/publish = false/' \
    "$root/apps/relay/Cargo.toml" > "$pkg/Cargo.toml"
printf '\n[workspace]\n\n[profile.release]\nstrip = true\nlto = true\n' >> "$pkg/Cargo.toml"
mkdir -p "$root/dist"
tar -C "$work" -czf "$root/dist/pao-relay-src.tar.gz" pao-relay
rm -rf "$work"
echo "wrote dist/pao-relay-src.tar.gz"
