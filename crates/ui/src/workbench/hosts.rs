//! SSH hosts: the list (from `~/.ssh/config` plus manual entries), connection
//! checks, and opening an `ssh` session in the terminal pane.
use super::{Screen, Workbench};
use crate::bridge;
use crate::session::Session;
use crate::widgets;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::*;
use gpui_kit::*;
use remote::{Check, ConfigHost, Target};

/// Last known state of a host's non-interactive connection check.
#[derive(Clone, PartialEq)]
pub(crate) enum HostStatus {
    Checking,
    Ready,
    NeedsTerminal(String),
    Unreachable(String),
}

/// What to do once a login terminal has connected.
#[derive(Clone)]
pub(crate) enum LoginThen {
    /// Fresh Connect: let the user pick a folder.
    OpenDialog,
    /// The open folder lost its connection: carry on where we were.
    Resume,
    /// A chat of this folder goes on.
    Folder(std::path::PathBuf),
}

/// One row of the hosts list.
struct Entry {
    key: String,
    name: String,
    detail: String,
    target: Target,
    manual_id: Option<i64>,
}

fn config_detail(h: &ConfigHost) -> String {
    let mut s = String::new();
    if let Some(u) = &h.user {
        s.push_str(u);
        s.push('@');
    }
    s.push_str(h.hostname.as_deref().unwrap_or(&h.alias));
    if let Some(p) = h.port {
        s.push_str(&format!(":{p}"));
    }
    s
}

impl Workbench {
    fn host_entries(&self) -> Vec<Entry> {
        let mut out: Vec<Entry> = self
            .ssh_config_hosts
            .iter()
            .filter_map(|h| {
                Some(Entry {
                    key: format!("cfg:{}", h.alias),
                    name: h.alias.clone(),
                    detail: config_detail(h),
                    target: Target::alias(&h.alias).ok()?,
                    manual_id: None,
                })
            })
            .collect();
        out.extend(self.ssh_manual_hosts.iter().filter_map(|(id, t)| {
            let target = Target::parse(t).ok()?;
            Some(Entry {
                key: format!("man:{id}"),
                name: target.display(),
                detail: "added manually".into(),
                target,
                manual_id: Some(*id),
            })
        }));
        out
    }

    pub(crate) fn add_manual_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.host_input.read(cx).value().to_string();
        match Target::parse(&text) {
            Err(e) => self.hosts_notice = e.to_string(),
            Ok(t) => match self.db.add_ssh_host(&t.display()) {
                Ok(id) => {
                    self.ssh_manual_hosts.push((id, t.display()));
                    self.host_input
                        .update(cx, |s, cx| s.set_value("", window, cx));
                    self.hosts_notice.clear();
                }
                Err(_) => self.hosts_notice = "That host is already in the list.".into(),
            },
        }
        cx.notify();
    }

    fn remove_manual_host(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.db.remove_ssh_host(id).is_ok() {
            self.ssh_manual_hosts.retain(|(i, _)| *i != id);
            self.ssh_status.remove(&format!("man:{id}"));
        }
        cx.notify();
    }

    /// Closes the ssh connection to a host. If it is the open workspace, returns to local files.
    pub(crate) fn disconnect_host(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .remote
            .as_ref()
            .is_some_and(|r| r.label() == target.display())
        {
            self.disconnect_remote(window, cx);
            return;
        }
        self.close_terminals_for_host(&target.display());
        let dir = remote::control_dir(&self.root);
        self.ssh_status.clear();
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move { remote::disconnect(&target, &dir).await }).await;
            this.update(cx, |this, cx| {
                this.hosts_notice = match res {
                    Ok(Ok(())) => String::new(),
                    Ok(Err(e)) | Err(e) => format!("Could not disconnect: {e}"),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The Connect button: connects without prompts; a host that needs a login gets
    /// a terminal for it. Once connected, the folder dialog opens.
    pub(crate) fn connect_host(
        &mut self,
        key: String,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.login_host = None; // pressing Connect again cancels a pending login
        let dir = remote::control_dir(&self.root);
        let session = std::sync::Arc::new(remote::Session::new(target.clone(), dir.clone()));
        self.ssh_status.insert(key.clone(), HostStatus::Checking);
        self.hosts_notice = format!("Connecting to {}…", session.label());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move { remote::check(&target, &dir).await }).await;
            this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(Check::Ready) => this.connected(key, session, window, cx),
                    Ok(Check::NeedsTerminal(m)) => {
                        this.begin_login(key, session, m, LoginThen::OpenDialog, window, cx)
                    }
                    Ok(Check::Unreachable(m)) => {
                        this.hosts_notice =
                            format!("Could not connect to {}: {m}", session.label());
                        this.ssh_status.insert(key, HostStatus::Unreachable(m));
                    }
                    Err(e) => {
                        this.hosts_notice = format!("Could not connect: {e}");
                        this.ssh_status.insert(key, HostStatus::Unreachable(e));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The Reconnect button: try again quietly (key and agent hosts recover by
    /// themselves); if a login is needed, open the login terminal.
    pub(crate) fn reconnect_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.remote.clone() else {
            return;
        };
        self.login_host = None;
        self.editor_notice = format!("Reconnecting to {}…", session.label());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let s = session.clone();
            let res = bridge::run(async move { s.check().await }).await;
            this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(Check::Ready) => {
                        this.remote_lost = false;
                        this.editor_notice.clear();
                        this.refresh_tree(window, cx);
                    }
                    Ok(Check::NeedsTerminal(m)) => {
                        this.begin_login("resume".into(), session, m, LoginThen::Resume, window, cx)
                    }
                    Ok(Check::Unreachable(m)) => {
                        this.editor_notice = format!("Still cannot reach {}: {m}", session.label());
                    }
                    Err(e) => this.editor_notice = format!("Could not reconnect: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The remote folder that was open last time, if one was.
    pub(crate) fn last_remote(&self) -> Option<(Target, String, std::path::PathBuf)> {
        let saved = self.db.get_setting("last_remote").ok().flatten()?;
        let (label, path) = saved
            .split_once('\t')
            .filter(|(l, p)| !l.is_empty() && !p.is_empty())?;
        let target = Target::parse(label).ok()?;
        Some((target, label.to_string(), path.into()))
    }

    /// At startup: reopen the remote folder from last time if the host lets us in
    /// without a prompt (never opens a login terminal on its own).
    /// `local` is the session of the local folder shown meanwhile: its tabs come back if the
    /// host cannot be reached.
    pub(crate) fn restore_remote(
        &mut self,
        (target, label, path): (Target, String, std::path::PathBuf),
        local: Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = std::sync::Arc::new(remote::Session::new(
            target,
            remote::control_dir(&self.root),
        ));
        cx.spawn_in(window, async move |this, cx| {
            let s = session.clone();
            let res = bridge::run(async move { s.check().await }).await;
            this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(Check::Ready) if this.remote.is_none() && this.tabs.is_empty() => {
                        this.set_remote_workspace(session, path, window, cx)
                    }
                    Ok(Check::Ready) => {}
                    _ => {
                        if this.tabs.is_empty() && this.remote.is_none() {
                            this.restore_files(&local, window, cx);
                        }
                        this.editor_notice = format!(
                            "Last time you had {label} open. Press Connect on the Hosts page to reopen it."
                        );
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens the folder on a server that the chat on screen belongs to, logging in if needed.
    pub(crate) fn open_chats_server(
        &mut self,
        there: super::server_place::There,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = std::path::PathBuf::from(&there.folder);
        if let Some(session) = self.remote.clone().filter(|r| r.label() == there.host) {
            self.open_for_chat(session, dir, window, cx);
            return;
        }
        let target = match Target::parse(&there.host) {
            Ok(target) => target,
            Err(e) => {
                self.editor_notice = e.to_string();
                cx.notify();
                return;
            }
        };
        let session = std::sync::Arc::new(remote::Session::new(
            target,
            remote::control_dir(&self.root),
        ));
        self.editor_notice = format!("Connecting to {}…", there.host);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let s = session.clone();
            let res = bridge::run(async move { s.check().await }).await;
            this.update_in(cx, |this, window, cx| {
                this.editor_notice.clear();
                match res {
                    Ok(Check::Ready) => this.open_for_chat(session, dir, window, cx),
                    Ok(Check::NeedsTerminal(m)) => {
                        let then = LoginThen::Folder(dir);
                        this.begin_login("resume".into(), session, m, then, window, cx)
                    }
                    Ok(Check::Unreachable(m)) => {
                        this.editor_notice = format!("Cannot reach {}: {m}", session.label());
                    }
                    Err(e) => this.editor_notice = format!("Could not connect: {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens a folder on a server and keeps the chat on screen.
    fn open_for_chat(
        &mut self,
        session: std::sync::Arc<remote::Session>,
        dir: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat = self.current;
        self.set_remote_workspace(session, dir.clone(), window, cx);
        if self.workspace.as_ref() == Some(&dir) {
            if let Some(id) = chat {
                self.select_chat(id, window, cx);
            }
        }
    }

    /// The connection is up: let the user pick the folder to open.
    fn connected(
        &mut self,
        key: String,
        session: std::sync::Arc<remote::Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ssh_status.insert(key, HostStatus::Ready);
        self.hosts_notice.clear();
        let start = self
            .db
            .get_setting(&format!("remote_dir:{}", session.label()))
            .ok()
            .flatten()
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "~".into());
        self.open_remote_dialog(session, start, window, cx);
    }

    /// The host needs a password, passphrase or host-key answer: run plain `ssh -N`
    /// in the terminal pane (never in our own dialog) and continue once it is connected.
    fn begin_login(
        &mut self,
        key: String,
        session: std::sync::Arc<remote::Session>,
        reason: String,
        then: LoginThen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = session.label();
        self.ssh_status
            .insert(key.clone(), HostStatus::NeedsTerminal(reason));
        self.hosts_notice.clear();
        self.login_host = Some(label.clone());
        self.screen = Screen::Workbench;
        self.editor_notice = format!(
            "Log in to {label} in the terminal below. It closes by itself once you are connected."
        );
        self.run_in_terminal(session.login_command(), label.clone(), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..180 {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let s = session.clone();
                let up = bridge::run(async move { s.is_connected().await })
                    .await
                    .unwrap_or(false);
                let keep_going = this.update_in(cx, |this, window, cx| {
                    if this.login_host.as_deref() != Some(label.as_str()) {
                        return false; // cancelled
                    }
                    if !up {
                        return true;
                    }
                    this.login_host = None;
                    this.close_terminals_for_host(&label);
                    this.editor_notice.clear();
                    match then.clone() {
                        LoginThen::OpenDialog => {
                            this.screen = Screen::Hosts;
                            this.connected(key.clone(), session.clone(), window, cx);
                        }
                        LoginThen::Resume => {
                            this.remote_lost = false;
                            this.refresh_tree(window, cx);
                        }
                        LoginThen::Folder(dir) => {
                            this.open_for_chat(session.clone(), dir, window, cx)
                        }
                    }
                    false
                });
                if !keep_going.unwrap_or(false) {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                if this.login_host.take().is_some() {
                    this.editor_notice = if remote::MULTIPLEXING {
                        "Login timed out. Press Connect to try again.".into()
                    } else {
                        "Login timed out. On Windows a password login cannot be reused: use an ssh key (add it with ssh-add) and press Connect again.".into()
                    };
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn view_hosts(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let entries = self.host_entries();
        let mut list = div().flex().flex_col().gap_2();
        if entries.is_empty() {
            list = list.child(widgets::empty_state(
                IconName::Globe,
                "No hosts yet",
                "Hosts from ~/.ssh/config show up here. You can also add one below.",
                &theme,
            ));
        }
        for (i, e) in entries.into_iter().enumerate() {
            let is_open = self
                .remote
                .as_ref()
                .is_some_and(|r| r.label() == e.target.display());
            let (label, color) = match self.ssh_status.get(&e.key) {
                _ if is_open => ("Connected".to_string(), theme.success),
                None => ("Not connected".to_string(), theme.muted_foreground),
                Some(HostStatus::Checking) => ("Checking…".to_string(), theme.muted_foreground),
                Some(HostStatus::Ready) => ("Connected".to_string(), theme.success),
                Some(HostStatus::NeedsTerminal(m)) => {
                    (format!("Needs you in a terminal: {m}"), theme.warning)
                }
                Some(HostStatus::Unreachable(m)) => (format!("Unreachable: {m}"), theme.danger),
            };
            let (k1, t1) = (e.key.clone(), e.target.clone());
            let t4 = e.target.clone();
            let can_disconnect = is_open
                || self.ssh_status.get(&e.key) == Some(&HostStatus::Ready)
                || self.has_terminal_for(&e.target.display());
            let mut row = widgets::card(&theme)
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(e.name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(e.detail.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(color)
                                .child(widgets::dot(color))
                                .child(div().truncate().child(label)),
                        ),
                )
                .children((!is_open).then(|| {
                    Button::new(("host-connect", i))
                        .small()
                        .primary()
                        .label("Connect")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.connect_host(k1.clone(), t1.clone(), window, cx)
                        }))
                }));
            if can_disconnect {
                row = row.child(
                    Button::new(("host-disc", i))
                        .small()
                        .danger()
                        .label("Disconnect")
                        .tooltip("Close the ssh connection")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.disconnect_host(t4.clone(), window, cx)
                        })),
                );
            }
            if let Some(id) = e.manual_id {
                row = row.child(
                    widgets::icon_button(("host-remove", i), IconName::Trash, "Remove host")
                        .on_click(
                            cx.listener(move |this, _, _w, cx| this.remove_manual_host(id, cx)),
                        ),
                );
            }
            list = list.child(row);
        }

        let mut page = div()
            .w_full()
            .max_w(px(720.))
            .flex()
            .flex_col()
            .gap_5()
            .p_8()
            .child(widgets::page_header(
                "Remote hosts",
                "Connections use your system ssh, ssh-agent and ~/.ssh/config. Passwords, passphrases and host-key questions are answered in the terminal, never in this app.",
                widgets::icon_button("hosts-back", IconName::X, "Close").on_click(cx.listener(
                    |this, _, _w, cx| {
                        this.screen = Screen::Workbench;
                        cx.notify();
                    },
                )),
                &theme,
            ))
            .child(list)
            .child(
                widgets::card(&theme)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Add a host"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.host_input)))
                            .child(
                                Button::new("host-add")
                                    .primary()
                                    .icon(Icon::new(IconName::Plus))
                                    .label("Add host")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_manual_host(window, cx)
                                    })),
                            ),
                    ),
            );
        if self.hosts_notice.starts_with("Connecting") {
            page = page.child(widgets::banner(self.hosts_notice.clone(), theme.info));
        }
        div()
            .id("hosts-page")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(page)
    }
}
