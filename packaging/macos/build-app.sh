#!/usr/bin/env bash
# Builds Sennit.app and a .dmg from a macOS binary (ideally universal: arm64 + x86_64).
#
#   packaging/macos/build-app.sh <binary> <version> <out-dir>
#
# Needs the macOS tools `iconutil`, `sips`, `codesign` and `hdiutil` (all part of macOS).
# The app is signed ad hoc only (no Apple Developer ID, no notarization): macOS asks the user
# to allow it once (System Settings > Privacy & Security > Open Anyway).
set -euo pipefail

bin="${1:?binary}"
version="${2:?version}"
out="${3:-dist}"
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
app="$work/Sennit.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$out"

# Same internal name as the Linux and Windows builds (see crates/ui/src/brand.rs).
install -m 755 "$bin" "$app/Contents/MacOS/sennit"

# Icon: an iconset from the exported PNGs (1024 is scaled up from 512).
set_dir="$work/AppIcon.iconset"
mkdir -p "$set_dir"
icons="$root/packaging/icons"
cp "$icons/icon-16.png" "$set_dir/icon_16x16.png"
cp "$icons/icon-32.png" "$set_dir/icon_16x16@2x.png"
cp "$icons/icon-32.png" "$set_dir/icon_32x32.png"
cp "$icons/icon-64.png" "$set_dir/icon_32x32@2x.png"
cp "$icons/icon-128.png" "$set_dir/icon_128x128.png"
cp "$icons/icon-256.png" "$set_dir/icon_128x128@2x.png"
cp "$icons/icon-256.png" "$set_dir/icon_256x256.png"
cp "$icons/icon-512.png" "$set_dir/icon_256x256@2x.png"
cp "$icons/icon-512.png" "$set_dir/icon_512x512.png"
sips -z 1024 1024 "$icons/icon-512.png" --out "$set_dir/icon_512x512@2x.png" >/dev/null
iconutil -c icns "$set_dir" -o "$app/Contents/Resources/AppIcon.icns"

sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

for f in LICENSE-MIT LICENSE-APACHE NOTICE THIRD_PARTY_LICENSES.txt; do
  if [ -f "$root/$f" ]; then cp "$root/$f" "$app/Contents/Resources/"; fi
done

# Ad-hoc signature: Apple Silicon refuses to run unsigned code, and the bundle changed above.
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict --verbose=2 "$app"

# The disk image: the app plus a link to /Applications to drag it onto.
stage="$work/dmg"
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
dmg="$out/sennit-$version-macos-universal.dmg"
rm -f "$dmg"
hdiutil create -volname "Sennit $version" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg" >/dev/null
echo "$dmg"
