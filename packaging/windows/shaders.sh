#!/usr/bin/env bash
# gpui compiles its Direct3D shaders in its build script, with fxc.exe and only
# on a Windows host. A cross build gets the same file (shaders_bytes.rs) here:
#
#   shaders.sh compile <gpui-windows src dir> <out dir>   with vkd3d-compiler
#   RUSTC_WRAPPER=shaders.sh                              puts it into OUT_DIR
#                                                         when gpui_windows builds
set -euo pipefail

if [ "${1:-}" = compile ]; then
  src="$2"; out="$3"
  mkdir -p "$out"; : > "$out/shaders_bytes.rs"
  shader() { # <file> <module> <stage> <stage short>
    local name="$2_$3"
    (cd "$src" && vkd3d-compiler -x hlsl -b dxbc-tpf -p "$4_4_1" -e "$name" -o "$out/$name.dxbc" "$1")
    echo "const $(echo "$name" | tr a-z A-Z)_BYTES: &[u8] = include_bytes!(\"$out/$name.dxbc\");" >> "$out/shaders_bytes.rs"
  }
  modules="$(sed -n '/let modules = \[/,/\];/s/^ *"\(.*\)",$/\1/p' "$src/../build.rs")"
  [ -n "$modules" ] || { echo "gpui's build.rs no longer lists its shader modules" >&2; exit 1; }
  for m in $modules; do
    shader shaders.hlsl "$m" vertex vs; shader shaders.hlsl "$m" fragment ps
  done
  shader color_text_raster.hlsl emoji_rasterization vertex vs
  shader color_text_raster.hlsl emoji_rasterization fragment ps
  exit 0
fi

if [ "${CARGO_CRATE_NAME:-}" = gpui_windows ] && [ -n "${OUT_DIR:-}" ]; then
  cp "${SHADERS_DIR:?}/shaders_bytes.rs" "$OUT_DIR/"
fi
exec "$@"
