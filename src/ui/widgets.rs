//! Small custom widgets: ribbon buttons and groups, switches and bars.

use super::theme::{icon_font, Pal};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Response, Sense, Stroke, Ui};

fn text_width(ui: &Ui, s: &str, font: &FontId) -> f32 {
    ui.fonts(|f| f.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE).size().x)
}

/// Split a label over two lines if it's wider than `max`.
fn split_label(ui: &Ui, label: &str, font: &FontId, max: f32) -> Vec<String> {
    if text_width(ui, label, font) <= max || !label.contains(' ') {
        return vec![label.to_string()];
    }
    let words: Vec<&str> = label.split(' ').collect();
    let mut best = (f32::MAX, 1usize);
    for i in 1..words.len() {
        let a = words[..i].join(" ");
        let b = words[i..].join(" ");
        let w = text_width(ui, &a, font).max(text_width(ui, &b, font));
        if w < best.0 {
            best = (w, i);
        }
    }
    vec![words[..best.1].join(" "), words[best.1..].join(" ")]
}

/// Large ribbon button: icon on top, label underneath.
pub fn big_button(
    ui: &mut Ui,
    p: &Pal,
    glyph: char,
    colour: Color32,
    label: &str,
    enabled: bool,
    active: bool,
) -> Response {
    let font = FontId::proportional(11.5);
    let lines = split_label(ui, label, &font, 70.0);
    let tw = lines
        .iter()
        .map(|l| text_width(ui, l, &font))
        .fold(0.0f32, f32::max);
    let w = (tw + 12.0).max(46.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 64.0), sense);
    let painter = ui.painter();
    if active {
        painter.rect(rect, 3.0, p.sel, Stroke::new(1.0_f32, p.accent));
    } else if enabled && resp.hovered() {
        painter.rect_filled(rect, 3.0, p.hover);
    }
    let ic = if enabled { colour } else { p.muted.gamma_multiply(0.6) };
    let tc = if enabled { p.text } else { p.muted };
    painter.text(
        pos2(rect.center().x, rect.top() + 5.0),
        Align2::CENTER_TOP,
        glyph.to_string(),
        icon_font(24.0),
        ic,
    );
    let mut y = rect.top() + 35.0;
    for l in &lines {
        painter.text(pos2(rect.center().x, y), Align2::CENTER_TOP, l, font.clone(), tc);
        y += 13.0;
    }
    resp
}

/// Small ribbon button: icon and label on one line.
pub fn small_button(
    ui: &mut Ui,
    p: &Pal,
    glyph: char,
    colour: Color32,
    label: &str,
    enabled: bool,
    active: bool,
) -> Response {
    let font = FontId::proportional(12.0);
    let w = text_width(ui, label, &font) + 32.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 21.0), sense);
    let painter = ui.painter();
    if active {
        painter.rect(rect, 3.0, p.sel, Stroke::new(1.0_f32, p.accent));
    } else if enabled && resp.hovered() {
        painter.rect_filled(rect, 3.0, p.hover);
    }
    let ic = if enabled { colour } else { p.muted.gamma_multiply(0.6) };
    let tc = if enabled { p.text } else { p.muted };
    painter.text(
        pos2(rect.left() + 13.0, rect.center().y),
        Align2::CENTER_CENTER,
        glyph.to_string(),
        icon_font(14.0),
        ic,
    );
    painter.text(
        pos2(rect.left() + 26.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        tc,
    );
    resp
}

/// Text-only small button (for the unit choices).
pub fn text_button(ui: &mut Ui, p: &Pal, label: &str, active: bool) -> Response {
    let font = egui::FontId::new(12.0, egui::FontFamily::Name(super::theme::BOLD.into()));
    let w = text_width(ui, label, &font) + 12.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w.max(26.0), 20.0), Sense::click());
    let painter = ui.painter();
    if active {
        painter.rect(rect, 3.0, p.sel, Stroke::new(1.0_f32, p.accent));
    } else if resp.hovered() {
        painter.rect_filled(rect, 3.0, p.hover);
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, label, font, p.accent);
    resp
}

/// A captioned group of ribbon buttons, with a divider after it.
pub fn group(ui: &mut Ui, p: &Pal, title: &str, add: impl FnOnce(&mut Ui)) {
    let resp = ui
        .vertical(|ui| {
            ui.add_space(3.0);
            let inner = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    add(ui);
                })
                .response;
            let used = inner.rect.height();
            if used < 66.0 {
                ui.add_space(66.0 - used);
            }
            let tw = text_width(ui, title, &FontId::proportional(11.0));
            let w = inner.rect.width().max(tw + 8.0);
            let (r, _) = ui.allocate_exact_size(vec2(w, 15.0), Sense::hover());
            ui.painter().text(
                r.center(),
                Align2::CENTER_CENTER,
                title,
                FontId::proportional(11.0),
                p.muted,
            );
        })
        .response;
    ui.add_space(5.0);
    let x = resp.rect.right() + 3.0;
    ui.painter()
        .vline(x, resp.rect.y_range(), Stroke::new(1.0_f32, p.border));
    ui.add_space(5.0);
}

/// On/off switch.
pub fn toggle(ui: &mut Ui, p: &Pal, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(36.0, 18.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let painter = ui.painter();
    let (fill, stroke) = if *on {
        (p.accent, p.accent)
    } else {
        (Color32::TRANSPARENT, p.muted)
    };
    painter.rect(rect, 9.0, fill, Stroke::new(1.0_f32, stroke));
    let x = egui::lerp((rect.left() + 9.0)..=(rect.right() - 9.0), t);
    painter.circle_filled(
        pos2(x, rect.center().y),
        5.0,
        if *on { p.on_accent } else { p.muted },
    );
    resp
}

/// Boxed percentage bar with the value written inside (TreeSize style).
pub fn pct_bar(ui: &mut Ui, p: &Pal, frac: f32, fill: Color32, w: f32) {
    let frac = frac.clamp(0.0, 1.0);
    let h = 15.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 1.0, p.track);
    let mut f = rect;
    f.set_width(rect.width() * frac);
    if f.width() > 0.5 {
        painter.rect_filled(f, 1.0, fill);
    }
    painter.rect_stroke(rect, 1.0, Stroke::new(1.0_f32, p.border));
    let txt_col = if p.dark || frac > 0.5 {
        Color32::WHITE
    } else {
        p.text
    };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        format!("{:.1} %", frac * 100.0),
        FontId::proportional(11.0),
        txt_col,
    );
}

/// Icon as a label.
pub fn icon(ui: &mut Ui, glyph: char, size: f32, colour: Color32) -> Response {
    ui.label(
        egui::RichText::new(glyph.to_string())
            .font(icon_font(size))
            .color(colour),
    )
}

/// The app's own title bar, used instead of the Windows one: logo, title,
/// and minimise / maximise / close. Drag to move, double-click to maximise.
pub fn title_bar(
    ctx: &egui::Context,
    p: &Pal,
    title: &str,
    logo: Option<&egui::TextureHandle>,
    can_maximise: bool,
) {
    use egui::ViewportCommand as Cmd;
    let maximised = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    egui::TopBottomPanel::top("title_bar")
        .exact_height(32.0)
        .show_separator_line(false)
        .frame(egui::Frame::none().fill(p.tabbar))
        .show(ctx, |ui| {
            let full = ui.max_rect();
            let bw = 46.0;
            let close = egui::Rect::from_min_size(pos2(full.right() - bw, full.top()), vec2(bw, full.height()));
            let max_r = close.translate(vec2(-bw, 0.0));
            let min_r = if can_maximise {
                max_r.translate(vec2(-bw, 0.0))
            } else {
                max_r
            };

            // Everything left of the buttons moves the window.
            let drag = egui::Rect::from_min_max(full.min, pos2(min_r.left(), full.bottom()));
            let d = ui.interact(drag, egui::Id::new("title_drag"), Sense::click_and_drag());
            if d.double_clicked() && can_maximise {
                ctx.send_viewport_cmd(Cmd::Maximized(!maximised));
            } else if d.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(Cmd::StartDrag);
            }

            let painter = ui.painter();
            let mut x = full.left() + 10.0;
            if let Some(t) = logo {
                let r = egui::Rect::from_min_size(pos2(x, full.center().y - 9.0), vec2(18.0, 18.0));
                painter.image(
                    t.id(),
                    r,
                    egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                x += 28.0;
            }
            painter.text(
                pos2(x, full.center().y),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(12.5),
                p.text,
            );

            let button = |r: egui::Rect, g: char, id: &str, is_close: bool| -> bool {
                let resp = ui.interact(r, egui::Id::new(id), Sense::click());
                let hovered = resp.hovered();
                if hovered {
                    let bg = if is_close {
                        Color32::from_rgb(196, 43, 28)
                    } else {
                        p.hover
                    };
                    ui.painter().rect_filled(r, 0.0, bg);
                }
                let col = if hovered && is_close { Color32::WHITE } else { p.text };
                ui.painter().text(r.center(), Align2::CENTER_CENTER, g.to_string(), icon_font(10.0), col);
                resp.clicked()
            };
            if button(min_r, '\u{E921}', "title_min", false) {
                ctx.send_viewport_cmd(Cmd::Minimized(true));
            }
            if can_maximise {
                let g = if maximised { '\u{E923}' } else { '\u{E922}' };
                if button(max_r, g, "title_max", false) {
                    ctx.send_viewport_cmd(Cmd::Maximized(!maximised));
                }
            }
            if button(close, '\u{E8BB}', "title_close", true) {
                ctx.send_viewport_cmd(Cmd::Close);
            }
        });
}

/// Resize from the window edges (the window has no Windows frame), and draw
/// a thin border around it.
pub fn window_frame(ctx: &egui::Context, p: &Pal) {
    use egui::viewport::ResizeDirection as D;
    let rect = ctx.screen_rect();
    let maximised = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    if !maximised {
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("window_border")))
            .rect_stroke(rect.shrink(0.5), 0.0, Stroke::new(1.0_f32, p.border));
        if let Some(pt) = ctx.input(|i| i.pointer.hover_pos()) {
            let m = 5.0;
            let (l, r, t, b) = (
                pt.x < rect.left() + m,
                pt.x > rect.right() - m,
                pt.y < rect.top() + m,
                pt.y > rect.bottom() - m,
            );
            let dir = match (l, r, t, b) {
                (true, _, true, _) => Some(D::NorthWest),
                (_, true, true, _) => Some(D::NorthEast),
                (true, _, _, true) => Some(D::SouthWest),
                (_, true, _, true) => Some(D::SouthEast),
                (true, _, _, _) => Some(D::West),
                (_, true, _, _) => Some(D::East),
                (_, _, true, _) => Some(D::North),
                (_, _, _, true) => Some(D::South),
                _ => None,
            };
            if let Some(d) = dir {
                let icon = match d {
                    D::West | D::East => egui::CursorIcon::ResizeHorizontal,
                    D::North | D::South => egui::CursorIcon::ResizeVertical,
                    D::NorthWest | D::SouthEast => egui::CursorIcon::ResizeNwSe,
                    D::NorthEast | D::SouthWest => egui::CursorIcon::ResizeNeSw,
                };
                ctx.set_cursor_icon(icon);
                if ctx.input(|i| i.pointer.primary_pressed()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
                }
            }
        }
    }
}

/// The app logo as a texture (for the title bar).
pub fn logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let rgba = include_bytes!("../../assets/icon_128.rgba");
    if rgba.len() != 128 * 128 * 4 {
        return None;
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([128, 128], rgba);
    Some(ctx.load_texture("app_logo", img, Default::default()))
}
