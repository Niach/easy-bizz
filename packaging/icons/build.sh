#!/usr/bin/env bash
# Regenerates the raster icons (committed, so that no build needs a
# rasterizer) from easy-bizz.svg, in the Linux build container.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/../common.sh"

build_image linux
in_image linux -v "$PACKAGING/icons:/icons" -- bash -euc '
  t="$(mktemp -d)"
  for s in 16 24 32 48 64 128 256 512 1024; do rsvg-convert -w $s -h $s /icons/easy-bizz.svg -o $t/$s.png; done
  cp $t/256.png /icons/easy-bizz.png
  convert $t/16.png $t/24.png $t/32.png $t/48.png $t/64.png $t/256.png /icons/easy-bizz.ico
  # .icns = a list of (type, length, PNG) after an 8-byte header.
  python3 - "$t" <<PY
import struct, sys
kinds = [("ic11", 32), ("ic12", 64), ("ic07", 128), ("ic13", 256), ("ic08", 256), ("ic14", 512), ("ic09", 512), ("ic10", 1024)]
body = b""
for kind, size in kinds:
    png = open(f"{sys.argv[1]}/{size}.png", "rb").read()
    body += kind.encode() + struct.pack(">I", len(png) + 8) + png
open("/icons/easy-bizz.icns", "wb").write(b"icns" + struct.pack(">I", len(body) + 8) + body)
PY'
