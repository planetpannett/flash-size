pub mod app;
pub mod cleanup_view;
pub mod options;
pub mod theme;
pub mod tools_view;
pub mod unlock_view;
pub mod widgets;

use crate::platform;
use crate::settings::Settings;
use eframe::egui;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use unlock_view::{UnlockMode, UnlockOutcome, UnlockView};

/// Queue file that extra Explorer selections are written to.
pub fn queue_path(mode: UnlockMode) -> PathBuf {
    let name = match mode {
        UnlockMode::Unlock => "FlashSize-unlock.queue",
        UnlockMode::ForceDelete => "FlashSize-force.queue",
    };
    std::env::temp_dir().join(name)
}

/// Write paths to a temporary file (for passing them to an elevated copy).
pub fn write_paths_file(paths: &[PathBuf]) -> Option<PathBuf> {
    let f = std::env::temp_dir().join(format!("FlashSize-paths-{}.txt", std::process::id()));
    let text: String = paths.iter().map(|p| format!("{}\n", p.display())).collect();
    std::fs::write(&f, text).ok().map(|_| f)
}

pub fn mode_flag(mode: UnlockMode) -> &'static str {
    match mode {
        UnlockMode::Unlock => "--unlock",
        UnlockMode::ForceDelete => "--force-delete",
    }
}

/// The Unlock window on its own, as opened from File Explorer.
pub struct UnlockApp {
    view: UnlockView,
    settings: Settings,
    pal: theme::Pal,
    is_admin: bool,
    queue: PathBuf,
    last_poll: Instant,
    logo: Option<egui::TextureHandle>,
}

impl UnlockApp {
    pub fn new(cc: &eframe::CreationContext<'_>, paths: Vec<PathBuf>, mode: UnlockMode, settings: Settings) -> Self {
        theme::setup_fonts(&cc.egui_ctx);
        let dark = app::resolve_dark(&settings);
        let pal = theme::palette(dark, settings.accent);
        theme::apply(&cc.egui_ctx, &pal, settings.compact, settings.animations);
        let view = UnlockView::new(paths, mode, &cc.egui_ctx);
        Self {
            queue: queue_path(mode),
            view,
            settings,
            pal,
            is_admin: platform::is_admin(),
            last_poll: Instant::now(),
            logo: widgets::logo_texture(&cc.egui_ctx),
        }
    }
}

impl eframe::App for UnlockApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // More items selected in Explorer while this window is open.
        if self.last_poll.elapsed() > Duration::from_millis(700) {
            self.last_poll = Instant::now();
            if let Ok(text) = std::fs::read_to_string(&self.queue) {
                let _ = std::fs::remove_file(&self.queue);
                let more: Vec<PathBuf> = text
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .map(PathBuf::from)
                    .collect();
                if !more.is_empty() {
                    self.view.add_paths(more);
                }
            }
            ctx.request_repaint_after(Duration::from_millis(700));
        }
        let mut out = UnlockOutcome::None;
        let pal = self.pal;
        let title = if self.is_admin {
            format!("{} (Administrator)", self.view.title())
        } else {
            self.view.title()
        };
        widgets::title_bar(ctx, &pal, &title, self.logo.as_ref(), true);
        widgets::window_frame(ctx, &pal);
        let allow = self.settings.force_handles;
        let admin = self.is_admin;
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal.panel).inner_margin(egui::Margin::same(16.0)))
            .show(ctx, |ui| {
                out = self.view.ui(ui, &pal, allow, admin);
            });
        match out {
            UnlockOutcome::None => {}
            UnlockOutcome::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            UnlockOutcome::RestartAdmin => {
                if let Some(f) = write_paths_file(self.view.paths()) {
                    let args = vec![
                        mode_flag(self.view.mode()).to_string(),
                        "--paths-file".to_string(),
                        f.display().to_string(),
                    ];
                    if platform::run_elevated(&args) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }
    }
}
