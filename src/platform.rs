//! Windows shell integration (with simple fallbacks elsewhere so the
//! non-UI code can be tested on other systems).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub use imp::*;

/// Clean a path handed over by Explorer. "%1" on a drive arrives as `C:"`
/// because of the trailing backslash, so repair that.
pub fn clean_arg(a: OsString) -> PathBuf {
    PathBuf::from(normalize(&a.to_string_lossy()))
}

pub fn normalize(s: &str) -> String {
    let mut s = s.trim().trim_matches('"').trim().to_string();
    if cfg!(windows) && s.len() == 2 && s.ends_with(':') {
        s.push('\\');
    }
    s
}

/// Quote one argument for a Windows command line.
pub fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_string();
    }
    let mut s = String::from('"');
    let mut bs = 0usize;
    for c in a.chars() {
        if c == '\\' {
            bs += 1;
            continue;
        }
        if c == '"' {
            s.push_str(&"\\".repeat(bs * 2 + 1));
            s.push('"');
        } else {
            s.push_str(&"\\".repeat(bs));
            s.push(c);
        }
        bs = 0;
    }
    s.push_str(&"\\".repeat(bs * 2));
    s.push('"');
    s
}

/// The drive root of a path ("C:\" for "C:\Users\x").
pub fn drive_root(p: &Path) -> Option<String> {
    let s = p.to_string_lossy();
    let mut c = s.chars();
    let l = c.next()?;
    if l.is_ascii_alphabetic() && c.next() == Some(':') {
        Some(format!("{}:\\", l.to_ascii_uppercase()))
    } else {
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDrives};
    use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteExW, SHELLEXECUTEINFOW};

    #[repr(C)]
    struct ShQueryRbInfo {
        cb_size: u32,
        size: i64,
        num_items: i64,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHQueryRecycleBinW(root: *const u16, info: *mut ShQueryRbInfo) -> i32;
        fn SHEmptyRecycleBinW(hwnd: *mut c_void, root: *const u16, flags: u32) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceW(
            root: *const u16,
            sectors_per_cluster: *mut u32,
            bytes_per_sector: *mut u32,
            free_clusters: *mut u32,
            total_clusters: *mut u32,
        ) -> i32;
        fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
        fn GetLastError() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeInformationW(
            root: *const u16,
            name: *mut u16,
            name_len: u32,
            serial: *mut u32,
            max_component: *mut u32,
            flags: *mut u32,
            fs_name: *mut u16,
            fs_name_len: u32,
        ) -> i32;
        fn SetErrorMode(mode: u32) -> u32;
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn GetFileInformationByHandle(h: *mut c_void, info: *mut ByHandleInfo) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }

    #[repr(C)]
    #[derive(Default)]
    struct ByHandleInfo {
        attributes: u32,
        created: [u32; 2],
        accessed: [u32; 2],
        written: [u32; 2],
        volume_serial: u32,
        size_high: u32,
        size_low: u32,
        links: u32,
        index_high: u32,
        index_low: u32,
    }

    /// (number of hard links, unique file id) of a file.
    pub fn link_info(p: &Path) -> Option<(u32, u128)> {
        const FILE_READ_ATTRIBUTES: u32 = 0x80;
        const OPEN_EXISTING: u32 = 3;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let w = wide(p);
        unsafe {
            let h = CreateFileW(
                w.as_ptr(),
                FILE_READ_ATTRIBUTES,
                7,
                std::ptr::null(),
                OPEN_EXISTING,
                BACKUP_SEMANTICS | OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            );
            if h.is_null() || h as isize == -1 {
                return None;
            }
            let mut info = ByHandleInfo::default();
            let ok = GetFileInformationByHandle(h, &mut info) != 0;
            CloseHandle(h);
            if !ok {
                return None;
            }
            let index = ((info.index_high as u128) << 32) | info.index_low as u128;
            Some((info.links, ((info.volume_serial as u128) << 64) | index))
        }
    }

    #[link(name = "mpr")]
    extern "system" {
        fn WNetGetConnectionW(local: *const u16, remote: *mut u16, len: *mut u32) -> u32;
    }

    fn from_wide(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    /// Every drive letter with its size, label, serial number and share path.
    pub fn drive_infos() -> Vec<crate::drives::DriveInfo> {
        const DRIVE_NO_ROOT_DIR: u32 = 1;
        const DRIVE_REMOTE: u32 = 4;
        // No "There is no disk in the drive" pop-ups for empty card readers.
        let old = unsafe { SetErrorMode(0x0001 | 0x8000) };
        let mut out = Vec::new();
        for root in drives() {
            let w = wide_str(&root);
            let kind = unsafe { GetDriveTypeW(w.as_ptr()) };
            if kind == DRIVE_NO_ROOT_DIR {
                continue;
            }
            let network = kind == DRIVE_REMOTE;
            let space = disk_space(Path::new(&root));
            let mut label = [0u16; 261];
            let mut serial = 0u32;
            let (mut maxc, mut flags) = (0u32, 0u32);
            let mut fs = [0u16; 261];
            let vol_ok = unsafe {
                GetVolumeInformationW(
                    w.as_ptr(),
                    label.as_mut_ptr(),
                    label.len() as u32,
                    &mut serial,
                    &mut maxc,
                    &mut flags,
                    fs.as_mut_ptr(),
                    fs.len() as u32,
                )
            } != 0;
            let unc = if network {
                let local = wide_str(root.trim_end_matches('\\'));
                let mut buf = [0u16; 1024];
                let mut len = buf.len() as u32;
                let r = unsafe { WNetGetConnectionW(local.as_ptr(), buf.as_mut_ptr(), &mut len) };
                (r == 0).then(|| from_wide(&buf))
            } else {
                None
            };
            let (total, free) = space.unwrap_or((0, 0));
            out.push(crate::drives::DriveInfo {
                root,
                total,
                free,
                ready: space.is_some(),
                network,
                serial: if vol_ok { serial } else { 0 },
                label: if vol_ok { from_wide(&label) } else { String::new() },
                unc,
            });
        }
        unsafe { SetErrorMode(old) };
        out
    }

    /// True if this is the only running copy holding `name`. The mutex is
    /// kept until the process exits.
    pub fn single_instance(name: &str) -> bool {
        let w = wide_str(&format!("Local\\{name}"));
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 1, w.as_ptr());
            if h.is_null() {
                return true;
            }
            GetLastError() != 183 // ERROR_ALREADY_EXISTS
        }
    }

    pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn wide_str(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// True when the app is running elevated.
    pub fn is_admin() -> bool {
        unsafe { IsUserAnAdmin() != 0 }
    }

    /// Start this app again as administrator (UAC prompt) with `args`.
    /// Returns false if the user said no.
    pub fn run_elevated(args: &[String]) -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let exe_w = wide(&exe);
        let verb = wide_str("runas");
        let params = wide_str(
            &args
                .iter()
                .map(|a| quote_arg(a))
                .collect::<Vec<_>>()
                .join(" "),
        );
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.lpVerb = verb.as_ptr();
            info.lpFile = exe_w.as_ptr();
            info.lpParameters = params.as_ptr();
            info.nShow = 1; // SW_SHOWNORMAL
            ShellExecuteExW(&mut info) != 0
        }
    }

    /// Restart elevated, scanning `path`. False if the user said no.
    pub fn restart_as_admin(path: Option<&Path>) -> bool {
        let args: Vec<String> = path.map(|p| p.display().to_string()).into_iter().collect();
        run_elevated(&args)
    }

    /// Drive letters present, skipping A: and B:.
    pub fn drives() -> Vec<String> {
        let mask = unsafe { GetLogicalDrives() };
        (2u32..26)
            .filter(|i| mask & (1u32 << i) != 0)
            .map(|i| format!("{}:\\", (b'A' + i as u8) as char))
            .collect()
    }

    /// (total bytes, free bytes) of the drive holding `p`.
    pub fn disk_space(p: &Path) -> Option<(u64, u64)> {
        let w = wide(p);
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
        if ok != 0 {
            Some((total, free))
        } else {
            None
        }
    }

    /// Bytes per cluster of the drive holding `p` (4096 if unknown).
    pub fn cluster_size(p: &Path) -> u64 {
        let Some(root) = drive_root(p) else { return 4096 };
        let w = wide_str(&root);
        let (mut spc, mut bps, mut f, mut t) = (0u32, 0u32, 0u32, 0u32);
        let ok = unsafe { GetDiskFreeSpaceW(w.as_ptr(), &mut spc, &mut bps, &mut f, &mut t) };
        if ok != 0 && spc > 0 && bps > 0 {
            spc as u64 * bps as u64
        } else {
            4096
        }
    }

    /// Open a file with its default app, or a folder in Explorer.
    pub fn open(p: &Path) {
        let _ = Command::new("explorer.exe").arg(p).spawn();
    }

    /// Open Explorer with the item selected.
    pub fn reveal(p: &Path) {
        let mut arg = OsString::from("/select,\"");
        arg.push(p.as_os_str());
        arg.push("\"");
        let _ = Command::new("explorer.exe").raw_arg(&arg).spawn();
    }

    /// Show the standard Windows Properties dialog.
    pub fn properties(p: &Path) {
        let file = wide(p);
        let verb = wide_str("properties");
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = 0x0000_000C; // SEE_MASK_INVOKEIDLIST
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.nShow = 5; // SW_SHOW
            ShellExecuteExW(&mut info);
        }
    }

    /// Open a Command Prompt in `dir`.
    pub fn open_cmd(dir: &Path) {
        let _ = Command::new("cmd.exe").current_dir(dir).spawn();
    }

    pub fn map_network_drive() {
        let _ = Command::new("rundll32.exe")
            .args(["shell32.dll,SHHelpShortcuts_RunDLL", "Connect"])
            .spawn();
    }

    pub fn open_apps_settings() {
        let _ = Command::new("explorer.exe").arg("ms-settings:appsfeatures").spawn();
    }

    /// (bytes, items) in the Recycle Bin across all drives.
    pub fn recycle_bin_size() -> (u64, u64) {
        let mut info = ShQueryRbInfo {
            cb_size: std::mem::size_of::<ShQueryRbInfo>() as u32,
            size: 0,
            num_items: 0,
        };
        let hr = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
        if hr >= 0 {
            (info.size.max(0) as u64, info.num_items.max(0) as u64)
        } else {
            (0, 0)
        }
    }

    /// Empty the Recycle Bin without asking or showing progress.
    pub fn empty_recycle_bin() -> bool {
        // SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND
        let hr = unsafe { SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), 0x7) };
        hr >= 0
    }

    /// Does Windows want apps in light mode?
    pub fn system_light_theme() -> Option<bool> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        let k = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize")
            .ok()?;
        let v: u32 = k.get_value("AppsUseLightTheme").ok()?;
        Some(v != 0)
    }

    /// Run a console tool without flashing a window. Returns (success, output).
    pub fn run_hidden(program: &str, args: &[&str]) -> (bool, String) {
        match Command::new(program)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            Ok(o) => {
                let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&o.stderr));
                (o.status.success(), text)
            }
            Err(e) => (false, e.to_string()),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    use std::process::Command;

    pub fn is_admin() -> bool {
        true
    }
    pub fn single_instance(_name: &str) -> bool {
        true
    }
    pub fn run_elevated(_args: &[String]) -> bool {
        false
    }
    pub fn restart_as_admin(_path: Option<&Path>) -> bool {
        false
    }
    pub fn drives() -> Vec<String> {
        vec!["/".to_string()]
    }
    pub fn link_info(p: &Path) -> Option<(u32, u128)> {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(p).ok()?;
        Some((m.nlink() as u32, ((m.dev() as u128) << 64) | m.ino() as u128))
    }
    pub fn drive_infos() -> Vec<crate::drives::DriveInfo> {
        vec![crate::drives::DriveInfo { root: "/".into(), ready: true, total: 1, ..Default::default() }]
    }
    pub fn disk_space(_p: &Path) -> Option<(u64, u64)> {
        None
    }
    pub fn cluster_size(_p: &Path) -> u64 {
        4096
    }
    pub fn open(p: &Path) {
        let _ = Command::new("xdg-open").arg(p).spawn();
    }
    pub fn reveal(p: &Path) {
        if let Some(parent) = p.parent() {
            let _ = Command::new("xdg-open").arg(parent).spawn();
        }
    }
    pub fn properties(_p: &Path) {}
    pub fn open_cmd(_dir: &Path) {}
    pub fn map_network_drive() {}
    pub fn open_apps_settings() {}
    pub fn recycle_bin_size() -> (u64, u64) {
        (0, 0)
    }
    pub fn empty_recycle_bin() -> bool {
        false
    }
    pub fn system_light_theme() -> Option<bool> {
        None
    }
    pub fn run_hidden(program: &str, args: &[&str]) -> (bool, String) {
        match Command::new(program).args(args).output() {
            Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()),
            Err(e) => (false, e.to_string()),
        }
    }
    #[allow(dead_code)]
    fn _unused(_: OsString) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote_arg("plain"), "plain");
        assert_eq!(quote_arg("C:\\Program Files\\x"), "\"C:\\Program Files\\x\"");
        assert_eq!(quote_arg("C:\\My Dir\\"), "\"C:\\My Dir\\\\\"");
        assert_eq!(quote_arg("a\"b c"), "\"a\\\"b c\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(drive_root(Path::new("d:\\x")), Some("D:\\".into()));
    }
}
