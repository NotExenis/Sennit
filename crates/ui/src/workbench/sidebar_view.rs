use super::bars_view::Which;
use super::chat_rename::Part;
use super::chat_tabs::ChatState;
use super::files::file_name;
use super::fs_ops::{DragGhost, DraggedPath};
use super::{FsKind, Screen, SidebarMode, Status, Workbench};
use crate::git::FileState;
use crate::shape;
use crate::shape::Corners as _;
use crate::widgets::{self, dot, file_icon, glyph, icon_button, section_label};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;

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
    /// Clicking the rail icon of the side bar view already showing hides the side bar.
    pub(super) fn rail_hides(&self, mode: SidebarMode) -> bool {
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

    pub(super) fn close_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.agent_view.active {
            self.show_agent_list(false, cx);
        } else {
            self.sidebar_closed = true;
            cx.notify();
        }
    }

    pub(super) fn rail_sidebar(&mut self, mode: SidebarMode, cx: &mut Context<Self>) {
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
        self.sidebar_heading(div().truncate().child(section_label(title, theme)), actions)
    }

    /// The same row with a heading of its own.
    fn sidebar_heading(&self, heading: impl IntoElement, actions: impl IntoElement) -> Div {
        div()
            .flex()
            .items_center()
            .h(px(40.))
            .flex_none()
            .pl_4()
            .pr_2()
            .child(div().flex_1().min_w_0().child(heading))
            .child(actions)
    }

    fn sidebar_chats(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut list = div()
            .id("chat-list")
            .track_scroll(&self.list_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_0p5()
            .px_2()
            .pb_2();
        let project = self.project();
        let (groups, elsewhere) = self.listed_groups();
        if let Some(id) = self.list_reveal {
            let rows = self.listed_ids();
            if let Some(i) = rows.iter().position(|r| *r == id) {
                self.list_scroll.scroll_to_item(i);
            }
        }
        let archived = self.chats.iter().filter(|c| c.archived).count();
        let looking = self.is_looking();
        if groups.is_empty() {
            let text = match (looking, project.is_some()) {
                (true, _) => "Nothing found.",
                _ if self.archive_shown => "Nothing archived here.",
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
            let open = self.is_unfolded(chat.id);
            let fold = (!subs.is_empty()).then_some((subs.len(), open));
            list = list.child(self.chat_row(chat, fold, cx));
            if open {
                for sub in subs {
                    list = list.child(self.chat_row(sub, None, cx));
                }
            }
        }
        let archive = (!looking && (archived > 0 || self.archive_shown)).then(|| {
            let (icon, text) = if self.archive_shown {
                (IconName::ArrowLeft, "Back to the chats".to_string())
            } else {
                (IconName::Archive, format!("Archived ({archived})"))
            };
            Button::new("chat-archive")
                .ghost()
                .small()
                .w_full()
                .icon(Icon::new(icon))
                .label(text)
                .on_click(cx.listener(|this, _, _w, cx| {
                    this.archive_shown = !this.archive_shown;
                    cx.notify();
                }))
        });
        self.list_reveal = None;
        let scope = (elsewhere > 0).then(|| {
            let text = if self.all_chats {
                "Only show this project".to_string()
            } else {
                match elsewhere {
                    1 => "Show 1 chat from elsewhere".to_string(),
                    n => format!("Show {n} chats from elsewhere"),
                }
            };
            Button::new("chat-scope")
                .ghost()
                .small()
                .w_full()
                .label(text)
                .on_click(cx.listener(|this, _, _w, cx| {
                    this.all_chats = !this.all_chats;
                    cx.notify();
                }))
        });
        let foot = (scope.is_some() || archive.is_some()).then(|| {
            div()
                .flex_none()
                .p_2()
                .border_t_1()
                .border_color(theme.border)
                .children(scope)
                .children(archive)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                self.sidebar_header(
                    if self.archive_shown {
                        "Archived chats"
                    } else {
                        "Chats"
                    },
                    div()
                        .flex()
                        .items_center()
                        .child(
                            icon_button("bookmarks", IconName::Bookmark, "Bookmarked messages")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show_bookmarks(window, cx)
                                })),
                        )
                        .child(
                            icon_button("new-chat", IconName::Plus, "New chat").on_click(
                                cx.listener(|this, _, window, cx| this.new_chat(window, cx)),
                            ),
                        ),
                    &theme,
                ),
            )
            .child(
                self.with_list_keys(div(), cx)
                    .px_3()
                    .pb_2()
                    .child(Input::new(&self.search_input).prefix(glyph(IconName::Search, &theme))),
            )
            .children(self.tag_row(cx))
            .child(list)
            .children(foot)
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
        let for_menu = chat.clone();
        let when = crate::chat_times::short(chat.updated_at, crate::usage::now());
        let kept = match (chat.pinned, chat.archived) {
            (true, _) => Some(IconName::Pin),
            (_, true) if !self.archive_shown => Some(IconName::Archive),
            _ => None,
        };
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
            .h(shape::row(if is_sub { 28. } else { 32. }))
            .pl_2p5()
            .pr_1()
            .corners_md()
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
            // Picked with the arrow keys.
            .when(self.list_at == Some(id), |d| {
                d.bg(theme.list_hover)
                    .border_1()
                    .border_color(theme.primary)
            })
            .on_click(cx.listener(move |this, _, window, cx| this.open_found_chat(id, window, cx)))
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
            .children(kept.map(|icon| {
                Icon::new(icon)
                    .with_size(gpui_kit::component::Size::XSmall)
                    .flex_none()
                    .text_color(theme.muted_foreground)
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(chat.title.clone()),
            )
            .children((!chat.tags.is_empty()).then(|| {
                div()
                    .flex_none()
                    .max_w(px(80.))
                    .truncate()
                    .text_xs()
                    .text_color(theme.primary)
                    .child(super::chat_marks::shown_tags(&chat.tags))
            }))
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
            // The time makes room for the buttons while the mouse is here.
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(
                        div()
                            .invisible()
                            .group_hover("chat-row", |s| s.visible())
                            .flex()
                            .child(
                                icon_button(
                                    ("rename", id as usize),
                                    IconName::Pencil,
                                    "Rename chat",
                                )
                                .xsmall()
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.begin_chat_edit(id, Part::Name, window, cx)
                                    },
                                )),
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
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .pr_1()
                            .text_xs()
                            .whitespace_nowrap()
                            .text_color(theme.muted_foreground)
                            .group_hover("chat-row", |s| s.invisible())
                            .child(when),
                    ),
            )
            .context_menu(move |menu, _w, _cx| super::chat_rename::chat_menu(menu, &for_menu, &me))
            .into_any_element()
    }

    fn sidebar_files(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let trash = self.view_remote_trash(window, cx);
        let full_path = match &self.remote {
            Some(r) => format!("{}:{}", r.label(), remote::posix_path(&root)),
            None => root.display().to_string(),
        };
        // Only what is used all the time; what works on one entry is in its right-click menu.
        let name = div()
            .id("explorer-root")
            .truncate()
            .child(section_label(file_name(&root), &theme))
            .tooltip(move |window, cx| Tooltip::new(full_path.clone()).build(window, cx));
        let actions = div()
            .flex()
            .flex_none()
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
                icon_button("t-more", IconName::Ellipsis, "More").dropdown_menu({
                    let target = self.menu_target(&root, true);
                    let me = cx.entity().downgrade();
                    move |menu, _w, _cx| super::context_menu::build_root_menu(menu, &target, &me)
                }),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.sidebar_heading(name, actions))
            .children(self.remote_lost.then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mx_3()
                    .mb_2()
                    .px_3()
                    .py_2()
                    .corners_lg()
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
            .children(trash.map(|p| div().px_3().pb_2().child(p)))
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
            let color = self.settings.bool("file_icon_colors");
            let color = color
                .then(|| crate::widgets::file_icon_color(&e.name, theme))
                .flatten();
            color.unwrap_or(theme.muted_foreground)
        };
        div()
            .id(SharedString::from(e.path.to_string_lossy().into_owned()))
            .w_full()
            .h(shape::row(ROW_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .pl(px(6. + depth as f32 * 14.))
            .pr_2()
            .corners_md()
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
        window: &mut Window,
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
        let pane_on = self.pane_visible(window);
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
        let width = f32::from(window.viewport_size().width);
        // Half-width windows keep the search box; the shortcut and long labels give way.
        let show_shortcut = width >= 1200.;
        let compact = width < 1100.;
        let left = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_none()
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
        // The search box gives way first: a fixed 320px plus Disconnect cannot fit a half-width window.
        let palette = div()
            .id("palette-trigger")
            .w(px(320.))
            .max_w(px(320.))
            .min_w(px(36.))
            .h(px(24.))
            .flex_shrink_1()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .corners_md()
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
            .child(div().flex_none().child(glyph(IconName::Search, &theme)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child("Search or run a command"),
            )
            .when(show_shortcut, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .px_1p5()
                        .corners_sm()
                        .border_1()
                        .border_color(theme.border)
                        .child(if cfg!(target_os = "macos") {
                            "⌘⇧P"
                        } else {
                            "Ctrl+Shift+P"
                        }),
                )
            });
        let right = div()
            .flex_1()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_end()
            .gap_1()
            .children(self.remote.as_ref().map(|r| {
                Button::new("disconnect")
                    .ghost()
                    .small()
                    .max_w(px(200.))
                    .icon(Icon::new(IconName::Unplug).text_color(theme.success))
                    .when(!compact, |b| b.label(format!("Disconnect {}", r.label())))
                    .tooltip(format!(
                        "Disconnect from {} and return to local files",
                        r.label()
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.disconnect_remote(window, cx)))
            }))
            .child(self.view_switch(cx))
            .child(
                Button::new("allow-edits")
                    .ghost()
                    .small()
                    .when(!compact, |b| {
                        b.label(if self.allow_edits {
                            "Agent edits on"
                        } else {
                            "Agent edits off"
                        })
                    })
                    .icon(Icon::new(IconName::Pencil).text_color(edits_color))
                    .tooltip("In Edit mode: let the agent change files without asking")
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
                icon_button("toggle-pane", IconName::Frame, "Toggle the program pane")
                    .selected(pane_on)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_pane(window, cx))),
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
            let color = self.account_colors.get(id).map(|c| c.of(&theme));
            let usage = eff
                .as_ref()
                .map(|e| e.label())
                .filter(|l| !l.is_empty())
                .map(|l| format!("  ·  {l}"));
            let text = div()
                .flex()
                .child(
                    div()
                        .flex_none()
                        .when_some(color, |d, c| d.text_color(c))
                        .child(name.clone()),
                )
                .children(usage);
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
            let mut s = match &g.rebasing {
                Some(r) => format!("⎇ {} (rebasing)", r.branch),
                None => format!("⎇ {}", g.branch),
            };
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
        let bar = self.bars.status.clone();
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
            .children(bar.shows("accounts").then(|| {
                item("status-accounts")
                    .on_click(cx.listener(|this, _, _w, cx| {
                        this.screen = Screen::Accounts;
                        cx.notify();
                    }))
                    .child(dot(health))
                    .child(format!("{ready}/{total} accounts ready"))
            }))
            .children(selected.filter(|_| bar.shows("usage")).map(|(text, tip)| {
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
            .children(branch.filter(|_| bar.shows("git")).map(|b| item("status-git").child(b)))
            .children(self.view_blame(cx))
            .child(div().flex_1())
            .children({
                let (errors, warnings) = self.problem_counts();
                (errors + warnings > 0 && bar.shows("problems")).then(|| {
                    item("status-problems")
                        .on_click(cx.listener(|this, _, window, cx| this.show_problems(window, cx)))
                        .when(errors > 0, |d| d.text_color(theme.danger))
                        .child(format!("{errors} errors  ·  {warnings} warnings"))
                })
            })
            .children(self.lsp_status().filter(|_| bar.shows("lsp")).map(|(text, bad)| {
                let text = SharedString::from(text);
                item("status-lsp")
                    .max_w(px(360.))
                    .when(bad, |d| d.text_color(theme.warning))
                    .tooltip({
                        let text = text.clone();
                        move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(text.clone())
                                .build(window, cx)
                        }
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        let Some(t) = this.tabs.get(this.active) else {
                            return;
                        };
                        let lang = crate::workspace::language_name(&t.path);
                        this.show_server_for(lang, window, cx)
                    }))
                    .child(div().min_w_0().truncate().child(text))
            }))
            .children(indent.filter(|_| bar.shows("indent")))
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
            .children(
                file.filter(|_| bar.shows("file"))
                    .map(|f| div().px_2().truncate().child(f)),
            )
            .context_menu(self.bar_menu(Which::Status, cx))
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
