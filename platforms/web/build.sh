#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
target=${CARGO_TARGET_DIR:-target}
export PATH="$target/web-tools/bin:$PATH"
out="$target/web"
mkdir -p "$out"
cargo build --locked --release --target wasm32-unknown-unknown -p sinopia-web
wasm-bindgen --target web --no-typescript --out-dir "$out" \
    "$target/wasm32-unknown-unknown/release/sinopia_web.wasm"
cp platforms/web/public/* examples/the-tide-clock.txt examples/the-tide-clock.epub "$out/"
cp platforms/desktop/assets/fonts/LICENSE "$out/font-license.txt"
