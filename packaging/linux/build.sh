#!/usr/bin/env bash
# Builds the AppImage and the .deb in an Ubuntu 22.04 container (needs docker
# or podman: DOCKER=podman, bash and curl; nothing is installed). Then:
# packaging/linux/smoke.sh.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/../common.sh"
[ "$(uname -m)" = x86_64 ] || { echo "x86_64 only for now" >&2; exit 1; }

build_image linux
stage="$WORK/linux/stage"
mkdir -p "$stage"
"$PACKAGING/licences/notices.sh" x86_64-unknown-linux-gnu > "$stage/THIRD-PARTY-NOTICES.txt"

# The AppImage's start-up code (MIT): prepended to a squashfs image.
fetch https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
  2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d "$stage/runtime-x86_64"

in_image linux -e EASY_BIZZ_FINTS_PRODUCT -e EASY_BIZZ_UPDATE_TEST_KEY -- cargo build --profile dist --locked -p "$PACKAGE"
in_image linux -e "APP_ID=$APP_ID" -e "APP_NAME=$APP_NAME" -e "BIN_NAME=$BIN_NAME" -e "VERSION=$VERSION" \
  -- /src/packaging/linux/package.sh
ls -l "$OUT"
