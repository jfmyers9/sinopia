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
cp crates/sinopia-fonts/fonts/LICENSE "$out/font-license.txt"

# Revise the worker with the shipped reader, even when only WASM changed.
# Never enumerate the build directory. It can contain private or stale files.
(
    cd "$out"
    set -- index.html reader.js reader.css mark.svg coast.svg books.mjs cache.mjs \
        dictionary.css dictionary.mjs library.css library.mjs notes.mjs position.mjs \
        preferences.mjs shelf.mjs statistics.css statistics.mjs sync.mjs \
        sinopia_web.js sinopia_web_bg.wasm the-tide-clock.txt the-tide-clock.epub
    printf 'const assets = [\n'
    printf "  '%s',\n" "$@"
    printf '];\n'
    checksums=$(cksum "$@")
    printf 'const revision = "%s";\n' "$(printf '%s' "$checksums" | cksum)"
) > "$out/offline.js"
cat platforms/web/offline.js >> "$out/offline.js"
