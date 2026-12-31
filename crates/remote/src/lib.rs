//! SSH hosts and connection checks, driven by the system `ssh` binary. No UI code.
//!
//! We never read keys, passphrases or passwords, never edit `known_hosts` or
//! `~/.ssh/config` (the config is only read), and anything interactive happens
//! in a real terminal running plain `ssh`.
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

mod exec;
mod files;
mod mount;
mod options;
mod trash;
pub use exec::{End, Facts, Job, Output};
pub use files::{FileStamp, RemoteEntry, RemoteError, SearchHit, SearchOptions, Session};

/// Keeps `ssh` from flashing a console window on Windows (no effect elsewhere).
pub(crate) fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    cmd
}

/// A local `Path` that holds a remote (POSIX) path, as text with `/` separators.
pub fn posix_path(p: &Path) -> String {
    files::posix(&p.to_string_lossy()).into_owned()
}
pub use mount::{is_mounted, mount, mount_point, sshfs_available, unmount};
pub use options::{connect_timeout_secs, persist_hours, set_options, sshfs_cache_seconds};
pub use trash::TrashEntry;

/// A host entry parsed from `~/.ssh/config` (patterns like `*` are skipped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigHost {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
}

/// What to connect to. For config hosts `destination` is the alias, so ssh
/// applies the user's own config (keys, ProxyJump, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub destination: String,
    pub port: Option<u16>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TargetError {
    #[error("enter a host like user@host or user@host:2222")]
    Empty,
    #[error("that is not a valid host name")]
    Invalid,
    #[error("invalid port")]
    Port,
}

impl Target {
    /// A host from the ssh config, addressed by alias.
    pub fn alias(alias: &str) -> Result<Self, TargetError> {
        check_destination(alias)?;
        Ok(Self {
            destination: alias.to_string(),
            port: None,
        })
    }

    /// Parses `[user@]host[:port]`. Rejects anything ssh could read as an option.
    pub fn parse(input: &str) -> Result<Self, TargetError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(TargetError::Empty);
        }
        let (dest, port) = match input.rsplit_once(':') {
            Some((d, p)) if !d.contains(':') => {
                (d, Some(p.parse::<u16>().map_err(|_| TargetError::Port)?))
            }
            _ => (input, None),
        };
        if port == Some(0) {
            return Err(TargetError::Port);
        }
        check_destination(dest)?;
        Ok(Self {
            destination: dest.to_string(),
            port,
        })
    }

    /// Text shown in lists, e.g. `user@host:2222`.
    pub fn display(&self) -> String {
        match self.port {
            Some(p) => format!("{}:{p}", self.destination),
            None => self.destination.clone(),
        }
    }
}

fn check_destination(d: &str) -> Result<(), TargetError> {
    let ok = !d.is_empty()
        && d.len() <= 255
        && !d.starts_with('-')
        && !d.starts_with('@')
        && !d.ends_with('@')
        && d.matches('@').count() <= 1
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'));
    if ok {
        Ok(())
    } else {
        Err(TargetError::Invalid)
    }
}

/// Parses ssh_config text into concrete hosts. `Match`/`Include` are ignored.
pub fn parse_config(text: &str) -> Vec<ConfigHost> {
    let mut hosts: Vec<ConfigHost> = Vec::new();
    // Indices into `hosts` that the current `Host` line defines.
    let mut current: Vec<usize> = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (
                k.to_lowercase(),
                v.trim_start_matches(['=', ' ', '\t']).trim(),
            ),
            None => continue,
        };
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    let concrete = !alias.contains(['*', '?', '!']);
                    if concrete && check_destination(alias).is_ok() {
                        hosts.push(ConfigHost {
                            alias: alias.to_string(),
                            hostname: None,
                            user: None,
                            port: None,
                        });
                        current.push(hosts.len() - 1);
                    }
                }
            }
            "match" => current.clear(),
            "hostname" | "user" | "port" => {
                for &i in &current {
                    let h = &mut hosts[i];
                    match key.as_str() {
                        "hostname" => h.hostname.get_or_insert_with(|| value.to_string()),
                        "user" => h.user.get_or_insert_with(|| value.to_string()),
                        _ => {
                            if h.port.is_none() {
                                h.port = value.parse().ok();
                            }
                            continue;
                        }
                    };
                }
            }
            _ => {}
        }
    }
    hosts
}

/// Reads `~/.ssh/config` (read-only). A missing or unreadable file gives no hosts.
pub fn read_user_config() -> Vec<ConfigHost> {
    std::env::home_dir()
        .map(|h| h.join(".ssh").join("config"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse_config(&t))
        .unwrap_or_default()
}

/// Whether connections can be shared through one persistent master (OpenSSH on Unix).
/// OpenSSH for Windows has no multiplexing: every operation opens its own connection, so
/// logins must work without a prompt (an ssh key, with ssh-agent for passphrases).
pub const MULTIPLEXING: bool = cfg!(unix);

/// Options shared by every connection to a target: multiplex through one
/// persistent master so checks, terminals and file operations reuse a login.
pub(crate) fn base_args(target: &Target, control_dir: &Path) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    if MULTIPLEXING {
        a.extend([
            "-o".to_string(),
            "ControlMaster=auto".to_string(),
            "-o".to_string(),
            format!("ControlPath={}/%C", control_dir.display()),
            "-o".to_string(),
            format!("ControlPersist={}h", persist_hours()),
        ]);
    }
    if let Some(p) = target.port {
        a.push("-p".into());
        a.push(p.to_string());
    }
    a.push("--".into());
    a.push(target.destination.clone());
    a
}

/// Program and arguments for an interactive session (for the terminal pane).
/// Prompts (password, passphrase, host key) are answered there by the user.
pub fn terminal_command(target: &Target, control_dir: &Path) -> Vec<String> {
    let mut c = vec!["ssh".to_string()];
    c.extend(base_args(target, control_dir));
    c
}

/// For logging in only: authenticates (prompts are answered in the terminal) and
/// leaves the multiplexed connection running, without starting a remote shell.
pub fn login_command(target: &Target, control_dir: &Path) -> Vec<String> {
    let mut c = terminal_command(target, control_dir);
    c.insert(1, "-N".to_string());
    c
}

/// Like `terminal_command`, but starts the remote login shell in `dir`.
/// Falls back to the plain session if the path has a quote (it could not be
/// quoted safely for every login shell).
pub fn terminal_command_in(target: &Target, control_dir: &Path, dir: &str) -> Vec<String> {
    let dir = &*files::posix(dir);
    let mut c = terminal_command(target, control_dir);
    if !dir.contains(['\'', '"', '\\', '\n', '$', '`']) {
        c.push(format!("cd '{dir}' && exec $SHELL -l"));
        c.insert(1, "-t".to_string());
    }
    c
}

/// Whether a multiplexed connection to the target is currently open
/// (`ssh -O check`; never connects or prompts).
pub async fn is_connected(target: &Target, control_dir: &Path) -> bool {
    control_op("check", target, control_dir).await.is_ok()
}

/// Closes the target's multiplexed connection (`ssh -O exit`). Succeeds when
/// there was none; any session running through it ends.
pub async fn disconnect(target: &Target, control_dir: &Path) -> Result<(), String> {
    match control_op("exit", target, control_dir).await {
        Ok(()) => Ok(()),
        Err(e) if no_master(&e) => Ok(()),
        Err(e) => Err(e),
    }
}

/// ssh's complaint when no master is running for the socket.
fn no_master(stderr: &str) -> bool {
    let l = stderr.to_lowercase();
    l.contains("no such file")
        || l.contains("control socket connect")
        || l.contains("connection refused")
}

#[cfg(not(unix))]
async fn control_op(op: &str, target: &Target, control_dir: &Path) -> Result<(), String> {
    // No master to ask: "connected" means a non-interactive login works right now,
    // and there is nothing to close.
    if op == "exit" {
        return Ok(());
    }
    match check(target, control_dir).await {
        Check::Ready => Ok(()),
        Check::NeedsTerminal(m) | Check::Unreachable(m) => Err(m),
    }
}

#[cfg(unix)]
async fn control_op(op: &str, target: &Target, control_dir: &Path) -> Result<(), String> {
    let out = tokio::time::timeout(
        Duration::from_secs(10),
        Command::new("ssh")
            .args(["-O", op])
            .args(base_args(target, control_dir))
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "timed out".to_string())?
    .map_err(|e| format!("could not run ssh: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Result of a non-interactive connection attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// Connected without any prompt; the multiplexed master is now running.
    Ready,
    /// Needs a password, passphrase or host-key confirmation: open a terminal.
    NeedsTerminal(String),
    /// Could not reach the host at all.
    Unreachable(String),
}

/// Tries `ssh -o BatchMode=yes <target> true` (never prompts) and classifies the outcome.
pub async fn check(target: &Target, control_dir: &Path) -> Check {
    if let Err(e) = std::fs::create_dir_all(control_dir) {
        return Check::Unreachable(format!("cannot create the connection folder: {e}"));
    }
    set_private(control_dir);
    let mut cmd = Command::new("ssh");
    cmd.args(["-o", "BatchMode=yes", "-o"])
        .arg(format!("ConnectTimeout={}", connect_timeout_secs()))
        .args(base_args(target, control_dir))
        .arg("true")
        .kill_on_drop(true);
    quiet(&mut cmd);
    let out = tokio::time::timeout(Duration::from_secs(25), cmd.output()).await;
    match out {
        Err(_) => Check::Unreachable("timed out".into()),
        Ok(Err(e)) => Check::Unreachable(format!("could not run ssh: {e}")),
        Ok(Ok(o)) if o.status.success() => Check::Ready,
        Ok(Ok(o)) => classify(&String::from_utf8_lossy(&o.stderr)),
    }
}

#[cfg(unix)]
pub(crate) fn set_private(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
pub(crate) fn set_private(_dir: &Path) {}

/// Maps ssh's error text to what the user has to do next.
pub fn classify(stderr: &str) -> Check {
    let msg = stderr
        .trim()
        .lines()
        .last()
        .unwrap_or("")
        .trim()
        .to_string();
    let l = stderr.to_lowercase();
    let interactive = [
        "permission denied",
        "host key verification failed",
        "remote host identification has changed",
        "passphrase",
        "no matching host key",
    ];
    if interactive.iter().any(|k| l.contains(k)) {
        Check::NeedsTerminal(msg)
    } else {
        Check::Unreachable(if msg.is_empty() {
            "connection failed".into()
        } else {
            msg
        })
    }
}

/// Where control sockets would go. Without multiplexing (Windows) the folder is not used.
#[cfg(not(unix))]
pub fn control_dir(data_dir: &Path) -> PathBuf {
    let dir = data_dir.join("ssh-control");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Longest control folder that still fits ssh's socket path limit: the Unix
/// socket path may be 107 bytes, and ssh appends `/` + the 40-char `%C` hash
/// + a 17-char temporary suffix.
#[cfg(unix)]
const MAX_CONTROL_DIR: usize = 49;

/// The folder for ssh control sockets, created private (0700) and owned by us.
/// Uses `<data_dir>/ssh-control` when that is short enough, else a short folder
/// in `$XDG_RUNTIME_DIR` or `/tmp`, because ssh refuses longer socket paths.
#[cfg(unix)]
pub fn control_dir(data_dir: &Path) -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    // Our user id: the owner of /proc/self (Linux), else of the home folder (macOS has no /proc).
    let uid = std::fs::metadata("/proc/self")
        .or_else(|_| std::fs::metadata(std::env::home_dir().unwrap_or_default()))
        .map(|m| m.uid())
        .unwrap_or(0);
    let mut candidates = vec![data_dir.join("ssh-control")];
    if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR") {
        candidates.push(Path::new(&rt).join("sennit-ssh"));
    }
    candidates.push(PathBuf::from(format!("/tmp/sennit-ssh-{uid}")));
    let fits = |p: &PathBuf| p.as_os_str().len() <= MAX_CONTROL_DIR;
    let usable = candidates
        .iter()
        .filter(|p| fits(p))
        .find(|p| private_dir(p, uid));
    // Last resort (never expected): the preferred folder even if ssh may reject it.
    usable.cloned().unwrap_or_else(|| candidates.remove(0))
}

/// Creates `dir` with mode 0700 if needed; true when it is a folder we own.
#[cfg(unix)]
fn private_dir(dir: &Path, uid: u32) -> bool {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let _ = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir);
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() && m.uid() == uid => {
            if m.permissions().mode() & 0o077 != 0 {
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_hosts_and_skips_patterns() {
        let cfg = "\
Host *\n  ServerAliveInterval 30\n\n\
Host web prod-web # comment\n  HostName 10.0.0.5\n  User deploy\n  Port 2200\n\n\
Host db\n  hostname=db.example.com\n\n\
Match host foo\n  User x\n\n\
Host *.internal !bad\n  User y\n";
        let h = parse_config(cfg);
        let names: Vec<_> = h.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["web", "prod-web", "db"]);
        assert_eq!(h[0].hostname.as_deref(), Some("10.0.0.5"));
        assert_eq!(h[0].user.as_deref(), Some("deploy"));
        assert_eq!(h[0].port, Some(2200));
        assert_eq!(h[1].port, Some(2200));
        assert_eq!(h[2].hostname.as_deref(), Some("db.example.com"));
    }

    #[test]
    fn parses_targets() {
        let t = Target::parse(" me@host.example:2222 ").unwrap();
        assert_eq!(t.destination, "me@host.example");
        assert_eq!(t.port, Some(2222));
        assert_eq!(t.display(), "me@host.example:2222");
        assert_eq!(Target::parse("host").unwrap().port, None);
        assert_eq!(Target::parse(""), Err(TargetError::Empty));
        assert_eq!(Target::parse("host:abc"), Err(TargetError::Port));
        assert_eq!(Target::parse("host:0"), Err(TargetError::Port));
    }

    #[test]
    fn rejects_option_injection_and_odd_characters() {
        for bad in [
            "-oProxyCommand=x",
            "a b",
            "a;b",
            "@host",
            "me@",
            "a@b@c",
            "$(x)",
        ] {
            assert_eq!(Target::parse(bad), Err(TargetError::Invalid), "{bad}");
        }
        assert!(Target::alias("-x").is_err());
    }

    #[test]
    fn terminal_command_uses_multiplexing_and_stops_option_parsing() {
        let t = Target::parse("me@h:22").unwrap();
        let c = terminal_command(&t, Path::new("/d"));
        assert_eq!(c[0], "ssh");
        assert_eq!(
            c.iter().any(|a| a == "ControlPath=/d/%C"),
            MULTIPLEXING,
            "multiplexing options only where ssh supports them"
        );
        let dd = c.iter().position(|a| a == "--").unwrap();
        assert_eq!(c[dd + 1], "me@h");
        assert_eq!(c.last().unwrap(), "me@h");
    }

    #[tokio::test]
    async fn check_reports_unreachable_for_a_closed_port() {
        if Command::new("ssh").arg("-V").output().await.is_err() {
            return; // no ssh on this machine
        }
        let dir = std::env::temp_dir().join("sennit-remote-test");
        let t = Target::parse("nobody@127.0.0.1:1").unwrap();
        assert!(matches!(check(&t, &dir).await, Check::Unreachable(_)));
    }

    #[test]
    fn login_command_starts_no_remote_shell() {
        let t = Target::parse("me@h").unwrap();
        let c = login_command(&t, Path::new("/d"));
        assert_eq!(&c[..2], ["ssh", "-N"]);
        assert_eq!(c.last().unwrap(), "me@h");
    }

    #[test]
    fn terminal_in_dir_forces_a_tty_and_skips_unsafe_paths() {
        let t = Target::parse("me@h").unwrap();
        let c = terminal_command_in(&t, Path::new("/d"), "/srv/my app");
        assert_eq!(c[1], "-t");
        assert_eq!(c.last().unwrap(), "cd '/srv/my app' && exec $SHELL -l");
        let c = terminal_command_in(&t, Path::new("/d"), "/it's");
        assert_eq!(c, terminal_command(&t, Path::new("/d")));
    }

    #[tokio::test]
    async fn disconnect_without_a_connection_is_fine() {
        if Command::new("ssh").arg("-V").output().await.is_err() {
            return;
        }
        // Through control_dir: macOS temp folders are too long for a socket path.
        let dir = control_dir(&std::env::temp_dir().join("sennit-remote-test-disc"));
        let _ = std::fs::create_dir_all(&dir);
        let t = Target::parse("nobody@127.0.0.1:1").unwrap();
        assert!(!is_connected(&t, &dir).await);
        assert_eq!(disconnect(&t, &dir).await, Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn control_dir_always_fits_the_socket_limit_and_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let long = std::env::temp_dir().join("x".repeat(80));
        let d = control_dir(&long);
        assert!(d.as_os_str().len() <= MAX_CONTROL_DIR, "{d:?}");
        assert!(d.is_dir());
        assert_eq!(
            std::fs::metadata(&d).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // A short data dir is used as is.
        // Short on every platform (macOS temp folders are long).
        let short = PathBuf::from("/tmp/sennit-cd");
        assert_eq!(control_dir(&short), short.join("ssh-control"));
        let _ = std::fs::remove_dir_all(&short);
    }

    #[test]
    fn classifies_ssh_errors() {
        assert!(matches!(
            classify("me@h: Permission denied (publickey,password)."),
            Check::NeedsTerminal(_)
        ));
        assert!(matches!(
            classify("Host key verification failed."),
            Check::NeedsTerminal(_)
        ));
        assert!(matches!(
            classify("ssh: connect to host h port 22: Connection refused"),
            Check::Unreachable(_)
        ));
        assert!(matches!(classify(""), Check::Unreachable(_)));
    }
}
