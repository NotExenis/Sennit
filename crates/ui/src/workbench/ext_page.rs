//! Extensions in the app: installing (with a review of what the checks found), loading what
//! enabled extensions contribute (themes, snippets, completions, commands), and the page.
use super::{Screen, Workbench};
use crate::bridge;
use crate::ext_completions::ExtCompletions;
use crate::widgets::{self, chip};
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

/// What loading the enabled extensions produced.
pub(crate) struct ExtState {
    pub runtime: Arc<Runtime>,
    pub snippets: HashMap<String, Vec<Snippet>>,
    pub themes: Vec<ExtTheme>,
    pub commands: Vec<ExtCommand>,
    /// (extension id, languages, may read the document)
    pub modules: Vec<(String, Vec<String>, bool)>,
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
        if !inst.enabled {
            continue;
        }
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
            if let Some(c) = &inst.manifest.contributes.completions {
                st.modules.push((
                    id.clone(),
                    c.languages.clone(),
                    inst.granted.contains(&Permission::EditorRead),
                ));
            }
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
            .map(|t| (t.editor.clone(), t.path.clone()))
            .collect();
        for (editor, path) in editors {
            self.install_completions(&editor, &path, cx);
        }
        self.apply_theme_choice(cx);
        let _ = window;
        cx.notify();
    }

    /// Gives an editor the completion source for its language (or removes it).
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
        let mods: Vec<&(String, Vec<String>, bool)> = self
            .ext
            .modules
            .iter()
            .filter(|(_, langs, _)| langs.iter().any(|l| *l == language || l == "*"))
            .collect();
        let provider: Option<Rc<dyn gpui_kit::component::input::CompletionProvider>> =
            if snippets.is_empty() && mods.is_empty() {
                None
            } else {
                Some(Rc::new(ExtCompletions {
                    language,
                    path: path.to_string_lossy().into_owned(),
                    snippets,
                    runtime: self.ext.runtime.clone(),
                    modules: mods.iter().map(|m| m.0.clone()).collect(),
                    needs_doc: mods.iter().any(|m| m.2),
                    workspace: self.workspace.clone().filter(|_| self.remote.is_none()),
                }))
            };
        let provider = self.completion_hook(path, provider);
        editor.update(cx, |e, _| e.lsp_mut().completion_provider = provider);
    }

    // ---- themes ----

    /// Applies the chosen theme (or the default if it is gone).
    pub(crate) fn apply_theme_choice(&mut self, cx: &mut Context<Self>) {
        let ui_font = self.settings.int("ui_font_size") as f32;
        let light = self.settings.text("color_theme") == "light";
        let chosen = self.theme_choice.clone();
        let found = self
            .ext
            .themes
            .iter()
            .find(|t| format!("{}::{}", t.ext_id, t.name) == chosen);
        match found {
            Some(t) => {
                if let Err(e) =
                    crate::theme::apply_extension_theme(cx, &t.ext_id, &t.json, &t.name, ui_font)
                {
                    self.ext_notice = format!("Theme “{}”: {e}", t.name);
                    crate::theme::apply_default(cx, ui_font, light);
                }
            }
            None => crate::theme::apply_default(cx, ui_font, light),
        }
        cx.refresh_windows();
    }

    pub(crate) fn choose_theme(&mut self, choice: String, cx: &mut Context<Self>) {
        let _ = self.db.set_setting("theme", &choice);
        self.theme_choice = choice;
        self.apply_theme_choice(cx);
        cx.notify();
    }

    // ---- install flow ----

    fn set_review(&mut self, report: Report, source: Option<String>, cleanup: Option<PathBuf>) {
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
        if let Err(e) = extensions::uninstall(&self.ext_root, id) {
            self.ext_notice = e;
        }
        self.ext_logs.remove(id);
        // A removed extension's theme must not stay selected.
        self.reload_extensions(window, cx);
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
            path: tab.map(|t| t.path.to_string_lossy().into_owned()),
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
            self.editor_notice = format!("{name}: {msg}");
        }
        if !fx.inserts.is_empty() {
            if let Some(tab) = self.tabs.get(self.active) {
                let text = fx.inserts.concat();
                tab.editor.update(cx, |e, cx| e.insert(text, window, cx));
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
                    .rounded_md()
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
                        .rounded_xl()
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
                                "{} files, {} · {} theme(s), {} snippet(s), {} command(s){}{}",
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
                let perms = m.permissions();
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
                                        .child(risk_label(r)),
                                )
                                .child(div().text_sm().child(perm.describe()))
                                .children(is_new.then(|| {
                                    div().text_xs().text_color(theme.warning).child("new")
                                })),
                        );
                    }
                    card = card
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(
                            "It will be able to (and nothing else):",
                        ))
                        .child(list)
                        .child(
                            div().text_xs().text_color(theme.muted_foreground).child(
                                "Its code runs in a sandbox: no network, no programs, and files only inside your open folder if allowed above.",
                            ),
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

    fn extension_card(&self, i: usize, inst: &Installed, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let m = &inst.manifest;
        let id = m.id.clone();
        let modified = matches!(inst.integrity, Integrity::Modified(_));
        let switched_off = self.ext.runtime.is_disabled(&m.id);
        let (status, color) = if modified {
            ("Modified, not running", theme.danger)
        } else if switched_off {
            ("Switched off after failures", theme.danger)
        } else if inst.enabled {
            ("Enabled", theme.success)
        } else {
            ("Disabled", theme.muted_foreground)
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
                "Themes, snippets, completions and commands from folders anyone can write. Each one is checked before it is installed, and can only do what you approve.",
                widgets::icon_button("ext-back", IconName::X, "Close").on_click(cx.listener(
                    |this, _, _w, cx| {
                        this.screen = Screen::Workbench;
                        cx.notify();
                    },
                )),
                &theme,
            ))
            .child(
                widgets::card(&theme)
                    .gap_2()
                    .child(div().font_weight(FontWeight::MEDIUM).child("Add an extension"))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.ext_git_input)))
                            .child(
                                Button::new("ext-fetch")
                                    .small()
                                    .icon(Icon::new(IconName::GitBranch))
                                    .label(if self.ext_busy { "Fetching…" } else { "From git" })
                                    .disabled(self.ext_busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.fetch_ext_git(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("ext-folder")
                                    .small()
                                    .icon(Icon::new(IconName::FolderOpen))
                                    .label("From folder…")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.pick_ext_folder(window, cx)
                                    })),
                            ),
                    ),
            );
        if let Some(review) = &self.ext_review {
            page = page.child(self.review_card(review, cx));
        }
        for p in &self.ext.problems {
            page = page.child(widgets::banner(p.clone(), theme.warning));
        }
        let installed: Vec<Installed> = self.extensions.clone();
        if installed.is_empty() {
            page = page.child(widgets::empty_state(
                IconName::Puzzle,
                "No extensions installed",
                "Add one from a git repository or a folder. See docs/EXTENSIONS.md to write your own.",
                &theme,
            ));
        }
        for (i, inst) in installed.iter().enumerate() {
            page = page.child(self.extension_card(i, inst, cx));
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

    /// The theme chooser for the settings page.
    pub(crate) fn theme_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut row = div().flex().flex_wrap().gap_1p5().child(chip(
            "theme-default",
            "Default",
            self.theme_choice.is_empty(),
            &theme,
            cx.listener(|this, _, _w, cx| this.choose_theme(String::new(), cx)),
        ));
        for (i, t) in self.ext.themes.iter().enumerate() {
            let key = format!("{}::{}", t.ext_id, t.name);
            row = row.child(chip(
                ("theme-ext", i),
                format!("{} · {}", t.name, t.ext_name),
                self.theme_choice == key,
                &theme,
                cx.listener(move |this, _, _w, cx| this.choose_theme(key.clone(), cx)),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Color theme"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Themes come from extensions; the default is built in."),
            )
            .child(row)
            .into_any_element()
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
