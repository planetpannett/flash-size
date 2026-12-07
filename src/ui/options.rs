//! File › Options: Appearance, Visual effects, Right-click menu, Startup,
//! Scanning.

use super::theme::{bold_font, glyph, icon_font, Pal};
use super::widgets::{icon, toggle};
use crate::settings::{Settings, StartAction, ThemeMode};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, RichText, Sense, Stroke};

pub enum OptionsOutcome {
    None,
    Cancel,
    Apply(Settings),
    Ok(Settings),
}

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Appearance,
    Effects,
    Context,
    Startup,
    Scanning,
}

const SECTIONS: [(Section, char, &str, &str); 5] = [
    (Section::Appearance, glyph::SETTINGS, "Appearance", "theme dark light auto accent colour color compact row text size"),
    (Section::Effects, glyph::INFO, "Visual effects", "bold size bars blue compressed system red long paths tooltips animations"),
    (Section::Context, glyph::LIST, "Right-click menu", "context menu explorer scan unlock force delete folders drives advanced handles"),
    (Section::Startup, glyph::PLAY, "Startup", "start administrator admin last folders scan on start"),
    (Section::Scanning, glyph::DRIVE, "Scanning", "fast ntfs mft live results skip exclude folders node_modules top files"),
];

pub struct OptionsView {
    draft: Settings,
    section: Section,
    search: String,
    new_exclude: String,
    new_start: String,
    registered: bool,
}

const ACCENTS: [(&str, [u8; 3]); 6] = [
    ("Blue", [0x4d, 0xa3, 0xff]),
    ("Green", [0x19, 0xb5, 0x4a]),
    ("Orange", [0xf5, 0xa5, 0x24]),
    ("Purple", [0xa7, 0x7b, 0xf3]),
    ("Pink", [0xef, 0x5f, 0xa7]),
    ("Teal", [0x2a, 0xb7, 0xb0]),
];

fn card<R>(ui: &mut egui::Ui, p: &Pal, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none()
        .fill(p.card)
        .rounding(6.0)
        .stroke(Stroke::new(1.0_f32, p.border))
        .inner_margin(egui::Margin::symmetric(12.0, 7.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn switch_row(ui: &mut egui::Ui, p: &Pal, title: &str, desc: &str, on: &mut bool) {
    card(ui, p, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                toggle(ui, p, on);
                ui.label(RichText::new(if *on { "On" } else { "Off" }).color(p.muted).size(11.5));
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.label(RichText::new(title).font(bold_font(13.0)));
                    ui.label(RichText::new(desc).color(p.muted).size(12.0));
                });
            });
        });
    });
    ui.add_space(4.0);
}

fn heading(ui: &mut egui::Ui, p: &Pal, title: &str, sub: &str) {
    ui.label(RichText::new(title).font(bold_font(20.0)));
    ui.label(RichText::new(sub).color(p.muted));
    ui.add_space(8.0);
}

impl OptionsView {
    pub fn new(s: Settings) -> Self {
        Self {
            draft: s,
            section: Section::Appearance,
            search: String::new(),
            new_exclude: String::new(),
            new_start: String::new(),
            registered: crate::shell::is_registered(),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, p: &Pal) -> OptionsOutcome {
        let mut out = OptionsOutcome::None;
        let mut open = true;
        egui::Window::new("Options")
            .id(egui::Id::new("options_window"))
            .collapsible(false)
            .resizable(false)
            .fixed_size([840.0, 640.0])
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(200.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text("Find an option")
                                .desired_width(196.0),
                        );
                        ui.add_space(8.0);
                        let q = self.search.trim().to_lowercase();
                        let mut first_match = None;
                        for (sec, g, label, keys) in SECTIONS {
                            if !q.is_empty() && !keys.contains(&q) && !label.to_lowercase().contains(&q) {
                                continue;
                            }
                            if first_match.is_none() {
                                first_match = Some(sec);
                            }
                            let on = self.section == sec;
                            let (r, resp) = ui.allocate_exact_size(vec2(196.0, 34.0), Sense::click());
                            if on {
                                ui.painter().rect_filled(r, 5.0, p.sel);
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_size(r.min + vec2(0.0, 8.0), vec2(3.0, 18.0)),
                                    2.0,
                                    p.accent,
                                );
                            } else if resp.hovered() {
                                ui.painter().rect_filled(r, 5.0, p.hover);
                            }
                            ui.painter().text(
                                pos2(r.left() + 20.0, r.center().y),
                                Align2::CENTER_CENTER,
                                g.to_string(),
                                icon_font(14.0),
                                p.text,
                            );
                            ui.painter().text(
                                pos2(r.left() + 36.0, r.center().y),
                                Align2::LEFT_CENTER,
                                label,
                                FontId::proportional(13.0),
                                p.text,
                            );
                            if resp.clicked() {
                                self.section = sec;
                            }
                        }
                        if let Some(m) = first_match {
                            if !q.is_empty() && !SECTIONS.iter().any(|s| s.0 == self.section && (s.3.contains(&q) || s.2.to_lowercase().contains(&q))) {
                                self.section = m;
                            }
                        }
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_width(600.0);
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .max_height(548.0)
                            .show(ui, |ui| match self.section {
                                Section::Appearance => self.appearance(ui, p),
                                Section::Effects => self.effects(ui, p),
                                Section::Context => self.context(ui, p),
                                Section::Startup => self.startup(ui, p),
                                Section::Scanning => self.scanning(ui, p),
                            });
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Restore defaults").clicked() {
                        let last = self.draft.last_paths.clone();
                        self.draft = Settings::default();
                        self.draft.last_paths = last;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("  Apply  ").clicked() {
                            out = OptionsOutcome::Apply(self.draft.clone());
                            self.registered = crate::shell::is_registered()
                                || self.draft.ctx_folders
                                || self.draft.ctx_drives
                                || self.draft.ctx_background
                                || self.draft.ctx_unlock
                                || self.draft.ctx_force;
                        }
                        if ui.button("  Cancel  ").clicked() {
                            out = OptionsOutcome::Cancel;
                        }
                        let ok = egui::Button::new(RichText::new("    OK    ").color(p.on_accent)).fill(p.accent);
                        if ui.add(ok).clicked() {
                            out = OptionsOutcome::Ok(self.draft.clone());
                        }
                    });
                });
            });
        if !open {
            out = OptionsOutcome::Cancel;
        }
        out
    }

    fn appearance(&mut self, ui: &mut egui::Ui, p: &Pal) {
        heading(ui, p, "Appearance", "Choose how Flash Size looks.");
        card(ui, p, |ui| {
            ui.label(RichText::new("Theme").font(bold_font(13.0)));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (mode, label, desc) in [
                    (ThemeMode::Auto, "Auto", "Follow Windows (default)"),
                    (ThemeMode::Light, "Light", "Always light"),
                    (ThemeMode::Dark, "Dark", "Always dark"),
                ] {
                    let on = self.draft.theme == mode;
                    let (r, resp) = ui.allocate_exact_size(vec2(178.0, 150.0), Sense::click());
                    let painter = ui.painter();
                    painter.rect(
                        r,
                        8.0,
                        if p.dark { Color32::from_rgb(31, 33, 38) } else { Color32::WHITE },
                        Stroke::new(2.0_f32, if on { p.accent } else { p.border }),
                    );
                    let prev = egui::Rect::from_min_size(r.min + vec2(8.0, 8.0), vec2(r.width() - 16.0, 86.0));
                    let (lbg, dbg) = (Color32::from_rgb(244, 245, 247), Color32::from_rgb(30, 31, 35));
                    match mode {
                        ThemeMode::Auto => {
                            let (a, b) = prev.split_left_right_at_fraction(0.5);
                            painter.rect_filled(a, 4.0, lbg);
                            painter.rect_filled(b, 4.0, dbg);
                        }
                        ThemeMode::Light => {
                            painter.rect_filled(prev, 4.0, lbg);
                        }
                        ThemeMode::Dark => {
                            painter.rect_filled(prev, 4.0, dbg);
                        }
                    }
                    let bar = egui::Rect::from_min_size(prev.min + vec2(10.0, 12.0), vec2(prev.width() * 0.6, 6.0));
                    painter.rect_filled(bar, 3.0, p.accent);
                    for i in 0..3 {
                        let l = egui::Rect::from_min_size(
                            prev.min + vec2(10.0, 28.0 + i as f32 * 14.0),
                            vec2(prev.width() * (0.75 - i as f32 * 0.15), 5.0),
                        );
                        painter.rect_filled(l, 2.0, Color32::from_gray(140));
                    }
                    let c = pos2(r.left() + 18.0, r.top() + 112.0);
                    painter.circle_stroke(c, 7.0, Stroke::new(2.0_f32, if on { p.accent } else { p.muted }));
                    if on {
                        painter.circle_filled(c, 3.5, p.accent);
                    }
                    painter.text(pos2(r.left() + 32.0, c.y), Align2::LEFT_CENTER, label, bold_font(13.0), p.text);
                    painter.text(
                        pos2(r.left() + 12.0, r.top() + 134.0),
                        Align2::LEFT_CENTER,
                        desc,
                        FontId::proportional(11.5),
                        p.muted,
                    );
                    if resp.clicked() {
                        self.draft.theme = mode;
                    }
                    ui.add_space(6.0);
                }
            });
        });
        ui.add_space(4.0);
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Accent colour").font(bold_font(13.0)));
                    ui.label(RichText::new("Used for size bars, selection and buttons.").color(p.muted));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (name, c) in ACCENTS.iter().rev() {
                        let (r, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
                        let col = Color32::from_rgb(c[0], c[1], c[2]);
                        ui.painter().circle_filled(r.center(), 12.0, col);
                        if self.draft.accent == *c {
                            ui.painter().circle_stroke(r.center(), 13.5, Stroke::new(2.0_f32, p.text));
                        }
                        if resp.on_hover_text(*name).clicked() {
                            self.draft.accent = *c;
                        }
                    }
                });
            });
        });
        ui.add_space(4.0);
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Text and row size").font(bold_font(13.0)));
                    ui.label(RichText::new("Compact fits more rows on screen.").color(p.muted));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.selectable_value(&mut self.draft.compact, false, "Comfortable");
                    ui.selectable_value(&mut self.draft.compact, true, "Compact");
                });
            });
        });
    }

    fn effects(&mut self, ui: &mut egui::Ui, p: &Pal) {
        heading(ui, p, "Visual effects", "Highlights that make big or unusual items stand out.");
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Show items in bold when they're larger than").font(bold_font(13.0)));
                    ui.label(RichText::new("Set to 0 to turn this off.").color(p.muted));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label("% of the scanned folder");
                    let mut txt = format!("{}", self.draft.bold_threshold);
                    if ui
                        .add(egui::TextEdit::singleline(&mut txt).desired_width(44.0))
                        .changed()
                    {
                        if let Ok(v) = txt.trim().parse::<f32>() {
                            self.draft.bold_threshold = v.clamp(0.0, 100.0);
                        }
                    }
                });
            });
        });
        ui.add_space(4.0);
        let d = &mut self.draft;
        switch_row(ui, p, "Size bars in the folder tree", "A shaded bar behind each size, showing its share of the parent folder.", &mut d.tree_bars);
        switch_row(ui, p, "Show system folders in blue", "Windows, $Recycle.Bin and other protected folders.", &mut d.system_blue);
        switch_row(ui, p, "Show compressed items in blue", "Files and folders using NTFS compression.", &mut d.compressed_blue);
        switch_row(ui, p, "Show paths over 260 characters in red", "Long paths can break some older programs and backups.", &mut d.long_paths_red);
        switch_row(ui, p, "Show detailed tooltips", "Hover over a folder to see its path, sizes, file count and date.", &mut d.tooltips);
        switch_row(ui, p, "Smooth animations", "Fade and slide when menus and panels open.", &mut d.animations);
    }

    fn context(&mut self, ui: &mut egui::Ui, p: &Pal) {
        heading(ui, p, "Right-click menu", "Choose what Flash Size adds to the File Explorer right-click menu.");
        let any = self.draft.ctx_folders
            || self.draft.ctx_drives
            || self.draft.ctx_background
            || self.draft.ctx_unlock
            || self.draft.ctx_force;
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                let (g, c) = if self.registered { (glyph::CHECK, p.ok) } else { (glyph::INFO, p.muted) };
                icon(ui, g, 18.0, c);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if any {
                        if ui.button(RichText::new("Remove all").color(p.red)).clicked() {
                            let d = &mut self.draft;
                            d.ctx_folders = false;
                            d.ctx_drives = false;
                            d.ctx_background = false;
                            d.ctx_unlock = false;
                            d.ctx_force = false;
                        }
                    } else if ui.button("Add all").clicked() {
                        let d = &mut self.draft;
                        d.ctx_folders = true;
                        d.ctx_drives = true;
                        d.ctx_background = true;
                        d.ctx_unlock = true;
                        d.ctx_force = true;
                    }
                    ui.add_space(8.0);
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        ui.label(
                            RichText::new(if self.registered {
                                "Added to the right-click menu"
                            } else {
                                "Not in the right-click menu"
                            })
                            .font(bold_font(13.0)),
                        );
                        ui.label(
                            RichText::new("Saved when you press Apply or OK. Only your Windows account is affected.")
                                .color(p.muted),
                        );
                    });
                });
            });
        });
        ui.add_space(4.0);
        let d = &mut self.draft;
        switch_row(ui, p, "Folders: Scan with Flash Size", "Right-click any folder.", &mut d.ctx_folders);
        switch_row(ui, p, "Drives: Scan with Flash Size", "Right-click a drive in This PC.", &mut d.ctx_drives);
        switch_row(ui, p, "Empty space inside a folder", "Right-click the background of an open folder to scan it.", &mut d.ctx_background);
        switch_row(ui, p, "Files and folders: Unlock…", "Shows which app is locking an item and frees it.", &mut d.ctx_unlock);
        switch_row(ui, p, "Files and folders: Force delete…", "Takes ownership and deletes as administrator. Windows asks for permission.", &mut d.ctx_force);
        ui.label(
            RichText::new("On Windows 11 these appear under \"Show more options\" (or Shift+right-click).")
                .color(p.muted)
                .size(11.5),
        );
        ui.add_space(8.0);
        egui::Frame::none()
            .fill(if p.dark { Color32::from_rgb(42, 36, 24) } else { Color32::from_rgb(255, 246, 226) })
            .rounding(6.0)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(140, 110, 40)))
            .inner_margin(egui::Margin::symmetric(12.0, 9.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    icon(ui, glyph::WARNING, 18.0, p.warn);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        toggle(ui, p, &mut d.force_handles);
                        ui.add_space(8.0);
                        ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                            ui.label(RichText::new("Advanced: force unlock").font(bold_font(13.0)).color(p.warn));
                            ui.label(
                                RichText::new(
                                    "Shows a Force unlock option that frees a file without closing the app using it. \
                                     That app may crash or lose unsaved work, and the file can be left damaged.",
                                )
                                .color(p.text),
                            );
                        });
                    });
                });
            });
    }

    fn startup(&mut self, ui: &mut egui::Ui, p: &Pal) {
        heading(ui, p, "Startup", "What happens when Flash Size opens.");
        let d = &mut self.draft;
        switch_row(
            ui,
            p,
            "Always start as administrator",
            "Includes protected folders and turns on fast NTFS scanning. Windows asks for permission each time.",
            &mut d.always_admin,
        );
        switch_row(
            ui,
            p,
            "Check for updates when Flash Size starts",
            "Asks GitHub for the latest release and shows a link in the status bar if there's a newer version. Help › Check for updates checks any time.",
            &mut d.check_updates,
        );
        card(ui, p, |ui| {
            ui.label(RichText::new("When Flash Size starts without a folder").font(bold_font(13.0)));
            ui.radio_value(&mut d.start_action, StartAction::Nothing, "Do nothing");
            ui.radio_value(&mut d.start_action, StartAction::LastPaths, "Scan the same folder as last time");
            ui.radio_value(&mut d.start_action, StartAction::Fixed, "Always scan this folder:");
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                let mut remove = None;
                ui.vertical(|ui| {
                    for (i, s) in d.start_paths.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(s).monospace());
                            if ui.small_button("Remove").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_start)
                                .hint_text("C:\\ or D:\\Media")
                                .desired_width(260.0),
                        );
                        if ui.button("Browse…").clicked() {
                            if let Some(f) = rfd::FileDialog::new().pick_folder() {
                                self.new_start = f.display().to_string();
                            }
                        }
                        if ui.button("Add").clicked() && !self.new_start.trim().is_empty() {
                            d.start_paths = vec![self.new_start.trim().to_string()];
                            self.new_start.clear();
                        }
                    });
                });
                if let Some(i) = remove {
                    d.start_paths.remove(i);
                }
            });
        });
    }

    fn scanning(&mut self, ui: &mut egui::Ui, p: &Pal) {
        heading(ui, p, "Scanning", "Speed and what gets included.");
        let d = &mut self.draft;
        switch_row(
            ui,
            p,
            "Fast NTFS scanning",
            "When running as administrator, whole-drive scans read the drive's file table directly. Much faster on full drives.",
            &mut d.fast_ntfs,
        );
        switch_row(
            ui,
            p,
            "Show results while scanning",
            "The tree fills in as each top-level folder finishes. Turn off to wait for the full result.",
            &mut d.live_results,
        );
        switch_row(
            ui,
            p,
            "Group drives on the same storage",
            "Drive letters that point at the same volume (for example several mapped shares of one storage pool) show as one row in the drive list.",
            &mut d.group_pools,
        );
        switch_row(
            ui,
            p,
            "Hide drives with no disk",
            "Leave out empty card readers, disconnected network drives and other drive letters that report no size.",
            &mut d.hide_no_media,
        );
        switch_row(
            ui,
            p,
            "Keep results up to date",
            "After a scan, watch the folder and update sizes as files are added, changed or deleted, without rescanning.",
            &mut d.watch_changes,
        );
        switch_row(
            ui,
            p,
            "Count hard-linked files once",
            "A file with several names (common in C:\\Windows) is only counted the first time. Slower without fast NTFS mode; fast NTFS mode always does this.",
            &mut d.hardlinks_once,
        );
        switch_row(
            ui,
            p,
            "Save each scan",
            "Keep a copy of finished scans so you can compare with them later (Scan › Compare with earlier).",
            &mut d.save_scans,
        );
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Saved scans to keep for each folder").font(bold_font(13.0)));
                ui.add(egui::DragValue::new(&mut d.keep_scans).range(1..=50));
            });
        });
        ui.add_space(4.0);
        switch_row(
            ui,
            p,
            "Show the last scan straight away",
            "When Flash Size opens on a folder scanned before, show that scan at once and refresh it in the background.",
            &mut d.instant_reopen,
        );
        card(ui, p, |ui| {
            ui.label(RichText::new("Skip these folders").font(bold_font(13.0)));
            ui.label(
                RichText::new("Folder names (wildcards allowed) or full paths. Skipped folders aren't counted.")
                    .color(p.muted),
            );
            ui.add_space(4.0);
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                for (i, e) in d.excludes.iter().enumerate() {
                    let r = ui.add(egui::Button::new(RichText::new(format!("{e}  ✕")).monospace()).rounding(10.0));
                    if r.on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                }
            });
            if let Some(i) = remove {
                d.excludes.remove(i);
            }
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.new_exclude)
                        .hint_text("e.g. node_modules or D:\\Backups")
                        .desired_width(300.0),
                );
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Add").clicked() || enter) && !self.new_exclude.trim().is_empty() {
                    d.excludes.push(self.new_exclude.trim().to_string());
                    self.new_exclude.clear();
                }
            });
        });
        ui.add_space(4.0);
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Top files list").font(bold_font(13.0)));
                    ui.label(RichText::new("How many files the Top files tab shows.").color(p.muted));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label("files");
                    let mut txt = d.top_files.to_string();
                    if ui
                        .add(egui::TextEdit::singleline(&mut txt).desired_width(60.0))
                        .changed()
                    {
                        if let Ok(v) = txt.trim().parse::<usize>() {
                            d.top_files = v.clamp(10, 10_000);
                        }
                    }
                });
            });
        });
    }
}
