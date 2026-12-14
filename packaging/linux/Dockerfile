# The Linux build: Ubuntu 22.04 = glibc 2.35, the oldest system the AppImage
# and the .deb start on (package.sh checks that floor).
FROM ubuntu:22.04@sha256:b000e69a50ff940390233025e7a337fb8469b509e2334fa4d018ac30f3e18cdb

RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      build-essential clang cmake pkg-config curl ca-certificates git \
      libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libxcb1-dev libfontconfig1-dev \
      binutils file patchelf fakeroot dpkg-dev desktop-file-utils squashfs-tools zstd \
      librsvg2-bin imagemagick python3 \
    && rm -rf /var/lib/apt/lists/*

ARG RUST_VERSION
ENV RUSTUP_HOME=/opt/rustup PATH=/opt/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
RUN curl -fsSL https://sh.rustup.rs | CARGO_HOME=/opt/cargo sh -s -- \
      -y --no-modify-path --profile minimal --default-toolchain "$RUST_VERSION" \
      -c rustfmt -c clippy
