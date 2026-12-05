//! Unlock and force delete.
//!
//! - Finds which apps have a file open (Windows Restart Manager).
//! - Closes those apps politely, or ends them.
//! - Takes ownership and clears read-only on "Access denied" items.
//! - Deletes items, or schedules them for deletion at the next restart.
//! - Advanced: closes the app's handle to the file without closing the app.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Locker {
    pub pid: u32,
    pub app: String,
    pub exe: String,
    pub is_service: bool,
}

#[derive(Clone, Debug)]
pub enum Status {
    /// Nothing stops it being changed.
    Free,
    /// Open in other programs (the list may be empty if Windows can't say which).
    InUse(Vec<Locker>),
    /// Permission problem.
    Denied {
        owner: Option<String>,
        readonly: bool,
    },
    Missing,
    Other(String),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub status: Status,
}

/// Quick recursive size (stops counting after `limit` entries).
pub fn quick_size(p: &Path, limit: &mut usize, files: &mut Vec<PathBuf>) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else { return 0 };
    let mut total = 0;
    for e in rd.flatten() {
        if *limit == 0 {
            break;
        }
        *limit -= 1;
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            total += quick_size(&e.path(), limit, files);
        } else {
            total += e.metadata().map(|m| m.len()).unwrap_or(0);
            if files.len() < 3000 {
                files.push(e.path());
            }
        }
    }
    total
}

fn clear_readonly(p: &Path) {
    if let Ok(md) = std::fs::metadata(p) {
        let mut perm = md.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(p, perm);
        }
    }
}

/// Delete an item, to the Recycle Bin or permanently.
pub fn delete(path: &Path, is_dir: bool, permanent: bool) -> Result<(), String> {
    if !permanent {
        return trash::delete(path).map_err(|e| e.to_string());
    }
    clear_readonly(path);
    let r = if is_dir {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    r.map_err(|e| e.to_string())
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::platform::{run_hidden, wide};
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RmUniqueProcess {
        pid: u32,
        start_low: u32,
        start_high: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RmProcessInfo {
        process: RmUniqueProcess,
        app_name: [u16; 256],
        service_name: [u16; 64],
        app_type: u32,
        app_status: u32,
        ts_session: u32,
        restartable: i32,
    }

    #[link(name = "rstrtmgr")]
    extern "system" {
        fn RmStartSession(session: *mut u32, flags: u32, key: *mut u16) -> u32;
        fn RmRegisterResources(
            session: u32,
            n_files: u32,
            files: *const *const u16,
            n_apps: u32,
            apps: *const c_void,
            n_services: u32,
            services: *const *const u16,
        ) -> u32;
        fn RmGetList(
            session: u32,
            needed: *mut u32,
            count: *mut u32,
            info: *mut RmProcessInfo,
            reasons: *mut u32,
        ) -> u32;
        fn RmEndSession(session: u32) -> u32;
    }

    type EnumProc = unsafe extern "system" fn(hwnd: Handle, lparam: isize) -> i32;

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: EnumProc, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: Handle, pid: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: Handle) -> i32;
        fn PostMessageW(hwnd: Handle, msg: u32, wparam: usize, lparam: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn TerminateProcess(h: Handle, code: u32) -> i32;
        fn CloseHandle(h: Handle) -> i32;
        fn QueryFullProcessImageNameW(h: Handle, flags: u32, buf: *mut u16, len: *mut u32) -> i32;
        fn GetCurrentProcess() -> Handle;
        fn DuplicateHandle(
            src_proc: Handle,
            src: Handle,
            dst_proc: Handle,
            dst: *mut Handle,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
        fn GetFileType(h: Handle) -> u32;
        fn GetFinalPathNameByHandleW(h: Handle, buf: *mut u16, len: u32, flags: u32) -> u32;
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
        fn LocalFree(h: Handle) -> Handle;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn GetNamedSecurityInfoW(
            name: *const u16,
            obj_type: u32,
            info: u32,
            owner: *mut Handle,
            group: *mut Handle,
            dacl: *mut Handle,
            sacl: *mut Handle,
            sd: *mut Handle,
        ) -> u32;
        fn LookupAccountSidW(
            system: *const u16,
            sid: Handle,
            name: *mut u16,
            name_len: *mut u32,
            domain: *mut u16,
            domain_len: *mut u32,
            sid_use: *mut i32,
        ) -> i32;
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtQuerySystemInformation(class: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
    }

    fn from_wide(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn exe_of(pid: u32) -> String {
        unsafe {
            let h = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
            if h.is_null() {
                return String::new();
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok != 0 {
                String::from_utf16_lossy(&buf[..len as usize])
            } else {
                String::new()
            }
        }
    }

    /// Programs that have any of `files` open.
    pub fn lockers(files: &[PathBuf]) -> Vec<Locker> {
        if files.is_empty() {
            return Vec::new();
        }
        unsafe {
            let mut session = 0u32;
            let mut key = [0u16; 64];
            if RmStartSession(&mut session, 0, key.as_mut_ptr()) != 0 {
                return Vec::new();
            }
            let sh = session;
            let wides: Vec<Vec<u16>> = files.iter().map(|f| wide(f)).collect();
            let ptrs: Vec<*const u16> = wides.iter().map(|w| w.as_ptr()).collect();
            let mut out = Vec::new();
            if RmRegisterResources(
                sh,
                ptrs.len() as u32,
                ptrs.as_ptr(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
            ) == 0
            {
                let mut needed = 0u32;
                let mut count = 0u32;
                let mut reasons = 0u32;
                let mut infos: Vec<RmProcessInfo> = Vec::new();
                for _ in 0..4 {
                    infos.resize(needed.max(8) as usize, std::mem::zeroed());
                    count = infos.len() as u32;
                    let r = RmGetList(sh, &mut needed, &mut count, infos.as_mut_ptr(), &mut reasons);
                    if r == 234 {
                        continue; // ERROR_MORE_DATA
                    }
                    if r != 0 {
                        count = 0;
                    }
                    break;
                }
                for info in infos.iter().take(count as usize) {
                    let pid = info.process.pid;
                    let app = from_wide(&info.app_name);
                    let exe = exe_of(pid);
                    out.push(Locker {
                        pid,
                        app: if app.is_empty() { exe.clone() } else { app },
                        exe,
                        is_service: info.app_type == 3,
                    });
                }
            }
            RmEndSession(sh);
            out.sort_by_key(|l| l.pid);
            out.dedup_by_key(|l| l.pid);
            out
        }
    }

    pub fn owner_of(path: &Path) -> Option<String> {
        unsafe {
            let w = wide(path);
            let mut owner: Handle = std::ptr::null_mut();
            let mut sd: Handle = std::ptr::null_mut();
            let r = GetNamedSecurityInfoW(
                w.as_ptr(),
                1, // SE_FILE_OBJECT
                1, // OWNER_SECURITY_INFORMATION
                &mut owner,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut sd,
            );
            if r != 0 || owner.is_null() {
                return None;
            }
            let mut name = [0u16; 256];
            let mut domain = [0u16; 256];
            let (mut nl, mut dl) = (256u32, 256u32);
            let mut use_ = 0i32;
            let ok = LookupAccountSidW(
                std::ptr::null(),
                owner,
                name.as_mut_ptr(),
                &mut nl,
                domain.as_mut_ptr(),
                &mut dl,
                &mut use_,
            );
            LocalFree(sd);
            if ok != 0 {
                Some(from_wide(&name))
            } else {
                None
            }
        }
    }

    /// Try opening the item for deletion. Ok, or the Windows error code.
    fn probe(path: &Path, is_dir: bool) -> Result<(), i32> {
        let mut o = OpenOptions::new();
        o.access_mode(0x0001_0000) // DELETE
            .share_mode(0x7); // read | write | delete
        if is_dir {
            o.custom_flags(0x0200_0000); // FILE_FLAG_BACKUP_SEMANTICS
        }
        match o.open(path) {
            Ok(_) => Ok(()),
            Err(e) => Err(e.raw_os_error().unwrap_or(0)),
        }
    }

    pub fn analyse(paths: &[PathBuf]) -> Vec<Item> {
        paths
            .iter()
            .map(|p| {
                let md = match std::fs::symlink_metadata(p) {
                    Ok(m) => m,
                    Err(_) => {
                        return Item {
                            path: p.clone(),
                            is_dir: false,
                            size: 0,
                            status: Status::Missing,
                        }
                    }
                };
                let is_dir = md.is_dir();
                let mut files = Vec::new();
                let size = if is_dir {
                    let mut limit = 200_000usize;
                    quick_size(p, &mut limit, &mut files)
                } else {
                    files.push(p.clone());
                    md.len()
                };
                let readonly = md.permissions().readonly();
                let locks = lockers(&files);
                let status = match probe(p, is_dir) {
                    Err(32) | Err(33) => Status::InUse(locks),
                    Err(5) => Status::Denied {
                        owner: owner_of(p),
                        readonly,
                    },
                    Err(code) => Status::Other(format!("Windows error {code}")),
                    Ok(()) if !locks.is_empty() => Status::InUse(locks),
                    Ok(()) if readonly && !is_dir => Status::Denied {
                        owner: owner_of(p),
                        readonly,
                    },
                    Ok(()) => Status::Free,
                };
                Item {
                    path: p.clone(),
                    is_dir,
                    size,
                    status,
                }
            })
            .collect()
    }

    struct WinCtx {
        pid: u32,
        hwnds: Vec<Handle>,
    }

    unsafe extern "system" fn collect(hwnd: Handle, lparam: isize) -> i32 {
        let ctx = &mut *(lparam as *mut WinCtx);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == ctx.pid && IsWindowVisible(hwnd) != 0 {
            ctx.hwnds.push(hwnd);
        }
        1
    }

    /// Ask an app to close (like clicking its X). False if it has no window.
    pub fn close_app(pid: u32) -> bool {
        let mut ctx = WinCtx {
            pid,
            hwnds: Vec::new(),
        };
        unsafe {
            EnumWindows(collect, &mut ctx as *mut WinCtx as isize);
            for h in &ctx.hwnds {
                PostMessageW(*h, 0x0010, 0, 0); // WM_CLOSE
            }
        }
        !ctx.hwnds.is_empty()
    }

    pub fn end_process(pid: u32) -> Result<(), String> {
        unsafe {
            let h = OpenProcess(0x0001, 0, pid); // PROCESS_TERMINATE
            if h.is_null() {
                return Err("Couldn't open the process. Try running as administrator.".into());
            }
            let ok = TerminateProcess(h, 1);
            CloseHandle(h);
            if ok != 0 {
                Ok(())
            } else {
                Err("Windows wouldn't end the process.".into())
            }
        }
    }

    /// Make Administrators the owner with full control, and clear read-only.
    pub fn take_ownership(path: &Path, is_dir: bool) -> Result<(), String> {
        let p = path.display().to_string();
        let mut args = vec!["/F", p.as_str(), "/A"];
        if is_dir {
            args.extend(["/R", "/D", "Y"]);
        }
        let (ok, out) = run_hidden("takeown", &args);
        if !ok {
            return Err(format!("takeown failed: {}", out.trim()));
        }
        let mut args = vec![p.as_str(), "/grant", "*S-1-5-32-544:F", "/C", "/Q"];
        if is_dir {
            args.push("/T");
        }
        let (ok, out) = run_hidden("icacls", &args);
        if !ok {
            return Err(format!("icacls failed: {}", out.trim()));
        }
        let mut args = vec!["-R", "-S", "-H", p.as_str()];
        if is_dir {
            args.extend(["/S", "/D"]);
        }
        let _ = run_hidden("attrib", &args);
        Ok(())
    }

    fn schedule(p: &Path) -> bool {
        let w = wide(p);
        unsafe { MoveFileExW(w.as_ptr(), std::ptr::null(), 0x4) != 0 } // MOVEFILE_DELAY_UNTIL_REBOOT
    }

    fn schedule_tree(p: &Path, count: &mut usize) {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                let ep = e.path();
                match e.file_type() {
                    Ok(ft) if ft.is_dir() && !ft.is_symlink() => schedule_tree(&ep, count),
                    _ => {
                        if schedule(&ep) {
                            *count += 1;
                        }
                    }
                }
            }
        }
        if schedule(p) {
            *count += 1;
        }
    }

    /// Delete at the next restart. Needs administrator.
    pub fn delete_on_reboot(path: &Path, is_dir: bool) -> Result<usize, String> {
        let mut count = 0usize;
        if is_dir {
            schedule_tree(path, &mut count);
        } else if schedule(path) {
            count = 1;
        }
        if count == 0 {
            Err("Windows refused. This needs administrator.".into())
        } else {
            Ok(count)
        }
    }

    fn norm(s: &str) -> String {
        let s = s
            .strip_prefix("\\\\?\\UNC\\")
            .map(|r| format!("\\\\{r}"))
            .unwrap_or_else(|| s.strip_prefix("\\\\?\\").unwrap_or(s).to_string());
        s.trim_end_matches('\\').to_lowercase()
    }

    /// ADVANCED: close the handles that `pids` hold on `targets` (or anything
    /// inside them) without closing the apps. Returns how many were closed.
    pub fn force_close_handles(targets: &[PathBuf], pids: &[u32]) -> usize {
        if pids.is_empty() {
            return 0;
        }
        let targets: Vec<String> = targets.iter().map(|t| norm(&t.display().to_string())).collect();
        // SystemExtendedHandleInformation
        let mut len: usize = 4 << 20;
        let mut buf: Vec<u64>;
        loop {
            buf = vec![0u64; len / 8];
            let mut ret = 0u32;
            let st = unsafe {
                NtQuerySystemInformation(64, buf.as_mut_ptr() as *mut c_void, len as u32, &mut ret)
            };
            if st as u32 == 0xC000_0004 && len < (1 << 30) {
                len = (len * 2).max(ret as usize + (1 << 20));
                continue;
            }
            if st != 0 {
                return 0;
            }
            break;
        }
        let bytes: &[u8] =
            unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, buf.len() * 8) };
        let rd = |o: usize| -> u64 {
            let mut a = [0u8; 8];
            a.copy_from_slice(&bytes[o..o + 8]);
            u64::from_le_bytes(a)
        };
        let count = rd(0) as usize;
        const HEADER: usize = 16;
        const ENTRY: usize = 40;
        // Access masks that belong to pipes which can hang path lookups.
        const SKIP: [u32; 5] = [0x0012_019f, 0x001a_019f, 0x0012_0189, 0x0010_0000, 0x0016_019f];

        let mut procs: HashMap<u32, Handle> = HashMap::new();
        let me = unsafe { GetCurrentProcess() };
        let mut closed = 0usize;
        for i in 0..count {
            let o = HEADER + i * ENTRY;
            if o + ENTRY > bytes.len() {
                break;
            }
            let pid = rd(o + 8) as u32;
            if !pids.contains(&pid) {
                continue;
            }
            let handle = rd(o + 16) as usize as Handle;
            let access = rd(o + 24) as u32;
            if SKIP.contains(&access) {
                continue;
            }
            let proc_h = *procs.entry(pid).or_insert_with(|| unsafe {
                OpenProcess(0x0040, 0, pid) // PROCESS_DUP_HANDLE
            });
            if proc_h.is_null() {
                continue;
            }
            unsafe {
                let mut dup: Handle = std::ptr::null_mut();
                if DuplicateHandle(proc_h, handle, me, &mut dup, 0, 0, 0x2) == 0 {
                    continue;
                }
                let mut matched = false;
                if GetFileType(dup) == 1 {
                    let mut pbuf = [0u16; 1024];
                    let n = GetFinalPathNameByHandleW(dup, pbuf.as_mut_ptr(), pbuf.len() as u32, 0);
                    if n > 0 && (n as usize) < pbuf.len() {
                        let p = norm(&String::from_utf16_lossy(&pbuf[..n as usize]));
                        matched = targets
                            .iter()
                            .any(|t| p == *t || (p.starts_with(t.as_str()) && p[t.len()..].starts_with('\\')));
                    }
                }
                CloseHandle(dup);
                if matched {
                    let mut none: Handle = std::ptr::null_mut();
                    if DuplicateHandle(proc_h, handle, std::ptr::null_mut(), &mut none, 0, 0, 0x1) != 0 {
                        closed += 1;
                    }
                }
            }
        }
        for (_, h) in procs {
            if !h.is_null() {
                unsafe { CloseHandle(h) };
            }
        }
        closed
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn lockers(_files: &[PathBuf]) -> Vec<Locker> {
        Vec::new()
    }
    pub fn analyse(paths: &[PathBuf]) -> Vec<Item> {
        paths
            .iter()
            .map(|p| Item {
                path: p.clone(),
                is_dir: p.is_dir(),
                size: 0,
                status: if p.exists() { Status::Free } else { Status::Missing },
            })
            .collect()
    }
    pub fn close_app(_pid: u32) -> bool {
        false
    }
    pub fn end_process(_pid: u32) -> Result<(), String> {
        Err("Windows only".into())
    }
    pub fn take_ownership(_p: &Path, _d: bool) -> Result<(), String> {
        Err("Windows only".into())
    }
    pub fn delete_on_reboot(_p: &Path, _d: bool) -> Result<usize, String> {
        Err("Windows only".into())
    }
    pub fn force_close_handles(_t: &[PathBuf], _p: &[u32]) -> usize {
        0
    }
    pub fn owner_of(_path: &Path) -> Option<String> {
        None
    }
}

pub use imp::*;
