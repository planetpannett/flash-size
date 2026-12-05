//! Colours, fonts and text sizes for the light and dark themes.

use eframe::egui::{self, Color32, FontFamily, FontId, Stroke};

pub const ICONS: &str = "icons";
pub const BOLD: &str = "bold";

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS.into()))
}

pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

/// Segoe Fluent Icons / Segoe MDL2 Assets glyphs used around the app.
pub mod glyph {
    pub const FOLDER: char = '\u{E8B7}';
    pub const FOLDER_OPEN: char = '\u{E838}';
    pub const PAGE: char = '\u{E7C3}';
    pub const DRIVE: char = '\u{EDA2}';
    pub const STOP: char = '\u{E71A}';
    pub const REFRESH: char = '\u{E72C}';
    pub const CANCEL: char = '\u{E711}';
    pub const PLAY: char = '\u{E768}';
    pub const SORT: char = '\u{E8CB}';
    pub const PIE: char = '\u{EB05}';
    pub const LIST: char = '\u{E8FD}';
    pub const DOCUMENT: char = '\u{E8A5}';
    pub const CALENDAR: char = '\u{E787}';
    pub const UP: char = '\u{E74A}';
    pub const BACK: char = '\u{E72B}';
    pub const FORWARD: char = '\u{E72A}';
    pub const EXPAND: char = '\u{E70D}';
    pub const COLLAPSE: char = '\u{E70E}';
    pub const CHEVRON_RIGHT: char = '\u{E76C}';
    pub const EXPORT: char = '\u{EDE1}';
    pub const COPY: char = '\u{E8C8}';
    pub const SEARCH: char = '\u{E721}';
    pub const FILTER: char = '\u{E71C}';
    pub const SETTINGS: char = '\u{E713}';
    pub const DELETE: char = '\u{E74D}';
    pub const APPS: char = '\u{E71D}';
    pub const MAP_DRIVE: char = '\u{E8CE}';
    pub const SHIELD: char = '\u{EA18}';
    pub const CMD: char = '\u{E756}';
    pub const HELP: char = '\u{E897}';
    pub const INFO: char = '\u{E946}';
    pub const KEYBOARD: char = '\u{E765}';
    pub const LOCK: char = '\u{E72E}';
    pub const UNLOCK: char = '\u{E785}';
    pub const OPEN: char = '\u{E8E5}';
    pub const CHECK: char = '\u{E73E}';
    pub const WARNING: char = '\u{E7BA}';
    pub const BROOM: char = '\u{E74D}';
    pub const HISTORY: char = '\u{E81C}';
    pub const COMPARE: char = '\u{E8AB}';
    pub const MOVE: char = '\u{E8DE}';
    pub const GLOBE: char = '\u{E774}';
    pub const TABLE: char = '\u{E80A}';
    pub const PERSON: char = '\u{E77B}';
    pub const EYE: char = '\u{E7B3}';
}

#[derive(Clone, Copy)]
pub struct Pal {
    pub dark: bool,
    pub bg: Color32,
    pub panel: Color32,
    pub ribbon: Color32,
    pub tabbar: Color32,
    pub header: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub folder: Color32,
    pub file: Color32,
    pub sys: Color32,
    pub red: Color32,
    pub warn: Color32,
    pub ok: Color32,
    pub sel: Color32,
    pub hover: Color32,
    pub track: Color32,
    pub bar: Color32,
    pub card: Color32,
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

pub fn palette(dark: bool, accent: [u8; 3]) -> Pal {
    let a = rgb(accent);
    // Pick dark or light text on the accent colour for contrast.
    let lum = 0.299 * accent[0] as f32 + 0.587 * accent[1] as f32 + 0.114 * accent[2] as f32;
    let on_accent = if lum > 150.0 {
        Color32::from_rgb(13, 15, 19)
    } else {
        Color32::WHITE
    };
    if dark {
        Pal {
            dark,
            bg: Color32::from_rgb(30, 30, 30),
            panel: Color32::from_rgb(30, 30, 30),
            ribbon: Color32::from_rgb(43, 43, 43),
            tabbar: Color32::from_rgb(20, 20, 20),
            header: Color32::from_rgb(43, 43, 43),
            border: Color32::from_rgb(58, 58, 58),
            text: Color32::from_rgb(228, 228, 228),
            muted: Color32::from_rgb(168, 168, 168),
            accent: a,
            on_accent,
            folder: Color32::from_rgb(242, 192, 72),
            file: Color32::from_rgb(200, 205, 212),
            sys: Color32::from_rgb(143, 176, 232),
            red: Color32::from_rgb(255, 128, 118),
            warn: Color32::from_rgb(245, 196, 106),
            ok: Color32::from_rgb(61, 220, 151),
            sel: Color32::from_rgb(47, 74, 112),
            hover: Color32::from_rgb(58, 58, 58),
            track: Color32::from_rgb(58, 58, 58),
            bar: Color32::from_rgba_unmultiplied(accent[0], accent[1], accent[2], 70),
            card: Color32::from_rgb(38, 41, 48),
        }
    } else {
        Pal {
            dark,
            bg: Color32::from_rgb(255, 255, 255),
            panel: Color32::from_rgb(255, 255, 255),
            ribbon: Color32::from_rgb(245, 246, 248),
            tabbar: Color32::from_rgb(232, 234, 238),
            header: Color32::from_rgb(240, 241, 244),
            border: Color32::from_rgb(214, 218, 224),
            text: Color32::from_rgb(28, 30, 33),
            muted: Color32::from_rgb(92, 98, 108),
            accent: a,
            on_accent,
            folder: Color32::from_rgb(222, 166, 36),
            file: Color32::from_rgb(120, 128, 140),
            sys: Color32::from_rgb(38, 92, 190),
            red: Color32::from_rgb(196, 43, 28),
            warn: Color32::from_rgb(166, 104, 0),
            ok: Color32::from_rgb(16, 124, 65),
            sel: Color32::from_rgb(204, 228, 255),
            hover: Color32::from_rgb(229, 236, 245),
            track: Color32::from_rgb(226, 229, 234),
            bar: Color32::from_rgba_unmultiplied(accent[0], accent[1], accent[2], 60),
            card: Color32::from_rgb(246, 247, 249),
        }
    }
}

/// Load Windows' own fonts: Segoe UI for text, Segoe UI Bold, Consolas for
/// paths and Segoe Fluent Icons (or MDL2 Assets) for icons. egui's built-in
/// fonts stay as fallbacks, so nothing breaks if a file is missing.
pub fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let fdir = std::path::Path::new(&dir).join("Fonts");
    let mut load = |key: &str, files: &[&str]| -> bool {
        for f in files {
            if let Ok(bytes) = std::fs::read(fdir.join(f)) {
                fonts
                    .font_data
                    .insert(key.to_owned(), egui::FontData::from_owned(bytes));
                return true;
            }
        }
        false
    };
    let has_segoe = load("segoe", &["segoeui.ttf"]);
    let has_bold = load("segoe-bold", &["segoeuib.ttf"]);
    let has_mono = load("consolas", &["consola.ttf"]);
    let has_icons = load("seicons", &["SegoeIcons.ttf", "segmdl2.ttf"]);

    if has_segoe {
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe".into());
    }
    if has_mono {
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "consolas".into());
    }
    let prop = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut bold = prop.clone();
    if has_bold {
        bold.insert(0, "segoe-bold".into());
    }
    fonts.families.insert(FontFamily::Name(BOLD.into()), bold);
    let mut icons = prop;
    if has_icons {
        icons.insert(0, "seicons".into());
    }
    fonts.families.insert(FontFamily::Name(ICONS.into()), icons);
    ctx.set_fonts(fonts);
}

/// Row height for lists and the folder tree.
pub fn row_h(compact: bool) -> f32 {
    if compact {
        22.0
    } else {
        26.0
    }
}

pub fn apply(ctx: &egui::Context, p: &Pal, compact: bool, animations: bool) {
    let mut v = if p.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = p.panel;
    v.window_fill = if p.dark {
        Color32::from_rgb(36, 38, 43)
    } else {
        Color32::WHITE
    };
    v.extreme_bg_color = if p.dark {
        Color32::from_rgb(24, 24, 24)
    } else {
        Color32::WHITE
    };
    v.faint_bg_color = if p.dark {
        Color32::from_rgb(36, 36, 36)
    } else {
        Color32::from_rgb(247, 248, 250)
    };
    v.selection.bg_fill = p.sel;
    v.selection.stroke = Stroke::new(1.0_f32, p.accent);
    v.hyperlink_color = p.accent;
    v.window_rounding = egui::Rounding::same(8.0);
    v.menu_rounding = egui::Rounding::same(6.0);
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.noninteractive.fg_stroke.color = p.text;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.inactive.fg_stroke.color = p.text;
    v.widgets.hovered.fg_stroke.color = p.text;
    v.widgets.active.fg_stroke.color = p.text;
    v.widgets.hovered.weak_bg_fill = p.hover;
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.rounding = egui::Rounding::same(4.0);
    }
    ctx.set_visuals(v);

    let (body, small, head, mono) = if compact {
        (12.5, 11.0, 18.0, 12.0)
    } else {
        (14.0, 12.0, 20.0, 13.0)
    };
    ctx.style_mut(|s| {
        use egui::TextStyle;
        s.interaction.selectable_labels = false;
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(small)),
            (TextStyle::Body, FontId::proportional(body)),
            (TextStyle::Button, FontId::proportional(body)),
            (TextStyle::Heading, FontId::proportional(head)),
            (TextStyle::Monospace, FontId::monospace(mono)),
        ]
        .into();
        s.spacing.interact_size.y = if compact { 22.0 } else { 26.0 };
        s.spacing.button_padding = egui::vec2(8.0, if compact { 2.0 } else { 4.0 });
        s.spacing.item_spacing = egui::vec2(6.0, if compact { 3.0 } else { 5.0 });
        s.animation_time = if animations { 0.083 } else { 0.0 };
    });
}

/// Colour for a file category in the treemap and legends.
pub fn category_colour(cat: &str) -> Color32 {
    match cat {
        "Video" => Color32::from_rgb(232, 147, 90),
        "Images" => Color32::from_rgb(79, 211, 154),
        "Audio" => Color32::from_rgb(90, 200, 220),
        "Archives" => Color32::from_rgb(239, 122, 168),
        "Disk images" => Color32::from_rgb(214, 104, 150),
        "Programs" => Color32::from_rgb(90, 169, 240),
        "Documents" => Color32::from_rgb(242, 195, 78),
        _ => Color32::from_rgb(130, 138, 150),
    }
}

/// Colour by folder depth (treemap "Folder level" mode).
pub fn depth_colour(d: u8) -> Color32 {
    const C: [Color32; 6] = [
        Color32::from_rgb(90, 169, 240),
        Color32::from_rgb(169, 139, 240),
        Color32::from_rgb(79, 211, 154),
        Color32::from_rgb(242, 195, 78),
        Color32::from_rgb(232, 147, 90),
        Color32::from_rgb(239, 122, 168),
    ];
    C[d as usize % C.len()]
}
