# Security policy

## Reporting a vulnerability

Please **do not open a public issue**. Use GitHub's private vulnerability reporting (the
"Security" tab -> "Report a vulnerability") with steps to reproduce. You can expect an
acknowledgement within a few days. Until a fix is released please keep details private.

## What is security-sensitive here

- **Extensions** run WebAssembly in a `wasmi` sandbox. The design: only the `ide` host
  functions can be imported (no WASI, no network, no processes); each function needs a
  permission declared in the manifest and approved by the user, and is re-checked on every
  call; every call has a fuel budget and memory/output caps; file access is confined to the
  open local folder (symlinks that escape are refused); installed files are hashed and
  re-verified on every load. A bypass of any of these (sandbox escape, permission bypass,
  path escape, install-check bypass, tamper-check bypass) is in scope.
- **Credentials**: the app must never read or transmit CLI login tokens. Anything that makes it
  do so is in scope.
- **SSH**: the app drives the system `ssh`; it must not read keys or passwords. Quoting or
  command-injection problems in the remote file operations are in scope.
- **Computer use** is off until the user allows it for one chat, or for the
  floating assistant until it is closed, and is never remembered over a restart.
  Anything that turns it on without the user, keeps it running after Stop, or goes around the system's
  permission dialogs is in scope. That a page on screen can try to mislead the model is a known risk
  of any such tool: the app warns about it and does not claim to prevent it.
- **Git import** (skills, extensions) clones with hooks and unusual transports disabled.

## Releases and updates

Releases are built by the workflow in `.github/workflows/release.yml` from a version tag, published
as a draft that a maintainer reviews, and come with `SHA256SUMS` and GitHub build-provenance
attestations (`gh attestation verify <file> --repo <owner>/<repo>`). The app never updates itself.
The optional update check reports only the existence of a newer release and opens its GitHub page;
it rejects any link outside the project's repository. Code signing for Windows and macOS is planned
but not in place yet.

## Out of scope

- Problems that need an already-malicious local user account, or a malicious `ssh` server
  attacking a client the user chose to connect to (beyond what the app adds).
- Behavior of the AI vendors' CLIs themselves, or of models.
- An approved extension doing what its approved permissions allow.

## Supported versions

The project is pre-1.0: only the latest commit on the default branch is supported.
