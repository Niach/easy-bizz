#!/usr/bin/env bash
# Regenerate the golden reference verdicts of the parity check by running the real
# KoSIT validator (Java) over every fixture of crates/pack-de/fixtures.
#
#   tools/kosit-parity/regenerate.sh [WORK_DIR]
#
# Needs: java (21: the encodings KoSIT reads are those of the JDK), curl, unzip,
# python3 with lxml (only to rebuild fixtures, see fixtures.py). Writes
# crates/pack-de/fixtures/golden/<suite>.<mode>.json and the encoding tables
# crates/einvoice-validate/src/charsets.rs.
# The default `cargo test` never runs this: it compares the Rust engine against
# the committed golden files. `cargo test -p pack-de -- --ignored` additionally
# re-runs this script and checks that the golden files did not change.
#
# Modes:
#   de             the official KoSIT configuration for XRechnung 3.0.2, as is
#   en16931-rules  harness: the CEN EN 16931 stylesheets of that configuration,
#                  scenario by root element, permissive schema (tests/harness/kosit)
#   auto           the official XRechnung scenarios plus one per Factur-X / ZUGFeRD
#                  profile (official XSD and Schematron), see factur_x.py
#   factur-x-<profile>-rules
#                  harness: the Schematron of that Factur-X profile alone, permissive
#                  schema
#
# With SUITE=<suite>, only the golden files of that suite are written.
#
# With CANDIDATES=<dir of mutate.py generate>, only those files are run, in the
# modes of zugferd-negative, and the golden files are written to <dir>.golden.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
PACK="$ROOT/crates/pack-de"
FIX="$PACK/fixtures"
WORK="${1:-${XDG_CACHE_HOME:-$HOME/.cache}/easy-bizz-kosit-parity}"
mkdir -p "$WORK"
WORK="$(cd "$WORK" && pwd)"

# shellcheck source=pins.env
source "$HERE/pins.env"

fetch() { # url dest sha256
  if [[ ! -f "$2" ]]; then
    echo "download $1" >&2
    curl -fsSL -o "$2.part" "$1"
    mv "$2.part" "$2"
  fi
  echo "$3  $2" | sha256sum -c --quiet -
}

JAR="$WORK/validator-$KOSIT_VERSION-standalone.jar"
fetch "$KOSIT_URL" "$JAR" "$KOSIT_SHA256"
fetch "$CONFIG_URL" "$WORK/$CONFIG_NAME.zip" "$CONFIG_SHA256"

# The configuration, unpacked fresh; the harness repository is a copy plus harness/.
rm -rf "$WORK/config" "$WORK/config-harness" "$WORK/out"
mkdir -p "$WORK/config"
(cd "$WORK/config" && unzip -q "$WORK/$CONFIG_NAME.zip")
cp -r "$WORK/config" "$WORK/config-harness"
mkdir -p "$WORK/config-harness/harness"
cp -r "$PACK/tests/harness/kosit/xsd" "$WORK/config-harness/harness/"
cp "$PACK/tests/harness/kosit/scenarios-en16931.xml" "$WORK/config-harness/"

# Factur-X: KoSIT runs the official files. The vendored ones must be those, byte
# for byte, except the EXTENDED stylesheet, which is the official one plus its patch.
fetch "$FACTURX_URL" "$WORK/factur-x.zip" "$FACTURX_SHA256"
rm -rf "$WORK/factur-x" "$WORK/factur-x-official"
mkdir -p "$WORK/factur-x"
(cd "$WORK/factur-x" && unzip -q "$WORK/factur-x.zip")
for p in 2:BASIC 3:EN16931 4:EXTENDED; do
  n="${p#*:}"
  src="$WORK/factur-x/${p%%:*}_Factur-X_1.10.0_$n"
  fx="$WORK/factur-x-official/${n,,}"
  mkdir -p "$fx/xsd" "$fx/xsl"
  cp "$src"/*.xsd "$fx/xsd/"
  cp "$src/_XSLT_$n"/* "$fx/xsl/"
done
python3 -I "$HERE/factur_x.py" "$WORK/config-harness" "$WORK/factur-x-official"
FX="$PACK/artefacts/factur-x-1.10.0"
PATCH="$FX/extended/xsl/FACTUR-X_EXTENDED.max.patch"
patch --quiet --binary "$WORK/factur-x-official/extended/xsl/FACTUR-X_EXTENDED.xslt" "$PATCH"
diff -r --exclude="$(basename "$PATCH")" "$WORK/factur-x-official" "$FX"

# The vendored artefacts must be the configuration's, byte for byte.
A="$PACK/artefacts/$(basename "$(ls -d "$PACK"/artefacts/xrechnung-*-config-*)")"
cmp "$A/scenarios.xml" "$WORK/config/scenarios.xml"
cmp "$A/xsl/EN16931-UBL-validation.xsl" "$WORK/config/resources/ubl/2.1/xsl/EN16931-UBL-validation.xsl"
cmp "$A/xsl/EN16931-CII-validation.xsl" "$WORK/config/resources/cii/16b/xsl/EN16931-CII-validation.xsl"
cmp "$A/xsl/XRechnung-UBL-validation.xsl" "$WORK/config/resources/xrechnung/3.0.2/xsl/XRechnung-UBL-validation.xsl"
cmp "$A/xsl/XRechnung-CII-validation.xsl" "$WORK/config/resources/xrechnung/3.0.2/xsl/XRechnung-CII-validation.xsl"

run() { # suite mode [directory, relative to the crate]
  local suite="$1" mode="$2" dir_of repo scen
  [[ -z "${SUITE:-}" || "$suite" == "$SUITE" ]] || return 0
  dir_of="$(cd "$PACK/${3:-fixtures/$1}" && pwd)"
  case "$mode" in
    de) repo="$WORK/config"; scen="$repo/scenarios.xml" ;;
    en16931-rules) repo="$WORK/config-harness"; scen="$repo/scenarios-en16931.xml" ;;
    *) repo="$WORK/config-harness"; scen="$repo/scenarios-$mode.xml" ;;
  esac
  # One run per directory, so that reports of equal file names never collide.
  while IFS= read -r dir; do
    local rel="${dir#"$dir_of"}"; rel="${rel#/}"
    local out="$WORK/out/$suite.$mode/$rel"
    mkdir -p "$out"
    mapfile -t files < <(find "$dir" -maxdepth 1 -type f -name '*.xml' | sort)
    [[ ${#files[@]} -eq 0 ]] && continue
    echo "kosit $suite.$mode ${rel:-.}: ${#files[@]} files" >&2
    (cd "$out" && LC_ALL=C.UTF-8 java -jar "$JAR" -r "$repo" -s "$scen" -o "$out" --serialize-report-input "${files[@]}" </dev/null >"$out/kosit.log" 2>&1) || true
  done < <(find "$dir_of" -type d | sort)
  mkdir -p "$GOLDEN"
  local config="$CONFIG_NAME" sha="$CONFIG_SHA256"
  case "$mode" in
    auto) config="$CONFIG_NAME + $FACTURX_NAME" ;;
    factur-x-*) config="$FACTURX_NAME"; sha="$FACTURX_SHA256" ;;
  esac
  python3 -I "$HERE/golden.py" "$WORK/out/$suite.$mode" "$dir_of" "$suite" "$mode" \
    "KoSIT Validator $KOSIT_VERSION" "$KOSIT_SHA256" "$config" "$sha" \
    >"$GOLDEN/$suite.$mode.json"
}

PROFILES=(basic en16931 extended)
GOLDEN="$FIX/golden"
if [[ -n "${CANDIDATES:-}" ]]; then
  CANDIDATES="$(cd "$CANDIDATES" && pwd)"
  GOLDEN="$CANDIDATES.golden"
  rel="$(realpath --relative-to="$PACK" "$CANDIDATES")"
  run zugferd-negative auto "$rel"
  for p in "${PROFILES[@]}"; do run zugferd-negative "factur-x-$p-rules" "$rel"; done
  echo "golden files of the candidates written to $GOLDEN" >&2
  exit
fi

# The encodings the XML parser of KoSIT, the JDK's, reads.
java --add-opens java.xml/com.sun.org.apache.xerces.internal.util=ALL-UNNAMED \
  "$HERE/Charsets.java" >"$WORK/charsets.rs"
cp "$WORK/charsets.rs" "$ROOT/crates/einvoice-validate/src/charsets.rs"

run kosit-testsuite de
run xrechnung-schematron de
run en16931-examples de
run en16931-examples en16931-rules
run en16931-unit en16931-rules
run format-negative de
run zugferd auto ../einvoice/tests/fixtures/easy-bizz/zugferd
for suite in zugferd-negative en16931-examples kosit-testsuite format-negative; do
  run "$suite" auto
done
for p in "${PROFILES[@]}"; do
  run zugferd-negative "factur-x-$p-rules"
  run xrechnung-schematron-cii "factur-x-$p-rules" fixtures/xrechnung-schematron/cii
  run en16931-unit-cii "factur-x-$p-rules" fixtures/en16931-unit/cii
done
echo "golden files written to $GOLDEN" >&2
