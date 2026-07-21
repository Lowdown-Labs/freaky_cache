#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p .cargo
cargo vendor vendor > .cargo/config.toml
echo "Vendored all deps into vendor/ and wrote .cargo/config.toml."
echo "Now: cargo build --release --offline"
