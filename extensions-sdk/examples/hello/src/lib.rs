//! A small extension that shows what the SDK can do: completions, and commands that
//! show a message, insert text and write a file.
use sennit_ext_sdk::{self as ide, CompletionItem, CompletionRequest};

ide::export_extension!(completions = complete, command = run);

/// Suggestions while typing in Rust files.
fn complete(req: &CompletionRequest) -> Vec<CompletionItem> {
    if req.language != "rust" {
        return Vec::new();
    }
    let all = [
        ("hello_world", "fn hello_world() {\n    println!(\"Hello, world!\");\n}", "a greeting function"),
        ("hello_vec", "let items: Vec<String> = Vec::new();", "an empty list of strings"),
    ];
    all.iter()
        .filter(|(label, _, _)| label.starts_with(req.prefix.as_str()))
        .map(|(label, text, detail)| {
            CompletionItem::new(*label).insert(*text).detail(*detail).kind("snippet")
        })
        .collect()
}

/// Commands from the palette and the explorer menu (see `extension.toml`).
fn run(command: &str, arg: &str) -> Result<(), String> {
    match command {
        "example.hello.say" => {
            ide::notify("Hello from the example extension!");
            Ok(())
        }
        "example.hello.stamp" => {
            ide::insert_text("// reviewed with example.hello\n").map_err(|e| format!("insert failed ({e})"))
        }
        "example.hello.note" => {
            // `arg` is the clicked folder, relative to the open folder ("" for the folder itself).
            let path = if arg.is_empty() { "HELLO.txt".to_string() } else { format!("{arg}/HELLO.txt") };
            ide::write_file(&path, b"Written by the example extension.\n").map_err(|e| format!("write failed ({e})"))?;
            ide::notify(&format!("Wrote {path}"));
            Ok(())
        }
        other => Err(format!("unknown command {other}")),
    }
}
