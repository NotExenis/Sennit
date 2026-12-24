//! Builds Parakeet (see `parakeet/README.md`). The engine under it comes from `whisper-rs-sys`.
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=parakeet");
    // The headers in `parakeet/ggml` must be those of the engine that is linked.
    let engine = std::env::var("DEP_WHISPER_WHISPER_CPP_VERSION").unwrap_or_default();
    assert_eq!(
        engine, "1.8.3",
        "whisper-rs-sys changed: update parakeet/ggml (see parakeet/README.md)"
    );
    let dir = Path::new("parakeet");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .flag_if_supported("/utf-8")
        .flag_if_supported("/EHsc")
        // Too slow to use otherwise, also while developing.
        .opt_level(3)
        .define("PARAKEET_VERSION", "\"c331e9c\"")
        .include(dir)
        .include(dir.join("ggml"))
        .file(dir.join("parakeet.cpp"))
        .file(dir.join("bridge.cpp"))
        .warnings(false)
        .compile("sennit-parakeet");
}
