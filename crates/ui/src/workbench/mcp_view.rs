//! MCP servers: the list in Settings > Chat and agent, and the config file Claude runs with.
use super::panes::servers::{is_reserved, unreserved};
use super::Workbench;
use crate::shape::Corners as _;
use crate::widgets;
use agents::mcp::{self, McpServer, Transport};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::*;
use gpui_kit::*;
use std::path::PathBuf;
use store::Db;

const SETTING: &str = "mcp_servers";
const KINDS: [&str; 3] = ["Command (stdio)", "HTTP", "SSE"];

/// The server list and the add/edit form.
pub(crate) struct McpState {
    pub servers: Vec<McpServer>,
    /// Where the Claude config is written.
    pub config_path: PathBuf,
    /// Index into `KINDS`.
    kind: usize,
    name: Entity<InputState>,
    target: Entity<InputState>,
    pairs: Entity<TextareaState>,
    /// The server being edited (its old name), if any.
    editing: Option<String>,
    notice: String,
    /// Servers found in other programs' configs, from the last scan (`None` = not scanned).
    found: Option<Vec<mcp::discover::Found>>,
    scanning: bool,
}

impl McpState {
    pub fn new(db: &Db, root: &std::path::Path, window: &mut Window, cx: &mut App) -> Self {
        let servers = db
            .get_setting(SETTING)
            .ok()
            .flatten()
            .map(|t| mcp::from_json(&t))
            .unwrap_or_default();
        let state = Self {
            servers,
            config_path: root.join("mcp").join("claude.json"),
            kind: 0,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Name, e.g. github")),
            target: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Command line (npx -y some-server) or the server's URL")
            }),
            pairs: cx.new(|cx| {
                TextareaState::new(window, cx).auto_grow(2, 6).placeholder(
                    "Optional: environment as KEY=value (command) or headers as Name: value (HTTP), one per line",
                )
            }),
            editing: None,
            notice: String::new(),
            found: None,
            scanning: false,
        };
        state.write_config(cx);
        state
    }

    /// The config file to pass to Claude, if any server is on.
    pub fn claude_config(&self) -> Option<PathBuf> {
        self.servers
            .iter()
            .any(|s| s.enabled)
            .then(|| self.config_path.clone())
    }

    /// Allow rules for servers whose tools may run without asking.
    pub fn trusted_rules(&self) -> impl Iterator<Item = String> + '_ {
        self.servers
            .iter()
            .filter(|s| s.enabled && s.trusted)
            .map(McpServer::allow_rule)
    }

    fn write_config(&self, cx: &mut App) {
        let path = self.config_path.clone();
        let servers = self.servers.clone();
        cx.background_spawn(async move {
            if let Err(e) = mcp::write_claude_config(&path, &servers) {
                eprintln!("could not write the MCP config: {e}");
            }
        })
        .detach();
    }

    fn save(&self, db: &Db, cx: &mut App) {
        let _ = db.set_setting(SETTING, &mcp::to_json(&self.servers));
        self.write_config(cx);
    }

    /// Builds a server from the form, or says what is wrong.
    fn read_form(&self, cx: &App) -> Result<McpServer, String> {
        let name = self.name.read(cx).value().trim().to_string();
        let target = self.target.read(cx).value().trim().to_string();
        let pairs = self.pairs.read(cx).value().to_string();
        let transport = if self.kind == 0 {
            let mut words = mcp::split_command(&target)?;
            if words.is_empty() {
                return Err("Enter the command that starts the server.".into());
            }
            let command = words.remove(0);
            Transport::Stdio {
                command,
                args: words,
                env: mcp::parse_pairs(&pairs, '=')?,
            }
        } else {
            Transport::Http {
                url: target,
                sse: self.kind == 2,
                headers: mcp::parse_pairs(&pairs, ':')?,
            }
        };
        let old = self
            .editing
            .as_ref()
            .and_then(|n| self.servers.iter().find(|s| &s.name == n));
        let server = McpServer {
            name,
            transport,
            enabled: old.is_none_or(|s| s.enabled),
            trusted: old.is_some_and(|s| s.trusted),
        };
        mcp::validate(&server)?;
        let renamed = self.editing.as_deref() != Some(server.name.as_str());
        if renamed && is_reserved(&server.name) {
            return Err("Names that start with pane- are for the programs in the pane.".into());
        }
        if renamed && self.servers.iter().any(|s| s.name == server.name) {
            return Err(format!("There is already a server named {}.", server.name));
        }
        Ok(server)
    }

    fn clear_form(&mut self, window: &mut Window, cx: &mut App) {
        self.editing = None;
        for e in [&self.name, &self.target] {
            e.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.pairs.update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn fill_form(&mut self, name: &str, window: &mut Window, cx: &mut App) {
        let Some(s) = self.servers.iter().find(|s| s.name == name).cloned() else {
            return;
        };
        let (kind, target, pairs) = match &s.transport {
            Transport::Stdio { env, .. } => (0, s.summary(), join_pairs(env, "=")),
            Transport::Http { url, sse, headers } => (
                if *sse { 2 } else { 1 },
                url.clone(),
                join_pairs(headers, ": "),
            ),
        };
        self.kind = kind;
        self.name
            .update(cx, |st, cx| st.set_value(s.name.clone(), window, cx));
        self.target
            .update(cx, |st, cx| st.set_value(target, window, cx));
        self.pairs
            .update(cx, |st, cx| st.set_value(pairs, window, cx));
        self.editing = Some(s.name);
        self.notice.clear();
    }
}

fn join_pairs(list: &[(String, String)], sep: &str) -> String {
    list.iter()
        .map(|(k, v)| format!("{k}{sep}{v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

impl Workbench {
    fn mcp_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mcp.read_form(cx) {
            Ok(server) => {
                let slot = self
                    .mcp
                    .editing
                    .take()
                    .and_then(|old| self.mcp.servers.iter().position(|s| s.name == old));
                match slot {
                    Some(i) => self.mcp.servers[i] = server,
                    None => self.mcp.servers.push(server),
                }
                self.mcp.save(&self.db, cx);
                self.mcp.notice = "Saved. The next turn uses it.".into();
                self.mcp.clear_form(window, cx);
            }
            Err(e) => self.mcp.notice = e,
        }
        cx.notify();
    }

    fn mcp_update(&mut self, name: &str, cx: &mut Context<Self>, f: impl FnOnce(&mut McpServer)) {
        if let Some(s) = self.mcp.servers.iter_mut().find(|s| s.name == name) {
            f(s);
            self.mcp.save(&self.db, cx);
            cx.notify();
        }
    }

    fn mcp_remove(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.mcp.servers.retain(|s| s.name != name);
        if self.mcp.editing.as_deref() == Some(name) {
            self.mcp.clear_form(window, cx);
        }
        self.mcp.save(&self.db, cx);
        cx.notify();
    }

    /// Looks through other programs' MCP configs (off the UI thread).
    fn mcp_scan(&mut self, cx: &mut Context<Self>) {
        if self.mcp.scanning {
            return;
        }
        self.mcp.scanning = true;
        cx.notify();
        let home = std::env::home_dir().unwrap_or_default();
        let config = directories::BaseDirs::new()
            .map(|d| d.config_dir().to_path_buf())
            .unwrap_or_else(|| home.join(".config"));
        let project = self
            .remote
            .is_none()
            .then(|| self.workspace.clone())
            .flatten();
        let task = cx.background_spawn(async move {
            mcp::discover::discover(&home, &config, project.as_deref())
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            this.update(cx, |this, cx| {
                this.mcp.scanning = false;
                this.mcp.found = Some(found);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Adds a found server (the user clicked Add after seeing what it runs).
    fn mcp_add_found(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(f) = self.mcp.found.as_ref().and_then(|l| l.get(index)) else {
            return;
        };
        let mut server = f.server.clone();
        if mcp::discover::already_added(&server, &self.mcp.servers) {
            return;
        }
        server.name = mcp::discover::free_name(unreserved(&server.name), &self.mcp.servers);
        server.enabled = true;
        server.trusted = false;
        self.mcp.notice = format!("Added {} from {}.", server.name, f.source);
        self.mcp.servers.push(server);
        self.mcp.save(&self.db, cx);
        cx.notify();
    }

    /// The scan results: one row per server with where it came from and what it runs.
    fn mcp_found_list(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let found = self.mcp.found.as_ref()?;
        let mut list = div().flex().flex_col().gap_1p5();
        if found.is_empty() {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No MCP servers found in Claude Desktop, Claude Code, Cursor, VS Code, Windsurf or Gemini CLI."),
            );
        }
        for (i, f) in found.iter().enumerate() {
            let added = mcp::discover::already_added(&f.server, &self.mcp.servers);
            let extra = match &f.server.transport {
                Transport::Stdio { env, .. } if !env.is_empty() => {
                    format!(" · {} env value(s)", env.len())
                }
                Transport::Http { headers, .. } if !headers.is_empty() => {
                    format!(" · {} header(s)", headers.len())
                }
                _ => String::new(),
            };
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .py_1p5()
                    .corners_md()
                    .bg(theme.muted.opacity(0.4))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_sm()
                                    .child(format!("{}  ·  {}", f.server.name, f.source)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(format!("{}{extra}", f.server.summary())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(f.path.display().to_string()),
                            ),
                    )
                    .child(
                        Button::new(("mcp-found-add", i))
                            .xsmall()
                            .label(if added { "Added" } else { "Add" })
                            .disabled(added)
                            .on_click(
                                cx.listener(move |this, _, _w, cx| this.mcp_add_found(i, cx)),
                            ),
                    ),
            );
        }
        Some(list.into_any_element())
    }

    /// The MCP card on the Chat and agent tab.
    pub(crate) fn mcp_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut list = div().flex().flex_col().gap_2();
        for (i, s) in self.mcp.servers.iter().enumerate() {
            let (n1, n2, n3, n4) = (
                s.name.clone(),
                s.name.clone(),
                s.name.clone(),
                s.name.clone(),
            );
            let labeled = |label: &'static str, switch: Switch| {
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(label)
                    .child(switch)
            };
            list =
                list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .p_2()
                        .corners_md()
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(s.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(s.summary()),
                                ),
                        )
                        .child(labeled(
                            "On",
                            Switch::new(("mcp-on", i))
                                .checked(s.enabled)
                                .on_click(cx.listener(move |this, on: &bool, _w, cx| {
                                    let on = *on;
                                    this.mcp_update(&n1, cx, |s| s.enabled = on)
                                })),
                        ))
                        .child(labeled(
                            "No asking",
                            Switch::new(("mcp-trust", i))
                                .checked(s.trusted)
                                .on_click(cx.listener(move |this, on: &bool, _w, cx| {
                                    let on = *on;
                                    this.mcp_update(&n2, cx, |s| s.trusted = on)
                                })),
                        ))
                        .child(
                            widgets::icon_button(("mcp-edit", i), IconName::Pencil, "Edit")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.mcp.fill_form(&n3, window, cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            widgets::icon_button(("mcp-rm", i), IconName::Trash, "Remove")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.mcp_remove(&n4, window, cx)
                                })),
                        ),
                );
        }
        if self.mcp.servers.is_empty() {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No servers added in the app."),
            );
        }
        let mut kinds = div().flex().flex_wrap().gap_1p5();
        for (i, label) in KINDS.iter().enumerate() {
            kinds = kinds.child(widgets::chip(
                ("mcp-kind", i),
                *label,
                self.mcp.kind == i,
                &theme,
                cx.listener(move |this, _, _w, cx| {
                    this.mcp.kind = i;
                    cx.notify();
                }),
            ));
        }
        let editing = self.mcp.editing.is_some();
        let found = self.mcp_found_list(&theme, cx);
        let scan = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("mcp-scan")
                    .small()
                    .icon(Icon::new(IconName::Search))
                    .label(if self.mcp.scanning {
                        "Looking…"
                    } else {
                        "Find servers on this PC"
                    })
                    .disabled(self.mcp.scanning)
                    .on_click(cx.listener(|this, _, _w, cx| this.mcp_scan(cx))),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Lists servers set up in Claude Desktop, Claude Code, Cursor, VS Code, Windsurf, \
                 Gemini CLI and this project. Nothing is added until you click Add.",
            ));
        widgets::card(&theme)
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child("MCP servers"),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Tools from these servers are offered to Claude in every chat, on every Claude account \
                 (Cursor uses its own MCP setup). Claude starts the servers itself: a command runs on \
                 your machine with your rights. Each call is asked about in the chat unless the server \
                 is set to No asking, which also lets its tools delete or send things without asking. \
                 Environment values and headers are saved in plain text in the app's data folder.",
            ))
            .child(list)
            .child(scan)
            .children(found)
            .child(div().pt_1().child(widgets::section_label(
                if editing { "Edit server" } else { "Add a server" },
                &theme,
            )))
            .child(kinds)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(px(180.)).child(Input::new(&self.mcp.name)))
                    .child(div().flex_1().child(Input::new(&self.mcp.target))),
            )
            .child(Textarea::new(&self.mcp.pairs))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("mcp-add")
                            .small()
                            .primary()
                            .label(if editing { "Save" } else { "Add server" })
                            .on_click(cx.listener(|this, _, window, cx| this.mcp_submit(window, cx))),
                    )
                    .children(editing.then(|| {
                        Button::new("mcp-cancel")
                            .small()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.mcp.clear_form(window, cx);
                                this.mcp.notice.clear();
                                cx.notify();
                            }))
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(self.mcp.notice.clone()),
                    ),
            )
            .into_any_element()
    }
}
