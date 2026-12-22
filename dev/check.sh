#!/bin/sh
# Everything that has to pass before a change goes in. The workflow on GitHub runs the same.
set -e
run="$(dirname "$0")/run.sh"
"$run" cargo fmt --all --check
"$run" cargo clippy --locked --workspace --all-targets -- -D warnings
"$run" cargo test --locked --workspace
"$run" sh -c 'command -v cargo-audit >/dev/null || cargo install --locked cargo-audit; cargo audit'
