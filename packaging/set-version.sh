#!/usr/bin/env bash
# Gives the workspace another version: packaging/set-version.sh 0.1.7
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[[ "${1:-}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "usage: set-version.sh <x.y.z>" >&2; exit 2; }
old="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)"
for f in Cargo.toml crates/vault/app.json crates/accounting/app.json; do
  sed -e "s/^\(  *\"version\": \)\"$old\"/\1\"$1\"/" -e "s/^version = \"$old\"/version = \"$1\"/" "$f" > "$f.new"
  cat "$f.new" > "$f"; rm "$f.new"
done
cargo update --workspace --quiet
echo "$old -> $1"
