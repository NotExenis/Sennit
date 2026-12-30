//! SQLite persistence: accounts now, chat history later.
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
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
    /// Kept at the top of the list.
    pub pinned: bool,
    /// Out of the list until it is looked for, or written in again.
    pub archived: bool,
    /// The user's own labels, in alphabetical order.
    pub tags: Vec<String>,
    /// When something was last said in it, in seconds since 1970.
    pub updated_at: i64,
}

/// The columns [`Chat::read`] takes, from `chats c`.
const CHAT_COLUMNS: &str = "c.id, c.title, c.parent_id, c.folder, c.pinned, c.archived,
    (SELECT group_concat(tag, ' ') FROM chat_tags t WHERE t.chat_id = c.id), c.updated_at";

impl Chat {
    fn read(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        let tags: Option<String> = r.get(6)?;
        let mut tags: Vec<String> = tags
            .iter()
            .flat_map(|t| t.split(' '))
            .map(str::to_string)
            .collect();
        tags.sort_by_key(|t| t.to_lowercase());
        Ok(Self {
            id: r.get(0)?,
            title: r.get(1)?,
            parent: r.get(2)?,
            folder: r.get(3)?,
            pinned: r.get(4)?,
            archived: r.get(5)?,
            tags,
            updated_at: r.get(7)?,
        })
    }
}

/// A message the user marked to find again.
#[derive(Debug, Clone, PartialEq)]
pub struct Bookmark {
    pub message: i64,
    pub chat: i64,
    pub chat_title: String,
    /// The project of the chat.
    pub folder: Option<String>,
    /// How the message starts.
    pub start: String,
    /// When the message was written, in seconds since 1970.
    pub created_at: i64,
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
    /// For a tool call: `Db::tool_detail` has more about it.
    pub detail: bool,
    /// For a reply: where in `content` the answer starts. Before it is what the agent said
    /// while it worked; 0 if there is none, or it is not known.
    pub answer_at: usize,
    /// When it was written, in seconds since 1970.
    pub created_at: i64,
    pub bookmarked: bool,
    /// For a reply: what it took, if that is known.
    pub cost: Option<ReplyCost>,
}

/// What a reply took.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReplyCost {
    pub ms: i64,
    /// Tokens read for the first time, read from the cache, and written.
    pub tokens: Option<(i64, i64, i64)>,
}

/// What a tool call was given and what came of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolDetail {
    /// The command or the arguments, whole.
    pub input: String,
    pub output: String,
    /// The lines it changed in a file, each prefixed ' ', '+' or '-'; empty for none.
    pub diff: String,
    /// How long it took, in milliseconds.
    pub ms: Option<i64>,
}

/// Other versions of a message and what follows it, from editing it or redoing a reply.
#[derive(Debug, Clone, PartialEq)]
pub struct Versions {
    /// The message of the shown version, where the versions part.
    pub at: i64,
    /// That message in each version, oldest first; `at` is one of them.
    pub all: Vec<i64>,
}

/// What a file held before and after a reply (or after files were put back). The states are
/// the caller's to write and read.
#[derive(Debug, Clone, PartialEq)]
pub struct FileVersion {
    /// The newest message of the chat, over all versions, when the reply began.
    pub after_message: i64,
    pub path: String,
    pub before: String,
    pub after: String,
    /// Somebody else may have written the file meanwhile.
    pub shared: bool,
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
    /// How many its model can hold, if that is known.
    pub window: Option<i64>,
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
            CREATE TABLE IF NOT EXISTS tool_details (
                message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
                size INTEGER NOT NULL,
                ms INTEGER,
                input TEXT NOT NULL,
                output TEXT NOT NULL,
                diff TEXT NOT NULL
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
            );
            CREATE TABLE IF NOT EXISTS drafts (
                chat_id INTEGER PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE,
                content TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_tags (
                chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                tag TEXT NOT NULL COLLATE NOCASE,
                PRIMARY KEY (chat_id, tag)
            );
            CREATE TABLE IF NOT EXISTS bookmarks (
                message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS changed_files (
                chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                path TEXT NOT NULL,
                content TEXT NOT NULL,
                PRIMARY KEY (chat_id, path)
            );
            CREATE TABLE IF NOT EXISTS file_versions (
                id INTEGER PRIMARY KEY,
                chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
                after_message INTEGER NOT NULL,
                path TEXT NOT NULL,
                before TEXT NOT NULL,
                after TEXT NOT NULL,
                shared INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS file_versions_chat ON file_versions(chat_id);",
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
        let has_cost = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'ms'")?
            .exists([])?;
        if !has_cost {
            self.conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN ms INTEGER;
                 ALTER TABLE messages ADD COLUMN tokens_fresh INTEGER;
                 ALTER TABLE messages ADD COLUMN tokens_cached INTEGER;
                 ALTER TABLE messages ADD COLUMN tokens_written INTEGER;
                 COMMIT;",
            )?;
        }
        let has_window = self
            .conn
            .prepare(
                "SELECT 1 FROM pragma_table_info('chat_sessions') WHERE name = 'context_window'",
            )?
            .exists([])?;
        if !has_window {
            self.conn.execute(
                "ALTER TABLE chat_sessions ADD COLUMN context_window INTEGER",
                [],
            )?;
        }
        let has_mode = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('chats') WHERE name = 'mode'")?
            .exists([])?;
        if !has_mode {
            self.conn
                .execute("ALTER TABLE chats ADD COLUMN mode TEXT", [])?;
        }
        let has_versions = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'parent_id'")?
            .exists([])?;
        if !has_versions {
            self.conn.execute_batch(
                "BEGIN;
                 ALTER TABLE messages ADD COLUMN parent_id INTEGER;
                 ALTER TABLE chats ADD COLUMN head_id INTEGER;
                 CREATE INDEX messages_parent ON messages(chat_id, parent_id);
                 CREATE INDEX messages_loose ON messages(chat_id) WHERE parent_id IS NULL;
                 COMMIT;",
            )?;
        }
        let has_answer_at = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'answer_at'")?
            .exists([])?;
        if !has_answer_at {
            self.conn.execute(
                "ALTER TABLE messages ADD COLUMN answer_at INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        let has_pinned = self
            .conn
            .prepare("SELECT 1 FROM pragma_table_info('chats') WHERE name = 'pinned'")?
            .exists([])?;
        if !has_pinned {
            self.conn.execute_batch(
                "BEGIN;
                 ALTER TABLE chats ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE chats ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
                 COMMIT;",
            )?;
        }
        self.join_loose_messages()
    }

    /// Puts messages written by an app from before versions at the end of their chats. Such an
    /// app may still be used now and then on the same data. A first message has parent 0.
    fn join_loose_messages(&self) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute_batch(
            "UPDATE chats SET head_id = (SELECT max(id) FROM messages WHERE chat_id = chats.id)
             WHERE id IN (SELECT chat_id FROM messages WHERE parent_id IS NULL)
                OR (head_id != 0 AND NOT EXISTS (SELECT 1 FROM messages WHERE id = head_id));
             UPDATE messages SET parent_id = p.prev FROM (
                SELECT id, lag(id, 1, 0) OVER (PARTITION BY chat_id ORDER BY id) AS prev
                FROM messages
                WHERE chat_id IN (SELECT chat_id FROM messages WHERE parent_id IS NULL)) p
             WHERE p.id = messages.id AND messages.parent_id IS NULL;",
        )?;
        tx.commit()?;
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

    /// Changes a setting that other windows, which are other processes, may change as well: nothing
    /// is written between reading the old value and writing the new one. With `None` it stays.
    pub fn update_setting<T>(
        &self,
        key: &str,
        change: impl FnOnce(Option<String>) -> (Option<String>, T),
    ) -> Result<T> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let (new, result) = change(self.get_setting(key)?);
        if let Some(new) = new {
            self.set_setting(key, &new)?;
        }
        tx.commit()?;
        Ok(result)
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
        self.chat(self.conn.last_insert_rowid())
    }

    /// A chat for a subagent of chat `parent`. It is deleted together with that chat.
    pub fn create_sub_chat(&self, parent: i64, title: &str) -> Result<Chat> {
        self.conn.execute(
            "INSERT INTO chats (title, parent_id) VALUES (?1, ?2)",
            params![title, parent],
        )?;
        self.chat(self.conn.last_insert_rowid())
    }

    fn chat(&self, id: i64) -> Result<Chat> {
        let sql = format!("SELECT {CHAT_COLUMNS} FROM chats c WHERE c.id = ?1");
        Ok(self.conn.query_row(&sql, params![id], Chat::read)?)
    }

    /// Keeps a chat at the top of the list, or no longer. Does not count as activity in it.
    pub fn set_chat_pinned(&self, chat_id: i64, pinned: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET pinned = ?2 WHERE id = ?1",
            params![chat_id, pinned],
        )?;
        Ok(())
    }

    /// Takes a chat out of the list, or puts it back. Does not count as activity in it.
    pub fn set_chat_archived(&self, chat_id: i64, archived: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET archived = ?2 WHERE id = ?1",
            params![chat_id, archived],
        )?;
        Ok(())
    }

    /// Replaces the tags of a chat. A tag is one word.
    pub fn set_chat_tags(&self, chat_id: i64, tags: &[String]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM chat_tags WHERE chat_id = ?1", params![chat_id])?;
        for tag in tags {
            tx.execute(
                "INSERT OR IGNORE INTO chat_tags (chat_id, tag) VALUES (?1, ?2)",
                params![chat_id, tag],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Marks a message to find it again, or takes the mark off.
    pub fn set_bookmark(&self, message_id: i64, on: bool) -> Result<()> {
        let sql = if on {
            "INSERT OR IGNORE INTO bookmarks (message_id) VALUES (?1)"
        } else {
            "DELETE FROM bookmarks WHERE message_id = ?1"
        };
        self.conn.execute(sql, params![message_id])?;
        Ok(())
    }

    /// The marked messages of all chats, the latest message first.
    pub fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, c.id, c.title, c.folder, substr(m.content, 1, 400), m.created_at
             FROM bookmarks b JOIN messages m ON m.id = b.message_id
             JOIN chats c ON c.id = m.chat_id
             ORDER BY m.created_at DESC, m.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Bookmark {
                message: r.get(0)?,
                chat: r.get(1)?,
                chat_title: r.get(2)?,
                folder: r.get(3)?,
                start: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Most recently active first.
    pub fn list_chats(&self) -> Result<Vec<Chat>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_COLUMNS} FROM chats c ORDER BY c.updated_at DESC, c.id DESC"
        ))?;
        let rows = stmt.query_map([], Chat::read)?;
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
        let mut stmt = self.conn.prepare(&format!(
            "WITH hits AS (
                SELECT c.id, c.parent_id FROM chats c
                WHERE c.title LIKE ?1 ESCAPE '\\'
                   OR EXISTS (SELECT 1 FROM messages m
                              WHERE m.chat_id = c.id AND m.content LIKE ?1 ESCAPE '\\'))
             SELECT {CHAT_COLUMNS} FROM chats c
             WHERE c.id IN (SELECT id FROM hits) OR c.id IN (SELECT parent_id FROM hits)
             ORDER BY c.updated_at DESC, c.id DESC"
        ))?;
        let rows = stmt.query_map(params![pattern], Chat::read)?;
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

    /// The mode of every chat that has one, by the name the app gave it.
    pub fn chat_modes(&self) -> Result<Vec<(i64, String)>> {
        let sql = "SELECT id, mode FROM chats WHERE mode IS NOT NULL";
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Stores the mode of a chat (`None`: the usual one). Does not count as activity in it.
    pub fn set_chat_mode(&self, chat_id: i64, mode: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET mode = ?2 WHERE id = ?1",
            params![chat_id, mode],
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

    /// What was written in a chat but not sent, as stored by `set_draft`.
    pub fn draft(&self, chat_id: i64) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT content FROM drafts WHERE chat_id = ?1")?;
        let mut rows = stmt.query(params![chat_id])?;
        Ok(match rows.next()? {
            Some(r) => Some(r.get(0)?),
            None => None,
        })
    }

    /// Stores a chat's draft; `None` removes it.
    pub fn set_draft(&self, chat_id: i64, content: Option<&str>) -> Result<()> {
        match content {
            Some(content) => self.conn.execute(
                "INSERT INTO drafts (chat_id, content) VALUES (?1, ?2)
                 ON CONFLICT(chat_id) DO UPDATE SET content = excluded.content",
                params![chat_id, content],
            )?,
            None => self
                .conn
                .execute("DELETE FROM drafts WHERE chat_id = ?1", params![chat_id])?,
        };
        Ok(())
    }

    /// The files changed in a chat's latest reply, in the order they were first stored: path
    /// and what `set_changed_file` was given.
    pub fn changed_files(&self, chat_id: i64) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, content FROM changed_files WHERE chat_id = ?1 ORDER BY rowid")?;
        let rows = stmt.query_map(params![chat_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Stores what changed in one file, replacing what was stored for it before.
    pub fn set_changed_file(&self, chat_id: i64, path: &str, content: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO changed_files (chat_id, path, content) VALUES (?1, ?2, ?3)
             ON CONFLICT(chat_id, path) DO UPDATE SET content = excluded.content",
            params![chat_id, path, content],
        )?;
        Ok(())
    }

    /// Stores a chat's changed files in place of all that were stored for it: paths, and the
    /// same as `set_changed_file` takes.
    pub fn replace_changed_files(&self, chat_id: i64, files: &[(&str, String)]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.clear_changed_files(chat_id)?;
        for (path, content) in files {
            self.set_changed_file(chat_id, path, content)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Forgets a chat's changed files, when its next reply starts.
    pub fn clear_changed_files(&self, chat_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM changed_files WHERE chat_id = ?1",
            params![chat_id],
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
            "INSERT INTO messages (chat_id, role, content, account_id, account_name, parent_id)
             VALUES (?1, ?2, ?3, ?4, ?5, 
                     coalesce((SELECT head_id FROM chats WHERE id = ?1), 0))",
            params![
                chat_id,
                role.as_str(),
                content,
                account.map(|a| a.id),
                account.map(|a| a.name.as_str())
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        // What the user writes in again is no longer put away.
        let created_at = self.conn.query_row(
            "UPDATE chats SET updated_at = strftime('%s','now'), head_id = ?2,
                archived = archived AND NOT ?3
             WHERE id = ?1 RETURNING updated_at",
            params![chat_id, id, role == Role::User],
            |r| r.get(0),
        )?;
        Ok(Message {
            id,
            chat_id,
            role,
            content: content.into(),
            account_id: account.map(|a| a.id),
            account_name: account.map(|a| a.name.clone()),
            detail: false,
            answer_at: 0,
            created_at,
            bookmarked: false,
            cost: None,
        })
    }

    /// Adds a reply whose answer starts at `answer_at`, see `Message::answer_at`, and that took
    /// `cost`.
    pub fn add_reply(
        &self,
        chat_id: i64,
        content: &str,
        answer_at: usize,
        cost: Option<ReplyCost>,
        account: Option<&Account>,
    ) -> Result<Message> {
        let tx = self.conn.unchecked_transaction()?;
        let mut m = self.add_message(chat_id, Role::Assistant, content, account)?;
        let tokens = cost.and_then(|c| c.tokens);
        tx.execute(
            "UPDATE messages SET answer_at = ?2, ms = ?3, tokens_fresh = ?4, tokens_cached = ?5,
                tokens_written = ?6 WHERE id = ?1",
            params![
                m.id,
                answer_at as i64,
                cost.map(|c| c.ms),
                tokens.map(|t| t.0),
                tokens.map(|t| t.1),
                tokens.map(|t| t.2),
            ],
        )?;
        tx.commit()?;
        m.answer_at = answer_at;
        m.cost = cost;
        Ok(m)
    }

    /// Adds tool calls to a chat, in order: the line shown for each, and what to keep about it.
    pub fn add_tool_messages(
        &self,
        chat_id: i64,
        calls: &[(String, Option<ToolDetail>)],
    ) -> Result<Vec<Message>> {
        let tx = self.conn.unchecked_transaction()?;
        let mut added = Vec::with_capacity(calls.len());
        for (line, detail) in calls {
            let mut m = self.add_message(chat_id, Role::Tool, line, None)?;
            if let Some(d) = detail {
                let size = d.input.len() + d.output.len() + d.diff.len();
                self.conn.execute(
                    "INSERT OR REPLACE INTO tool_details (message_id, size, ms, input, output, diff)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![m.id, size as i64, d.ms, d.input, d.output, d.diff],
                )?;
                m.detail = true;
            }
            added.push(m);
        }
        tx.commit()?;
        Ok(added)
    }

    /// What was kept about a tool call.
    pub fn tool_detail(&self, message_id: i64) -> Result<Option<ToolDetail>> {
        let mut stmt = self
            .conn
            .prepare("SELECT input, output, diff, ms FROM tool_details WHERE message_id = ?1")?;
        let mut rows = stmt.query(params![message_id])?;
        Ok(match rows.next()? {
            Some(r) => Some(ToolDetail {
                input: r.get(0)?,
                output: r.get(1)?,
                diff: r.get(2)?,
                ms: r.get(3)?,
            }),
            None => None,
        })
    }

    /// Forgets what was kept about the oldest tool calls, so that at most `max` bytes stay. The
    /// lines of those calls stay in their chats.
    pub fn prune_tool_details(&self, max: i64) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare("SELECT message_id, size FROM tool_details ORDER BY message_id DESC")?;
        let mut rows = stmt.query([])?;
        let mut kept = 0;
        while let Some(r) = rows.next()? {
            kept += r.get::<_, i64>(1)?;
            if kept > max {
                let last: i64 = r.get(0)?;
                drop(rows);
                self.conn.execute(
                    "DELETE FROM tool_details WHERE message_id <= ?1",
                    params![last],
                )?;
                break;
            }
        }
        Ok(())
    }

    /// The id of the last message of the shown version of a chat, 0 without any.
    pub fn last_message_id(&self, chat_id: i64) -> Result<i64> {
        let id = self.conn.query_row(
            "SELECT coalesce((SELECT head_id FROM chats WHERE id = ?1), 0)",
            params![chat_id],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    /// The id of a chat's newest message over all its versions, 0 without any.
    pub fn newest_message_id(&self, chat_id: i64) -> Result<i64> {
        let id = self.conn.query_row(
            "SELECT coalesce(max(id), 0) FROM messages WHERE chat_id = ?1",
            params![chat_id],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    /// The messages of the shown version of a chat, in order.
    pub fn messages(&self, chat_id: i64) -> Result<Vec<Message>> {
        let mut stmt = self.conn.prepare(
            "WITH RECURSIVE shown(id, parent_id) AS (
                SELECT m.id, m.parent_id FROM messages m
                WHERE m.id = (SELECT head_id FROM chats WHERE id = ?1) AND m.chat_id = ?1
                UNION ALL
                SELECT m.id, m.parent_id FROM shown s JOIN messages m ON m.id = s.parent_id)
             SELECT m.id, m.chat_id, m.role, m.content, m.account_id, m.account_name,
                    d.message_id IS NOT NULL, m.answer_at, m.created_at,
                    b.message_id IS NOT NULL, m.ms, m.tokens_fresh, m.tokens_cached,
                    m.tokens_written
             FROM shown s JOIN messages m ON m.id = s.id
             LEFT JOIN tool_details d ON d.message_id = m.id
             LEFT JOIN bookmarks b ON b.message_id = m.id
             ORDER BY m.id",
        )?;
        let rows = stmt.query_map(params![chat_id], |r| {
            Ok(Message {
                id: r.get(0)?,
                chat_id: r.get(1)?,
                role: Role::parse(&r.get::<_, String>(2)?),
                content: r.get(3)?,
                account_id: r.get(4)?,
                account_name: r.get(5)?,
                detail: r.get(6)?,
                answer_at: usize::try_from(r.get::<_, i64>(7)?).unwrap_or(0),
                created_at: r.get(8)?,
                bookmarked: r.get(9)?,
                cost: match r.get(10)? {
                    Some(ms) => {
                        let fresh: Option<i64> = r.get(11)?;
                        let tokens = fresh.zip(r.get(12)?).zip(r.get(13)?);
                        Some(ReplyCost {
                            ms,
                            tokens: tokens
                                .map(|((fresh, cached), written)| (fresh, cached, written)),
                        })
                    }
                    None => None,
                },
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Goes back to before message `from_id` (to edit a message or redo a reply). What comes
    /// next is a new version beside it; the old one stays, see `versions`.
    pub fn rewind_chat(&self, chat_id: i64, from_id: i64) -> Result<()> {
        let before: i64 = self.conn.query_row(
            "SELECT parent_id FROM messages WHERE id = ?1 AND chat_id = ?2",
            params![from_id, chat_id],
            |r| r.get(0),
        )?;
        self.set_head(chat_id, before)
    }

    /// Ends the shown version of a chat at a message. Its CLI sessions are forgotten: they hold
    /// other turns, so the next one must start fresh from our history.
    fn set_head(&self, chat_id: i64, head: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE chats SET head_id = ?2 WHERE id = ?1",
            params![chat_id, head],
        )?;
        tx.execute(
            "DELETE FROM chat_sessions WHERE chat_id = ?1",
            params![chat_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Where the shown version of a chat has others beside it, in order.
    pub fn versions(&self, chat_id: i64) -> Result<Vec<Versions>> {
        let mut stmt = self.conn.prepare(
            "WITH RECURSIVE shown(id, parent_id) AS (
                SELECT m.id, m.parent_id FROM messages m
                WHERE m.id = (SELECT head_id FROM chats WHERE id = ?1) AND m.chat_id = ?1
                UNION ALL
                SELECT m.id, m.parent_id FROM shown s JOIN messages m ON m.id = s.parent_id),
             forks AS (
                SELECT parent_id FROM messages WHERE chat_id = ?1
                GROUP BY parent_id HAVING count(*) > 1)
             SELECT s.id, m.id FROM forks f
             JOIN shown s ON s.parent_id = f.parent_id
             JOIN messages m ON m.chat_id = ?1 AND m.parent_id = f.parent_id
             ORDER BY s.id, m.id",
        )?;
        let rows = stmt.query_map(params![chat_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let mut out: Vec<Versions> = Vec::new();
        for row in rows {
            let (at, id) = row?;
            match out.last_mut().filter(|v| v.at == at) {
                Some(v) => v.all.push(id),
                None => out.push(Versions { at, all: vec![id] }),
            }
        }
        Ok(out)
    }

    /// The messages that came after the last one shown, in versions gone back from: something
    /// was undone and nothing took its place yet.
    pub fn left_behind(&self, chat_id: i64) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM messages WHERE chat_id = ?1
             AND parent_id = coalesce((SELECT head_id FROM chats WHERE id = ?1), 0) ORDER BY id",
        )?;
        let rows = stmt.query_map(params![chat_id], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Shows the version of a chat that message `id` is in, up to the last one written in it.
    pub fn show_version(&self, chat_id: i64, id: i64) -> Result<()> {
        // An id is always higher than that of the message before it, so the highest is an end.
        let last: Option<i64> = self.conn.query_row(
            "WITH RECURSIVE below(id) AS (
                SELECT id FROM messages WHERE id = ?2 AND chat_id = ?1
                UNION ALL
                SELECT m.id FROM below b JOIN messages m ON m.chat_id = ?1 AND m.parent_id = b.id)
             SELECT max(id) FROM below",
            params![chat_id, id],
            |r| r.get(0),
        )?;
        match last {
            Some(last) => self.set_head(chat_id, last),
            None => Ok(()),
        }
    }

    /// A new chat with the shown messages of another one up to `last` (none for `None`), in the
    /// same folder and on the same account.
    pub fn branch_chat(&self, chat_id: i64, last: Option<i64>, title: &str) -> Result<Chat> {
        let shown = self.messages(chat_id)?;
        let tx = self.conn.unchecked_transaction()?;
        let chat = self.create_chat(title)?;
        tx.execute(
            "UPDATE chats SET (folder, options, account_id) =
                (SELECT folder, options, account_id FROM chats WHERE id = ?2) WHERE id = ?1",
            params![chat.id, chat_id],
        )?;
        let mut head = 0;
        for m in shown.iter().filter(|m| last.is_some_and(|l| m.id <= l)) {
            tx.execute(
                "INSERT INTO messages
                    (chat_id, role, content, account_id, account_name, created_at, answer_at,
                     ms, tokens_fresh, tokens_cached, tokens_written, parent_id)
                 SELECT ?1, role, content, account_id, account_name, created_at, answer_at,
                        ms, tokens_fresh, tokens_cached, tokens_written, ?3
                 FROM messages WHERE id = ?2",
                params![chat.id, m.id, head],
            )?;
            let id = tx.last_insert_rowid();
            if m.detail {
                tx.execute(
                    "INSERT INTO tool_details (message_id, size, ms, input, output, diff)
                     SELECT ?1, size, ms, input, output, diff
                     FROM tool_details WHERE message_id = ?2",
                    params![id, m.id],
                )?;
            }
            head = id;
        }
        tx.execute(
            "UPDATE chats SET head_id = ?2 WHERE id = ?1",
            params![chat.id, head],
        )?;
        tx.commit()?;
        let folder = self.chat_folder(chat.id)?;
        Ok(Chat { folder, ..chat })
    }

    /// Records what files held before and after a reply.
    pub fn add_file_versions(&self, chat_id: i64, files: &[FileVersion]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for f in files {
            tx.execute(
                "INSERT INTO file_versions (chat_id, after_message, path, before, after, shared)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    chat_id,
                    f.after_message,
                    f.path,
                    f.before,
                    f.after,
                    f.shared
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The recorded files of a chat, in the order they were changed.
    pub fn file_versions(&self, chat_id: i64) -> Result<Vec<FileVersion>> {
        let mut stmt = self.conn.prepare(
            "SELECT after_message, path, before, after, shared FROM file_versions
             WHERE chat_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![chat_id], |r| {
            Ok(FileVersion {
                after_message: r.get(0)?,
                path: r.get(1)?,
                before: r.get(2)?,
                after: r.get(3)?,
                shared: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Every recorded state of a file, over all chats, the newest first: a number that orders
    /// them, before and after.
    pub fn file_states(&self) -> Result<Vec<(i64, String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, before, after FROM file_versions ORDER BY id DESC")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Forgets the recorded files up to this one of `file_states`.
    pub fn forget_file_versions(&self, up_to: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM file_versions WHERE id <= ?1", params![up_to])?;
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
            "UPDATE chat_sessions SET used_at = ?3, context_tokens = ?4,
                context_window = coalesce(?5, context_window)
             WHERE chat_id = ?1 AND account_id = ?2",
            params![
                chat_id,
                account_id,
                state.used_at,
                state.context_tokens,
                state.window
            ],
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
            "SELECT used_at, context_tokens, context_window FROM chat_sessions
             WHERE chat_id = ?1 AND account_id = ?2 AND cwd = ?3
               AND used_at IS NOT NULL AND context_tokens IS NOT NULL",
        )?;
        let mut rows = stmt.query(params![chat_id, account_id, cwd])?;
        Ok(match rows.next()? {
            Some(r) => Some(SessionUse {
                used_at: r.get(0)?,
                context_tokens: r.get(1)?,
                window: r.get(2)?,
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
    fn a_setting_is_changed_from_what_is_stored_now() {
        let db = Db::open_in_memory().unwrap();
        let add = |x: &str| {
            db.update_setting("k", |old| {
                let old = old.unwrap_or_default();
                (Some(format!("{old}{x}")), old)
            })
        };
        assert_eq!(add("a").unwrap(), "");
        assert_eq!(add("b").unwrap(), "a");
        assert_eq!(db.update_setting("k", |_| (None, 1)).unwrap(), 1);
        assert_eq!(db.get_setting("k").unwrap().unwrap(), "ab");
    }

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
    fn tool_calls_keep_what_they_returned_until_there_is_too_much() {
        let db = Db::open_in_memory().unwrap();
        let c = db.create_chat("t").unwrap();
        let detail = |output: &str| ToolDetail {
            input: "make".into(),
            output: output.into(),
            diff: String::new(),
            ms: Some(1200),
        };
        let calls = [
            ("Bash make".to_string(), Some(detail("old, 10 b."))),
            ("Read a".to_string(), None),
            ("Bash make".to_string(), Some(detail("new, 10 b."))),
        ];
        let added = db.add_tool_messages(c.id, &calls).unwrap();
        let kept = |db: &Db| -> Vec<bool> {
            let all = db.messages(c.id).unwrap();
            all.iter().map(|m| m.detail).collect()
        };
        assert_eq!(kept(&db), [true, false, true]);
        assert!(added[0].detail && !added[1].detail && added[0].role == Role::Tool);
        assert_eq!(db.tool_detail(added[0].id).unwrap(), calls[0].1);
        assert_eq!(db.tool_detail(added[1].id).unwrap(), None);

        db.prune_tool_details(28).unwrap();
        assert_eq!(kept(&db), [true, false, true], "14 bytes each");
        db.prune_tool_details(20).unwrap();
        assert_eq!(kept(&db), [false, false, true]);

        // Gone with their messages.
        db.delete_chat(c.id).unwrap();
        assert_eq!(db.tool_detail(added[2].id).unwrap(), None);
    }

    #[test]
    fn going_back_hides_later_messages_and_drops_sessions() {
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
        db.rewind_chat(c.id, m2.id).unwrap();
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
            window: Some(200_000),
        };
        db.set_session_use(chat.id, a.id, used).unwrap();
        assert_eq!(db.session_use(chat.id, a.id, "/w").unwrap(), None);
        db.set_session(chat.id, a.id, "s1", "/w").unwrap();
        assert_eq!(db.session_use(chat.id, a.id, "/w").unwrap(), None);
        db.set_session_use(chat.id, a.id, used).unwrap();
        assert_eq!(db.session_use(chat.id, a.id, "/w").unwrap(), Some(used));
        // A run that was stopped does not know the window, which stays.
        let window = None;
        db.set_session_use(chat.id, a.id, SessionUse { window, ..used })
            .unwrap();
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

    fn texts(db: &Db, chat: i64) -> Vec<String> {
        let all = db.messages(chat).unwrap().into_iter();
        all.map(|m| m.content).collect()
    }

    #[test]
    fn every_version_of_a_chat_can_be_shown_again() {
        let db = Db::open_in_memory().unwrap();
        let c = db.create_chat("t").unwrap().id;
        let other = db.create_chat("u").unwrap().id;
        let add = |role, text| db.add_message(c, role, text, None).unwrap().id;
        db.add_message(other, Role::User, "other", None).unwrap();
        let q1 = add(Role::User, "q1");
        let a1 = add(Role::Assistant, "a1");
        let q2 = add(Role::User, "q2");
        add(Role::Assistant, "a2");
        assert!(db.versions(c).unwrap().is_empty());
        assert!(db.left_behind(c).unwrap().is_empty());

        // Redo the first reply.
        db.rewind_chat(c, a1).unwrap();
        assert_eq!(texts(&db, c), ["q1"]);
        assert_eq!(db.last_message_id(c).unwrap(), q1);
        assert_eq!(db.left_behind(c).unwrap(), [a1]);
        let b1 = add(Role::Assistant, "b1");
        let both = |at| Versions {
            at,
            all: vec![a1, b1],
        };
        assert_eq!(db.versions(c).unwrap(), [both(b1)]);
        assert!(db.left_behind(c).unwrap().is_empty());

        // And back, with all that followed.
        db.show_version(c, a1).unwrap();
        assert_eq!(texts(&db, c), ["q1", "a1", "q2", "a2"]);
        assert_eq!(db.versions(c).unwrap(), [both(a1)]);

        // Editing the very first message has a version of the whole chat.
        db.rewind_chat(c, q1).unwrap();
        assert!(texts(&db, c).is_empty());
        assert_eq!(db.last_message_id(c).unwrap(), 0);
        let r1 = add(Role::User, "r1");
        assert_eq!(texts(&db, c), ["r1"]);
        let firsts = Versions {
            at: r1,
            all: vec![q1, r1],
        };
        assert_eq!(db.versions(c).unwrap(), [firsts]);
        // The last one written in it, not the one shown last.
        db.show_version(c, q1).unwrap();
        assert_eq!(texts(&db, c), ["q1", "b1"]);
        db.show_version(c, q2).unwrap();
        assert_eq!(texts(&db, c), ["q1", "a1", "q2", "a2"]);

        // A message of another chat changes nothing.
        assert!(db.rewind_chat(other, q1).is_err());
        db.show_version(other, q1).unwrap();
        assert_eq!(texts(&db, other), ["other"]);
        db.delete_chat(c).unwrap();
        assert_eq!(db.newest_message_id(c).unwrap(), 0);
    }

    #[test]
    fn a_branch_is_a_chat_of_its_own() {
        let db = Db::open_in_memory().unwrap();
        let a = db.add_account("a", Provider::Claude, "/x").unwrap();
        let c = db.create_chat("t").unwrap().id;
        db.set_chat_folder(c, "/p").unwrap();
        db.set_chat_account(c, a.id).unwrap();
        db.add_message(c, Role::User, "q", None).unwrap();
        let detail = ToolDetail {
            input: "ls".into(),
            ..ToolDetail::default()
        };
        let calls = [("Bash ls".to_owned(), Some(detail.clone()))];
        db.add_tool_messages(c, &calls).unwrap();
        let last = db.add_message(c, Role::Assistant, "r", Some(&a)).unwrap();
        db.add_message(c, Role::User, "more", None).unwrap();

        let b = db.branch_chat(c, Some(last.id), "t, branch").unwrap();
        assert_eq!(b.folder.as_deref(), Some("/p"));
        assert_eq!(db.chat_account(b.id).unwrap(), Some(a.id));
        assert_eq!(texts(&db, b.id), ["q", "Bash ls", "r"]);
        let copied = db.messages(b.id).unwrap();
        assert_eq!(copied[2].account_id, Some(a.id));
        assert_eq!(db.tool_detail(copied[1].id).unwrap(), Some(detail));
        db.add_message(b.id, Role::User, "else", None).unwrap();
        db.delete_chat(c).unwrap();
        assert_eq!(texts(&db, b.id), ["q", "Bash ls", "r", "else"]);
        let empty = db.branch_chat(b.id, None, "e").unwrap();
        assert!(texts(&db, empty.id).is_empty());
    }

    #[test]
    fn file_versions_go_with_their_chat_and_the_oldest_first() {
        let db = Db::open_in_memory().unwrap();
        let (a, b) = (db.create_chat("a").unwrap(), db.create_chat("b").unwrap());
        let file = |n: i64, path: &str| FileVersion {
            after_message: n,
            path: path.into(),
            before: format!("b{n}"),
            after: format!("a{n}"),
            shared: n == 2,
        };
        db.add_file_versions(a.id, &[file(1, "/x"), file(1, "/y")])
            .unwrap();
        db.add_file_versions(b.id, &[file(2, "/x")]).unwrap();
        assert_eq!(db.file_versions(b.id).unwrap(), [file(2, "/x")]);
        let states = db.file_states().unwrap();
        assert_eq!(states.len(), 3);
        assert_eq!((states[0].1.as_str(), states[0].2.as_str()), ("b2", "a2"));
        db.forget_file_versions(states[2].0).unwrap();
        assert_eq!(db.file_versions(a.id).unwrap(), [file(1, "/y")]);
        db.delete_chat(a.id).unwrap();
        assert_eq!(db.file_states().unwrap().len(), 1);
    }

    #[test]
    fn chats_from_before_versions_keep_all_their_messages() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (id INTEGER PRIMARY KEY, title TEXT NOT NULL,
                created_at INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE messages (id INTEGER PRIMARY KEY, chat_id INTEGER NOT NULL
                REFERENCES chats(id) ON DELETE CASCADE, role TEXT NOT NULL,
                content TEXT NOT NULL, account_id INTEGER, account_name TEXT,
                created_at INTEGER NOT NULL DEFAULT 0);
             INSERT INTO chats (id, title) VALUES (1, 'a'), (2, 'b'), (3, 'empty');
             INSERT INTO messages (id, chat_id, role, content) VALUES
                (1, 1, 'user', 'a1'), (2, 2, 'user', 'b1'), (3, 1, 'assistant', 'a2'),
                (5, 1, 'user', 'a3'), (6, 2, 'assistant', 'b2');",
        )
        .unwrap();
        let db = Db::init(conn, None).unwrap();
        assert_eq!(texts(&db, 1), ["a1", "a2", "a3"]);
        assert_eq!(texts(&db, 2), ["b1", "b2"]);
        assert!(texts(&db, 3).is_empty());
        for chat in 1..=3 {
            assert!(db.versions(chat).unwrap().is_empty());
            assert!(db.left_behind(chat).unwrap().is_empty());
        }
        assert!(db.messages(1).unwrap().iter().all(|m| m.answer_at == 0));
        let cost = ReplyCost {
            ms: 1_200,
            tokens: Some((1, 2, 3)),
        };
        db.add_reply(1, "a4", 1, Some(cost), None).unwrap();
        assert_eq!(texts(&db, 1), ["a1", "a2", "a3", "a4"]);
        assert_eq!(db.messages(1).unwrap()[3].answer_at, 1);
        let costs = |chat| {
            db.messages(chat)
                .unwrap()
                .iter()
                .map(|m| m.cost)
                .collect::<Vec<_>>()
        };
        assert_eq!(costs(1), [None, None, None, Some(cost)]);
        let branch = db.branch_chat(1, Some(7), "c").unwrap();
        assert_eq!(db.messages(branch.id).unwrap()[3].answer_at, 1);
        assert_eq!(costs(branch.id), costs(1));
        db.delete_chat(branch.id).unwrap();

        // The older app is used again: it knows no versions, adds one message to a chat, and
        // deletes the end of another.
        db.conn
            .execute_batch(
                "INSERT INTO messages (id, chat_id, role, content) VALUES (20, 1, 'user', 'a5');
                 DELETE FROM messages WHERE chat_id = 2 AND id >= 6;",
            )
            .unwrap();
        let db = Db::init(db.conn, None).unwrap();
        assert_eq!(texts(&db, 1), ["a1", "a2", "a3", "a4", "a5"]);
        assert_eq!(texts(&db, 2), ["b1"]);
        assert!(db.versions(1).unwrap().is_empty());
        // What was gone back from stays so.
        db.rewind_chat(1, 1).unwrap();
        let db = Db::init(db.conn, None).unwrap();
        assert!(texts(&db, 1).is_empty());
        assert_eq!(db.left_behind(1).unwrap(), [1]);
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
        db.set_draft(chat.id, Some("d")).unwrap();
        assert_eq!(db.draft(chat.id).unwrap().as_deref(), Some("d"));
    }

    #[test]
    fn chats_from_before_pins_get_them() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (id INTEGER PRIMARY KEY, title TEXT NOT NULL,
                created_at INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL DEFAULT 0);
             INSERT INTO chats (id, title, updated_at) VALUES (1, 'old', 7);",
        )
        .unwrap();
        let db = Db::init(conn, None).unwrap();
        let old = &db.list_chats().unwrap()[0];
        assert!(!old.pinned && !old.archived && old.tags.is_empty());
        assert_eq!(old.updated_at, 7);
        db.set_chat_pinned(1, true).unwrap();
        assert!(db.list_chats().unwrap()[0].pinned);
    }

    #[test]
    fn chats_from_before_modes_get_them() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE chats (id INTEGER PRIMARY KEY, title TEXT NOT NULL,
                created_at INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL DEFAULT 0);
             INSERT INTO chats (id, title, updated_at) VALUES (1, 'old', 7);",
        )
        .unwrap();
        let db = Db::init(conn, None).unwrap();
        assert!(db.chat_modes().unwrap().is_empty());
        db.set_chat_mode(1, Some("plan")).unwrap();
        assert_eq!(db.chat_modes().unwrap(), [(1, "plan".to_string())]);
        assert_eq!(db.list_chats().unwrap()[0].updated_at, 7);
        db.set_chat_mode(1, None).unwrap();
        assert!(db.chat_modes().unwrap().is_empty());
    }

    #[test]
    fn an_archived_chat_comes_back_when_the_user_writes_in_it() {
        let db = Db::open_in_memory().unwrap();
        let chat = db.create_chat("t").unwrap().id;
        let archived = || db.list_chats().unwrap()[0].archived;
        db.set_chat_archived(chat, true).unwrap();
        db.add_message(chat, Role::Assistant, "still busy", None)
            .unwrap();
        assert!(archived());
        db.add_message(chat, Role::User, "one more thing", None)
            .unwrap();
        assert!(!archived());
    }

    #[test]
    fn tags_are_replaced_and_go_with_their_chat() {
        let db = Db::open_in_memory().unwrap();
        let chat = db.create_chat("t").unwrap().id;
        let tags = |list: &[&str]| list.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        db.set_chat_tags(chat, &tags(&["Work", "bug", "work"]))
            .unwrap();
        assert_eq!(db.list_chats().unwrap()[0].tags, ["bug", "Work"]);
        assert_eq!(db.search_chats("t").unwrap()[0].tags, ["bug", "Work"]);
        db.set_chat_tags(chat, &tags(&["tea"])).unwrap();
        assert_eq!(db.list_chats().unwrap()[0].tags, ["tea"]);
        db.delete_chat(chat).unwrap();
        let left = "SELECT count(*) FROM chat_tags";
        let left: i64 = db.conn.query_row(left, [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn bookmarks_are_found_over_all_chats_and_versions() {
        let db = Db::open_in_memory().unwrap();
        let (a, b) = (db.create_chat("a").unwrap(), db.create_chat("b").unwrap());
        let one = db.add_message(a.id, Role::User, "one", None).unwrap();
        let two = db.add_message(b.id, Role::User, "two", None).unwrap();
        assert!(one.created_at > 0 && !one.bookmarked);
        db.set_bookmark(one.id, true).unwrap();
        db.set_bookmark(one.id, true).unwrap();
        db.set_bookmark(two.id, true).unwrap();
        assert!(db.messages(a.id).unwrap()[0].bookmarked);
        // Another version takes its place in the chat, not in the bookmarks.
        db.rewind_chat(a.id, one.id).unwrap();
        db.add_message(a.id, Role::User, "other", None).unwrap();
        let found = |db: &Db| -> Vec<(i64, i64)> {
            let all = db.bookmarks().unwrap();
            all.iter().map(|b| (b.chat, b.message)).collect()
        };
        assert_eq!(found(&db), [(b.id, two.id), (a.id, one.id)]);
        db.delete_chat(b.id).unwrap();
        db.set_bookmark(one.id, false).unwrap();
        assert!(found(&db).is_empty());
    }

    #[test]
    fn a_draft_goes_with_its_chat() {
        let db = Db::open_in_memory().unwrap();
        let (a, b) = (db.create_chat("a").unwrap(), db.create_chat("b").unwrap());
        assert_eq!(db.draft(a.id).unwrap(), None);
        for (chat, text) in [(&a, "one"), (&a, "two"), (&b, "other")] {
            db.set_draft(chat.id, Some(text)).unwrap();
        }
        assert_eq!(db.draft(a.id).unwrap().as_deref(), Some("two"));
        db.set_draft(b.id, None).unwrap();
        assert_eq!(db.draft(b.id).unwrap(), None);
        db.delete_chat(a.id).unwrap();
        assert_eq!(db.draft(a.id).unwrap(), None);
    }

    #[test]
    fn changed_files_keep_their_order_and_go_with_their_chat() {
        let db = Db::open_in_memory().unwrap();
        let (a, b) = (db.create_chat("a").unwrap(), db.create_chat("b").unwrap());
        for (chat, path, text) in [
            (&a, "/z", "1"),
            (&a, "/b", "2"),
            (&b, "/z", "3"),
            (&a, "/z", "4"),
        ] {
            db.set_changed_file(chat.id, path, text).unwrap();
        }
        let file = |p: &str, c: &str| (p.to_owned(), c.to_owned());
        let stored = db.changed_files(a.id).unwrap();
        assert_eq!(stored, [file("/z", "4"), file("/b", "2")]);
        let new = [("/b", "5".to_owned()), ("/c", "6".to_owned())];
        db.replace_changed_files(a.id, &new).unwrap();
        let stored = db.changed_files(a.id).unwrap();
        assert_eq!(stored, [file("/b", "5"), file("/c", "6")]);
        assert_eq!(db.changed_files(b.id).unwrap().len(), 1);
        db.clear_changed_files(a.id).unwrap();
        assert!(db.changed_files(a.id).unwrap().is_empty());
        assert_eq!(db.changed_files(b.id).unwrap().len(), 1);
        db.delete_chat(b.id).unwrap();
        assert!(db.changed_files(b.id).unwrap().is_empty());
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
