#!/usr/bin/env bash
# The Windows build ON Windows (Git Bash, Rust, Visual Studio Build Tools with
# the Windows SDK, NSIS 3). Two steps, so that the .exe can be signed before
# it goes into the installer:
#
#   build-native.sh exe         → prints the path of easy-bizz.exe
#   build-native.sh installer   → prints the path of the setup .exe
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/../common.sh"
TARGET=x86_64-pc-windows-msvc
export CARGO_TARGET_DIR="$(cygpath -m "$WORK/windows")"
exe="$WORK/windows/$TARGET/dist/$BIN_NAME.exe"
cd "$ROOT"

case "${1:-}" in
  exe)
    cargo build --profile dist --locked --target "$TARGET" -p "$PACKAGE" >&2
    cygpath -w "$exe"
    ;;
  installer)
    [ -f "$exe" ] || { echo "run 'build-native.sh exe' first" >&2; exit 1; }
    makensis="$(command -v makensis || true)"
    [ -n "$makensis" ] || makensis="/c/Program Files (x86)/NSIS/makensis.exe"
    [ -x "$makensis" ] || { echo "NSIS is missing (https://nsis.sourceforge.io)" >&2; exit 1; }
    notices="$WORK/windows/THIRD-PARTY-NOTICES.txt"
    "$PACKAGING/licences/notices.sh" "$TARGET" > "$notices"
    setup="$(cygpath -w "$OUT")\\$BIN_NAME-$VERSION-x86_64-setup.exe"
    MSYS2_ARG_CONV_EXCL='*' "$makensis" -V2 -INPUTCHARSET UTF8 -NOCD "-DVERSION=$VERSION" \
      "-DEXE=$(cygpath -w "$exe")" "-DSRC=$(cygpath -w "$ROOT")" "-DNOTICES=$(cygpath -w "$notices")" \
      "-DOUTFILE=$setup" "$(cygpath -w "$PACKAGING/windows/installer.nsi")" >&2
    echo "$setup"
    ;;
  *) echo "usage: build-native.sh exe|installer" >&2; exit 2 ;;
esac
