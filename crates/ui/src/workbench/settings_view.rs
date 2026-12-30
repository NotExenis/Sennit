//! The settings page, rendered from the registry in `crate::settings`.
use super::{Screen, Workbench};
use crate::bridge;
use crate::settings::{self, Def, Kind, CATEGORIES, TOOL_PRESETS};
use crate::shape::Corners as _;
use crate::widgets::{self, chip};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::*;
use std::path::PathBuf;

/// The tabs after the setting categories.
pub(crate) const PANES_TAB: usize = CATEGORIES.len() - 1;
pub(crate) const USAGE_TAB: usize = CATEGORIES.len();
pub(crate) const KEYBOARD_TAB: usize = USAGE_TAB + 1;
const ABOUT_TAB: usize = USAGE_TAB + 2;

/// A choice with more options than this is a dropdown: a longer row of chips leaves no room for
/// the setting's own text.
pub(crate) const MAX_CHIPS: usize = 5;

/// The text box behind a text setting.
pub(crate) enum SettingInput {
    Line(Entity<InputState>),
    Multi(Entity<TextareaState>),
}

impl Workbench {
    /// Saves a changed value and applies it.
    pub(super) fn set_setting(
        &mut self,
        key: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.set(&self.db, key, value);
        self.apply_settings(window, cx);
    }

    fn reset_setting(&mut self, key: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.reset(&self.db, key);
        // Text boxes show the stored value: refresh them.
        if let Some(input) = self.settings_inputs.get(key) {
            let text = self.settings.text(key);
            match input {
                SettingInput::Line(e) => e.update(cx, |s, cx| s.set_value(text, window, cx)),
                SettingInput::Multi(e) => e.update(cx, |s, cx| s.set_value(text, window, cx)),
            }
        }
        self.apply_settings(window, cx);
    }

    /// Pushes the settings into the places that use them and re-renders.
    pub(crate) fn apply_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &self.settings;
        // Tree filter and file limits (shared by the explorer, search and project detection).
        let filter = crate::workspace::TreeFilter {
            hidden: s.hidden_folders(),
            show_dotfiles: s.bool("show_hidden_files"),
            folders_first: s.text("sort_order") == "folders_first",
        };
        let filter_changed = crate::workspace::filter() != filter;
        crate::workspace::set_filter(filter);
        crate::workspace::set_file_limits(
            s.int("max_file_mb") as u64 * 1024 * 1024,
            s.int("search_max_file_kb") as u64 * 1024,
        );
        crate::workspace::set_search_gitignore(s.bool("search_gitignore"));
        remote::set_options(
            s.int("ssh_persist_hours") as u32,
            s.int("ssh_connect_timeout") as u32,
            s.int("sshfs_cache_seconds") as u32,
        );
        let edits = s.bool("allow_edits");
        self.allow_edits = edits;
        if !s.bool("assistant_remember") {
            let _ = std::fs::remove_file(super::computer::remembered());
        }
        self.refresh_look(cx);
        // Language servers follow their switch.
        self.lsp_sync(window, cx);
        // Open editors.
        self.reconfigure_tabs(window, cx);
        self.settings.save_tools(&self.db);
        if filter_changed {
            self.refresh_tree(window, cx);
        }
        cx.notify();
    }

    /// One anonymous request for the latest release. The startup check only informs. With
    /// `install` (the user pressed "Check for updates") a newer release is also downloaded,
    /// verified and installed straight away, when this installation can verify and install it.
    pub(crate) fn check_for_updates(
        &mut self,
        install: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.update_status == crate::update::UpdateStatus::Checking {
            return;
        }
        self.update_status = crate::update::UpdateStatus::Checking;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async { crate::update::fetch_latest(crate::brand::REPO).await })
                .await
                .and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                use crate::update::{
                    is_newer, platform, signing_key, Platform, UpdateStatus, CURRENT,
                };
                this.update_status = match res {
                    Ok(r) if is_newer(CURRENT, &r.version) => UpdateStatus::Available(r),
                    Ok(_) => UpdateStatus::UpToDate,
                    Err(e) => UpdateStatus::Failed(e),
                };
                let can_install =
                    !matches!(platform(), Platform::Manual(_)) && signing_key().is_some();
                if install
                    && can_install
                    && matches!(this.update_status, UpdateStatus::Available(_))
                {
                    this.start_update(window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The user clicked "Update now": download, verify and install the release shown. Nothing is
    /// kept unless the signed checksums and the file's hash both verify (see `update.rs`).
    pub(crate) fn start_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::update::{apply_update, platform, signing_key, Applied, UpdateStatus};
        let UpdateStatus::Available(release) = self.update_status.clone() else {
            return;
        };
        let Some(key) = signing_key() else {
            self.update_status = UpdateStatus::Failed(
                "this build has no release signing key, so updates cannot be verified. Download the release by hand.".into(),
            );
            cx.notify();
            return;
        };
        self.update_status = UpdateStatus::Installing;
        cx.notify();
        let work = self.root.join("updates").join(&release.version);
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move {
                tokio::task::spawn_blocking(move || {
                    apply_update(&release, &platform(), &work, &key)
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
            })
            .await
            .and_then(|r| r);
            this.update(cx, |this, cx| {
                this.update_status = match res {
                    Ok(Applied::Restart(p)) => UpdateStatus::ReadyToRestart(p),
                    Ok(Applied::Installer(p)) => UpdateStatus::InstallerReady(p),
                    Err(e) => UpdateStatus::Failed(e),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Offers to install `sennit` for terminals, where the installation does not do it.
    fn terminal_command_card(
        &self,
        platform: &crate::update::Platform,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use crate::terminal_command as command;
        let target = command::target(platform)?;
        let path = command::command_path()?;
        let theme = cx.theme().clone();
        let installed = command::is_installed(&path, &target);
        let dir = path.parent()?;
        let hint = match (installed, command::on_path(dir)) {
            (false, _) => "Start Sennit from any folder with the command sennit. It takes the options of claude too: see sennit --help.".to_string(),
            (true, true) => "Installed. Try sennit --help in a new terminal.".to_string(),
            (true, false) => format!(
                "Installed in {}, but your PATH does not include that folder yet. Add it in your shell's settings to use sennit.",
                dir.display()
            ),
        };
        let button = Button::new("terminal-command")
            .small()
            .label(if installed {
                "Installed"
            } else {
                "Install the sennit command"
            })
            .disabled(installed)
            .on_click(cx.listener(move |_, _, _w, cx| {
                let (path, target) = (path.clone(), target.clone());
                cx.spawn(async move |this, cx| {
                    let done = cx
                        .background_spawn(async move { command::install(&path, &target) })
                        .await;
                    this.update(cx, |this, cx| {
                        this.settings_notice = match done {
                            Ok(()) => String::new(),
                            Err(e) => format!("Could not install the command: {e}"),
                        };
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }));
        Some(
            widgets::card(&theme)
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child("Terminal command"),
                )
                .child(div().flex().child(button))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(hint),
                )
                .into_any_element(),
        )
    }

    /// Starts the new AppImage, or the verified installer, and closes this app. Unsaved edits
    /// block it (the usual close warning), so nothing is lost.
    pub(crate) fn finish_update(&mut self, cx: &mut Context<Self>) {
        use crate::update::UpdateStatus;
        let program = match &self.update_status {
            UpdateStatus::ReadyToRestart(p) | UpdateStatus::InstallerReady(p) => p.clone(),
            _ => return,
        };
        if !self.should_close(cx) {
            return;
        }
        match crate::update::launch_command(&program).spawn() {
            Ok(_) => cx.quit(),
            Err(e) => {
                self.update_status =
                    UpdateStatus::Failed(format!("could not start {}: {e}", program.display()));
                self.resume_copies();
                cx.notify();
            }
        }
    }

    fn add_tool_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.tool_input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        match self.settings.add_tool(&text) {
            Ok(()) => {
                self.settings_notice.clear();
                self.tool_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.apply_settings(window, cx);
            }
            Err(e) => {
                self.settings_notice = e;
                cx.notify();
            }
        }
    }

    /// The text box for a text setting, created on first use.
    fn setting_input(
        &mut self,
        def: &'static Def,
        multiline: bool,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.settings_inputs.contains_key(def.key) {
            let initial = self.settings.text(def.key);
            let key = def.key;
            let input = if multiline {
                let e = cx.new(|cx| {
                    let mut s = TextareaState::new(window, cx)
                        .auto_grow(3, 8)
                        .placeholder(placeholder);
                    s.set_value(initial, window, cx);
                    s
                });
                cx.subscribe_in(&e, window, move |this, e, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let v = e.read(cx).value().to_string();
                        this.set_setting(key, &v, window, cx);
                    }
                })
                .detach();
                SettingInput::Multi(e)
            } else {
                let e = cx.new(|cx| {
                    let mut s = InputState::new(window, cx).placeholder(placeholder);
                    s.set_value(initial, window, cx);
                    s
                });
                cx.subscribe_in(&e, window, move |this, e, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let v = e.read(cx).value().to_string();
                        this.set_setting(key, &v, window, cx);
                    }
                })
                .detach();
                SettingInput::Line(e)
            };
            self.settings_inputs.insert(def.key, input);
        }
        self.settings_inputs.get(def.key).map(|i| match i {
            SettingInput::Line(e) => Input::new(e).into_any_element(),
            SettingInput::Multi(e) => Textarea::new(e).into_any_element(),
        })
    }

    /// One row: title and description on the left, the control on the right.
    fn setting_row(
        &mut self,
        def: &'static Def,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let key = def.key;
        let is_default = self.settings.is_default(key);
        let mut stacked = false;
        let control: AnyElement = match def.kind {
            Kind::Bool { .. } => Switch::new(SharedString::from(format!("set-{key}")))
                .checked(self.settings.bool(key))
                .on_click(cx.listener(move |this, on: &bool, window, cx| {
                    this.set_setting(key, if *on { "on" } else { "off" }, window, cx)
                }))
                .into_any_element(),
            Kind::Int {
                min,
                max,
                step,
                unit,
                ..
            } => {
                let v = self.settings.int(key);
                let (lo, hi) = (v - step >= min, v + step <= max);
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("dec-{key}")))
                            .xsmall()
                            .icon(Icon::new(IconName::Minus))
                            .disabled(!lo)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let v = this.settings.int(key) - step;
                                this.set_setting(key, &v.to_string(), window, cx)
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(78.))
                            .flex()
                            .justify_center()
                            .text_sm()
                            .child(format!("{v} {unit}")),
                    )
                    .child(
                        Button::new(SharedString::from(format!("inc-{key}")))
                            .xsmall()
                            .icon(Icon::new(IconName::Plus))
                            .disabled(!hi)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let v = this.settings.int(key) + step;
                                this.set_setting(key, &v.to_string(), window, cx)
                            })),
                    )
                    .into_any_element()
            }
            Kind::Choice { options, .. } if options.len() > MAX_CHIPS => {
                let current = self.settings.text(key);
                let label = options
                    .iter()
                    .find(|(value, _)| *value == current)
                    .map_or("", |(_, label)| *label);
                let me = cx.entity().downgrade();
                Button::new(SharedString::from(format!("pick-{key}")))
                    .small()
                    .label(label)
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _w, _cx| {
                        for (value, label) in options {
                            let me = me.clone();
                            menu = menu.item(
                                PopupMenuItem::new(*label)
                                    .checked(current == *value)
                                    .on_click(move |_, window, cx| {
                                        me.update(cx, |this, cx| {
                                            this.set_setting(key, value, window, cx)
                                        })
                                        .ok();
                                    }),
                            );
                        }
                        menu
                    })
                    .into_any_element()
            }
            Kind::Choice { options, .. } => {
                let current = self.settings.text(key);
                let mut row = div().flex().flex_wrap().gap_1p5().justify_end();
                for (i, (value, label)) in options.iter().enumerate() {
                    row = row.child(chip(
                        SharedString::from(format!("{key}-{i}")),
                        *label,
                        current == *value,
                        &theme,
                        cx.listener(move |this, _, window, cx| {
                            this.set_setting(key, value, window, cx)
                        }),
                    ));
                }
                row.into_any_element()
            }
            Kind::Text {
                multiline,
                placeholder,
                ..
            } => {
                stacked = true;
                self.setting_input(def, multiline, placeholder, window, cx)
                    .unwrap_or_else(|| div().into_any_element())
            }
        };
        let head = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(def.title),
                    )
                    .children((!is_default).then(|| {
                        widgets::icon_button(
                            SharedString::from(format!("reset-{key}")),
                            IconName::RotateCcw,
                            "Reset to default",
                        )
                        .xsmall()
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.reset_setting(key, window, cx),
                        ))
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(def.desc),
            );
        if stacked {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(head)
                .child(control)
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(head)
                .child(div().flex_none().child(control))
                .into_any_element()
        }
    }

    /// The allow-list editor for Claude's commands (not a plain value, so it has its own card).
    fn tools_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut tools = div().flex().flex_wrap().gap_1p5();
        for (i, t) in self.settings.allowed_tools.iter().enumerate() {
            let pattern = t.clone();
            tools = tools.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(26.))
                    .pl_2p5()
                    .pr_1()
                    .corners_pill()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .child(t.clone())
                    .child(
                        widgets::icon_button(("tool-rm", i), IconName::X, "Remove").on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.settings.allowed_tools.retain(|x| *x != pattern);
                                this.apply_settings(window, cx);
                            }),
                        ),
                    ),
            );
        }
        if self.settings.allowed_tools.is_empty() {
            tools = tools.child(div().text_xs().text_color(theme.muted_foreground).child(
                "Nothing saved: you will be asked the first time Claude wants to run a command.",
            ));
        }
        let mut presets = div().flex().flex_wrap().gap_1p5();
        for (i, (label, patterns)) in TOOL_PRESETS.iter().enumerate() {
            presets = presets.child(
                Button::new(("preset", i))
                    .xsmall()
                    .icon(Icon::new(IconName::Plus))
                    .label(*label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings.add_preset(patterns);
                        this.apply_settings(window, cx);
                    })),
            );
        }
        widgets::card(&theme)
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Commands Claude may run without asking"),
            )
            .child(
                div().text_xs().text_color(theme.muted_foreground).child(
                    "Anything not listed is asked about in the chat, where you can allow it once, always, or \
                     everything. A pattern like Bash(git status:*) allows that command and its arguments. \
                     Deleting files is never allowed in advance: it is asked every time. Allowed commands \
                     run on your machine with your rights, also in a remote folder (it is mounted locally).",
                ),
            )
            .child(tools)
            .child(presets)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.tool_input)))
                    .child(
                        Button::new("tool-add")
                            .small()
                            .label("Add")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_tool_from_input(window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn view_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let filter = self.settings_filter.read(cx).value().to_string();
        let mut page = div()
            .w_full()
            .max_w(px(760.))
            .flex()
            .flex_col()
            .gap_3()
            .p_8()
            .child(widgets::page_header(
                "Settings",
                "Saved automatically. Changed settings have a reset arrow.",
                widgets::icon_button("settings-back", IconName::X, "Close").on_click(cx.listener(
                    |this, _, _w, cx| {
                        this.screen = Screen::Workbench;
                        cx.notify();
                    },
                )),
                &theme,
            ))
            .child(
                Input::new(&self.settings_filter).prefix(widgets::glyph(IconName::Search, &theme)),
            );
        let searching = !filter.trim().is_empty();
        // One category per tab; a search looks through all of them.
        if !searching {
            let mut tabs = div().flex().flex_wrap().gap_1p5();
            for (i, name) in CATEGORIES
                .iter()
                .chain(["Usage", "Keyboard", "About"].iter())
                .enumerate()
            {
                tabs = tabs.child(chip(
                    ("settings-tab", i),
                    *name,
                    self.settings_tab == i,
                    &theme,
                    cx.listener(move |this, _, window, cx| {
                        this.settings_tab = i;
                        if i == USAGE_TAB {
                            this.refresh_usage(None, window, cx);
                        }
                        cx.notify();
                    }),
                ));
            }
            page = page.child(tabs);
        }
        let mut shown = 0;
        for (ci, category) in CATEGORIES.iter().enumerate() {
            if !searching && ci != self.settings_tab {
                continue;
            }
            let defs: Vec<&'static Def> = settings::DEFS
                .iter()
                .filter(|d| d.category == *category && settings::matches_filter(d, &filter))
                .collect();
            let tools_here = *category == "Chat and agent"
                && [
                    "command",
                    "allow",
                    "tool",
                    "bash",
                    "shell",
                    "permission",
                    "agent",
                ]
                .iter()
                .any(|w| {
                    filter.trim().is_empty()
                        || w.contains(&filter.trim().to_lowercase())
                        || filter.trim().to_lowercase().contains(w)
                });
            let mcp_here = *category == "Chat and agent"
                && ["mcp", "server", "tool", "agent"].iter().any(|w| {
                    let f = filter.trim().to_lowercase();
                    f.is_empty() || w.contains(&f) || f.contains(w)
                });
            let panes_here = *category == "Panes"
                && ["pane", "program", "command", "tool"].iter().any(|w| {
                    let f = filter.trim().to_lowercase();
                    f.is_empty() || w.contains(&f) || f.contains(w)
                });
            let colors = if *category == "Appearance" {
                self.color_cards(&filter, window, cx)
            } else {
                Default::default()
            };
            let bars = if *category == "General" {
                self.bar_cards(&filter, cx)
            } else {
                Default::default()
            };
            if defs.is_empty()
                && bars.is_empty()
                && !tools_here
                && !mcp_here
                && !panes_here
                && colors.is_empty()
            {
                continue;
            }
            let mut card = widgets::card(&theme).gap_4();
            if *category == "Appearance" && !searching {
                card = card.child(self.theme_card(cx));
            }
            for d in &defs {
                card = card.child(self.setting_row(d, window, cx));
                shown += 1;
            }
            if searching {
                page = page.child(
                    div()
                        .pt_2()
                        .child(widgets::section_label(*category, &theme)),
                );
            }
            if !defs.is_empty() {
                page = page.child(card);
            }
            shown += colors.len() + bars.len();
            page = page.children(colors).children(bars);
            if tools_here {
                page = page.child(self.tools_card(cx));
                shown += 1;
            }
            if mcp_here {
                page = page.child(self.mcp_card(cx));
                shown += 1;
            }
            if panes_here {
                page = page.child(self.panes_card(cx));
                shown += 1;
            }
        }
        let usage_match = searching
            && ["usage", "limits", "session", "weekly", "plan"]
                .iter()
                .any(|w| w.contains(&filter.trim().to_lowercase()));
        if usage_match || (!searching && self.settings_tab == USAGE_TAB) {
            if usage_match {
                page = page.child(div().pt_2().child(widgets::section_label("Usage", &theme)));
            }
            page = page.child(self.usage_page(cx));
            shown += 1;
        }
        let keys_tab = !searching && self.settings_tab == KEYBOARD_TAB;
        let keys_match = searching
            && ["keyboard", "shortcut", "hotkey", "keybinding", "keys"]
                .iter()
                .any(|w| w.contains(&filter.trim().to_lowercase()));
        if keys_tab || keys_match {
            if keys_match {
                page = page.child(
                    div()
                        .pt_2()
                        .child(widgets::section_label("Keyboard shortcuts", &theme)),
                );
            }
            page = page.child(self.keys_page(cx));
            shown += 1;
        }
        let about_tab = !searching && self.settings_tab == ABOUT_TAB;
        let about_match = searching
            && ["about", "data", "folder"]
                .iter()
                .any(|w| w.contains(&filter.trim().to_lowercase()));
        if shown == 0 && !about_tab && !about_match {
            page = page.child(widgets::empty_state(
                IconName::Search,
                "No matching settings",
                "Try a different word, or clear the search box.",
                &theme,
            ));
        }
        if about_tab || about_match {
            let data: PathBuf = self.root.clone();
            let status = match &self.update_status {
                crate::update::UpdateStatus::Idle => String::new(),
                crate::update::UpdateStatus::Checking => "Checking…".into(),
                crate::update::UpdateStatus::UpToDate => "You have the latest release.".into(),
                crate::update::UpdateStatus::Available(r) => {
                    format!("Version {} is available.", r.version)
                }
                crate::update::UpdateStatus::Installing => {
                    "Downloading and verifying the update…".into()
                }
                crate::update::UpdateStatus::ReadyToRestart(_) => {
                    "Updated. Restart to use the new version.".into()
                }
                crate::update::UpdateStatus::InstallerReady(_) => {
                    "Downloaded and verified. Run the installer to finish.".into()
                }
                crate::update::UpdateStatus::Failed(e) => format!("Could not update: {e}"),
            };
            let platform = crate::update::platform();
            let can_install = !matches!(platform, crate::update::Platform::Manual(_))
                && crate::update::signing_key().is_some();
            let manual_hint = match (&self.update_status, &platform) {
                (crate::update::UpdateStatus::Available(_), crate::update::Platform::Manual(why)) => {
                    Some((*why).to_string())
                }
                (crate::update::UpdateStatus::Available(_), _) if crate::update::signing_key().is_none() => {
                    Some("This build has no release signing key yet, so it cannot verify updates itself.".to_string())
                }
                _ => None,
            };
            let restart_label = match &self.update_status {
                crate::update::UpdateStatus::ReadyToRestart(_) => Some("Restart now"),
                crate::update::UpdateStatus::InstallerReady(_) => Some("Run installer"),
                _ => None,
            };
            let release_url = match &self.update_status {
                crate::update::UpdateStatus::Available(r) => Some(r.url.clone()),
                _ => None,
            };
            page = page
                .child(div().pt_2().child(widgets::section_label("About", &theme)))
                .child(
                    widgets::card(&theme)
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("{} {}", crate::brand::APP_NAME, crate::update::CURRENT)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    Button::new("check-updates")
                                        .small()
                                        .icon(Icon::new(IconName::RefreshCw))
                                        .label("Check for updates")
                                        .disabled(matches!(
                                            self.update_status,
                                            crate::update::UpdateStatus::Checking
                                                | crate::update::UpdateStatus::Installing
                                        ))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.check_for_updates(true, window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("whats-new").small().label("What's new").on_click(
                                        cx.listener(|this, _, _w, cx| {
                                            this.show_whats_new(crate::whats_new::latest(), cx)
                                        }),
                                    ),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .max_w_full()
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .child(status),
                                )
                                .children(release_url.clone().map(|u| {
                                    Button::new("open-release")
                                        .small()
                                        .label("Release page")
                                        .on_click(cx.listener(move |_, _, _w, cx| cx.open_url(&u)))
                                }))
                                .children(
                                    (release_url.is_some() && can_install).then(|| {
                                        Button::new("update-now")
                                            .small()
                                            .primary()
                                            .icon(Icon::new(IconName::Download))
                                            .label("Update now")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.start_update(window, cx)
                                            }))
                                    }),
                                )
                                .children(restart_label.map(|label| {
                                    Button::new("update-restart")
                                        .small()
                                        .primary()
                                        .label(label)
                                        .on_click(cx.listener(|this, _, _w, cx| this.finish_update(cx)))
                                })),
                        )
                        .children(manual_hint.map(|h| {
                            div().text_xs().text_color(theme.muted_foreground).child(h)
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("Pressing the button sends one anonymous request to GitHub and, if a newer tagged release exists, installs it, but only if its signature and checksum verify. You then choose when to restart."),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("Data folder: {}", data.display())),
                        ),
                )
                .children(self.terminal_command_card(&platform, cx));
        }
        div()
            .id("settings-page")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(page)
    }
}
