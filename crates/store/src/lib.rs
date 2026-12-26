//! SQLite persistence: accounts now, chat history later.
use rusqlite::{params, Connection};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Cursor,
    /// OpenAI's Codex CLI, signed in with a ChatGPT plan.
    Codex,
}

impl Provider {
    fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Cursor => "cursor",
            Provider::Codex => "codex",
        }
    }
    /// Human-readable name for the UI.
    pub fn label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Cursor => "Cursor",
            Provider::Codex => "OpenAI",
        }
    }
    /// Unknown values fall back to Claude.
    fn parse(s: &str) -> Self {
        match s {
            "cursor" => Provider::Cursor,
            "codex" => Provider::Codex,
            _ => Provider::Claude,
        }
    }
}

/// A registered AI account. `dir` is its isolated CLI config directory.
#[derive(Debug, Clone)]
pub struct Account {
    pub id: i64,
    pub name: String,
    pub provider: Provider,
    pub dir: String,
}

/// Last known rate-limit usage for an account. Fractions are 0.0 to 1.0;
/// reset times are unix seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageRecord {
    pub account_id: i64,
    pub five_hour: Option<f64>,
    pub seven_day: Option<f64>,
    pub five_hour_resets_at: Option<i64>,
    pub seven_day_resets_at: Option<i64>,
    pub status: String,
}

/// A conversation. History is shared across all accounts.
#[derive(Debug, Clone)]
pub struct Chat {
    pub id: i64,
    pub title: String,
    /// The chat whose agent started this one, for a subagent's chat.
    pub parent: Option<i64>,
    /// The project it belongs to (see [`Db::set_chat_folder`]).
    pub folder: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    /// A marker shown in the history (e.g. an account switch). Never sent to a model.
    Note,
    /// A tool the agent used (shown as a card; never replayed to a model).
    Tool,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Note => "note",
            Role::Tool => "tool",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "assistant" => Role::Assistant,
            "note" => Role::Note,
            "tool" => Role::Tool,
            _ => Role::User,
        }
    }
}

/// One chat message. Assistant messages record which account produced them;
/// the name is a snapshot so it survives account removal.
#[derive(Debug, Clone)]
pub struct Message {
    pub id: i64,
    pub chat_id: i64,
    pub role: Role,
    pub content: String,
    pub account_id: Option<i64>,
    pub account_name: Option<String>,
}

/// One task given to several accounts at once, each working in its own copy of the project.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptGroup {
    pub id: i64,
    /// The open folder the task was started in.
    pub folder: String,
    /// The top of its git repository.
    pub repo: String,
    /// The commit every copy started from (the folder as it was, saved or not).
    pub base: String,
    pub prompt: String,
    /// Shell command run in each copy when its agent is done; empty for none.
    pub check: String,
}

/// One account's try at the task of an `AttemptGroup`.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    pub id: i64,
    pub group_id: i64,
    pub chat_id: Option<i64>,
    /// A snapshot, so it survives removing the account.
    pub account_name: String,
    /// The copy of the repository it works in.
    pub dir: String,
    /// Result of the last check: passed, failed, or not run.
    pub check_ok: Option<bool>,
    /// The end of the check's output.
    pub check_output: String,
}

/// How a chat's CLI session was left, to tell what continuing it will cost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionUse {
    /// Unix seconds of the last reply.
    pub used_at: i64,
    /// Size of the conversation then, in tokens.
    pub context_tokens: i64,
}

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?, path.parent())
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?, None)
    }

    fn init(conn: Connection, data_dir: Option<&Path>) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
            CREATE TABLE IF NOT EXISTS accounts (
                id INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                provider TEXT NOT NULL,
                dir TEXT NOT NULL UNIQUE
            );
            CREATE TABLE IF NOT EXISTS chats (
                id INTEGER PRIMARY KEY,
                title TEXT NOT NULL,
                created_at INTEGER NOT NULL DEFAULT (strftime('%s','now')),
                updated_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
            );
            CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY,
                chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                account_id INTEGER REFERENCES accounts(id) ON DELETE SET NULL,
                account_name TEXT,
                created_at INTEGER NOT NULL DEFAULT (strftime('%s','now'))
            );
            CREATE TABLE IF NOT EXISTS account_usage (
                account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
                five_hour REAL,
                seven_day REAL,
                five_hour_resets_at INTEGER,
                seven_day_resets_at INTEGER,
                status TEXT NOT NULL DEFAULT ''
            );
            CREATE TABLE IF NOT EXISTS skill_disabled (
                account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                PRIMARY KEY (account_id, name)
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS ssh_hosts (
                id INTEGER PRIMARY KEY,
                target TEXT NOT NULL UNIQUE
            );
            CREATE TABLE IF NOT EXISTS chat_sessions (
                chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                session_id TEXT NOT NULL,
                PRIMARY KEY (chat_id, account_id)
            );
            CREATE TABLE IF NOT EXISTS attempt_groups (
                id INTEGER PRIMARY KEY,
                folder TEXT NOT NULL,
                repo TEXT NOT NULL,
                base TEXT NOT NULL,
                prompt TEXT NOT NULL,
                check_cmd TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL DEFAULT (strftime('%s','now')),
                closed INTEGER NOT NULL DEFAULT 0,
                kept INTEGER
            );
            CREATE TABLE IF NOT EXISTS attempts (
                id INTEGER PRIMARY KEY,
                group_id INTEGER NOT NULL REFERENCES attempt_groups(id) ON DELETE CASCADE,
                chat_id INTEGER REFERENCES chats(id) ON DELETE SET NULL,
                account_name TEXT NOT NULL,
                dir TEXT NOT NULL,
                check_ok INTEGER,
                check_output TEXT NOT NULL DEFAULT ''
            );",
        )?;
        let db = Self { conn };
        db.migrate(data_dir)?;
        Ok(db)
    }

    /// Adds columns introduced after the first release to existing databases.
    fn migrate(&self, data_dir: Option<&Path>) -> Result<()> {
        let has_cwd = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('chat_sessions') WHERE name = 'cwd'")?
            .exists([])?;
        if !has_cwd {
            self.conn.execute(
                "ALTER TABLE chat_sessions ADD COLUMN cwd TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        let has_options = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('chats') WHERE name = 'options'")?
            .exists([])?;
        if !has_options {
            self.conn
                .execute("ALTER TABLE chats ADD COLUMN options TEXT", [])?;
        }
        let has_use = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('chat_sessions') WHERE name = 'used_at'")?
            .exists([])?;
        if !has_use {
            self.conn.execute_batch(
                "ALTER TABLE chat_sessions ADD COLUMN used_at INTEGER;
                 ALTER TABLE chat_sessions ADD COLUMN context_tokens INTEGER;",
            )?;
        }
        let has_parent = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('chats') WHERE name = 'parent_id'")?
            .exists([])?;
        if !has_parent {
            self.conn.execute_batch(
                "ALTER TABLE chats ADD COLUMN parent_id INTEGER
                 REFERENCES chats(id) ON DELETE CASCADE;
                 CREATE INDEX IF NOT EXISTS chats_parent ON chats(parent_id);",
            )?;
        }
        let has_account = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('chats') WHERE name = 'account_id'")?
            .exists([])?;
        if !has_account {
            self.conn.execute(
                "ALTER TABLE chats ADD COLUMN account_id INTEGER
                 REFERENCES accounts(id) ON DELETE SET NULL",
                [],
            )?;
        }
        let has_folder = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('chats') WHERE name = 'folder'")?
            .exists([])?;
        if !has_folder {
            self.conn
                .execute("ALTER TABLE chats ADD COLUMN folder TEXT", [])?;
            self.guess_chat_folders(data_dir)?;
        }
        Ok(())
    }

    /// Gives chats from before `chats.folder` the folder their agent last worked in. Folders
    /// inside the app's own `data_dir` (the scratch folder, server mounts) are not projects.
    fn guess_chat_folders(&self, data_dir: Option<&Path>) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET folder = (
                SELECT g.folder FROM attempts a JOIN attempt_groups g ON g.id = a.group_id
                WHERE a.chat_id = chats.id LIMIT 1)",
            [],
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT chat_id, cwd FROM chat_sessions WHERE cwd != ''
             ORDER BY coalesce(used_at, 0) DESC, rowid DESC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (chat, cwd) = row?;
            if data_dir.is_some_and(|d| Path::new(&cwd).starts_with(d)) {
                continue;
            }
            // The first one found (the latest) stays.
            self.conn.execute(
                "UPDATE chats SET folder = ?2 WHERE id = ?1 AND folder IS NULL",
                params![chat, cwd],
            )?;
        }
        Ok(())
    }

    /// Names of skills switched off for an account (everything else is on).
    pub fn disabled_skills(&self, account_id: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM skill_disabled WHERE account_id = ?1 ORDER BY name")?;
        let rows = stmt.query_map(params![account_id], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn set_skill_enabled(&self, account_id: i64, name: &str, enabled: bool) -> Result<()> {
        if enabled {
            self.conn.execute(
                "DELETE FROM skill_disabled WHERE account_id = ?1 AND name = ?2",
                params![account_id, name],
            )?;
        } else {
            self.conn.execute(
                "INSERT OR IGNORE INTO skill_disabled (account_id, name) VALUES (?1, ?2)",
                params![account_id, name],
            )?;
        }
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT value FROM settings WHERE key = ?1")?;
        let mut rows = stmt.query(params![key])?;
        Ok(match rows.next()? {
            Some(r) => Some(r.get(0)?),
            None => None,
        })
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn add_account(&self, name: &str, provider: Provider, dir: &str) -> Result<Account> {
        self.conn.execute(
            "INSERT INTO accounts (name, provider, dir) VALUES (?1, ?2, ?3)",
            params![name, provider.as_str(), dir],
        )?;
        Ok(Account {
            id: self.conn.last_insert_rowid(),
            name: name.into(),
            provider,
            dir: dir.into(),
        })
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, provider, dir FROM accounts ORDER BY id")?;
        let rows = stmt.query_map([], |r| {
            Ok(Account {
                id: r.get(0)?,
                name: r.get(1)?,
                provider: Provider::parse(&r.get::<_, String>(2)?),
                dir: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn create_chat(&self, title: &str) -> Result<Chat> {
        self.conn
            .execute("INSERT INTO chats (title) VALUES (?1)", params![title])?;
        Ok(Chat {
            id: self.conn.last_insert_rowid(),
            title: title.into(),
            parent: None,
            folder: None,
        })
    }

    /// A chat for a subagent of chat `parent`. It is deleted together with that chat.
    pub fn create_sub_chat(&self, parent: i64, title: &str) -> Result<Chat> {
        self.conn.execute(
            "INSERT INTO chats (title, parent_id) VALUES (?1, ?2)",
            params![title, parent],
        )?;
        Ok(Chat {
            id: self.conn.last_insert_rowid(),
            title: title.into(),
            parent: Some(parent),
            folder: None,
        })
    }

    /// Most recently active first.
    pub fn list_chats(&self) -> Result<Vec<Chat>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, parent_id, folder FROM chats ORDER BY updated_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Chat {
                id: r.get(0)?,
                title: r.get(1)?,
                parent: r.get(2)?,
                folder: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Chats whose title or any message contains `query` (case-insensitive), and the parents of
    /// the subagent chats among them.
    pub fn search_chats(&self, query: &str) -> Result<Vec<Chat>> {
        let escaped = query
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        let mut stmt = self.conn.prepare(
            "WITH hits AS (
                SELECT c.id, c.parent_id FROM chats c
                WHERE c.title LIKE ?1 ESCAPE '\\'
                   OR EXISTS (SELECT 1 FROM messages m
                              WHERE m.chat_id = c.id AND m.content LIKE ?1 ESCAPE '\\'))
             SELECT c.id, c.title, c.parent_id, c.folder FROM chats c
             WHERE c.id IN (SELECT id FROM hits) OR c.id IN (SELECT parent_id FROM hits)
             ORDER BY c.updated_at DESC, c.id DESC",
        )?;
        let rows = stmt.query_map(params![pattern], |r| {
            Ok(Chat {
                id: r.get(0)?,
                title: r.get(1)?,
                parent: r.get(2)?,
                folder: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The account picked for a chat, if one was (and it still exists).
    pub fn chat_account(&self, chat_id: i64) -> Result<Option<i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT account_id FROM chats WHERE id = ?1")?;
        let mut rows = stmt.query(params![chat_id])?;
        Ok(match rows.next()? {
            Some(r) => r.get(0)?,
            None => None,
        })
    }

    /// A chat's title, if the chat still exists.
    pub fn chat_title(&self, chat_id: i64) -> Result<Option<String>> {
        let mut stmt = self.conn.prepare("SELECT title FROM chats WHERE id = ?1")?;
        let mut rows = stmt.query(params![chat_id])?;
        Ok(match rows.next()? {
            Some(r) => Some(r.get(0)?),
            None => None,
        })
    }

    /// Gives a chat another name. Its place in the list (`updated_at`) stays as it is.
    pub fn rename_chat(&self, chat_id: i64, title: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET title = ?2 WHERE id = ?1",
            params![chat_id, title],
        )?;
        Ok(())
    }

    /// The project a chat belongs to, if it has one.
    pub fn chat_folder(&self, chat_id: i64) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT folder FROM chats WHERE id = ?1")?;
        let mut rows = stmt.query(params![chat_id])?;
        Ok(match rows.next()? {
            Some(r) => r.get(0)?,
            None => None,
        })
    }

    /// Puts a chat in a project: the path of a local folder, or any other text that names one
    /// (the UI uses `ssh:<host>:<path>`). Does not count as activity in the chat.
    pub fn set_chat_folder(&self, chat_id: i64, folder: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET folder = ?2 WHERE id = ?1",
            params![chat_id, folder],
        )?;
        Ok(())
    }

    /// What chats were started with (opaque text), for the chats that have something.
    pub fn chat_options(&self) -> Result<Vec<(i64, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, options FROM chats WHERE options IS NOT NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Does not count as activity in the chat.
    pub fn set_chat_options(&self, chat_id: i64, options: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET options = ?2 WHERE id = ?1",
            params![chat_id, options],
        )?;
        Ok(())
    }

    /// Starts a group of attempts.
    pub fn create_attempt_group(
        &self,
        folder: &str,
        repo: &str,
        base: &str,
        prompt: &str,
        check: &str,
    ) -> Result<AttemptGroup> {
        self.conn.execute(
            "INSERT INTO attempt_groups (folder, repo, base, prompt, check_cmd)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![folder, repo, base, prompt, check],
        )?;
        Ok(AttemptGroup {
            id: self.conn.last_insert_rowid(),
            folder: folder.into(),
            repo: repo.into(),
            base: base.into(),
            prompt: prompt.into(),
            check: check.into(),
        })
    }

    /// Adds one account's attempt to a group.
    pub fn add_attempt(
        &self,
        group_id: i64,
        chat_id: i64,
        account_name: &str,
        dir: &str,
    ) -> Result<Attempt> {
        self.conn.execute(
            "INSERT INTO attempts (group_id, chat_id, account_name, dir) VALUES (?1, ?2, ?3, ?4)",
            params![group_id, chat_id, account_name, dir],
        )?;
        Ok(Attempt {
            id: self.conn.last_insert_rowid(),
            group_id,
            chat_id: Some(chat_id),
            account_name: account_name.into(),
            dir: dir.into(),
            check_ok: None,
            check_output: String::new(),
        })
    }

    /// Groups that were not kept or thrown away yet, oldest first, each with its attempts.
    pub fn open_attempt_groups(&self) -> Result<Vec<(AttemptGroup, Vec<Attempt>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, folder, repo, base, prompt, check_cmd FROM attempt_groups
             WHERE closed = 0 ORDER BY id",
        )?;
        let groups = stmt
            .query_map([], |r| {
                Ok(AttemptGroup {
                    id: r.get(0)?,
                    folder: r.get(1)?,
                    repo: r.get(2)?,
                    base: r.get(3)?,
                    prompt: r.get(4)?,
                    check: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut stmt = self.conn.prepare(
            "SELECT id, group_id, chat_id, account_name, dir, check_ok, check_output
             FROM attempts WHERE group_id = ?1 ORDER BY id",
        )?;
        let mut out = Vec::new();
        for g in groups {
            let attempts = stmt
                .query_map(params![g.id], |r| {
                    Ok(Attempt {
                        id: r.get(0)?,
                        group_id: r.get(1)?,
                        chat_id: r.get(2)?,
                        account_name: r.get(3)?,
                        dir: r.get(4)?,
                        check_ok: r.get(5)?,
                        check_output: r.get(6)?,
                    })
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            out.push((g, attempts));
        }
        Ok(out)
    }

    /// Records the result of an attempt's check (`None`: not run).
    pub fn set_attempt_check(&self, id: i64, ok: Option<bool>, output: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE attempts SET check_ok = ?2, check_output = ?3 WHERE id = ?1",
            params![id, ok, output],
        )?;
        Ok(())
    }

    /// Ends a group, noting which attempt was kept (`None`: all were thrown away). Its chats
    /// stay in the history.
    pub fn close_attempt_group(&self, id: i64, kept: Option<i64>) -> Result<()> {
        self.conn.execute(
            "UPDATE attempt_groups SET closed = 1, kept = ?2 WHERE id = ?1",
            params![id, kept],
        )?;
        Ok(())
    }

    /// The most recently active chat whose CLI session ran in the folder `cwd`.
    pub fn latest_chat_in(&self, cwd: &str) -> Result<Option<i64>> {
        self.first_id(
            "SELECT c.id FROM chats c JOIN chat_sessions s ON s.chat_id = c.id
             WHERE s.cwd = ?1 ORDER BY c.updated_at DESC, c.id DESC LIMIT 1",
            cwd,
        )
    }

    /// The chat with this CLI session id, else the latest one with this title, else the latest
    /// one whose title contains it (all without regard to case).
    pub fn find_chat(&self, what: &str) -> Result<Option<i64>> {
        let what = what.trim();
        if what.is_empty() {
            return Ok(None);
        }
        let by_session = "SELECT chat_id FROM chat_sessions WHERE session_id = ?1";
        let by_title = "SELECT id FROM chats WHERE parent_id IS NULL AND lower(title) = lower(?1)
             ORDER BY updated_at DESC, id DESC LIMIT 1";
        let by_part = "SELECT id FROM chats
             WHERE parent_id IS NULL AND instr(lower(title), lower(?1)) > 0
             ORDER BY updated_at DESC, id DESC LIMIT 1";
        for sql in [by_session, by_title, by_part] {
            if let Some(id) = self.first_id(sql, what)? {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    fn first_id(&self, sql: &str, value: &str) -> Result<Option<i64>> {
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(params![value])?;
        Ok(match rows.next()? {
            Some(r) => Some(r.get(0)?),
            None => None,
        })
    }

    /// Remembers which account a chat uses. Does not count as activity in the chat.
    pub fn set_chat_account(&self, chat_id: i64, account_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET account_id = ?2 WHERE id = ?1",
            params![chat_id, account_id],
        )?;
        Ok(())
    }

    pub fn delete_chat(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM chats WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn add_message(
        &self,
        chat_id: i64,
        role: Role,
        content: &str,
        account: Option<&Account>,
    ) -> Result<Message> {
        self.conn.execute(
            "INSERT INTO messages (chat_id, role, content, account_id, account_name)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                chat_id,
                role.as_str(),
                content,
                account.map(|a| a.id),
                account.map(|a| a.name.as_str())
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "UPDATE chats SET updated_at = strftime('%s','now') WHERE id = ?1",
            params![chat_id],
        )?;
        Ok(Message {
            id,
            chat_id,
            role,
            content: content.into(),
            account_id: account.map(|a| a.id),
            account_name: account.map(|a| a.name.clone()),
        })
    }

    pub fn messages(&self, chat_id: i64) -> Result<Vec<Message>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, chat_id, role, content, account_id, account_name
             FROM messages WHERE chat_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![chat_id], |r| {
            Ok(Message {
                id: r.get(0)?,
                chat_id: r.get(1)?,
                role: Role::parse(&r.get::<_, String>(2)?),
                content: r.get(3)?,
                account_id: r.get(4)?,
                account_name: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Removes message `from_id` and every later message of the chat (to edit a message or
    /// redo a reply). The chat's CLI sessions are forgotten too: they still hold the removed
    /// turns, so the next turn must start fresh from our history.
    pub fn truncate_chat(&self, chat_id: i64, from_id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM messages WHERE chat_id = ?1 AND id >= ?2",
            params![chat_id, from_id],
        )?;
        tx.execute(
            "DELETE FROM chat_sessions WHERE chat_id = ?1",
            params![chat_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Remember the CLI session id for this chat on this account (for `--resume`).
    /// CLI sessions belong to the working directory they ran in, so it is recorded too.
    pub fn set_session(
        &self,
        chat_id: i64,
        account_id: i64,
        session_id: &str,
        cwd: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO chat_sessions (chat_id, account_id, session_id, cwd)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(chat_id, account_id)
             DO UPDATE SET session_id = excluded.session_id, cwd = excluded.cwd",
            params![chat_id, account_id, session_id, cwd],
        )?;
        Ok(())
    }

    /// The session id, only if it was recorded for the same working directory.
    pub fn get_session(&self, chat_id: i64, account_id: i64, cwd: &str) -> Result<Option<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT session_id FROM chat_sessions
             WHERE chat_id = ?1 AND account_id = ?2 AND cwd = ?3",
        )?;
        let mut rows = stmt.query(params![chat_id, account_id, cwd])?;
        Ok(match rows.next()? {
            Some(r) => Some(r.get(0)?),
            None => None,
        })
    }

    /// Records when a chat's session was last used and how large it was. Does nothing if the
    /// chat has no session on this account.
    pub fn set_session_use(&self, chat_id: i64, account_id: i64, state: SessionUse) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_sessions SET used_at = ?3, context_tokens = ?4
             WHERE chat_id = ?1 AND account_id = ?2",
            params![chat_id, account_id, state.used_at, state.context_tokens],
        )?;
        Ok(())
    }

    /// How the session `get_session` would return was left; `None` if there is none, or if
    /// that was never recorded.
    pub fn session_use(
        &self,
        chat_id: i64,
        account_id: i64,
        cwd: &str,
    ) -> Result<Option<SessionUse>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT used_at, context_tokens FROM chat_sessions
             WHERE chat_id = ?1 AND account_id = ?2 AND cwd = ?3
               AND used_at IS NOT NULL AND context_tokens IS NOT NULL",
        )?;
        let mut rows = stmt.query(params![chat_id, account_id, cwd])?;
        Ok(match rows.next()? {
            Some(r) => Some(SessionUse {
                used_at: r.get(0)?,
                context_tokens: r.get(1)?,
            }),
            None => None,
        })
    }

    /// Forgets the chat's CLI session on this account, so its next turn starts a fresh one
    /// from our history.
    pub fn forget_session(&self, chat_id: i64, account_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM chat_sessions WHERE chat_id = ?1 AND account_id = ?2",
            params![chat_id, account_id],
        )?;
        Ok(())
    }

    pub fn set_usage(&self, u: &UsageRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO account_usage
               (account_id, five_hour, seven_day, five_hour_resets_at, seven_day_resets_at, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(account_id) DO UPDATE SET
               five_hour = excluded.five_hour, seven_day = excluded.seven_day,
               five_hour_resets_at = excluded.five_hour_resets_at,
               seven_day_resets_at = excluded.seven_day_resets_at,
               status = excluded.status",
            params![
                u.account_id,
                u.five_hour,
                u.seven_day,
                u.five_hour_resets_at,
                u.seven_day_resets_at,
                u.status
            ],
        )?;
        Ok(())
    }

    pub fn list_usage(&self) -> Result<Vec<UsageRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT account_id, five_hour, seven_day, five_hour_resets_at,
                    seven_day_resets_at, status FROM account_usage",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(UsageRecord {
                account_id: r.get(0)?,
                five_hour: r.get(1)?,
                seven_day: r.get(2)?,
                five_hour_resets_at: r.get(3)?,
                seven_day_resets_at: r.get(4)?,
                status: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn remove_account(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM accounts WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Saves a manually added SSH host (`user@host[:port]`; never a secret). Returns its id.
    pub fn add_ssh_host(&self, target: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO ssh_hosts (target) VALUES (?1)",
            params![target],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Manually added SSH hosts as `(id, target)`, oldest first.
    pub fn list_ssh_hosts(&self) -> Result<Vec<(i64, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT id, target FROM ssh_hosts ORDER BY id")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn remove_ssh_host(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM ssh_hosts WHERE id = ?1", params![id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempt_groups_keep_their_attempts_until_closed() {
        let db = Db::open_in_memory().unwrap();
        let (c1, c2) = (db.create_chat("a").unwrap(), db.create_chat("b").unwrap());
        let g = db
            .create_attempt_group("/p/sub", "/p", "abc123", "fix it", "cargo test")
            .unwrap();
        let a1 = db.add_attempt(g.id, c1.id, "Work", "/d/1").unwrap();
        let a2 = db.add_attempt(g.id, c2.id, "OpenAI", "/d/2").unwrap();
        db.set_attempt_check(a2.id, Some(false), "1 failed")
            .unwrap();
        let open = db.open_attempt_groups().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].0, g);
        assert_eq!(open[0].1[0], a1);
        assert_eq!(open[0].1[1].check_ok, Some(false));
        assert_eq!(open[0].1[1].check_output, "1 failed");

        // Deleting a chat leaves the attempt, without its chat.
        db.delete_chat(c1.id).unwrap();
        assert_eq!(db.open_attempt_groups().unwrap()[0].1[0].chat_id, None);

        db.close_attempt_group(g.id, Some(a2.id)).unwrap();
        assert!(db.open_attempt_groups().unwrap().is_empty());
        assert_eq!(db.messages(c2.id).unwrap().len(), 0, "chats stay");
    }

    #[test]
    fn truncating_a_chat_drops_later_messages_and_sessions() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/a").unwrap();
        let c = db.create_chat("t").unwrap();
        let other = db.create_chat("u").unwrap();
        let m1 = db.add_message(c.id, Role::User, "one", None).unwrap();
        let m2 = db
            .add_message(c.id, Role::Assistant, "two", Some(&a))
            .unwrap();
        db.add_message(c.id, Role::User, "three", None).unwrap();
        db.add_message(other.id, Role::User, "keep", None).unwrap();
        db.set_session(c.id, a.id, "s1", "/w").unwrap();
        db.set_session(other.id, a.id, "s2", "/w").unwrap();
        db.truncate_chat(c.id, m2.id).unwrap();
        let left: Vec<i64> = db.messages(c.id).unwrap().iter().map(|m| m.id).collect();
        assert_eq!(left, [m1.id]);
        assert_eq!(db.messages(other.id).unwrap().len(), 1);
        assert_eq!(db.get_session(c.id, a.id, "/w").unwrap(), None);
        assert_eq!(
            db.get_session(other.id, a.id, "/w").unwrap().as_deref(),
            Some("s2")
        );
    }

    #[test]
    fn each_chat_keeps_its_own_account() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/a").unwrap();
        let b = db.add_account("b", Provider::Codex, "/x/b").unwrap();
        let one = db.create_chat("one").unwrap();
        let two = db.create_chat("two").unwrap();
        assert_eq!(db.chat_account(one.id).unwrap(), None);
        db.set_chat_account(one.id, a.id).unwrap();
        db.set_chat_account(two.id, b.id).unwrap();
        assert_eq!(db.chat_account(one.id).unwrap(), Some(a.id));
        assert_eq!(db.chat_account(two.id).unwrap(), Some(b.id));
        db.remove_account(a.id).unwrap();
        assert_eq!(db.chat_account(one.id).unwrap(), None);
        assert_eq!(db.list_chats().unwrap().len(), 2);
        assert_eq!(db.chat_account(999).unwrap(), None);
    }

    #[test]
    fn ssh_hosts_crud_and_unique() {
        let db = Db::open_in_memory().unwrap();
        let id = db.add_ssh_host("me@h:22").unwrap();
        assert!(db.add_ssh_host("me@h:22").is_err());
        assert_eq!(
            db.list_ssh_hosts().unwrap(),
            vec![(id, "me@h:22".to_string())]
        );
        db.remove_ssh_host(id).unwrap();
        assert!(db.list_ssh_hosts().unwrap().is_empty());
    }

    #[test]
    fn provider_round_trips() {
        let db = Db::open_in_memory().unwrap();
        db.add_account("c", Provider::Cursor, "/x/c").unwrap();
        db.add_account("o", Provider::Codex, "/x/o").unwrap();
        let providers: Vec<_> = db
            .list_accounts()
            .unwrap()
            .iter()
            .map(|a| a.provider)
            .collect();
        assert_eq!(providers, [Provider::Cursor, Provider::Codex]);
    }

    #[test]
    fn add_list_remove() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("work", Provider::Claude, "/x/1").unwrap();
        db.add_account("home", Provider::Claude, "/x/2").unwrap();
        assert_eq!(db.list_accounts().unwrap().len(), 2);
        db.remove_account(a.id).unwrap();
        let left = db.list_accounts().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].name, "home");
    }

    #[test]
    fn chat_history_spans_accounts() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/1").unwrap();
        let b = db.add_account("b", Provider::Claude, "/x/2").unwrap();
        let chat = db.create_chat("hello").unwrap();
        db.add_message(chat.id, Role::User, "q1", None).unwrap();
        db.add_message(chat.id, Role::Assistant, "a1", Some(&a))
            .unwrap();
        db.add_message(chat.id, Role::User, "q2", None).unwrap();
        db.add_message(chat.id, Role::Assistant, "a2", Some(&b))
            .unwrap();
        let msgs = db.messages(chat.id).unwrap();
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[1].account_name.as_deref(), Some("a"));
        assert_eq!(msgs[3].account_id, Some(b.id));
    }

    #[test]
    fn removing_account_keeps_messages() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/1").unwrap();
        let chat = db.create_chat("t").unwrap();
        db.add_message(chat.id, Role::Assistant, "hi", Some(&a))
            .unwrap();
        db.set_session(chat.id, a.id, "s1", "/w").unwrap();
        db.remove_account(a.id).unwrap();
        let msgs = db.messages(chat.id).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].account_id, None);
        assert_eq!(msgs[0].account_name.as_deref(), Some("a"));
        assert_eq!(db.get_session(chat.id, a.id, "/w").unwrap(), None);
    }

    #[test]
    fn sessions_upsert_and_chat_delete_cascades() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/1").unwrap();
        let chat = db.create_chat("t").unwrap();
        db.set_session(chat.id, a.id, "s1", "/w").unwrap();
        db.set_session(chat.id, a.id, "s2", "/w").unwrap();
        assert_eq!(
            db.get_session(chat.id, a.id, "/w").unwrap().as_deref(),
            Some("s2")
        );
        db.add_message(chat.id, Role::User, "q", None).unwrap();
        db.delete_chat(chat.id).unwrap();
        assert!(db.messages(chat.id).unwrap().is_empty());
        assert!(db.list_chats().unwrap().is_empty());
    }

    #[test]
    fn search_matches_title_and_content_and_escapes() {
        let db = Db::open_in_memory().unwrap();
        let c1 = db.create_chat("Rust lifetimes").unwrap();
        let c2 = db.create_chat("Other").unwrap();
        db.add_message(c2.id, Role::User, "100% sure about snake_case", None)
            .unwrap();
        let ids = |q: &str| -> Vec<i64> {
            db.search_chats(q)
                .unwrap()
                .into_iter()
                .map(|c| c.id)
                .collect()
        };
        assert_eq!(ids("LIFETIME"), vec![c1.id]);
        assert_eq!(ids("snake_case"), vec![c2.id]);
        assert_eq!(ids("100%"), vec![c2.id]);
        assert!(ids("%").len() == 1, "a lone % must not match everything");
        assert!(ids("nothing here").is_empty());
    }

    #[test]
    fn subagent_chats_belong_to_their_chat() {
        let db = Db::open_in_memory().unwrap();
        let main = db.create_chat("Fix the parser").unwrap();
        let other = db.create_chat("Other").unwrap();
        let sub = db.create_sub_chat(main.id, "Read the tests").unwrap();
        db.add_message(sub.id, Role::Assistant, "found a mango", None)
            .unwrap();
        let listed = db.list_chats().unwrap();
        let found = listed.iter().find(|c| c.id == sub.id).unwrap();
        assert_eq!(found.parent, Some(main.id));
        // A hit in the subagent's chat brings its parent along.
        let mut hits: Vec<i64> = db
            .search_chats("mango")
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect();
        hits.sort();
        assert_eq!(hits, [main.id, sub.id]);
        // Resuming by title never picks a subagent.
        assert_eq!(db.find_chat("read the tests").unwrap(), None);
        db.delete_chat(main.id).unwrap();
        let left: Vec<i64> = db.list_chats().unwrap().iter().map(|c| c.id).collect();
        assert_eq!(left, [other.id]);
        assert!(db.messages(sub.id).unwrap().is_empty());
    }

    #[test]
    fn usage_upserts_and_notes_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/1").unwrap();
        let mut u = UsageRecord {
            account_id: a.id,
            five_hour: Some(0.1),
            seven_day: Some(0.5),
            five_hour_resets_at: Some(100),
            seven_day_resets_at: Some(200),
            status: "allowed".into(),
        };
        db.set_usage(&u).unwrap();
        u.five_hour = Some(0.9);
        db.set_usage(&u).unwrap();
        assert_eq!(db.list_usage().unwrap(), vec![u]);

        let chat = db.create_chat("t").unwrap();
        db.add_message(chat.id, Role::Note, "switched", None)
            .unwrap();
        assert_eq!(db.messages(chat.id).unwrap()[0].role, Role::Note);
        db.remove_account(a.id).unwrap();
        assert!(db.list_usage().unwrap().is_empty());
    }

    #[test]
    fn session_only_resumes_in_same_cwd() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/1").unwrap();
        let chat = db.create_chat("t").unwrap();
        db.set_session(chat.id, a.id, "s1", "/w1").unwrap();
        assert_eq!(
            db.get_session(chat.id, a.id, "/w1").unwrap().as_deref(),
            Some("s1")
        );
        assert_eq!(db.get_session(chat.id, a.id, "/w2").unwrap(), None);
    }

    #[test]
    fn finds_chats_by_folder_session_and_title() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/1").unwrap();
        let one = db.create_chat("Fix the parser").unwrap();
        let two = db.create_chat("Parser").unwrap();
        db.set_session(one.id, a.id, "s1", "/w").unwrap();
        db.set_session(two.id, a.id, "s2", "/other").unwrap();
        assert_eq!(db.latest_chat_in("/w").unwrap(), Some(one.id));
        assert_eq!(db.latest_chat_in("/none").unwrap(), None);
        assert_eq!(db.find_chat("s1").unwrap(), Some(one.id));
        assert_eq!(db.find_chat("parser").unwrap(), Some(two.id));
        assert_eq!(db.find_chat("the PARS").unwrap(), Some(one.id));
        assert_eq!(db.find_chat("100%").unwrap(), None);
        assert_eq!(db.find_chat(" ").unwrap(), None);

        assert!(db.chat_options().unwrap().is_empty());
        db.set_chat_options(one.id, Some("x")).unwrap();
        assert_eq!(db.chat_options().unwrap(), [(one.id, "x".to_string())]);
        db.set_chat_options(one.id, None).unwrap();
        assert!(db.chat_options().unwrap().is_empty());
    }

    #[test]
    fn session_use_is_recorded_and_forgotten() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/1").unwrap();
        let chat = db.create_chat("t").unwrap();
        let used = SessionUse {
            used_at: 100,
            context_tokens: 120_000,
        };
        db.set_session_use(chat.id, a.id, used).unwrap();
        assert_eq!(db.session_use(chat.id, a.id, "/w").unwrap(), None);
        db.set_session(chat.id, a.id, "s1", "/w").unwrap();
        assert_eq!(db.session_use(chat.id, a.id, "/w").unwrap(), None);
        db.set_session_use(chat.id, a.id, used).unwrap();
        assert_eq!(db.session_use(chat.id, a.id, "/w").unwrap(), Some(used));
        assert_eq!(db.session_use(chat.id, a.id, "/other").unwrap(), None);
        db.forget_session(chat.id, a.id).unwrap();
        assert_eq!(db.get_session(chat.id, a.id, "/w").unwrap(), None);
    }

    #[test]
    fn skill_toggles_per_account() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x/1").unwrap();
        let b = db.add_account("b", Provider::Claude, "/x/2").unwrap();
        assert!(db.disabled_skills(a.id).unwrap().is_empty());
        db.set_skill_enabled(a.id, "lang-go", false).unwrap();
        db.set_skill_enabled(a.id, "lang-go", false).unwrap();
        db.set_skill_enabled(a.id, "lang-rust", false).unwrap();
        assert_eq!(db.disabled_skills(a.id).unwrap(), ["lang-go", "lang-rust"]);
        assert!(db.disabled_skills(b.id).unwrap().is_empty());
        db.set_skill_enabled(a.id, "lang-go", true).unwrap();
        assert_eq!(db.disabled_skills(a.id).unwrap(), ["lang-rust"]);
        db.remove_account(a.id).unwrap();
        assert!(db.disabled_skills(a.id).unwrap().is_empty());
    }

    #[test]
    fn settings_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.get_setting("k").unwrap(), None);
        db.set_setting("k", "v1").unwrap();
        db.set_setting("k", "v2").unwrap();
        assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v2"));
    }

    #[test]
    fn migrates_old_chat_sessions_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE accounts (id INTEGER PRIMARY KEY, name TEXT NOT NULL,
                provider TEXT NOT NULL, dir TEXT NOT NULL UNIQUE);
             CREATE TABLE chats (id INTEGER PRIMARY KEY, title TEXT NOT NULL,
                created_at INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE chat_sessions (
                chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                session_id TEXT NOT NULL, PRIMARY KEY (chat_id, account_id));",
        )
        .unwrap();
        let db = Db::init(conn, None).unwrap();
        let a = db.add_account("a", Provider::Claude, "/x").unwrap();
        let chat = db.create_chat("t").unwrap();
        db.set_chat_account(chat.id, a.id).unwrap();
        assert_eq!(db.chat_account(chat.id).unwrap(), Some(a.id));
        db.set_session(chat.id, a.id, "s", "/w").unwrap();
        assert_eq!(
            db.get_session(chat.id, a.id, "/w").unwrap().as_deref(),
            Some("s")
        );
        assert_eq!(db.session_use(chat.id, a.id, "/w").unwrap(), None);
        assert!(db.chat_options().unwrap().is_empty());
    }

    #[test]
    fn a_renamed_chat_keeps_its_place_in_the_list() {
        let db = Db::open_in_memory().unwrap();
        let old = db.create_chat("old").unwrap();
        let new = db.create_chat("new").unwrap();
        db.conn
            .execute(
                "UPDATE chats SET updated_at = 1 WHERE id = ?1",
                params![old.id],
            )
            .unwrap();
        db.rename_chat(old.id, "it's renamed").unwrap();
        let chats = db.list_chats().unwrap();
        let titles: Vec<_> = chats.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["new", "it's renamed"]);
        assert_eq!(db.search_chats("renamed").unwrap()[0].id, old.id);
        assert_eq!(db.chat_title(new.id).unwrap().as_deref(), Some("new"));
    }

    #[test]
    fn a_chat_stays_in_its_project() {
        let db = Db::open_in_memory().unwrap();
        let chat = db.create_chat("t").unwrap();
        assert_eq!(db.chat_folder(chat.id).unwrap(), None);
        assert_eq!(db.chat_title(chat.id).unwrap().as_deref(), Some("t"));
        assert_eq!(db.chat_title(chat.id + 1).unwrap(), None);
        db.set_chat_folder(chat.id, "/w").unwrap();
        assert_eq!(db.chat_folder(chat.id).unwrap().as_deref(), Some("/w"));
        assert_eq!(db.list_chats().unwrap()[0].folder.as_deref(), Some("/w"));
        let found = db.search_chats("t").unwrap();
        assert_eq!(found[0].folder.as_deref(), Some("/w"));
    }

    #[test]
    fn older_chats_get_the_folder_they_worked_in() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x").unwrap();
        let b = db.add_account("b", Provider::Claude, "/y").unwrap();
        let ids: Vec<i64> = (0..4).map(|_| db.create_chat("t").unwrap().id).collect();
        // The one used last counts, not the one added last.
        db.set_session(ids[0], a.id, "s", "/new").unwrap();
        db.set_session(ids[0], b.id, "s", "/old").unwrap();
        db.conn
            .execute(
                "UPDATE chat_sessions SET used_at = CASE cwd WHEN '/new' THEN 9 ELSE 5 END",
                [],
            )
            .unwrap();
        db.set_session(ids[1], a.id, "s", "/data/scratch").unwrap();
        let g = db.create_attempt_group("/proj", "/proj", "c", "p", "");
        let g = g.unwrap();
        db.add_attempt(g.id, ids[2], "a", "/data/attempts/1/1")
            .unwrap();
        db.set_session(ids[2], a.id, "s", "/data/attempts/1/1")
            .unwrap();
        db.conn
            .execute_batch("ALTER TABLE chats DROP COLUMN folder")
            .unwrap();
        db.migrate(Some(Path::new("/data"))).unwrap();
        let folder = |i: usize| db.chat_folder(ids[i]).unwrap();
        assert_eq!(folder(0).as_deref(), Some("/new"));
        assert_eq!(folder(1), None);
        assert_eq!(folder(2).as_deref(), Some("/proj"));
        assert_eq!(folder(3), None);
    }

    #[test]
    fn duplicate_dir_rejected() {
        let db = Db::open_in_memory().unwrap();
        db.add_account("a", Provider::Claude, "/x").unwrap();
        assert!(db.add_account("b", Provider::Claude, "/x").is_err());
    }
}
