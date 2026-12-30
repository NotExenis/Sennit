//! Keeps a pane program, and everything it starts, off the internet and the local network.
//!
//! - **Windows:** it runs in an AppContainer without the right to use the network. Windows then
//!   also keeps it out of all files that were not opened to it, so [`Lock`] names folders. Each gets
//!   an entry in its access list for a capability that only stands for this folder. It stays there,
//!   and means nothing to other programs.
//! - **Linux:** a seccomp filter refuses sockets, and the ways around them: io_uring, and getting
//!   into another process. Files are not limited.
//! - **macOS:** `sandbox-exec` refuses the network. Files are not limited.
//!
//! If this does not work, the program is not started.
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

/// Whether a program can only use the folders it was given.
pub const LIMITS_FILES: bool = cfg!(windows);

/// Why programs cannot be kept off the internet here. None is started then.
pub fn problem() -> Option<&'static str> {
    let works = cfg!(windows)
        || cfg!(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))
        || (cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").exists());
    (!works)
        .then_some("Programs cannot be kept off the internet on this system, so none can start.")
}

/// The folders for a program. The guard gets it on its command line.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lock {
    pub read: Vec<PathBuf>,
    /// Also to change files.
    pub write: Vec<PathBuf>,
}

impl Lock {
    /// Opens the folders already, so that the guard has nothing left to do. Slow the first time: Windows
    /// changes every file in them. If it is interrupted, it begins again the next time.
    pub(crate) fn open(&self, program: &Path) {
        #[cfg(windows)]
        system::open_all(self, program, &|_| ());
        #[cfg(not(windows))]
        let _ = program;
    }

    /// Starts the program locked in. `tell` gets what the user should know.
    pub(crate) fn spawn(&self, command: &mut Command, tell: &dyn Fn(&str)) -> io::Result<Child> {
        system::spawn(self, command, tell)
    }
}

/// Whether a folder is narrow enough to be opened to a program: not a whole drive, and nothing
/// that the user's own folder is in.
pub fn can_open(folder: &Path) -> bool {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    is_narrow(folder, home.as_deref().map(Path::new))
}

fn is_narrow(folder: &Path, home: Option<&Path>) -> bool {
    let whole = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let folder = whole(folder);
    let keeps = [
        "AppData",
        "AppData/Local",
        "AppData/Roaming",
        "AppData/LocalLow",
    ];
    folder.parent().is_some()
        && home.is_none_or(|home| {
            let home = whole(home);
            !home.starts_with(&folder) && !keeps.iter().any(|k| home.join(k) == folder)
        })
}

/// Where the program itself is, and what it cannot run without.
#[cfg(any(windows, test))]
fn folders_of(program: &Path, appdata: Option<&Path>, local: Option<&Path>) -> Vec<PathBuf> {
    let Some(folder) = program.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Vec::new();
    };
    let mut all = vec![folder.to_path_buf()];
    let stem = program.file_stem().unwrap_or_default();
    let stem = stem.to_string_lossy().to_lowercase();
    // A virtual environment names the Python it was made with.
    for root in [Some(folder), folder.parent()].into_iter().flatten() {
        let Ok(config) = std::fs::read_to_string(root.join("pyvenv.cfg")) else {
            continue;
        };
        all.push(root.to_path_buf());
        let home = config.lines().find_map(|l| {
            let (key, value) = l.split_once('=')?;
            (key.trim() == "home").then(|| PathBuf::from(value.trim()))
        });
        all.extend(home);
    }
    if stem.starts_with("py") {
        // What `pip install --user` puts elsewhere, and where the launcher `py` finds Python.
        all.extend(appdata.map(|a| a.join("Python")));
        if stem == "py" {
            all.extend(local.map(|l| l.join("Programs").join("Python")));
        }
    }
    all.retain(|f| f.is_dir());
    all
}

#[cfg(windows)]
mod system {
    use super::{can_open, folders_of, Lock};
    use std::collections::hash_map::DefaultHasher;
    use std::ffi::{c_void, OsStr};
    use std::hash::{Hash, Hasher};
    use std::io::{Error, Result};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::{CommandExt, ProcThreadAttributeList};
    use std::path::Path;
    use std::process::{Child, Command};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
    use windows_sys::Win32::Security::Authorization::{
        GetExplicitEntriesFromAclW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW,
        EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN,
        TRUSTEE_W,
    };
    use windows_sys::Win32::Security::Isolation::{
        CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
    };
    use windows_sys::Win32::Security::{
        DeriveCapabilitySidsFromName, EqualSid, FreeSid, ACL, DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES,
        SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    };
    use windows_sys::Win32::System::Threading::PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES;

    /// All programs run in this one: what they may use is told apart by the capabilities.
    const CONTAINER: &str = "Sennit.Pane";
    const READ: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
    const WRITE: u32 = READ | FILE_GENERIC_WRITE | DELETE | FILE_DELETE_CHILD;
    const SE_GROUP_ENABLED: u32 = 4;

    /// Returns the capabilities for the folders that are open to the program now.
    pub fn open_all(lock: &Lock, program: &Path, tell: &dyn Fn(&str)) -> Vec<Capability> {
        let env = |name| std::env::var_os(name).map(std::path::PathBuf::from);
        let (appdata, local) = (env("APPDATA"), env("LOCALAPPDATA"));
        let own = folders_of(program, appdata.as_deref(), local.as_deref());
        let read = own.iter().chain(&lock.read).map(|f| (f, READ));
        let mut capabilities: Vec<Capability> = Vec::new();
        for (folder, access) in read.chain(lock.write.iter().map(|f| (f, WRITE))) {
            if !can_open(folder) {
                let name = folder.display();
                tell(&format!("{name} is too much to open to the program."));
                continue;
            }
            let closed = |e: Error| tell(&format!("{} stays closed: {e}", folder.display()));
            let capability = match Capability::new(folder, access) {
                Ok(capability) => capability,
                // Such as one on a drive that is not there now.
                Err(e) => {
                    closed(e);
                    continue;
                }
            };
            // Windows starts nothing with the same one twice.
            // SAFETY: both are valid SIDs.
            let same = |c: &Capability| unsafe { EqualSid(c.sid(), capability.sid()) } != 0;
            if capabilities.iter().any(same) {
                continue;
            }
            match open(folder, capability.sid(), access) {
                Ok(()) => capabilities.push(capability),
                // Those of Windows and of programs installed for all are open to every container.
                Err(_) if own.contains(folder) => {}
                Err(e) => closed(e),
            }
        }
        capabilities
    }

    pub fn spawn(lock: &Lock, command: &mut Command, tell: &dyn Fn(&str)) -> Result<Child> {
        let capabilities = open_all(lock, Path::new(command.get_program()), tell);
        let container = Container::new()?;
        let mut list: Vec<_> = capabilities
            .iter()
            .map(|c| SID_AND_ATTRIBUTES {
                Sid: c.sid(),
                Attributes: SE_GROUP_ENABLED,
            })
            .collect();
        let security = SECURITY_CAPABILITIES {
            AppContainerSid: container.0,
            Capabilities: list.as_mut_ptr(),
            CapabilityCount: list.len() as u32,
            Reserved: 0,
        };
        let attributes = ProcThreadAttributeList::build()
            .attribute(
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                &security,
            )
            .finish()?;
        command.spawn_with_attributes(&attributes)
    }

    fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
        text.as_ref().encode_wide().chain([0]).collect()
    }

    /// Frees what Windows returned.
    struct Local(*mut c_void);

    impl Drop for Local {
        fn drop(&mut self) {
            // SAFETY: from a function that asks for LocalFree, or null, which is ignored.
            unsafe { LocalFree(self.0) };
        }
    }

    struct Container(PSID);

    impl Container {
        fn new() -> Result<Self> {
            let (name, about) = (wide(CONTAINER), wide("Programs in the pane of Sennit"));
            let mut sid = null_mut();
            // SAFETY: texts that end with 0, no capabilities, and a place for the result.
            let made = unsafe {
                CreateAppContainerProfile(
                    name.as_ptr(),
                    name.as_ptr(),
                    about.as_ptr(),
                    null(),
                    0,
                    &mut sid,
                )
            };
            // It is there from the last time.
            if made < 0 {
                // SAFETY: as above.
                let found =
                    unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
                if found < 0 {
                    return Err(Error::from_raw_os_error(found));
                }
            }
            Ok(Self(sid))
        }
    }

    impl Drop for Container {
        fn drop(&mut self) {
            // SAFETY: both functions ask for FreeSid.
            unsafe { FreeSid(self.0) };
        }
    }

    /// Stands for the right to use one folder.
    pub struct Capability {
        sids: Vec<Local>,
        _lists: [Local; 2],
    }

    impl Capability {
        fn new(folder: &Path, access: u32) -> Result<Self> {
            let folder = folder.canonicalize()?;
            // The same on every start, as it is in the access list of the folder.
            let mut hash = DefaultHasher::new();
            folder.to_string_lossy().to_lowercase().hash(&mut hash);
            let kind = if access == WRITE { "write" } else { "read" };
            let name = wide(format!("sennitPane.{kind}.{:016x}", hash.finish()));
            let (mut groups, mut group_count) = (null_mut(), 0);
            let (mut sids, mut count) = (null_mut(), 0);
            // SAFETY: a text that ends with 0, and places for the results.
            let ok = unsafe {
                DeriveCapabilitySidsFromName(
                    name.as_ptr(),
                    &mut groups,
                    &mut group_count,
                    &mut sids,
                    &mut count,
                )
            };
            if ok == 0 {
                return Err(Error::last_os_error());
            }
            // SAFETY: Windows wrote this many pointers there.
            let of =
                |list: *mut PSID, n: u32| unsafe { std::slice::from_raw_parts(list, n as usize) };
            for sid in of(groups, group_count) {
                drop(Local(*sid));
            }
            let all = of(sids, count).iter().map(|sid| Local(*sid)).collect();
            let capability = Self {
                sids: all,
                _lists: [Local(groups.cast()), Local(sids.cast())],
            };
            if capability.sids.is_empty() {
                return Err(Error::other("Windows gave no capability"));
            }
            Ok(capability)
        }

        fn sid(&self) -> PSID {
            self.sids[0].0
        }
    }

    /// Adds the capability to the access list of a folder, for everything in it. Slow the first
    /// time if there are many files; after that it is there.
    fn open(folder: &Path, sid: PSID, access: u32) -> Result<()> {
        let ok = |code| match code {
            ERROR_SUCCESS => Ok(()),
            code => Err(Error::from_raw_os_error(code as i32)),
        };
        // Through links, to what is really used.
        let folder = folder.canonicalize()?;
        let name = wide(&folder);
        let (mut list, mut all): (*mut ACL, PSECURITY_DESCRIPTOR) = (null_mut(), null_mut());
        // SAFETY: a text that ends with 0, and places for the results.
        ok(unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut list,
                null_mut(),
                &mut all,
            )
        })?;
        let _all = Local(all);
        if list.is_null() {
            // Everybody may do everything, or a drive that has no access lists.
            return Err(Error::other("it has no access list"));
        }
        let (mut count, mut entries) = (0, null_mut());
        // SAFETY: `list` is valid as long as `_all`.
        ok(unsafe { GetExplicitEntriesFromAclW(list, &mut count, &mut entries) })?;
        let _entries = Local(entries.cast());
        if count > 0 {
            // SAFETY: Windows wrote this many entries there.
            let entries = unsafe { std::slice::from_raw_parts(entries, count as usize) };
            let there = entries.iter().any(|e| {
                e.Trustee.TrusteeForm == TRUSTEE_IS_SID
                    && e.grfAccessMode == GRANT_ACCESS
                    && e.grfAccessPermissions & access == access
                    // SAFETY: the form says that it is a SID.
                    && unsafe { EqualSid(e.Trustee.ptstrName.cast(), sid) } != 0
            });
            if there {
                return Ok(());
            }
        }
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: sid.cast(),
            },
        };
        let mut new = null_mut();
        // SAFETY: one entry with a valid SID, and a valid list.
        ok(unsafe { SetEntriesInAclW(1, &entry, list, &mut new) })?;
        let _new = Local(new.cast());
        // SAFETY: a text that ends with 0, and the list from above.
        ok(unsafe {
            SetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                new,
                null(),
            )
        })
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod system {
    use super::Lock;
    use std::io::{Error, Result};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    const EQUAL: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    const RETURN: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xC000_00B7;
    /// Set in the numbers of the x32 calls, which are the same calls once more.
    const X32: u32 = 0x4000_0000;

    /// No sockets of any kind: those of the desktop would start programs outside. Pairs of
    /// connected ones, which many programs use inside, are another call.
    const REFUSED: [i64; 5] = [
        libc::SYS_socket,
        libc::SYS_io_uring_setup,
        libc::SYS_ptrace,
        libc::SYS_process_vm_writev,
        libc::SYS_pidfd_getfd,
    ];

    fn filter() -> Vec<libc::sock_filter> {
        let step = |code, k, jt, jf| libc::sock_filter { code, jt, jf, k };
        let refuse = step(RETURN, libc::SECCOMP_RET_ERRNO | libc::EACCES as u32, 0, 0);
        // The fields of `seccomp_data`: the number at 0, the architecture at 4.
        let mut all = vec![
            step(LOAD, 4, 0, 0),
            step(EQUAL, ARCH, 1, 0),
            refuse,
            step(LOAD, 0, 0, 0),
        ];
        let at_least = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
        all.extend([step(at_least, X32, 0, 1), refuse]);
        for call in REFUSED {
            all.extend([step(EQUAL, call as u32, 0, 1), refuse]);
        }
        all.push(step(RETURN, libc::SECCOMP_RET_ALLOW, 0, 0));
        all
    }

    pub fn spawn(_: &Lock, command: &mut Command, _: &dyn Fn(&str)) -> Result<Child> {
        let mut filter = filter();
        let lock = move || {
            let program = libc::sock_fprog {
                len: filter.len() as u16,
                filter: filter.as_mut_ptr(),
            };
            let (one, none): (libc::c_ulong, libc::c_ulong) = (1, 0);
            // SAFETY: plain calls with numbers, and a filter that stays valid during the call.
            // Neither allocates, which must not happen between fork and exec.
            let done = unsafe {
                libc::prctl(libc::PR_SET_NO_NEW_PRIVS, one, none, none, none) == 0
                    && libc::prctl(
                        libc::PR_SET_SECCOMP,
                        libc::c_ulong::from(libc::SECCOMP_MODE_FILTER),
                        &raw const program,
                    ) == 0
            };
            if done {
                Ok(())
            } else {
                Err(Error::last_os_error())
            }
        };
        // SAFETY: `lock` only makes the two calls above.
        unsafe { command.pre_exec(lock) }.spawn()
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::Lock;
    use std::io::{Error, ErrorKind, Result};
    use std::path::Path;
    use std::process::{Child, Command};

    const RULES: &str = "(version 1)(allow default)(deny network*)";

    pub fn spawn(_: &Lock, command: &mut Command, _: &dyn Fn(&str)) -> Result<Child> {
        let program = command.get_program().to_os_string();
        // Otherwise `sandbox-exec` would be what ends with an error.
        if !Path::new(&program).exists() {
            return Err(ErrorKind::NotFound.into());
        }
        let mut locked = Command::new("/usr/bin/sandbox-exec");
        locked
            .args(["-p", RULES])
            .arg(&program)
            .args(command.get_args());
        locked
            .spawn()
            .map_err(|e| Error::other(format!("sandbox-exec: {e}")))
    }
}

#[cfg(not(any(
    windows,
    target_os = "macos",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
mod system {
    use super::Lock;
    use std::io::{Error, Result};
    use std::process::{Child, Command};

    pub fn spawn(_: &Lock, _: &mut Command, _: &dyn Fn(&str)) -> Result<Child> {
        Err(Error::other(
            "programs cannot be kept off the internet here",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pane-lock-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_whole_drive_or_the_user_folder_stays_closed() {
        let root = scratch("narrow");
        let home = root.join("home");
        for folder in ["home/AppData/Local/Python", "home/project", "other"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let narrow = |folder: &Path| is_narrow(folder, Some(&home));
        for open in ["home/project", "home/AppData/Local/Python", "other"] {
            assert!(narrow(&root.join(open)), "{open}");
        }
        for closed in [
            "",
            "home",
            "home/AppData",
            "home/AppData/Local",
            "home/project/..",
        ] {
            assert!(!narrow(&root.join(closed)), "{closed}");
        }
        assert!(!is_narrow(root.ancestors().last().unwrap(), None));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_virtual_environment_brings_the_python_it_was_made_with() {
        let root = scratch("venv");
        let (base, venv) = (root.join("Python312"), root.join("venv"));
        for folder in [&base, &venv.join("Scripts")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let config = format!("home = {}\nversion = 3.12\n", base.display());
        std::fs::write(venv.join("pyvenv.cfg"), config).unwrap();
        let of = |p: PathBuf| folders_of(&p, None, None);
        let found = of(venv.join("Scripts/python.exe"));
        assert_eq!(found, [venv.join("Scripts"), venv.clone(), base.clone()]);
        assert_eq!(of(base.join("python.exe")), [base]);
        assert!(of("python".into()).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
