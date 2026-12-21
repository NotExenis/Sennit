#!/bin/sh
# Packs a release binary as a plain tarball, the source for the Arch (AUR / pacman) package and the
# Flatpak:
#
#   packaging/linux/build-tarball.sh <binary> <version> [out-dir]
#
# Layout (a usr-style prefix, so packagers can copy it as is):
#   sennit-<version>/bin/sennit
#   sennit-<version>/share/applications/sennit.desktop
#   sennit-<version>/share/icons/hicolor/<size>/apps/sennit.png (+ scalable svg)
#   sennit-<version>/share/metainfo/io.github.NotExenis.Sennit.metainfo.xml
#   sennit-<version>/share/doc/sennit/{LICENSE-MIT,LICENSE-APACHE,NOTICE,THIRD_PARTY_LICENSES.txt}
set -eu
bin="${1:?usage: build-tarball.sh <binary> <version> [out-dir]}"
version="${2:?usage: build-tarball.sh <binary> <version> [out-dir]}"
out="${3:-dist}"
here="$(cd "$(dirname "$0")/../.." && pwd)"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
root="$work/sennit-$version"

install -Dm755 "$bin" "$root/bin/sennit"
install -Dm644 "$here/packaging/linux/sennit.desktop" "$root/share/applications/sennit.desktop"
for s in 16 24 32 48 64 128 256 512; do
  install -Dm644 "$here/packaging/icons/icon-$s.png" "$root/share/icons/hicolor/${s}x${s}/apps/sennit.png"
done
install -Dm644 "$here/packaging/icons/icon.svg" "$root/share/icons/hicolor/scalable/apps/sennit.svg"
install -Dm644 "$here/packaging/flatpak/io.github.NotExenis.Sennit.metainfo.xml" \
  "$root/share/metainfo/io.github.NotExenis.Sennit.metainfo.xml"
for f in LICENSE-MIT LICENSE-APACHE NOTICE THIRD_PARTY_LICENSES.txt; do
  [ -f "$here/$f" ] && install -Dm644 "$here/$f" "$root/share/doc/sennit/$f"
done

mkdir -p "$out"
file="$out/sennit-$version-linux-x86_64.tar.gz"
tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "$file" "sennit-$version"
echo "built $file"
