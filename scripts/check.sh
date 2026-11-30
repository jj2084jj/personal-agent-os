#!/bin/sh
# CI gate. Live Claude tests are separate (they use your login and cost cents):
#   cargo test -p pao-host --test claude_live -- --ignored --test-threads=1
set -eu
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check advisories bans licenses sources
cargo audit
