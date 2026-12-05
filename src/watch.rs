//! Keeps a finished scan up to date: watches the scanned folder for
//! changes and reports each changed item, already read from disk, so the
//! tree can be updated without a rescan.

use crate::scan::{self, Raw, ScanCtx};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// One changed item. `entry` is `None` when it no longer exists.
pub struct Change {
    pub path: PathBuf,
    pub entry: Option<Raw>,
}

pub enum WatchMsg {
    Changes(Vec<Change>),
    /// More changes happened at once than Windows could report.
    Overflow,
    /// Watching stopped (the folder or drive went away).
    Stopped(String),
}

/// Is `path` (under `root`) inside a skipped folder?
fn excluded(ctx: &ScanCtx, root: &Path, path: &Path) -> bool {
    if ctx.excludes.is_empty() {
        return false;
    }
    let mut p = path;
    while p != root {
        let Some(name) = p.file_name() else { break };
        if ctx.excluded(p, &name.to_string_lossy()) {
            return true;
        }
        match p.parent() {
            Some(pp) => p = pp,
            None => break,
        }
    }
    false
}

/// Read the current state of each changed path.
fn read_changes(paths: Vec<(PathBuf, u32)>, ctx: &ScanCtx, root: &Path) -> Vec<Change> {
    const MODIFIED: u32 = 3;
    let mut out = Vec::with_capacity(paths.len());
    for (path, action) in paths {
        if excluded(ctx, root, &path) {
            continue;
        }
        if action == MODIFIED && path.is_dir() {
            // A folder's own "modified" just means its contents changed,
            // and those changes are reported one by one.
            continue;
        }
        let entry = scan::read_entry(&path, ctx);
        out.push(Change { path, entry });
    }
    out
}

pub use imp::{start, Watcher};

#[cfg(windows)]
mod imp {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::time::{Duration, Instant};

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn ReadDirectoryChangesW(
            dir: *mut c_void,
            buf: *mut c_void,
            len: u32,
            subtree: i32,
            filter: u32,
            returned: *mut u32,
            ov: *mut Overlapped,
            routine: *const c_void,
        ) -> i32;
        fn CreateEventW(security: *const c_void, manual: i32, initial: i32, name: *const u16) -> *mut c_void;
        fn SetEvent(h: *mut c_void) -> i32;
        fn ResetEvent(h: *mut c_void) -> i32;
        fn WaitForMultipleObjects(count: u32, handles: *const *mut c_void, all: i32, ms: u32) -> u32;
        fn GetOverlappedResult(h: *mut c_void, ov: *mut Overlapped, n: *mut u32, wait: i32) -> i32;
        fn CancelIo(h: *mut c_void) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }

    /// Stops watching when dropped.
    pub struct Watcher {
        stop: usize,
    }

    impl Drop for Watcher {
        fn drop(&mut self) {
            unsafe {
                SetEvent(self.stop as *mut c_void);
            }
            // The handle is closed by the last thread to finish; leaking one
            // event handle per scan is harmless.
        }
    }

    pub fn start<F>(roots: Vec<PathBuf>, ctx: Arc<ScanCtx>, send: F) -> Option<Watcher>
    where
        F: Fn(WatchMsg) + Send + Clone + 'static,
    {
        let stop = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if stop.is_null() {
            return None;
        }
        let stop = stop as usize;
        let mut any = false;
        for root in roots {
            let ctx = ctx.clone();
            let send = send.clone();
            let ok = std::thread::Builder::new()
                .name("watch".into())
                .stack_size(16 << 20)
                .spawn(move || watch_one(root, ctx, stop, send))
                .is_ok();
            any |= ok;
        }
        any.then_some(Watcher { stop })
    }

    fn watch_one<F: Fn(WatchMsg)>(root: PathBuf, ctx: Arc<ScanCtx>, stop: usize, send: F) {
        const FILE_LIST_DIRECTORY: u32 = 1;
        const OPEN_EXISTING: u32 = 3;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const OVERLAPPED_IO: u32 = 0x4000_0000;
        const FILTER: u32 = 0x1 | 0x2 | 0x8 | 0x10 | 0x40; // names, size, write, creation
        const WAIT_TIMEOUT: u32 = 0x102;
        const INFINITE: u32 = 0xFFFF_FFFF;

        let w: Vec<u16> = root.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                FILE_LIST_DIRECTORY,
                7,
                std::ptr::null(),
                OPEN_EXISTING,
                BACKUP_SEMANTICS | OVERLAPPED_IO,
                std::ptr::null_mut(),
            )
        };
        if h.is_null() || h as isize == -1 {
            send(WatchMsg::Stopped(format!("Can't watch {} for changes", root.display())));
            return;
        }
        let ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if ev.is_null() {
            unsafe { CloseHandle(h) };
            return;
        }
        let stop = stop as *mut c_void;
        let handles = [ev, stop];
        let mut buf = vec![0u32; 16 * 1024]; // 64 KB, the most a network share allows
        let mut pending: HashMap<PathBuf, u32> = HashMap::new();
        let mut first_pending: Option<Instant> = None;
        let debounce = Duration::from_millis(700);

        let flush = |pending: &mut HashMap<PathBuf, u32>, first: &mut Option<Instant>| {
            if pending.is_empty() {
                return;
            }
            let list: Vec<(PathBuf, u32)> = pending.drain().collect();
            *first = None;
            let changes = read_changes(list, &ctx, &root);
            if !changes.is_empty() {
                send(WatchMsg::Changes(changes));
            }
        };

        'outer: loop {
            let mut ov = Overlapped {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                event: ev,
            };
            unsafe { ResetEvent(ev) };
            let ok = unsafe {
                ReadDirectoryChangesW(
                    h,
                    buf.as_mut_ptr() as *mut c_void,
                    (buf.len() * 4) as u32,
                    1,
                    FILTER,
                    std::ptr::null_mut(),
                    &mut ov,
                    std::ptr::null(),
                )
            };
            if ok == 0 {
                flush(&mut pending, &mut first_pending);
                send(WatchMsg::Stopped(format!("Stopped watching {} for changes", root.display())));
                break;
            }
            loop {
                let timeout = if pending.is_empty() { INFINITE } else { 250 };
                let r = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout) };
                if r == 0 {
                    let mut n = 0u32;
                    let got = unsafe { GetOverlappedResult(h, &mut ov, &mut n, 0) } != 0;
                    if !got {
                        flush(&mut pending, &mut first_pending);
                        send(WatchMsg::Stopped(format!("Stopped watching {} for changes", root.display())));
                        break 'outer;
                    }
                    if n == 0 {
                        send(WatchMsg::Overflow);
                    } else {
                        let bytes: &[u8] = unsafe {
                            std::slice::from_raw_parts(buf.as_ptr() as *const u8, (n as usize).min(buf.len() * 4))
                        };
                        parse(bytes, &root, &mut pending);
                        if first_pending.is_none() && !pending.is_empty() {
                            first_pending = Some(Instant::now());
                        }
                    }
                    if first_pending.map(|t| t.elapsed() >= debounce).unwrap_or(false) {
                        flush(&mut pending, &mut first_pending);
                    }
                    continue 'outer;
                } else if r == 1 {
                    unsafe {
                        CancelIo(h);
                        let mut n = 0u32;
                        GetOverlappedResult(h, &mut ov, &mut n, 1);
                    }
                    break 'outer;
                } else if r == WAIT_TIMEOUT {
                    if first_pending.map(|t| t.elapsed() >= debounce).unwrap_or(false) {
                        flush(&mut pending, &mut first_pending);
                    }
                } else {
                    break 'outer;
                }
            }
        }
        unsafe {
            CloseHandle(ev);
            CloseHandle(h);
        }
    }

    /// Read FILE_NOTIFY_INFORMATION records.
    fn parse(b: &[u8], root: &Path, pending: &mut HashMap<PathBuf, u32>) {
        let u32_at = |o: usize| -> Option<u32> {
            b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        };
        let mut off = 0usize;
        loop {
            let (Some(next), Some(action), Some(len)) = (u32_at(off), u32_at(off + 4), u32_at(off + 8)) else {
                break;
            };
            let start = off + 12;
            let end = start + len as usize;
            if end > b.len() {
                break;
            }
            let units: Vec<u16> = b[start..end]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let rel = String::from_utf16_lossy(&units);
            pending.insert(root.join(rel), action);
            if next == 0 {
                break;
            }
            off += next as usize;
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub struct Watcher;

    pub fn start<F>(_roots: Vec<PathBuf>, _ctx: Arc<ScanCtx>, _send: F) -> Option<Watcher>
    where
        F: Fn(WatchMsg) + Send + Clone + 'static,
    {
        None
    }
}
