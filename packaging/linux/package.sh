#!/usr/bin/env bash
# Runs INSIDE the Linux build container (build.sh starts it): the built binary
# → /out/<name>-<version>-x86_64.AppImage and /out/<name>_<version>_amd64.deb.
set -euo pipefail

BIN="/target/dist/$BIN_NAME"
STAGE=/target/stage
GLIBC_FLOOR=2.35
umask 022

# The files both packages share, below <root>/usr.
install_tree() {
  local root="$1"
  install -Dm755 "$BIN" "$root/usr/bin/$BIN_NAME"
  install -Dm644 "/src/packaging/linux/$APP_ID.desktop" "$root/usr/share/applications/$APP_ID.desktop"
  install -Dm644 /src/packaging/icons/easy-bizz.png "$root/usr/share/icons/hicolor/256x256/apps/$APP_ID.png"
  install -Dm644 /src/packaging/icons/easy-bizz.svg "$root/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg"
  install -Dm644 -t "$root/usr/share/doc/$BIN_NAME" /src/LICENSE-APACHE /src/LICENSE-MIT "$STAGE/THIRD-PARTY-NOTICES.txt"
}

# No ELF file may need a newer glibc than the floor (weak symbols count too).
check_glibc() {
  local f newest
  for f in "$@"; do
    newest="$(objdump -T "$f" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -1)"
    if [ "$(printf '%s\n%s\n' "${newest:-0}" "$GLIBC_FLOOR" | sort -V | tail -1)" != "$GLIBC_FLOOR" ]; then
      echo "$f needs glibc $newest, the floor is $GLIBC_FLOOR" >&2; exit 1
    fi
  done
}

desktop-file-validate "/src/packaging/linux/$APP_ID.desktop"

# --- AppImage -----------------------------------------------------------------
# Bundled: the libraries a bare desktop may lack. From the host: libc, the X11
# and Wayland clients, and the graphics driver stack (opened at run time).
APPDIR="$STAGE/AppDir"
rm -rf "$APPDIR"
install_tree "$APPDIR"
mkdir -p "$APPDIR/usr/lib"
while read -r name path; do
  case "$name" in
    libc.so.* | libm.so.* | libdl.so.* | libpthread.so.* | librt.so.* | libgcc_s.so.* | libxcb.so.1) ;;
    libXau.so.* | libXdmcp.so.* | libbsd.so.* | libmd.so.*) ;; # libxcb's own
    libxkbcommon.so.* | libxkbcommon-x11.so.* | libxcb-xkb.so.*) install -m644 "$path" "$APPDIR/usr/lib/$name" ;;
    *) echo "new library $name: bundle it or list it as the host's" >&2; exit 1 ;;
  esac
done < <(ldd "$BIN" | awk '$2 == "=>" { print $1, $3 }')
# RPATH, not LD_LIBRARY_PATH: programs the app starts must not inherit it.
patchelf --force-rpath --set-rpath '$ORIGIN/../lib' "$APPDIR/usr/bin/$BIN_NAME"
for f in "$APPDIR"/usr/lib/*; do patchelf --force-rpath --set-rpath '$ORIGIN' "$f"; done
for p in libxkbcommon0 libxkbcommon-x11-0 libxcb-xkb1; do
  install -Dm644 "/usr/share/doc/$p/copyright" "$APPDIR/usr/share/doc/$p/copyright"
done
check_glibc "$APPDIR/usr/bin/$BIN_NAME" "$APPDIR"/usr/lib/*

ln -s "usr/bin/$BIN_NAME" "$APPDIR/AppRun"
ln -s "usr/share/applications/$APP_ID.desktop" "$APPDIR/$APP_ID.desktop"
cp "$APPDIR/usr/share/icons/hicolor/256x256/apps/$APP_ID.png" "$APPDIR/$APP_ID.png"
ln -s "$APP_ID.png" "$APPDIR/.DirIcon"

appimage="/out/$BIN_NAME-$VERSION-x86_64.AppImage"
rm -f "$STAGE/app.squashfs"
mksquashfs "$APPDIR" "$STAGE/app.squashfs" -root-owned -noappend -quiet -no-progress -comp zstd -Xcompression-level 19
cat "$STAGE/runtime-x86_64" "$STAGE/app.squashfs" > "$appimage"
chmod 755 "$appimage"

# --- .deb ---------------------------------------------------------------------
DEB="$STAGE/deb"
rm -rf "$DEB"
mkdir -p "$DEB/debian"
root="$DEB/debian/$BIN_NAME"
install_tree "$root"
{
  echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
  echo "Upstream-Name: $APP_NAME"
  echo "Source: https://github.com/Niach/easy-bizz"
  echo
  echo "Files: *"
  echo "Copyright: the $APP_NAME contributors"
  echo "License: Apache-2.0 or Expat"
  echo " See LICENSE-APACHE, LICENSE-MIT and THIRD-PARTY-NOTICES.txt in this directory."
} > "$root/usr/share/doc/$BIN_NAME/copyright"
printf 'Source: %s\n\nPackage: %s\nArchitecture: amd64\n' "$BIN_NAME" "$BIN_NAME" > "$DEB/debian/control"
depends="$(cd "$DEB" && dpkg-shlibdeps -O "debian/$BIN_NAME/usr/bin/$BIN_NAME" | sed -n 's/^shlibs:Depends=//p')"
[ -n "$depends" ] || { echo "dpkg-shlibdeps found no dependencies" >&2; exit 1; }
mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: $BIN_NAME
Version: $VERSION
Architecture: amd64
Maintainer: The $APP_NAME contributors <noreply@easy-bizz.invalid>
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: $depends
Recommends: libvulkan1, mesa-vulkan-drivers | vulkan-icd, libegl1, libwayland-client0, libwayland-egl1
Section: office
Priority: optional
Homepage: https://github.com/Niach/easy-bizz
Description: read, check, create and archive e-invoices
 An offline desktop app for small and mid-sized businesses: XRechnung and
 ZUGFeRD invoices, an archive, and DATEV export. Invoices never leave the
 computer.
CONTROL
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$root/DEBIAN/md5sums"
dpkg-deb --root-owner-group -Zxz --build "$root" "/out/${BIN_NAME}_${VERSION}_amd64.deb"
