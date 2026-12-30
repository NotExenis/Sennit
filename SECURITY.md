# Security policy

## Reporting a vulnerability

Please **do not open a public issue**. Use GitHub's private vulnerability reporting (the
"Security" tab -> "Report a vulnerability") with steps to reproduce. You can expect an
acknowledgement within a few days. Until a fix is released please keep details private.

## What is security-sensitive here

- **Extensions** run WebAssembly in a `wasmi` sandbox (what they bring for the pane does not, see Pane programs). The design: only the `ide` host
  functions can be imported (no WASI, no network, no processes); each function needs a
  permission declared in the manifest and approved by the user, and is re-checked on every
  call (except the extension's own log and its own declared settings); every call has a fuel
  budget and memory/output caps; file access is confined to the
  open local folder (symlinks that escape are refused), also where "Go to definition" may lead;
  what a module returns is size-limited and checked, and hover text is shown without links or
  pictures; installed files are hashed and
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
- **Pane programs** are the user's own software, or come with an extension. They are native code, started **without internet and local
  network**, also for what they start. On Windows they can also only read their own folder, the open project, folders the user picked and what
  Windows opens to every AppContainer, and write only to a folder of their own; on Linux and macOS they have the user's rights for files.
  There a program that means harm could change files that something else runs later. So the question before one runs still matters. The
  exact command, with hidden characters written out, is shown when a program is added and again
  before a start when the command in its `pane.toml` changed. The same question comes in the chat when
  Claude wants to open one; after a yes, Claude can open that program, start it again and use its tools without asking.
  Claude can also write a program itself. The question then shows its whole code; nothing is written before the yes,
  and what is written is what was shown. The files go to a folder of the app, never of the project. The
  yes also covers later changes by Claude to the files in that folder, which are not shown.
  A program whose files changed is also started again by itself. So whoever may edit its files, such as
  Claude, can run what they wrote there.
  An extension can bring programs. Its review then says that it runs programs on the computer, and shows what it
  tells Claude. The question with the exact command still comes before the first start. Only scripts and data are
  allowed, no executables or libraries, and a program of an extension whose files changed since the install does not start.
  In scope: an extension that gets around any of this; a program that starts
  without that yes, or with another command than the one shown; an open project that adds or
  starts one; a file of the open project that runs in the place of the program's own, except after
  `-m` and where the question says so; a removed program that starts again; one that keeps
  running after Stop or after the app is gone; its tools reaching a chat that should not have them,
  or permission given to one program counting for another, or for a server of the same name that a
  project brings along;
  the token of its tools on a command line, in a log or in a file that stays; an offer that gets
  into a message without the user or attaches a file; opening files outside the project;
  a program that reaches the network, or on Windows a file it was not given.
  **Not noticed**, and not claimed to be: changes in the files of a program that no extension brought, or in what a plain
  name such as `python` stands for on `PATH`. On Linux and macOS a program can leave its process
  group on purpose and is then not ended with the app. The token keeps web pages and other
  programs from using the tools, but not software that already runs as the same user: that
  could read the token. A project's own Claude
  settings (`.claude/settings.json`) can allow any tool by name, so also those of a pane. What a
  tool returns goes to the model, as with any MCP server.
- **Git import** (skills, extensions) clones with hooks and unusual transports disabled.
- **Downloads**: updates, language servers and the speech model. Each is fetched only after the user asks for
  it. An update needs a valid signature from the project's release key and a matching checksum; the speech
  model and language servers fetched as a file must match a SHA-256 built into the app, and those from npm are
  installed with install scripts off. Getting around any of this is in scope.

## Releases and updates

Releases are built by the workflow in `.github/workflows/release.yml` from a version tag, published
as a draft that a maintainer reviews, and come with `SHA256SUMS`, its signature and GitHub build-provenance
attestations (`gh attestation verify <file> --repo <owner>/<repo>`). The app never updates by itself.
The optional check at startup only reports that a newer release exists. An update is downloaded and installed
only when the user presses "Check for updates" or "Update now", and only if the signature on `SHA256SUMS` and the
file's checksum verify. Links outside the project's repository are rejected. See [docs/RELEASING.md](docs/RELEASING.md). Code signing for Windows and macOS is planned
but not in place yet.

## Out of scope

- Problems that need an already-malicious local user account, or a malicious `ssh` server
  attacking a client the user chose to connect to (beyond what the app adds).
- Behavior of the AI vendors' CLIs themselves, or of models.
- An approved extension doing what its approved permissions allow.
- A pane program the user added doing what any program of theirs could do.

## Supported versions

The project is pre-1.0: only the latest release is supported, and fixes go into the next one.
