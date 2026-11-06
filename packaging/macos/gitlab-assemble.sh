#!/usr/bin/env bash
# Joins the two macOS halves into one universal Nuclear.app and packages it (dmg and zip) into out/.
# Usage: gitlab-assemble.sh <aarch64 release dir> <x86_64 release dir>
# The same steps as the `macos` job of .github/workflows/nuclear.yml.
set -euo pipefail
ARM="$1"; X86="$2"
VERSION="${SOLIDCRAFT_VERSION:-}"
[ -n "$VERSION" ] || VERSION="$(awk '/^\[/{p=($0=="[workspace.package]");next} p&&$1=="version"{gsub(/[" ]/,"",$3);print $3;exit}' Cargo.toml)"
SHORT_VERSION="${VERSION%%-*}"
APP=dist/Nuclear.app
rm -rf dist work out
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/Licenses" work bin/arm64 bin/x86_64 out
cp "$ARM/solidcraft" "$ARM/solidcraft-cli" bin/arm64/
cp "$X86/solidcraft" "$X86/solidcraft-cli" bin/x86_64/
chmod u+w bin/*/*
for f in bin/*/*; do codesign --remove-signature "$f" || true; done
lipo -create -output "$APP/Contents/MacOS/Nuclear" bin/arm64/solidcraft bin/x86_64/solidcraft
lipo -create -output "$APP/Contents/MacOS/solidcraft-cli" bin/arm64/solidcraft-cli bin/x86_64/solidcraft-cli
chmod +x "$APP/Contents/MacOS/"*
lipo -info "$APP/Contents/MacOS/Nuclear"
SRC=assets/icons/app/linux/exports/hicolor/512x512/apps/io.tangencylabs.solidcraft.png
ICONSET=work/Nuclear.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s "$SRC" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2)); [ $d -gt 512 ] && d=512
  sips -z $d $d "$SRC" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Nuclear.icns"
sed -e "s/@VERSION@/$VERSION/g" -e "s/@SHORT_VERSION@/$SHORT_VERSION/g" \
    -e 's#<string>SolidCraft</string>#<string>Nuclear</string>#g' \
    -e 's#<string>SolidCraft design</string>#<string>Nuclear design</string>#g' \
    assets/platforms/macos/Info.plist.in >"$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c 'Delete :CFBundleIconName' "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"
printf 'APPL????' >"$APP/Contents/PkgInfo"
for f in README.md LICENSE-MIT LICENSE-APACHE NOTICE ATTRIBUTION.md THIRD-PARTY-LICENSES.txt; do
  [ -f "$f" ] && cp "$f" "$APP/Contents/Resources/Licenses/"
done
codesign --force --sign - --timestamp=none --identifier io.tangencylabs.solidcraft.cli "$APP/Contents/MacOS/solidcraft-cli"
codesign --force --sign - --timestamp=none --entitlements packaging/macos/entitlements.plist "$APP"
codesign --verify --strict --deep --verbose=2 "$APP"
"$APP/Contents/MacOS/Nuclear" --version
mkdir -p work/dmg
cp -R "$APP" work/dmg/
ln -s /Applications work/dmg/Applications
cp LICENSE-MIT LICENSE-APACHE NOTICE work/dmg/
hdiutil create -volname Nuclear -srcfolder work/dmg -ov -format UDZO "out/Nuclear-$VERSION-macos-universal.dmg"
ditto -c -k --keepParent "$APP" "out/Nuclear-$VERSION-macos-universal.zip"
ls -lh out
