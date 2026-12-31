//! Where a chat works when its project is on a server. Claude works there itself, through tools the
//! app carries out over SSH (`server_host.rs`); the other CLIs work here, in an sshfs mount
//! (`remote_ai.rs`). A chat of a server never works in a folder of this computer instead: when its
//! server is not the open one, it is refused.
use super::*;
use crate::shape::Corners as _;
use crate::{bridge, server_host};
use agents::server::is_for_server;
use agents::RunRequest;
use gpui_kit::component::button::*;
use gpui_kit::prelude::FluentBuilder as _;
use std::path::Path;
use std::sync::Arc;
use store::Provider;

/// A project on a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct There {
    /// `user@host`
    pub host: String,
    pub folder: String,
}

/// The server and folder in a project's name (see `project::key`).
pub(crate) fn of_key(key: &str) -> Option<There> {
    let (host, path) = key.strip_prefix("ssh:")?.split_once(":/")?;
    Some(There {
        host: host.into(),
        folder: format!("/{path}"),
    })
}

/// What a run on a server needs.
#[derive(Clone)]
pub(crate) struct ServerPlace {
    pub session: Arc<remote::Session>,
    pub there: There,
    /// Where the CLI itself runs, here: an empty folder. Its sessions are kept by it.
    pub cwd: PathBuf,
}

/// Where a chat works.
pub(crate) enum Works {
    /// In a folder of this computer, or a mount of the open one on a server.
    Here(PathBuf),
    /// In a mount of the open folder that is not there yet.
    Unmounted,
    Server(ServerPlace),
    /// It cannot now, and why.
    Not(String),
}

/// The folder for the CLI of chats that work in `there`.
fn neutral_dir(root: &Path, there: &There) -> PathBuf {
    let whole = format!("{}:{}", there.host, there.folder);
    // FNV-1a: names that differ only in what is replaced below stay apart, on every run.
    let hash = whole.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    let name = whole.chars().take(60).map(|c| match c {
        c if c.is_ascii_alphanumeric() || c == '-' => c,
        _ => '_',
    });
    root.join("server-chats")
        .join(format!("{}-{hash:016x}", name.collect::<String>()))
}

/// What does not count where one mistake breaks the whole machine: that everything of a kind is
/// allowed. Single commands stay allowed.
fn for_root(allow_edits: &mut bool, rules: &mut Vec<String>) {
    *allow_edits = false;
    rules.retain(|r| !is_blanket(r));
}

fn is_blanket(rule: &str) -> bool {
    !rule.contains('(') && is_for_server(rule)
}

impl Workbench {
    /// The project on a server chat `id` belongs to (`None`: a new chat), if it does.
    pub(crate) fn server_of(&self, id: Option<i64>) -> Option<There> {
        if id.is_some_and(|id| self.attempt_dir_for(id).is_some()) {
            return None;
        }
        let folder = id.and_then(|id| self.db.chat_folder(id).ok().flatten());
        if let Some(there) = folder.as_deref().and_then(of_key) {
            return Some(there);
        }
        if id.is_some_and(|id| self.other_folder_of(id).is_some()) {
            return None;
        }
        self.remote.as_ref()?;
        of_key(&self.project()?)
    }

    fn is_assistant(&self, id: Option<i64>) -> bool {
        id.is_some() && self.assistant.chat == id
    }

    /// The name of the server the agent of this chat works on, with tools that run there.
    pub(crate) fn on_server(&self, id: Option<i64>, provider: Provider) -> Option<String> {
        let own = provider == Provider::Claude && !self.is_assistant(id);
        own.then(|| self.server_of(id)).flatten().map(|t| t.host)
    }

    /// `on_server` for the chat on screen and the account its next message goes to.
    pub(crate) fn shown_on_server(&self) -> Option<String> {
        let account = match self.run_here() {
            Some(run) => &run.account,
            None => {
                let row = |r: &&AccountRow| Some(r.account.id) == self.selected;
                &self.accounts.iter().find(row)?.account
            }
        };
        self.on_server(self.current, account.provider)
    }

    /// Whether the agent has all rights on a server, as far as known before it looks.
    pub(crate) fn is_root_on(&self, host: &str) -> bool {
        host.starts_with("root@") || self.root_on.contains(host)
    }

    /// Whether a call can be allowed from now on. As root only a single kind of command can, not a
    /// whole tool (see `for_root`).
    pub(crate) fn can_allow_always(&self, call: &agents::Denial, server: Option<&str>) -> bool {
        let rules = call.lasting_rules();
        let root = server.is_some_and(|host| self.is_root_on(host));
        !rules.is_empty() && !(root && rules.iter().any(|r| is_blanket(r)))
    }

    pub(crate) fn where_works(&self, id: Option<i64>, provider: Provider) -> Works {
        let Some(there) = self.server_of(id) else {
            let own = id.and_then(|id| {
                self.attempt_dir_for(id)
                    .or_else(|| self.other_folder_of(id))
            });
            return Works::Here(own.unwrap_or_else(|| self.agent_cwd()));
        };
        let session = self.remote.as_ref().filter(|r| r.label() == there.host);
        let away = || {
            Works::Not(format!(
                "This chat works in {} on {}. Open that folder again to go on.",
                there.folder, there.host
            ))
        };
        let Some(session) = session else {
            return away();
        };
        if provider == Provider::Claude && !self.is_assistant(id) {
            return Works::Server(ServerPlace {
                session: session.clone(),
                cwd: neutral_dir(&self.root, &there),
                there,
            });
        }
        // Only the open folder is ever mounted.
        if self.project().as_deref().and_then(of_key).as_ref() != Some(&there) {
            return away();
        }
        match self.current_mount() {
            Some(m) => Works::Here(m.path.clone()),
            None => Works::Unmounted,
        }
    }

    /// The folder the CLI's session of the chat on screen belongs to.
    pub(crate) fn shown_session_dir(&self) -> PathBuf {
        let there = self.shown_on_server().and(self.server_of(self.current));
        match there {
            Some(there) => neutral_dir(&self.root, &there),
            None => self.shown_chat_dir(),
        }
    }

    /// Where Claude's CLI runs for the chats of the open project.
    pub(crate) fn open_project_dir(&self) -> Option<PathBuf> {
        let there = self.remote.as_ref().and(self.project());
        match there.as_deref().and_then(of_key) {
            Some(there) => Some(neutral_dir(&self.root, &there)),
            None => self.workspace.clone(),
        }
    }

    /// How to reach the files a chat changed: over SSH, or here (`None`).
    pub(crate) fn files_of(&self, id: i64) -> Result<Option<Arc<remote::Session>>, String> {
        let Some(there) = self.server_of(Some(id)) else {
            return Ok(None);
        };
        let session = self.remote.clone().filter(|r| r.label() == there.host);
        session.map(Some).ok_or_else(|| {
            format!(
                "That file is on {}. Open the chat's folder there first.",
                there.host
            )
        })
    }

    /// Looks at the server and gives the run its tools. An error if it cannot be reached; the run
    /// must not start then.
    pub(crate) async fn reach_server(
        this: &WeakEntity<Self>,
        place: &ServerPlace,
        attached: Vec<PathBuf>,
        panes: server_host::PaneFolders,
        req: &mut RunRequest,
        cx: &mut AsyncWindowContext,
    ) -> Result<(), String> {
        let (session, folder) = (place.session.clone(), place.there.folder.clone());
        let cwd = place.cwd.clone();
        let done = bridge::run(async move {
            let made = tokio::fs::create_dir_all(&cwd).await;
            made.map_err(|e| e.to_string())?;
            let (tools, facts) = server_host::connect(session.clone(), folder, panes).await?;
            let mut there = Vec::new();
            for file in attached {
                let path = server_host::upload(&session, &file).await?;
                there.push((file, path));
            }
            Ok((tools, facts, there))
        });
        let host = &place.there.host;
        let (tools, facts, there) = match done.await.and_then(|r| r) {
            Ok(done) => done,
            Err(why) => {
                this.update(cx, |this, _| this.lost_server(host)).ok();
                return Err(format!(
                    "The work on {host} could not begin: {why}. Nothing was run, here or there."
                ));
            }
        };
        for (file, path) in there {
            let quoted = |p: &str| format!("`{p}`");
            req.prompt = req
                .prompt
                .replace(&quoted(&file.to_string_lossy()), &quoted(&path));
            req.allowed_tools.push(format!("Read({path})"));
        }
        if facts.root {
            for_root(&mut req.allow_edits, &mut req.allowed_tools);
        }
        req.server = Some(tools);
        this.update(cx, |this, cx| {
            if facts.root {
                this.root_on.insert(host.clone());
            } else {
                this.root_on.remove(host);
            }
            cx.notify();
        })
        .ok();
        Ok(())
    }

    /// A call or a start failed because the server could not be reached: offers to reconnect.
    pub(crate) fn lost_server(&mut self, host: &str) {
        if self.remote.as_ref().is_some_and(|r| r.label() == host) {
            self.remote_lost = true;
        }
    }

    /// Says where the agent of the chat on screen works, if its project is on a server.
    pub(crate) fn server_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let there = self.server_of(self.current)?;
        let theme = cx.theme().clone();
        let open = self.remote.as_ref().map(|r| r.label()) == Some(there.host.clone());
        let itself = self.shown_on_server().is_some();
        let root = itself && self.is_root_on(&there.host);
        let (text, tip) = if itself {
            (
                format!("SSH: {}", there.host),
                "Claude's commands and files are on this server.\nIts login, web access and your MCP servers stay on this PC.",
            )
        } else {
            (
                format!("Local (sshfs): {}", there.host),
                "This agent runs on this PC, in a mount of the server's folder.\nIts commands run on this PC. Only Claude can work on the server itself.",
            )
        };
        let folder = there.folder.clone();
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .id("chat-server")
                    .flex_none()
                    .px_1p5()
                    .py_0p5()
                    .corners_md()
                    .border_1()
                    .border_color(if itself { theme.primary } else { theme.warning })
                    .text_color(theme.foreground)
                    .child(text)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                    }),
            )
            .when(root, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_color(theme.danger)
                        .child("root: asks before each change"),
                )
            })
            .child(div().flex_1().min_w_0().truncate().child(folder));
        let bar = if !open {
            bar.child(
                Button::new("chat-open-server")
                    .xsmall()
                    .primary()
                    .label("Open folder")
                    .tooltip("The chat can only go on while its server is open")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_chats_server(there.clone(), window, cx)
                    })),
            )
        } else if self.remote_lost {
            bar.child(
                div()
                    .flex_none()
                    .text_color(theme.warning)
                    .child("Connection lost."),
            )
            .child(
                Button::new("chat-reconnect")
                    .xsmall()
                    .primary()
                    .label("Reconnect")
                    .on_click(cx.listener(|this, _, window, cx| this.reconnect_remote(window, cx))),
            )
        } else {
            bar
        };
        Some(bar.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_projects_name_gives_its_server() {
        let there = of_key("ssh:me@box:2222:/srv/my app").unwrap();
        assert_eq!(there.host, "me@box:2222");
        assert_eq!(there.folder, "/srv/my app");
        assert_eq!(of_key("ssh:box:/").unwrap().folder, "/");
        assert_eq!(of_key("/srv/app"), None);
        let key = project::key(Path::new("/a:/b"), Some("box"));
        assert_eq!(of_key(&key).unwrap().folder, "/a:/b");
    }

    #[core::prelude::v1::test]
    fn each_folder_on_a_server_has_its_own_sessions() {
        let dir = |host: &str, folder: &str| {
            let there = There {
                host: host.into(),
                folder: folder.into(),
            };
            neutral_dir(Path::new("/data"), &there)
        };
        assert_eq!(dir("a@b", "/srv/x"), dir("a@b", "/srv/x"));
        assert_ne!(dir("a@b", "/srv/x"), dir("a_b", "/srv/x"));
        assert!(dir("a@b", "/../..").starts_with("/data/server-chats"));
        assert_eq!(dir("a@b", "/../..").components().count(), 4);
    }

    #[core::prelude::v1::test]
    fn for_root_only_single_permissions_count() {
        let all = ["Bash", "Edit", "Read", "Bash(make:*)", "WebFetch"];
        let (mut edits, mut rules) = (true, Vec::from(all.map(String::from)));
        for_root(&mut edits, &mut rules);
        assert!(!edits);
        assert_eq!(rules, ["Bash(make:*)", "WebFetch"]);
    }
}
