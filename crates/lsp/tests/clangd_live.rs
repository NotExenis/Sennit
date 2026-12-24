//! End-to-end check against a real server (clangd). Skipped when clangd is not installed.
#![cfg_attr(not(unix), allow(unused_imports))]
use lsp::lsp_types::Position;
use lsp::uri::uri_to_path;
use lsp::{servers, Server, ServerEvent};
use std::time::Duration;

// Not on Windows: temp paths can come back from clangd as long names or another drive-letter
// case, which says nothing about this code.
#[cfg(unix)]
#[tokio::test]
async fn clangd_diagnoses_hovers_finds_and_renames() {
    let dir = std::env::temp_dir().join(format!("lsp-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    check_clangd(&dir.canonicalize().unwrap()).await;
    std::fs::remove_dir_all(&dir).ok();
}

/// The server then knows the files by two names.
#[cfg(unix)]
#[tokio::test]
async fn clangd_works_in_a_folder_opened_through_a_link() {
    let dir = std::env::temp_dir().join(format!("lsp-live-link-{}", std::process::id()));
    let (real, link) = (dir.join("real"), dir.join("link"));
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    check_clangd(&link).await;
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(unix)]
async fn check_clangd(dir: &std::path::Path) {
    let Some(spec) = servers::find("c") else {
        eprintln!("clangd not installed; skipped");
        return;
    };
    let file = dir.join("main.c");
    // The mistake is in a statement of its own: older clangd versions (Apple's) drop the whole
    // statement around an unknown name in C, and then know nothing about the call either.
    let text = "int add(int a, int b) { return a + b; }\n\
                int main(void) { int n = add(1, 2); return n + nope; }\n";
    std::fs::write(&file, text).unwrap();

    let (server, mut events) = Server::start(&spec, dir).await.expect("start");
    server.open(&file, "c", text);

    // Diagnostics for the undeclared identifier.
    let diags = tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(ev) = events.recv().await {
            if let ServerEvent::Diagnostics { path, diagnostics } = ev {
                if path == file && !diagnostics.is_empty() {
                    return diagnostics;
                }
            }
        }
        Vec::new()
    })
    .await
    .expect("diagnostics in time");
    assert!(
        diags.iter().any(|d| d.message.contains("nope")),
        "{diags:?}"
    );

    // `add` in main: line 1, the call starts at column 25.
    let call = Position::new(1, 26);
    let hover = server.hover(&file, call).await.unwrap();
    assert!(hover.is_some());
    let defs = server.definition(&file, call).await.unwrap();
    assert_eq!(defs[0].target_selection_range.start.line, 0);
    let refs = server.references(&file, call).await.unwrap();
    assert_eq!(refs.len(), 2, "{refs:?}");
    for r in &refs {
        assert_eq!(uri_to_path(&r.uri.to_string()).as_ref(), Some(&file));
    }
    let edit = server
        .rename(&file, call, "sum")
        .await
        .unwrap()
        .expect("an edit");
    let n: usize = edit
        .changes
        .as_ref()
        .map_or(0, |c| c.values().map(Vec::len).sum())
        + edit.document_changes.as_ref().map_or(0, |d| match d {
            lsp::lsp_types::DocumentChanges::Edits(e) => e.iter().map(|e| e.edits.len()).sum(),
            lsp::lsp_types::DocumentChanges::Operations(_) => 0,
        });
    assert_eq!(n, 2);

    // A change is picked up.
    server.change(&file, "int main(void) { return 0; }\n");
    server.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_server_that_dies_at_start_says_why() {
    let spec = lsp::ServerSpec {
        name: "broken",
        program: "sh".into(),
        args: vec!["-c", "echo 'error: missing component' >&2; exit 1"],
    };
    let err = match Server::start(&spec, &std::env::temp_dir()).await {
        Err(e) => e.to_string(),
        Ok(_) => panic!("must fail"),
    };
    assert_eq!(err, "the language server stopped: error: missing component");
}
