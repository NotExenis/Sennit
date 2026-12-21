//! Project-wide search.
use super::files::file_name;
use super::{SidebarMode, Workbench};
use crate::bridge;
use crate::matcher::{Matcher, Options};
use crate::workspace;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::*;
use gpui_kit::*;

impl Workbench {
    pub(crate) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar = SidebarMode::Search;
        self.search_files_input
            .update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// The search box changed: search once typing pauses (longer over ssh, where each search
    /// is a round trip). Every change makes any earlier search stale.
    pub(crate) fn search_as_you_type(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gen = self.next_search_gen();
        if self.search_files_input.read(cx).value().trim().is_empty() {
            self.search_hits.clear();
            self.search_query.clear();
            self.search_found = None;
            self.search_note.clear();
            self.search_running = false;
            self.sync_search_highlights(None, cx);
            cx.notify();
            return;
        }
        let delay = std::time::Duration::from_millis(if self.remote.is_some() { 450 } else { 150 });
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update_in(cx, |this, window, cx| {
                if this.current_search_gen() == gen {
                    this.run_search(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Dev aid for screenshots (debug builds): `CLAUDE_IDE_SEARCH_PREVIEW=<hit index>` pins that
    /// hit's hover card on screen, since a hover cannot be produced from a script.
    pub(crate) fn dev_search_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !cfg!(debug_assertions) {
            return None;
        }
        let i: usize = std::env::var("CLAUDE_IDE_SEARCH_PREVIEW")
            .ok()?
            .parse()
            .ok()?;
        let card = self.search_preview(i)?.view(cx);
        Some(
            div()
                .absolute()
                .top(px(240.))
                .left(px(250.))
                .child(card)
                .into_any_element(),
        )
    }

    /// What the hover card for hit `i` shows.
    fn search_preview(&self, i: usize) -> Option<super::search_preview::SearchPreview> {
        let h = self.search_hits.get(i)?;
        let rel = self
            .workspace
            .as_deref()
            .and_then(|w| h.path.strip_prefix(w).ok())
            .unwrap_or(&h.path)
            .to_string_lossy()
            .replace('\\', "/");
        Some(super::search_preview::SearchPreview {
            rel,
            line: h.line,
            start: h.context_start,
            lines: h.context.clone(),
            find: self.search_found.clone(),
        })
    }

    /// What is in the search box. Spaces around plain text are dropped; in a regular
    /// expression they count.
    fn search_text(&self, cx: &App) -> String {
        let value = self.search_files_input.read(cx).value();
        if self.search_opts.regex {
            value.to_string()
        } else {
            value.trim().to_string()
        }
    }

    /// One of the switches in the search box was clicked: search again with it.
    fn toggle_search_option(
        &mut self,
        flip: fn(&mut Options),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        flip(&mut self.search_opts);
        self.replace_plan = None;
        self.run_search(window, cx);
        cx.notify();
    }

    fn next_search_gen(&self) -> u64 {
        self.search_gen
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    fn current_search_gen(&self) -> u64 {
        self.search_gen.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Searches now (Enter, or typing paused). A newer search makes this one stale: it stops
    /// reading files and its results are dropped.
    pub(crate) fn run_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search_text(cx);
        let Some(root) = self.search_scope.clone().or_else(|| self.workspace.clone()) else {
            self.search_note = "Open a folder to search it.".into();
            cx.notify();
            return;
        };
        if query.is_empty() {
            return;
        }
        let opts = self.search_opts;
        let find = match Matcher::new(&query, opts) {
            Ok(m) => m,
            Err(e) => {
                // Also makes a search still running stale.
                self.next_search_gen();
                self.search_running = false;
                self.search_hits.clear();
                self.search_note = e;
                cx.notify();
                return;
            }
        };
        let gen = self.next_search_gen();
        let gens = self.search_gen.clone();
        let remote = self.remote.clone();
        let max_hits = self.settings.int("search_max_results") as usize;
        let (searched, found) = (query.clone(), find.clone());
        self.search_running = true;
        self.search_note = "Searching…".into();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move {
                if let Some(r) = remote {
                    let opts = remote::SearchOptions {
                        case: opts.case,
                        word: opts.word,
                        regex: opts.regex,
                    };
                    return r
                        .search(&root.to_string_lossy(), &query, opts, max_hits)
                        .await
                        .map(|(hits, cut)| {
                            let hits = hits
                                .into_iter()
                                .map(|h| workspace::SearchHit {
                                    path: h.path.into(),
                                    line: h.line,
                                    // grep gives only the line itself: preview just that.
                                    context: vec![h.text.clone()],
                                    context_start: h.line,
                                    text: h.text,
                                })
                                .collect();
                            (hits, cut)
                        })
                        .map_err(|e| e.to_string());
                }
                tokio::task::spawn_blocking(move || {
                    let stale = || gens.load(std::sync::atomic::Ordering::SeqCst) != gen;
                    workspace::search_files(&root, &find, max_hits, &stale)
                })
                .await
                .map_err(|e| e.to_string())
            })
            .await
            .and_then(|r| r);
            this.update(cx, |this, cx| {
                if this.current_search_gen() != gen {
                    return; // more typing since: a newer search owns the list
                }
                this.search_running = false;
                match res {
                    Ok((hits, truncated)) => {
                        let files = hits
                            .iter()
                            .map(|h| &h.path)
                            .collect::<std::collections::HashSet<_>>()
                            .len();
                        this.search_note = if hits.is_empty() {
                            "No matches.".into()
                        } else if truncated {
                            format!("First {max_hits} matches (narrow the search).")
                        } else {
                            format!("{} matches in {files} files", hits.len())
                        };
                        this.search_hits = hits;
                        this.search_found = Some(found);
                        // The editor can only mark plain text.
                        let mark = (!opts.regex).then_some(searched.as_str());
                        this.sync_search_highlights(mark, cx);
                        this.search_query = searched;
                    }
                    Err(e) => {
                        this.flag_if_lost(&e);
                        this.search_note = format!("Search failed: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Step one of "replace all": work out what would change and ask before touching files.
    pub(crate) fn begin_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search_text(cx);
        let replacement = self.replace_input.read(cx).value().to_string();
        let Some(root) = self.search_scope.clone().or_else(|| self.workspace.clone()) else {
            return;
        };
        let key = (query.clone(), replacement.clone());
        let find = Matcher::new(&query, self.search_opts);
        if self.remote.is_some() {
            self.search_note = "Replace works on local folders.".into();
            cx.notify();
            return;
        }
        let find = match find {
            Ok(m) => m,
            Err(e) => {
                self.search_note = e;
                cx.notify();
                return;
            }
        };
        self.search_note = "Looking for matches…".into();
        self.replace_plan = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let plans = bridge::run(async move {
                tokio::task::spawn_blocking(move || {
                    workspace::plan_replace(&root, &find, &replacement)
                })
                .await
                .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update(cx, |this, cx| {
                if plans.is_empty() {
                    this.search_note = "Nothing to replace.".into();
                } else if let Some(p) = plans
                    .iter()
                    .find(|p| this.tabs.iter().any(|t| t.dirty && t.path == p.path))
                {
                    this.search_note = format!(
                        "Save or close “{}” first: it has unsaved edits.",
                        file_name(&p.path)
                    );
                } else {
                    let n: usize = plans.iter().map(|p| p.count).sum();
                    this.search_note = format!(
                        "Replace {n} matches in {} files? You can undo it right after.",
                        plans.len()
                    );
                    this.replace_key = key;
                    this.replace_plan = Some(plans);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Step two: write the planned files, but only those still exactly as planned.
    pub(crate) fn apply_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plans) = self.replace_plan.take() else {
            return;
        };
        let now = (
            self.search_text(cx),
            self.replace_input.read(cx).value().to_string(),
        );
        if now != self.replace_key {
            self.search_note =
                "The search or replacement text changed. Press Replace all… again.".into();
            cx.notify();
            return;
        }
        if plans
            .iter()
            .any(|p| self.tabs.iter().any(|t| t.dirty && t.path == p.path))
        {
            self.search_note = "A file got unsaved edits meanwhile. Save it and try again.".into();
            cx.notify();
            return;
        }
        self.write_plans(plans, false, window, cx);
    }

    /// Puts the files of the last replace back, if they were not changed since.
    pub(crate) fn undo_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(plans) = self.replace_undo.take() {
            self.write_plans(plans, true, window, cx);
        }
    }

    fn write_plans(
        &mut self,
        plans: Vec<workspace::ReplacePlan>,
        undo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_note = if undo { "Undoing…" } else { "Replacing…" }.into();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let (done, skipped) = bridge::run(async move {
                tokio::task::spawn_blocking(move || {
                    let (mut done, mut skipped) = (Vec::new(), 0usize);
                    for p in plans {
                        // Only touch a file that is still exactly what was planned from.
                        let (expect, write) = if undo {
                            (&p.updated, &p.original)
                        } else {
                            (&p.original, &p.updated)
                        };
                        match std::fs::read_to_string(&p.path) {
                            Ok(cur) if cur == *expect => {
                                let ok = std::fs::write(&p.path, write).is_ok();
                                if ok {
                                    done.push(p);
                                } else {
                                    skipped += 1;
                                }
                            }
                            _ => skipped += 1,
                        }
                    }
                    (done, skipped)
                })
                .await
                .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update_in(cx, |this, window, cx| {
                let n: usize = done.iter().map(|p| p.count).sum();
                let verb = if undo { "Restored" } else { "Replaced" };
                this.search_note = format!("{verb} {n} matches in {} files.", done.len());
                if skipped > 0 {
                    this.search_note.push_str(&format!(
                        " Skipped {skipped} that changed or could not be written."
                    ));
                }
                for p in &done {
                    this.refresh_after_disk_change(&p.path, window, cx);
                }
                this.replace_undo = (!undo && !done.is_empty()).then_some(done);
                this.search_hits.clear();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn replace_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div().flex().flex_wrap().gap_1p5();
        if self.replace_plan.is_some() {
            row = row
                .child(
                    Button::new("replace-go")
                        .primary()
                        .xsmall()
                        .label("Replace")
                        .on_click(cx.listener(|this, _, w, cx| this.apply_replace(w, cx))),
                )
                .child(
                    Button::new("replace-cancel")
                        .xsmall()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _w, cx| {
                            this.replace_plan = None;
                            this.search_note.clear();
                            cx.notify();
                        })),
                );
        } else {
            row = row.child(
                Button::new("replace-all")
                    .xsmall()
                    .label("Replace all…")
                    .tooltip("Shows what would change and asks before writing")
                    .on_click(cx.listener(|this, _, w, cx| this.begin_replace(w, cx))),
            );
        }
        if self.replace_undo.is_some() && self.replace_plan.is_none() {
            row = row.child(
                Button::new("replace-undo")
                    .xsmall()
                    .label("Undo last replace")
                    .on_click(cx.listener(|this, _, w, cx| this.undo_replace(w, cx))),
            );
        }
        row
    }

    /// Match case, whole words, regular expression: the switches inside the search box.
    fn search_switches(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let o = self.search_opts;
        let switch = |id: &'static str, icon: IconName, tip: &'static str, on: bool| {
            crate::widgets::icon_button(id, icon, tip)
                .xsmall()
                .selected(on)
        };
        div()
            .flex()
            .gap_0p5()
            .child(
                switch("search-case", IconName::CaseSensitive, "Match case", o.case).on_click(
                    cx.listener(|this, _, w, cx| {
                        this.toggle_search_option(|o| o.case = !o.case, w, cx)
                    }),
                ),
            )
            .child(
                switch(
                    "search-word",
                    IconName::WholeWord,
                    "Whole words only",
                    o.word,
                )
                .on_click(cx.listener(|this, _, w, cx| {
                    this.toggle_search_option(|o| o.word = !o.word, w, cx)
                })),
            )
            .child(
                switch(
                    "search-regex",
                    IconName::Regex,
                    "Regular expression ($1 in the replacement is the first group)",
                    o.regex,
                )
                .on_click(cx.listener(|this, _, w, cx| {
                    this.toggle_search_option(|o| o.regex = !o.regex, w, cx)
                })),
            )
    }

    pub(crate) fn sidebar_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut results = div()
            .id("search-results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let mut last: Option<&std::path::Path> = None;
        for (i, h) in self.search_hits.iter().enumerate() {
            if last != Some(h.path.as_path()) {
                last = Some(h.path.as_path());
                let rel = self
                    .workspace
                    .as_deref()
                    .and_then(|w| h.path.strip_prefix(w).ok())
                    .unwrap_or(&h.path)
                    .display()
                    .to_string();
                results = results.child(
                    // `truncate` clips overflow, which lets a flex item shrink to nothing
                    // once the list is longer than the panel: keep its height.
                    div()
                        .flex_none()
                        .pt_2()
                        .pb_0p5()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(rel),
                );
            }
            let (path, line) = (h.path.clone(), h.line);
            let bg_path = h.path.clone();
            let ranges = self
                .search_found
                .as_ref()
                .map(|m| m.ranges(&h.text))
                .unwrap_or_default();
            // The editor marks plain text only: for a regular expression, what it matched here.
            let marked = match ranges.first() {
                Some(r) if self.search_opts.regex => h.text[r.clone()].to_string(),
                _ => self.search_query.clone(),
            };
            let (q1, q2) = (marked.clone(), marked);
            let (shown, ranges) = hit_excerpt(&h.text, ranges);
            let mark = HighlightStyle {
                color: Some(theme.foreground),
                background_color: Some(theme.primary.opacity(0.35)),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            };
            let text =
                StyledText::new(shown).with_highlights(ranges.into_iter().map(|r| (r, mark)));
            // The hover card reads the hit when it opens, so nothing is copied per render.
            let me = cx.entity().downgrade();
            let preview = move |_: &mut Window, cx: &mut App| {
                let card = me
                    .upgrade()
                    .and_then(|wb| wb.read(cx).search_preview(i))
                    .unwrap_or_else(|| super::search_preview::SearchPreview {
                        rel: String::new(),
                        line: 0,
                        start: 0,
                        lines: Vec::new(),
                        find: None,
                    });
                card.view(cx)
            };
            results = results.child(
                div()
                    .id(("hit", i))
                    .tooltip(preview)
                    .tooltip_show_delay(std::time::Duration::from_millis(300))
                    .flex()
                    .gap_2()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pending_highlight = Some((path.clone(), q1.clone()));
                        this.open_file_at(path.clone(), Some(line), window, cx)
                    }))
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.pending_highlight = Some((bg_path.clone(), q2.clone()));
                            this.open_file_background(bg_path.clone(), Some(line), window, cx)
                        }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(34.))
                            .text_color(theme.muted_foreground)
                            .child(format!("{}", h.line + 1)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(text)),
            );
        }
        let _ = file_name;
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .child(
                crate::widgets::section_label("Search", &theme)
                    .h(px(34.))
                    .pt_3(),
            )
            .children(self.search_scope.as_ref().map(|d| {
                let shown = self
                    .workspace
                    .as_deref()
                    .and_then(|w| d.strip_prefix(w).ok())
                    .unwrap_or(d)
                    .display()
                    .to_string();
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("Only in {shown}")),
                    )
                    .child(
                        crate::widgets::icon_button(
                            "scope-clear",
                            IconName::X,
                            "Search the whole folder",
                        )
                        .on_click(cx.listener(|this, _, _w, cx| {
                            this.search_scope = None;
                            cx.notify();
                        })),
                    )
            }))
            .child(
                div().flex().gap_2().child(
                    div().flex_1().child(
                        Input::new(&self.search_files_input)
                            .prefix(crate::widgets::glyph(IconName::Search, &theme))
                            .suffix(self.search_switches(cx)),
                    ),
                ),
            )
            .child(Input::new(&self.replace_input))
            .child(self.replace_buttons(cx))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.search_note.clone()),
            )
            .child(
                super::with_scrollbar("search-results-bar", results, window, cx)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col(),
            )
    }
}

/// How many characters to keep before the first match when a line is cut short.
const LEAD: usize = 10;

/// The text shown for a hit and where the matches are in it. When the first match starts far
/// into the line, the start is cut (marked with "…") so the match is visible in a narrow panel.
fn hit_excerpt(
    text: &str,
    ranges: Vec<std::ops::Range<usize>>,
) -> (String, Vec<std::ops::Range<usize>>) {
    let Some(first) = ranges.first() else {
        return (text.to_string(), ranges);
    };
    let before = text[..first.start].chars().count();
    if before <= LEAD + 6 {
        return (text.to_string(), ranges);
    }
    let cut = text
        .char_indices()
        .nth(before - LEAD)
        .map_or(first.start, |(i, _)| i);
    let shown = format!("…{}", &text[cut..]);
    let shift = '…'.len_utf8();
    let ranges = ranges
        .into_iter()
        .map(|r| r.start - cut + shift..r.end - cut + shift)
        .collect();
    (shown, ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit_excerpt(text: &str, query: &str) -> (String, Vec<std::ops::Range<usize>>) {
        super::hit_excerpt(text, workspace::match_ranges(text, query))
    }

    #[core::prelude::v1::test]
    fn short_lines_are_shown_whole() {
        let (s, r) = hit_excerpt("let foo = Foo::new();", "foo");
        assert_eq!(s, "let foo = Foo::new();");
        assert_eq!(r, [4..7, 10..13]);
    }

    #[core::prelude::v1::test]
    fn long_lines_are_cut_before_the_match() {
        let line = format!("{}needle and NEEDLE", "x".repeat(100));
        let (s, r) = hit_excerpt(&line, "needle");
        assert!(s.starts_with('…'));
        assert_eq!(s.chars().count(), 1 + LEAD + "needle and NEEDLE".len());
        assert_eq!(r.len(), 2);
        for range in r {
            assert!(s[range].eq_ignore_ascii_case("needle"));
        }
    }

    #[core::prelude::v1::test]
    fn no_match_keeps_the_text() {
        assert_eq!(hit_excerpt("abc", "zz"), ("abc".to_string(), vec![]));
    }
}
