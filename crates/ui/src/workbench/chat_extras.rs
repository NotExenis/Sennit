//! Chat conveniences: editing a sent message, regenerating the last reply, and `@file`
//! mentions in the composer.
use super::Workbench;
use crate::bridge;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use store::Role;

/// Most files offered for one `@` mention.
const MENTION_MAX: usize = 8;
/// Most files listed from the folder for mentions.
const MENTION_FILES_MAX: usize = 20_000;

/// The `@word` being typed just before `cursor`: its byte start (the `@`) and the text after
/// the `@`. Only at the start of the text or after whitespace, so emails do not count.
pub(crate) fn mention_at(text: &str, cursor: usize) -> Option<(usize, &str)> {
    let head = text.get(..cursor)?;
    let start = head.rfind(char::is_whitespace).map_or(0, |i| {
        i + head[i..].chars().next().map_or(1, char::len_utf8)
    });
    let word = &head[start..];
    let query = word.strip_prefix('@')?;
    Some((start, query))
}

/// Files matching a mention query, best first: names starting with it, then names
/// containing it, then paths containing it (all case-insensitive). Ties keep shorter paths.
pub(crate) fn rank_files(files: &[PathBuf], root: &Path, query: &str, n: usize) -> Vec<PathBuf> {
    let q = query.to_lowercase();
    let mut scored: Vec<(u8, usize, &PathBuf)> = files
        .iter()
        .filter_map(|p| {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(p)
                .to_string_lossy()
                .to_lowercase();
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let rank = if name.starts_with(&q) {
                0
            } else if name.contains(&q) {
                1
            } else if rel.contains(&q) {
                2
            } else {
                return None;
            };
            Some((rank, rel.len(), p))
        })
        .collect();
    scored.sort_by_key(|(r, len, _)| (*r, *len));
    scored
        .into_iter()
        .take(n)
        .map(|(_, _, p)| p.clone())
        .collect()
}

impl Workbench {
    /// Puts a sent message back in the composer (with its attachments). Sending it then
    /// replaces that message and everything after it.
    pub(crate) fn edit_message(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.run_here().is_some() || self.draft_in_the_way(cx) {
            return;
        }
        let Some(m) = self
            .messages
            .iter()
            .find(|m| m.id == id && m.role == Role::User)
        else {
            return;
        };
        let (body, files) = super::chat::split_attachments(&m.content);
        self.attachments = files;
        self.editing = Some(id);
        self.chat_input.update(cx, |s, cx| {
            s.set_value(body, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Whether the composer holds something that editing a message would overwrite. Says so.
    pub(crate) fn draft_in_the_way(&mut self, cx: &mut Context<Self>) -> bool {
        let draft =
            !self.chat_input.read(cx).value().trim().is_empty() || !self.attachments.is_empty();
        if draft {
            self.notice = "Send or clear what you are writing first.".into();
            cx.notify();
        }
        draft
    }

    /// Another message goes out in the chat, so what is in the composer replaces nothing.
    pub(crate) fn drop_edit(&mut self, chat_id: i64) {
        if self.current == Some(chat_id) {
            self.editing = None;
        }
    }

    pub(crate) fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            self.attachments.clear();
            self.chat_input
                .update(cx, |s, cx| s.set_value("", window, cx));
            cx.notify();
        }
    }

    /// Before sending an edited message: drops the original and everything after it.
    /// Returns false if that failed (nothing is sent then).
    pub(crate) fn apply_pending_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(id), Some(chat)) = (self.editing.take(), self.current) else {
            return true;
        };
        if let Err(e) = self.db.truncate_chat(chat, id) {
            self.notice = format!("Could not edit the message: {e}");
            cx.notify();
            return false;
        }
        self.messages.retain(|m| m.id < id);
        true
    }

    /// Runs the last message again in place of its reply, on the account picked now. Files
    /// the agent changed are left as they are (undo them from the changes panel).
    pub(crate) fn regenerate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(chat), None) = (self.current, self.run_here()) else {
            return;
        };
        let Some(user) = self.messages.iter().rposition(|m| m.role == Role::User) else {
            return;
        };
        let Some(account) = self.selected else {
            self.notice = "Pick an account first.".into();
            cx.notify();
            return;
        };
        // Everything after the question: the reply and its tool lines.
        if let Some(first) = self.messages.get(user + 1).map(|m| m.id) {
            if let Err(e) = self.db.truncate_chat(chat, first) {
                self.notice = format!("Could not remove the old reply: {e}");
                cx.notify();
                return;
            }
            self.messages.truncate(user + 1);
        }
        self.retry_on(account, window, cx);
    }

    /// The `@file` suggestions for the composer, loading the folder's file list the first
    /// time an `@` is typed.
    pub(crate) fn mention_matches(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(usize, usize, Vec<PathBuf>)> {
        let open = || self.workspace.clone().filter(|_| self.remote.is_none());
        let root = self.chat_home.clone().or_else(open)?;
        let (text, cursor) = {
            let s = self.chat_input.read(cx);
            (s.value().to_string(), s.cursor())
        };
        let (start, query) = mention_at(&text, cursor)?;
        match &self.mention_files {
            Some((r, files)) if *r == root => {
                let found = rank_files(files, &root, query, MENTION_MAX);
                (!found.is_empty()).then_some((start, cursor, found))
            }
            _ => {
                if !self.mention_loading {
                    self.mention_loading = true;
                    let r = root.clone();
                    cx.spawn_in(window, async move |this, cx| {
                        let rr = r.clone();
                        let files = bridge::run(async move {
                            tokio::task::spawn_blocking(move || {
                                crate::workspace::list_files(&rr, MENTION_FILES_MAX).0
                            })
                            .await
                            .unwrap_or_default()
                        })
                        .await
                        .unwrap_or_default();
                        this.update(cx, |this, cx| {
                            this.mention_loading = false;
                            this.mention_files = Some((r, files));
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                }
                None
            }
        }
    }

    /// Picking a suggestion: the `@word` leaves the text and the file becomes an attachment.
    pub(crate) fn pick_mention(
        &mut self,
        start: usize,
        end: usize,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.chat_input.read(cx).value().to_string();
        if let (Some(a), Some(b)) = (text.get(..start), text.get(end..)) {
            let joined = format!("{a}{}", b.strip_prefix(' ').unwrap_or(b));
            self.chat_input.update(cx, |s, cx| {
                s.set_value(joined, window, cx);
                s.set_selected_range(start..start, cx);
                s.focus(window, cx);
            });
        }
        self.attach_path(&path, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn finds_the_mention_being_typed() {
        assert_eq!(mention_at("look at @mai", 12), Some((8, "mai")));
        assert_eq!(mention_at("@", 1), Some((0, "")));
        assert_eq!(mention_at("mail me@x.com", 13), None);
        assert_eq!(mention_at("@a b", 4), None);
        assert_eq!(mention_at("é @x", "é @x".len()), Some((3, "x")));
    }

    #[core::prelude::v1::test]
    fn ranks_name_prefix_first() {
        let root = Path::new("/w");
        let files: Vec<PathBuf> = [
            "/w/src/chat.rs",
            "/w/src/workbench/chat_view.rs",
            "/w/docs/mychat.md",
            "/w/chats/a.txt",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let got = rank_files(&files, root, "Chat", 8);
        assert_eq!(
            got,
            [
                PathBuf::from("/w/src/chat.rs"),
                PathBuf::from("/w/src/workbench/chat_view.rs"),
                PathBuf::from("/w/docs/mychat.md"),
                PathBuf::from("/w/chats/a.txt"),
            ]
        );
        assert!(rank_files(&files, root, "zzz", 8).is_empty());
    }
}
