#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
for target in web nodejs; do
  wasm-pack build --release --target "$target" --out-name kaspa_txscript_engine --out-dir "pkg/$target" -- --locked
done
