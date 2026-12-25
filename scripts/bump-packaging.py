#!/usr/bin/env python3
"""Points the package manifests at a release.

    scripts/bump-packaging.py VERSION LINUX_TARBALL_SHA256 WINDOWS_ZIP_SHA256 [DATE]

Updates packaging/arch/PKGBUILD, bucket/sennit.json (Scoop), the Flatpak manifest and adds the
release to the AppStream metainfo (DATE = YYYY-MM-DD, default today). Run by
.github/workflows/distribute.yml when a release is published; safe to run again (idempotent).
"""
import datetime
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
REPO = "https://github.com/NotExenis/Sennit"
# distribute.yml uploads the tarball and the zip here, to keep them off the release itself.
FILES = f"{REPO}/releases/download/packages"
PKGBUILD = ROOT / "packaging/arch/PKGBUILD"
SCOOP = ROOT / "bucket/sennit.json"
FLATPAK = ROOT / "packaging/flatpak/io.github.NotExenis.Sennit.yml"
METAINFO = ROOT / "packaging/flatpak/io.github.NotExenis.Sennit.metainfo.xml"


def sub_once(pattern, repl, text, what):
    new, n = re.subn(pattern, repl, text, count=1, flags=re.M)
    if n != 1:
        sys.exit(f"bump-packaging: could not find {what}")
    return new


def main():
    if len(sys.argv) not in (4, 5):
        sys.exit(__doc__)
    version, linux_sha, win_sha = sys.argv[1:4]
    date = sys.argv[4] if len(sys.argv) == 5 else datetime.date.today().isoformat()
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        sys.exit(f"bump-packaging: bad version {version!r}")
    for sha in (linux_sha, win_sha):
        if not re.fullmatch(r"[0-9a-f]{64}", sha):
            sys.exit(f"bump-packaging: bad sha256 {sha!r}")
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date):
        sys.exit(f"bump-packaging: bad date {date!r}")

    tarball = f"{FILES}/sennit-{version}-linux-x86_64.tar.gz"
    zipfile = f"{FILES}/sennit-{version}-windows-x64.zip"

    text = PKGBUILD.read_text()
    old_ver = re.search(r"^pkgver=(.*)$", text, re.M)
    text = sub_once(r"^pkgver=.*$", f"pkgver={version}", text, "pkgver")
    if not old_ver or old_ver.group(1) != version:
        text = sub_once(r"^pkgrel=.*$", "pkgrel=1", text, "pkgrel")
    source = f"{FILES}/sennit-${{pkgver}}-linux-x86_64.tar.gz"
    text = sub_once(r"^source=\(.*\)$", f'source=("{source}")', text, "source")
    text = sub_once(r"^sha256sums=\(.*\)$", f"sha256sums=('{linux_sha}')", text, "sha256sums")
    PKGBUILD.write_text(text)

    scoop = json.loads(SCOOP.read_text())
    scoop["version"] = version
    scoop["architecture"]["64bit"]["url"] = zipfile
    scoop["architecture"]["64bit"]["hash"] = win_sha
    # The bucket is read straight from main, so the new program and file names may only appear
    # together with the first release that uses them.
    scoop["bin"] = [["sennit.exe", "sennit"]]
    scoop["shortcuts"] = [["sennit.exe", "Sennit"]]
    scoop["autoupdate"]["architecture"]["64bit"]["url"] = (
        f"{FILES}/sennit-$version-windows-x64.zip"
    )
    SCOOP.write_text(json.dumps(scoop, indent=4) + "\n")

    text = FLATPAK.read_text()
    text = sub_once(r"^(\s+url: )https://github\.com/\S+-linux-x86_64\.tar\.gz$", rf"\g<1>{tarball}", text, "flatpak url")
    text = sub_once(r"^(\s+sha256: )[0-9a-f]{64}$", rf"\g<1>{linux_sha}", text, "flatpak sha256")
    FLATPAK.write_text(text)

    text = METAINFO.read_text()
    if f'<release version="{version}"' not in text:
        entry = (
            f'    <release version="{version}" date="{date}">\n'
            f'      <url type="details">{REPO}/releases/tag/v{version}</url>\n'
            f"    </release>\n"
        )
        text = sub_once(r"^(\s*<releases>\n)", rf"\g<1>{entry}", text, "<releases>")
        METAINFO.write_text(text)
    print(f"packaging now points at v{version}")


if __name__ == "__main__":
    main()
