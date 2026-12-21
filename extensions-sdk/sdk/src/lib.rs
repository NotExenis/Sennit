//! SDK for Sennit extensions.
//!
//! An extension's code is a WebAssembly module. The app calls it for completions and
//! commands, and it can call back into the app through the small set of functions below,
//! each of which needs a permission listed in your `extension.toml`:
//!
//! | function                     | permission        |
//! |------------------------------|-------------------|
//! | [`log`]                      | none              |
//! | [`notify`]                   | `ui.notify`       |
//! | [`doc_text`], [`doc_path`]   | `editor.read`     |
//! | [`insert_text`]              | `editor.edit`     |
//! | [`read_file`]                | `workspace.read`  |
//! | [`write_file`]               | `workspace.write` |
//!
//! There is no network, no process spawning and no other file access: the sandbox simply
//! does not offer them. Use [`export_extension!`] to wire up your handlers.
use serde::{Deserialize, Serialize};

#[cfg(target_arch = "wasm32")]
mod ffi {
    #[link(wasm_import_module = "ide")]
    extern "C" {
        #[link_name = "log"]
        pub fn log(ptr: *const u8, len: i32);
        #[link_name = "notify"]
        pub fn notify(ptr: *const u8, len: i32);
        #[link_name = "doc_text"]
        pub fn doc_text(dst: *mut u8, cap: i32) -> i32;
        #[link_name = "doc_path"]
        pub fn doc_path(dst: *mut u8, cap: i32) -> i32;
        #[link_name = "insert_text"]
        pub fn insert_text(ptr: *const u8, len: i32) -> i32;
        #[link_name = "read_file"]
        pub fn read_file(path: *const u8, path_len: i32, dst: *mut u8, cap: i32) -> i32;
        #[link_name = "write_file"]
        pub fn write_file(path: *const u8, path_len: i32, data: *const u8, data_len: i32) -> i32;
    }
}

/// On a normal (non-WASM) build the host functions do nothing, so the crate still compiles
/// and your own logic can be unit-tested natively.
#[cfg(not(target_arch = "wasm32"))]
mod ffi {
    pub unsafe fn log(_: *const u8, _: i32) {}
    pub unsafe fn notify(_: *const u8, _: i32) {}
    pub unsafe fn doc_text(_: *mut u8, _: i32) -> i32 {
        -1
    }
    pub unsafe fn doc_path(_: *mut u8, _: i32) -> i32 {
        -1
    }
    pub unsafe fn insert_text(_: *const u8, _: i32) -> i32 {
        -1
    }
    pub unsafe fn read_file(_: *const u8, _: i32, _: *mut u8, _: i32) -> i32 {
        -1
    }
    pub unsafe fn write_file(_: *const u8, _: i32, _: *const u8, _: i32) -> i32 {
        -1
    }
}

/// What the editor sends when the user types and completions are wanted.
#[derive(Debug, Clone, Deserialize)]
pub struct CompletionRequest {
    /// The language of the open file (`rust`, `python`, ...).
    pub language: String,
    /// The word being typed.
    pub prefix: String,
    /// The text of the current line.
    pub line_text: String,
    pub line: u32,
    pub column: u32,
    pub path: Option<String>,
}

/// One suggestion in the completion list.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CompletionItem {
    pub label: String,
    /// What to insert (defaults to the label).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub insert_text: Option<String>,
    /// Short text shown next to the label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `function`, `variable`, `keyword`, `snippet`, `class`, `module`, `constant`, `property`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

impl CompletionItem {
    pub fn new(label: impl Into<String>) -> Self {
        Self { label: label.into(), ..Self::default() }
    }
    pub fn insert(mut self, text: impl Into<String>) -> Self {
        self.insert_text = Some(text.into());
        self
    }
    pub fn detail(mut self, text: impl Into<String>) -> Self {
        self.detail = Some(text.into());
        self
    }
    pub fn kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }
}

/// Writes a line to the extension's log (shown on its card in the Extensions page).
pub fn log(msg: &str) {
    unsafe { ffi::log(msg.as_ptr(), msg.len() as i32) }
}

/// Shows a short message. Needs `ui.notify`.
pub fn notify(msg: &str) {
    unsafe { ffi::notify(msg.as_ptr(), msg.len() as i32) }
}

fn read_string(f: impl Fn(*mut u8, i32) -> i32) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let n = f(buf.as_mut_ptr(), buf.len() as i32);
    if n < 0 {
        return None;
    }
    if n as usize > buf.len() {
        buf = vec![0u8; n as usize];
        if f(buf.as_mut_ptr(), buf.len() as i32) < 0 {
            return None;
        }
    }
    buf.truncate(n as usize);
    String::from_utf8(buf).ok()
}

/// The text of the file being edited. Needs `editor.read`.
pub fn doc_text() -> Option<String> {
    read_string(|p, c| unsafe { ffi::doc_text(p, c) })
}

/// The path of the file being edited. Needs `editor.read`.
pub fn doc_path() -> Option<String> {
    read_string(|p, c| unsafe { ffi::doc_path(p, c) })
}

/// Inserts text at the cursor once your handler returns. Needs `editor.edit`.
pub fn insert_text(text: &str) -> Result<(), i32> {
    match unsafe { ffi::insert_text(text.as_ptr(), text.len() as i32) } {
        0 => Ok(()),
        e => Err(e),
    }
}

/// Reads a file inside the open folder (a path relative to it). Needs `workspace.read`.
/// Errors: -1 not allowed, -2 not found, -3 too big.
pub fn read_file(path: &str) -> Result<Vec<u8>, i32> {
    let mut buf = vec![0u8; 16 * 1024];
    let n = unsafe { ffi::read_file(path.as_ptr(), path.len() as i32, buf.as_mut_ptr(), buf.len() as i32) };
    if n < 0 {
        return Err(n);
    }
    if n as usize > buf.len() {
        buf = vec![0u8; n as usize];
        let m = unsafe { ffi::read_file(path.as_ptr(), path.len() as i32, buf.as_mut_ptr(), buf.len() as i32) };
        if m < 0 {
            return Err(m);
        }
    }
    buf.truncate(n as usize);
    Ok(buf)
}

/// Asks the app to write a file inside the open folder (a path relative to it) once your
/// handler returns. Needs `workspace.write`.
pub fn write_file(path: &str, data: &[u8]) -> Result<(), i32> {
    match unsafe { ffi::write_file(path.as_ptr(), path.len() as i32, data.as_ptr(), data.len() as i32) } {
        0 => Ok(()),
        e => Err(e),
    }
}

#[doc(hidden)]
pub mod rt {
    use super::*;

    /// Hands the host a block of memory to put input in (each call gets a fresh instance,
    /// so nothing needs to be freed).
    pub fn alloc(size: i32) -> i32 {
        let mut v: Vec<u8> = Vec::with_capacity(size.max(1) as usize);
        let p = v.as_mut_ptr();
        std::mem::forget(v);
        p as usize as i32
    }

    pub unsafe fn input<'a>(ptr: i32, len: i32) -> &'a [u8] {
        std::slice::from_raw_parts(ptr as usize as *const u8, len.max(0) as usize)
    }

    pub fn complete(
        ptr: i32,
        len: i32,
        handler: fn(&CompletionRequest) -> Vec<CompletionItem>,
    ) -> i64 {
        let Ok(req) = serde_json::from_slice::<CompletionRequest>(unsafe { input(ptr, len) }) else {
            return 0;
        };
        let items = handler(&req);
        if items.is_empty() {
            return 0;
        }
        let Ok(mut json) = serde_json::to_vec(&items) else {
            return 0;
        };
        json.shrink_to_fit();
        let (p, n) = (json.as_ptr() as usize as i64, json.len() as i64);
        std::mem::forget(json);
        (p << 32) | n
    }

    pub fn command(
        id: (i32, i32),
        arg: (i32, i32),
        handler: fn(&str, &str) -> Result<(), String>,
    ) -> i32 {
        let (id, arg) = unsafe { (input(id.0, id.1), input(arg.0, arg.1)) };
        let (Ok(id), Ok(arg)) = (std::str::from_utf8(id), std::str::from_utf8(arg)) else {
            return 2;
        };
        match handler(id, arg) {
            Ok(()) => 0,
            Err(e) => {
                log(&e);
                1
            }
        }
    }
}

/// Exports your handlers to the app. Give either or both:
///
/// ```ignore
/// sennit_ext_sdk::export_extension!(completions = complete, command = run);
///
/// fn complete(req: &CompletionRequest) -> Vec<CompletionItem> { vec![] }
/// fn run(command_id: &str, arg: &str) -> Result<(), String> { Ok(()) }
/// ```
///
/// `arg` is, for the explorer menu, the clicked entry's path relative to the open folder
/// (empty for the folder itself).
#[macro_export]
macro_rules! export_extension {
    (completions = $c:path $(, command = $cmd:path)? $(,)?) => {
        $crate::__export_base!();
        $crate::__export_completions!($c);
        $( $crate::__export_command!($cmd); )?
    };
    (command = $cmd:path $(, completions = $c:path)? $(,)?) => {
        $crate::__export_base!();
        $crate::__export_command!($cmd);
        $( $crate::__export_completions!($c); )?
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __export_base {
    () => {
        #[no_mangle]
        pub extern "C" fn ide_alloc(size: i32) -> i32 {
            $crate::rt::alloc(size)
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __export_completions {
    ($c:path) => {
        #[no_mangle]
        pub extern "C" fn ide_completions(ptr: i32, len: i32) -> i64 {
            $crate::rt::complete(ptr, len, $c)
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __export_command {
    ($cmd:path) => {
        #[no_mangle]
        pub extern "C" fn ide_command(id: i32, id_len: i32, arg: i32, arg_len: i32) -> i32 {
            $crate::rt::command((id, id_len), (arg, arg_len), $cmd)
        }
    };
}
