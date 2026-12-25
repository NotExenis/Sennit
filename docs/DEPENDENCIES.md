# Dependencies

Why each less obvious crate is here. Add a line when you add a crate; "already in the tree" means
another dependency pulls it in anyway, so it costs no extra build time or size.

## Voice

`whisper-rs` (whisper.cpp, about 2 MB; needs `cmake` and a C++ compiler to build), `whisper-rs-sys` (already in the tree through it; pinned exactly, because `crates/voice/parakeet/` is built against its engine's headers) and `cc` as a build dependency (already in the tree; compiles Parakeet), `cpal` (microphone on macOS and Windows only; Linux runs `pw-record`, `parecord` or `arecord`, so no sound library is linked), `sha2` (already in the tree).

## Computer use

`enigo` (mouse and keyboard on macOS, Windows and X11), `xcap` (screenshots on macOS and Windows only; on Linux it would link PipeWire), `ashpd` (the Wayland portals; already in the tree through gpui, keep its `async-io` feature: `tokio` would change it for gpui too), `wayland-client`/`wayland-protocols` (size of the whole desktop), `x11rb` (X11 screenshots), `global-hotkey` (the assistant's shortcut on macOS, Windows and X11: small, and three system APIs we would otherwise write by hand), `async-io`, `futures-lite`, `windows-sys`, `image`, `base64` (all already in the tree).

## Extensions

`wasmi` (WebAssembly interpreter: small, no JIT, fuel metering, validates modules; chosen over wasmtime for binary size and attack surface), `toml` (manifest), `sha2` (integrity hashes), `lsp-types` and `anyhow` for the UI (already in the tree through gpui-component; needed to implement its `CompletionProvider`), `serde_json` in ui (theme namespacing), `wat` as a dev-dependency (WebAssembly test modules in text form).

## Editor features

`lsp-types` and `serde` in `lsp` (already in the tree through gpui-component; the LSP message types), `image` in ui (pasted images: decode, scale, re-encode; image tabs read the size from the header; already in the tree through gpui, whose features include ours), `base64` in agents (images sent inline to the Claude CLI; already in the tree through `remote`).

## Search and file style

`regex` (project search patterns; already in the tree through gpui), `ignore` (walks folders the way git sees them, `.gitignore` rules are too subtle to write by hand; was already built for a proc macro) and `globset` (comes with `ignore`; `.editorconfig` section names) in ui.
