//! Opening an installed program, a game or a web address by its name, as the start menu would.
use crate::apps::plain;
use crate::Result;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Opens `what` and says what that was. `Ok(None)`: nothing is called that.
pub fn open(what: &str) -> Result<Option<String>> {
    let what = what.trim();
    if what.starts_with("https://") || what.starts_with("http://") {
        let ok = what.len() < 2000 && !what.chars().any(|c| c.is_whitespace() || c.is_control());
        if !ok {
            return Err("that is not a web address".into());
        }
        return open_address(what).map(|()| Some(what.to_string()));
    }
    let wanted = plain(what);
    if wanted.is_empty() {
        return Ok(None);
    }
    let programs = system::programs();
    let games = steam_games();
    let names = programs.iter().map(|(name, _)| name.as_str());
    let names: Vec<&str> = names.chain(games.iter().map(|g| g.0.as_str())).collect();
    let Some(i) = best(&names, &wanted) else {
        return Ok(None);
    };
    match programs.get(i) {
        Some((_, program)) => system::start(program)?,
        None => open_address(&format!(
            "steam://rungameid/{}",
            games[i - programs.len()].1
        ))?,
    }
    Ok(Some(names[i].to_string()))
}

/// The name that is `wanted`, else the shortest one that starts with it or has it as its start.
fn best(names: &[&str], wanted: &str) -> Option<usize> {
    let plain: Vec<String> = names.iter().map(|n| plain(n)).collect();
    plain.iter().position(|n| n == wanted).or_else(|| {
        let close = |n: &String| {
            wanted.len() >= 3 && n.len() >= 3 && (n.starts_with(wanted) || n.ends_with(wanted))
        };
        (0..plain.len())
            .filter(|i| close(&plain[*i]))
            .min_by_key(|i| plain[*i].len())
    })
}

/// Starts something that goes on by itself, also when this program ends.
fn detached(command: &mut Command) -> Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("it could not be opened: {e}"))?;
    std::thread::spawn(move || drop(child.wait()));
    Ok(())
}

fn open_address(address: &str) -> Result<()> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut c = Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", address]);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let mut command = {
        let mac = cfg!(target_os = "macos");
        let mut c = Command::new(if mac { "open" } else { "xdg-open" });
        c.arg(address);
        c
    };
    detached(&mut command)
}

/// The installed Steam games: name and number.
fn steam_games() -> Vec<(String, String)> {
    let home = std::env::home_dir().unwrap_or_default();
    let mut roots = vec![
        home.join(".local/share/Steam"),
        home.join(".steam/steam"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        home.join("Library/Application Support/Steam"),
        PathBuf::from("C:\\Program Files (x86)\\Steam"),
    ];
    let more: Vec<PathBuf> = roots
        .iter()
        .filter_map(|r| std::fs::read_to_string(r.join("steamapps/libraryfolders.vdf")).ok())
        .flat_map(|t| values(&t, "path"))
        .map(|p| PathBuf::from(p.replace("\\\\", "\\")))
        .collect();
    roots.extend(more);
    let mut games = Vec::new();
    for root in roots {
        for file in files(&root.join("steamapps"), "acf") {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            let one = |key: &str| values(&text, key).into_iter().next();
            if let (Some(name), Some(id)) = (one("name"), one("appid")) {
                let known = games.iter().any(|(_, known)| *known == id);
                if !known && id.chars().all(|c| c.is_ascii_digit()) {
                    games.push((name, id));
                }
            }
        }
    }
    games
}

/// The values of `key` in one of Steam's files: lines like `"name"  "Deadlock"`.
fn values(text: &str, key: &str) -> Vec<String> {
    let parts = text.lines().map(|l| l.split('"').collect::<Vec<_>>());
    parts
        .filter(|p| p.len() >= 5 && p[1] == key)
        .map(|p| p[3].to_string())
        .collect()
}

fn files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let read = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut files: Vec<_> = read
        .map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| e == extension))
        .collect();
    files.sort();
    files
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;

    /// Name and desktop entry of each program in the menu.
    pub fn programs() -> Vec<(String, PathBuf)> {
        let home = std::env::home_dir().unwrap_or_default();
        let own = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let shared = std::env::var_os("XDG_DATA_DIRS").filter(|d| !d.is_empty());
        let shared = shared.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let mut dirs = vec![own.unwrap_or_else(|| home.join(".local/share"))];
        dirs.extend(std::env::split_paths(&shared));
        dirs.push("/var/lib/flatpak/exports/share".into());
        dirs.push(home.join(".local/share/flatpak/exports/share"));
        let entries = dirs
            .iter()
            .flat_map(|d| files(&d.join("applications"), "desktop"));
        let mut programs = Vec::new();
        for entry in entries {
            let text = std::fs::read_to_string(&entry).unwrap_or_default();
            programs.extend(names(&text).into_iter().map(|n| (n, entry.clone())));
        }
        programs
    }

    /// What the menu calls it, in every language. None for hidden entries.
    pub fn names(entry: &str) -> Vec<String> {
        let own = entry
            .lines()
            .skip_while(|l| l.trim() != "[Desktop Entry]")
            .skip(1)
            .take_while(|l| !l.starts_with('['));
        let mut names = Vec::new();
        for line in own {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            if (key == "NoDisplay" || key == "Hidden") && value == "true" {
                return Vec::new();
            }
            if key == "Name" || key.starts_with("Name[") {
                names.push(value.to_string());
            }
        }
        names
    }

    pub fn start(entry: &Path) -> Result<()> {
        detached(Command::new("gio").arg("launch").arg(entry)).or_else(|_| {
            let id = entry.file_stem().unwrap_or_default();
            detached(Command::new("gtk-launch").arg(id))
        })
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::*;

    pub fn programs() -> Vec<(String, PathBuf)> {
        let home = std::env::home_dir().unwrap_or_default();
        let dirs = [
            "/Applications".into(),
            "/System/Applications".into(),
            "/System/Applications/Utilities".into(),
            home.join("Applications"),
        ];
        let apps = dirs.iter().flat_map(|d: &PathBuf| files(d, "app"));
        apps.map(|p| {
            let name = p.file_stem().unwrap_or_default();
            (name.to_string_lossy().into_owned(), p.clone())
        })
        .collect()
    }

    pub fn start(app: &Path) -> Result<()> {
        detached(Command::new("open").arg(app))
    }
}

#[cfg(target_os = "windows")]
mod system {
    use super::*;

    /// The shortcuts of the start menu.
    pub fn programs() -> Vec<(String, PathBuf)> {
        let menu = "Microsoft\\Windows\\Start Menu\\Programs";
        let mut dirs: Vec<PathBuf> = ["ProgramData", "APPDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .map(|d| PathBuf::from(d).join(menu))
            .collect();
        let mut programs = Vec::new();
        let mut looked = 0;
        while let Some(dir) = dirs.pop() {
            looked += 1;
            if looked > 500 {
                break;
            }
            let inside = std::fs::read_dir(&dir).into_iter().flatten().flatten();
            dirs.extend(inside.map(|f| f.path()).filter(|p| p.is_dir()));
            programs.extend(files(&dir, "lnk").into_iter().map(|p| {
                let name = p.file_stem().unwrap_or_default();
                (name.to_string_lossy().into_owned(), p.clone())
            }));
        }
        programs
    }

    pub fn start(shortcut: &Path) -> Result<()> {
        detached(Command::new("explorer").arg(shortcut))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_is_meant() {
        let names = ["Firefox", "Deadlock", "KDE System Settings", "Kate", "GIMP"];
        assert_eq!(best(&names, "deadlock"), Some(1));
        assert_eq!(best(&names, "systemsettings"), Some(2));
        assert_eq!(best(&names, "fire"), Some(0));
        assert_eq!(best(&names, "ka"), None);
        assert_eq!(best(&names, "photoshop"), None);
    }

    #[test]
    fn reads_steam_files() {
        let text = "\"AppState\"\n{\n\t\"appid\"\t\t\"1422450\"\n\t\"name\"\t\t\"Deadlock\"\n}";
        assert_eq!(values(text, "name"), ["Deadlock"]);
        assert_eq!(values(text, "appid"), ["1422450"]);
        assert!(values(text, "path").is_empty());
    }

    #[test]
    fn only_web_addresses_are_opened() {
        assert!(open("https://a b").is_err());
        assert_eq!(open("  "), Ok(None));
        assert_eq!(open("file:///etc/passwd-nothing-is-called-this"), Ok(None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_menu_entries() {
        let entry =
            "[Desktop Entry]\nName=Files\nName[nl]=Bestanden\nExec=x\n[Desktop Action a]\nName=New";
        assert_eq!(system::names(entry), ["Files", "Bestanden"]);
        assert!(system::names("[Desktop Entry]\nName=A\nNoDisplay=true").is_empty());
    }
}
