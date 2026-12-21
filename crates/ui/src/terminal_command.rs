//! `sennit` in a terminal: installing the command for the AppImage and the Mac app (packages and
//! the Windows installer do it themselves), and how the program behaves when started with it.
//! UI-free.
use crate::update::Platform;
use std::path::{Path, PathBuf};

/// Set for the copy that goes on in the background after a start in a terminal. In debug builds
/// it can be set by hand to get the same behaviour.
const FROM_TERMINAL: &str = "SENNIT_FROM_TERMINAL";

/// Second line of the script, by which our own is recognised.
const MARK: &str = "# Starts Sennit. Written by Sennit (Settings > About).";

/// What the command has to start, if this kind of installation needs one.
pub fn target(platform: &Platform) -> Option<PathBuf> {
    match platform {
        Platform::AppImage(p) => Some(p.clone()),
        Platform::MacApp(_) => std::env::current_exe().and_then(|p| p.canonicalize()).ok(),
        _ => None,
    }
}

/// Where the command goes.
pub fn command_path() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join(".local/bin/sennit"))
}

fn script(target: &Path) -> String {
    let quoted = target.to_string_lossy().replace('\'', r"'\''");
    format!("#!/bin/sh\n{MARK}\nexec '{quoted}' \"$@\"\n")
}

/// Whether the command is there and starts `target`.
pub fn is_installed(command: &Path, target: &Path) -> bool {
    std::fs::read_to_string(command).is_ok_and(|t| t == script(target))
}

/// Writes the command. A file of that name that is not ours is left alone.
pub fn install(command: &Path, target: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(command).is_ok() {
        let ours = std::fs::read_to_string(command).is_ok_and(|t| t.contains(MARK));
        if !ours {
            return Err(format!(
                "{} already exists and is not from Sennit",
                command.display()
            ));
        }
    }
    let write = || -> std::io::Result<()> {
        if let Some(dir) = command.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(command, script(target))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(command, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    };
    write().map_err(|e| format!("could not write {}: {e}", command.display()))
}

/// Whether a shell would find commands in `dir`.
pub fn on_path(dir: &Path) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d == dir))
}

/// Whether the app was started in a terminal, so the folder it was started in means something.
/// Call once, before any thread starts: it also takes the mark out of the environment, or
/// `sennit` in the app's own terminal would inherit it. On Windows this connects to the
/// terminal, so help and errors are seen there.
pub fn started_in_terminal() -> bool {
    let marked = std::env::var_os(FROM_TERMINAL).is_some();
    std::env::remove_var(FROM_TERMINAL);
    #[cfg(windows)]
    let terminal = console::attach();
    #[cfg(not(windows))]
    let terminal = {
        use std::io::IsTerminal;
        cfg!(not(debug_assertions)) && std::io::stdout().is_terminal()
    };
    marked || terminal
}

/// Goes on in the background so the terminal is free again, like other editors do. True when a
/// copy took over and this process can end.
#[cfg(unix)]
pub fn detach() -> bool {
    use std::io::IsTerminal;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    // `cargo run` should keep showing the log. A Flatpak sandbox ends with its first process.
    if cfg!(debug_assertions)
        || !std::io::stdout().is_terminal()
        || Path::new("/.flatpak-info").exists()
    {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    // The files an AppImage mounts are gone once it ends, so the AppImage itself is started.
    let inside = std::env::var_os("APPDIR").is_some_and(|d| exe.starts_with(d));
    let program = std::env::var_os("APPIMAGE")
        .filter(|_| inside)
        .map_or(exe, PathBuf::from);
    std::process::Command::new(program)
        .args(std::env::args_os().skip(1))
        .env(FROM_TERMINAL, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .is_ok()
}

/// Windows does not make a terminal wait for a windowed program.
#[cfg(not(unix))]
pub fn detach() -> bool {
    #[cfg(windows)]
    console::release();
    false
}

/// The release build is a windowed program, which starts without a console.
#[cfg(windows)]
mod console {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn FreeConsole() -> i32;
    }
    const PARENT: u32 = u32::MAX;

    /// Connects to the console this was started from; false if there is none.
    pub fn attach() -> bool {
        // SAFETY: takes a plain number and only changes which console this process uses.
        unsafe { AttachConsole(PARENT) != 0 }
    }

    /// Lets go of it again, or closing that terminal would close the app.
    pub fn release() {
        if cfg!(not(debug_assertions)) {
            // SAFETY: no arguments; does nothing without a console.
            unsafe { FreeConsole() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn writes_the_command_but_never_over_another_file() {
        let d = std::env::temp_dir().join(format!("sennit-test-cmd-{}", std::process::id()));
        let command = d.join("bin/sennit");
        let app = Path::new("/apps/Sen'nit.AppImage");
        install(&command, app).unwrap();
        assert!(is_installed(&command, app));
        let text = std::fs::read_to_string(&command).unwrap();
        assert!(text.ends_with("exec '/apps/Sen'\\''nit.AppImage' \"$@\"\n"));

        // Moved app: our own script is replaced.
        let moved = Path::new("/other/Sennit.AppImage");
        assert!(!is_installed(&command, moved));
        install(&command, moved).unwrap();
        assert!(is_installed(&command, moved));

        std::fs::write(&command, "#!/bin/sh\necho mine\n").unwrap();
        assert!(install(&command, moved).is_err());
        assert!(std::fs::read_to_string(&command).unwrap().contains("mine"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
