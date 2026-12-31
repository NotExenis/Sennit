//! Chat logic: sending, resuming vs. replaying, agent events, retry.
use super::choices::ChoiceForm;
use super::context::Spent;
use super::notify::News;
use super::panes::servers::is_pane_rule;
use super::server_place::Works;
use super::tool_card::answer_at;
use super::{ActiveRun, ChangeRow, Queued, Status, ToolCard, Workbench};
use crate::bridge;
use agents::transcript::{self, Speaker, Turn};
use agents::{AgentEvent, RunRequest, TodoState};
use gpui_kit::*;
use std::path::PathBuf;
use std::time::Duration;
use store::{Account, Message as ChatMessage, Provider, Role, UsageRecord};

impl Workbench {
    pub(crate) fn refresh_chats(&mut self, cx: &mut Context<Self>) {
        let all = self.db.list_chats().unwrap_or_default();
        self.chat_tags = super::chat_marks::all_tags(&all);
        let typed = self.search_input.read(cx).value();
        self.chat_query = super::chat_marks::Query::read(&typed, &self.chat_tags);
        self.chats = match self.chat_query.text.as_str() {
            "" => all,
            text => self.db.search_chats(text).unwrap_or_default(),
        };
        self.sub_parents
            .extend(super::subagents::parents(&self.chats));
        cx.notify();
    }

    pub(crate) fn reload_messages(&mut self) {
        self.messages = match self.current {
            Some(id) => self.db.messages(id).unwrap_or_default(),
            None => Vec::new(),
        };
        self.read_versions();
        self.read_file_log();
    }

    pub(crate) fn delete_chat(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_subagents(id, window, cx);
        if self.assistant.chat == Some(id) {
            self.new_assistant_chat(cx);
        }
        self.runs.remove(&id);
        self.queued.retain(|q| q.chat_id != id);
        self.close_chat_tab(Some(id), window, cx);
        self.parked.remove(&Some(id));
        self.drafts_saved.remove(&Some(id));
        self.approvals.remove(&id);
        self.grants.remove(&id);
        self.idle_choices.remove(&id);
        self.chat_options.remove(&Some(id));
        self.chat_modes.remove(&Some(id));
        self.summarizing.remove(&id);
        self.computer.forget(id);
        self.changes.remove(&id);
        self.change_notes.remove(&id);
        self.todos.remove(&id);
        self.watches.remove(&id);
        self.proofs.forget(id);
        self.unread.remove(&id);
        self.renaming.take_if(|r| r.chat == id);
        let _ = self.db.delete_chat(id);
        self.refresh_chats(cx);
    }

    /// Why a `/skill` message cannot run on this account, if it cannot.
    fn skill_problem(&self, text: &str, account: &Account) -> Option<String> {
        let (skill, _) = skills::find_invocation(&self.library, text)?;
        (!self.skill_enabled(account.id, &skill.name)).then(|| {
            format!(
                "“/{}” is turned off for “{}”. Turn it on under Skills, or pick another account.",
                skill.name, account.name
            )
        })
    }

    /// Where the CLI runs: the open local workspace, the sshfs mount of a remote
    /// one (once mounted), else a private scratch folder.
    pub(crate) fn agent_cwd(&self) -> PathBuf {
        match (&self.workspace, &self.remote) {
            (Some(w), None) => w.clone(),
            (Some(_), Some(_)) => self
                .current_mount()
                .map(|m| m.path.clone())
                .unwrap_or_else(|| self.root.join("scratch")),
            _ => self.root.join("scratch"),
        }
    }

    /// Saves the open chat as a Markdown file the user picks.
    pub(crate) fn export_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current else {
            return;
        };
        let title = self
            .chats
            .iter()
            .find(|c| c.id == chat_id)
            .map(|c| c.title.clone())
            .unwrap_or_else(|| "chat".into());
        let markdown = crate::export::chat_to_markdown(&title, &self.messages);
        let dir = std::env::home_dir().unwrap_or_else(|| self.root.clone());
        let rx = cx.prompt_for_new_path(&dir, Some(&crate::export::export_file_name(&title)));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let p = path.clone();
            let res = bridge::run(async move {
                tokio::fs::write(&p, markdown)
                    .await
                    .map_err(|e| e.to_string())
            })
            .await
            .and_then(|r| r);
            this.update(cx, |this, cx| {
                this.notice = match res {
                    Ok(()) => format!("Chat saved to {}", path.display()),
                    Err(e) => format!("Could not save the chat: {e}"),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Adds a file or folder to the next message. The agent is told its path and reads it
    /// itself, so nothing is copied into the chat history.
    pub(crate) fn attach_path(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        // While a folder on a server is open, a file of this computer keeps its whole path.
        let open = self.workspace.as_deref().filter(|_| self.remote.is_none());
        let shown = self
            .chat_home
            .as_deref()
            .or(open)
            .and_then(|w| path.strip_prefix(w).ok())
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        self.attach_name(shown, cx);
    }

    /// Adds a file from the file tree, which is on the server while one of its folders is open.
    pub(crate) fn attach_from_tree(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        if self.remote.is_none() {
            self.attach_path(path, cx);
            return;
        }
        let host = self.remote.as_ref().map(|r| r.label());
        let there = self.server_of(self.current);
        let there = there.filter(|t| Some(&t.host) == host.as_ref());
        let inside = there.and_then(|t| {
            let inside = path.strip_prefix(&t.folder).ok()?;
            Some(remote::posix_path(inside))
        });
        match inside {
            Some(name) => self.attach_name(name, cx),
            None => {
                self.notice = "That file is not in the folder this chat works in.".into();
                cx.notify();
            }
        }
    }

    fn attach_name(&mut self, shown: String, cx: &mut Context<Self>) {
        if shown.is_empty() || self.attachments.contains(&shown) {
            return;
        }
        if self.attachments.len() >= MAX_ATTACHMENTS {
            self.notice = format!("At most {MAX_ATTACHMENTS} attachments per message.");
        } else {
            self.attachments.push(shown);
        }
        self.show_chat_pane();
        cx.notify();
    }

    /// Handles a paste into the chat composer: images are saved to the data folder and
    /// attached, copied files are attached. Returns false for text (pasted as usual).
    pub(crate) fn paste_into_chat(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let images: Vec<Image> = item
            .entries()
            .iter()
            .filter_map(|e| match e {
                ClipboardEntry::Image(i) => Some(i.clone()),
                _ => None,
            })
            .collect();
        if images.is_empty() {
            let paths: Vec<PathBuf> = item
                .entries()
                .iter()
                .filter_map(|e| match e {
                    ClipboardEntry::ExternalPaths(p) => Some(p.paths().to_vec()),
                    _ => None,
                })
                .flatten()
                .collect();
            for path in &paths {
                self.attach_path(path, cx);
            }
            return !paths.is_empty();
        }
        let dir = self.root.join(super::pasted::DIR);
        cx.spawn(async move |this, cx| {
            for image in images {
                let dir = dir.clone();
                let saved = cx
                    .background_spawn(async move {
                        super::pasted::save(&dir, image.format, &image.bytes, image.id)
                    })
                    .await;
                let alive = this
                    .update(cx, |this, cx| match saved {
                        Ok(path) => this.attach_path(&path, cx),
                        Err(e) => {
                            this.notice = e;
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
        true
    }

    pub(crate) fn scroll_chat_to_end(&self, window: &mut Window) {
        // Later, as the log itself may be what asks for it.
        let log = self.chat_log.downgrade();
        window.on_next_frame(move |_, cx| {
            log.update(cx, |log, cx| log.go_to_end(cx)).ok();
        });
    }

    pub(super) fn near_bottom(&self) -> bool {
        let max = self.chat_scroll.max_offset().y;
        let off = -self.chat_scroll.offset().y;
        max <= px(0.) || off >= max - px(60.)
    }

    /// Enter: sends, or while a reply runs, queues the message for after it.
    pub(crate) fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(false, window, cx);
    }

    /// Ctrl+Enter: like `send`, but while a reply runs the message goes to the agent now.
    pub(crate) fn send_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(true, window, cx);
    }

    fn submit(&mut self, now: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.chat_input.read(cx).value().trim().to_string();
        if is_clear_command(&text) {
            // Like `/clear` in the Claude CLI: start over. The old chat stays in the Chats list.
            self.stop(cx);
            self.planning = false;
            self.attachments.clear();
            self.chat_input
                .update(cx, |s, cx| s.set_value("", window, cx));
            let old = self.current;
            self.new_chat(window, cx);
            if old.is_some() {
                self.close_chat_tab(old, window, cx);
            }
            return;
        }
        if is_usage_command(&text) {
            self.chat_input
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.usage_card = true;
            self.refresh_usage(None, window, cx);
            cx.notify();
            return;
        }
        if text.is_empty() || self.mounting {
            return;
        }
        let (text, planned) = self.take_plan(text, cx);
        if self.run_here().is_some() {
            self.hold_message(text, now, window, cx);
            return;
        }
        let files = self.attachments.clone();
        if self.dispatch(self.current, text, &files, window, cx) {
            self.attachments.clear();
            self.chat_input
                .update(cx, |s, cx| s.set_value("", window, cx));
        } else if planned {
            self.plan_not_sent(cx);
        }
    }

    /// A message written while a reply runs: sent into the turn (`now`) or queued.
    fn hold_message(
        &mut self,
        text: String,
        now: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat_id) = self.current else {
            return;
        };
        // Nothing to wait for while only background work runs: the agent can answer right away.
        let now = now || self.run_here().is_some_and(|r| r.waiting);
        let q = Queued {
            chat_id,
            text,
            files: std::mem::take(&mut self.attachments),
        };
        self.chat_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        if now {
            self.steer(q, window, cx);
        } else {
            self.queued.push(q);
        }
        self.scroll_chat_to_end(window);
        cx.notify();
    }

    /// Sends a queued message without waiting for its turn.
    pub(crate) fn steer_queued(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i < self.queued.len() {
            let q = self.queued.remove(i);
            self.steer(q, window, cx);
            cx.notify();
        }
    }

    pub(crate) fn drop_queued(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.queued.len() {
            self.queued.remove(i);
            cx.notify();
        }
    }

    /// Gets `q` to the agent now: into the running turn when the CLI takes messages (Claude),
    /// otherwise by stopping the reply and sending it as the next prompt.
    pub(crate) fn steer(&mut self, q: Queued, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_edit(q.chat_id);
        if self.summarizing.contains(&q.chat_id) {
            // It is for the session after the summary, and would end up in the summary.
            self.queued.insert(0, q);
            return;
        }
        let outdated = self.run_outdated(q.chat_id);
        let Some(run) = self.runs.get(&q.chat_id) else {
            // Nothing running any more: just send it.
            self.queued.insert(0, q);
            self.send_queued(0, window, cx);
            return;
        };
        if q.text.starts_with('/') {
            // The CLI expands commands, so they cannot be followed into a running turn.
            let problem = if run.waiting {
                self.skill_problem(&q.text, &run.account)
            } else {
                Some("Commands like /skill wait until the reply finishes.".into())
            };
            if let Some(problem) = problem {
                self.notice = problem;
                self.queued.push(q);
                return;
            }
        }
        if let Some(run) = self.runs.get_mut(&q.chat_id).filter(|_| !outdated) {
            if run.input.as_ref().is_some_and(|i| i.send(&q.content())) {
                if run.waiting {
                    // As with any new message, what was refused before no longer counts.
                    self.approvals.remove(&q.chat_id);
                }
                run.steered.push(q);
                return;
            }
        }
        self.stop_chat(q.chat_id, cx);
        if self.dispatch(Some(q.chat_id), q.text.clone(), &q.files, window, cx) {
            return;
        }
        self.queued.insert(0, q);
    }

    pub(super) fn run_setup(&self, chat_id: i64, account: &Account) -> super::RunSetup {
        super::RunSetup {
            account: account.id,
            choice: self.choice_for(Some(chat_id), account.provider),
            allow_edits: self.allow_edits,
            mode: self.mode_of(Some(chat_id)),
            rules: self.standing_rules(
                account.id,
                self.mode_of(Some(chat_id)),
                self.on_server(Some(chat_id), account.provider).as_deref(),
            ),
            computer: self.computer_on(chat_id, account.provider),
        }
    }

    /// What this account's agent may do without asking, in every turn in `mode`. On a server, what
    /// was allowed for commands and files of this computer does not count.
    fn standing_rules(
        &self,
        account_id: i64,
        mode: agents::Mode,
        server: Option<&str>,
    ) -> Vec<String> {
        let mut rules = self.rules_here(account_id, mode);
        if server.is_some() {
            rules.retain(|r| !agents::server::is_for_server(r));
            let there = self.settings.tools_for(server);
            rules.extend(
                there
                    .filter(|r| !mode.only_reads() || agents::is_reading_rule(r))
                    .map(str::to_owned),
            );
        }
        rules
    }

    fn rules_here(&self, account_id: i64, mode: agents::Mode) -> Vec<String> {
        let mut rules: Vec<String> = self.settings.tools_for(None).map(str::to_owned).collect();
        if mode.only_reads() {
            rules.retain(|r| agents::is_reading_rule(r));
            if self.settings.commands_free(account_id) {
                rules.extend(agents::reading_tools());
            }
            return rules;
        }
        if self.settings.commands_free(account_id) {
            rules.extend(agents::free_tools(self.allow_edits));
        }
        rules.extend(self.mcp.trusted_rules());
        rules
    }

    /// The user has picked another mode since the chat's run started or, while it only waits for
    /// background work, another account, model or permission: the next message needs a new run.
    pub(crate) fn run_outdated(&self, chat_id: i64) -> bool {
        let Some(run) = self.runs.get(&chat_id) else {
            return false;
        };
        if !run.waiting {
            return run.setup.mode != self.mode_of(Some(chat_id));
        }
        let picked = self.chat_account(chat_id);
        let row = self.accounts.iter().find(|r| Some(r.account.id) == picked);
        row.is_some_and(|r| self.run_setup(chat_id, &r.account) != run.setup)
    }

    /// Sends queued message `i` as its chat's next prompt, if no reply is running there.
    pub(crate) fn send_queued(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.mounting || i >= self.queued.len() {
            return;
        }
        if self.runs.contains_key(&self.queued[i].chat_id) {
            return;
        }
        let q = self.queued.remove(i);
        self.drop_edit(q.chat_id);
        if !self.dispatch(Some(q.chat_id), q.text.clone(), &q.files, window, cx) {
            self.queued.insert(i, q);
        }
        cx.notify();
    }

    /// After a reply finished normally: the next queued message of that chat goes out.
    fn send_next_queued(&mut self, chat_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.queued.iter().position(|q| q.chat_id == chat_id) else {
            return;
        };
        if self.runs.get(&chat_id).is_some_and(|r| r.waiting) {
            let q = self.queued.remove(i);
            self.steer(q, window, cx);
        } else {
            self.send_queued(i, window, cx);
        }
    }

    /// Asks about the calls refused since the last time, once a reply is over. `tools` are
    /// that reply's.
    fn ask_about_refused(
        &mut self,
        chat_id: i64,
        account: &Account,
        denied: &[agents::Denial],
        granted: &[agents::Denial],
        tools: &[ToolCard],
    ) {
        if denied.is_empty() || account.provider != Provider::Claude {
            return;
        }
        let approval = super::PendingApproval {
            account: account.clone(),
            worked_around: worked_around(tools, denied),
            protected: refused_again(denied, granted),
            denials: denied.to_vec(),
        };
        self.approvals.insert(chat_id, approval);
    }

    /// Cursor cannot ask during a reply: it refuses commands unless a setting allows them all.
    /// Says so once per chat, or the failed commands look like a fault.
    fn explain_refused_commands(&mut self, chat_id: i64, run: &super::ActiveRun) {
        if run.account.provider != Provider::Cursor
            || run.denied.is_empty()
            || self.settings.bool("cursor_shell")
            || !self.settings.bool("allow_edits")
        {
            return;
        }
        let messages = self.db.messages(chat_id).unwrap_or_default();
        if messages.iter().all(|m| m.content != CURSOR_REFUSED) {
            self.add_note(chat_id, CURSOR_REFUSED);
        }
    }

    /// Messages sent into a turn that ended before the agent read them go first in the queue.
    fn requeue_unread(&mut self, steered: Vec<Queued>) {
        put_first(&mut self.queued, steered);
    }

    /// Puts a queued message back in the composer to change it.
    pub(crate) fn edit_queued(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.queued.len() || self.draft_in_the_way(cx) {
            return;
        }
        let q = self.queued.remove(i);
        self.chat_input.update(cx, |s, cx| {
            let end = q.text.len();
            s.set_value(q.text.clone(), window, cx);
            s.set_selected_range(end..end, cx);
        });
        self.attachments = q.files;
        cx.notify();
    }

    /// Starts a turn for a new user message in `chat` (`None`: the new chat on screen), which
    /// may be in the background. False (with a notice) if it could not be sent; nothing is
    /// stored then.
    pub(crate) fn dispatch(
        &mut self,
        chat: Option<i64>,
        text: String,
        files: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.mounting || chat.is_some_and(|id| self.runs.contains_key(&id)) {
            return false;
        }
        if chat.is_some_and(|id| self.sub_parents.contains_key(&id)) {
            self.notice = "This is a subagent's chat. Write in its main chat instead.".into();
            cx.notify();
            return false;
        }
        let shown = chat == self.current;
        let picked = match chat {
            Some(id) => self.chat_account(id),
            None => self.selected,
        };
        let row = picked.and_then(|id| self.accounts.iter().find(|r| r.account.id == id));
        let ready = match row {
            None => Err("Pick an account first (add one under Accounts).".to_string()),
            Some(r) if r.status != Status::Ready => {
                Err(format!("“{}” is not signed in.", r.account.name))
            }
            Some(r) => match self
                .skill_problem(&text, &r.account)
                .or_else(|| self.place_problem(chat, &r.account, files))
            {
                Some(msg) => Err(msg),
                None => Ok(r.account.clone()),
            },
        };
        let account = match ready {
            Ok(a) => a,
            Err(msg) => {
                match chat {
                    Some(id) => self.chat_notice(id, msg),
                    None => self.notice = msg,
                }
                cx.notify();
                return false;
            }
        };

        if shown && !self.apply_pending_edit(cx) {
            return false;
        }
        let chat_id = match chat {
            Some(id) => id,
            None => match self.db.create_chat(
                &self
                    .new_chat_name
                    .take()
                    .unwrap_or_else(|| title_from(&text)),
            ) {
                Ok(chat) => {
                    self.keep_new_chat_options(chat.id);
                    self.keep_new_chat_mode(chat.id, cx);
                    self.computer.keep_new_chat(chat.id);
                    self.current = Some(chat.id);
                    if let Some(t) = self.open_chats.iter_mut().find(|t| t.id.is_none()) {
                        t.id = Some(chat.id);
                        t.title = chat.title;
                    }
                    chat.id
                }
                Err(e) => {
                    self.notice = format!("Could not create chat: {e}");
                    cx.notify();
                    return false;
                }
            },
        };

        let _ = self.db.set_chat_account(chat_id, account.id);
        self.chat_joins_project(chat_id);
        let prior = if shown {
            self.messages.clone()
        } else {
            self.db.messages(chat_id).unwrap_or_default()
        };
        self.note_if_switched(chat_id, &prior, &account);
        self.apply_idle_choice(chat_id, &prior, &account);
        let text = with_attachments(&text, files);
        match self.db.add_message(chat_id, Role::User, &text, None) {
            Ok(m) => self.show_message(m),
            Err(e) => {
                self.chat_notice(chat_id, format!("Could not save message: {e}"));
                cx.notify();
                return false;
            }
        }
        if shown {
            self.notice.clear();
        }
        self.approvals.remove(&chat_id);
        self.grants.remove(&chat_id);
        self.start_turn(chat_id, text, account, prior, window, cx);
        true
    }

    /// Why the chat cannot go on where it works, or not with these files.
    fn place_problem(
        &self,
        chat: Option<i64>,
        account: &Account,
        files: &[String],
    ) -> Option<String> {
        match self.where_works(chat, account.provider) {
            Works::Not(why) => Some(why),
            Works::Server(_) => {
                let folder = files.iter().find(|f| std::path::Path::new(f).is_dir());
                let folder = folder.filter(|f| std::path::Path::new(f).is_absolute())?;
                Some(format!(
                    "“{folder}” is a folder on this PC. In a chat on a server only single files of this PC can be attached."
                ))
            }
            _ => None,
        }
    }

    /// Re-runs the last, unanswered user message on another ready account.
    pub(crate) fn retry_on(
        &mut self,
        account_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(chat_id), None, false) = (self.current, self.run_here(), self.mounting) else {
            return;
        };
        let Some(at) = unanswered(&self.messages) else {
            return;
        };
        let text = self.messages[at].content.clone();
        let Some(row) = self
            .accounts
            .iter()
            .find(|r| r.account.id == account_id && r.status == Status::Ready)
        else {
            return;
        };
        let account = row.account.clone();
        let problem = self
            .skill_problem(&text, &account)
            .or_else(|| self.place_problem(Some(chat_id), &account, &[]));
        if let Some(msg) = problem {
            self.notice = msg;
            cx.notify();
            return;
        }
        let prior: Vec<ChatMessage> = self.messages[..at].to_vec();
        self.pick_account(account.id, cx);
        self.notice.clear();
        self.note_if_switched(chat_id, &prior, &account);
        self.start_turn(chat_id, text, account, prior, window, cx);
    }

    /// Records a visible marker in the history when the chat moves to another account.
    fn note_if_switched(&mut self, chat_id: i64, prior: &[ChatMessage], account: &Account) {
        let Some(last) = prior.iter().rev().find(|m| m.role == Role::Assistant) else {
            return;
        };
        if last.account_id == Some(account.id) {
            return;
        }
        let from = last.account_name.as_deref().unwrap_or("a removed account");
        let note = format!("Continued on “{}” (previously “{from}”)", account.name);
        self.add_note(chat_id, &note);
    }

    /// Adds a line about the chat itself to its history.
    pub(crate) fn add_note(&mut self, chat_id: i64, text: &str) {
        if let Ok(m) = self.db.add_message(chat_id, Role::Note, text, None) {
            self.show_message(m);
        }
    }

    /// Adds a stored message to the log, if its chat is the one on screen.
    pub(crate) fn show_message(&mut self, m: ChatMessage) {
        if self.current == Some(m.chat_id) {
            self.messages.push(m);
            self.read_versions();
        }
    }

    /// Starts the CLI for one turn. `prior` is the history before this message.
    pub(crate) fn start_turn(
        &mut self,
        chat_id: i64,
        text: String,
        account: Account,
        prior: Vec<ChatMessage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // An attempt's chat works in its own copy of the project, a chat of another project
        // than the open one in that project's folder.
        let (cwd, place) = match self.where_works(Some(chat_id), account.provider) {
            Works::Here(dir) => (dir, None),
            Works::Server(place) => (place.cwd.clone(), Some(place)),
            Works::Unmounted => {
                self.mount_then(chat_id, text, account, prior, window, cx);
                return;
            }
            Works::Not(why) => {
                self.chat_notice(chat_id, why);
                cx.notify();
                return;
            }
        };
        // Resume the CLI session only if this account gave the last reply, so no
        // turns from another account are missing. Otherwise replay a condensed
        // transcript of our own history into a fresh session.
        let assistant = self.assistant.chat == Some(chat_id);
        let approved = self.grants.contains_key(&chat_id);
        // The assistant's quick helper answers without leaving a session, so an older one of the
        // full agent misses turns. Right after a permission it is the full agent's own.
        let resume = if continues_on(&prior, account.id) && (!assistant || approved) {
            self.db
                .get_session(chat_id, account.id, &cwd.to_string_lossy())
                .ok()
                .flatten()
        } else {
            None
        };
        // Claude and Codex are shown attached images directly; Cursor reads them itself.
        let (images, uploads, text) = if place.is_some() {
            files_for_server(text)
        } else if account.provider == Provider::Cursor {
            (Vec::new(), Vec::new(), text)
        } else {
            let images = attached_images(&text, &cwd);
            let text = match images.is_empty() {
                true => text,
                false => without_attached_images(&text),
            };
            (images, Vec::new(), text)
        };
        let text = super::file_versions::tell_agent(text, &prior);
        let text = self.how_to_summarize(chat_id, text);
        let text = super::second_opinion::how_to_judge(text);
        let turns = turns_of(super::context::to_carry_over(&prior));
        let quick = (assistant
            && !approved
            && images.is_empty()
            && !text.starts_with('/')
            && self.assistant_is_quick()
            && self.computer_on(chat_id, account.provider))
        .then(|| (text.clone(), turns.len()));
        // Skills are synced into Claude accounts only; other providers get them inlined.
        let inline_skills = account.provider != Provider::Claude;
        let prompt = if resume.is_some() || turns.is_empty() {
            if inline_skills {
                skills::expand_invocation(&self.library, &text).unwrap_or(text)
            } else {
                text
            }
        } else {
            // A `/skill` message can only start a prompt, so inline the skill text instead.
            let message = skills::expand_invocation(&self.library, &text).unwrap_or(text);
            let budget = transcript::Budget {
                recent_chars: self.settings.int("transcript_chars") as usize,
                ..transcript::Budget::default()
            };
            transcript::build_prompt(&turns, &message, &budget)
        };
        let provider = account.provider;
        let grants = self.grants.remove(&chat_id).unwrap_or_default();
        // Approving a removal must not take the other commands' freedom away for that turn,
        // or every command after it would be asked about again.
        // A summary is no plan, and changes nothing.
        let mode = if self.summarizing.contains(&chat_id) {
            agents::Mode::Ask
        } else {
            self.mode_of(Some(chat_id))
        };
        let host = place.as_ref().map(|p| p.there.host.as_str());
        let mut allowed_tools = self.standing_rules(account.id, mode, host);
        allowed_tools.extend(grants.rules);
        let computer = self
            .computer_on(chat_id, provider)
            .then(super::computer::server)
            .flatten();
        if !mode.only_reads() {
            allowed_tools.extend(computer.iter().map(|s| s.allow_rule()));
        }
        let choice = self.choice_for(Some(chat_id), provider);
        let mut instructions = self.settings.text("agent_instructions");
        let quick = quick
            .zip(super::computer::own_server())
            .map(|((message, prior), server)| {
                let about = instructions.clone();
                let model = self.assistant_model().or_else(|| choice.model.clone());
                let pilot = self.assistant.pilot.clone();
                let memory =
                    (self.settings.bool("assistant_remember")).then(super::computer::remembered);
                (pilot, message, prior, server, about, model, memory)
            });
        if assistant {
            instructions = format!("{instructions}\n\n{}", super::assistant::NOTE);
        }
        let req = RunRequest {
            config_dir: PathBuf::from(&account.dir),
            prompt,
            resume,
            cwd: Some(cwd.clone()),
            allow_edits: self.allow_edits,
            mode,
            allowed_tools,
            // The assistant on screen shows only short texts and asks after the reply.
            ask: !assistant,
            todos: !assistant && self.settings.bool("agent_todos"),
            approved_removals: grants.removals,
            allow_shell: self.settings.bool("cursor_shell"),
            instructions,
            mcp_config: (provider == Provider::Claude)
                .then(|| self.mcp.claude_config())
                .flatten(),
            mcp_own: computer.into_iter().collect(),
            panes: None,
            server: None,
            model: choice.model,
            effort: choice.effort,
            extra_args: self.chat_args(chat_id, provider),
            images,
        };
        // Before its list of changes goes: a queued message starts the next reply at once.
        self.record_files(chat_id, Duration::ZERO, cx);
        if !self.proofs.turn_starts(chat_id) {
            self.drop_changes(chat_id);
        }
        let look = self.begin_watch(chat_id, &cwd);
        let session_id = req.resume.clone();
        // A finished list has been seen, and a new session does not know the old one.
        let finished = |l: &Vec<agents::Todo>| l.iter().all(|t| t.state == TodoState::Done);
        if session_id.is_none() || self.todos.get(&chat_id).is_some_and(finished) {
            self.todos.remove(&chat_id);
        }
        let setup = self.run_setup(chat_id, &account);
        let pane_folders = crate::server_host::PaneFolders::default();
        let panes = pane_folders.clone();

        let task = cx.spawn_in(window, async move |this, cx| {
            if let Some(look) = look {
                Self::take_baseline(&this, chat_id, look, cx).await;
            }
            let mut req = req;
            if provider == Provider::Claude {
                // Without it Claude would be refused things instead of waiting for the user.
                let _ = bridge::run(agents::claude::probe()).await;
            }
            // Removed when the run is over.
            let _pane_tools = Self::add_pane_tools(&this, chat_id, provider, &mut req, cx).await;
            if req.ask {
                Self::offer_panes(&this, chat_id, provider, &mut req, cx).await;
            }
            if let Some(place) = &place {
                let ready = Self::reach_server(&this, place, uploads, panes, &mut req, cx).await;
                if let Err(why) = ready {
                    this.update_in(cx, |this, window, cx| {
                        this.on_agent_event(chat_id, AgentEvent::Error(why), window, cx)
                    })
                    .ok();
                    return;
                }
            }
            // Not on this thread: starting a program can take a while on some systems, and the
            // message just sent would not be drawn until it is done.
            let started = bridge::run(async move {
                match quick {
                    Some((pilot, message, prior, server, about, model, memory)) => {
                        Ok(pilot.start(agents::pilot::Request {
                            full: req,
                            message,
                            prior,
                            about,
                            model,
                            server,
                            memory,
                        }))
                    }
                    None => crate::provider::start(provider, req),
                }
            })
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)));
            match started {
                Ok(mut run) => {
                    let input = run.input();
                    this.update(cx, |this, _| {
                        if let Some(r) = this.runs.get_mut(&chat_id) {
                            r.input = input;
                        }
                    })
                    .ok();
                    while let Some(ev) = run.recv().await {
                        let alive = this
                            .update_in(cx, |this, window, cx| {
                                this.on_agent_event(chat_id, ev, window, cx)
                            })
                            .is_ok();
                        if !alive {
                            break;
                        }
                    }
                }
                Err(e) => {
                    this.update_in(cx, |this, window, cx| {
                        let ev =
                            AgentEvent::Error(format!("could not start {}: {e}", provider.label()));
                        this.on_agent_event(chat_id, ev, window, cx)
                    })
                    .ok();
                }
            }
        });
        self.runs.insert(
            chat_id,
            ActiveRun {
                account,
                started: std::time::Instant::now(),
                buf: String::new(),
                session_id,
                cwd,
                tools: Vec::new(),
                setup,
                denied: Vec::new(),
                granted: grants.calls,
                asked: 0,
                questions: Vec::new(),
                question_since: None,
                forms: Default::default(),
                said_no: Vec::new(),
                panes: super::panes::by_claude::Openings::new(pane_folders),
                input: None,
                context_tokens: None,
                window: None,
                model: None,
                spent: Spent::new(),
                steered: Vec::new(),
                waiting: false,
                commands: Vec::new(),
                replied: false,
                subagents: Default::default(),
                _task: task,
            },
        );
        self.refresh_chats(cx);
        if self.current == Some(chat_id) {
            self.scroll_chat_to_end(window);
        }
        cx.notify();
    }

    /// Saves what the user allowed from now on. Returns the rules for it.
    fn remember_choice(
        &mut self,
        chat_id: i64,
        choice: Approval,
        calls: &[agents::Denial],
        account_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        let mut rules: Vec<String> = calls
            .iter()
            .flat_map(|d| lasting_rules_for(choice, d))
            .collect();
        let provider = self.accounts.iter().find(|r| r.account.id == account_id);
        let provider = provider.map_or(Provider::Claude, |r| r.account.provider);
        if let Some(host) = self.on_server(Some(chat_id), provider) {
            let everything = choice == Approval::Everything;
            if everything {
                let edits = self.allow_edits || calls.iter().any(|d| d.is_edit());
                rules.extend(calls.iter().filter_map(|d| d.everything_rule()));
                rules.extend(agents::free_tools(edits));
            }
            // As root it counts for this reply only.
            if !(everything && self.is_root_on(&host)) {
                for rule in rules.iter().filter(|r| !is_pane_rule(r)) {
                    let _ = self.settings.add_tool(&format!("{host} {rule}"));
                }
            }
            self.keep_pane_rules(chat_id, &rules);
            self.apply_settings(window, cx);
            return rules;
        }
        if choice == Approval::Everything {
            self.settings.set(&self.db, "agent_allow_all", "on");
            self.settings.allow_commands_for(&self.db, account_id);
            if calls.iter().any(|d| d.is_edit()) {
                self.settings.set(&self.db, "allow_edits", "on");
            }
            rules.extend(calls.iter().filter_map(|d| d.everything_rule()));
        }
        for rule in rules.iter().filter(|r| !is_pane_rule(r)) {
            let _ = self.settings.add_tool(rule);
        }
        self.keep_pane_rules(chat_id, &rules);
        self.apply_settings(window, cx);
        if choice == Approval::Everything {
            rules.extend(agents::free_tools(self.allow_edits));
        }
        rules
    }

    /// The user's answer to the question the agent of the chat on screen waits for. "Always" and
    /// "everything" also count for the rest of this reply.
    pub(crate) fn answer_question(
        &mut self,
        choice: Approval,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat_id) = self.current else {
            return;
        };
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        // A double click on the question before must not answer this one unread.
        let unread = run.question_since.is_some_and(|t| t.elapsed() < UNREAD);
        if run.questions.is_empty() || unread {
            return;
        }
        let q = run.questions.remove(0);
        run.question_since = Some(std::time::Instant::now());
        let (account, input) = (run.account.clone(), run.input.clone());
        if choice == Approval::Deny && !q.call.tool_use_id.is_empty() {
            run.said_no.push(q.call.tool_use_id.clone());
        }
        if choice != Approval::Deny {
            if let Some(sent) = self.agree_to_pane(chat_id, &q) {
                if !sent {
                    self.chat_notice(chat_id, "The reply was already over.".into());
                }
                cx.notify();
                return;
            }
        }
        let answer = if choice == Approval::Deny {
            agents::Answer::Deny
        } else {
            let calls = std::slice::from_ref(&q.call);
            let rules = self.remember_choice(chat_id, choice, calls, account.id, window, cx);
            agents::Answer::Allow { rules }
        };
        let mut sent = input.as_ref().is_some_and(|i| i.answer(&q, &answer));
        // What was asked at the same moment and is covered by "everything" too.
        if choice == Approval::Everything {
            let setup = self.run_setup(chat_id, &account);
            if let (Some(run), Some(input)) = (self.runs.get_mut(&chat_id), &input) {
                let covered = |q: &agents::Question| {
                    !q.protected && q.call.is_shell() && !q.call.is_removal()
                };
                let (now, later) = std::mem::take(&mut run.questions)
                    .into_iter()
                    .partition(covered);
                run.questions = later;
                let now: Vec<agents::Question> = now;
                for q in &now {
                    sent &= input.answer(q, &agents::Answer::Allow { rules: Vec::new() });
                }
                run.setup = setup;
            }
        } else if choice == Approval::Always {
            let setup = self.run_setup(chat_id, &account);
            if let Some(run) = self.runs.get_mut(&chat_id) {
                run.setup = setup;
            }
        }
        if !sent {
            self.chat_notice(chat_id, "The reply was already over.".into());
        }
        cx.notify();
    }

    /// The user's answer to a refused command. Anything that deletes is only ever allowed
    /// for the one turn that follows, never saved.
    pub(crate) fn answer_approval(
        &mut self,
        choice: Approval,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.run_here().is_some_and(|r| !r.waiting) || self.mounting {
            return;
        }
        let Some(chat_id) = self.current else {
            return;
        };
        let Some(p) = self.approvals.remove(&chat_id) else {
            return;
        };
        if choice == Approval::Deny {
            self.send_next_queued(chat_id, window, cx);
            cx.notify();
            return;
        }
        let mut rules = rules_for_turn(choice, &p.denials);
        rules.retain(|r| !is_pane_rule(r) || self.is_rule_of_given(chat_id, r));
        self.remember_choice(chat_id, choice, &p.denials, p.account.id, window, cx);
        if p.worked_around && choice != Approval::Once {
            // Already done another way: only remember the answer for next time.
            self.send_next_queued(chat_id, window, cx);
            cx.notify();
            return;
        }
        // Rules that only apply to this turn (removals, or commands too odd to save).
        // Every command counts as a possible removal here: the CLI's deny rules can match one that
        // is none, which would then be refused again.
        let commands = p.denials.iter().filter(|d| d.is_shell());
        let grants = super::Grants {
            removals: commands.map(|d| d.detail.clone()).collect(),
            rules,
            calls: p.denials.clone(),
        };
        self.grants.insert(chat_id, grants);
        // The CLI takes new permissions only when it starts.
        self.stop_chat(chat_id, cx);
        let prior = self.messages.clone();
        self.notice.clear();
        self.start_turn(
            chat_id,
            resume_prompt(&p.denials),
            p.account,
            prior,
            window,
            cx,
        );
    }

    /// Stops the reply of the chat on screen.
    pub(crate) fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.current {
            self.stop_chat(id, cx);
        }
    }

    pub(crate) fn stop_chat(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        self.cut_off(chat_id, STOPPED, cx);
        cx.notify();
    }

    /// Ends a chat's run, keeping what it did so far and the session it did it in.
    fn cut_off(&mut self, chat_id: i64, mark: &str, cx: &mut Context<Self>) {
        self.proofs.turn_stopped(chat_id);
        self.summarizing.remove(&chat_id);
        let Some(run) = self.runs.remove(&chat_id) else {
            return;
        };
        self.end_subagents(chat_id, cx);
        self.requeue_unread(run.steered.clone());
        self.save_tools(chat_id, &run.tools, &run.never_ran(), cx);
        let id = run.account.id;
        let cwd = run.cwd.to_string_lossy();
        let stored = self.db.get_session(chat_id, id, &cwd).ok().flatten();
        let began = run.began();
        let session = run.session_id.as_ref();
        let session = session.filter(|s| began || stored.as_ref() == Some(*s));
        if let Some(sid) = session {
            let _ = self.db.set_session(chat_id, id, sid, &cwd);
        }
        self.record_session_use(chat_id, &run);
        // A CLI with commands in the background gets time to end them.
        let ending = if run.commands.is_empty() { 1 } else { 6 };
        self.record_files(chat_id, Duration::from_secs(ending), cx);
        self.find_changes(chat_id, true, Duration::from_secs(ending), cx);
        // Stored even without text: a chat only goes on in its session after a reply.
        if !run.waiting && (session.is_some() || !run.buf.trim().is_empty()) {
            let content = format!("{}{mark}", run.buf);
            let at = answer_at(&run.buf, &run.tools);
            self.save_assistant(chat_id, &run.account, &content, at, run.spent.cost(), cx);
        }
    }

    /// The chat's last message is a `/command`, which may end without saying anything.
    fn last_prompt_is_command(&self, chat_id: i64) -> bool {
        let messages = self.db.messages(chat_id).unwrap_or_default();
        let last = messages.iter().rfind(|m| m.role == Role::User);
        last.is_some_and(|m| m.content.starts_with('/'))
    }

    /// Keeps what the running replies wrote so far, for when the app closes.
    pub(crate) fn save_running(&mut self, cx: &mut Context<Self>) {
        for id in self.runs.keys().copied().collect::<Vec<_>>() {
            self.record_files_now(id);
            self.cut_off(id, CLOSED, cx);
        }
    }

    /// Stores finished tool calls in the history as compact cards. `denied` are the calls the
    /// CLI refused, as far as known.
    pub(super) fn save_tools(
        &mut self,
        chat_id: i64,
        tools: &[ToolCard],
        denied: &[agents::Denial],
        cx: &mut Context<Self>,
    ) {
        let keep = self.settings.bool("keep_tool_output");
        let (tools, calls): (Vec<&ToolCard>, Vec<_>) = tool_lines(tools, denied, keep)
            .into_iter()
            .map(|(t, line)| {
                let detail = (keep && t.openable()).then(|| t.detail.clone());
                (t, (line, detail))
            })
            .unzip();
        let added = match self.db.add_tool_messages(chat_id, &calls) {
            Ok(added) => added,
            Err(e) => {
                self.chat_notice(chat_id, format!("Could not save the tool calls: {e}"));
                return;
            }
        };
        if self.current == Some(chat_id) {
            let stored: Vec<(&ToolCard, i64)> = tools
                .iter()
                .copied()
                .zip(added.iter().map(|m| m.id))
                .collect();
            self.chat_log
                .update(cx, |log, _| log.opened.stored(&stored));
        }
        for m in added {
            self.show_message(m);
        }
    }

    /// Keeps the text a turn streamed before it failed, marked as cut short.
    fn save_partial(&mut self, chat_id: i64, run: &ActiveRun, cx: &mut Context<Self>) {
        if !run.buf.trim().is_empty() {
            let content = format!("{}{CUT_SHORT}", run.buf);
            let at = answer_at(&run.buf, &run.tools);
            self.save_assistant(chat_id, &run.account, &content, at, run.spent.cost(), cx);
        }
    }

    fn save_assistant(
        &mut self,
        chat_id: i64,
        account: &Account,
        content: &str,
        answer_at: usize,
        cost: store::ReplyCost,
        cx: &mut Context<Self>,
    ) {
        match self
            .db
            .add_reply(chat_id, content, answer_at, Some(cost), Some(account))
        {
            Ok(m) => {
                self.show_message(m);
                self.refresh_chats(cx);
            }
            Err(e) => self.chat_notice(chat_id, format!("Could not save reply: {e}")),
        }
    }

    /// Puts a question of the agent to the user. Returns what to tell them if they are away.
    pub(super) fn ask_user(
        &mut self,
        chat_id: i64,
        q: agents::Question,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<News> {
        let run = self.runs.get_mut(&chat_id)?;
        let mut news = None;
        if run.questions.is_empty() {
            run.question_since = Some(std::time::Instant::now());
            news = Some(if q.choices.is_empty() {
                News::Asks
            } else {
                News::Question
            });
        }
        let text = if q.choices.is_empty() {
            "Claude waits for your OK."
        } else {
            let form = ChoiceForm::new(q.choices.len(), window, cx);
            run.forms.insert(q.id.clone(), form);
            "Claude has a question for you."
        };
        run.questions.push(q);
        if self.current != Some(chat_id) {
            self.chat_notice(chat_id, text.into());
        }
        news
    }

    pub(crate) fn on_agent_event(
        &mut self,
        chat_id: i64,
        ev: AgentEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.current == Some(chat_id);
        // Text streaming into a chat that is not on screen changes nothing there.
        let redraw = shown
            || self.assistant.chat == Some(chat_id)
            || !matches!(ev, AgentEvent::TextDelta(_));
        let mount_pair = self.mount.as_ref().map(|m| {
            (
                m.path.to_string_lossy().into_owned(),
                m.remote_root.to_string_lossy().into_owned(),
            )
        });
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        if ends_thought(&ev) {
            super::tool_card::stop_thinking(&mut run.tools);
        }
        let mut news = None;
        let mut lost = false;
        match ev {
            AgentEvent::Started { session_id } => {
                run.session_id = Some(session_id);
                if run.waiting {
                    run.started = std::time::Instant::now();
                    run.spent = Spent::new();
                }
                run.waiting = false;
            }
            AgentEvent::SubagentStarted {
                id,
                title,
                kind,
                prompt,
                ..
            } => {
                let title = super::subagents::title(&title, &kind);
                self.subagent_started(chat_id, id, &title, &prompt, cx);
            }
            AgentEvent::Subagent { id, event } => {
                self.subagent_event(chat_id, &id, *event, &mount_pair, window, cx);
            }
            AgentEvent::SubagentDone { id, ok, report } => {
                self.subagent_done(chat_id, &id, ok, report, cx);
            }
            AgentEvent::BackgroundCommands(now) => run.commands = now,
            AgentEvent::TurnDone { text, session_id } => {
                news = Some(News::Replied);
                run.waiting = true;
                let cost = std::mem::replace(&mut run.spent, Spent::new()).cost();
                let refused = run.denied[run.asked..].to_vec();
                let unasked = run.not_asked_yet();
                run.asked = run.denied.len();
                let buf = std::mem::take(&mut run.buf);
                let at = answer_at(&buf, &run.tools);
                let content = if buf.trim().is_empty() { text } else { buf };
                run.replied |= !content.trim().is_empty();
                let tools = std::mem::take(&mut run.tools);
                let (account, cwd) = (run.account.clone(), run.cwd.clone());
                let granted = run.granted.clone();
                if !shown {
                    self.unread.insert(chat_id);
                }
                self.save_tools(chat_id, &tools, &refused, cx);
                self.reply_finished(chat_id, &content, window, cx);
                if !content.trim().is_empty() {
                    self.save_assistant(chat_id, &account, &content, at, cost, cx);
                }
                self.ask_about_refused(chat_id, &account, &unasked, &granted, &tools);
                if let Some(sid) = session_id {
                    let cwd = cwd.to_string_lossy();
                    let _ = self.db.set_session(chat_id, account.id, &sid, &cwd);
                }
                self.refresh_usage(Some(account.id), window, cx);
                // The agent is free now, so it can take the next queued message.
                if !self.approvals.contains_key(&chat_id) {
                    self.send_next_queued(chat_id, window, cx);
                }
                self.find_changes(chat_id, false, Duration::ZERO, cx);
            }
            AgentEvent::Model(id) => {
                run.model = Some(id.clone());
                let account = run.account.clone();
                self.note_model(chat_id, &account, &id);
            }
            AgentEvent::ContextSize(n) => run.context_tokens = Some(n),
            AgentEvent::Spent(step) => run.spent.add(step),
            AgentEvent::ContextWindows(all) => {
                let window = super::context::window_of(run.model.as_deref(), &all);
                run.window = window.or(run.window);
            }
            AgentEvent::TextDelta(t) => {
                let after_tool = run.tools.last().is_some_and(|c| c.at == run.buf.len());
                push_reply_text(&mut run.buf, after_tool, &t);
            }
            AgentEvent::Thinking(text) => {
                super::tool_card::think(&mut run.tools, run.buf.len(), &text);
            }
            AgentEvent::Todo(change) => change.apply(self.todos.entry(chat_id).or_default()),
            AgentEvent::ToolUse {
                id,
                name,
                summary,
                input,
            } => {
                let summary = mount_text(&mount_pair, &summary);
                let input = mount_text(&mount_pair, &input);
                if run.tools.iter().all(|t| t.id != id) {
                    let card = ToolCard::new(id, &name, summary, input, run.buf.len());
                    run.tools.push(card);
                }
                self.tool_used(chat_id, &name);
            }
            AgentEvent::ToolResult {
                id,
                is_error,
                change,
                output,
            } => {
                if is_error && output.starts_with(agents::server::LOST) {
                    lost = true;
                }
                if let Some(t) = run.tools.iter_mut().find(|t| t.id == id) {
                    let diff = change.as_ref().map_or(&[][..], |c| &c.diff);
                    t.finish(!is_error, mount_text(&mount_pair, &output), diff);
                }
                if let Some(change) = change {
                    self.apply_change(chat_id, change, window, cx);
                }
            }
            AgentEvent::Asks(q) if q.pane().is_some() => {
                self.claude_wants_pane(chat_id, q, window, cx)
            }
            AgentEvent::Asks(q) => news = self.ask_user(chat_id, q, window, cx),
            AgentEvent::OpensPane(call) => self.claude_opens_pane(chat_id, call, window, cx),
            AgentEvent::ServersGiven { id, problem } => {
                self.claude_got_servers(chat_id, &id, problem)
            }
            AgentEvent::Reply(_) => {}
            AgentEvent::AskEnded(id) => {
                run.questions.retain(|q| q.id != id);
                run.forms.remove(&id);
                run.panes.forget(&id);
                run.question_since = Some(std::time::Instant::now());
            }
            AgentEvent::Denied(list) => {
                for d in list {
                    if !run.denied.contains(&d) {
                        run.denied.push(d);
                    }
                }
            }
            AgentEvent::InputUsed(sent) => {
                let at = run.steered.iter().position(|q| q.content() == sent);
                if let Some(q) = at.or((!run.steered.is_empty()).then_some(0)) {
                    let q = run.steered.remove(q);
                    // The reply so far answered the earlier message; the rest answers this one.
                    let buf = std::mem::take(&mut run.buf);
                    let tools = std::mem::take(&mut run.tools);
                    let account = run.account.clone();
                    let cost = std::mem::replace(&mut run.spent, Spent::new()).cost();
                    self.save_tools(chat_id, &tools, &[], cx);
                    if !buf.trim().is_empty() {
                        let at = answer_at(&buf, &tools);
                        self.save_assistant(chat_id, &account, &buf, at, cost, cx);
                    }
                    match self.db.add_message(chat_id, Role::User, &q.content(), None) {
                        Ok(m) => self.show_message(m),
                        Err(e) => self.chat_notice(chat_id, format!("Could not save message: {e}")),
                    }
                }
            }
            AgentEvent::Usage(u) => {
                let id = run.account.id;
                let rec = UsageRecord {
                    account_id: id,
                    five_hour: u.five_hour,
                    seven_day: u.seven_day,
                    five_hour_resets_at: u.five_hour_resets_at,
                    seven_day_resets_at: u.seven_day_resets_at,
                    status: u.status,
                };
                let _ = self.db.set_usage(&rec);
                if let Some(r) = self.accounts.iter_mut().find(|r| r.account.id == id) {
                    r.usage = Some(rec);
                }
            }
            AgentEvent::Done {
                text,
                is_error,
                session_id,
                ..
            } => {
                let Some(mut run) = self.runs.remove(&chat_id) else {
                    return;
                };
                news = if is_error {
                    Some(News::Failed)
                } else {
                    // One that only waited for background work had its reply reported before.
                    (!run.waiting).then_some(News::Replied)
                };
                self.end_subagents(chat_id, cx);
                if !shown {
                    self.unread.insert(chat_id);
                }
                self.requeue_unread(std::mem::take(&mut run.steered));
                // A reply changes the account's usage: read the real number again.
                self.refresh_usage(Some(run.account.id), window, cx);
                self.save_tools(chat_id, &run.tools, &run.denied, cx);
                if is_error {
                    self.summarizing.remove(&chat_id);
                    self.record_session_use(chat_id, &run);
                    self.save_partial(chat_id, &run, cx);
                    let msg = if text.is_empty() {
                        "The assistant reported an error.".into()
                    } else {
                        text
                    };
                    self.add_note(chat_id, &msg);
                    self.chat_notice(chat_id, msg);
                } else {
                    self.reply_finished(
                        chat_id,
                        if text.is_empty() { &run.buf } else { &text },
                        window,
                        cx,
                    );
                    // Everything it wrote, not only the final block (Claude's result holds just
                    // the text after the last tool call).
                    let at = answer_at(&run.buf, &run.tools);
                    let content = if run.buf.trim().is_empty() {
                        text
                    } else {
                        std::mem::take(&mut run.buf)
                    };
                    // Fine when the run only waited for background work already reported.
                    let answered = run.replied || run.used_tools() || !run.subagents.is_empty();
                    let content_empty = content.trim().is_empty();
                    if !content_empty {
                        self.save_assistant(
                            chat_id,
                            &run.account,
                            &content,
                            at,
                            run.spent.cost(),
                            cx,
                        );
                    } else if !answered && !self.last_prompt_is_command(chat_id) {
                        // Says so, and leaves the message unanswered so it can be retried.
                        self.add_note(chat_id, NO_REPLY);
                    }
                    self.explain_refused_commands(chat_id, &run);
                    if let Some(sid) = session_id.or(run.session_id.take()) {
                        let cwd = run.cwd.to_string_lossy();
                        let _ = self.db.set_session(chat_id, run.account.id, &sid, &cwd);
                        self.record_session_use(chat_id, &run);
                        if !content_empty || run.replied {
                            self.summary_written(chat_id, &run);
                        }
                        let refused = &run.not_asked_yet();
                        self.ask_about_refused(
                            chat_id,
                            &run.account,
                            refused,
                            &run.granted,
                            &run.tools,
                        );
                    }
                    if !self.approvals.contains_key(&chat_id) {
                        self.send_next_queued(chat_id, window, cx);
                    }
                    self.suggest_next(chat_id, cx);
                }
                // A queued message may have started the next run already.
                if !self.runs.contains_key(&chat_id) {
                    self.record_files(chat_id, Duration::ZERO, cx);
                    self.find_changes(chat_id, true, Duration::ZERO, cx);
                }
                self.attempt_turn_ended(chat_id, window, cx);
                self.proof_turn_ended(chat_id, window, cx);
            }
            AgentEvent::Error(e) => {
                news = Some(News::Failed);
                self.summarizing.remove(&chat_id);
                if let Some(run) = self.runs.remove(&chat_id) {
                    self.end_subagents(chat_id, cx);
                    self.record_session_use(chat_id, &run);
                    self.requeue_unread(run.steered.clone());
                    self.save_tools(chat_id, &run.tools, &run.never_ran(), cx);
                    self.save_partial(chat_id, &run, cx);
                }
                if !shown {
                    self.unread.insert(chat_id);
                }
                self.add_note(chat_id, &e);
                self.chat_notice(chat_id, e);
                // A queued message may have started the next run already.
                if !self.runs.contains_key(&chat_id) {
                    self.record_files(chat_id, Duration::ZERO, cx);
                    self.find_changes(chat_id, true, Duration::ZERO, cx);
                }
                self.attempt_turn_ended(chat_id, window, cx);
                self.proof_turn_ended(chat_id, window, cx);
            }
        }
        // Last, when it is known whether a queued message went out.
        if let Some(there) = lost.then(|| self.server_of(Some(chat_id))).flatten() {
            self.lost_server(&there.host);
        }
        if let Some(news) = news {
            self.notify_away(chat_id, news, window, cx);
        }
        if redraw {
            cx.notify();
        }
    }

    // ---- agent changes ----

    pub(super) fn apply_change(
        &mut self,
        chat_id: i64,
        change: agents::FileChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut change = change;
        change.path = self.agent_to_workspace(&change.path);
        let path = change.path.clone();
        // So that each function can be undone, and is judged by Proof view, on its own.
        if change.created {
            let hunks = change.hunks.into_iter();
            change.hunks = hunks
                .flat_map(|h| crate::proof::pieces_of_new(&path, h))
                .collect();
        } else if !crate::proof::is_prose(&path) {
            change.hunks = change
                .hunks
                .into_iter()
                .flat_map(agents::Hunk::split)
                .collect();
        }
        let earlier_reply = self.changed_before(chat_id, &path);
        let rows = self.changes.entry(chat_id).or_default();
        match rows.iter_mut().find(|c| c.path == path) {
            Some(row) => {
                // A file made in this reply stays a new one, with what it holds now.
                let untouched = row.created && !row.reverted && !row.hunks.iter().any(|h| h.1);
                if untouched && !earlier_reply {
                    let hunks: Vec<_> = row.hunks.iter().map(|(h, _)| h.clone()).collect();
                    if let Some(now) = crate::proof::edited_new(&path, &hunks, &change.hunks) {
                        row.hunks.clear();
                        row.diff.clear();
                        change.diff = now.iter().flat_map(|h| h.lines.clone()).collect();
                        change.hunks = now;
                    }
                }
                row.diff.extend(change.diff);
                row.hunks
                    .extend(change.hunks.into_iter().map(|h| (h, false)));
                row.reverted = false;
            }
            None => rows.push(ChangeRow {
                path: path.clone(),
                original: change.original,
                created: change.created,
                diff: change.diff,
                hunks: change.hunks.into_iter().map(|h| (h, false)).collect(),
                show_diff: None,
                reverted: false,
                restored: false,
                found: None,
            }),
        }
        self.changes_touched(chat_id);
        self.wrote_file(&path, Some(chat_id), cx);
        self.keep_change(chat_id, &path);
        self.refresh_after_disk_change(&path, window, cx);
    }

    /// Undoes one hunk of an agent change, leaving the rest of the file (and any edits made
    /// since) alone.
    pub(crate) fn revert_hunk(
        &mut self,
        row: usize,
        hunk: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat_id) = self.current else {
            return;
        };
        let change = self.shown_changes().get(row).filter(|c| !c.reverted);
        let Some((path, h)) = change.and_then(|c| {
            Some((
                c.path.clone(),
                c.hunks.get(hunk).filter(|h| !h.1)?.0.clone(),
            ))
        }) else {
            return;
        };
        if self.tabs.iter().any(|t| t.path == path && t.dirty) {
            self.editor_notice = format!(
                "Save or discard your edits to “{}” before reverting part of the agent's change.",
                super::files::file_name(&path)
            );
            cx.notify();
            return;
        }
        let remote = match self.files_of(chat_id) {
            Ok(remote) => remote,
            Err(why) => {
                self.editor_notice = why;
                cx.notify();
                return;
            }
        };
        let undone = h.clone();
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let res = bridge::run(async move {
                let (text, _) = super::files::read_text(remote.clone(), &p).await?;
                let updated = h.revert_in(&text).map_err(str::to_owned)?;
                match remote {
                    Some(r) => r
                        .write_file(&p.to_string_lossy(), updated.as_bytes(), None)
                        .await
                        .map(|_| ())
                        .map_err(|e| e.to_string()),
                    None => crate::workspace::save_file(&p, &updated)
                        .await
                        .map_err(|e| e.to_string()),
                }
            })
            .await
            .and_then(|r| r);
            this.update_in(cx, |this, window, cx| match res {
                Ok(()) => {
                    // Found again by path and content: a new turn may have replaced the list
                    // while the file was being written.
                    if let Some(h) = this
                        .changes
                        .get_mut(&chat_id)
                        .and_then(|rows| rows.iter_mut().find(|c| c.path == path))
                        .and_then(|c| c.hunks.iter_mut().find(|(x, done)| !done && *x == undone))
                    {
                        h.1 = true;
                    }
                    this.changes_touched(chat_id);
                    this.wrote_file(&path, Some(chat_id), cx);
                    this.keep_change(chat_id, &path);
                    this.proof_outdated(chat_id);
                    this.editor_notice.clear();
                    this.refresh_after_disk_change(&path, window, cx);
                    cx.notify();
                }
                Err(e) => {
                    this.editor_notice = format!(
                        "Could not revert that part of {}: {e}",
                        super::files::file_name(&path)
                    );
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn revert_change(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current else {
            return;
        };
        let Some(row) = self.shown_changes().get(i).filter(|c| !c.reverted) else {
            return;
        };
        if self.tabs.iter().any(|t| t.path == row.path && t.dirty) {
            self.editor_notice = format!(
                "Save or discard your edits to “{}” before reverting the agent's change.",
                super::files::file_name(&row.path)
            );
            cx.notify();
            return;
        }
        if row.found.is_some() {
            self.revert_found(chat_id, i, cx);
            return;
        }
        // Putting the whole file back would also undo what another chat did to it since:
        // take out only this chat's parts then. The same after a restart.
        let by_parts = row.restored || changed_elsewhere(&self.changes, chat_id, &row.path);
        let missing = if by_parts {
            row.hunks.is_empty()
        } else {
            row.original.is_none() && !row.created
        };
        if missing {
            let name = super::files::file_name(&row.path);
            self.editor_notice = if row.hunks.is_empty() {
                format!("The agent's CLI did not report enough about “{name}” to put it back. Source Control may still have the earlier version.")
            } else {
                format!("The agent's CLI did not report what “{name}” held before, so it cannot be put back as a whole. Undo its parts one by one instead.")
            };
            cx.notify();
            return;
        }
        let (path, original) = (row.path.clone(), row.original.clone());
        let parts: Option<Vec<agents::Hunk>> = if by_parts {
            let kept = row.hunks.iter().filter(|(_, done)| !done);
            Some(kept.map(|(h, _)| h.clone()).collect())
        } else {
            None
        };
        let created = row.created;
        let remote = match self.files_of(chat_id) {
            Ok(remote) => remote,
            Err(why) => {
                self.editor_notice = why;
                cx.notify();
                return;
            }
        };
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let res = bridge::run(async move {
                let original = if let Some(parts) = parts {
                    let (text, _) = super::files::read_text(remote.clone(), &p).await?;
                    crate::disk_changes::without_parts(&text, &parts, created)?
                } else {
                    original
                };
                if let Some(r) = remote {
                    let ps = p.to_string_lossy().into_owned();
                    return match original {
                        Some(text) => r.write_file(&ps, text.as_bytes(), None).await.map(|_| ()),
                        None => match r.trash(&ps).await {
                            Err(remote::RemoteError::NoTrash) => {
                                return Err("the server has no trash for this place. Delete it in the file tree instead".into());
                            }
                            done => done,
                        },
                    }
                    .map_err(|e| e.to_string());
                }
                match original {
                    Some(text) => crate::workspace::save_file(&p, &text)
                        .await
                        .map_err(|e| e.to_string()),
                    // A file the agent created goes to the trash, so undoing can be undone.
                    None => tokio::task::spawn_blocking(move || {
                        trash::delete(&p)
                            .map_err(|e| format!("could not move it to the trash: {e}"))
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r),
                }
            })
            .await
            .and_then(|r| r);
            this.update_in(cx, |this, window, cx| match res {
                Ok(()) => {
                    this.change_reverted(chat_id, &path, cx);
                    this.refresh_after_disk_change(&path, window, cx);
                    cx.notify();
                }
                Err(e) => {
                    this.editor_notice =
                        format!("Could not revert {}: {e}", super::files::file_name(&path));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

/// How many of the newest messages the chat shows at first, and how many more each "show
/// earlier" adds. Every shown message is laid out again on every render, so a long chat
/// made every click in the app slower.
pub(crate) const CHAT_WINDOW: usize = 24;

/// Under a reply in which Cursor refused commands. Names the setting as the settings page does.
const CURSOR_REFUSED: &str = "Cursor refused to run commands. To allow all of them, turn on “Cursor may run shell commands” in Settings, under Chat and agent.";

/// Whether a chat other than `chat_id` also changed `path` in its latest turn.
pub(super) fn changed_elsewhere(
    changes: &std::collections::HashMap<i64, Vec<ChangeRow>>,
    chat_id: i64,
    path: &std::path::Path,
) -> bool {
    changes
        .iter()
        .filter(|(id, _)| **id != chat_id)
        .any(|(_, rows)| rows.iter().any(|c| c.path == path && !c.reverted))
}

/// The calls that go into the history, each with its line there. `keep`: the thoughts too.
pub(super) fn tool_lines<'a>(
    tools: &'a [ToolCard],
    denied: &[agents::Denial],
    keep: bool,
) -> Vec<(&'a ToolCard, String)> {
    tools
        .iter()
        // What was still thought about when the reply was stopped has no line.
        .filter(|t| !t.summary.is_empty() && !t.is_todo() && (keep || !t.is_thought()))
        .map(|t| {
            let mark = if super::choices::is_skipped(&t.summary) {
                ""
            } else if denied.iter().any(|d| d.tool_use_id == t.id) {
                REFUSED
            } else if t.ok == Some(false) {
                FAILED
            } else {
                ""
            };
            (t, format!("{}{mark}", t.summary))
        })
        .collect()
}

/// Puts `first` in front of `queue`, keeping both orders.
pub(crate) fn put_first(queue: &mut Vec<Queued>, first: Vec<Queued>) {
    queue.splice(0..0, first);
}

/// Ends a reply that an error cut short (it still counts as unanswered).
const CUT_SHORT: &str = "\n\n[stopped by an error]";

/// Stored when the agent ended its turn without a word.
const NO_REPLY: &str = "The assistant ended without a reply";

/// Ends a reply the user stopped.
const STOPPED: &str = "\n\n[stopped]";

/// Ends a reply that the app was closed on.
pub(super) const CLOSED: &str = "\n\n[stopped: the app was closed]";

/// Whether the user, or closing the app, ended this reply early.
pub(crate) fn was_stopped(reply: &str) -> bool {
    reply.ends_with(STOPPED) || reply.ends_with(CLOSED)
}

/// Whether a reply ended before it was done, for any reason.
pub(super) fn was_cut_off(reply: &str) -> bool {
    was_stopped(reply) || reply.ends_with(CUT_SHORT)
}

/// Whether `account_id` gave the last reply, so its CLI session has the whole conversation.
pub(crate) fn continues_on(msgs: &[ChatMessage], account_id: i64) -> bool {
    msgs.iter()
        .rev()
        .find(|m| !matches!(m.role, Role::Note | Role::Tool))
        .is_some_and(|m| m.role == Role::Assistant && m.account_id == Some(account_id))
}

/// The last user message, if nothing answered it: after it come only tool cards, notes, or
/// a reply an error cut short.
pub(crate) fn unanswered(msgs: &[ChatMessage]) -> Option<usize> {
    let at = msgs.iter().rposition(|m| m.role == Role::User)?;
    msgs[at + 1..]
        .iter()
        .all(|m| match m.role {
            Role::Tool | Role::Note => true,
            Role::Assistant => m.content.ends_with(CUT_SHORT) || m.content.ends_with(CLOSED),
            Role::User => false,
        })
        .then_some(at)
}

/// Whether an event says that the model goes on from thinking to something else.
fn ends_thought(ev: &AgentEvent) -> bool {
    matches!(
        ev,
        AgentEvent::TextDelta(_)
            | AgentEvent::ToolUse { .. }
            | AgentEvent::InputUsed(_)
            | AgentEvent::Asks(_)
            | AgentEvent::TurnDone { .. }
            | AgentEvent::Done { .. }
            | AgentEvent::Error(_)
    )
}

/// Adds streamed reply text. Text that resumes after a tool call starts a new paragraph, so
/// the parts written between tool calls do not run together.
pub(crate) fn push_reply_text(buf: &mut String, after_tool: bool, t: &str) {
    if after_tool && !buf.is_empty() && !buf.ends_with("\n\n") {
        let t0 = buf.trim_end_matches([' ', '\t']).len();
        buf.truncate(t0);
        buf.push_str(if buf.ends_with('\n') { "\n" } else { "\n\n" });
        buf.push_str(t.trim_start_matches(['\n', ' ']));
        return;
    }
    buf.push_str(t);
}

/// Most files attached to one message.
const MAX_ATTACHMENTS: usize = 12;

/// The message with a closing note naming the attached files (after the text, so a leading
/// `/skill` still works).
pub(crate) fn with_attachments(text: &str, files: &[String]) -> String {
    if files.is_empty() {
        return text.to_string();
    }
    let list: Vec<String> = files.iter().map(|f| format!("`{f}`")).collect();
    format!("{text}{ATTACHED_NOTE}{}", list.join(", "))
}

const ATTACHED_NOTE: &str = "\n\nAttached files (read them if they matter): ";

/// Text from a program, made unable to attach files by itself.
pub(crate) fn without_attached_note(text: &str) -> String {
    text.replace(ATTACHED_NOTE.trim(), "Attached files:")
}

/// The attached files named in a message's closing note (see `with_attachments`).
fn attached_files(text: &str) -> Vec<&str> {
    let Some(at) = text.rfind(ATTACHED_NOTE) else {
        return Vec::new();
    };
    let list = &text[at + ATTACHED_NOTE.len()..];
    if list.contains('\n') {
        return Vec::new();
    }
    list.split('`').skip(1).step_by(2).collect()
}

/// The image files attached to a message, made absolute against `base` (attachments inside
/// the open folder are stored relative to it).
pub(crate) fn attached_images(text: &str, base: &std::path::Path) -> Vec<PathBuf> {
    attached_files(text)
        .into_iter()
        .map(|f| base.join(f))
        .filter(|p| agents::images::is_image(p))
        .collect()
}

/// Sorts what is attached to a message for a server. Files of this computer have their whole path:
/// images are given to the CLI, others are uploaded. The server's own the agent reads itself.
fn files_for_server(text: String) -> (Vec<PathBuf>, Vec<PathBuf>, String) {
    let here = |f: &&str| std::path::Path::new(f).is_absolute();
    let files = attached_files(&text);
    let (images, others): (Vec<PathBuf>, _) = files
        .iter()
        .filter(|f| here(f))
        .map(PathBuf::from)
        .partition(|p| agents::images::is_image(p));
    if images.is_empty() {
        return (images, others, text);
    }
    let left: Vec<String> = files
        .iter()
        .filter(|f| !(here(f) && agents::images::is_image(std::path::Path::new(f))))
        .map(|f| f.to_string())
        .collect();
    let body = text.rfind(ATTACHED_NOTE).map_or(&*text, |at| &text[..at]);
    let text = with_attachments(body, &left);
    (images, others, text)
}

/// The message with its attached images left out of the closing note, for a CLI that is
/// given the images themselves (so it does not try to open the files as well).
pub(crate) fn without_attached_images(text: &str) -> String {
    let files = attached_files(text);
    let others: Vec<String> = files
        .iter()
        .filter(|f| !agents::images::is_image(std::path::Path::new(f)))
        .map(|f| f.to_string())
        .collect();
    if others.len() == files.len() {
        return text.to_string();
    }
    let body = text.rfind(ATTACHED_NOTE).map_or(text, |at| &text[..at]);
    with_attachments(body, &others)
}

/// A stored message split into what was typed and the files it attached.
pub(crate) fn split_attachments(content: &str) -> (String, Vec<String>) {
    let files: Vec<String> = attached_files(content)
        .into_iter()
        .map(String::from)
        .collect();
    if files.is_empty() {
        return (content.to_string(), files);
    }
    let body = content
        .rfind(ATTACHED_NOTE)
        .map_or(content, |at| &content[..at]);
    (body.to_string(), files)
}

/// Whether the agent went on to use other tools successfully after each refused call, which
/// is what happens when it finds another way. Unknown ids count as not worked around.
pub(crate) fn worked_around(tools: &[ToolCard], denials: &[agents::Denial]) -> bool {
    !denials.is_empty()
        && denials.iter().all(|d| {
            tools
                .iter()
                .position(|t| !d.tool_use_id.is_empty() && t.id == d.tool_use_id)
                .is_some_and(|i| {
                    let mut later = tools[i + 1..].iter();
                    later.any(|t| t.ok == Some(true) && !t.is_thought())
                })
        })
}

/// Whether all of `denied` was allowed for this very run, so that allowing it does not help.
pub(crate) fn refused_again(denied: &[agents::Denial], granted: &[agents::Denial]) -> bool {
    !denied.is_empty()
        && denied
            .iter()
            .all(|d| !d.detail.is_empty() && granted.iter().any(|g| d.repeats(g)))
}

/// How long a question must have been on screen before it can be answered.
pub(super) const UNREAD: std::time::Duration = std::time::Duration::from_millis(500);

/// The rules that allow a call from now on, if that is what the user chose and it can be.
fn lasting_rules_for(choice: Approval, d: &agents::Denial) -> Vec<String> {
    match choice {
        // The whole program: the user agreed to run it, and it can do more than its tools.
        Approval::Always if is_pane_rule(&d.tool) => d.everything_rule().into_iter().collect(),
        Approval::Always if !d.is_removal() => d.lasting_rules(),
        _ => Vec::new(),
    }
}

/// Rules for the turn that follows an answer, for what the saved ones do not cover. Those for a
/// pane always: a program that is not in the list has no saved ones.
fn rules_for_turn(choice: Approval, denials: &[agents::Denial]) -> Vec<String> {
    denials
        .iter()
        .flat_map(|d| {
            let lasting = lasting_rules_for(choice, d);
            if lasting.is_empty() {
                vec![d.once_rule()]
            } else if is_pane_rule(&d.tool) {
                lasting
            } else {
                Vec::new()
            }
        })
        .collect()
}

/// The label of the button for a lasting yes.
pub(crate) fn always_label(calls: &[agents::Denial]) -> &'static str {
    if calls.iter().all(|d| is_pane_rule(&d.tool)) {
        "Always allow this program"
    } else {
        "Always allow this"
    }
}

/// What the bar says about a call the agent waits with.
pub(crate) fn question_title(
    call: &agents::Denial,
    account: &str,
    first_command: bool,
    server: Option<&str>,
) -> String {
    let there = server.filter(|_| agents::server::is_for_server(&call.tool));
    if let Some(on) = there {
        return if call.is_removal() {
            format!("Claude wants to delete something on {on}. Allow it?")
        } else if call.is_shell() {
            format!("Claude wants to run this on {on}. Allow it?")
        } else if call.is_edit() {
            format!("Claude wants to change this file on {on}. Allow it?")
        } else {
            format!("Claude wants to use {} on {on}. Allow it?", call.tool)
        };
    }
    if call.is_removal() {
        "Claude wants to delete something. Allow it?".into()
    } else if first_command && call.is_shell() {
        format!("First command from “{account}” on this PC. Allow it?")
    } else if call.is_shell() {
        "Claude wants to run this. Allow it?".into()
    } else if call.is_edit() {
        "Claude wants to change this file. Allow it?".into()
    } else {
        format!("Claude wants to use {}. Allow it?", tool_words(&call.tool))
    }
}

/// `mcp__unreal__list_assets` -> `list_assets (unreal)`.
fn tool_words(tool: &str) -> String {
    match tool.strip_prefix("mcp__").and_then(|t| t.split_once("__")) {
        Some((server, name)) => format!("{name} ({server})"),
        None => tool.to_string(),
    }
}

/// What the bar above the composer says about refused calls. That the agent went on does not
/// mean it reached the same goal, so it does not say so.
pub(crate) fn refused_title(p: &super::PendingApproval, first_command: bool) -> String {
    let removals = p.denials.iter().filter(|d| d.is_removal()).count();
    if p.protected {
        "You allowed this, but Claude Code protects it and refused it again. If you want it, do it yourself:".into()
    } else if p.worked_around && removals == p.denials.len() {
        "This was not run, because it deletes something. Claude went on without it:".into()
    } else if p.worked_around {
        "This was refused. Claude went on with something else:".into()
    } else if removals > 0 {
        "Claude wants to delete something. Allow it?".into()
    } else if first_command {
        format!(
            "First command from “{}” on this PC. Allow it?",
            p.account.name
        )
    } else {
        "Claude needs your OK for:".into()
    }
}

/// The message that resumes the session after the user allowed refused calls.
pub(crate) fn resume_prompt(denials: &[agents::Denial]) -> String {
    let what: Vec<String> = denials
        .iter()
        .take(5)
        .map(|d| {
            if d.detail.is_empty() {
                format!("- {}", d.tool)
            } else {
                format!(
                    "- {}: {}",
                    d.tool,
                    d.detail.chars().take(200).collect::<String>()
                )
            }
        })
        .collect();
    format!(
        "The user now allows what was refused:\n{}\nIf you already did this another way, do not do it again; just say so in one line. Otherwise carry on and finish the task.",
        what.join("\n")
    )
}

/// Marks at the end of a stored tool line.
const FAILED: &str = " (failed)";
const REFUSED: &str = " (refused)";

/// Whether a stored tool line is about a call that did not do its work.
pub(crate) fn tool_failed(line: &str) -> bool {
    line.ends_with(FAILED) || line.ends_with(REFUSED)
}

/// How the user answered a refused command.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Approval {
    Once,
    Always,
    Everything,
    Deny,
}

/// Shows server paths instead of mount paths in a line of agent output.
pub(super) fn mount_text(pair: &Option<(String, String)>, s: &str) -> String {
    match pair {
        Some((mount, root)) => s.replace(mount.as_str(), root),
        None => s.to_string(),
    }
}

/// User and assistant turns for the transcript builder (notes and tools are skipped, but not what
/// the user answered to a question).
pub(crate) fn turns_of(msgs: &[ChatMessage]) -> Vec<Turn> {
    msgs.iter()
        .filter_map(|m| {
            let speaker = match m.role {
                Role::User => Speaker::User,
                Role::Assistant => Speaker::Assistant,
                Role::Tool if super::choices::is_answer(&m.content) => Speaker::User,
                Role::Note | Role::Tool => return None,
            };
            Some(Turn {
                speaker,
                text: m.content.clone(),
            })
        })
        .collect()
}

pub(crate) fn title_from(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let mut t: String = line.chars().take(40).collect();
    if line.chars().count() > 40 {
        t.push('…');
    }
    t
}

/// The message is the app's own `/clear` command (not sent to the agent).
pub(crate) fn is_clear_command(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("/clear")
}

/// The message is the app's own `/usage` command: show the limits card (not sent to the agent).
pub(crate) fn is_usage_command(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("/usage")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str, ok: Option<bool>) -> ToolCard {
        let mut card = ToolCard::new(id.into(), "Bash", "Bash x".into(), String::new(), 0);
        card.ok = ok;
        card
    }

    fn denial(id: &str, detail: &str) -> agents::Denial {
        agents::Denial {
            tool: "Bash".into(),
            detail: detail.into(),
            tool_use_id: id.into(),
        }
    }

    #[core::prelude::v1::test]
    fn a_server_gets_only_files_of_this_computer_from_us() {
        let here = |n: &str| std::env::temp_dir().join(n).to_string_lossy().into_owned();
        let (photo, notes) = (here("a.png"), here("notes.txt"));
        let all = [
            photo.clone(),
            notes.clone(),
            "src/b.png".into(),
            "c.rs".into(),
        ];
        let (images, uploads, text) = files_for_server(with_attachments("Look", &all));
        assert_eq!(images, [PathBuf::from(photo)]);
        assert_eq!(uploads, [PathBuf::from(&notes)]);
        let left = [notes, "src/b.png".into(), "c.rs".into()];
        assert_eq!(text, with_attachments("Look", &left));
        assert_eq!(files_for_server("Hi".into()).2, "Hi");
    }

    #[core::prelude::v1::test]
    fn a_question_says_on_which_server() {
        let call = |tool: &str, detail: &str| agents::Denial {
            tool: tool.into(),
            detail: detail.into(),
            tool_use_id: String::new(),
        };
        let title = |c| question_title(&c, "Work", false, Some("me@box"));
        assert!(title(call("Bash", "make")).contains("on me@box"));
        assert!(title(call("Bash", "rm x")).contains("delete something on me@box"));
        assert!(title(call("Edit", "a")).contains("on me@box"));
        // Runs here.
        assert!(!title(call("WebFetch", "https://x")).contains("me@box"));
    }

    #[core::prelude::v1::test]
    fn a_question_says_what_kind_of_call_waits() {
        let call = |tool: &str, detail: &str| agents::Denial {
            tool: tool.into(),
            detail: detail.into(),
            tool_use_id: String::new(),
        };
        let title = |c: &agents::Denial, first| question_title(c, "Work", first, None);
        assert!(title(&call("Bash", "make && rm a"), true).contains("delete"));
        assert!(title(&call("Bash", "make"), true).contains("“Work”"));
        assert!(title(&call("Write", "/a"), true).contains("change this file"));
        assert!(title(&call("mcp__unreal__list", ""), false).contains("list (unreal)"));
    }

    #[core::prelude::v1::test]
    fn sees_when_the_agent_found_another_way() {
        let edited = [card("a", Some(false)), card("b", Some(true))];
        assert!(worked_around(&edited, &[denial("a", "sed -i x f")]));
        let gave_up = [card("b", Some(true)), card("a", Some(false))];
        assert!(!worked_around(&gave_up, &[denial("a", "sed -i x f")]));
        let failed_after = [card("a", Some(false)), card("b", Some(false))];
        assert!(!worked_around(&failed_after, &[denial("a", "x")]));
        assert!(!worked_around(&edited, &[denial("", "x")]));
        assert!(!worked_around(&edited, &[]));
        assert!(!worked_around(
            &edited,
            &[denial("a", "x"), denial("missing", "y")]
        ));
    }

    #[core::prelude::v1::test]
    fn stored_tool_lines_tell_whether_they_failed() {
        assert!(tool_failed("Bash make (failed)") && tool_failed("Bash rm x (refused)"));
        assert!(!tool_failed("Bash make") && !tool_failed("Bash echo (failed) x"));
    }

    #[core::prelude::v1::test]
    fn knows_when_allowing_did_not_help() {
        let (a, b) = (denial("1", "mkdir .claude/x"), denial("2", "make"));
        let again = denial("9", "mkdir .claude/x");
        assert!(!refused_again(
            &[again.clone(), b.clone()],
            std::slice::from_ref(&a)
        ));
        assert!(refused_again(&[again], &[a, b]));
        assert!(!refused_again(&[denial("1", "make")], &[]));
        assert!(!refused_again(&[], &[]));
    }

    #[core::prelude::v1::test]
    fn every_yes_to_a_tool_of_a_pane_counts_for_the_turn_that_follows() {
        let tool = |name: &str| agents::Denial {
            tool: name.into(),
            detail: String::new(),
            tool_use_id: String::new(),
        };
        let calls = [tool("mcp__pane-map__look"), tool("mcp__github__list")];
        let both = ["mcp__pane-map__look", "mcp__github__list"];
        assert_eq!(rules_for_turn(Approval::Once, &calls), both);
        assert_eq!(rules_for_turn(Approval::Everything, &calls), both);
        // For good, a pane is allowed as a whole.
        assert_eq!(rules_for_turn(Approval::Always, &calls), ["mcp__pane-map"]);
        let lasting = |d| lasting_rules_for(Approval::Always, d);
        assert_eq!(lasting(&calls[0]), ["mcp__pane-map"]);
        assert_eq!(lasting(&calls[1]), [both[1]]);
    }

    #[core::prelude::v1::test]
    fn the_bar_does_not_claim_a_deletion_was_done() {
        let title = |cmd: &str, worked_around, protected| {
            let p = super::super::PendingApproval {
                account: Account {
                    id: 1,
                    name: "Work".into(),
                    provider: Provider::Claude,
                    dir: String::new(),
                },
                denials: vec![denial("a", cmd)],
                worked_around,
                protected,
            };
            refused_title(&p, false)
        };
        assert!(title("make && rm x", true, false).contains("not run"));
        assert!(title("rm x", false, false).contains("wants to delete"));
        assert!(title("sed -i x f", true, false).contains("something else"));
        assert!(title("make", false, false).contains("your OK"));
        assert!(title("mkdir .claude/x", false, true).contains("protects"));
    }

    #[core::prelude::v1::test]
    fn resume_prompt_names_what_was_allowed() {
        let p = resume_prompt(&[denial("a", "npm test")]);
        assert!(p.contains("- Bash: npm test"));
        assert!(p.contains("another way"));
    }

    #[core::prelude::v1::test]
    fn recognises_only_a_bare_clear() {
        assert!(is_clear_command("/clear"));
        assert!(is_clear_command("  /CLEAR \n"));
        assert!(!is_clear_command("/clear the cache please"));
        assert!(!is_clear_command("clear"));
        assert!(!is_clear_command("/clearer"));
        assert!(is_usage_command(" /Usage\n"));
        assert!(!is_usage_command("/usage please"));
        assert!(!is_usage_command("/usages"));
    }

    fn msg(role: Role, content: &str) -> ChatMessage {
        ChatMessage {
            id: 0,
            chat_id: 1,
            role,
            content: content.into(),
            account_id: None,
            account_name: None,
            detail: false,
            answer_at: 0,
            created_at: 0,
            bookmarked: false,
            cost: None,
        }
    }

    #[core::prelude::v1::test]
    fn a_reply_cut_short_still_counts_as_unanswered() {
        let closed = format!("half an answer{CLOSED}");
        assert_eq!(
            unanswered(&[msg(Role::User, "q"), msg(Role::Assistant, &closed)]),
            Some(0)
        );
        let cut = format!("half an answer{CUT_SHORT}");
        assert_eq!(unanswered(&[msg(Role::User, "q")]), Some(0));
        assert_eq!(
            unanswered(&[
                msg(Role::User, "q"),
                msg(Role::Tool, "Read a"),
                msg(Role::Assistant, &cut)
            ]),
            Some(0)
        );
        assert_eq!(
            unanswered(&[msg(Role::User, "q"), msg(Role::Assistant, "done")]),
            None
        );
        assert_eq!(unanswered(&[]), None);
    }

    #[core::prelude::v1::test]
    fn finds_attached_images_and_leaves_them_out_of_the_note() {
        let base = std::path::Path::new("/w");
        let m = with_attachments(
            "look",
            &["/data/p.png".into(), "src/a.rs".into(), "img/b.JPG".into()],
        );
        assert_eq!(
            attached_images(&m, base),
            [PathBuf::from("/data/p.png"), PathBuf::from("/w/img/b.JPG")]
        );
        assert_eq!(
            without_attached_images(&m),
            with_attachments("look", &["src/a.rs".into()])
        );
        let only = with_attachments("look", &["/data/p.png".into()]);
        assert_eq!(without_attached_images(&only), "look");
        assert!(attached_images("no note here", base).is_empty());
        assert_eq!(without_attached_images("plain"), "plain");
    }

    #[core::prelude::v1::test]
    fn edited_messages_get_their_attachments_back() {
        let m = with_attachments("fix this", &["a.rs".into(), "/tmp/p.png".into()]);
        assert_eq!(
            split_attachments(&m),
            (
                "fix this".to_string(),
                vec!["a.rs".to_string(), "/tmp/p.png".to_string()]
            )
        );
        assert_eq!(split_attachments("plain"), ("plain".to_string(), vec![]));
    }

    #[core::prelude::v1::test]
    fn text_after_a_tool_starts_a_new_paragraph() {
        let mut b = String::new();
        push_reply_text(&mut b, false, "Let me check.");
        push_reply_text(&mut b, true, "Found it.");
        assert_eq!(b, "Let me check.\n\nFound it.");
        push_reply_text(&mut b, false, " More");
        assert_eq!(b, "Let me check.\n\nFound it. More");
        let mut c = "Line\n".to_string();
        push_reply_text(&mut c, true, "\nNext");
        assert_eq!(c, "Line\n\nNext");
        let mut d = String::new();
        push_reply_text(&mut d, true, "First");
        assert_eq!(d, "First");
    }

    #[core::prelude::v1::test]
    fn attachments_go_after_the_text() {
        assert_eq!(with_attachments("hi", &[]), "hi");
        let m = with_attachments("/review this", &["src/a.rs".into(), "b.md".into()]);
        assert!(m.starts_with("/review this\n\n"));
        assert!(m.ends_with("`src/a.rs`, `b.md`"));
    }

    #[core::prelude::v1::test]
    fn notes_and_tools_are_not_replayed() {
        let turns = turns_of(&[
            msg(Role::User, "hi"),
            msg(Role::Note, "Continued on b"),
            msg(Role::Tool, "Read a.txt"),
            msg(Role::Assistant, "hello"),
        ]);
        assert_eq!(turns.len(), 2);
    }

    #[core::prelude::v1::test]
    fn answers_to_questions_are_replayed_as_the_users() {
        let turns = turns_of(&[
            msg(Role::User, "hi"),
            msg(Role::Tool, "You answered: Red or blue? → Blue"),
            msg(Role::Assistant, "Blue it is."),
        ]);
        assert_eq!(turns.len(), 3);
        assert!(matches!(turns[1].speaker, Speaker::User));
        assert!(turns[1].text.contains("Blue"));
    }

    #[core::prelude::v1::test]
    fn unread_messages_go_back_to_the_front_of_the_queue_in_order() {
        let q = |t: &str| Queued {
            chat_id: 1,
            text: t.into(),
            files: vec![],
        };
        let mut queue = vec![q("later")];
        put_first(&mut queue, vec![q("a"), q("b")]);
        let texts: Vec<&str> = queue.iter().map(|q| q.text.as_str()).collect();
        assert_eq!(texts, ["a", "b", "later"]);
        let with_file = Queued {
            files: vec!["src/x.rs".into()],
            ..q("look")
        };
        assert_eq!(
            with_file.content(),
            with_attachments("look", &with_file.files)
        );
    }

    #[core::prelude::v1::test]
    fn sees_when_another_chat_changed_the_same_file() {
        let row = |path: &str, reverted| ChangeRow {
            path: path.into(),
            original: None,
            created: false,
            diff: vec![],
            hunks: vec![],
            show_diff: None,
            reverted,
            restored: false,
            found: None,
        };
        let mut changes = std::collections::HashMap::new();
        changes.insert(1, vec![row("/a", false), row("/b", false)]);
        changes.insert(2, vec![row("/b", true), row("/c", false)]);
        let elsewhere = |chat, p: &str| changed_elsewhere(&changes, chat, std::path::Path::new(p));
        assert!(!elsewhere(1, "/a"));
        assert!(elsewhere(2, "/a"));
        assert!(!elsewhere(1, "/b"), "undone changes do not count");
        assert!(elsewhere(2, "/b"));
    }

    #[core::prelude::v1::test]
    fn titles_are_truncated() {
        assert_eq!(title_from("short"), "short");
        assert_eq!(title_from(&"x".repeat(60)).chars().count(), 41);
    }
}
