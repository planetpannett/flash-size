//! Cleanup suggestions: known places that collect files Windows and apps
//! don't need, with their sizes, and how to clear them.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Can be cleared without affecting the user's own files.
    Safe,
    /// Worth a look first.
    Review,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Special {
    None,
    RecycleBin,
    Hibernation,
}

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: String,
    pub kind: Kind,
    pub size: u64,
    /// Folders whose contents get deleted (the folders themselves stay).
    pub dirs: Vec<PathBuf>,
    /// Individual files to delete.
    pub files: Vec<PathBuf>,
    /// Send to the Recycle Bin instead of deleting.
    pub to_recycle_bin: bool,
    /// Leave alone anything in `dirs` made or changed within this time.
    pub keep_newer: Option<Duration>,
    pub special: Special,
    pub needs_admin: bool,
}

/// A running installer keeps its files in the temp folder, not always open: leave a day.
const TEMP_AGE: Duration = Duration::from_secs(24 * 3600);

fn keep_newer_for(id: &str) -> Option<Duration> {
    (id == "temp").then_some(TEMP_AGE)
}

/// Was this made or last changed longer ago than `age`? Not if it can't be told.
fn older_than(md: &std::fs::Metadata, age: Duration) -> bool {
    let times = [md.modified().ok(), md.created().ok()];
    let mut known = times.iter().flatten().peekable();
    known.peek().is_some() && known.all(|t| t.elapsed().is_ok_and(|e| e > age))
}

/// The files under `dir` that are older than `age`: total size, and deleted if `delete`. Folders
/// left empty go too, if they're old enough themselves.
fn old_files(dir: &Path, age: Duration, delete: bool) -> u64 {
    let mut bytes = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (Ok(ft), Ok(md)) = (e.file_type(), e.metadata()) else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            let old = older_than(&md, age); // before what's inside goes, which changes it
            bytes += old_files(&e.path(), age, delete);
            if delete && old {
                let _ = std::fs::remove_dir(e.path()); // only works when it's empty
            }
        } else if older_than(&md, age) {
            bytes += md.len();
            if delete {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    bytes
}

/// Total size and file count of everything under `p` (symlinks skipped).
pub fn dir_size(p: &Path) -> (u64, u64) {
    let Ok(rd) = std::fs::read_dir(p) else { return (0, 0) };
    let (mut bytes, mut files) = (0u64, 0u64);
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            let (b, f) = dir_size(&e.path());
            bytes += b;
            files += f;
        } else {
            bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            files += 1;
        }
    }
    (bytes, files)
}

fn env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from)
}

fn existing(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    paths.into_iter().filter(|p| p.is_dir()).collect()
}

fn browser_caches(local: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for base in [
        "Google\\Chrome\\User Data",
        "Microsoft\\Edge\\User Data",
        "BraveSoftware\\Brave-Browser\\User Data",
        "Vivaldi\\User Data",
    ] {
        let base = local.join(base);
        let Ok(rd) = std::fs::read_dir(&base) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name == "Default" || name.starts_with("Profile ") {
                for c in ["Cache", "Code Cache", "GPUCache"] {
                    let p = e.path().join(c);
                    if p.is_dir() {
                        out.push(p);
                    }
                }
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(local.join("Mozilla\\Firefox\\Profiles")) {
        for e in rd.flatten() {
            let p = e.path().join("cache2");
            if p.is_dir() {
                out.push(p);
            }
        }
    }
    out
}

fn sum_dirs(dirs: &[PathBuf]) -> u64 {
    dirs.iter().map(|d| dir_size(d).0).sum()
}

fn sum_files(files: &[PathBuf]) -> u64 {
    files
        .iter()
        .map(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0))
        .sum()
}

/// Look for things to clean. Items that come to nothing are left out.
pub fn find(is_admin: bool) -> Vec<Suggestion> {
    let windir = env("WINDIR").unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let local = env("LOCALAPPDATA").unwrap_or_default();
    let progdata = env("PROGRAMDATA").unwrap_or_else(|| PathBuf::from("C:\\ProgramData"));
    let profile = env("USERPROFILE").unwrap_or_default();
    let sysdrive = env("SystemDrive")
        .map(|d| PathBuf::from(format!("{}\\", d.display())))
        .unwrap_or_else(|| PathBuf::from("C:\\"));
    let temp = std::env::temp_dir();

    let mut out = Vec::new();
    let mut add = |id: &'static str,
                   name: &'static str,
                   desc: &str,
                   kind: Kind,
                   dirs: Vec<PathBuf>,
                   files: Vec<PathBuf>,
                   needs_admin: bool| {
        let in_dirs = match keep_newer_for(id) {
            Some(age) => dirs.iter().map(|d| old_files(d, age, false)).sum(),
            None => sum_dirs(&dirs),
        };
        let size = in_dirs + sum_files(&files);
        if size > 0 || (needs_admin && !is_admin) {
            out.push(Suggestion {
                id,
                name,
                desc: desc.to_string(),
                kind,
                size,
                dirs,
                files,
                to_recycle_bin: false,
                keep_newer: keep_newer_for(id),
                special: Special::None,
                needs_admin,
            });
        }
    };

    add(
        "wu",
        "Windows Update cache",
        "Downloaded update files Windows has already installed.",
        Kind::Safe,
        existing([windir.join("SoftwareDistribution\\Download")]),
        vec![],
        true,
    );
    add(
        "temp",
        "Temporary files",
        "Your temp folder and Windows' temp folder. Files from the last 24 hours are left alone.",
        Kind::Safe,
        existing([temp.clone(), windir.join("Temp")]),
        vec![],
        false,
    );
    add(
        "shader",
        "Graphics shader caches",
        "NVIDIA, AMD and DirectX caches. Games rebuild them on next launch.",
        Kind::Safe,
        existing([
            local.join("NVIDIA\\DXCache"),
            local.join("NVIDIA\\GLCache"),
            local.join("D3DSCache"),
            local.join("AMD\\DxCache"),
            local.join("AMD\\GLCache"),
            progdata.join("NVIDIA Corporation\\NV_Cache"),
        ]),
        vec![],
        false,
    );
    add(
        "browser",
        "Browser caches",
        "Chrome, Edge, Brave and Firefox cached pages and images. You stay signed in.",
        Kind::Safe,
        browser_caches(&local),
        vec![],
        false,
    );
    add(
        "do",
        "Delivery Optimisation files",
        "Update pieces Windows shares with other PCs.",
        Kind::Safe,
        existing([windir.join(
            "ServiceProfiles\\NetworkService\\AppData\\Local\\Microsoft\\Windows\\DeliveryOptimization\\Cache",
        )]),
        vec![],
        true,
    );
    let mut dumps: Vec<PathBuf> = vec![windir.join("MEMORY.DMP")];
    dumps.retain(|p| p.is_file());
    add(
        "wer",
        "Error reports and crash dumps",
        "Windows Error Reporting files and memory dumps.",
        Kind::Safe,
        existing([
            progdata.join("Microsoft\\Windows\\WER\\ReportArchive"),
            progdata.join("Microsoft\\Windows\\WER\\ReportQueue"),
            local.join("CrashDumps"),
            windir.join("Minidump"),
        ]),
        dumps,
        true,
    );
    let thumbs: Vec<PathBuf> = std::fs::read_dir(local.join("Microsoft\\Windows\\Explorer"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                    (n.starts_with("thumbcache_") || n.starts_with("iconcache_")) && n.ends_with(".db")
                })
                .collect()
        })
        .unwrap_or_default();
    add(
        "thumb",
        "Thumbnail cache",
        "Picture previews in File Explorer. Rebuilt automatically; files in use are skipped.",
        Kind::Safe,
        vec![],
        thumbs,
        false,
    );

    // Old installers in Downloads (sent to the Recycle Bin).
    let cutoff = SystemTime::now() - Duration::from_secs(90 * 86_400);
    let installers: Vec<PathBuf> = std::fs::read_dir(profile.join("Downloads"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().to_lowercase();
                    [".exe", ".msi", ".iso", ".msix", ".msixbundle", ".appx"]
                        .iter()
                        .any(|x| n.ends_with(x))
                })
                .filter(|e| {
                    e.metadata()
                        .and_then(|m| m.modified())
                        .map(|t| t < cutoff)
                        .unwrap_or(false)
                })
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    let n = installers.len();
    let size = sum_files(&installers);
    if size > 0 {
        out.push(Suggestion {
            id: "installers",
            name: "Old installers in Downloads",
            desc: format!(
                "{n} .exe, .msi and .iso file{} not changed in over 90 days. They go to the Recycle Bin.",
                if n == 1 { "" } else { "s" }
            ),
            kind: Kind::Review,
            size,
            dirs: vec![],
            files: installers,
            to_recycle_bin: true,
            keep_newer: None,
            special: Special::None,
            needs_admin: false,
        });
    }

    let (rb, items) = crate::platform::recycle_bin_size();
    if rb > 0 {
        out.push(Suggestion {
            id: "rb",
            name: "Recycle Bin",
            desc: format!("{} deleted item{} on all drives.", items, if items == 1 { "" } else { "s" }),
            kind: Kind::Safe,
            size: rb,
            dirs: vec![],
            files: vec![],
            to_recycle_bin: false,
            keep_newer: None,
            special: Special::RecycleBin,
            needs_admin: false,
        });
    }

    // hiberfil.sys can't be opened, but its folder listing shows the size.
    let hib = std::fs::read_dir(&sysdrive)
        .ok()
        .and_then(|rd| {
            rd.flatten()
                .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case("hiberfil.sys"))
                .and_then(|e| e.metadata().ok())
                .map(|m| m.len())
        })
        .unwrap_or(0);
    if hib > 0 {
        out.push(Suggestion {
            id: "hib",
            name: "Hibernation file (hiberfil.sys)",
            desc: "Turns off hibernation. Sleep still works; fast startup is turned off.".into(),
            kind: Kind::Review,
            size: hib,
            dirs: vec![],
            files: vec![],
            to_recycle_bin: false,
            keep_newer: None,
            special: Special::Hibernation,
            needs_admin: true,
        });
    }

    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

fn clear_contents(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(ft) if ft.is_dir() && !ft.is_symlink() => {
                let _ = std::fs::remove_dir_all(&p);
            }
            _ => {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
}

/// Clean one suggestion. Returns bytes freed. Files that are in use are skipped.
pub fn clean(s: &Suggestion) -> u64 {
    match s.special {
        Special::RecycleBin => {
            let before = crate::platform::recycle_bin_size().0;
            crate::platform::empty_recycle_bin();
            let after = crate::platform::recycle_bin_size().0;
            return before.saturating_sub(after);
        }
        Special::Hibernation => {
            let (ok, _) = crate::platform::run_hidden("powercfg", &["/hibernate", "off"]);
            return if ok { s.size } else { 0 };
        }
        Special::None => {}
    }
    let before = sum_dirs(&s.dirs) + sum_files(&s.files);
    for d in &s.dirs {
        match s.keep_newer {
            Some(age) => {
                old_files(d, age, true);
            }
            None => clear_contents(d),
        }
    }
    if s.to_recycle_bin {
        for f in &s.files {
            let _ = trash::delete(f);
        }
    } else {
        for f in &s.files {
            let _ = std::fs::remove_file(f);
        }
    }
    let after = sum_dirs(&s.dirs) + sum_files(&s.files);
    before.saturating_sub(after)
}

#[cfg(test)]
mod age_tests {
    use super::*;

    #[test]
    fn new_temp_files_are_left_alone() {
        let d = std::env::temp_dir().join(format!("flash-size-age-{}", std::process::id()));
        std::fs::create_dir_all(d.join("installer")).unwrap();
        std::fs::write(d.join("installer/setup.dat"), "12345").unwrap();
        std::fs::write(d.join("a.tmp"), "123").unwrap();
        old_files(&d, Duration::from_secs(3600), true);
        assert!(d.join("installer/setup.dat").exists() && d.join("a.tmp").exists());
        std::thread::sleep(Duration::from_millis(60));
        let age = Duration::from_millis(20);
        assert_eq!(old_files(&d, age, false), 8);
        assert!(d.join("a.tmp").exists());
        assert_eq!(old_files(&d, age, true), 8);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }
}
