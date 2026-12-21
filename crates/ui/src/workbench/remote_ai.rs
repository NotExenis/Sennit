//! Letting the AI work on a remote folder: the folder is mounted with `sshfs`
//! and the local CLI runs inside the mount. Agent paths are translated back to
//! server paths so tabs, the changes panel and revert keep using the ssh layer.
use super::*;
use crate::bridge;
use std::path::Path;
use store::Account;

/// A remote folder mounted for the AI. Unmounts when dropped.
pub(crate) struct RemoteMount {
    pub label: String,
    pub remote_root: PathBuf,
    pub path: PathBuf,
}

impl Drop for RemoteMount {
    fn drop(&mut self) {
        remote::unmount(&self.path);
    }
}

impl Workbench {
    /// The mount that matches the open remote folder, if there is one.
    pub(crate) fn current_mount(&self) -> Option<&RemoteMount> {
        let (m, r, w) = (
            self.mount.as_ref()?,
            self.remote.as_ref()?,
            self.workspace.as_ref()?,
        );
        (m.label == r.label() && &m.remote_root == w).then_some(m)
    }

    /// Maps a path inside the mount to the server path (anything else is unchanged).
    pub(crate) fn agent_to_workspace(&self, p: &Path) -> PathBuf {
        match self.mount.as_ref().and_then(|m| {
            p.strip_prefix(&m.path)
                .ok()
                .map(|rest| m.remote_root.join(rest))
        }) {
            Some(mapped) => mapped,
            None => p.to_path_buf(),
        }
    }

    /// Mounts the open remote folder, then starts the turn.
    pub(crate) fn mount_then(
        &mut self,
        chat_id: i64,
        text: String,
        account: Account,
        prior: Vec<store::Message>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(session), Some(root)) = (self.remote.clone(), self.workspace.clone()) else {
            return;
        };
        if !remote::sshfs_available() {
            self.notice =
                "The AI can only work on server files through sshfs, which is not installed. \
                Install the sshfs package (on Arch: sudo pacman -S sshfs), then press Retry."
                    .into();
            cx.notify();
            return;
        }
        if self.mounting {
            return;
        }
        // Mounting drops the old mount, which another chat's agent may still be working in.
        if let Some(m) = self.mount.as_ref() {
            if self.runs.values().any(|r| r.cwd == m.path) {
                self.notice =
                    "Another chat is still working in the server folder that was open before. \
                    Wait for it or stop it, then press Retry."
                        .into();
                cx.notify();
                return;
            }
        }
        self.mounting = true;
        self.mount = None; // unmounts a stale or different mount first
        self.notice = format!("Mounting {} for the AI…", session.label());
        cx.notify();
        let root_s = root.to_string_lossy().into_owned();
        let mp = session.mount_point(&self.root, &root_s);
        let label = session.label();
        cx.spawn_in(window, async move |this, cx| {
            let (s2, r2, m2) = (session.clone(), root_s.clone(), mp.clone());
            let res = bridge::run(async move { s2.mount(&r2, &m2).await })
                .await
                .and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                this.mounting = false;
                match res {
                    Ok(()) => {
                        this.mount = Some(RemoteMount {
                            label,
                            remote_root: root,
                            path: mp,
                        });
                        this.notice.clear();
                        this.start_turn(chat_id, text, account, prior, window, cx);
                    }
                    Err(e) => {
                        this.notice = format!("Could not mount {label}: {e}");
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}
