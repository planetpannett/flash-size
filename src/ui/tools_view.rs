//! Tool windows that work on a finished scan: duplicate files, empty
//! folders, and saved scans (compare / open / delete).

use super::theme::{bold_font, glyph, Pal};
use super::widgets::icon;
use crate::dupes::{self, Candidate, Group};
use crate::snapshot::Header;
use crate::{fmt, platform};
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::Duration;

pub enum ToolOutcome {
    None,
    Close,
    /// Items were deleted from disk; take them out of the tree.
    Removed { paths: Vec<PathBuf>, freed: u64 },
    Message(String, bool),
    Compare(PathBuf),
    Open(PathBuf),
    SaveNow,
}

enum DMsg {
    Found(Vec<Group>),
    Deleted { ok: Vec<(PathBuf, u64)>, failed: Vec<(PathBuf, String)> },
}

/// Delete `items` in the background and report what happened.
fn delete_in_background(
    items: Vec<(PathBuf, bool, u64)>,
    permanent: bool,
    tx: mpsc::Sender<DMsg>,
    ctx: egui::Context,
) {
    std::thread::spawn(move || {
        let mut ok = Vec::new();
        let mut failed = Vec::new();
        for (p, is_dir, size) in items {
            match crate::unlock::delete(&p, is_dir, permanent) {
                Ok(()) => ok.push((p, size)),
                Err(e) => failed.push((p, e)),
            }
        }
        let _ = tx.send(DMsg::Deleted { ok, failed });
        ctx.request_repaint();
    });
}

fn failed_message(failed: &[(PathBuf, String)]) -> Option<(String, bool)> {
    let (p, e) = failed.first()?;
    Some((
        format!(
            "Couldn't delete {} item(s), e.g. {}: {e}. Try Unlock… from the right-click menu.",
            failed.len(),
            p.display()
        ),
        true,
    ))
}

// ---------- duplicates ----------

pub struct DupesView {
    label: String,
    progress: Arc<dupes::Progress>,
    groups: Option<Vec<Group>>,
    checked: HashSet<(usize, usize)>,
    rows: Vec<(usize, Option<usize>)>,
    busy: Option<String>,
    confirm: bool,
    tx: mpsc::Sender<DMsg>,
    rx: mpsc::Receiver<DMsg>,
    ctx: egui::Context,
    candidates: usize,
}

impl DupesView {
    pub fn new(cands: Vec<Candidate>, label: String, ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let progress = Arc::new(dupes::Progress::default());
        let n = cands.len();
        let (p2, tx2, ctx2) = (progress.clone(), tx.clone(), ctx.clone());
        let _ = std::thread::Builder::new().name("dupes".into()).spawn(move || {
            let found = dupes::find(cands, &p2);
            let _ = tx2.send(DMsg::Found(found));
            ctx2.request_repaint();
        });
        Self {
            label,
            progress,
            groups: None,
            checked: HashSet::new(),
            rows: Vec::new(),
            busy: None,
            confirm: false,
            tx,
            rx,
            ctx: ctx.clone(),
            candidates: n,
        }
    }

    pub fn stop(&self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        if let Some(gs) = &self.groups {
            for (gi, g) in gs.iter().enumerate() {
                self.rows.push((gi, None));
                for fi in 0..g.files.len() {
                    self.rows.push((gi, Some(fi)));
                }
            }
        }
    }

    /// Tick every copy except the newest (or oldest) in each group.
    fn select_all_but(&mut self, keep_newest: bool) {
        self.checked.clear();
        if let Some(gs) = &self.groups {
            for (gi, g) in gs.iter().enumerate() {
                let keep = if keep_newest {
                    (0..g.files.len()).max_by_key(|&i| g.files[i].modified)
                } else {
                    (0..g.files.len()).min_by_key(|&i| g.files[i].modified)
                };
                for fi in 0..g.files.len() {
                    if Some(fi) != keep {
                        self.checked.insert((gi, fi));
                    }
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Pal) -> ToolOutcome {
        let mut out = ToolOutcome::None;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                DMsg::Found(g) => {
                    self.groups = Some(g);
                    self.rebuild_rows();
                }
                DMsg::Deleted { ok, failed } => {
                    self.busy = None;
                    let gone: HashSet<&PathBuf> = ok.iter().map(|(p, _)| p).collect();
                    if let Some(gs) = self.groups.as_mut() {
                        for g in gs.iter_mut() {
                            g.files.retain(|c| !gone.contains(&c.path));
                        }
                        gs.retain(|g| g.files.len() > 1);
                    }
                    self.checked.clear();
                    self.rebuild_rows();
                    let freed = ok.iter().map(|(_, s)| *s).sum();
                    if let Some(m) = failed_message(&failed) {
                        out = ToolOutcome::Message(m.0, m.1);
                    }
                    if !ok.is_empty() {
                        out = ToolOutcome::Removed {
                            paths: ok.into_iter().map(|(p, _)| p).collect(),
                            freed,
                        };
                    }
                }
            }
        }
        let running = self.groups.is_none();
        if running || self.busy.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }

        let wasted: u64 = self.groups.as_ref().map(|g| g.iter().map(|g| g.wasted()).sum()).unwrap_or(0);
        let (sel_n, sel_bytes) = {
            let gs = self.groups.as_deref().unwrap_or(&[]);
            let n = self.checked.len();
            let b: u64 = self.checked.iter().map(|&(g, _)| gs.get(g).map(|g| g.size).unwrap_or(0)).sum();
            (n, b)
        };

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Duplicate files").font(bold_font(20.0)));
                ui.label(RichText::new(format!("Files with the same contents in {}", self.label)).color(p.muted));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Can be freed").color(p.muted).size(11.5));
                    ui.label(RichText::new(fmt::size(wasted)).font(bold_font(22.0)).color(p.ok));
                });
            });
        });
        ui.add_space(4.0);

        if running {
            let pr = &self.progress;
            let stage = pr.stage.load(Ordering::Relaxed);
            let (done, total) = (pr.done.load(Ordering::Relaxed), pr.total.load(Ordering::Relaxed));
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match stage {
                    0 => format!("Grouping {} files by size…", fmt::count(self.candidates as u64)),
                    1 => "Quick check of files with the same size…".to_string(),
                    _ => format!("Comparing contents · {} read", fmt::size(pr.bytes.load(Ordering::Relaxed))),
                });
                if ui.button("Stop").clicked() {
                    self.stop();
                }
            });
            if total > 0 {
                ui.add(
                    egui::ProgressBar::new(done as f32 / total as f32)
                        .desired_width(ui.available_width().min(500.0))
                        .text(format!("{} of {}", fmt::count(done), fmt::count(total))),
                );
            }
            return out;
        }

        let n_groups = self.groups.as_ref().map(|g| g.len()).unwrap_or(0);
        if n_groups == 0 {
            ui.add_space(20.0);
            ui.label(RichText::new("No duplicate files found.").color(p.muted));
            ui.add_space(8.0);
            if ui.button("Close").clicked() {
                out = ToolOutcome::Close;
            }
            return out;
        }

        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} sets of duplicates", fmt::count(n_groups as u64))).color(p.muted));
            ui.separator();
            if ui.button("Select all but the newest").clicked() {
                self.select_all_but(true);
            }
            if ui.button("Select all but the oldest").clicked() {
                self.select_all_but(false);
            }
            if ui.button("Clear selection").clicked() {
                self.checked.clear();
            }
        });
        ui.add_space(2.0);

        let rh = 24.0;
        let footer = 44.0;
        let groups = self.groups.clone().unwrap_or_default();
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - footer).max(120.0))
            .auto_shrink([false, false])
            .show_rows(ui, rh, self.rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for i in range {
                    let (gi, fi) = self.rows[i];
                    let g = &groups[gi];
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), rh), Sense::click());
                    match fi {
                        None => {
                            ui.painter().rect_filled(r.shrink2(egui::vec2(0.0, 1.0)), 4.0, p.card);
                            ui.painter().text(
                                egui::pos2(r.left() + 8.0, r.center().y),
                                Align2::LEFT_CENTER,
                                format!(
                                    "{} copies · {} each · {} wasted",
                                    g.files.len(),
                                    fmt::size(g.size),
                                    fmt::size(g.wasted())
                                ),
                                bold_font(12.5),
                                p.text,
                            );
                        }
                        Some(fi) => {
                            let c = &g.files[fi];
                            let on = self.checked.contains(&(gi, fi));
                            if resp.hovered() {
                                ui.painter().rect_filled(r, 0.0, p.hover);
                            }
                            // checkbox
                            let bx = egui::Rect::from_center_size(egui::pos2(r.left() + 18.0, r.center().y), egui::vec2(14.0, 14.0));
                            ui.painter().rect(
                                bx,
                                3.0,
                                if on { p.accent } else { Color32::TRANSPARENT },
                                Stroke::new(1.0_f32, if on { p.accent } else { p.muted }),
                            );
                            if on {
                                ui.painter().text(bx.center(), Align2::CENTER_CENTER, glyph::CHECK, super::theme::icon_font(10.0), p.on_accent);
                            }
                            let name = c.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let folder = c.path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                            let name_galley = ui.painter().layout_no_wrap(name, FontId::proportional(12.5), p.text);
                            let nw = name_galley.size().x;
                            ui.painter().galley(egui::pos2(r.left() + 34.0, r.center().y - name_galley.size().y / 2.0), name_galley, p.text);
                            let date_w = 120.0;
                            let room = (r.width() - 34.0 - nw - 16.0 - date_w).max(0.0);
                            let chars = (room / 6.5) as usize;
                            ui.painter().text(
                                egui::pos2(r.left() + 34.0 + nw + 12.0, r.center().y),
                                Align2::LEFT_CENTER,
                                fmt::short(&folder, chars.max(4)),
                                FontId::proportional(11.5),
                                p.muted,
                            );
                            ui.painter().text(
                                egui::pos2(r.right() - 8.0, r.center().y),
                                Align2::RIGHT_CENTER,
                                fmt::date(c.modified),
                                FontId::proportional(11.5),
                                p.muted,
                            );
                            if resp.double_clicked() {
                                platform::reveal(&c.path);
                            } else if resp.clicked() {
                                if on {
                                    self.checked.remove(&(gi, fi));
                                } else {
                                    self.checked.insert((gi, fi));
                                }
                                self.confirm = false;
                            }
                            resp.on_hover_text(format!("{}\nClick to tick · double-click to show in Explorer", c.path.display()));
                        }
                    }
                }
            });

        ui.separator();
        ui.horizontal(|ui| {
            if let Some(b) = &self.busy {
                ui.spinner();
                ui.label(b);
            } else {
                ui.label(format!("Selected: {} files · {}", fmt::count(sel_n as u64), fmt::size(sel_bytes)));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    out = ToolOutcome::Close;
                }
                let can = self.busy.is_none() && sel_n > 0;
                let all_of_group = {
                    let mut per: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
                    for &(g, _) in &self.checked {
                        *per.entry(g).or_default() += 1;
                    }
                    per.iter().any(|(g, n)| groups.get(*g).map(|x| x.files.len() == *n).unwrap_or(false))
                };
                let perm_label = if self.confirm { "Click again to delete permanently" } else { "Delete permanently…" };
                let perm = ui.add_enabled(can, egui::Button::new(RichText::new(perm_label).color(p.red)));
                let rec = ui.add_enabled(
                    can,
                    egui::Button::new(RichText::new(format!("Move {} to Recycle Bin", fmt::size(sel_bytes))).color(p.on_accent))
                        .fill(p.accent),
                );
                let mut go: Option<bool> = None;
                if rec.clicked() {
                    go = Some(false);
                }
                if perm.clicked() {
                    if self.confirm {
                        go = Some(true);
                    } else {
                        self.confirm = true;
                    }
                }
                if let Some(permanent) = go {
                    if all_of_group {
                        out = ToolOutcome::Message("Every copy in a set is ticked. Keep at least one copy of each file.".into(), true);
                    } else {
                        let items: Vec<(PathBuf, bool, u64)> = self
                            .checked
                            .iter()
                            .filter_map(|&(g, f)| groups.get(g).and_then(|g| g.files.get(f)).map(|c| (c.path.clone(), false, c.size)))
                            .collect();
                        self.busy = Some(format!("Deleting {} files…", items.len()));
                        self.confirm = false;
                        delete_in_background(items, permanent, self.tx.clone(), self.ctx.clone());
                    }
                }
            });
        });
        out
    }
}

// ---------- empty folders ----------

pub struct EmptyView {
    label: String,
    items: Vec<(PathBuf, u64)>,
    checked: HashSet<usize>,
    busy: Option<String>,
    tx: mpsc::Sender<DMsg>,
    rx: mpsc::Receiver<DMsg>,
    ctx: egui::Context,
}

impl EmptyView {
    /// `items`: each empty folder and how many (also empty) folders it holds.
    pub fn new(items: Vec<(PathBuf, u64)>, label: String, ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            label,
            items,
            checked: HashSet::new(),
            busy: None,
            tx,
            rx,
            ctx: ctx.clone(),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Pal) -> ToolOutcome {
        let mut out = ToolOutcome::None;
        while let Ok(m) = self.rx.try_recv() {
            if let DMsg::Deleted { ok, failed } = m {
                self.busy = None;
                let gone: HashSet<&PathBuf> = ok.iter().map(|(p, _)| p).collect();
                self.items.retain(|(p, _)| !gone.contains(p));
                self.checked.clear();
                if let Some(m) = failed_message(&failed) {
                    out = ToolOutcome::Message(m.0, m.1);
                }
                if !ok.is_empty() {
                    out = ToolOutcome::Removed {
                        paths: ok.into_iter().map(|(p, _)| p).collect(),
                        freed: 0,
                    };
                }
            }
        }
        if self.busy.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        ui.label(RichText::new("Empty folders").font(bold_font(20.0)));
        ui.label(
            RichText::new(format!(
                "Folders in {} with no files in them (folders inside them are empty too).",
                self.label
            ))
            .color(p.muted),
        );
        ui.horizontal(|ui| {
            icon(ui, glyph::WARNING, 13.0, p.warn);
            ui.label(
                RichText::new("Some programs expect their empty folders to exist. Only remove ones you recognise.")
                    .color(p.muted),
            );
        });
        ui.add_space(4.0);
        if self.items.is_empty() {
            ui.add_space(16.0);
            ui.label(RichText::new("No empty folders found.").color(p.muted));
            ui.add_space(8.0);
            if ui.button("Close").clicked() {
                out = ToolOutcome::Close;
            }
            return out;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} folders", fmt::count(self.items.len() as u64))).color(p.muted));
            ui.separator();
            if ui.button("Select all").clicked() {
                self.checked = (0..self.items.len()).collect();
            }
            if ui.button("Clear selection").clicked() {
                self.checked.clear();
            }
        });
        let rh = 22.0;
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - 44.0).max(120.0))
            .auto_shrink([false, false])
            .show_rows(ui, rh, self.items.len(), |ui, range| {
                for i in range {
                    let (path, inner) = &self.items[i];
                    ui.horizontal(|ui| {
                        let mut on = self.checked.contains(&i);
                        if ui.checkbox(&mut on, "").changed() {
                            if on {
                                self.checked.insert(i);
                            } else {
                                self.checked.remove(&i);
                            }
                        }
                        icon(ui, glyph::FOLDER, 13.0, p.folder);
                        let r = ui.add(egui::Label::new(path.display().to_string()).sense(Sense::click()).truncate());
                        if *inner > 0 {
                            ui.label(RichText::new(format!("+{} empty inside", fmt::count(*inner))).color(p.muted).size(11.0));
                        }
                        if r.on_hover_text("Double-click to show in Explorer").double_clicked() {
                            platform::reveal(path);
                        }
                    });
                }
            });
        ui.separator();
        ui.horizontal(|ui| {
            if let Some(b) = &self.busy {
                ui.spinner();
                ui.label(b);
            } else {
                ui.label(format!("Selected: {}", fmt::count(self.checked.len() as u64)));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    out = ToolOutcome::Close;
                }
                let go = egui::Button::new(RichText::new("Move to Recycle Bin").color(p.on_accent)).fill(p.accent);
                if ui.add_enabled(self.busy.is_none() && !self.checked.is_empty(), go).clicked() {
                    let items: Vec<(PathBuf, bool, u64)> = self
                        .checked
                        .iter()
                        .filter_map(|&i| self.items.get(i).map(|(p, _)| (p.clone(), true, 0)))
                        .collect();
                    self.busy = Some(format!("Removing {} folders…", items.len()));
                    delete_in_background(items, false, self.tx.clone(), self.ctx.clone());
                }
            });
        });
        out
    }
}

// ---------- saved scans ----------

pub struct ScansView {
    key: String,
    label: String,
    mine: Vec<Header>,
    others: Vec<Header>,
    has_tree: bool,
    confirm_delete: Option<PathBuf>,
}

impl ScansView {
    pub fn new(key: Option<String>, label: String, has_tree: bool) -> Self {
        let mut v = Self {
            key: key.unwrap_or_default(),
            label,
            mine: Vec::new(),
            others: Vec::new(),
            has_tree,
            confirm_delete: None,
        };
        v.refresh();
        v
    }

    pub fn refresh(&mut self) {
        let all = crate::snapshot::list_all();
        let (mine, others): (Vec<Header>, Vec<Header>) = all.into_iter().partition(|h| h.key == self.key);
        self.mine = mine;
        self.others = others;
    }

    fn row(&mut self, ui: &mut egui::Ui, p: &Pal, h: &Header, can_compare: bool, out: &mut ToolOutcome) {
        egui::Frame::none()
            .fill(p.card)
            .rounding(6.0)
            .stroke(Stroke::new(1.0_f32, p.border))
            .inner_margin(egui::Margin::symmetric(10.0, 6.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    icon(ui, glyph::HISTORY, 15.0, p.accent);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(fmt::date(h.created)).font(bold_font(13.0)));
                        let what = if h.roots.is_empty() {
                            h.root_path.display().to_string()
                        } else {
                            h.label.clone()
                        };
                        ui.label(
                            RichText::new(format!(
                                "{what} · {} · {} files",
                                fmt::size(h.size),
                                fmt::count(h.files)
                            ))
                            .color(p.muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirm = self.confirm_delete.as_ref() == Some(&h.file);
                        let del = ui.add(egui::Button::new(
                            RichText::new(if confirm { "Click again to delete" } else { "Delete" }).color(p.red),
                        ));
                        if del.clicked() {
                            if confirm {
                                let _ = std::fs::remove_file(&h.file);
                                self.confirm_delete = None;
                                self.refresh();
                            } else {
                                self.confirm_delete = Some(h.file.clone());
                            }
                        }
                        if ui.button("Open").on_hover_text("Show this saved scan").clicked() {
                            *out = ToolOutcome::Open(h.file.clone());
                        }
                        if can_compare {
                            let b = egui::Button::new(RichText::new("Compare").color(p.on_accent)).fill(p.accent);
                            if ui.add(b).on_hover_text("See what grew and shrank since then").clicked() {
                                *out = ToolOutcome::Compare(h.file.clone());
                            }
                        }
                    });
                });
            });
        ui.add_space(4.0);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Pal) -> ToolOutcome {
        let mut out = ToolOutcome::None;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Saved scans").font(bold_font(20.0)));
                ui.label(
                    RichText::new("Compare the current scan with an earlier one, or open an old scan.").color(p.muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(self.has_tree, egui::Button::new("Save this scan now")).clicked() {
                    out = ToolOutcome::SaveNow;
                }
            });
        });
        ui.add_space(6.0);
        let mine = self.mine.clone();
        let others = self.others.clone();
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - 40.0).max(120.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.has_tree {
                    ui.label(RichText::new(format!("Earlier scans of {}", self.label)).font(bold_font(13.5)));
                    ui.add_space(2.0);
                    if mine.is_empty() {
                        ui.label(
                            RichText::new("None yet. Scans are saved when they finish (see Options › Scanning).")
                                .color(p.muted),
                        );
                    }
                    for h in &mine {
                        self.row(ui, p, h, true, &mut out);
                    }
                    ui.add_space(8.0);
                }
                if !others.is_empty() {
                    ui.label(RichText::new("Other saved scans").font(bold_font(13.5)));
                    ui.add_space(2.0);
                    for h in &others {
                        self.row(ui, p, h, false, &mut out);
                    }
                }
            });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::snapshot::dir().display().to_string()).color(p.muted).size(11.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    out = ToolOutcome::Close;
                }
            });
        });
        out
    }
}
