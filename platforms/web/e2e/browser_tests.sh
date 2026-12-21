#!/bin/sh
set -eu
# Give Playwright a writable copy of its suite with the same relative paths
# as npm test, isolated from any checkout-local node_modules or target/web.
node="$PWD/$1"
cli="$PWD/$2"
suite="$TEST_TMPDIR/platforms/web/e2e"
mkdir -p "$suite" "$TEST_TMPDIR/target"
cp platforms/web/e2e/*.mjs platforms/web/e2e/serve.py "$suite/"
ln -s "${cli%/playwright/cli.js}" "$suite/node_modules"
ln -s "$PWD/examples" "$TEST_TMPDIR/examples"
ln -s "$PWD/$3" "$TEST_TMPDIR/target/web"
cd "$suite"
exec "$node" "$cli" test --output "$TEST_UNDECLARED_OUTPUTS_DIR"
