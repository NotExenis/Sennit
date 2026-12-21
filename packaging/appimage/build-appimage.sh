#!/bin/sh
# Builds an AppImage from a release binary.
#
#   packaging/appimage/build-appimage.sh <binary> <version> [out-dir]
#
# Needs `appimagetool` on PATH (or APPIMAGETOOL pointing at it). The AppImage carries update
# information for AppImageUpdate (delta updates the *user* starts; nothing updates by itself).
# GPU drivers, Vulkan and Wayland libraries are deliberately NOT bundled: they must match the
# host and are loaded at run time. Build on an old distro (the CI uses Ubuntu 22.04) so the
# glibc requirement stays low.
set -eu
bin="${1:?usage: build-appimage.sh <binary> <version> [out-dir]}"
version="${2:?usage: build-appimage.sh <binary> <version> [out-dir]}"
out="${3:-dist}"
here="$(cd "$(dirname "$0")/../.." && pwd)"
tool="${APPIMAGETOOL:-appimagetool}"
repo_owner="${REPO_OWNER:-NotExenis}"
repo_name="${REPO_NAME:-Sennit}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
app="$work/AppDir"

install -Dm755 "$bin" "$app/usr/bin/sennit"
for s in 16 24 32 48 64 128 256 512; do
  install -Dm644 "$here/packaging/icons/icon-$s.png" "$app/usr/share/icons/hicolor/${s}x${s}/apps/sennit.png"
done
install -Dm644 "$here/packaging/icons/icon-256.png" "$app/sennit.png"
sed 's|^Exec=.*|Exec=sennit %F|' "$here/packaging/linux/sennit.desktop" > "$app/sennit.desktop"
install -Dm644 "$app/sennit.desktop" "$app/usr/share/applications/sennit.desktop"
install -Dm644 "$here/LICENSE-MIT" "$app/usr/share/doc/sennit/LICENSE-MIT"
install -Dm644 "$here/LICENSE-APACHE" "$app/usr/share/doc/sennit/LICENSE-APACHE"
install -Dm644 "$here/NOTICE" "$app/usr/share/doc/sennit/NOTICE"
[ -f "$here/THIRD_PARTY_LICENSES.txt" ] && install -Dm644 "$here/THIRD_PARTY_LICENSES.txt" "$app/usr/share/doc/sennit/THIRD_PARTY_LICENSES.txt"

cat > "$app/AppRun" <<'RUN'
#!/bin/sh
exec "$(dirname "$(readlink -f "$0")")/usr/bin/sennit" "$@"
RUN
chmod +x "$app/AppRun"

mkdir -p "$out"
file="$out/sennit-$version-x86_64.AppImage"
ARCH=x86_64 "$tool" --no-appstream \
  -u "gh-releases-zsync|$repo_owner|$repo_name|latest|sennit-*-x86_64.AppImage.zsync" \
  "$app" "$file"
# appimagetool writes the .zsync next to the AppImage (in the current directory).
[ -f "$(basename "$file").zsync" ] && mv "$(basename "$file").zsync" "$out/"
echo "built $file"
