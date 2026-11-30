#!/bin/sh
# Server (Linux, systemd): build pao-relay from this directory and run it as a
# hardened service on 127.0.0.1:8787. Put TLS in front (see Caddyfile).
# usage: sudo ./install.sh
set -eu
[ "$(id -u)" = 0 ] || { echo "run with sudo"; exit 1; }
cd "$(dirname "$0")"
builder="${SUDO_USER:-root}"

if ! sudo -u "$builder" sh -c 'command -v cargo >/dev/null || [ -x "$HOME/.cargo/bin/cargo" ]'; then
    echo "installing Rust for $builder (rustup)"
    sudo -u "$builder" sh -c 'curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal'
fi
command -v cc >/dev/null || { echo "need a C toolchain: apt install build-essential (or dnf groupinstall 'Development Tools')"; exit 1; }

sudo -u "$builder" sh -c 'export PATH="$HOME/.cargo/bin:$PATH"; cargo build --release'
install -m 0755 target/release/pao-relay /usr/local/bin/pao-relay
install -m 0644 pao-relay.service /etc/systemd/system/pao-relay.service
systemctl daemon-reload
systemctl enable --now pao-relay
systemctl --no-pager --lines=3 status pao-relay
echo
echo "relay listening on 127.0.0.1:8787. Next: point a TLS proxy at it (Caddyfile), then on the Mac:"
echo "  PAO_RELAY_URL=wss://<your-domain> pao-host serve"
