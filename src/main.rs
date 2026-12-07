// Hide the console window on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod cleanup;
mod drives;
mod dupes;
mod export;
mod fileops;
mod filters;
mod fmt;
mod mft;
mod platform;
mod scan;
mod settings;
mod shell;
mod snapshot;
mod treemap;
mod ui;
mod unlock;
mod update;
mod watch;

use eframe::egui;
use settings::Settings;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;
use ui::unlock_view::UnlockMode;

fn app_icon() -> egui::IconData {
    egui::IconData {
        rgba: include_bytes!("../assets/icon_128.rgba").to_vec(),
        width: 128,
        height: 128,
    }
}

fn options(size: [f32; 2], min: [f32; 2]) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Flash Size")
            .with_icon(app_icon())
            .with_inner_size(size)
            .with_min_inner_size(min)
            .with_decorations(false),
        ..Default::default()
    }
}

/// Explorer starts one copy per selected item. Each copy adds its item to a
/// queue file; the first copy waits a moment, then takes the whole list.
fn gather(mode: UnlockMode, paths: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let q = ui::queue_path(mode);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&q) {
        for p in paths {
            let _ = writeln!(f, "{}", p.display());
        }
    }
    let name = format!("FlashSize-{}", ui::mode_flag(mode).trim_start_matches('-'));
    if !platform::single_instance(&name) {
        return None;
    }
    let (mut last, mut stable) = (u64::MAX, 0);
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(150));
        let len = std::fs::metadata(&q).map(|m| m.len()).unwrap_or(0);
        if len == last {
            stable += 1;
            if stable >= 2 {
                break;
            }
        } else {
            stable = 0;
            last = len;
        }
    }
    let text = std::fs::read_to_string(&q).unwrap_or_default();
    let _ = std::fs::remove_file(&q);
    let mut out: Vec<PathBuf> = Vec::new();
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let p = PathBuf::from(l);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if out.is_empty() {
        out = paths.to_vec();
    }
    Some(out)
}

fn run_unlock(mode: UnlockMode, rest: &[OsString]) {
    let mut from_file = false;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        if rest[i].to_string_lossy() == "--paths-file" {
            if let Some(f) = rest.get(i + 1) {
                let f = PathBuf::from(f);
                if let Ok(text) = std::fs::read_to_string(&f) {
                    paths.extend(
                        text.lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .map(PathBuf::from),
                    );
                    from_file = true;
                }
                let _ = std::fs::remove_file(&f);
            }
            i += 2;
            continue;
        }
        paths.push(platform::clean_arg(rest[i].clone()));
        i += 1;
    }
    if !from_file {
        match gather(mode, &paths) {
            Some(all) => paths = all,
            None => return, // another copy is collecting the selection
        }
    }
    if paths.is_empty() {
        return;
    }
    // Force delete always runs as administrator.
    if mode == UnlockMode::ForceDelete && !platform::is_admin() {
        if let Some(f) = ui::write_paths_file(&paths) {
            let args = vec![
                ui::mode_flag(mode).to_string(),
                "--paths-file".to_string(),
                f.display().to_string(),
            ];
            if platform::run_elevated(&args) {
                return;
            }
        }
    }
    let (settings, _) = Settings::load();
    let _ = eframe::run_native(
        "Flash Size Unlock",
        options([760.0, 600.0], [560.0, 420.0]),
        Box::new(move |cc| Ok(Box::new(ui::UnlockApp::new(cc, paths, mode, settings)))),
    );
}

/// Called by the installer: `--setup-options ctx=1 admin=0`
fn setup_options(rest: &[OsString]) {
    let (mut s, _) = Settings::load();
    for a in rest {
        let a = a.to_string_lossy();
        let Some((k, v)) = a.split_once('=') else { continue };
        let on = v.trim() == "1";
        match k.trim() {
            "ctx" => {
                s.ctx_folders = on;
                s.ctx_drives = on;
                s.ctx_background = on;
                s.ctx_unlock = on;
                s.ctx_force = on;
            }
            "admin" => s.always_admin = on,
            _ => {}
        }
    }
    let _ = s.save();
    let _ = shell::apply(&s);
}

fn main() {
    // Scanning is mostly waiting on the disk, so use more threads than cores.
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads((cores * 2).clamp(4, 64))
        .stack_size(16 * 1024 * 1024)
        .thread_name(|i| format!("scan-{i}"))
        .build_global();

    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let first = args.first().map(|a| a.to_string_lossy().to_string());
    match first.as_deref() {
        Some("--register-context") => {
            let (s, _) = Settings::load();
            let _ = shell::apply(&s);
            return;
        }
        Some("--unregister-context") => {
            let _ = shell::remove_all();
            return;
        }
        Some("--setup-options") => {
            setup_options(&args[1..]);
            return;
        }
        Some("--unlock") => {
            run_unlock(UnlockMode::Unlock, &args[1..]);
            return;
        }
        Some("--force-delete") => {
            run_unlock(UnlockMode::ForceDelete, &args[1..]);
            return;
        }
        _ => {}
    }

    // Path passed from the Explorer right-click menu ("Scan with Flash Size").
    let start = args.first().map(|a| platform::clean_arg(a.clone()));
    let (settings, _) = Settings::load();
    if settings.always_admin && !platform::is_admin() && platform::restart_as_admin(start.as_deref()) {
        return;
    }

    let _ = eframe::run_native(
        "Flash Size",
        options([1440.0, 880.0], [960.0, 560.0]),
        Box::new(move |cc| Ok(Box::new(ui::app::App::new(cc, start, settings)))),
    );
}
