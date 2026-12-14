#!/usr/bin/env bash
# Cross-builds the Windows .exe and its installer in a container (needs docker
# or podman, bash and curl; nothing is installed). cargo-xwin downloads the
# Microsoft CRT and Windows SDK on the first run; by running this you accept
# Microsoft's licence terms for them:
# https://go.microsoft.com/fwlink/?LinkId=2086102
#
# A cross build is for checking the code and for testing. The release build
# runs on Windows (.github/workflows/build.yml), where gpui's shaders come
# from Microsoft's own compiler.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/../common.sh"
TARGET=x86_64-pc-windows-msvc

build_image windows
stage="$WORK/windows/stage"
mkdir -p "$stage"
"$PACKAGING/licences/notices.sh" "$TARGET" > "$stage/THIRD-PARTY-NOTICES.txt"

in_image windows -e XWIN_CACHE_DIR=/target/xwin-cache -e "TARGET=$TARGET" -e "PACKAGE=$PACKAGE" \
  -- bash -euc '
    gpui="$(cargo metadata --locked --format-version 1 --filter-platform "$TARGET" \
      | python3 -c "import json, sys; print(next(p[\"manifest_path\"] for p in json.load(sys.stdin)[\"packages\"] if p[\"name\"] == \"gpui-pre-windows\"))")"
    /src/packaging/windows/shaders.sh compile "$(dirname "$gpui")/src" /target/shaders
    export SHADERS_DIR=/target/shaders RUSTC_WRAPPER=/src/packaging/windows/shaders.sh
    cargo xwin build --profile dist --locked --target "$TARGET" -p "$PACKAGE"'

in_image windows -- makensis -V2 -INPUTCHARSET UTF8 -NOCD "-DVERSION=$VERSION" "-DEXE=/target/$TARGET/dist/$BIN_NAME.exe" \
  -DSRC=/src -DNOTICES=/target/stage/THIRD-PARTY-NOTICES.txt \
  "-DOUTFILE=/out/$BIN_NAME-$VERSION-x86_64-setup.exe" /src/packaging/windows/installer.nsi
ls -l "$OUT"
