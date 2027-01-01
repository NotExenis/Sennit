//! Quick fixes and parameter hints against real servers. Each test is skipped when its
//! server is not installed; put other servers on `PATH` to try them.
#![cfg(unix)]
use lsp::lsp_types::{CodeAction, Diagnostic, DocumentChanges, Position, WorkspaceEdit};
use lsp::{servers, Server, ServerEvent};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

type Started = (Arc<Server>, UnboundedReceiver<ServerEvent>, Vec<Diagnostic>);

/// Starts the server for `lang`, opens `text` and waits until it reported a problem.
async fn open(lang: &str, dir: &Path, file: &Path, text: &str) -> Option<Started> {
    let Some(spec) = servers::find(lang) else {
        eprintln!("no server for {lang}; skipped");
        return None;
    };
    std::fs::write(file, text).unwrap();
    let (server, mut events) = match Server::start(&spec, dir).await {
        Ok(s) => s,
        // typescript-language-server without a TypeScript to use.
        Err(e) if e.to_string().contains("valid TypeScript") => {
            eprintln!("{e}; skipped");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    server.open(file, lang, text);
    let found = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match events.recv().await.expect("server alive") {
                ServerEvent::Diagnostics { path, diagnostics }
                    if path == file && !diagnostics.is_empty() =>
                {
                    return diagnostics
                }
                _ => {}
            }
        }
    })
    .await
    .expect("problems in time");
    Some((server, events, found))
}

fn edits(e: &WorkspaceEdit) -> Vec<String> {
    let plain = e.changes.iter().flat_map(|c| c.values().flatten());
    let mut out: Vec<String> = plain.map(|t| t.new_text.clone()).collect();
    if let Some(DocumentChanges::Edits(d)) = &e.document_changes {
        for t in d.iter().flat_map(|d| &d.edits) {
            out.push(match t {
                lsp::lsp_types::OneOf::Left(t) => t.new_text.clone(),
                lsp::lsp_types::OneOf::Right(a) => a.text_edit.new_text.clone(),
            });
        }
    }
    out
}

/// Does what the editor does with a picked action; returns the texts it puts in.
async fn perform(
    server: &Server,
    events: &mut UnboundedReceiver<ServerEvent>,
    action: CodeAction,
) -> Vec<String> {
    let action = server.resolve_action(action).await.unwrap();
    let mut out = action.edit.as_ref().map(edits).unwrap_or_default();
    if let Some(command) = &action.command {
        let run = server.run_command(command);
        tokio::pin!(run);
        loop {
            tokio::select! {
                r = &mut run => { r.unwrap(); break; }
                ev = events.recv() => if let Some(ServerEvent::ApplyEdit { id, edit }) = ev {
                    out.extend(edits(&edit));
                    server.answer_edit(id, true);
                }
            }
        }
    }
    out
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("lsp-fix-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

#[tokio::test]
async fn clangd_fixes_and_shows_parameters() {
    let dir = scratch("c");
    let file = dir.join("main.c");
    let text = "int add(int first, int second) { return first + second; }\n\
                int main(void) { int n = add(1, 2); return n }\n";
    if let Some((server, mut events, found)) = open("c", &dir, &file, text).await {
        let list = server
            .code_actions(&file, found[0].range, &found)
            .await
            .unwrap();
        let fix = list.into_iter().next().expect("a fix for the missing ;");
        assert_eq!(perform(&server, &mut events, fix).await, [";"]);

        // A refactoring, which clangd does through a command.
        server.change(&file, &text.replace("return n }", "return n; }"));
        let at = Position::new(0, 40);
        let range = lsp::lsp_types::Range::new(at, Position::new(0, 54));
        let list = server.code_actions(&file, range, &[]).await.unwrap();
        // Older versions offer it in C++ only.
        match list.into_iter().find(|a| a.title.starts_with("Extract")) {
            Some(a) => assert!(!perform(&server, &mut events, a).await.is_empty()),
            None => eprintln!("no refactoring offered; skipped"),
        }

        assert!(server.signature_triggers().contains(&'('));
        let help = server.signature_help(&file, Position::new(1, 32)).await;
        let help = help.unwrap().expect("inside the call");
        assert!(help.signatures[0].label.contains("add(int first"));
        assert_eq!(help.active_parameter, Some(1));
        server.shutdown().await;
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn typescript_fixes_and_shows_parameters() {
    let dir = scratch("ts");
    std::fs::write(
        dir.join("lib.ts"),
        "export function greet(name: string, loud: boolean) { return name + loud; }\n",
    )
    .unwrap();
    std::fs::write(dir.join("tsconfig.json"), "{}").unwrap();
    // A `node_modules` folder with `typescript` in it, where that is not installed globally.
    if let Some(modules) = std::env::var_os("SENNIT_TEST_NODE_MODULES") {
        std::os::unix::fs::symlink(modules, dir.join("node_modules")).unwrap();
    }
    let file = dir.join("main.ts");
    if let Some((server, mut events, found)) =
        open("typescript", &dir, &file, "greet(\"a\", true);\n").await
    {
        let list = server
            .code_actions(&file, found[0].range, &found)
            .await
            .unwrap();
        let names: Vec<_> = list.iter().map(|a| a.title.clone()).collect();
        let import = list
            .into_iter()
            .find(|a| a.title.contains("import"))
            .unwrap_or_else(|| panic!("{names:?}"));
        let put = perform(&server, &mut events, import).await.concat();
        assert!(put.contains("import { greet } from"), "{put}");

        server.change(
            &file,
            "import { greet } from \"./lib\";\ngreet(\"a\", true);\n",
        );
        let help = server.signature_help(&file, Position::new(1, 11)).await;
        let help = help.unwrap().expect("inside the call");
        assert!(help.signatures[0].label.contains("loud: boolean"));
        server.shutdown().await;
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn php_reports_problems_and_shows_parameters() {
    let dir = scratch("php");
    let file = dir.join("main.php");
    let text = "<?php\nfunction greet(string $name, bool $loud): string { return $name; }\n\
                greet('a', true);\nmissing_function();\n";
    if let Some((server, _events, found)) = open("php", &dir, &file, text).await {
        assert!(found.iter().any(|d| d.message.contains("missing_function")));
        let help = server.signature_help(&file, Position::new(2, 11)).await;
        let help = help.unwrap().expect("inside the call");
        assert!(help.signatures[0].label.contains("$name"));
        assert_eq!(help.active_parameter, Some(1));
        server.shutdown().await;
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn antt_reports_problems_and_shows_types() {
    let dir = scratch("antt");
    std::fs::write(dir.join("antt-project.json"), "{\"name\": \"demo\"}").unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let file = dir.join("src").join("Lib.antt");
    let text = "data Two : Type 0 where\n  one : Two\n  two : Two\n\n\
                swap : Two → Two\nswap one = two\nswap two = missing\n";
    if let Some((server, _events, found)) = open("antt", &dir, &file, text).await {
        assert!(found.iter().any(|d| d.range.start.line == 6), "{found:?}");
        let hover = server.hover(&file, Position::new(5, 1)).await.unwrap();
        assert!(format!("{hover:?}").contains("Two → Two"), "{hover:?}");
        server.shutdown().await;
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn blood_reports_problems_and_finds_definitions() {
    let dir = scratch("blood");
    let package =
        "Package {\n    name: \"demo\"\n    version: \"0.1.0\"\n    entry: \"demo.main\"\n}\n";
    std::fs::write(dir.join("package.blood"), package).unwrap();
    let file = dir.join("main.blood");
    let text = "namespace demo\n\npub fn greet() -> str {\n    \"hello\"\n}\n\n\
                pub fn twice() -> str {\n    greet()\n}\n\npub fn wrong() -> str {\n    missing()\n}\n";
    if let Some((server, _events, found)) = open("blood", &dir, &file, text).await {
        assert!(found.iter().any(|d| d.range.start.line == 11), "{found:?}");
        // It says nothing about a file with errors, so correct that first.
        server.change(&file, &text.replace("missing()", "greet()"));
        let hover = server.hover(&file, Position::new(7, 6)).await.unwrap();
        assert!(format!("{hover:?}").contains("greet"), "{hover:?}");
        let to = server.definition(&file, Position::new(7, 6)).await.unwrap();
        assert_eq!(to[0].target_selection_range.start.line, 2, "{to:?}");
        assert!(!server.outline(&file).await.unwrap().is_empty());
        server.shutdown().await;
    }
    std::fs::remove_dir_all(&dir).ok();
}
