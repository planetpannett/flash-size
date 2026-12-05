//! Cleanup suggestions window.

use super::theme::{bold_font, glyph, Pal};
use super::widgets::icon;
use crate::cleanup::{self, Kind, Suggestion};
use crate::fmt;
use eframe::egui::{self, Color32, RichText, Stroke};
use std::collections::HashSet;
use std::sync::mpsc;
use std::time::Duration;

pub enum CleanupOutcome {
    None,
    Close,
    RunAsAdmin,
    Cleaned(u64),
    EmptyFolders,
    Duplicates,
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Safe,
    Review,
}

enum CMsg {
    Found(Vec<Suggestion>),
    Progress(String),
    Cleaned(u64),
}

pub struct CleanupView {
    items: Option<Vec<Suggestion>>,
    checked: HashSet<&'static str>,
    filter: Filter,
    busy: Option<String>,
    tx: mpsc::Sender<CMsg>,
    rx: mpsc::Receiver<CMsg>,
    ctx: egui::Context,
    last_freed: Option<u64>,
    is_admin: bool,
}

impl CleanupView {
    pub fn new(is_admin: bool, ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut v = Self {
            items: None,
            checked: HashSet::new(),
            filter: Filter::All,
            busy: None,
            tx,
            rx,
            ctx: ctx.clone(),
            last_freed: None,
            is_admin,
        };
        v.find();
        v
    }

    fn find(&mut self) {
        self.busy = Some("Looking for things to clean…".into());
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let admin = self.is_admin;
        std::thread::spawn(move || {
            let found = cleanup::find(admin);
            let _ = tx.send(CMsg::Found(found));
            ctx.request_repaint();
        });
    }

    fn clean(&mut self, list: Vec<Suggestion>) {
        self.busy = Some("Cleaning…".into());
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let mut freed = 0u64;
            for s in &list {
                let _ = tx.send(CMsg::Progress(format!("Cleaning {}…", s.name)));
                ctx.request_repaint();
                freed += cleanup::clean(s);
            }
            let _ = tx.send(CMsg::Cleaned(freed));
            ctx.request_repaint();
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Pal, is_admin: bool) -> CleanupOutcome {
        let mut out = CleanupOutcome::None;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                CMsg::Found(items) => {
                    self.checked = items
                        .iter()
                        .filter(|s| s.kind == Kind::Safe && (!s.needs_admin || is_admin) && s.size > 0)
                        .map(|s| s.id)
                        .collect();
                    self.items = Some(items);
                    self.busy = None;
                }
                CMsg::Progress(s) => self.busy = Some(s),
                CMsg::Cleaned(f) => {
                    self.last_freed = Some(f);
                    out = CleanupOutcome::Cleaned(f);
                    self.find();
                }
            }
        }
        if self.busy.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }

        let items = self.items.clone().unwrap_or_default();
        let selected: u64 = items
            .iter()
            .filter(|s| self.checked.contains(s.id))
            .map(|s| s.size)
            .sum();

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Free up space").font(bold_font(20.0)));
                ui.label(
                    RichText::new("Items marked Safe can be cleared without affecting your own files.").color(p.muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Selected").color(p.muted).size(11.5));
                    ui.label(RichText::new(fmt::size(selected)).font(bold_font(22.0)).color(p.ok));
                });
            });
        });
        ui.add_space(6.0);
        let n_all = items.len();
        let n_safe = items.iter().filter(|s| s.kind == Kind::Safe).count();
        let n_review = n_all - n_safe;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.filter, Filter::All, format!("All · {n_all}"));
            ui.selectable_value(&mut self.filter, Filter::Safe, format!("Safe · {n_safe}"));
            ui.selectable_value(&mut self.filter, Filter::Review, format!("Review first · {n_review}"));
        });
        ui.add_space(4.0);

        if !is_admin && items.iter().any(|s| s.needs_admin) {
            ui.horizontal(|ui| {
                icon(ui, glyph::SHIELD, 14.0, p.accent);
                ui.label(RichText::new("Some items need administrator to measure and clean.").color(p.muted));
                if ui.link("Run as admin").clicked() {
                    out = CleanupOutcome::RunAsAdmin;
                }
            });
        }

        let max = items.iter().map(|s| s.size).max().unwrap_or(1).max(1);
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - 60.0).max(120.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.items.is_none() {
                    ui.spinner();
                }
                for s in items.iter().filter(|s| match self.filter {
                    Filter::All => true,
                    Filter::Safe => s.kind == Kind::Safe,
                    Filter::Review => s.kind == Kind::Review,
                }) {
                    let locked = s.needs_admin && !is_admin;
                    egui::Frame::none()
                        .fill(p.card)
                        .rounding(6.0)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .inner_margin(egui::Margin::symmetric(10.0, 7.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let mut on = self.checked.contains(s.id);
                                if ui.add_enabled(!locked && s.size > 0, egui::Checkbox::without_text(&mut on)).changed() {
                                    if on {
                                        self.checked.insert(s.id);
                                    } else {
                                        self.checked.remove(s.id);
                                    }
                                }
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(s.name).font(bold_font(13.0)));
                                        let (t, bg, fg) = match s.kind {
                                            Kind::Safe => (
                                                "Safe",
                                                if p.dark { Color32::from_rgb(28, 58, 42) } else { Color32::from_rgb(220, 245, 230) },
                                                p.ok,
                                            ),
                                            Kind::Review => (
                                                "Review first",
                                                if p.dark { Color32::from_rgb(61, 48, 24) } else { Color32::from_rgb(255, 240, 210) },
                                                p.warn,
                                            ),
                                        };
                                        egui::Frame::none()
                                            .fill(bg)
                                            .rounding(9.0)
                                            .inner_margin(egui::Margin::symmetric(7.0, 1.0))
                                            .show(ui, |ui| {
                                                ui.label(RichText::new(t).color(fg).size(11.0));
                                            });
                                        if locked {
                                            icon(ui, glyph::SHIELD, 12.0, p.accent);
                                            ui.label(RichText::new("Needs admin").color(p.muted).size(11.0));
                                        }
                                    });
                                    ui.label(RichText::new(&s.desc).color(p.muted));
                                });
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(if locked && s.size == 0 {
                                                "—".to_string()
                                            } else {
                                                fmt::size(s.size)
                                            })
                                            .font(bold_font(13.0)),
                                        );
                                        let (r, _) = ui.allocate_exact_size(egui::vec2(110.0, 4.0), egui::Sense::hover());
                                        ui.painter().rect_filled(r, 2.0, p.track);
                                        let mut f = r;
                                        f.set_width(r.width() * (s.size as f32 / max as f32).max(0.02));
                                        ui.painter().rect_filled(f, 2.0, p.accent);
                                    });
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
                if self.items.as_ref().map(|i| i.is_empty()).unwrap_or(false) {
                    ui.label(RichText::new("Nothing to clean right now.").color(p.muted));
                }
            });

        ui.separator();
        ui.horizontal(|ui| {
            if let Some(b) = &self.busy {
                ui.spinner();
                ui.label(b);
            } else if let Some(f) = self.last_freed {
                ui.label(RichText::new(format!("Freed {}", fmt::size(f))).color(p.ok));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let go = egui::Button::new(
                    RichText::new(format!("Clean {}", fmt::size(selected))).color(p.on_accent),
                )
                .fill(p.accent);
                if ui
                    .add_enabled(self.busy.is_none() && selected > 0, go)
                    .clicked()
                {
                    let list: Vec<Suggestion> = items
                        .iter()
                        .filter(|s| self.checked.contains(s.id))
                        .cloned()
                        .collect();
                    self.clean(list);
                }
                if ui.button("Close").clicked() {
                    out = CleanupOutcome::Close;
                }
                if ui.add_enabled(self.busy.is_none(), egui::Button::new("Check again")).clicked() {
                    self.find();
                }
                if ui.button("Empty folders…").on_hover_text("Find empty folders in the current scan").clicked() {
                    out = CleanupOutcome::EmptyFolders;
                }
                if ui.button("Duplicate files…").on_hover_text("Find duplicate files in the current scan").clicked() {
                    out = CleanupOutcome::Duplicates;
                }
            });
        });
        out
    }
}
