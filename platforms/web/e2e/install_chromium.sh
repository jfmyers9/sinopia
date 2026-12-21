#!/bin/sh
set -eu
node=$1
cli=$2
shift 2
# Other projects may use a different Chromium revision in this cache.
export PLAYWRIGHT_SKIP_BROWSER_GC=1
exec "$node" "$cli" install --only-shell chromium "$@"
