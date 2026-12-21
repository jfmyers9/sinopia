#!/bin/bash
# Include standalone firmware and files outside the selected target graph.
set -euo pipefail
rustfmt="$PWD/$1"
shift
cd "$BUILD_WORKSPACE_DIRECTORY"
git ls-files -z --cached --others --exclude-standard -- '*.rs' |
    xargs -0 "$rustfmt" --edition 2024 --config skip_children=true "$@"
