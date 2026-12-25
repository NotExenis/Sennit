# Packaging assets

- `icons/icon.svg` is the logo (source of truth; a copy lives in `crates/ui/assets/`);
  `icon-*.png` are exports and `icon.ico` is the multi-size Windows icon.
  Regenerate: `rsvg-convert -w SIZE -h SIZE icon.svg -o icon-SIZE.png`, then
  `magick icon-16.png icon-32.png icon-48.png icon-64.png icon-128.png icon-256.png icon.ico`.
- `linux/sennit.desktop` is the desktop entry. Install it with the binary:
  `install -Dm755 target/release/ui ~/.local/bin/sennit`,
  `install -Dm644 packaging/linux/sennit.desktop ~/.local/share/applications/`,
  `install -Dm644 packaging/icons/icon-256.png ~/.local/share/icons/hicolor/256x256/apps/sennit.png`.
- Windows: embed `icons/icon.ico` in the executable when building the installer
  (not wired into the build yet). The macOS `.icns` is made from the PNGs by `macos/build-app.sh`.

## Release packages (built by `.github/workflows/release.yml`)

Tag `vX.Y.Z` (it must equal `version` in `Cargo.toml`) and push the tag. CI builds, then creates a
**draft** release for you to review and publish.

- **AppImage** (`appimage/build-appimage.sh`): built on Ubuntu 22.04 so the glibc requirement stays
  low; GPU/Vulkan/Wayland libraries are not bundled (they must match the host).
  *One-time step:* CI downloads `appimagetool` 1.9.0 and checks it against
  `appimage/appimagetool.sha256`. Fill that file in once, from a download you trust:
  `curl -fsSLO https://github.com/AppImage/appimagetool/releases/download/1.9.0/appimagetool-x86_64.AppImage`
  then `sha256sum appimagetool-x86_64.AppImage` and paste the hash. CI refuses to run while it is a placeholder.
- **Windows** (`windows/installer.iss`, Inno Setup): a per-user installer. The exe
  embeds the icon, a DPI-aware manifest and version info (`crates/ui/build.rs`). Unsigned for now;
  signing options for open source projects (for example SignPath Foundation) are listed in
  `docs/ROADMAP.md`.
- **macOS** (`macos/build-app.sh`, `macos/Info.plist`): one universal binary (arm64 + x86_64,
  `lipo`), wrapped in `Sennit.app` and a `.dmg`. Signed ad hoc only (no Developer ID, not
  notarized), so users allow it once in System Settings -> Privacy & Security. CI's macOS test job
  packages a debug build on every push to catch breakage before a release. The app takes `PATH` from
  the user's login shell at startup (`crates/ui/src/login_path.rs`), since apps started from Finder
  do not get it and would not find the vendor CLIs.
- **What the release holds**: the installer, the AppImage, the dmg, and `SHA256SUMS` with its
  signature (the app's updater needs both). Nothing else: other files go to `packages`, see below.
- **Release notes**: `release-notes.md`, rewritten for each release; its first line names the version.
- **Checksums and provenance**: `SHA256SUMS` is attached, and every built file gets a GitHub build-provenance
  attestation.

## Package managers (`.github/workflows/distribute.yml`)

Publishing a draft release starts `distribute.yml`. It points `arch/PKGBUILD`, `../bucket/sennit.json`
(Scoop), `flatpak/io.github.NotExenis.Sennit.yml` and the AppStream metainfo at the release
(`scripts/bump-packaging.py`, committed to `main` by the workflow), then updates the AUR, builds a
pacman package and opens a winget pull request. Jobs whose secrets are missing are
skipped with a warning. Release files used: `sennit-<v>-linux-x86_64.tar.gz` (Arch, Flatpak;
`linux/build-tarball.sh`) and `sennit-<v>-windows-x64.zip` (Scoop). `release.yml` builds
them but keeps them as workflow artifacts (GitHub deletes those after 90 days); `distribute.yml` uploads
them, and the pacman package, to one fixed pre-release tagged `packages`. Do not delete that one: the
manifests point at it.

### One-time setup (by the maintainer)

- **AUR** (`sennit-bin`): make an account on aur.archlinux.org, add an SSH public key to it, and
  set the repository secrets `AUR_SSH_PRIVATE_KEY` (a key used only for this), `AUR_USERNAME` and
  `AUR_EMAIL`. The first push creates the package.
- **pacman**: nothing to set up. Official Arch repositories only take packages adopted by an Arch
  maintainer, so this is a `.pkg.tar.zst` on the `packages` pre-release (`sudo pacman -U <url>`), next to the AUR.
- **Scoop**: nothing to set up; this repository is the bucket (`bucket/sennit.json`).
- **winget** (`NotExenis.Sennit`): the first version must be submitted by hand, e.g. with
  [Komac](https://github.com/russellbanks/Komac) (`komac new NotExenis.Sennit --urls <setup.exe url>
  --submit`) or `wingetcreate new <setup.exe url>` on Windows. Installer type `inno`, scope `user`.
  Then fork `microsoft/winget-pkgs` to your account and set the secret `WINGET_TOKEN` (a classic
  token with the `public_repo` scope); later versions are opened automatically.
- **Flathub** (`io.github.NotExenis.Sennit`): submit `flatpak/io.github.NotExenis.Sennit.yml` (with
  `flatpak/host-run`) as a pull request to `flathub/flathub` on its `new-pr` branch, following
  docs.flathub.org/docs/for-app-authors/submission. The `io.github.NotExenis` id is verified through
  the GitHub account. After it is accepted, Flathub's external data checker (`x-checker-data`) opens
  update pull requests in `flathub/io.github.NotExenis.Sennit` for each release. Expect review
  questions about `--talk-name=org.freedesktop.Flatpak` and `--filesystem=home`: the app has to run
  the user's own AI CLIs, git and ssh on the host, like the Zed and VS Code Flatpaks.
  Local test: `flatpak install flathub org.flatpak.Builder`, then
  `flatpak run org.flatpak.Builder --user --install --force-clean build-dir packaging/flatpak/io.github.NotExenis.Sennit.yml`
  (with a real tarball URL and checksum).
