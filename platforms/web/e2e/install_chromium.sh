#!/bin/sh
set -eu
node=$1
cli=$2
shift 2
exec "$node" "$cli" install --only-shell chromium "$@"
