NVIDIA's Parakeet speech model, as run by whisper.cpp (MIT, see LICENSE).

- `parakeet.cpp`, `parakeet-arch.h`, `parakeet.h`: unchanged from https://github.com/ggml-org/whisper.cpp
  at c331e9ca30b539cb5104150cabd654b6d6cd011c (11 December 2026).
- `ggml/`: headers of the engine (ggml) exactly as in the crate `whisper-rs-sys` 0.15.0, which also builds and
  links it. Two copies of the engine in one program would clash, so Parakeet uses that one. When that crate is
  updated these headers must be copied from it again; `build.rs` stops the build otherwise.
- `bridge.cpp`: ours. A small C interface, so Rust does not depend on the layout of Parakeet's structs.

Once `whisper-rs` supports Parakeet itself, this folder can go.
