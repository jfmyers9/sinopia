#!/bin/sh
# Exercise both allowed and denied edges. A failed download or compilation
# must never be mistaken for proof that visibility works.
set -eu
cd "$(dirname "$0")/../.."

bazel=${BAZEL:-bazel}
"$bazel" run //:sync -- --check
"$bazel" run //:architecture
"$bazel" test //... --test_output=errors
"$bazel" run //:fmt -- --check
"$bazel" build --config=clippy //...
"$bazel" build --config=clippy --platforms=//:wasm32-unknown-unknown //platforms/web:sinopia_web
"$bazel" run //:ide
python3 tools/bazel/check_ide.py
for platform in thumbv7em-none-eabi wasm32-unknown-unknown; do
    "$bazel" build --platforms="//:$platform" \
        //crates/sinopia-reader:sinopia_reader \
        //crates/sinopia-reader:all_features \
        //crates/sinopia-statistics:portable //crates/sinopia-storage:portable \
        //platforms/esp32:sinopia_esp32 //platforms/kindle:sinopia_kindle
done

if log=$("$bazel" build --nobuild //platforms/kindle:forbidden_tinyzip 2>&1); then
    echo "Kindle unexpectedly has direct access to tinyzip" >&2
    exit 1
fi
if ! printf '%s\n' "$log" | grep -Fq "'//vendor/tinyzip:tinyzip' is not visible from"; then
    printf '%s\n' "$log" >&2
    exit 1
fi
echo "Bazel rejected a direct Kindle dependency on tinyzip."
