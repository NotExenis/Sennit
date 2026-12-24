//! NVIDIA's Parakeet, run by whisper.cpp (`parakeet/README.md`).
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr::NonNull;

#[repr(C)]
struct Context {
    _private: [u8; 0],
}

type Take = unsafe extern "C" fn(*const c_char, *mut c_void);

extern "C" {
    fn sennit_parakeet_load(path: *const c_char) -> *mut Context;
    fn sennit_parakeet_run(
        context: *mut Context,
        samples: *const f32,
        count: c_int,
        threads: c_int,
        take: Take,
        to: *mut c_void,
    ) -> c_int;
    fn sennit_parakeet_free(context: *mut Context);
}

/// A loaded model.
pub struct Parakeet(NonNull<Context>);

// SAFETY: the context is plain memory that is not tied to the thread that made it. Two threads
// may not use it at once, which `&mut self` in `run` rules out.
unsafe impl Send for Parakeet {}

impl Parakeet {
    pub fn load(model: &Path) -> Result<Self, String> {
        let path = model.to_str().and_then(|p| CString::new(p).ok());
        let path = path.ok_or("the folder of the speech model has an unusual name")?;
        // SAFETY: `path` ends with a zero and lives through the call.
        let context = unsafe { sennit_parakeet_load(path.as_ptr()) };
        let context = NonNull::new(context).ok_or("the speech model could not be loaded")?;
        Ok(Self(context))
    }

    pub fn run(&mut self, samples: &[f32], threads: i32) -> Result<String, String> {
        unsafe extern "C" fn take(text: *const c_char, to: *mut c_void) {
            // SAFETY: `to` is the `heard` below, and `text` ends with a zero.
            let (heard, text) = unsafe { (&mut *to.cast::<Vec<u8>>(), CStr::from_ptr(text)) };
            heard.extend_from_slice(text.to_bytes());
        }
        let count = c_int::try_from(samples.len()).map_err(|_| "that was too long")?;
        let mut heard: Vec<u8> = Vec::new();
        // SAFETY: the context is loaded and only used here; `samples` has `count` values, and
        // `heard` outlives the call.
        let result = unsafe {
            sennit_parakeet_run(
                self.0.as_ptr(),
                samples.as_ptr(),
                count,
                threads,
                take,
                (&raw mut heard).cast(),
            )
        };
        if result != 0 {
            return Err(format!("speech recognition failed ({result})"));
        }
        Ok(String::from_utf8_lossy(&heard).into_owned())
    }
}

impl Drop for Parakeet {
    fn drop(&mut self) {
        // SAFETY: it was loaded, and is not used after this.
        unsafe { sennit_parakeet_free(self.0.as_ptr()) }
    }
}
