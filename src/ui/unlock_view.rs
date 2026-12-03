//! The Unlock / Force delete window. Used inside the main window and on its
//! own when started from the File Explorer right-click menu.

use super::theme::{bold_font, glyph, Pal};
use super::widgets::icon;
use crate::fmt;
use crate::unlock::{self, Item, Status};
use eframe::egui::{self, Color32, RichText, Stroke};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum UnlockMode {
    Unlock,
    ForceDelete,
}

pub enum UnlockOutcome {
    None,
    Close,
    RestartAdmin,
}

#[derive(Clone, Copy, PartialEq)]
enum After {
    JustUnlock,
    Recycle,
    Permanent,
}

enum UMsg {
    Analysed(Vec<Item>),
    Log(String, bool),
    Remaining(Vec<PathBuf>),
    Done { changed: bool, failed: bool },
}

pub struct UnlockView {
    mode: UnlockMode,
    paths: Vec<PathBuf>,
    items: Option<Vec<Item>>,
    after: After,
    force: bool,
    busy: Option<String>,
    log: Vec<(String, bool)>,
    tx: mpsc::Sender<UMsg>,
    rx: mpsc::Receiver<UMsg>,
    ctx: egui::Context,
    offer_reboot: bool,
    changed: bool,
}

impl UnlockView {
    pub fn new(paths: Vec<PathBuf>, mode: UnlockMode, ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut v = Self {
            mode,
            paths,
            items: None,
            after: if mode == UnlockMode::ForceDelete {
                After::Permanent
            } else {
                After::JustUnlock
            },
            force: false,
            busy: None,
            log: Vec::new(),
            tx,
            rx,
            ctx: ctx.clone(),
            offer_reboot: mode == UnlockMode::ForceDelete,
            changed: false,
        };
        v.analyse();
        v
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn mode(&self) -> UnlockMode {
        self.mode
    }

    pub fn add_paths(&mut self, more: Vec<PathBuf>) {
        for p in more {
            if !self.paths.contains(&p) {
                self.paths.push(p);
            }
        }
        if self.busy.is_none() {
            self.analyse();
        }
    }

    pub fn title(&self) -> String {
        match self.mode {
            UnlockMode::Unlock => "Flash Size: Unlock".into(),
            UnlockMode::ForceDelete => "Flash Size: Force delete".into(),
        }
    }

    /// True once if something on disk changed (so the main window rescans).
    pub fn take_changes(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    fn spawn(&mut self, label: &str, job: impl FnOnce(&mpsc::Sender<UMsg>) + Send + 'static) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label.to_string());
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            job(&tx);
            ctx.request_repaint();
        });
    }

    fn analyse(&mut self) {
        let paths = self.paths.clone();
        self.busy = None;
        self.spawn("Checking…", move |tx| {
            let items = unlock::analyse(&paths);
            let _ = tx.send(UMsg::Analysed(items));
        });
    }

    fn reanalyse_after(tx: &mpsc::Sender<UMsg>, paths: &[PathBuf]) {
        let items = unlock::analyse(paths);
        let _ = tx.send(UMsg::Analysed(items));
    }

    fn poll(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                UMsg::Analysed(items) => {
                    self.items = Some(items);
                    self.busy = None;
                }
                UMsg::Log(s, err) => {
                    self.log.push((s, err));
                    if self.log.len() > 50 {
                        self.log.remove(0);
                    }
                }
                UMsg::Remaining(p) => self.paths = p,
                UMsg::Done { changed, failed } => {
                    if changed {
                        self.changed = true;
                    }
                    if failed {
                        self.offer_reboot = true;
                    }
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Pal, allow_force: bool, is_admin: bool) -> UnlockOutcome {
        self.poll();
        let mut out = UnlockOutcome::None;
        if self.busy.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }

        let items: Vec<Item> = self.items.clone().unwrap_or_default();
        let blocked = items
            .iter()
            .filter(|i| matches!(i.status, Status::InUse(_) | Status::Denied { .. } | Status::Other(_)))
            .count();
        let existing: Vec<&Item> = items.iter().filter(|i| !matches!(i.status, Status::Missing)).collect();
        let total: u64 = existing.iter().map(|i| i.size).sum();

        let title = if self.items.is_none() {
            "Checking…".to_string()
        } else if existing.is_empty() {
            "Done. Nothing left to do".to_string()
        } else if blocked == 0 {
            format!(
                "Nothing is stopping {} item{}",
                existing.len(),
                if existing.len() == 1 { "" } else { "s" }
            )
        } else {
            format!(
                "{} item{} can't be changed right now",
                blocked,
                if blocked == 1 { "" } else { "s" }
            )
        };
        ui.label(RichText::new(title).font(bold_font(18.0)));
        ui.label(
            RichText::new("Here's what's stopping them, and how Flash Size can free them up.").color(p.muted),
        );
        ui.add_space(6.0);

        let needs_admin = !is_admin
            && (self.mode == UnlockMode::ForceDelete
                || items.iter().any(|i| matches!(i.status, Status::Denied { .. })));
        if needs_admin {
            egui::Frame::none()
                .fill(if p.dark { Color32::from_rgb(29, 47, 69) } else { Color32::from_rgb(226, 238, 255) })
                .rounding(6.0)
                .inner_margin(egui::Margin::symmetric(10.0, 7.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        icon(ui, glyph::SHIELD, 16.0, p.accent);
                        ui.label("Some fixes need administrator rights.");
                        if ui.button("Restart as administrator").clicked() {
                            out = UnlockOutcome::RestartAdmin;
                        }
                    });
                });
            ui.add_space(6.0);
        }

        let busy = self.busy.is_some();
        let mut todo: Option<Box<dyn FnOnce(&mut UnlockView)>> = None;
        egui::ScrollArea::vertical()
            .max_height(230.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (idx, it) in items.iter().enumerate() {
                    egui::Frame::none()
                        .fill(p.card)
                        .rounding(6.0)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let (g, c, text) = match &it.status {
                                Status::Free => (glyph::CHECK, p.ok, "Nothing is stopping it.".to_string()),
                                Status::InUse(l) if l.is_empty() => (
                                    glyph::LOCK,
                                    p.warn,
                                    "In use by a program Windows won't name (often a service or the system).".into(),
                                ),
                                Status::InUse(l) => (
                                    glyph::LOCK,
                                    p.warn,
                                    format!(
                                        "In use by {}",
                                        l.iter()
                                            .map(|x| x.app.clone())
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    ),
                                ),
                                Status::Denied { owner, readonly } => (
                                    glyph::SHIELD,
                                    p.red,
                                    format!(
                                        "Access denied{}{}.",
                                        owner
                                            .as_ref()
                                            .map(|o| format!(". Owned by {o}"))
                                            .unwrap_or_default(),
                                        if *readonly { ", and marked read-only" } else { "" }
                                    ),
                                ),
                                Status::Missing => (glyph::CHECK, p.muted, "Gone (already deleted).".into()),
                                Status::Other(e) => (glyph::WARNING, p.red, e.clone()),
                            };
                            ui.horizontal(|ui| {
                                icon(ui, g, 18.0, c);
                                ui.vertical(|ui| {
                                    let name = it
                                        .path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_else(|| it.path.display().to_string());
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(name).font(bold_font(13.0)));
                                        ui.label(RichText::new(fmt::size(it.size)).color(p.muted));
                                    });
                                    ui.label(
                                        RichText::new(
                                            it.path.parent().map(|x| x.display().to_string()).unwrap_or_default(),
                                        )
                                        .monospace()
                                        .color(p.muted),
                                    );
                                    ui.label(text);
                                    if let Status::InUse(lockers) = &it.status {
                                        for l in lockers {
                                            ui.horizontal(|ui| {
                                                let exe = std::path::Path::new(&l.exe)
                                                    .file_name()
                                                    .map(|n| n.to_string_lossy().to_string())
                                                    .unwrap_or_default();
                                                ui.label(
                                                    RichText::new(format!("{} ({exe} · PID {})", l.app, l.pid))
                                                        .color(p.muted),
                                                );
                                                if !l.is_service
                                                    && ui
                                                        .add_enabled(!busy, egui::Button::new(format!("Close {}", fmt::short(&l.app, 20))))
                                                        .clicked()
                                                {
                                                    let pid = l.pid;
                                                    todo = Some(Box::new(move |v: &mut UnlockView| {
                                                        let paths = v.paths.clone();
                                                        v.spawn("Asking the app to close…", move |tx| {
                                                            let ok = unlock::close_app(pid);
                                                            let _ = tx.send(UMsg::Log(
                                                                if ok {
                                                                    "Asked the app to close. If it has unsaved work it may ask you first.".into()
                                                                } else {
                                                                    "That app has no window to close. Try End process.".into()
                                                                },
                                                                !ok,
                                                            ));
                                                            std::thread::sleep(Duration::from_millis(2000));
                                                            UnlockView::reanalyse_after(tx, &paths);
                                                        });
                                                    }));
                                                }
                                                if ui
                                                    .add_enabled(!busy, egui::Button::new(RichText::new("End process").color(p.red)))
                                                    .clicked()
                                                {
                                                    let pid = l.pid;
                                                    todo = Some(Box::new(move |v: &mut UnlockView| {
                                                        let paths = v.paths.clone();
                                                        v.spawn("Ending the process…", move |tx| {
                                                            match unlock::end_process(pid) {
                                                                Ok(()) => {
                                                                    let _ = tx.send(UMsg::Log("Process ended.".into(), false));
                                                                }
                                                                Err(e) => {
                                                                    let _ = tx.send(UMsg::Log(e, true));
                                                                }
                                                            }
                                                            std::thread::sleep(Duration::from_millis(500));
                                                            UnlockView::reanalyse_after(tx, &paths);
                                                        });
                                                    }));
                                                }
                                            });
                                        }
                                    }
                                    if let Status::Denied { .. } = &it.status {
                                        if ui
                                            .add_enabled(!busy && is_admin, egui::Button::new("Take ownership"))
                                            .on_disabled_hover_text("Needs administrator")
                                            .clicked()
                                        {
                                            let path = it.path.clone();
                                            let is_dir = it.is_dir;
                                            todo = Some(Box::new(move |v: &mut UnlockView| {
                                                let paths = v.paths.clone();
                                                v.spawn("Taking ownership…", move |tx| {
                                                    match unlock::take_ownership(&path, is_dir) {
                                                        Ok(()) => {
                                                            let _ = tx.send(UMsg::Log("Ownership taken and read-only cleared.".into(), false));
                                                        }
                                                        Err(e) => {
                                                            let _ = tx.send(UMsg::Log(e, true));
                                                        }
                                                    }
                                                    UnlockView::reanalyse_after(tx, &paths);
                                                });
                                            }));
                                        }
                                    }
                                    let _ = idx;
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            });

        ui.add_space(6.0);
        ui.label(RichText::new("After unlocking").font(bold_font(13.0)));
        ui.radio_value(&mut self.after, After::JustUnlock, "Just unlock them");
        ui.radio_value(&mut self.after, After::Recycle, "Unlock and move to the Recycle Bin");
        ui.radio_value(&mut self.after, After::Permanent, "Unlock and delete permanently");
        ui.label(
            RichText::new("If something still won't let go, Flash Size can delete it the next time Windows starts.")
                .color(p.muted)
                .size(11.5),
        );

        if allow_force {
            ui.add_space(4.0);
            egui::Frame::none()
                .fill(if p.dark { Color32::from_rgb(42, 36, 24) } else { Color32::from_rgb(255, 246, 226) })
                .rounding(6.0)
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(140, 110, 40)))
                .inner_margin(egui::Margin::symmetric(10.0, 7.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::CollapsingHeader::new(RichText::new("Advanced").color(p.warn))
                        .id_salt("unlock_advanced")
                        .show(ui, |ui| {
                            ui.checkbox(&mut self.force, RichText::new("Force unlock without closing the app").font(bold_font(12.5)));
                            ui.label(
                                RichText::new(
                                    "Warning: this cuts the file off from the app that's using it. That app may crash or \
                                     lose unsaved work, and the file may be left damaged. Only use it when closing the app doesn't work.",
                                )
                                .color(p.warn),
                            );
                            if !is_admin {
                                ui.label(RichText::new("Works best as administrator.").color(p.muted));
                            }
                        });
                });
        }

        if !self.log.is_empty() {
            ui.add_space(4.0);
            for (s, err) in self.log.iter().rev().take(3) {
                ui.label(RichText::new(s).color(if *err { p.red } else { p.ok }).size(11.5));
            }
        }

        ui.add_space(6.0);
        ui.separator();
        ui.horizontal(|ui| {
            let can_reboot = is_admin && !existing.is_empty() && !busy;
            if self.offer_reboot
                && ui
                    .add_enabled(can_reboot, egui::Button::new("Delete on next restart"))
                    .on_disabled_hover_text("Needs administrator")
                    .clicked()
            {
                let list: Vec<(PathBuf, bool)> = existing.iter().map(|i| (i.path.clone(), i.is_dir)).collect();
                todo = Some(Box::new(move |v: &mut UnlockView| {
                    v.spawn("Scheduling…", move |tx| {
                        let mut n = 0;
                        for (p, d) in &list {
                            match unlock::delete_on_reboot(p, *d) {
                                Ok(c) => n += c,
                                Err(e) => {
                                    let _ = tx.send(UMsg::Log(e, true));
                                }
                            }
                        }
                        let _ = tx.send(UMsg::Log(
                            format!("{n} item(s) will be deleted the next time Windows starts."),
                            false,
                        ));
                        let _ = tx.send(UMsg::Done { changed: false, failed: false });
                        let paths: Vec<PathBuf> = list.iter().map(|x| x.0.clone()).collect();
                        UnlockView::reanalyse_after(tx, &paths);
                    });
                }));
            }
            if let Some(b) = &self.busy {
                ui.spinner();
                ui.label(b);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = match self.after {
                    After::JustUnlock => "Unlock".to_string(),
                    After::Recycle => format!("Unlock and recycle ({})", fmt::size(total)),
                    After::Permanent => format!("Unlock and delete ({})", fmt::size(total)),
                };
                let fill = if self.after == After::Permanent {
                    Color32::from_rgb(196, 66, 58)
                } else {
                    p.accent
                };
                let txt = if self.after == After::Permanent { Color32::WHITE } else { p.on_accent };
                let go = egui::Button::new(RichText::new(label).color(txt)).fill(fill);
                if ui.add_enabled(!busy && !existing.is_empty(), go).clicked() {
                    let list: Vec<Item> = existing.iter().map(|i| (*i).clone()).collect();
                    let after = self.after;
                    let force = self.force && allow_force;
                    todo = Some(Box::new(move |v: &mut UnlockView| {
                        v.spawn("Working…", move |tx| {
                            let mut failed = false;
                            let mut changed = false;
                            let mut remaining = Vec::new();
                            if force {
                                let pids: Vec<u32> = list
                                    .iter()
                                    .flat_map(|i| match &i.status {
                                        Status::InUse(l) => l.iter().map(|x| x.pid).collect::<Vec<_>>(),
                                        _ => Vec::new(),
                                    })
                                    .collect();
                                let targets: Vec<PathBuf> = list.iter().map(|i| i.path.clone()).collect();
                                let n = unlock::force_close_handles(&targets, &pids);
                                let _ = tx.send(UMsg::Log(format!("Force-closed {n} open handle(s)."), n == 0));
                            }
                            for it in &list {
                                if matches!(it.status, Status::Denied { .. }) && is_admin {
                                    if let Err(e) = unlock::take_ownership(&it.path, it.is_dir) {
                                        let _ = tx.send(UMsg::Log(e, true));
                                    }
                                }
                                if after == After::JustUnlock {
                                    remaining.push(it.path.clone());
                                    continue;
                                }
                                match unlock::delete(&it.path, it.is_dir, after == After::Permanent) {
                                    Ok(()) => {
                                        changed = true;
                                        let _ = tx.send(UMsg::Log(format!("Deleted {}", it.path.display()), false));
                                    }
                                    Err(e) => {
                                        failed = true;
                                        remaining.push(it.path.clone());
                                        let _ = tx.send(UMsg::Log(
                                            format!("Couldn't delete {}: {e}", it.path.display()),
                                            true,
                                        ));
                                    }
                                }
                            }
                            let _ = tx.send(UMsg::Remaining(remaining.clone()));
                            let _ = tx.send(UMsg::Done { changed, failed });
                            UnlockView::reanalyse_after(tx, &remaining);
                        });
                    }));
                }
                if ui.button("Close").clicked() {
                    out = UnlockOutcome::Close;
                }
                if ui.add_enabled(!busy, egui::Button::new("Check again")).clicked() {
                    todo = Some(Box::new(|v: &mut UnlockView| v.analyse()));
                }
            });
        });

        if let Some(f) = todo {
            f(self);
        }
        out
    }
}
