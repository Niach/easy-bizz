#!/usr/bin/env bash
# The licence gate: fails when a dependency's licence is not on deny.toml's list.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/tools.sh"
deny="$(licence_tool cargo-deny)"
"$deny" --locked --manifest-path "$ROOT/Cargo.toml" check --hide-inclusion-graph licenses
