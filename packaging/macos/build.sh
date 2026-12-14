#!/usr/bin/env bash
# Builds easy-bizz.app for Apple silicon and Intel Macs in one, and its .dmg.
# Runs on macOS with the Xcode command line tools and Rust.
#
# Signing and notarisation are optional. Without them the app is signed ad hoc:
# it starts on the Mac that built it, elsewhere Gatekeeper blocks a download.
#
#   MACOS_SIGN_IDENTITY   a "Developer ID Application" identity in the keychain
#   NOTARY_KEY_PATH       App Store Connect API key (.p8 file)
#   NOTARY_KEY_ID         its key id
#   NOTARY_ISSUER_ID      its issuer id
#   BUILD_NUMBER          CFBundleVersion (default 1)
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/../common.sh"
[ "$(uname -s)" = Darwin ] || { echo "this build runs on macOS" >&2; exit 1; }
export CARGO_TARGET_DIR="$WORK/macos"
cd "$ROOT"

targets=(aarch64-apple-darwin x86_64-apple-darwin)
slices=()
for t in "${targets[@]}"; do
  rustup target add "$t"
  cargo build --profile dist --locked --target "$t" -p "$PACKAGE"
  slices+=("$CARGO_TARGET_DIR/$t/dist/$BIN_NAME")
done

# --- .app ---------------------------------------------------------------------
app="$CARGO_TARGET_DIR/$APP_NAME.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create "${slices[@]}" -output "$app/Contents/MacOS/$BIN_NAME"
sed -e "s/@VERSION@/$VERSION/" -e "s/@BUILD@/${BUILD_NUMBER:-1}/" \
  "$PACKAGING/macos/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp "$PACKAGING/icons/easy-bizz.icns" "$app/Contents/Resources/"
cp LICENSE-APACHE LICENSE-MIT "$app/Contents/Resources/"
"$PACKAGING/licences/notices.sh" "${targets[@]}" > "$app/Contents/Resources/THIRD-PARTY-NOTICES.txt"

# Last, because a file added after signing breaks the signature.
if [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$MACOS_SIGN_IDENTITY" "$app"
else
  echo "warning: no MACOS_SIGN_IDENTITY, the app is NOT signed (ad hoc only)" >&2
  codesign --force --sign - "$app"
fi
codesign --verify --strict --verbose=2 "$app"

# --- .dmg ---------------------------------------------------------------------
dmg="$OUT/$BIN_NAME-$VERSION-universal.dmg"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
# hdiutil fails now and then with "Resource busy" on hosted runners: retry.
for attempt in 1 2 3; do
  hdiutil create -volname "$APP_NAME" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg" && break
  [ "$attempt" = 3 ] && exit 1
  sleep 15
done

if [ -z "${MACOS_SIGN_IDENTITY:-}" ]; then
  echo "built (unsigned): $dmg"
  exit 0
fi
codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$dmg"
if [ -z "${NOTARY_KEY_PATH:-}" ] || [ -z "${NOTARY_KEY_ID:-}" ] || [ -z "${NOTARY_ISSUER_ID:-}" ]; then
  echo "warning: no notary key, the .dmg is signed but NOT notarised" >&2
  echo "built (signed, not notarised): $dmg"
  exit 0
fi
xcrun notarytool submit "$dmg" --key "$NOTARY_KEY_PATH" --key-id "$NOTARY_KEY_ID" \
  --issuer "$NOTARY_ISSUER_ID" --wait
# Staple the ticket: Gatekeeper then needs no network.
xcrun stapler staple "$dmg"
xcrun stapler validate "$dmg"
spctl --assess --type open --context context:primary-signature --verbose "$dmg"
echo "built (signed and notarised): $dmg"
