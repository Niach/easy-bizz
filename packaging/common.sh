# Shared by the packaging scripts (sourced, not run). Nothing here installs
# anything on the machine: compilers, SDKs and tools live in containers or
# under $WORK.
# shellcheck shell=bash

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PACKAGING="$ROOT/packaging"

APP_ID="io.github.niach.easybizz"
APP_NAME="easy-bizz"
BIN_NAME="easy-bizz"
PACKAGE="easy-bizz-desktop"

# The workspace version is the product version.
VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml")"
RUST_VERSION="$(sed -n 's/^channel = "\(.*\)"/\1/p' "$ROOT/rust-toolchain.toml")"
[ -n "$VERSION" ] && [ -n "$RUST_VERSION" ] || { echo "cannot read the versions" >&2; exit 1; }

# Packaging has its own target directories: the containers' libc and compilers
# differ from the host's.
WORK="${EASY_BIZZ_PACKAGING_DIR:-${CARGO_TARGET_DIR:-$ROOT/target}/packaging}"
OUT="${EASY_BIZZ_DIST_DIR:-$WORK/dist}"
mkdir -p "$WORK" "$OUT"

# The cargo caches (sources only) are shared with the containers.
CARGO_CACHE="${CARGO_HOME:-$HOME/.cargo}"
DOCKER="${DOCKER:-docker}"

# build_image <name> [build args…]: packaging/<name>/Dockerfile.
build_image() {
  local name="$1"; shift
  "$DOCKER" build -q -t "easy-bizz-packaging-$name" \
    --build-arg "RUST_VERSION=$RUST_VERSION" "$@" "$PACKAGING/$name" >/dev/null
}

# in_image <name> [docker args… --] <command…>: run as the calling user with
# the sources read-only at /src, the target directory at /target and the
# artifacts directory at /out.
in_image() {
  local name="$1"; shift
  local extra=()
  while [ "$1" != "--" ]; do extra+=("$1"); shift; done
  shift
  mkdir -p "$WORK/$name" "$CARGO_CACHE/registry" "$CARGO_CACHE/git"
  "$DOCKER" run --rm --init --user "$(id -u):$(id -g)" \
    -e HOME=/tmp -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/target \
    ${CARGO_BUILD_JOBS:+-e "CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS"} \
    -v "$ROOT:/src:ro" -v "$WORK/$name:/target" -v "$OUT:/out" \
    -v "$CARGO_CACHE/registry:/cargo/registry" -v "$CARGO_CACHE/git:/cargo/git" \
    -w /src ${extra[@]+"${extra[@]}"} "easy-bizz-packaging-$name" "$@"
}

# fetch <url> <sha256> <file>: a pinned download, kept once verified.
fetch() {
  local url="$1" sha="$2" file="$3"
  check() { echo "$sha  $1" | { sha256sum -c - 2>/dev/null || shasum -a 256 -c - 2>/dev/null; } >/dev/null; }
  if [ ! -f "$file" ] || ! check "$file"; then
    mkdir -p "$(dirname "$file")"
    curl -fsSL --retry 3 -o "$file.part" "$url"
    check "$file.part" || { echo "checksum mismatch: $url" >&2; rm -f "$file.part"; return 1; }
    mv "$file.part" "$file"
  fi
}
