//! Extensions in the app: installing (with a review of what the checks found), loading what
//! enabled extensions contribute (themes, snippets, completions, hover, definitions, commands), and the page.
use super::market::{matches, Show};
use super::panes::from_ext::{self, Found};
use super::suggestions::Suggest;
use super::{Screen, Workbench};
use crate::bridge;
use crate::ext_completions::ExtCompletions;
use crate::ext_info::ExtSource;
use crate::shape::Corners as _;
use crate::widgets;
use extensions::{CallContext, Installed, Integrity, Permission, Report, Risk, Runtime, Snippet};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// An install waiting for the user's decision.
pub(crate) struct ExtReview {
    pub report: Report,
    /// Where it came from (a git URL), for updates.
    pub source: Option<String>,
    /// The version it would replace, if the id is already installed.
    pub replaces: Option<String>,
    /// Permissions the installed version did not have.
    pub new_permissions: Vec<Permission>,
    /// A temporary clone to delete when the review ends.
    pub cleanup: Option<PathBuf>,
}

pub(crate) struct ExtTheme {
    pub ext_id: String,
    pub ext_name: String,
    pub name: String,
    pub json: String,
}

pub(crate) struct ExtCommand {
    pub ext_id: String,
    pub ext_name: String,
    pub cmd: extensions::CommandContribution,
}

/// An extension's module and the languages it answers for.
#[derive(Default)]
pub(crate) struct ExtModule {
    pub ext_id: String,
    pub completions: Vec<String>,
    pub hover: Vec<String>,
    pub definitions: Vec<String>,
    /// It may read the document.
    pub reads_doc: bool,
}

/// What loading the enabled extensions produced.
pub(crate) struct ExtState {
    pub runtime: Arc<Runtime>,
    pub snippets: HashMap<String, Vec<Snippet>>,
    pub themes: Vec<ExtTheme>,
    pub commands: Vec<ExtCommand>,
    pub modules: Vec<ExtModule>,
    pub panes: Found,
    pub problems: Vec<String>,
}

impl Default for ExtState {
    fn default() -> Self {
        Self {
            runtime: Arc::new(Runtime::new()),
            snippets: HashMap::new(),
            themes: Vec::new(),
            commands: Vec::new(),
            modules: Vec::new(),
            panes: Found::default(),
            problems: Vec::new(),
        }
    }
}

/// Reads everything the enabled, untampered extensions contribute.
pub(crate) fn load_state(list: &[Installed]) -> ExtState {
    let mut st = ExtState::default();
    let mut rt = Runtime::new();
    for inst in list {
        let id = inst.manifest.id.clone();
        if let Integrity::Modified(why) = &inst.integrity {
            st.problems
                .push(format!("{}: not loaded ({why})", inst.manifest.name));
            continue;
        }
        if !inst.enabled || !extensions::missing(list, inst).is_empty() {
            continue;
        }
        st.panes.add(inst, &mut st.problems);
        let mut module_ok = false;
        match inst.module_bytes() {
            Ok(Some(bytes)) => match rt.load(&id, &bytes, &inst.granted) {
                Ok(()) => module_ok = true,
                Err(e) => st
                    .problems
                    .push(format!("{}: module not loaded ({e})", inst.manifest.name)),
            },
            Ok(None) => {}
            Err(e) => st.problems.push(format!("{}: {e}", inst.manifest.name)),
        }
        for s in &inst.manifest.contributes.snippets {
            match inst
                .read_text(&s.file)
                .and_then(|t| extensions::parse_snippets(&t))
            {
                Ok(v) => st.snippets.entry(s.language.clone()).or_default().extend(v),
                Err(e) => st.problems.push(format!("{}: {e}", inst.manifest.name)),
            }
        }
        for t in &inst.manifest.contributes.themes {
            match inst.read_text(&t.file) {
                Ok(json) => {
                    for name in extensions::validate_theme(&json).unwrap_or_default() {
                        st.themes.push(ExtTheme {
                            ext_id: id.clone(),
                            ext_name: inst.manifest.name.clone(),
                            name,
                            json: json.clone(),
                        });
                    }
                }
                Err(e) => st.problems.push(format!("{}: {e}", inst.manifest.name)),
            }
        }
        if module_ok {
            for c in &inst.manifest.contributes.commands {
                st.commands.push(ExtCommand {
                    ext_id: id.clone(),
                    ext_name: inst.manifest.name.clone(),
                    cmd: c.clone(),
                });
            }
            let c = &inst.manifest.contributes;
            let languages = |part: &Option<extensions::LanguagesContribution>| {
                part.as_ref()
                    .map(|p| p.languages.clone())
                    .unwrap_or_default()
            };
            st.modules.push(ExtModule {
                ext_id: id.clone(),
                completions: languages(&c.completions),
                hover: languages(&c.hover),
                definitions: languages(&c.definitions),
                reads_doc: inst.granted.contains(&Permission::EditorRead),
            });
        }
    }
    st.runtime = Arc::new(rt);
    st
}

/// Whether a command's `when` rule matches a path in the explorer.
pub(crate) fn when_matches(when: Option<&str>, path: &Path, is_dir: bool) -> bool {
    match when.unwrap_or("any") {
        "any" => true,
        "file" => !is_dir,
        "dir" => is_dir,
        w => w.strip_prefix("ext:").is_some_and(|e| {
            !is_dir
                && path
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case(e))
        }),
    }
}

/// What Claude will be told, for the user to read.
fn told_text(text: &str, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child("Claude will be told:"),
        )
        .child(
            div()
                .id("ext-told")
                .max_h(px(160.))
                .overflow_y_scroll()
                .p_2()
                .corners_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .text_xs()
                .text_color(theme.foreground)
                .children(text.lines().map(|line| {
                    let line = if line.is_empty() { " " } else { line };
                    div().min_w_0().child(line.to_owned())
                })),
        )
}

fn risk_color(r: Risk, theme: &Theme) -> Hsla {
    match r {
        Risk::Low => theme.success,
        Risk::Medium => theme.warning,
        Risk::High => theme.danger,
    }
}

fn risk_label(r: Risk) -> &'static str {
    match r {
        Risk::Low => "low",
        Risk::Medium => "medium",
        Risk::High => "high",
    }
}

fn human_size(b: u64) -> String {
    if b >= 1024 * 1024 {
        format!("{:.1} MB", b as f64 / 1048576.0)
    } else {
        format!("{} KB", b.div_ceil(1024))
    }
}

impl Workbench {
    /// Re-reads installed extensions and applies what they contribute.
    pub(crate) fn reload_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let list = extensions::list(&self.ext_root);
        let st = load_state(&list);
        self.extensions = list;
        self.ext = st;
        let editors: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|t| t.editors().map(|e| (e.clone(), t.path.clone())))
            .collect();
        for (editor, path) in editors {
            self.install_completions(&editor, &path, cx);
        }
        self.refresh_look(cx);
        self.load_ext_settings(window, cx);
        self.sync_ext_keys(cx);
        self.follow_extensions(cx);
        cx.notify();
    }

    /// Gives an editor what extensions and the language server offer for its language:
    /// completion, hover and definitions (or removes them).
    pub(crate) fn install_completions(
        &self,
        editor: &Entity<gpui_kit::component::input::EditorState>,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        let language = crate::workspace::language_name(path).to_string();
        let mut snippets = self
            .ext
            .snippets
            .get(&language)
            .cloned()
            .unwrap_or_default();
        snippets.extend(self.ext.snippets.get("*").cloned().unwrap_or_default());
        let basics = crate::basics::of(&language);
        let source = |languages: fn(&ExtModule) -> &Vec<String>| {
            let mods = self.ext.modules.iter();
            let mods: Vec<&ExtModule> = mods
                .filter(|m| languages(m).iter().any(|l| *l == language || l == "*"))
                .collect();
            ExtSource {
                language: language.clone(),
                path: path.to_string_lossy().into_owned(),
                runtime: self.ext.runtime.clone(),
                modules: mods.iter().map(|m| m.ext_id.clone()).collect(),
                needs_doc: mods.iter().any(|m| m.reads_doc),
                workspace: self.workspace.clone().filter(|_| self.remote.is_none()),
            }
        };
        let some = |s: ExtSource| (!s.modules.is_empty()).then_some(s);
        let (hover, definitions) = (source(|m| &m.hover), source(|m| &m.definitions));
        self.install_code_info(editor, path, some(hover), some(definitions), cx);
        let completions = source(|m| &m.completions);
        let provider: Option<Rc<dyn gpui_kit::component::input::CompletionProvider>> =
            if snippets.is_empty() && basics.is_empty() && completions.modules.is_empty() {
                None
            } else {
                Some(Rc::new(ExtCompletions {
                    source: completions,
                    snippets,
                    basics,
                    editor: editor.entity_id(),
                    offers: self.snippets.offers.clone(),
                }))
            };
        let provider = self.completion_hook(path, provider).map(|from| {
            Rc::new(Suggest {
                from,
                wb: cx.entity().downgrade(),
                editor: editor.downgrade(),
            }) as Rc<dyn gpui_kit::component::input::CompletionProvider>
        });
        editor.update(cx, |e, _| e.lsp_mut().completion_provider = provider);
    }

    // ---- install flow ----

    pub(super) fn set_review(
        &mut self,
        report: Report,
        source: Option<String>,
        cleanup: Option<PathBuf>,
    ) {
        let (mut replaces, mut new_permissions) = (None, Vec::new());
        if let Some(p) = &report.package {
            if let Some(old) = self
                .extensions
                .iter()
                .find(|i| i.manifest.id == p.manifest.id)
            {
                replaces = Some(old.manifest.version.clone());
                new_permissions = p
                    .manifest
                    .permissions()
                    .into_iter()
                    .filter(|x| !old.granted.contains(x))
                    .collect();
            }
        }
        if let Some(old) = self.ext_review.take() {
            if let Some(dir) = old.cleanup {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        self.ext_review = Some(ExtReview {
            report,
            source,
            replaces,
            new_permissions,
            cleanup,
        });
    }

    pub(crate) fn pick_ext_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose an extension folder (contains extension.toml)".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let report = bridge::run(async move {
                tokio::task::spawn_blocking(move || extensions::inspect_dir(&dir))
                    .await
                    .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update(cx, |this, cx| {
                this.ext_notice.clear();
                this.set_review(report, None, None);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn fetch_ext_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.ext_git_input.read(cx).value().trim().to_string();
        if let Err(e) = skills::validate_git_url(&url) {
            self.ext_notice = e;
            cx.notify();
            return;
        }
        self.start_ext_fetch(url, window, cx);
    }

    fn start_ext_fetch(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.ext_busy {
            return;
        }
        self.ext_busy = true;
        self.ext_notice = "Fetching…".into();
        cx.notify();
        let work = self.root.join("tmp-ext");
        let u = url.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move {
                tokio::task::spawn_blocking(move || fetch_extension(&u, &work))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r)
            })
            .await
            .and_then(|r| r);
            this.update(cx, |this, cx| {
                this.ext_busy = false;
                this.ext_notice.clear();
                match res {
                    Ok((report, clone_dir)) => this.set_review(report, Some(url), Some(clone_dir)),
                    Err(e) => this.ext_notice = format!("Could not fetch: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn update_extension(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(url) = self
            .extensions
            .iter()
            .find(|i| i.manifest.id == id)
            .and_then(|i| i.source.clone())
        else {
            return;
        };
        self.start_ext_fetch(url, window, cx);
    }

    pub(crate) fn cancel_ext_review(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.ext_review.take() {
            if let Some(dir) = r.cleanup {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        cx.notify();
    }

    pub(crate) fn confirm_ext_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.ext_review.take() else {
            return;
        };
        let Some(pkg) = review.report.package.clone() else {
            return;
        };
        match extensions::install(&pkg, &self.ext_root, review.source.as_deref()) {
            Ok(inst) => {
                self.ext_notice = format!(
                    "Installed {} {}.",
                    inst.manifest.name, inst.manifest.version
                );
            }
            Err(e) => self.ext_notice = format!("Could not install: {e}"),
        }
        if let Some(dir) = review.cleanup {
            let _ = std::fs::remove_dir_all(dir);
        }
        self.reload_extensions(window, cx);
    }

    pub(crate) fn toggle_extension(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self
            .extensions
            .iter()
            .find(|i| i.manifest.id == id)
            .map(|i| i.enabled);
        if let Some(enabled) = now {
            if let Err(e) = extensions::set_enabled(&self.ext_root, id, !enabled) {
                self.ext_notice = e;
            }
            self.reload_extensions(window, cx);
        }
    }

    pub(crate) fn remove_extension(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let removed = extensions::uninstall(&self.ext_root, id);
        if removed.is_ok() {
            self.forget_ext(id);
        }
        self.ext_logs.remove(id);
        // A removed extension's theme must not stay selected.
        self.reload_extensions(window, cx);
        match removed {
            Ok(()) => self.forget_programs_of(id, cx),
            Err(e) => self.ext_notice = e,
        }
    }

    // ---- running commands ----

    /// Runs an extension command; `arg` is the clicked path (explorer) or empty.
    pub(crate) fn run_ext_command(
        &mut self,
        ext_id: String,
        cmd_id: String,
        arg: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tabs.get(self.active);
        let ctx = CallContext {
            language: tab
                .map(|t| crate::workspace::language_name(&t.path).to_string())
                .unwrap_or_default(),
            path: tab
                .filter(|t| !crate::untitled::is_untitled(&t.path))
                .map(|t| t.path.to_string_lossy().into_owned()),
            doc_text: tab.map(|t| Arc::from(t.editor.read(cx).value().to_string())),
            workspace_root: self.workspace.clone().filter(|_| self.remote.is_none()),
        };
        let name = self
            .extensions
            .iter()
            .find(|i| i.manifest.id == ext_id)
            .map(|i| i.manifest.name.clone())
            .unwrap_or_else(|| ext_id.clone());
        let rt = self.ext.runtime.clone();
        let id = ext_id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move {
                tokio::task::spawn_blocking(move || rt.command(&id, &cmd_id, &arg, ctx))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()))
            })
            .await
            .and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(fx) => this.apply_effects(&ext_id, &name, fx, window, cx),
                    Err(e) => this.editor_notice = format!("{name}: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Does what a command asked for, within what it was granted.
    fn apply_effects(
        &mut self,
        ext_id: &str,
        name: &str,
        fx: extensions::Effects,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let logs = self.ext_logs.entry(ext_id.to_string()).or_default();
        logs.extend(fx.logs);
        let excess = logs.len().saturating_sub(50);
        logs.drain(..excess);
        if let Some(msg) = fx.notifications.last() {
            self.info_notice = format!("{name}: {msg}");
        }
        if !fx.inserts.is_empty() {
            if let Some(tab) = self.tabs.get(self.active) {
                let text = fx.inserts.concat();
                tab.in_use().update(cx, |e, cx| e.insert(text, window, cx));
            }
        }
        if !fx.writes.is_empty() {
            match (&self.workspace, &self.remote) {
                (Some(root), None) => {
                    let problems = extensions::apply_writes(root, &fx.writes);
                    if !problems.is_empty() {
                        self.editor_notice = format!("{name}: {}", problems.join("; "));
                    }
                    self.refresh_tree(window, cx);
                }
                _ => {
                    self.editor_notice =
                        format!("{name}: writing files is only possible in a local folder.")
                }
            }
        }
    }

    // ---- command picker ----

    pub(crate) fn open_ext_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ext_picker = true;
        self.ext_picker_filter.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn close_ext_picker(&mut self, cx: &mut Context<Self>) {
        if self.ext_picker {
            self.ext_picker = false;
            cx.notify();
        }
    }

    pub(crate) fn view_ext_picker(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.ext_picker {
            return None;
        }
        let theme = cx.theme().clone();
        let filter = self.ext_picker_filter.read(cx).value().to_lowercase();
        let mut list = div()
            .id("ext-cmd-list")
            .flex()
            .flex_col()
            .max_h(px(340.))
            .overflow_y_scroll()
            .p_1();
        let mut any = false;
        for (i, c) in self.ext.commands.iter().enumerate() {
            if !c.cmd.menus.is_empty() && !c.cmd.menus.iter().any(|m| m == "palette") {
                continue;
            }
            if !filter.is_empty()
                && !c.cmd.title.to_lowercase().contains(&filter)
                && !c.ext_name.to_lowercase().contains(&filter)
            {
                continue;
            }
            any = true;
            let (ext, cmd) = (c.ext_id.clone(), c.cmd.id.clone());
            list = list.child(
                div()
                    .id(("ext-cmd", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .corners_md()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.list_hover))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .child(c.cmd.title.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(c.ext_name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ext_picker = false;
                        this.run_ext_command(ext.clone(), cmd.clone(), String::new(), window, cx);
                    })),
            );
        }
        if !any {
            list = list.child(
                div()
                    .p_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("No extension commands. Install an extension on the Extensions page."),
            );
        }
        let me = cx.entity().downgrade();
        Some(
            div()
                .id("ext-picker-overlay")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(90.))
                .bg(theme.overlay)
                .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                    me.update(cx, |this, cx| this.close_ext_picker(cx)).ok();
                })
                .child(
                    div()
                        .w(px(520.))
                        .corners_xl()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                        .child(
                            div()
                                .p_2()
                                .border_b_1()
                                .border_color(theme.border)
                                .child(Input::new(&self.ext_picker_filter)),
                        )
                        .child(list),
                )
                .into_any_element(),
        )
    }

    // ---- the page ----

    fn review_card(&self, review: &ExtReview, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut card = widgets::card(&theme)
            .gap_3()
            .border_color(theme.primary.opacity(0.6));
        match &review.report.package {
            None => {
                card = card.child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.danger)
                        .child("This folder cannot be installed"),
                );
            }
            Some(p) => {
                let m = &p.manifest;
                card = card
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(m.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{} · v{} · by {}", m.id, m.version, m.author)),
                            ),
                    )
                    .children((!m.description.is_empty()).then(|| {
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(m.description.clone())
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                            "{} files, {} · {} theme(s), {} snippet(s), {} command(s){}{}{}{}{}",
                            p.files.len(),
                            human_size(p.total_size),
                            p.theme_names.len(),
                            p.snippet_count,
                            m.contributes.commands.len(),
                            if m.contributes.completions.is_some() {
                                ", completions"
                            } else {
                                ""
                            },
                            if m.contributes.hover.is_some() {
                                ", hover"
                            } else {
                                ""
                            },
                            if m.contributes.definitions.is_some() {
                                ", go to definition"
                            } else {
                                ""
                            },
                            match m.panes.as_ref().map_or(0, |p| p.programs.len()) {
                                0 => String::new(),
                                n => format!(", {n} program(s) for the pane"),
                            },
                            if m.license.is_empty() {
                                String::new()
                            } else {
                                format!(" · {}", m.license)
                            },
                        )),
                    );
                if let Some(old) = &review.replaces {
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(theme.warning)
                            .child(format!("Replaces the installed version {old}.")),
                    );
                }
                for id in &m.requires {
                    let there = self.extensions.iter().any(|i| i.manifest.id == *id);
                    let (text, color) = if there {
                        (format!("Needs {id}."), theme.muted_foreground)
                    } else {
                        let why = format!(
                            "Needs {id}, which is not installed. It does nothing until it is."
                        );
                        (why, theme.warning)
                    };
                    card = card.child(div().text_xs().text_color(color).child(text));
                }
                let perms = m.permissions();
                let native = perms.contains(&Permission::PanePrograms);
                if perms.is_empty() {
                    card = card.child(
                        div()
                            .text_sm()
                            .text_color(theme.success)
                            .child("Runs no code and asks for no permissions."),
                    );
                } else {
                    let mut list = div().flex().flex_col().gap_1();
                    for perm in perms {
                        let r = perm.risk();
                        let is_new = review.new_permissions.contains(&perm);
                        list = list.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .px_1p5()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(risk_color(r, &theme))
                                        .text_color(risk_color(r, &theme))
                                        .flex_none()
                                        .child(risk_label(r)),
                                )
                                .child(div().min_w_0().text_sm().child(perm.describe()))
                                .children(is_new.then(|| {
                                    div().text_xs().text_color(theme.warning).child("new")
                                })),
                        );
                    }
                    card = card
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(
                            if native {
                                "It will be able to:"
                            } else {
                                "It will be able to (and nothing else):"
                            },
                        ))
                        .child(list)
                        .children(native.then(|| {
                            widgets::banner(
                                format!("It runs programs on your computer. For each: {} Install it only if you trust who made it.", super::panes::rights()),
                                theme.warning,
                            )
                        }))
                        .children(m.wasm.is_some().then(|| {
                            div().text_xs().text_color(theme.muted_foreground).child(
                                "Its module runs in a sandbox: no network, no programs, and files only inside your open folder if allowed above.",
                            )
                        }))
                        .children(p.instructions.as_ref().map(|text| told_text(text, &theme)));
                }
                card = card.children(self.review_shortcuts(m, &theme));
                if !m.contributes.settings.is_empty() {
                    let titles: Vec<_> = m
                        .contributes
                        .settings
                        .iter()
                        .map(|s| s.title.as_str())
                        .collect();
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("Settings: {}", titles.join(", "))),
                    );
                }
                if let Some(s) = &review.source {
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("Source: {s}")),
                    );
                }
            }
        }
        for e in &review.report.errors {
            card = card.child(
                div()
                    .text_sm()
                    .text_color(theme.danger)
                    .child(format!("✕ {e}")),
            );
        }
        for w in &review.report.warnings {
            card = card.child(
                div()
                    .text_sm()
                    .text_color(theme.warning)
                    .child(format!("! {w}")),
            );
        }
        let can_install = review.report.package.is_some();
        card.child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("ext-install")
                        .primary()
                        .label(if review.replaces.is_some() {
                            "Update"
                        } else {
                            "Install"
                        })
                        .disabled(!can_install)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.confirm_ext_install(window, cx)),
                        ),
                )
                .child(
                    Button::new("ext-cancel")
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _w, cx| this.cancel_ext_review(cx))),
                ),
        )
        .into_any_element()
    }

    /// The extension that comes with the app, unless this version of it is installed.
    fn built_in_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let (id, version) = from_ext::built_in();
        let installed = self.extensions.iter().find(|i| i.manifest.id == id);
        if self.ext_review.is_some()
            || installed.is_some_and(|i| !crate::update::is_newer(&i.manifest.version, &version))
        {
            return None;
        }
        let label = if installed.is_some() {
            "Update"
        } else {
            "Install"
        };
        let card = widgets::card(&theme)
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Panes"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("v{version} · {id} · comes with Sennit")),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Claude shows its work in a pane beside the chat, and other extensions build on it. Needs Python; charts need matplotlib."),
            )
            .child(
                div().flex().child(
                    Button::new("ext-built-in")
                        .xsmall()
                        .primary()
                        .label(label)
                        .on_click(cx.listener(|this, _, _, cx| this.review_built_in(cx))),
                ),
            );
        Some(card.into_any_element())
    }

    /// Shows the review of the extension that comes with the app, as for any other.
    pub(crate) fn review_built_in(&mut self, cx: &mut Context<Self>) {
        let nonce = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
        let folder = self.root.join("tmp-ext").join(format!("built-in-{nonce}"));
        match from_ext::write_built_in(&folder) {
            Ok(()) => {
                self.ext_notice.clear();
                self.set_review(extensions::inspect_dir(&folder), None, Some(folder));
            }
            Err(e) => self.ext_notice = format!("Could not write its files: {e}"),
        }
        cx.notify();
    }

    fn extension_card(&self, i: usize, inst: &Installed, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let m = &inst.manifest;
        let id = m.id.clone();
        let modified = matches!(inst.integrity, Integrity::Modified(_));
        let switched_off = self.ext.runtime.is_disabled(&m.id);
        let missing = extensions::missing(&self.extensions, inst);
        let (status, color) = if modified {
            ("Modified, not running".to_string(), theme.danger)
        } else if switched_off {
            ("Switched off after failures".into(), theme.danger)
        } else if !inst.enabled {
            ("Disabled".into(), theme.muted_foreground)
        } else if !missing.is_empty() {
            (format!("Needs {}", missing.join(", ")), theme.warning)
        } else {
            ("Enabled".into(), theme.success)
        };
        let (a, b, c2) = (id.clone(), id.clone(), id.clone());
        let mut perms = div().flex().flex_wrap().gap_1();
        for p in &inst.granted {
            perms = perms.child(
                div()
                    .text_xs()
                    .px_1p5()
                    .rounded_full()
                    .border_1()
                    .border_color(risk_color(p.risk(), &theme).opacity(0.6))
                    .text_color(risk_color(p.risk(), &theme))
                    .child(p.name()),
            );
        }
        let mut card = widgets::card(&theme)
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(m.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("v{} · {}", m.version, m.id)),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(color)
                            .child(widgets::dot(color))
                            .child(status),
                    ),
            )
            .children((!m.description.is_empty()).then(|| {
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(m.description.clone())
            }))
            .child(perms);
        if let Integrity::Modified(why) = &inst.integrity {
            card = card.child(div().text_xs().text_color(theme.danger).child(format!(
                "Its files no longer match what was checked at install ({why}). It will not run until you reinstall it."
            )));
        }
        if let Some(logs) = self.ext_logs.get(&m.id).filter(|l| !l.is_empty()) {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .font_family(theme.mono_font_family.clone())
                    .child(format!("log: {}", logs.last().cloned().unwrap_or_default())),
            );
        }
        let has_settings = !modified && !m.contributes.settings.is_empty();
        let has_commands = self.ext.commands.iter().any(|c| c.ext_id == m.id);
        let settings_open = has_settings && self.ext_settings.is_open(&m.id);
        card = card.children(self.ext_shortcut_lines(m, &theme));
        if settings_open {
            card = card.child(self.ext_settings_rows(m, cx));
        }
        card.child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new(("ext-toggle", i))
                        .xsmall()
                        .label(if inst.enabled { "Disable" } else { "Enable" })
                        .disabled(modified)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_extension(&a, window, cx)
                        })),
                )
                .children(has_settings.then(|| {
                    let id = id.clone();
                    Button::new(("ext-settings", i))
                        .xsmall()
                        .icon(Icon::new(IconName::Settings))
                        .label(if settings_open {
                            "Hide settings"
                        } else {
                            "Settings"
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_ext_settings(&id, window, cx)
                        }))
                }))
                .children(has_commands.then(|| {
                    let name = m.name.clone();
                    Button::new(("ext-keys", i))
                        .xsmall()
                        .icon(Icon::new(IconName::Keyboard))
                        .label("Shortcuts")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_ext_keys(name.clone(), window, cx)
                        }))
                }))
                .children(inst.source.is_some().then(|| {
                    Button::new(("ext-update", i))
                        .xsmall()
                        .icon(Icon::new(IconName::RefreshCw))
                        .label("Update")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.update_extension(&b, window, cx)
                        }))
                }))
                .child(
                    Button::new(("ext-remove", i))
                        .xsmall()
                        .danger()
                        .label("Remove")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.remove_extension(&c2, window, cx)
                        })),
                ),
        )
        .into_any_element()
    }

    fn add_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        widgets::card(&theme)
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Add an extension"),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.ext_git_input)))
                    .child(
                        Button::new("ext-fetch")
                            .small()
                            .icon(Icon::new(IconName::GitBranch))
                            .label(if self.ext_busy {
                                "Fetching…"
                            } else {
                                "From git"
                            })
                            .disabled(self.ext_busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.fetch_ext_git(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("ext-folder")
                            .small()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label("From folder…")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_ext_folder(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn view_extensions(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut page = div()
            .w_full()
            .max_w(px(760.))
            .flex()
            .flex_col()
            .gap_4()
            .p_8()
            .child(widgets::page_header(
                "Extensions",
                "Language servers to install, and extensions: themes, snippets, completions, hover text and commands from folders anyone can write.",
                widgets::icon_button("ext-back", IconName::X, "Close").on_click(cx.listener(
                    |this, _, _w, cx| {
                        this.screen = Screen::Workbench;
                        cx.notify();
                    },
                )),
                &theme,
            ))
            .child(self.market_bar(cx));
        if let Some(review) = &self.ext_review {
            page = page.child(self.review_card(review, cx));
        }
        for p in &self.ext.problems {
            page = page.child(widgets::banner(p.clone(), theme.warning));
        }
        let query = self.market.filter.read(cx).value().trim().to_string();
        let mut servers = None;
        if self.market.show != Show::Extensions {
            servers = self.market_servers(cx);
        }
        let mut nothing = servers.is_none() && self.ext_review.is_none();
        page = page.children(servers);
        if self.market.show != Show::Servers {
            if matches(&query, &["Panes", "sennit.panes"]) {
                let built_in = self.built_in_card(cx);
                nothing &= built_in.is_none();
                page = page.children(built_in);
            }
            let installed: Vec<Installed> = self.extensions.clone();
            let cards: Vec<AnyElement> = installed
                .iter()
                .enumerate()
                .filter(|(_, inst)| {
                    let m = &inst.manifest;
                    matches(&query, &[&m.name, &m.id, &m.description, &m.author])
                })
                .map(|(i, inst)| self.extension_card(i, inst, cx))
                .collect();
            if query.is_empty() || !cards.is_empty() {
                nothing = false;
                page = page
                    .child(widgets::section_label("Extensions", &theme))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(
                        "Each one is checked before it is installed, and can only do what you approve. See docs/EXTENSIONS.md to write your own.",
                    ))
                    .children(query.is_empty().then(|| self.add_card(cx)))
                    .children(cards);
            }
        }
        if nothing {
            page = page.child(widgets::empty_state(
                IconName::Puzzle,
                "Nothing found",
                "Search for a language, or for the name of a server or extension.",
                &theme,
            ));
        }
        div()
            .id("extensions-page")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(page)
    }
}

/// Clones a git repository and finds the one extension in it.
fn fetch_extension(url: &str, work: &Path) -> Result<(Report, PathBuf), String> {
    std::fs::create_dir_all(work).map_err(|e| e.to_string())?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dest = work.join(format!("clone-{nonce}"));
    let result = skills::clone_repo(url, &dest).and_then(|()| {
        let mut found = Vec::new();
        let mut stack = vec![(dest.clone(), 0usize)];
        while let Some((d, depth)) = stack.pop() {
            if d.join(extensions_manifest_name()).is_file() {
                found.push(d.clone());
                continue;
            }
            if depth < 2 {
                if let Ok(rd) = std::fs::read_dir(&d) {
                    for e in rd.flatten() {
                        let hidden = e.file_name().to_string_lossy().starts_with('.');
                        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) && !hidden {
                            stack.push((e.path(), depth + 1));
                        }
                    }
                }
            }
        }
        match found.len() {
            0 => Err("no extension.toml found in that repository".to_string()),
            1 => Ok(extensions::inspect_dir(&found[0])),
            n => Err(format!(
                "that repository holds {n} extensions; point to a repository with one"
            )),
        }
    });
    match result {
        Ok(report) => Ok((report, dest)),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dest);
            Err(e)
        }
    }
}

fn extensions_manifest_name() -> &'static str {
    "extension.toml"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn when_rules_match_the_clicked_entry() {
        let rs = Path::new("/p/src/main.RS");
        let dir = Path::new("/p/src");
        assert!(when_matches(None, rs, false) && when_matches(Some("any"), dir, true));
        assert!(when_matches(Some("file"), rs, false) && !when_matches(Some("file"), dir, true));
        assert!(when_matches(Some("dir"), dir, true) && !when_matches(Some("dir"), rs, false));
        assert!(when_matches(Some("ext:rs"), rs, false));
        assert!(!when_matches(Some("ext:py"), rs, false));
        assert!(!when_matches(Some("ext:rs"), dir, true));
    }

    #[core::prelude::v1::test]
    fn sizes_read_naturally() {
        assert_eq!(human_size(100), "1 KB");
        assert_eq!(human_size(3 * 1024 * 1024), "3.0 MB");
    }
}
