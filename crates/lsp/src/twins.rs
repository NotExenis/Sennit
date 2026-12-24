//! One file under two names. When a project is opened through a symbolic link, clangd names an
//! open file as we do, and the same file by its real path from its index, so answers list it
//! twice. The name through the link is kept: it is the one the user opened.
use crate::uri::uri_to_path;
use lsp_types::{
    DocumentChangeOperation, DocumentChanges, Location, TextDocumentEdit, Uri, WorkspaceEdit,
};
use std::path::PathBuf;

/// A file as the server named it.
struct Name {
    real: Option<PathBuf>,
    through_link: bool,
}

impl Name {
    fn of(uri: &Uri) -> Self {
        let path = uri_to_path(&uri.to_string());
        let real = path.as_ref().and_then(|p| p.canonicalize().ok());
        Self {
            through_link: real.is_some() && real != path,
            real,
        }
    }

    /// Whether both are the same existing file.
    fn same(&self, other: &Self) -> bool {
        self.real.is_some() && self.real == other.real
    }
}

/// Every file named in `uris` once, each with the name to use for it.
fn names<'a>(uris: impl Iterator<Item = &'a Uri>) -> Vec<(Uri, Uri)> {
    let mut all: Vec<(Uri, Name)> = Vec::new();
    for uri in uris {
        if !all.iter().any(|(u, _)| u == uri) {
            all.push((uri.clone(), Name::of(uri)));
        }
    }
    all.iter()
        .map(|(uri, name)| {
            let best = all
                .iter()
                .find(|(_, n)| n.through_link && n.same(name))
                .or_else(|| all.iter().find(|(_, n)| n.same(name)));
            (uri.clone(), best.map_or(uri, |(u, _)| u).clone())
        })
        .collect()
}

fn rename_to(names: &[(Uri, Uri)], uri: &mut Uri) {
    if let Some((_, best)) = names.iter().find(|(u, _)| u == uri) {
        *uri = best.clone();
    }
}

fn add_new<T: PartialEq>(to: &mut Vec<T>, from: Vec<T>) {
    for x in from {
        if !to.contains(&x) {
            to.push(x);
        }
    }
}

/// Places without the ones listed under a second name.
pub(crate) fn places(places: Vec<Location>) -> Vec<Location> {
    let names = names(places.iter().map(|p| &p.uri));
    if names.iter().all(|(a, b)| a == b) {
        return places;
    }
    let mut out = Vec::with_capacity(places.len());
    for mut place in places {
        rename_to(&names, &mut place.uri);
        add_new(&mut out, vec![place]);
    }
    out
}

/// An edit that changes each file once.
pub(crate) fn edit(mut edit: WorkspaceEdit) -> WorkspaceEdit {
    if let Some(changes) = edit.changes.take() {
        let names = names(changes.keys());
        let mut out: Vec<(Uri, Vec<_>)> = Vec::new();
        for (mut uri, edits) in changes {
            rename_to(&names, &mut uri);
            match out.iter_mut().find(|(u, _)| *u == uri) {
                Some((_, there)) => add_new(there, edits),
                None => out.push((uri, edits)),
            }
        }
        edit.changes = Some(out.into_iter().collect());
    }
    edit.document_changes = match edit.document_changes.take() {
        Some(DocumentChanges::Edits(docs)) => Some(DocumentChanges::Edits(documents(docs))),
        // With files created or moved in between, the order matters: only plain edits are merged.
        Some(DocumentChanges::Operations(ops))
            if ops
                .iter()
                .all(|o| matches!(o, DocumentChangeOperation::Edit(_))) =>
        {
            let docs = ops.into_iter().filter_map(|o| match o {
                DocumentChangeOperation::Edit(e) => Some(e),
                DocumentChangeOperation::Op(_) => None,
            });
            Some(DocumentChanges::Edits(documents(docs.collect())))
        }
        other => other,
    };
    edit
}

fn documents(docs: Vec<TextDocumentEdit>) -> Vec<TextDocumentEdit> {
    let names = names(docs.iter().map(|d| &d.text_document.uri));
    let mut out: Vec<TextDocumentEdit> = Vec::with_capacity(docs.len());
    for mut doc in docs {
        rename_to(&names, &mut doc.text_document.uri);
        let uri = &doc.text_document.uri;
        match out.iter_mut().find(|d| d.text_document.uri == *uri) {
            Some(there) => add_new(&mut there.edits, doc.edits),
            None => out.push(doc),
        }
    }
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::uri::path_to_uri;
    use lsp_types::{Position, Range, TextEdit};

    #[test]
    fn a_file_with_two_names_counts_once_under_the_opened_one() {
        let dir = std::env::temp_dir().join(format!("lsp-twins-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("real")).unwrap();
        let dir = dir.canonicalize().unwrap();
        std::fs::write(dir.join("real/a.c"), "").unwrap();
        std::fs::write(dir.join("real/b.c"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        let uri = |p: &str| path_to_uri(&dir.join(p)).unwrap();
        let range = |line| Range::new(Position::new(line, 0), Position::new(line, 3));
        let at = |p: &str, line| Location::new(uri(p), range(line));

        let found = places(vec![
            at("real/a.c", 0),
            at("link/a.c", 0),
            at("link/a.c", 1),
            at("real/b.c", 0),
            at("gone.c", 0),
        ]);
        let expected = [
            at("link/a.c", 0),
            at("link/a.c", 1),
            at("real/b.c", 0),
            at("gone.c", 0),
        ];
        assert_eq!(found, expected);

        let change = |line| TextEdit::new(range(line), "sum".into());
        let e = edit(WorkspaceEdit::new(
            [
                (uri("real/a.c"), vec![change(0), change(1)]),
                (uri("link/a.c"), vec![change(0)]),
            ]
            .into_iter()
            .collect(),
        ));
        let changes: Vec<_> = e.changes.unwrap().into_iter().collect();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].0, uri("link/a.c"));
        assert_eq!(changes[0].1.len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }
}
