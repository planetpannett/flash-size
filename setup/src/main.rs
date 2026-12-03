//! Flash Size setup wizard.
//!
//! - Detects an earlier Flash Size (the old .msi version, or an earlier copy
//!   of this installer), closes it, removes it and installs the new version.
//!   Settings in %APPDATA%\FlashSize are kept.
//! - `FlashSizeSetup.exe --uninstall` removes Flash Size (used by Settings › Apps).

#![cfg_attr(windows, windows_subsystem = "windows")]

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, RichText, Sense, Stroke};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
const VERSION: &str = env!("APP_VERSION");
const ICON_RGBA: &[u8] = include_bytes!("../../assets/icon_128.rgba");
const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\FlashSize";
/// Upgrade code of the old WiX/.msi builds (0.1.x).
const MSI_UPGRADE_CODE: &str = "{D06ED14F-1BAB-4AA4-B991-5012E7944DDB}";

const ACCENT: Color32 = Color32::from_rgb(77, 163, 255);
const BG: Color32 = Color32::from_rgb(31, 33, 38);
const SIDE: Color32 = Color32::from_rgb(22, 24, 28);
const CARD: Color32 = Color32::from_rgb(38, 41, 48);
const BORDER: Color32 = Color32::from_rgb(51, 55, 63);
const TEXT: Color32 = Color32::from_rgb(232, 234, 237);
const MUTED: Color32 = Color32::from_rgb(163, 169, 179);
const OK: Color32 = Color32::from_rgb(61, 220, 151);
const RED: Color32 = Color32::from_rgb(255, 138, 128);

#[derive(Clone, Debug, Default)]
struct Previous {
    version: String,
    location: Option<PathBuf>,
    msi_code: Option<String>,
}

#[derive(Clone)]
struct Choices {
    dir: PathBuf,
    start_menu: bool,
    desktop: bool,
    context: bool,
    admin: bool,
}

enum Msg {
    Step(String),
    Done(Result<(), String>),
}

// ---------------------------------------------------------------------------
// Windows helpers

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS};
    use winreg::RegKey;

    pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    #[link(name = "msi")]
    extern "system" {
        fn MsiEnumRelatedProductsW(upgrade: *const u16, reserved: u32, index: u32, product: *mut u16) -> u32;
        fn MsiGetProductInfoW(product: *const u16, property: *const u16, value: *mut u16, len: *mut u32) -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(root: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }

    pub fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn wp(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn free_space(p: &Path) -> Option<u64> {
        let mut root = p.to_path_buf();
        while !root.exists() {
            if !root.pop() {
                return None;
            }
        }
        let wv = wp(&root);
        let (mut a, mut t, mut f) = (0u64, 0u64, 0u64);
        let ok = unsafe { GetDiskFreeSpaceExW(wv.as_ptr(), &mut a, &mut t, &mut f) };
        if ok != 0 {
            Some(a)
        } else {
            None
        }
    }

    pub fn message(text: &str, caption: &str, kind: u32) -> i32 {
        let (t, c) = (w(text), w(caption));
        unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), kind) }
    }

    pub fn run_wait(program: &str, args: &[&str]) -> Result<i32, String> {
        Command::new(program)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map(|s| s.code().unwrap_or(-1))
            .map_err(|e| e.to_string())
    }

    pub fn run_detached(program: &str, args: &[&str]) {
        let _ = Command::new(program)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
            .spawn();
    }

    pub fn detect() -> Option<Previous> {
        let mut prev = Previous::default();
        let mut found = false;
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        if let Ok(k) = hklm.open_subkey(UNINSTALL_KEY) {
            found = true;
            prev.version = k.get_value::<String, _>("DisplayVersion").unwrap_or_default();
            prev.location = k
                .get_value::<String, _>("InstallLocation")
                .ok()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
        }
        // Old .msi installs
        let code = w(MSI_UPGRADE_CODE);
        let mut buf = [0u16; 39];
        let r = unsafe { MsiEnumRelatedProductsW(code.as_ptr(), 0, 0, buf.as_mut_ptr()) };
        if r == 0 {
            found = true;
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let product = String::from_utf16_lossy(&buf[..end]);
            let pw = w(&product);
            let prop = w("VersionString");
            let mut val = [0u16; 64];
            let mut len = val.len() as u32;
            let r2 = unsafe { MsiGetProductInfoW(pw.as_ptr(), prop.as_ptr(), val.as_mut_ptr(), &mut len) };
            if r2 == 0 && prev.version.is_empty() {
                prev.version = String::from_utf16_lossy(&val[..len as usize]);
            }
            prev.msi_code = Some(product);
        }
        if found {
            Some(prev)
        } else {
            None
        }
    }

    pub fn write_uninstall_key(dir: &Path, size_kb: u32) -> Result<(), String> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let (k, _) = hklm.create_subkey(UNINSTALL_KEY).map_err(|e| e.to_string())?;
        let exe = dir.join("FlashSize.exe").display().to_string();
        let setup = dir.join("FlashSizeSetup.exe").display().to_string();
        let s = |name: &str, v: &str| k.set_value(name, &v).map_err(|e| e.to_string());
        s("DisplayName", "Flash Size")?;
        s("DisplayVersion", VERSION)?;
        s("Publisher", "Anthony Pannett")?;
        s("DisplayIcon", &format!("\"{exe}\",0"))?;
        s("InstallLocation", &dir.display().to_string())?;
        s("UninstallString", &format!("\"{setup}\" --uninstall"))?;
        s("QuietUninstallString", &format!("\"{setup}\" --uninstall --quiet"))?;
        k.set_value("EstimatedSize", &size_kb).map_err(|e| e.to_string())?;
        k.set_value("NoModify", &1u32).map_err(|e| e.to_string())?;
        k.set_value("NoRepair", &1u32).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn delete_uninstall_key() {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        if let Ok(parent) = hklm.open_subkey_with_flags(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            KEY_ALL_ACCESS,
        ) {
            let _ = parent.delete_subkey_all("FlashSize");
        }
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;
    pub fn free_space(_p: &Path) -> Option<u64> {
        None
    }
    pub fn message(_t: &str, _c: &str, _k: u32) -> i32 {
        6
    }
    pub fn run_wait(_p: &str, _a: &[&str]) -> Result<i32, String> {
        Ok(0)
    }
    pub fn run_detached(_p: &str, _a: &[&str]) {}
    pub fn detect() -> Option<Previous> {
        None
    }
    pub fn write_uninstall_key(_d: &Path, _s: u32) -> Result<(), String> {
        Ok(())
    }
    pub fn delete_uninstall_key() {}
}

fn default_dir() -> PathBuf {
    let pf = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Program Files"));
    pf.join("Flash Size")
}

fn start_menu_lnk() -> PathBuf {
    let pd = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\ProgramData"));
    pd.join("Microsoft\\Windows\\Start Menu\\Programs\\Flash Size.lnk")
}

fn desktop_lnk() -> PathBuf {
    let public = std::env::var_os("PUBLIC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Users\\Public"));
    public.join("Desktop\\Flash Size.lnk")
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn make_shortcut(lnk: &Path, exe: &Path) -> Result<(), String> {
    let dir = exe.parent().map(|d| d.display().to_string()).unwrap_or_default();
    let cmd = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut({});$s.TargetPath={};$s.WorkingDirectory={};$s.IconLocation={};$s.Description='Fast disk space analyser';$s.Save()",
        ps_quote(&lnk.display().to_string()),
        ps_quote(&exe.display().to_string()),
        ps_quote(&dir),
        ps_quote(&format!("{},0", exe.display())),
    );
    match win::run_wait(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", cmd.as_str()],
    ) {
        Ok(0) => Ok(()),
        Ok(c) => Err(format!("couldn't create shortcut (code {c})")),
        Err(e) => Err(e),
    }
}

fn write_with_retry(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..10 {
        match std::fs::write(path, data) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = e.to_string();
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    Err(format!("couldn't write {} ({last})", path.display()))
}

fn install(c: Choices, prev: Option<Previous>, tx: &mpsc::Sender<Msg>) -> Result<(), String> {
    let step = |s: &str| {
        let _ = tx.send(Msg::Step(s.to_string()));
    };
    step("Closing Flash Size");
    let _ = win::run_wait("taskkill.exe", &["/IM", "FlashSize.exe", "/F"]);
    std::thread::sleep(Duration::from_millis(500));

    if let Some(p) = &prev {
        if let Some(code) = &p.msi_code {
            step(&format!("Removing Flash Size {}", p.version));
            let r = win::run_wait("msiexec.exe", &["/x", code.as_str(), "/qn", "/norestart"])?;
            // 0 ok, 1605 not installed, 3010 ok but restart needed
            if r != 0 && r != 1605 && r != 3010 {
                return Err(format!("couldn't remove the old version (msiexec code {r})"));
            }
        }
        if let Some(old) = &p.location {
            if *old != c.dir {
                step(&format!("Removing Flash Size {}", p.version));
                let _ = std::fs::remove_file(old.join("FlashSize.exe"));
                let _ = std::fs::remove_file(old.join("FlashSizeSetup.exe"));
                let _ = std::fs::remove_dir(old);
            }
        }
    }

    step("Copying FlashSize.exe");
    std::fs::create_dir_all(&c.dir).map_err(|e| format!("couldn't create {} ({e})", c.dir.display()))?;
    let exe = c.dir.join("FlashSize.exe");
    write_with_retry(&exe, PAYLOAD)?;
    if let Ok(me) = std::env::current_exe() {
        let target = c.dir.join("FlashSizeSetup.exe");
        if me != target {
            let _ = std::fs::copy(&me, &target);
        }
    }

    step("Creating shortcuts");
    let sm = start_menu_lnk();
    if c.start_menu {
        make_shortcut(&sm, &exe)?;
    } else {
        let _ = std::fs::remove_file(&sm);
    }
    let dt = desktop_lnk();
    if c.desktop {
        let _ = make_shortcut(&dt, &exe);
    } else {
        let _ = std::fs::remove_file(&dt);
    }

    step("Adding to the right-click menu");
    let ctx_arg = format!("ctx={}", if c.context { 1 } else { 0 });
    let admin_arg = format!("admin={}", if c.admin { 1 } else { 0 });
    let exe_s = exe.display().to_string();
    let _ = win::run_wait(&exe_s, &["--setup-options", ctx_arg.as_str(), admin_arg.as_str()]);

    step("Registering the uninstaller");
    let size_kb = ((PAYLOAD.len() as u64 * 2) / 1024) as u32;
    win::write_uninstall_key(&c.dir, size_kb)?;
    Ok(())
}

fn uninstall(quiet: bool) {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(default_dir);
    if !quiet
        && win::message(
            "Remove Flash Size from this PC?\n\nYour settings are kept in case you install it again.",
            "Flash Size",
            0x4 | 0x20,
        ) != 6
    {
        return;
    }
    let _ = win::run_wait("taskkill.exe", &["/IM", "FlashSize.exe", "/F"]);
    std::thread::sleep(Duration::from_millis(400));
    let exe = dir.join("FlashSize.exe");
    if exe.exists() {
        let exe_s = exe.display().to_string();
        let _ = win::run_wait(&exe_s, &["--unregister-context"]);
    }
    let _ = std::fs::remove_file(start_menu_lnk());
    let _ = std::fs::remove_file(desktop_lnk());
    win::delete_uninstall_key();
    let _ = std::fs::remove_file(&exe);
    // This program is still running, so remove the folder a moment after it exits.
    let cmd = format!(
        "ping 127.0.0.1 -n 3 > nul & rmdir /s /q \"{}\"",
        dir.display()
    );
    win::run_detached("cmd.exe", &["/c", cmd.as_str()]);
    if !quiet {
        win::message("Flash Size has been removed.", "Flash Size", 0x40);
    }
}

// ---------------------------------------------------------------------------
// The wizard

struct Wizard {
    step: usize,
    prev: Option<Previous>,
    c: Choices,
    open_after: bool,
    status: Vec<String>,
    result: Option<Result<(), String>>,
    rx: Option<mpsc::Receiver<Msg>>,
    logo: Option<egui::TextureHandle>,
}

fn load_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let f = Path::new(&dir).join("Fonts");
    if let Ok(b) = std::fs::read(f.join("segoeui.ttf")) {
        fonts.font_data.insert("segoe".into(), egui::FontData::from_owned(b));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe".into());
    }
    let mut bold = fonts
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Ok(b) = std::fs::read(f.join("segoeuib.ttf")) {
        fonts.font_data.insert("segoe-bold".into(), egui::FontData::from_owned(b));
        bold.insert(0, "segoe-bold".into());
    }
    fonts.families.insert(egui::FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(fonts);
}

/// The installer's own title bar: logo, title, minimise and close.
fn title_bar(ctx: &egui::Context, logo: Option<&egui::TextureHandle>) {
    use egui::ViewportCommand as Cmd;
    egui::TopBottomPanel::top("title_bar")
        .exact_height(32.0)
        .show_separator_line(false)
        .frame(egui::Frame::none().fill(SIDE))
        .show(ctx, |ui| {
            let full = ui.max_rect();
            let bw = 46.0;
            let close = egui::Rect::from_min_size(pos2(full.right() - bw, full.top()), vec2(bw, full.height()));
            let min_r = close.translate(vec2(-bw, 0.0));
            let drag = egui::Rect::from_min_max(full.min, pos2(min_r.left(), full.bottom()));
            let d = ui.interact(drag, egui::Id::new("title_drag"), Sense::click_and_drag());
            if d.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(Cmd::StartDrag);
            }
            let mut x = full.left() + 10.0;
            if let Some(t) = logo {
                let r = egui::Rect::from_min_size(pos2(x, full.center().y - 9.0), vec2(18.0, 18.0));
                ui.painter().image(
                    t.id(),
                    r,
                    egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                x += 28.0;
            }
            ui.painter().text(
                pos2(x, full.center().y),
                Align2::LEFT_CENTER,
                "Flash Size Setup",
                FontId::proportional(12.5),
                TEXT,
            );
            for (r, label, is_close) in [(min_r, "—", false), (close, "✕", true)] {
                let resp = ui.interact(r, egui::Id::new(("title_btn", is_close)), Sense::click());
                if resp.hovered() {
                    let bg = if is_close { Color32::from_rgb(196, 43, 28) } else { Color32::from_rgb(45, 48, 55) };
                    ui.painter().rect_filled(r, 0.0, bg);
                }
                ui.painter().text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(12.0), TEXT);
                if resp.clicked() {
                    ctx.send_viewport_cmd(if is_close { Cmd::Close } else { Cmd::Minimized(true) });
                }
            }
        });
    // Thin border, as the window has no Windows frame.
    let rect = ctx.screen_rect();
    ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("window_border")))
        .rect_stroke(rect.shrink(0.5), 0.0, Stroke::new(1.0_f32, BORDER));
}

fn bold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("bold".into()))
}

fn switch(ui: &mut egui::Ui, on: &mut bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(38.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let p = ui.painter();
    if *on {
        p.rect(rect, 10.0, ACCENT, Stroke::new(1.0_f32, ACCENT));
        p.circle_filled(pos2(rect.right() - 10.0, rect.center().y), 6.0, Color32::from_rgb(13, 15, 19));
    } else {
        p.rect(rect, 10.0, Color32::TRANSPARENT, Stroke::new(1.0_f32, MUTED));
        p.circle_filled(pos2(rect.left() + 10.0, rect.center().y), 6.0, MUTED);
    }
}

fn option_row(ui: &mut egui::Ui, title: &str, desc: &str, on: &mut bool, first: bool) {
    if !first {
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0_f32, BORDER));
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(12.0);
            switch(ui, on);
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                ui.label(RichText::new(title).font(bold(13.0)).color(TEXT));
                ui.label(RichText::new(desc).color(MUTED));
            });
        });
    });
    ui.add_space(8.0);
}

impl Wizard {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        load_fonts(&cc.egui_ctx);
        let mut v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT;
        cc.egui_ctx.set_visuals(v);
        cc.egui_ctx.style_mut(|s| {
            s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(13.0));
            s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(13.0));
            s.interaction.selectable_labels = false;
        });
        let prev = win::detect();
        let dir = prev
            .as_ref()
            .and_then(|p| p.location.clone())
            .unwrap_or_else(default_dir);
        let logo = if ICON_RGBA.len() == 128 * 128 * 4 {
            let img = egui::ColorImage::from_rgba_unmultiplied([128, 128], ICON_RGBA);
            Some(cc.egui_ctx.load_texture("logo", img, Default::default()))
        } else {
            None
        };
        Self {
            step: 0,
            prev,
            c: Choices {
                dir,
                start_menu: true,
                desktop: false,
                context: true,
                admin: false,
            },
            open_after: true,
            status: Vec::new(),
            result: None,
            rx: None,
            logo,
        }
    }

    fn upgrade(&self) -> bool {
        self.prev.is_some()
    }

    fn start_install(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let c = self.c.clone();
        let prev = self.prev.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = install(c, prev, &tx);
            let _ = tx.send(Msg::Done(r));
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        let mut done = None;
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Step(s) => self.status.push(s),
                Msg::Done(r) => done = Some(r),
            }
        }
        if let Some(r) = done {
            self.result = Some(r);
            self.rx = None;
            self.step = 4;
        }
    }

    fn sidebar(&self, ui: &mut egui::Ui) {
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            if let Some(t) = &self.logo {
                ui.add(egui::Image::new(egui::load::SizedTexture::new(t.id(), vec2(40.0, 40.0))));
            }
            ui.vertical(|ui| {
                ui.label(RichText::new("Flash Size").font(bold(15.0)));
                ui.label(RichText::new(format!("Version {VERSION}")).color(MUTED).size(12.0));
            });
        });
        ui.add_space(24.0);
        let labels = ["Welcome", "Location", "Options", "Install", "Finish"];
        for (i, l) in labels.iter().enumerate() {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            let c = pos2(r.left() + 30.0, r.center().y);
            let p = ui.painter();
            let done = i < self.step;
            let cur = i == self.step;
            if done {
                p.circle_filled(c, 11.0, Color32::from_rgb(28, 58, 42));
                p.text(c, Align2::CENTER_CENTER, "✓", bold(11.0), OK);
            } else if cur {
                p.circle_filled(c, 11.0, ACCENT);
                p.text(c, Align2::CENTER_CENTER, (i + 1).to_string(), bold(11.0), Color32::from_rgb(13, 15, 19));
            } else {
                p.circle_stroke(c, 10.5, Stroke::new(1.0_f32, Color32::from_rgb(74, 79, 90)));
                p.text(c, Align2::CENTER_CENTER, (i + 1).to_string(), bold(11.0), MUTED);
            }
            p.text(
                pos2(r.left() + 52.0, r.center().y),
                Align2::LEFT_CENTER,
                *l,
                if cur { bold(13.0) } else { FontId::proportional(13.0) },
                if cur { Color32::WHITE } else if done { TEXT } else { MUTED },
            );
        }
    }

    fn page(&mut self, ui: &mut egui::Ui) {
        match self.step {
            0 => {
                ui.label(RichText::new("Welcome to Flash Size").font(bold(24.0)));
                ui.add_space(4.0);
                if let Some(p) = &self.prev {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(29, 47, 69))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(45, 74, 110)))
                        .rounding(8.0)
                        .inner_margin(egui::Margin::symmetric(12.0, 9.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let v = if p.version.is_empty() { "An earlier version".to_string() } else { format!("Flash Size {}", p.version) };
                            ui.label(RichText::new(format!("{v} is already installed.")).font(bold(13.0)));
                            ui.label(
                                RichText::new(format!(
                                    "Setup will close it, remove it and update to {VERSION}. Your settings are kept."
                                ))
                                .color(Color32::from_rgb(185, 198, 216)),
                            );
                        });
                    ui.add_space(6.0);
                }
                ui.label(
                    RichText::new(
                        "Flash Size shows what's using space on your drives, so you can find big files and folders and clear them out.",
                    )
                    .color(Color32::from_rgb(199, 204, 212)),
                );
                ui.add_space(10.0);
                for (t, d) in [
                    ("Fast scanning", "Scans a whole drive in seconds."),
                    ("See it at a glance", "Folder tree, treemap chart and top files."),
                    ("Free up space safely", "Cleanup suggestions, and deletes go to the Recycle Bin first."),
                ] {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                        ui.painter().rect_filled(r, 8.0, Color32::from_rgb(29, 47, 69));
                        ui.painter().circle_filled(r.center(), 5.0, ACCENT);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(t).font(bold(13.0)));
                            ui.label(RichText::new(d).color(MUTED));
                        });
                    });
                    ui.add_space(4.0);
                }
            }
            1 => {
                ui.label(RichText::new("Where to install").font(bold(24.0)));
                ui.label(RichText::new("Flash Size will be installed in this folder.").color(Color32::from_rgb(199, 204, 212)));
                ui.add_space(8.0);
                let mut s = self.c.dir.display().to_string();
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::TextEdit::singleline(&mut s).desired_width(330.0).font(egui::TextStyle::Monospace))
                        .changed()
                    {
                        self.c.dir = PathBuf::from(&s);
                    }
                    if ui.button("Browse…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            self.c.dir = d.join("Flash Size");
                        }
                    }
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let free = win::free_space(&self.c.dir);
                    for (k, v) in [
                        ("Space needed", format!("{:.1} MB", PAYLOAD.len() as f64 * 2.0 / 1_048_576.0)),
                        (
                            "Free space",
                            free.map(|f| format!("{:.0} GB", f as f64 / 1_073_741_824.0))
                                .unwrap_or_else(|| "—".into()),
                        ),
                    ] {
                        egui::Frame::none()
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .rounding(8.0)
                            .inner_margin(egui::Margin::symmetric(12.0, 9.0))
                            .show(ui, |ui| {
                                ui.set_width(150.0);
                                ui.label(RichText::new(k).color(MUTED).size(12.0));
                                ui.label(RichText::new(v).font(bold(18.0)));
                            });
                    }
                });
                ui.add_space(8.0);
                ui.label(RichText::new("Installs for everyone on this PC.").color(MUTED));
            }
            2 => {
                ui.label(RichText::new("Choose options").font(bold(24.0)));
                ui.label(RichText::new("You can change these later in File › Options.").color(Color32::from_rgb(199, 204, 212)));
                ui.add_space(8.0);
                egui::Frame::none()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .rounding(8.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let c = &mut self.c;
                        option_row(ui, "Start menu shortcut", "Find Flash Size from the Start menu.", &mut c.start_menu, true);
                        option_row(ui, "Desktop shortcut", "Put a Flash Size icon on the desktop.", &mut c.desktop, false);
                        option_row(
                            ui,
                            "Add Flash Size to the right-click menu",
                            "Scan for folders and drives, plus Unlock and Force delete for files.",
                            &mut c.context,
                            false,
                        );
                        option_row(
                            ui,
                            "Always start as administrator",
                            "Scans protected folders and uses fast NTFS scanning.",
                            &mut c.admin,
                            false,
                        );
                    });
            }
            3 => {
                ui.label(RichText::new(if self.upgrade() { "Updating" } else { "Installing" }).font(bold(24.0)));
                ui.label(RichText::new("This only takes a few seconds.").color(Color32::from_rgb(199, 204, 212)));
                ui.add_space(14.0);
                let total = 6.0;
                let frac = (self.status.len() as f32 / total).min(0.95);
                ui.add(egui::ProgressBar::new(frac).desired_width(ui.available_width()));
                ui.add_space(8.0);
                for (i, s) in self.status.iter().enumerate() {
                    let last = i + 1 == self.status.len();
                    ui.horizontal(|ui| {
                        if last {
                            ui.spinner();
                        } else {
                            ui.label(RichText::new("✓").color(OK));
                        }
                        ui.label(s);
                    });
                }
            }
            _ => match &self.result {
                Some(Ok(())) => {
                    ui.add_space(6.0);
                    let (r, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 26.0, Color32::from_rgb(28, 58, 42));
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, "✓", bold(26.0), OK);
                    ui.add_space(6.0);
                    let t = if self.upgrade() {
                        format!("Flash Size is updated to {VERSION}")
                    } else {
                        "Flash Size is installed".to_string()
                    };
                    ui.label(RichText::new(t).font(bold(24.0)));
                    ui.label(
                        RichText::new(
                            "Find it in the Start menu, or right-click any folder or drive in File Explorer and choose Scan with Flash Size.",
                        )
                        .color(Color32::from_rgb(199, 204, 212)),
                    );
                    ui.add_space(8.0);
                    ui.checkbox(&mut self.open_after, "Open Flash Size now");
                }
                Some(Err(e)) => {
                    ui.label(RichText::new("Setup couldn't finish").font(bold(24.0)).color(RED));
                    ui.label(e);
                    ui.add_space(6.0);
                    ui.label(RichText::new("Close any open Flash Size windows and try again.").color(MUTED));
                }
                None => {}
            },
        }
    }
}

impl eframe::App for Wizard {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        if self.rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        title_bar(ctx, self.logo.as_ref());
        let mut next = false;
        let mut back = false;
        let mut cancel = false;
        egui::TopBottomPanel::bottom("footer")
            .frame(
                egui::Frame::none()
                    .fill(SIDE)
                    .inner_margin(egui::Margin::symmetric(16.0, 12.0))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let note = match self.step {
                        0 => "Free · No ads · No data collected",
                        2 => "Windows may ask for permission",
                        _ => "",
                    };
                    ui.label(RichText::new(note).color(MUTED).size(12.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.step < 3 && ui.add(egui::Button::new("Cancel").min_size(vec2(88.0, 32.0))).clicked() {
                            cancel = true;
                        }
                        let label = match self.step {
                            2 => {
                                if self.upgrade() {
                                    "Update"
                                } else {
                                    "Install"
                                }
                            }
                            3 => "Working…",
                            4 => {
                                if matches!(self.result, Some(Ok(()))) {
                                    "Finish"
                                } else {
                                    "Close"
                                }
                            }
                            _ => "Next",
                        };
                        let b = egui::Button::new(RichText::new(label).color(Color32::from_rgb(13, 15, 19)).font(bold(13.0)))
                            .fill(ACCENT)
                            .min_size(vec2(96.0, 32.0));
                        if ui.add_enabled(self.step != 3, b).clicked() {
                            next = true;
                        }
                        if (self.step == 1 || self.step == 2)
                            && ui.add(egui::Button::new("Back").min_size(vec2(88.0, 32.0))).clicked()
                        {
                            back = true;
                        }
                    });
                });
            });
        egui::SidePanel::left("steps")
            .exact_width(200.0)
            .resizable(false)
            .frame(egui::Frame::none().fill(SIDE))
            .show(ctx, |ui| self.sidebar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::symmetric(30.0, 26.0)))
            .show(ctx, |ui| self.page(ui));

        if cancel {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if back && self.step > 0 {
            self.step -= 1;
        }
        if next {
            match self.step {
                2 => {
                    self.step = 3;
                    self.start_install(ctx);
                }
                4 => {
                    if matches!(self.result, Some(Ok(()))) && self.open_after {
                        // Open through Explorer so the app doesn't run as administrator.
                        let exe = self.c.dir.join("FlashSize.exe");
                        let _ = std::process::Command::new("explorer.exe").arg(exe).spawn();
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                _ => self.step += 1,
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--uninstall") {
        uninstall(args.iter().any(|a| a == "--quiet"));
        return;
    }
    let icon = egui::IconData {
        rgba: ICON_RGBA.to_vec(),
        width: 128,
        height: 128,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Flash Size Setup")
            .with_icon(icon)
            .with_inner_size([720.0, 512.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_decorations(false),
        ..Default::default()
    };
    let _ = eframe::run_native("Flash Size Setup", options, Box::new(|cc| Ok(Box::new(Wizard::new(cc)))));
}
