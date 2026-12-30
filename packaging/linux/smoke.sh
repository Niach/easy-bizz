#!/usr/bin/env bash
# Installs and starts both packages in clean containers (software
# rendering, a virtual X server) and saves a screenshot of each window to <dist>/smoke/:
# the .deb on Ubuntu 22.04, the AppImage on Fedora. Fails when the app exits
# early, opens no window, or paints an empty one.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/../common.sh"
mkdir -p "$OUT/smoke"

smoke() { # <image> <screenshot name> <setup> <command>
  echo "== $2"
  "$DOCKER" run --rm --init -v "$OUT:/out" -v "$PACKAGING/linux/smoke-in-container.sh:/smoke.sh:ro" \
    -v "$PACKAGING/smoke-reader.sh:/smoke-reader.sh:ro" -v "$ROOT/crates/docread/tests/files/s_a_gut.pdf:/scan.pdf:ro" \
    -e "APP_ID=$APP_ID" -e "OWNER=$(id -u):$(id -g)" "$1" \
    bash -euc "($3) >/tmp/setup.log 2>&1 || { tail -30 /tmp/setup.log; exit 1; }; bash /smoke-reader.sh /scan.pdf $4; bash /smoke.sh /out/smoke/$2.png $4"
}

# OpenGL here: the software Vulkan driver of Ubuntu 22.04 (Mesa 23.2 llvmpipe)
# leaves gpui's window empty. Newer Mesa versions draw it.
smoke ubuntu:22.04 deb-ubuntu-22.04 "
  export DEBIAN_FRONTEND=noninteractive; apt-get update
  apt-get install -y --no-install-recommends /out/${BIN_NAME}_${VERSION}_amd64.deb
  apt-get install -y --no-install-recommends xvfb x11-utils imagemagick libegl1 libgl1-mesa-dri" "$BIN_NAME"

# No FUSE in a container: the AppImage unpacks itself.
smoke fedora:latest appimage-fedora "
  dnf install -y --setopt=install_weak_deps=False xorg-x11-server-Xvfb xwininfo xprop ImageMagick mesa-vulkan-drivers vulkan-loader" \
  "env APPIMAGE_EXTRACT_AND_RUN=1 /out/$BIN_NAME-$VERSION-x86_64.AppImage"
