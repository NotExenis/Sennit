# Releasing and updates

## How updates work (and what they never do)

- The app only ever looks at **tagged GitHub releases** of its own repository. It never updates from a
  branch or a commit, and it never updates by itself.
- *Check for updates* (a button; optionally once at startup, off by default) makes one anonymous request
  and reports whether a newer release exists.
- *Update now* is a separate click. It downloads `SHA256SUMS`, `SHA256SUMS.sig` and the installer/AppImage
  for this system, and installs **only if** (1) the signature on `SHA256SUMS` verifies against the release
  public key built into the app (`packaging/release-signing.pub`, checked with `ssh-keygen -Y verify`,
  namespace `claude-ide-release`) and (2) the file's SHA-256 matches the signed list. Any failure discards
  the download and leaves the installed copy untouched. Downloads are https-only from the project's own
  release URLs.
- What "install" means per system: the **AppImage** is replaced in place (restart to use it); on
  **Windows** the verified installer is run; on **macOS** the verified dmg is mounted read-only, its app
  is copied with `ditto` next to the running `.app`, must pass `codesign --verify --strict`, and is then
  swapped in (the old bundle is put back if the swap fails) and restarted with `open -n`. A Mac copy run
  from the mounted dmg or from App Translocation (not moved out of Downloads) is not updated in place:
  the user is told to move it to Applications first. The macOS path has not been tried on a real Mac yet.
- A hash from the same place as the file would not protect against a compromised release, which is why the
  signature (made with a key that is *not* stored in the repository) is required.

## One-time setup (maintainer)

1. Create a dedicated signing key on a trusted machine (no passphrase, because CI has to use it):
   ```sh
   ssh-keygen -t ed25519 -N "" -C "sennit release signing" -f ~/sennit-release-key
   ```
2. Put the **public** key in the repository: copy the single line from `~/sennit-release-key.pub` into
   `packaging/release-signing.pub` (replace the placeholder) and commit it. It is compiled into the app.
3. Add the **private** key as a GitHub Actions secret named `RELEASE_SIGNING_KEY` (Settings -> Secrets and
   variables -> Actions): paste the whole contents of `~/sennit-release-key`. Keep an offline backup, then
   delete the file from your home folder. Never commit it.
4. Fill in `packaging/appimage/appimagetool.sha256` (see `packaging/README.md`).

## Cutting a release

The signing namespace keeps the app's old name (`claude-ide-release`), because installed copies check for it.

A release holds the Windows installer, the AppImage, the macOS dmg, `SHA256SUMS` and `SHA256SUMS.sig`. Keep
the last two and the file names: installed apps look for them and cannot update without them. (Versions up to
0.1.12 look for `claude-ide-…` files, which stopped with 0.1.23: they have to be updated by hand.)

1. Bump `version` in `Cargo.toml`, rewrite `packaging/release-notes.md` (its first line must name the
   version), add the bigger changes to `RELEASES` in `crates/ui/src/whats_new.rs` (the pop-up users get
   after updating; a test fails without an entry, `CLAUDE.md` says what belongs in it), commit, and tag it: `git tag v0.2.0 && git push origin v0.2.0`.
2. CI builds the AppImage, the Windows installer + zip and the macOS dmg (on an Intel machine first,
   on Apple Silicon ones only if that fails, because GitHub is often short of those), writes and signs `SHA256SUMS`, attests build
   provenance, and creates a **draft** release. A draft is invisible to the app's update check.
3. Review the draft, then publish it. From that moment installed apps can see it, and `distribute.yml`
   updates the package managers (their files go to the `packages` pre-release).

## Rotating or losing the key

Installed apps trust only the key they were built with. To rotate: ship a release (signed with the *old*
key) that contains the new public key, then switch CI to the new secret. If the private key leaks, treat it
as an incident: revoke the secret, publish a new build with a new key, and tell users to reinstall by hand.
Until a release is signed, users can still download it manually from the releases page and verify it with
`SHA256SUMS` and `gh attestation verify`.
