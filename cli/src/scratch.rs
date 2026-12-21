//! Private build directories, removed when the build ends: when it
//! returns, fails, or is interrupted by SIGINT, SIGTERM or SIGHUP.
//!
//! On one of those signals, a handler removes the files a build directory
//! can hold (they have fixed names, see `main.rs`'s `intermediate_name`)
//! and the directory, then restores the default action and raises the
//! signal again, so zoni still ends as the signal says. The handler only
//! calls `unlink`, `rmdir`, `signal` and `raise`, which are
//! async-signal-safe, and reads paths registered before the directory was
//! used. A signal that was ignored when zoni started stays ignored.

use std::os::raw::{c_char, c_int};
use std::path::PathBuf;
use std::sync::atomic::{AtomicPtr, Ordering};

unsafe extern "C" {
    fn signal(sig: c_int, handler: usize) -> usize;
    fn raise(sig: c_int) -> c_int;
    fn unlink(path: *const c_char) -> c_int;
    fn rmdir(path: *const c_char) -> c_int;
}

const SIG_DFL: usize = 0;
const SIG_IGN: usize = 1;
const SIGNALS: [c_int; 3] = [1, 2, 15]; // SIGHUP, SIGINT, SIGTERM

/// Every file a build directory may hold.
const NAMES: [&str; 6] = ["zoni_native.c", "zoni_native.rs", "zoni_native.rt", "zoni_native.bodies", "zoni_native.object", "zoni_native.link"];

const SLOTS: usize = 16;
/// Directories in use, as NUL-terminated paths. Registered paths are never
/// freed, so the handler cannot read freed memory.
static ACTIVE: [AtomicPtr<c_char>; SLOTS] = [const { AtomicPtr::new(std::ptr::null_mut()) }; SLOTS];

extern "C" fn on_signal(sig: c_int) {
    for slot in &ACTIVE {
        let dir = slot.load(Ordering::SeqCst);
        if dir.is_null() {
            continue;
        }
        let mut buf = [0u8; 4096];
        // SAFETY: `dir` is a leaked, NUL-terminated CString.
        let d = unsafe { std::ffi::CStr::from_ptr(dir) }.to_bytes();
        for name in NAMES {
            let n = name.as_bytes();
            if d.len() + 1 + n.len() + 1 > buf.len() {
                continue;
            }
            buf[..d.len()].copy_from_slice(d);
            buf[d.len()] = b'/';
            buf[d.len() + 1..d.len() + 1 + n.len()].copy_from_slice(n);
            buf[d.len() + 1 + n.len()] = 0;
            // SAFETY: `buf` holds a NUL-terminated path.
            unsafe { unlink(buf.as_ptr() as *const c_char) };
        }
        // SAFETY: as above.
        unsafe { rmdir(dir) };
    }
    // SAFETY: restoring the default action and re-raising is the usual way
    // to end with the signal's own status.
    unsafe {
        signal(sig, SIG_DFL);
        raise(sig);
    }
}

fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for s in SIGNALS {
            // SAFETY: installing a handler that is async-signal-safe.
            let old = unsafe { signal(s, on_signal as extern "C" fn(c_int) as usize) };
            if old == SIG_IGN {
                unsafe { signal(s, SIG_IGN) };
            }
        }
    });
}

/// A build directory; removed when dropped.
pub struct Scratch {
    pub path: PathBuf,
    slot: Option<usize>,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(i) = self.slot {
            ACTIVE[i].store(std::ptr::null_mut(), Ordering::SeqCst);
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A fresh private directory (mode 0700) under the system's temporary
/// directory for one build's intermediate files.
pub fn create() -> Result<Scratch, String> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::DirBuilderExt;
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    install();
    let base = std::env::temp_dir();
    let mut last = None;
    for _ in 0..64 {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let p = base.join(format!("zoni-build-{}-{n}-{nanos:x}", std::process::id()));
        // Registered before it exists, so a signal while it is created
        // still finds it.
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string())?.into_raw();
        let slot = (0..SLOTS).find(|&i| ACTIVE[i].compare_exchange(std::ptr::null_mut(), c, Ordering::SeqCst, Ordering::SeqCst).is_ok());
        match std::fs::DirBuilder::new().mode(0o700).create(&p) {
            Ok(()) => return Ok(Scratch { path: p, slot }),
            Err(e) => {
                if let Some(i) = slot {
                    ACTIVE[i].store(std::ptr::null_mut(), Ordering::SeqCst);
                }
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    last = Some(e);
                    continue;
                }
                return Err(format!("error: cannot create a build directory in {}: {e}", base.display()));
            }
        }
    }
    Err(format!("error: cannot create a build directory in {}: {}", base.display(), last.map_or_else(String::new, |e| e.to_string())))
}
