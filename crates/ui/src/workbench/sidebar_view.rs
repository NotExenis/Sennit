use super::chat_tabs::ChatState;
use super::files::file_name;
use super::fs_ops::{DragGhost, DraggedPath};
use super::{FsKind, Screen, SidebarMode, Status, Workbench};
use crate::git::FileState;
use crate::widgets::{self, dot, file_icon, glyph, icon_button, rail_button, section_label};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;

const RAIL_WIDTH: f32 = 52.;
const ROW_HEIGHT: f32 = 26.;

/// One visible row of the file tree.
#[derive(Clone)]
pub(crate) struct TreeRow {
    pub path: std::path::PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
}

impl Workbench {
    /// The narrow icon strip on the far left: sidebar modes on top, pages below.
    pub(crate) fn view_rail(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let on_bench = self.screen == Screen::Workbench;
        let mode = |this: &Self, m: SidebarMode| on_bench && this.rail_shows(m);
        let files = mode(self, SidebarMode::Files);
        let search = mode(self, SidebarMode::Search);
        let chats = mode(self, SidebarMode::Chats);
        let git = mode(self, SidebarMode::Git);
        let skills = self.screen == Screen::Skills;
        let accounts = self.screen == Screen::Accounts;
        let hosts = self.screen == Screen::Hosts;
        let settings = self.screen == Screen::Settings;
        let exts = self.screen == Screen::Extensions;
        let attempts = self.screen == Screen::Attempts;

        div()
            .w(px(RAIL_WIDTH))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_3()
            .bg(theme.title_bar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(rail_button(
                "rail-files",
                IconName::Files,
                "Explorer",
                files,
                &theme,
                cx.listener(|this, _, _w, cx| this.rail_sidebar(SidebarMode::Files, cx)),
            ))
            .child(rail_button(
                "rail-search",
                IconName::Search,
                "Search",
                search,
                &theme,
                cx.listener(|this, _, _w, cx| this.rail_sidebar(SidebarMode::Search, cx)),
            ))
            .child(rail_button(
                "rail-git",
                IconName::GitBranch,
                "Source Control",
                git,
                &theme,
                cx.listener(|this, _, window, cx| {
                    if this.rail_hides(SidebarMode::Git) {
                        this.close_sidebar(cx);
                    } else {
                        this.show_source_control(window, cx);
                    }
                }),
            ))
            .child(rail_button(
                "rail-chats",
                IconName::MessageSquare,
                "Chats",
                chats,
                &theme,
                cx.listener(|this, _, _w, cx| this.rail_sidebar(SidebarMode::Chats, cx)),
            ))
            .child(rail_button(
                "rail-attempts",
                IconName::Columns2,
                "Attempts: one task, several accounts",
                attempts,
                &theme,
                cx.listener(|this, _, window, cx| {
                    if this.screen == Screen::Attempts {
                        this.screen = Screen::Workbench;
                        cx.notify();
                    } else {
                        this.open_attempts(window, cx);
                    }
                }),
            ))
            .child(rail_button(
                "rail-assistant",
                IconName::Bot,
                "Assistant on your screen: talk to it, it does the work",
                self.assistant.shown(),
                &theme,
                cx.listener(|this, _, window, cx| this.toggle_assistant(window, cx)),
            ))
            .child(div().flex_1())
            .child(rail_button(
                "rail-hosts",
                IconName::Globe,
                "Remote hosts",
                hosts,
                &theme,
                cx.listener(|this, _, _w, cx| {
                    this.screen = if this.screen == Screen::Hosts {
                        Screen::Workbench
                    } else {
                        Screen::Hosts
                    };
                    cx.notify();
                }),
            ))
            .child(rail_button(
                "rail-skills",
                IconName::Wand,
                "Skills",
                skills,
                &theme,
                cx.listener(|this, _, window, cx| {
                    if this.screen == Screen::Skills {
                        this.screen = Screen::Workbench;
                        cx.notify();
                    } else {
                        this.open_skills(window, cx);
                    }
                }),
            ))
            .child(rail_button(
                "rail-extensions",
                IconName::Puzzle,
                "Extensions",
                exts,
                &theme,
                cx.listener(|this, _, _w, cx| {
                    this.screen = if this.screen == Screen::Extensions {
                        Screen::Workbench
                    } else {
                        Screen::Extensions
                    };
                    cx.notify();
                }),
            ))
            .child(rail_button(
                "rail-settings",
                IconName::Settings,
                "Settings",
                settings,
                &theme,
                cx.listener(|this, _, _w, cx| {
                    this.screen = if this.screen == Screen::Settings {
                        Screen::Workbench
                    } else {
                        Screen::Settings
                    };
                    cx.notify();
                }),
            ))
            .child(rail_button(
                "rail-accounts",
                IconName::CircleUser,
                "Accounts",
                accounts,
                &theme,
                cx.listener(|this, _, _w, cx| {
                    this.screen = if this.screen == Screen::Accounts {
                        Screen::Workbench
                    } else {
                        Screen::Accounts
                    };
                    cx.notify();
                }),
            ))
    }

    /// Clicking the rail icon of the side bar view already showing hides the side bar.
    fn rail_hides(&self, mode: SidebarMode) -> bool {
        self.screen == Screen::Workbench && self.rail_shows(mode)
    }

    /// Whether this side bar view is open, in the editor or the Agent view.
    pub(super) fn rail_shows(&self, mode: SidebarMode) -> bool {
        let shown = if self.agent_view.active {
            self.agent_view.list
        } else {
            self.sidebar_shown()
        };
        shown && self.sidebar == mode
    }

    fn close_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.agent_view.active {
            self.show_agent_list(false, cx);
        } else {
            self.sidebar_closed = true;
            cx.notify();
        }
    }

    fn rail_sidebar(&mut self, mode: SidebarMode, cx: &mut Context<Self>) {
        if self.rail_hides(mode) {
            self.close_sidebar(cx);
        } else {
            self.show_sidebar(mode, cx);
        }
    }

    pub(crate) fn view_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let body = match self.sidebar {
            SidebarMode::Files => self.sidebar_files(window, cx).into_any_element(),
            SidebarMode::Chats => self.sidebar_chats(window, cx).into_any_element(),
            SidebarMode::Search => self.sidebar_search(window, cx).into_any_element(),
            SidebarMode::Git => self.sidebar_git(cx).into_any_element(),
        };
        // Its size comes from the dock it sits in (see `docking.rs`).
        self.panel_edge(
            div().size_full().flex().flex_col(),
            crate::layout::Panel::Sidebar,
        )
        .bg(theme.sidebar)
        .text_color(theme.sidebar_foreground)
        .border_color(theme.sidebar_border)
        .child(div().flex_1().min_h_0().child(body))
    }

    /// Heading row of a sidebar section with room for icon actions on the right.
    fn sidebar_header(
        &self,
        title: impl Into<SharedString>,
        actions: impl IntoElement,
        theme: &Theme,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .h(px(40.))
            .flex_none()
            .pl_4()
            .pr_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(section_label(title, theme)),
            )
            .child(actions)
    }

    fn sidebar_chats(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut list = div()
            .id("chat-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_0p5()
            .px_2()
            .pb_2();
        let project = self.project();
        let groups = super::subagents::grouped(&self.chats);
        let total = groups.len();
        let here: Vec<_> = groups
            .into_iter()
            .filter(|(c, _)| super::project::listed(c.folder.as_deref(), project.as_deref()))
            .collect();
        let elsewhere = total - here.len();
        let groups = if self.all_chats {
            super::subagents::grouped(&self.chats)
        } else {
            here
        };
        // While searching everything found is unfolded.
        let searching = !self.search_input.read(cx).value().trim().is_empty();
        if groups.is_empty() {
            let text = match (searching, project.is_some()) {
                (true, _) => "Nothing found.",
                (false, true) => "No chats in this project yet.",
                (false, false) => "No conversations yet.",
            };
            list = list.child(
                div()
                    .p_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(text),
            );
        }
        for (chat, subs) in groups {
            let open = searching || self.open_groups.contains(&chat.id);
            let fold = (!subs.is_empty()).then_some((subs.len(), open));
            list = list.child(self.chat_row(chat, fold, cx));
            if open {
                for sub in subs {
                    list = list.child(self.chat_row(sub, None, cx));
                }
            }
        }
        let scope = (elsewhere > 0).then(|| {
            let text = if self.all_chats {
                "Only show this project".to_string()
            } else {
                match elsewhere {
                    1 => "Show 1 chat from elsewhere".to_string(),
                    n => format!("Show {n} chats from elsewhere"),
                }
            };
            div()
                .flex_none()
                .p_2()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    Button::new("chat-scope")
                        .ghost()
                        .small()
                        .w_full()
                        .label(text)
                        .on_click(cx.listener(|this, _, _w, cx| {
                            this.all_chats = !this.all_chats;
                            cx.notify();
                        })),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                self.sidebar_header(
                    "Chats",
                    div().flex().items_center().child(
                        icon_button("new-chat", IconName::Plus, "New chat")
                            .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
                    ),
                    &theme,
                ),
            )
            .child(
                div()
                    .px_3()
                    .pb_2()
                    .child(Input::new(&self.search_input).prefix(glyph(IconName::Search, &theme))),
            )
            .child(list)
            .children(scope)
    }

    /// One chat in the list. `fold`: how many subagent chats it holds, and whether they show.
    fn chat_row(
        &self,
        chat: &store::Chat,
        fold: Option<(usize, bool)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = chat.id;
        if let Some(row) = self.view_chat_rename(chat, cx) {
            return row;
        }
        let me = cx.entity().downgrade();
        let selected = self.current == Some(id) && self.screen == Screen::Workbench;
        let working = self.working_subagents(Some(id));
        let is_sub = chat.parent.is_some();
        // Chats of other projects say which one they are from.
        let from = chat
            .folder
            .as_deref()
            .filter(|f| !is_sub && self.project().as_deref() != Some(*f))
            .map(super::project::label);
        div()
            .id(("chat", id as usize))
            .group("chat-row")
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(if is_sub { 28. } else { 32. }))
            .pl_2p5()
            .pr_1()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .when(is_sub, |d| d.ml_4())
            .when(selected, |d| {
                d.bg(theme.list_active).text_color(theme.foreground)
            })
            .when(!selected, |d| {
                d.text_color(theme.muted_foreground)
                    .hover(|d| d.bg(theme.list_hover).text_color(theme.foreground))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.select_chat(id, window, cx)))
            .children(fold.map(|(_, open)| {
                let (icon, tip) = if open {
                    (IconName::ChevronDown, "Hide subagents")
                } else {
                    (IconName::ChevronRight, "Show subagents")
                };
                icon_button(("fold", id as usize), icon, tip)
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _w, cx| {
                        cx.stop_propagation();
                        if !this.open_groups.remove(&id) {
                            this.open_groups.insert(id);
                        }
                        cx.notify();
                    }))
            }))
            // Subagents keep the mark's place when they are done, so the names stay aligned.
            .children(
                self.chat_mark(Some(id), &theme)
                    .or_else(|| is_sub.then(|| div().flex_none().w(px(12.)).into_any_element())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(chat.title.clone()),
            )
            // With the room of the Agent view the mark is also said in words.
            .children(
                self.agent_view
                    .active
                    .then(|| self.chat_state(id))
                    .and_then(|state| {
                        let (word, color) = match state {
                            ChatState::Idle => return None,
                            ChatState::Working => ("Working", theme.muted_foreground),
                            ChatState::Asking => ("Needs you", theme.warning),
                            ChatState::Unread => ("Done", theme.success),
                        };
                        Some(div().flex_none().text_xs().text_color(color).child(word))
                    }),
            )
            .children(from.map(|name| {
                div()
                    .flex_none()
                    .max_w(px(90.))
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(name)
            }))
            .children(fold.map(|(n, _)| {
                // "2/5" while some still work, else how many there are.
                let count = if working > 0 {
                    format!("{}/{n}", n.saturating_sub(working))
                } else {
                    n.to_string()
                };
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(count)
            }))
            .child(
                div()
                    .invisible()
                    .group_hover("chat-row", |s| s.visible())
                    .flex()
                    .child(
                        icon_button(("rename", id as usize), IconName::Pencil, "Rename chat")
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.begin_chat_rename(id, window, cx)
                            })),
                    )
                    .child(
                        icon_button(("del", id as usize), IconName::Trash, "Delete chat")
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.delete_chat(id, window, cx)
                            })),
                    ),
            )
            .context_menu(move |menu, _w, _cx| super::chat_rename::chat_menu(menu, id, &me))
            .into_any_element()
    }

    fn sidebar_files(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(root) = self.workspace.clone() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.sidebar_header("Explorer", div(), &theme))
                .child(
                    widgets::empty_state(
                        IconName::FolderOpen,
                        "No folder open",
                        "Open a project folder to browse and edit its files.",
                        &theme,
                    )
                    .child(
                        Button::new("open-folder-side")
                            .primary()
                            .small()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label("Open folder")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_folder(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("clone-from-explorer")
                            .small()
                            .icon(Icon::new(IconName::CloudDownload))
                            .label("Clone repository")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.scm_open_clone(window, cx)),
                            ),
                    )
                    .when(!self.recent.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .pt_4()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .px_2()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.muted_foreground)
                                        .child("RECENT"),
                                )
                                .child(self.view_recent_list("side", 8, cx)),
                        )
                    }),
                )
                .into_any_element();
        };
        let mut flat = Vec::new();
        self.flatten_tree(&root, 0, &mut flat);
        let row_count = flat.len();
        self.tree_flat = flat;
        let prompt = self.view_fs_prompt(cx);
        let actions = div()
            .flex()
            .items_center()
            .child(
                icon_button("t-newfile", IconName::FilePlus, "New file").on_click(
                    cx.listener(|this, _, window, cx| this.begin_fs(FsKind::NewFile, window, cx)),
                ),
            )
            .child(
                icon_button("t-newdir", IconName::FolderPlus, "New folder").on_click(
                    cx.listener(|this, _, window, cx| this.begin_fs(FsKind::NewFolder, window, cx)),
                ),
            )
            .child(
                icon_button("t-rename", IconName::Pencil, "Rename selected").on_click(
                    cx.listener(|this, _, window, cx| this.begin_fs(FsKind::Rename, window, cx)),
                ),
            )
            .child(
                icon_button(
                    "t-delete",
                    IconName::Trash,
                    if self.remote.is_some() {
                        "Delete selected on the server"
                    } else {
                        "Move selected to trash"
                    },
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.begin_fs(FsKind::Delete, window, cx)),
                ),
            );
        let full_path = match &self.remote {
            Some(r) => format!("{}:{}", r.label(), remote::posix_path(&root)),
            None => root.display().to_string(),
        };
        let nav = div()
            .flex()
            .flex_none()
            .items_center()
            .pl_4()
            .pr_2()
            .pb_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(full_path),
            )
            .child(
                icon_button("t-up", IconName::FolderUp, "Go up one folder")
                    .on_click(cx.listener(|this, _, window, cx| this.workspace_up(window, cx))),
            )
            .child(
                icon_button(
                    "t-root",
                    IconName::FolderOpen,
                    "Open selected folder as root",
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_selected_as_root(window, cx)),
                ),
            )
            .child(
                icon_button("t-refresh", IconName::RefreshCw, "Refresh")
                    .on_click(cx.listener(|this, _, window, cx| this.refresh_tree(window, cx))),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.sidebar_header(file_name(&root), actions, &theme))
            .child(nav)
            .children(self.remote_lost.then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mx_3()
                    .mb_2()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.warning)
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.warning)
                            .child("Connection lost."),
                    )
                    .child(
                        Button::new("reconnect")
                            .xsmall()
                            .primary()
                            .label("Reconnect")
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.reconnect_remote(window, cx)
                                }),
                            ),
                    )
            }))
            .children(prompt.map(|p| div().px_3().pb_2().child(p)))
            .child(
                div()
                    .id("file-tree")
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pb_2()
                    .child(
                        uniform_list(
                            "tree-rows",
                            row_count,
                            cx.processor(|this, range: std::ops::Range<usize>, _w, cx| {
                                let rows: Vec<TreeRow> = this
                                    .tree_flat
                                    .get(range)
                                    .map(<[TreeRow]>::to_vec)
                                    .unwrap_or_default();
                                rows.iter()
                                    .map(|r| this.tree_row(r, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.tree_scroll),
                    )
                    // Dropping on empty space moves into the root folder.
                    .on_drop(cx.listener({
                        let root = root.clone();
                        move |this, d: &DraggedPath, window, cx| {
                            this.move_into(d.path.clone(), root.clone(), window, cx)
                        }
                    }))
                    // Right-click on empty space: the menu of the root folder.
                    .context_menu({
                        let target = self.menu_target(&root, true);
                        let me = cx.entity().downgrade();
                        move |menu, _w, _cx| super::context_menu::build_menu(menu, &target, &me)
                    }),
            )
            .into_any_element()
    }

    /// The visible rows (expanded folders included), as plain data. Elements are only built
    /// for the rows on screen (`tree_row`), so a big tree costs nothing per click.
    fn flatten_tree(&self, dir: &Path, depth: usize, out: &mut Vec<TreeRow>) {
        let Some(entries) = self.tree_entries(dir) else {
            return;
        };
        for e in entries {
            out.push(TreeRow {
                path: e.path.clone(),
                name: e.name.clone(),
                is_dir: e.is_dir,
                depth,
            });
            if e.is_dir && self.expanded.contains(&e.path) {
                self.flatten_tree(&e.path, depth + 1, out);
            }
        }
    }

    /// The element of one tree row.
    fn tree_row(&self, e: &TreeRow, cx: &mut Context<Self>) -> AnyElement {
        let depth = e.depth;
        let theme = cx.theme();
        let active = self.tabs.get(self.active).map(|t| t.path.as_path());
        let is_active = active == Some(e.path.as_path());
        let is_selected = self.tree_selected.as_deref() == Some(e.path.as_path());
        let open = e.is_dir && self.expanded.contains(&e.path);
        let path = e.path.clone();
        let is_dir = e.is_dir;
        let drag_path = e.path.clone();
        let middle_path = e.path.clone();
        let drag_name = e.name.clone();
        let theme_drop = theme.list_active;
        // Dropping on a file means "next to it": into its folder.
        let drop_dir = if is_dir {
            e.path.clone()
        } else {
            e.path.parent().map(Path::to_path_buf).unwrap_or_default()
        };
        let git_state = self.git.as_ref().and_then(|g| g.state_of(&e.path));
        let git_dir_dirty = is_dir
            && git_state.is_none()
            && self
                .git
                .as_ref()
                .is_some_and(|g| g.dir_has_changes(&e.path));
        let git_color = git_state.map(|s| match s {
            FileState::Modified => theme.warning,
            FileState::Added | FileState::Untracked => theme.success,
            FileState::Deleted | FileState::Conflicted => theme.danger,
        });
        let menu_target = self.menu_target(&e.path, e.is_dir);
        let me = cx.entity().downgrade();
        let me_select = me.clone();
        let select_path = e.path.clone();
        let lead: AnyElement = if is_dir {
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .with_size(Size::XSmall)
            .text_color(theme.muted_foreground)
            .into_any_element()
        } else {
            div().w(px(12.)).into_any_element()
        };
        let kind = if is_dir {
            if open {
                IconName::FolderOpen
            } else {
                IconName::Folder
            }
        } else {
            file_icon(&e.name)
        };
        let kind_color = if is_dir {
            theme.primary.opacity(0.85)
        } else {
            theme.muted_foreground
        };
        div()
            .id(SharedString::from(e.path.to_string_lossy().into_owned()))
            .w_full()
            .h(px(ROW_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .pl(px(6. + depth as f32 * 14.))
            .pr_2()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .when(is_active, |d| {
                d.bg(theme.list_active).text_color(theme.foreground)
            })
            .when(!is_active, |d| {
                d.text_color(theme.sidebar_foreground)
                    .hover(|d| d.bg(theme.list_hover))
            })
            .when(is_selected && !is_active, |d| d.bg(theme.list_hover))
            .on_drag(DraggedPath { path: drag_path }, move |_, grab, _, cx| {
                cx.new(|_| DragGhost {
                    name: drag_name.clone(),
                    grab,
                })
            })
            .drag_over::<DraggedPath>(move |d, _, _, _| d.bg(theme_drop))
            .on_drop(cx.listener(move |this, d: &DraggedPath, window, cx| {
                this.move_into(d.path.clone(), drop_dir.clone(), window, cx)
            }))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.tree_selected = Some(path.clone());
                let double = ev.click_count() >= 2;
                if is_dir {
                    // The second click of a double click must not undo the first.
                    if !double {
                        this.toggle_dir(path.clone(), window, cx);
                    }
                } else if double {
                    this.open_file(path.clone(), window, cx);
                } else {
                    this.open_preview(path.clone(), window, cx);
                }
            }))
            // Middle click opens a file in a tab that stays (not a preview); on a folder it
            // opens a terminal there.
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.tree_selected = Some(middle_path.clone());
                    if is_dir {
                        this.open_terminal_at(&middle_path, window, cx);
                    } else {
                        this.open_file(middle_path.clone(), window, cx);
                    }
                }),
            )
            .child(lead)
            .child(
                Icon::new(kind)
                    .with_size(Size::Small)
                    .text_color(kind_color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when_some(git_color, |d, c| d.text_color(c))
                    .child(e.name.clone()),
            )
            .children(
                git_state
                    .zip(git_color)
                    .map(|(s, c)| div().flex_none().text_xs().text_color(c).child(s.letter())),
            )
            .children(git_dir_dirty.then(|| {
                div()
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(theme.warning.opacity(0.8))
            }))
            // Right-click selects the row, then the menu opens.
            .capture_any_mouse_down(move |ev, _w, cx| {
                if ev.button == MouseButton::Right {
                    let p = select_path.clone();
                    me_select
                        .update(cx, |this, cx| {
                            this.tree_selected = Some(p);
                            cx.notify();
                        })
                        .ok();
                }
            })
            .context_menu(move |menu, _w, _cx| {
                super::context_menu::build_menu(menu, &menu_target, &me)
            })
            .into_any_element()
    }

    /// The window's own title bar (client-side decorations): app name and workspace on
    /// the left, the command palette in the middle, toggles on the right, and the
    /// window controls at the far end. Dragging and double-click maximize come from
    /// `TitleBar`.
    pub(crate) fn view_titlebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let title = self
            .workspace
            .as_deref()
            .map(file_name)
            .map(|n| match &self.remote {
                Some(r) => format!("{} · {n}", r.label()),
                None => n,
            })
            .unwrap_or_else(|| "No folder open".into());
        let terminal_on = self.show_terminal && self.terminal.is_some();
        let side_open = if self.agent_view.active {
            self.agent_view.changes
        } else {
            self.chat_visible()
        };
        let edits_color = if self.allow_edits {
            theme.success
        } else {
            theme.muted_foreground
        };
        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .pr_2()
                    .child(img(crate::brand::logo()).size(px(18.)))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::brand::APP_NAME),
                    ),
            )
            .child(self.project_menus(title, cx));
        let palette = div()
            .id("palette-trigger")
            .w(px(320.))
            .h(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .text_xs()
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(|d| d.border_color(theme.input))
            // A press here is a click, never the start of a window drag.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)))
            .child(glyph(IconName::Search, &theme))
            .child(div().flex_1().child("Search or run a command"))
            .child(
                div()
                    .text_xs()
                    .px_1p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(theme.border)
                    .child(if cfg!(target_os = "macos") {
                        "⌘⇧P"
                    } else {
                        "Ctrl+Shift+P"
                    }),
            );
        let right = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_end()
            .gap_1()
            .children(self.remote.as_ref().map(|r| {
                Button::new("disconnect")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Unplug).text_color(theme.success))
                    .label(format!("Disconnect {}", r.label()))
                    .tooltip("Close the ssh connection and return to local files")
                    .on_click(cx.listener(|this, _, window, cx| this.disconnect_remote(window, cx)))
            }))
            .child(self.view_switch(cx))
            .child(
                Button::new("allow-edits")
                    .ghost()
                    .small()
                    .label(if self.allow_edits {
                        "Agent edits on"
                    } else {
                        "Agent edits off"
                    })
                    .icon(Icon::new(IconName::Pencil).text_color(edits_color))
                    .tooltip("Let the agent edit files in the workspace")
                    .on_click(cx.listener(|this, _, _w, cx| {
                        this.toggle_edits(cx);
                    })),
            )
            .child(
                icon_button("toggle-terminal", IconName::SquareTerminal, "Terminal")
                    .selected(terminal_on)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx))),
            )
            .child(
                icon_button(
                    "toggle-chat",
                    if side_open {
                        IconName::PanelRightClose
                    } else {
                        IconName::PanelRightOpen
                    },
                    if self.agent_view.active {
                        "Toggle the changes"
                    } else {
                        "Toggle chat panel"
                    },
                )
                .selected(side_open)
                .on_click(cx.listener(|this, _, _w, cx| this.toggle_chat_pane(cx))),
            );
        // The close button must honor the unsaved-changes guard (the default would
        // remove the window straight away).
        TitleBar::new()
            .on_close_window(cx.listener(|this, _, window, cx| {
                if this.should_close(cx) {
                    this.save_session(window, cx);
                    window.remove_window();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .gap_3()
                    .pr_2()
                    .child(left)
                    .child(palette)
                    .child(right),
            )
    }

    /// A thin bar along the bottom: account health on the left, file info on the right.
    pub(crate) fn view_statusbar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let radii = window_corner_radii(window, cx);
        let ready = self
            .accounts
            .iter()
            .filter(|r| r.status == Status::Ready)
            .count();
        let total = self.accounts.len();
        let health = if total == 0 || ready == 0 {
            theme.warning
        } else {
            theme.success
        };
        let now = crate::usage::now();
        let selected = self.selected.and_then(|id| {
            let name = &self
                .accounts
                .iter()
                .find(|r| r.account.id == id)?
                .account
                .name;
            let eff = self.status_label(id, now);
            let text = match &eff {
                Some(e) => format!("{name}  ·  {}", e.label()),
                None => name.clone(),
            };
            let tip = eff.map(|e| format!("{name}\n{}", e.details()));
            Some((text, tip))
        });
        // The open file, unless the Agent view is there instead of it.
        let shown_tab = self
            .tabs
            .get(self.active)
            .filter(|_| !self.agent_view.active);
        let file = shown_tab.map(|t| {
            let rel = self
                .workspace
                .as_deref()
                .and_then(|w| t.path.strip_prefix(w).ok())
                .unwrap_or(&t.path)
                .display()
                .to_string();
            match &t.image {
                Some(f) => format!("{rel}  ·  {}", f.summary()),
                None => format!("{rel}  ·  {}", crate::workspace::language_name(&t.path)),
            }
        });
        // Files not stored as plain UTF-8 say so; a click saves them as UTF-8 from then on.
        let encoding = shown_tab
            .filter(|t| t.image.is_none() && t.encoding != crate::encoding::Encoding::Utf8)
            .map(|t| t.encoding.label());
        // How the active file is indented; the menu changes it for this tab.
        let indent = shown_tab
            .filter(|t| t.image.is_none())
            .map(|t| indent_menu(t.applied.hard_tabs, t.applied.tab_size, cx));
        let branch = self.git.as_ref().map(|g| {
            let mut s = format!("⎇ {}", g.branch);
            if g.ahead > 0 {
                s.push_str(&format!(" ↑{}", g.ahead));
            }
            if g.behind > 0 {
                s.push_str(&format!(" ↓{}", g.behind));
            }
            match g.change_count() {
                0 => {}
                1 => s.push_str("  ·  1 change"),
                n => s.push_str(&format!("  ·  {n} changes")),
            }
            s
        });
        let item = |id: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .h_full()
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover).text_color(theme.foreground))
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .h(px(24.))
            .px_1()
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .bg(theme.title_bar)
            .border_t_1()
            .border_color(theme.sidebar_border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                item("status-accounts")
                    .on_click(cx.listener(|this, _, _w, cx| {
                        this.screen = Screen::Accounts;
                        cx.notify();
                    }))
                    .child(dot(health))
                    .child(format!("{ready}/{total} accounts ready")),
            )
            .children(selected.map(|(text, tip)| {
                div()
                    .id("status-usage")
                    .px_2()
                    .min_w_0()
                    .truncate()
                    .when_some(tip, |d, tip| {
                        let tip = SharedString::from(tip);
                        d.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                .build(window, cx)
                        })
                    })
                    .child(text)
            }))
            .children(match &self.update_status {
                crate::update::UpdateStatus::Available(r) => {
                    let url = r.url.clone();
                    Some(
                        item("status-update")
                            .on_click(cx.listener(move |_, _, _w, cx| cx.open_url(&url)))
                            .text_color(theme.primary)
                            .child(format!("Update available: {}", r.version)),
                    )
                }
                _ => None,
            })
            .children(branch.map(|b| item("status-git").child(b)))
            .child(div().flex_1())
            .children({
                let (errors, warnings) = self.problem_counts();
                (errors + warnings > 0).then(|| {
                    item("status-problems")
                        .on_click(cx.listener(|this, _, window, cx| this.show_problems(window, cx)))
                        .when(errors > 0, |d| d.text_color(theme.danger))
                        .child(format!("{errors} errors  ·  {warnings} warnings"))
                })
            })
            .children(self.lsp_status().map(|(text, bad)| {
                div()
                    .px_2()
                    .max_w(px(360.))
                    .truncate()
                    .when(bad, |d| d.text_color(theme.warning))
                    .child(text)
            }))
            .children(indent)
            .children(encoding.map(|label| {
                let active = self.active;
                item("status-encoding")
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(
                            "This file is not stored as plain UTF-8. Click to save it as UTF-8 from now on.",
                        )
                        .build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _w, cx| this.convert_to_utf8(active, cx)))
                    .child(label)
            }))
            .children(file.map(|f| div().px_2().truncate().child(f)))
    }
}

/// The status bar's "Spaces: 4", with a menu to pick something else.
fn indent_menu(tabs: bool, width: usize, cx: &mut Context<Workbench>) -> impl IntoElement {
    let label =
        |tabs: bool, width: usize| format!("{}: {width}", if tabs { "Tabs" } else { "Spaces" });
    let me = cx.entity().downgrade();
    Button::new("status-indent")
        .ghost()
        .xsmall()
        .label(label(tabs, width))
        .text_color(cx.theme().muted_foreground)
        .tooltip("How this file is indented. Click to change it.")
        .dropdown_menu(move |menu, _w, _cx| {
            [
                (false, 2),
                (false, 4),
                (false, 8),
                (true, 2),
                (true, 4),
                (true, 8),
            ]
            .into_iter()
            .fold(menu, |menu, (t, w)| {
                let me = me.clone();
                menu.item(
                    PopupMenuItem::new(label(t, w))
                        .checked((t, w) == (tabs, width))
                        .on_click(move |_, window, cx| {
                            me.update(cx, |this, cx| this.set_indent(t, w, window, cx))
                                .ok();
                        }),
                )
            })
        })
}
