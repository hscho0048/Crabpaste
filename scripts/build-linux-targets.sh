#!/usr/bin/env bash
set -euo pipefail

rustup target add x86_64-unknown-linux-gnu
rustup target add aarch64-unknown-linux-gnu

cargo build --release -p crabpaste-gui -p crabpaste-cli --target x86_64-unknown-linux-gnu
cargo build --release -p crabpaste-gui -p crabpaste-cli --target aarch64-unknown-linux-gnu
