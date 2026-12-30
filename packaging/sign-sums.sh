#!/usr/bin/env bash
# Signs a SHA256SUMS.txt with the update key in $UPDATE_KEY (Linux x86_64) and
# checks the signature with the keys that easy-bizz trusts.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
sums="$1"
tools="$(mktemp -d)"
# In memory, never on a disk.
key="$(mktemp -p /dev/shm)"
trap 'rm -rf "$tools" "$key"' EXIT
chmod 600 "$key"
printf '%s\n' "$UPDATE_KEY" > "$key"
unset UPDATE_KEY

fetch https://github.com/jedisct1/minisign/releases/download/0.12/minisign-0.12-linux.tar.gz \
  9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73 "$tools/minisign.tgz"
tar --warning=no-unknown-keyword -xzf "$tools/minisign.tgz" -C "$tools"
minisign="$tools/minisign-linux/x86_64/minisign"

"$minisign" -S -s "$key" -m "$sums" -x "$sums.minisig" -t "easy-bizz $VERSION" < /dev/null
for public in $(sed -n '/^pub const KEYS/,/;/p' "$ROOT/crates/updater/src/trust.rs" | grep -o '"RW[^"]*"' | tr -d '"'); do
  if "$minisign" -V -P "$public" -m "$sums" -x "$sums.minisig"; then exit 0; fi
done
echo "::error::easy-bizz does not know the key of this signature" >&2
rm -f "$sums.minisig"
exit 1
