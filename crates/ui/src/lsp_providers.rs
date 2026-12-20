//! The editor's language-server hooks for one open file: completion (merged with the
//! extensions' completions), hover and go to definition. Each request first sends the
//! server the editor's current text, so answers never lag behind typing.
use crate::bridge;
use gpui_kit::component::input::CompletionProvider;
use gpui_kit::component::{Rope, RopeExt};
use gpui_kit::*;
use lsp_types::{CompletionContext, CompletionItem, CompletionResponse, Hover, LocationLink};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// What every hook needs: the server and the file.
#[derive(Clone)]
pub struct Doc {
    pub server: Arc<lsp::Server>,
    pub path: PathBuf,
}

impl Doc {
    /// Runs `f` against the server after syncing `text`; any failure gives `None`.
    fn ask<T: Send + 'static, F>(
        &self,
        text: &Rope,
        offset: usize,
        cx: &mut App,
        f: impl FnOnce(Arc<lsp::Server>, PathBuf, lsp_types::Position) -> F + Send + 'static,
    ) -> Task<Option<T>>
    where
        F: std::future::Future<Output = Result<T, lsp::Error>> + Send + 'static,
    {
        let pos = text.offset_to_position(offset);
        let text = text.to_string();
        let (server, path) = (self.server.clone(), self.path.clone());
        cx.spawn(async move |_| {
            bridge::run(async move {
                server.change(&path, &text);
                f(server, path, pos).await.ok()
            })
            .await
            .ok()
            .flatten()
        })
    }
}

/// Completion from the server plus whatever the extensions offer for this file.
pub struct LspCompletion {
    pub doc: Doc,
    pub extensions: Option<Rc<dyn CompletionProvider>>,
}

fn items_of(r: CompletionResponse) -> Vec<CompletionItem> {
    match r {
        CompletionResponse::Array(v) => v,
        CompletionResponse::List(l) => l.items,
    }
}

impl CompletionProvider for LspCompletion {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let ext = self
            .extensions
            .as_ref()
            .map(|e| e.completions(text, offset, trigger, window, cx));
        let from_server = self.doc.ask(text, offset, cx, |s, p, pos| async move {
            s.completion(&p, pos).await
        });
        cx.spawn(async move |_| {
            let mut items = from_server
                .await
                .flatten()
                .map(items_of)
                .unwrap_or_default();
            if let Some(ext) = ext {
                if let Ok(r) = ext.await {
                    items.extend(items_of(r));
                }
            }
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '>'))
    }
}

pub struct LspHover(pub Doc);

impl gpui_kit::component::input::HoverProvider for LspHover {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Option<Hover>>> {
        let t = self.0.ask(text, offset, cx, |s, p, pos| async move {
            s.hover(&p, pos).await
        });
        cx.spawn(async move |_| Ok(t.await.flatten()))
    }
}

pub struct LspDefinition(pub Doc);

impl gpui_kit::component::input::DefinitionProvider for LspDefinition {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<LocationLink>>> {
        let t = self.0.ask(text, offset, cx, |s, p, pos| async move {
            s.definition(&p, pos).await
        });
        cx.spawn(async move |_| Ok(t.await.unwrap_or_default()))
    }
}
