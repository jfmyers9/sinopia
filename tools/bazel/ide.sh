#!/bin/sh
set -eu
# The analyzer discovers manual targets too. Omit the deliberate violation.
generator="$PWD/$1"
cd "$BUILD_WORKSPACE_DIRECTORY"
exec "$generator" --bazel="${BAZEL:-bazel}" -- //... -//platforms/kindle:forbidden_tinyzip
