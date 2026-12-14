# Sourced: pinned cargo-deny and cargo-about, downloaded into $WORK/tools.
# shellcheck shell=bash
. "$(dirname "${BASH_SOURCE[0]}")/../common.sh"

# licence_tool <cargo-deny|cargo-about>: prints the path of the binary.
licence_tool() {
  local tool="$1" version triple sha
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) triple=x86_64-unknown-linux-musl ;;
    Darwin-arm64) triple=aarch64-apple-darwin ;;
    MINGW*-x86_64 | MSYS*-x86_64) triple=x86_64-pc-windows-msvc ;;
    *) echo "no pinned $tool for this machine" >&2; return 1 ;;
  esac
  case "$tool" in cargo-deny) version=0.22.3 ;; cargo-about) version=0.9.3 ;; esac
  case "$tool-$triple" in
    cargo-deny-x86_64-unknown-linux-musl) sha=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c ;;
    cargo-deny-aarch64-apple-darwin) sha=be9bf38764d7b87998a27cd1897e507161bd6ac18fca12609cb292b6853ba4c9 ;;
    cargo-deny-x86_64-pc-windows-msvc) sha=244ce1116e926a0c16dec32fffcaac92f6580c14768c8609c3be6861291d724c ;;
    cargo-about-x86_64-unknown-linux-musl) sha=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4 ;;
    cargo-about-aarch64-apple-darwin) sha=45520df8680978a6e7c4023ace0e3f311c73efc208cd68e5a7f4ed4822fa0349 ;;
    cargo-about-x86_64-pc-windows-msvc) sha=9e2942533ef1c592c4a70bdb384cae1550a3f5fc9ae40379b6662e3d2f16fe02 ;;
  esac
  local name="$tool-$version-$triple" exe="$tool"
  [ "$triple" = x86_64-pc-windows-msvc ] && exe="$tool.exe"
  fetch "https://github.com/EmbarkStudios/$tool/releases/download/$version/$name.tar.gz" \
    "$sha" "$WORK/tools/$name.tar.gz"
  # Read from stdin: Git Bash's tar takes the "D:" of a Windows path for a host.
  [ -x "$WORK/tools/$name/$exe" ] || tar -xzf - -C "$WORK/tools" < "$WORK/tools/$name.tar.gz" || return 1
  echo "$WORK/tools/$name/$exe"
}
