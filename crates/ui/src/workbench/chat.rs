//! Chat logic: sending, resuming vs. replaying, agent events, retry.
use super::{ActiveRun, ChangeRow, Queued, Status, ToolCard, Workbench};
use crate::bridge;
use agents::transcript::{self, Speaker, Turn};
use agents::{AgentEvent, RunRequest};
use gpui_kit::*;
use std::path::PathBuf;
use store::{Account, Message as ChatMessage, Provider, Role, UsageRecord};

impl Workbench {
    pub(crate) fn refresh_chats(&mut self, cx: &mut Context<Self>) {
        let q = self.search_input.read(cx).value().trim().to_string();
        self.chats = if q.is_empty() {
            self.db.list_chats()
        } else {
            self.db.search_chats(&q)
        }
        .unwrap_or_default();
        self.sub_parents
            .extend(super::subagents::parents(&self.chats));
        cx.notify();
    }

    pub(crate) fn reload_messages(&mut self) {
        self.messages = match self.current {
            Some(id) => self.db.messages(id).unwrap_or_default(),
            None => Vec::new(),
        };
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
        self.approvals.remove(&id);
        self.grants.remove(&id);
        self.idle_choices.remove(&id);
        self.chat_options.remove(&Some(id));
        self.computer.forget(id);
        self.changes.remove(&id);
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
        let shown = self
            .chat_home
            .as_deref()
            .or(self.workspace.as_deref())
            .and_then(|w| path.strip_prefix(w).ok())
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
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
        let handle = self.chat_scroll.clone();
        window.on_next_frame(move |window, _| {
            handle.scroll_to_bottom();
            window.on_next_frame(move |_, _| handle.scroll_to_bottom());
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
        if self.run_here().is_some() {
            self.hold_message(text, now, window, cx);
            return;
        }
        let files = self.attachments.clone();
        if self.dispatch(self.current, text, &files, window, cx) {
            self.attachments.clear();
            self.chat_input
                .update(cx, |s, cx| s.set_value("", window, cx));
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
        cx.notify();
    }

    /// Gets `q` to the agent now: into the running turn when the CLI takes messages (Claude),
    /// otherwise by stopping the reply and sending it as the next prompt.
    pub(crate) fn steer(&mut self, q: Queued, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_edit(q.chat_id);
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

    fn run_setup(&self, chat_id: i64, account: &Account) -> super::RunSetup {
        super::RunSetup {
            account: account.id,
            choice: self.choice_for(Some(chat_id), account.provider),
            allow_edits: self.allow_edits,
            rules: self.standing_rules(account.id),
            computer: self.computer_on(chat_id, account.provider),
        }
    }

    /// What this account's agent may do without asking, in every turn.
    fn standing_rules(&self, account_id: i64) -> Vec<String> {
        let mut rules = self.settings.allowed_tools.clone();
        if self.settings.commands_free(account_id) {
            rules.extend(agents::free_tools(self.allow_edits));
        }
        rules.extend(self.mcp.trusted_rules());
        rules
    }

    /// The chat's run only waits for background work, and the user has picked another account,
    /// model or permission since it started: the next message needs a new run.
    pub(crate) fn run_outdated(&self, chat_id: i64) -> bool {
        let Some(run) = self.runs.get(&chat_id).filter(|r| r.waiting) else {
            return false;
        };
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
        self.chat_input
            .update(cx, |s, cx| s.set_value(q.text.clone(), window, cx));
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
            Some(r) => match self.skill_problem(&text, &r.account) {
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
        if let Some(msg) = self.skill_problem(&text, &account) {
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
        // On a remote folder the CLI works inside an sshfs mount of it.
        // An attempt's chat works in its own copy of the project, a chat of another project
        // than the open one in that project's folder.
        let own_dir = self
            .attempt_dir_for(chat_id)
            .or_else(|| self.other_folder_of(chat_id));
        if self.remote.is_some() && self.current_mount().is_none() && own_dir.is_none() {
            self.mount_then(chat_id, text, account, prior, window, cx);
            return;
        }
        // Resume the CLI session only if this account gave the last reply, so no
        // turns from another account are missing. Otherwise replay a condensed
        // transcript of our own history into a fresh session.
        let cwd = own_dir.unwrap_or_else(|| self.agent_cwd());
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
        let images = if account.provider == Provider::Cursor {
            Vec::new()
        } else {
            attached_images(&text, &cwd)
        };
        let text = if images.is_empty() {
            text
        } else {
            without_attached_images(&text)
        };
        let turns = turns_of(&prior);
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
        let mut allowed_tools = self.standing_rules(account.id);
        allowed_tools.extend(grants.rules);
        let computer = self
            .computer_on(chat_id, provider)
            .then(super::computer::server)
            .flatten();
        allowed_tools.extend(computer.iter().map(|s| s.allow_rule()));
        let choice = self.choice_for(Some(chat_id), provider);
        let mut instructions = self.settings.text("agent_instructions");
        let quick = quick
            .zip(super::computer::own_server())
            .map(|((message, prior), server)| {
                let about = instructions.clone();
                let model = self.assistant_model().or_else(|| choice.model.clone());
                let pilot = self.assistant.pilot.clone();
                (pilot, message, prior, server, about, model)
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
            allowed_tools,
            // The assistant on screen shows only short texts and asks after the reply.
            ask: !assistant,
            approved_removals: grants.removals,
            allow_shell: self.settings.bool("cursor_shell"),
            instructions,
            mcp_config: (provider == Provider::Claude)
                .then(|| self.mcp.claude_config())
                .flatten(),
            mcp_own: computer.into_iter().collect(),
            model: choice.model,
            effort: choice.effort,
            extra_args: self.chat_args(chat_id, provider),
            images,
        };
        if !self.proofs.turn_starts(chat_id) {
            self.changes.remove(&chat_id);
        }
        let session_id = req.resume.clone();
        let setup = self.run_setup(chat_id, &account);

        let task = cx.spawn_in(window, async move |this, cx| {
            let started = {
                let _guard = bridge::enter();
                match quick {
                    Some((pilot, message, prior, server, about, model)) => {
                        Ok(pilot.start(agents::pilot::Request {
                            full: req,
                            message,
                            prior,
                            about,
                            model,
                            server,
                        }))
                    }
                    None => crate::provider::start(provider, req),
                }
            };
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
                said_no: Vec::new(),
                input: None,
                context_tokens: None,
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
        if choice == Approval::Everything {
            self.settings.set(&self.db, "agent_allow_all", "on");
            self.settings.allow_commands_for(&self.db, account_id);
            if calls.iter().any(|d| d.is_edit()) {
                self.settings.set(&self.db, "allow_edits", "on");
            }
            rules.extend(calls.iter().filter_map(|d| d.everything_rule()));
        }
        for rule in &rules {
            let _ = self.settings.add_tool(rule);
        }
        self.settings.save_tools(&self.db);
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
        let answer = if choice == Approval::Deny {
            agents::Answer::Deny
        } else {
            let calls = std::slice::from_ref(&q.call);
            let rules = self.remember_choice(choice, calls, account.id, window, cx);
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
        let mut rules = Vec::new();
        for d in &p.denials {
            if lasting_rules_for(choice, d).is_empty() {
                rules.push(d.once_rule());
            }
        }
        self.remember_choice(choice, &p.denials, p.account.id, window, cx);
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
        self.voice.quiet();
        self.cut_off(chat_id, STOPPED, cx);
        cx.notify();
    }

    /// Ends a chat's run, keeping what it did so far and the session it did it in.
    fn cut_off(&mut self, chat_id: i64, mark: &str, cx: &mut Context<Self>) {
        self.proofs.turn_stopped(chat_id);
        let Some(run) = self.runs.remove(&chat_id) else {
            return;
        };
        self.end_subagents(chat_id, cx);
        self.requeue_unread(run.steered.clone());
        self.save_tools(chat_id, &run.tools, &run.never_ran());
        let id = run.account.id;
        let cwd = run.cwd.to_string_lossy();
        let stored = self.db.get_session(chat_id, id, &cwd).ok().flatten();
        // The CLI cannot resume a new session that was stopped before its first step.
        let began =
            run.context_tokens.is_some() || !run.buf.trim().is_empty() || !run.tools.is_empty();
        let session = run.session_id.as_ref();
        let session = session.filter(|s| began || stored.as_ref() == Some(*s));
        if let Some(sid) = session {
            let _ = self.db.set_session(chat_id, id, sid, &cwd);
        }
        self.record_session_use(chat_id, &run);
        // Stored even without text: a chat only goes on in its session after a reply.
        if !run.waiting && (session.is_some() || !run.buf.trim().is_empty()) {
            let content = format!("{}{mark}", run.buf);
            self.save_assistant(chat_id, &run.account, &content, cx);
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
    ) {
        for t in tools {
            let mark = if denied.iter().any(|d| d.tool_use_id == t.id) {
                REFUSED
            } else if t.ok == Some(false) {
                FAILED
            } else {
                ""
            };
            let line = format!("{}{mark}", t.summary);
            if let Ok(m) = self.db.add_message(chat_id, Role::Tool, &line, None) {
                self.show_message(m);
            }
        }
    }

    /// Keeps the text a turn streamed before it failed, marked as cut short.
    fn save_partial(&mut self, chat_id: i64, account: &Account, buf: &str, cx: &mut Context<Self>) {
        if !buf.trim().is_empty() {
            let content = format!("{buf}{CUT_SHORT}");
            self.save_assistant(chat_id, account, &content, cx);
        }
    }

    fn save_assistant(
        &mut self,
        chat_id: i64,
        account: &Account,
        content: &str,
        cx: &mut Context<Self>,
    ) {
        match self
            .db
            .add_message(chat_id, Role::Assistant, content, Some(account))
        {
            Ok(m) => {
                self.show_message(m);
                self.refresh_chats(cx);
            }
            Err(e) => self.chat_notice(chat_id, format!("Could not save reply: {e}")),
        }
    }

    pub(crate) fn on_agent_event(
        &mut self,
        chat_id: i64,
        ev: AgentEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.current == Some(chat_id);
        let follow = (shown || self.shows_subagent_of(chat_id)) && self.near_bottom();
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
        match ev {
            AgentEvent::Started { session_id } => {
                run.session_id = Some(session_id);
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
                run.waiting = true;
                let refused = run.denied[run.asked..].to_vec();
                let unasked = run.not_asked_yet();
                run.asked = run.denied.len();
                let buf = std::mem::take(&mut run.buf);
                let content = if buf.trim().is_empty() { text } else { buf };
                run.replied |= !content.trim().is_empty();
                let tools = std::mem::take(&mut run.tools);
                let (account, cwd) = (run.account.clone(), run.cwd.clone());
                let granted = run.granted.clone();
                if !shown {
                    self.unread.insert(chat_id);
                }
                self.save_tools(chat_id, &tools, &refused);
                self.reply_finished(chat_id, &content, window, cx);
                if !content.trim().is_empty() {
                    self.save_assistant(chat_id, &account, &content, cx);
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
            }
            AgentEvent::Model(id) => {
                let account = run.account.clone();
                self.note_model(chat_id, &account, &id);
            }
            AgentEvent::ContextSize(n) => run.context_tokens = Some(n),
            AgentEvent::TextDelta(t) => {
                let after_tool = run.tools.last().is_some_and(|c| c.at == run.buf.len());
                push_reply_text(&mut run.buf, after_tool, &t);
            }
            AgentEvent::ToolUse { id, summary, .. } => {
                let summary = mount_text(&mount_pair, &summary);
                if run.tools.iter().all(|t| t.id != id) {
                    let at = run.buf.len();
                    run.tools.push(ToolCard {
                        id,
                        summary,
                        ok: None,
                        at,
                    });
                }
            }
            AgentEvent::ToolResult {
                id,
                is_error,
                change,
            } => {
                if let Some(t) = run.tools.iter_mut().find(|t| t.id == id) {
                    t.ok = Some(!is_error);
                }
                if let Some(change) = change {
                    self.apply_change(chat_id, change, window, cx);
                }
            }
            AgentEvent::Asks(q) => {
                if run.questions.is_empty() {
                    run.question_since = Some(std::time::Instant::now());
                }
                run.questions.push(q);
                if !shown {
                    self.chat_notice(chat_id, "Claude waits for your OK.".into());
                }
            }
            AgentEvent::AskEnded(id) => {
                run.questions.retain(|q| q.id != id);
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
                    self.save_tools(chat_id, &tools, &[]);
                    if !buf.trim().is_empty() {
                        self.save_assistant(chat_id, &account, &buf, cx);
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
                self.end_subagents(chat_id, cx);
                if !shown {
                    self.unread.insert(chat_id);
                }
                self.requeue_unread(std::mem::take(&mut run.steered));
                // A reply changes the account's usage: read the real number again.
                self.refresh_usage(Some(run.account.id), window, cx);
                self.save_tools(chat_id, &run.tools, &run.denied);
                if is_error {
                    self.record_session_use(chat_id, &run);
                    self.save_partial(chat_id, &run.account, &run.buf, cx);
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
                    let content = if run.buf.trim().is_empty() {
                        text
                    } else {
                        std::mem::take(&mut run.buf)
                    };
                    // Fine when the run only waited for background work already reported.
                    let answered =
                        run.replied || !run.tools.is_empty() || !run.subagents.is_empty();
                    if !content.trim().is_empty() {
                        self.save_assistant(chat_id, &run.account, &content, cx);
                    } else if !answered && !self.last_prompt_is_command(chat_id) {
                        // Says so, and leaves the message unanswered so it can be retried.
                        self.add_note(chat_id, NO_REPLY);
                    }
                    if let Some(sid) = session_id.or(run.session_id.take()) {
                        let cwd = run.cwd.to_string_lossy();
                        let _ = self.db.set_session(chat_id, run.account.id, &sid, &cwd);
                        self.record_session_use(chat_id, &run);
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
                }
                self.attempt_turn_ended(chat_id, window, cx);
                self.proof_turn_ended(chat_id, window, cx);
            }
            AgentEvent::Error(e) => {
                if let Some(run) = self.runs.remove(&chat_id) {
                    self.end_subagents(chat_id, cx);
                    self.record_session_use(chat_id, &run);
                    self.requeue_unread(run.steered.clone());
                    self.save_tools(chat_id, &run.tools, &run.never_ran());
                    self.save_partial(chat_id, &run.account, &run.buf, cx);
                }
                if !shown {
                    self.unread.insert(chat_id);
                }
                self.add_note(chat_id, &e);
                self.chat_notice(chat_id, e);
                self.attempt_turn_ended(chat_id, window, cx);
                self.proof_turn_ended(chat_id, window, cx);
            }
        }
        if follow {
            self.scroll_chat_to_end(window);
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
        let rows = self.changes.entry(chat_id).or_default();
        match rows.iter_mut().find(|c| c.path == path) {
            Some(row) => {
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
            }),
        }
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
        let remote = self.remote.clone();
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
        if row.original.is_none() && !row.created {
            self.editor_notice = format!(
                "The agent's CLI did not report what “{}” held before, so it cannot be put back as a whole. Undo its parts one by one instead.",
                super::files::file_name(&row.path)
            );
            cx.notify();
            return;
        }
        let (path, original) = (row.path.clone(), row.original.clone());
        // Putting the whole file back would also undo what another chat did to it since:
        // take out only this chat's parts then.
        let parts: Vec<agents::Hunk> = if changed_elsewhere(&self.changes, chat_id, &path) {
            let kept = row.hunks.iter().filter(|(_, done)| !done);
            kept.map(|(h, _)| h.clone()).collect()
        } else {
            Vec::new()
        };
        let remote = self.remote.clone();
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let res = bridge::run(async move {
                let original = if parts.is_empty() {
                    original
                } else {
                    let (mut text, _) = super::files::read_text(remote.clone(), &p).await?;
                    for h in parts.iter().rev() {
                        text = h.revert_in(&text).map_err(str::to_owned)?;
                    }
                    Some(text)
                };
                if let Some(r) = remote {
                    let ps = p.to_string_lossy().into_owned();
                    return match original {
                        Some(text) => r.write_file(&ps, text.as_bytes(), None).await.map(|_| ()),
                        None => r.delete(&ps).await,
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
                    let rows = this.changes.get_mut(&chat_id);
                    if let Some(c) = rows.and_then(|r| r.iter_mut().find(|c| c.path == path)) {
                        c.reverted = true;
                        c.show_diff = Some(false);
                    }
                    this.proof_outdated(chat_id);
                    this.editor_notice.clear();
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

/// Whether a chat other than `chat_id` also changed `path` in its latest turn.
fn changed_elsewhere(
    changes: &std::collections::HashMap<i64, Vec<ChangeRow>>,
    chat_id: i64,
    path: &std::path::Path,
) -> bool {
    changes
        .iter()
        .filter(|(id, _)| **id != chat_id)
        .any(|(_, rows)| rows.iter().any(|c| c.path == path && !c.reverted))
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
const CLOSED: &str = "\n\n[stopped: the app was closed]";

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
                .is_some_and(|i| tools[i + 1..].iter().any(|t| t.ok == Some(true)))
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
const UNREAD: std::time::Duration = std::time::Duration::from_millis(500);

/// The rules that allow a call from now on, if that is what the user chose and it can be.
fn lasting_rules_for(choice: Approval, d: &agents::Denial) -> Vec<String> {
    match choice {
        Approval::Always if !d.is_removal() => d.lasting_rules(),
        _ => Vec::new(),
    }
}

/// What the bar says about a call the agent waits with.
pub(crate) fn question_title(call: &agents::Denial, account: &str, first_command: bool) -> String {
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

/// User and assistant turns for the transcript builder (notes and tools are skipped).
pub(crate) fn turns_of(msgs: &[ChatMessage]) -> Vec<Turn> {
    msgs.iter()
        .filter_map(|m| {
            let speaker = match m.role {
                Role::User => Speaker::User,
                Role::Assistant => Speaker::Assistant,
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
        ToolCard {
            id: id.into(),
            summary: String::new(),
            ok,
            at: 0,
        }
    }

    fn denial(id: &str, detail: &str) -> agents::Denial {
        agents::Denial {
            tool: "Bash".into(),
            detail: detail.into(),
            tool_use_id: id.into(),
        }
    }

    #[core::prelude::v1::test]
    fn a_question_says_what_kind_of_call_waits() {
        let call = |tool: &str, detail: &str| agents::Denial {
            tool: tool.into(),
            detail: detail.into(),
            tool_use_id: String::new(),
        };
        let title = |c: &agents::Denial, first| question_title(c, "Work", first);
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
