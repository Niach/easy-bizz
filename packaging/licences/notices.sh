#!/usr/bin/env bash
# Writes the third-party notices that ship with every package:
#
#   notices.sh <rust target> [<rust target>…] > THIRD-PARTY-NOTICES.txt
#
# = the licence texts of every crate the binary links on these targets
# (cargo-about, read from the crates' sources), the bundled fonts and the
# official validation artefacts.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/tools.sh"
[ $# -gt 0 ] || { echo "usage: notices.sh <rust target>…" >&2; exit 2; }

about="$(licence_tool cargo-about)"
targets=(); for t in "$@"; do targets+=(--target "$t"); done
cargo fetch --locked --manifest-path "$ROOT/Cargo.toml" >&2
crates="$(mktemp)"; trap 'rm -f "$crates"' EXIT
"$about" -L error generate --frozen --fail -c "$PACKAGING/licences/about.toml" "${targets[@]}" \
  -m "$ROOT/crates/desktop/Cargo.toml" "$PACKAGING/licences/about.hbs" -o "$crates" >&2

rule="--------------------------------------------------------------------------------"
section() { # <title> <file>
  printf '\n%s\n%s\n%s\n\n' "$rule" "$1" "$rule"; tr -d '\r' < "$2"
}
printf '%s %s: third-party notices\n\n' "$APP_NAME" "$VERSION"
echo "The program contains the Rust standard library (Apache-2.0 OR MIT,"
echo "https://github.com/rust-lang/rust). Links below are relative to"
printf 'https://github.com/Niach/easy-bizz\n\n'
cat "$ROOT/THIRD-PARTY-NOTICES.md"
for f in "$ROOT"/crates/desktop/assets/fonts/*-OFL.txt; do
  section "Font $(basename "$f" -OFL.txt) (SIL Open Font License 1.1)" "$f"
done
section "Lucide icons" "$ROOT/crates/desktop/assets/icons/Lucide-LICENSE.txt"
for f in "$ROOT"/crates/docread/licences/*.txt; do
  section "For reading PDFs: $(basename "$f" .txt) (BSD-3-Clause)" "$f"
done
for f in "$ROOT"/crates/pack-de/artefacts/LICENSES/*.txt; do
  section "Validation artefacts: $(basename "$f" .txt)" "$f"
done
printf '\n%s\nRust crates\n%s\n\n' "$rule" "$rule"
cat "$crates"
