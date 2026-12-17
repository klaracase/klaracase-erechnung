#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

echo "Building klaracase-erechnung for wasm32-unknown-unknown (release)..."
cargo build --release --target wasm32-unknown-unknown --features wasm

echo "Generating wasm-bindgen web package in pkg/..."
rm -rf pkg
wasm-bindgen \
  --target web \
  --out-dir pkg \
  target/wasm32-unknown-unknown/release/klaracase_erechnung.wasm

ls -lh pkg/klaracase_erechnung*
