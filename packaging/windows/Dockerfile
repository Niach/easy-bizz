# The Windows cross build: clang-cl + lld against the Microsoft CRT/SDK that
# cargo-xwin downloads (Microsoft's licence terms apply to it), NSIS for the
# installer, vkd3d-compiler for gpui's Direct3D shaders.

# Debian's own vkd3d-compiler has no HLSL front end yet: build the tool.
FROM debian:trixie-slim AS vkd3d
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      build-essential curl ca-certificates xz-utils bison flex pkg-config \
      spirv-headers libvulkan-dev mingw-w64-tools libjson-perl libxml-libxml-perl \
    && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL -o /tmp/vkd3d.tar.xz https://dl.winehq.org/vkd3d/source/vkd3d-2.2.tar.xz \
    && echo "6f8cdbfc52e36eb74ab6aff42b1e958c3d9af912ab8f23d16d63711f2bab051b  /tmp/vkd3d.tar.xz" | sha256sum -c - \
    && mkdir /tmp/vkd3d && tar -xJf /tmp/vkd3d.tar.xz -C /tmp/vkd3d --strip-components=1 \
    && cd /tmp/vkd3d && ./configure --prefix=/opt/vkd3d --disable-shared --enable-static \
         --disable-tests --disable-demos WIDL=x86_64-w64-mingw32-widl \
    && make -j"$(nproc)" && install -D vkd3d-compiler /opt/vkd3d/bin/vkd3d-compiler

FROM debian:trixie-slim
COPY --from=vkd3d /opt/vkd3d/bin/vkd3d-compiler /usr/local/bin/

RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      build-essential clang lld llvm cmake ninja-build pkg-config curl ca-certificates git \
      nsis python3 file \
    && rm -rf /var/lib/apt/lists/*

ARG RUST_VERSION
ENV RUSTUP_HOME=/opt/rustup PATH=/opt/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
RUN curl -fsSL https://sh.rustup.rs | CARGO_HOME=/opt/cargo sh -s -- \
      -y --no-modify-path --profile minimal --default-toolchain "$RUST_VERSION" \
      -c rustfmt -c clippy -t x86_64-pc-windows-msvc

RUN curl -fsSL -o /tmp/xwin.tgz https://github.com/rust-cross/cargo-xwin/releases/download/v0.25.0/cargo-xwin-v0.25.0.x86_64-unknown-linux-musl.tar.gz \
    && echo "0f09f9df77889309550cf868f38172b3adc103f6509078c1130c145fc3016a85  /tmp/xwin.tgz" | sha256sum -c - \
    && tar -xzf /tmp/xwin.tgz -C /usr/local/bin cargo-xwin && rm /tmp/xwin.tgz
