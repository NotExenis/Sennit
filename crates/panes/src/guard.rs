//! The process between the app and a pane program, which ends the program and everything it
//! started once the app is gone.
//!
//! What it may end is fixed by how it holds the program, never by looking processes up: on
//! Windows a job object that only the guard is put in, before it starts the program, so only
//! what comes from the guard can be in it; elsewhere the process group that the app made for the
//! guard. A program that leaves its group on purpose is not ended there.
use crate::lock::Lock;
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::{Command, ExitStatus};

/// The app started with this first argument is the guard.
pub const GUARD_ARG: &str = "--pane-guard";

/// Starts the line on stderr in which the guard says how the program ended.
pub(crate) const REPORT: &str = "[sennit-pane-guard] ";

/// Runs the guard until its program ends. `args` is what follows [`GUARD_ARG`]: the process id
/// of the app, how to lock the program in ([`Lock`] in JSON, or nothing), then the program and its
/// arguments. The caller has to exit right after.
pub fn run(mut args: impl Iterator<Item = OsString>) -> i32 {
    let app = args.next().and_then(|a| a.to_str()?.parse::<u32>().ok());
    let lock = args.next().and_then(|a| a.into_string().ok());
    // Never without the lock because it could not be read.
    let lock = match lock.as_deref() {
        Some("") => Some(None),
        Some(text) => serde_json::from_str::<Lock>(text).ok().map(Some),
        None => None,
    };
    let (Some(app), Some(lock), Some(program)) = (app, lock, args.next()) else {
        report("The guard was started without a program.");
        return 2;
    };
    let mut command = Command::new(&program);
    command.args(args);
    agents::quiet_std(&mut command);
    let hold = match system::Hold::new(app) {
        Ok(hold) => hold,
        Err(e) => {
            report(&format!("The program was not started: {e}."));
            return 2;
        }
    };
    let started = match &lock {
        Some(lock) => lock.spawn(&mut command, &|text| eprintln!("{text}")),
        None => command.spawn(),
    };
    let mut child = match started {
        Ok(child) => child,
        Err(e) => {
            report(&could_not_start(Path::new(&program), &e, lock.is_some()));
            return 2;
        }
    };
    // The app is gone: nobody reads a report.
    let Some(status) = hold.wait(&mut child) else {
        return 1;
    };
    report(&ended(status));
    hold.end();
    status.code().unwrap_or(1)
}

fn report(text: &str) {
    // In one piece and on a line of its own, whatever the program wrote last.
    let line = format!("\n{REPORT}{}\n", text.replace(['\n', '\r'], " "));
    let _ = std::io::stderr().write_all(line.as_bytes());
}

fn could_not_start(program: &Path, e: &std::io::Error, locked: bool) -> String {
    use std::io::ErrorKind;
    // Not the format of a program: ERROR_BAD_EXE_FORMAT and what 64-bit Windows says to a text
    // file, ENOEXEC.
    const NOT_A_PROGRAM: &[i32] = if cfg!(windows) { &[193, 216] } else { &[8] };
    const EPERM: i32 = 1;
    let name = program.display();
    match e.kind() {
        ErrorKind::NotFound if program.is_absolute() && program.exists() => {
            format!("{name} could not be started: something it needs to run was not found.")
        }
        ErrorKind::NotFound => format!("{name} was not found."),
        ErrorKind::PermissionDenied
            if cfg!(target_os = "macos") && e.raw_os_error() == Some(EPERM) =>
        {
            format!("macOS blocked {name}.")
        }
        // Many programs installed for all users open their folder to these, but not all.
        ErrorKind::PermissionDenied if locked && cfg!(windows) => {
            format!("Windows does not let {name} run without internet, as its folder is closed to such programs.")
        }
        ErrorKind::PermissionDenied => format!("{name} is not executable."),
        _ if e.raw_os_error().is_some_and(|e| NOT_A_PROGRAM.contains(&e)) => {
            format!("{name} is not executable.")
        }
        _ => format!("{name} could not be started: {e}."),
    }
}

fn ended(status: ExitStatus) -> String {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return format!("The program was ended by signal {signal}.");
    }
    match status.code().unwrap_or(1) {
        0 => "The program ended.".into(),
        // How Windows reports a crash.
        code if code < 0 => format!("The program crashed (0x{code:08X})."),
        code => format!("The program ended with code {code}."),
    }
}

/// Ends the process group that the guard with this process id leads. The caller has to be that
/// guard, or its parent that has not waited for it yet: then the number cannot belong to anything
/// else.
#[cfg(unix)]
pub(crate) fn end_group(guard: u32) {
    // 0 and 1 would mean something other than a group.
    if guard > 1 {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{guard}")])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

#[cfg(unix)]
mod system {
    use std::os::unix::process::parent_id;
    use std::process::{Child, ExitStatus};
    use std::time::Duration;

    pub struct Hold;

    impl Hold {
        pub fn new(app: u32) -> std::io::Result<Self> {
            if parent_id() != app {
                return Err(std::io::Error::other("the app is gone"));
            }
            std::thread::Builder::new().spawn(move || end_after(app))?;
            Ok(Self)
        }

        pub fn wait(&self, child: &mut Child) -> Option<ExitStatus> {
            child.wait().ok()
        }

        /// Ends what the program left behind, and the guard.
        pub fn end(&self) {
            super::end_group(std::process::id());
        }
    }

    /// Ends the group, and with it the guard, once the app is gone.
    fn end_after(app: u32) {
        while parent_id() == app {
            std::thread::sleep(Duration::from_millis(500));
        }
        super::end_group(std::process::id());
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod system {
    use std::io::{Error, Result};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::{Child, ExitStatus};
    use windows_sys::Win32::Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, OpenProcess, WaitForMultipleObjects, INFINITE,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    pub struct Hold {
        /// Only to wait for it.
        app: OwnedHandle,
        /// The only handle: when the guard ends, in whatever way, Windows closes it and ends
        /// what is in the job.
        _job: OwnedHandle,
    }

    impl Hold {
        pub fn new(app: u32) -> Result<Self> {
            let gone = || Error::other("the app is gone");
            // SAFETY: plain call; the result is checked before it is owned.
            let handle = unsafe {
                OpenProcess(
                    PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    app,
                )
            };
            if handle.is_null() {
                return Err(gone());
            }
            // SAFETY: a valid handle that nothing else owns.
            let app = unsafe { OwnedHandle::from_raw_handle(handle) };
            // SAFETY: always valid and never closed.
            let own = unsafe { GetCurrentProcess() };
            // Younger than the guard: another process that got the number of the app.
            if started(app.as_raw_handle())? > started(own)? {
                return Err(gone());
            }
            // SAFETY: no name and default security, so nothing else can open or inherit it.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(Error::last_os_error());
            }
            // SAFETY: a valid handle that nothing else owns.
            let job = unsafe { OwnedHandle::from_raw_handle(job) };
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the pointer and size are those of `limits`.
            let limited = unsafe {
                SetInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                )
            };
            // SAFETY: both handles are valid.
            if limited == 0 || unsafe { AssignProcessToJobObject(job.as_raw_handle(), own) } == 0 {
                return Err(Error::last_os_error());
            }
            Ok(Self { app, _job: job })
        }

        /// `None` when the app is gone.
        pub fn wait(&self, child: &mut Child) -> Option<ExitStatus> {
            let handles = [child.as_raw_handle(), self.app.as_raw_handle()];
            // SAFETY: two valid handles that stay open during the call.
            let first = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            (first == WAIT_OBJECT_0).then(|| child.wait().ok())?
        }

        /// Nothing to do: the job ends the rest as soon as the guard exits.
        pub fn end(&self) {}
    }

    /// When a process was started.
    fn started(process: HANDLE) -> Result<u64> {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: a valid handle and four places to write to.
        if unsafe { GetProcessTimes(process, created, exited, kernel, user) } == 0 {
            return Err(Error::last_os_error());
        }
        Ok(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
    }
}
