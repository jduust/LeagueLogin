//! Reusable widgets for the League Login look. All of them expose proper
//! accessible names (screen readers + the UI test driver).

use egui::{
    Align, Color32, CornerRadius, FontId, Frame, Id, Layout, Margin, Response, RichText, Role,
    Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, vec2,
};

use crate::icons::{self, Icon};
use crate::theme::*;

/// Round icon button (hover/press background, tooltip, accessible name).
pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
    let t = ui
        .ctx()
        .animate_bool_with_time(resp.id, resp.hovered(), 0.1);
    if t > 0.0 {
        let bg = if resp.is_pointer_button_down_on() {
            BG_PRESS
        } else {
            BG_HOVER
        };
        ui.painter().rect_filled(
            rect,
            CornerRadius::same((size / 2.0) as u8),
            bg.gamma_multiply(t),
        );
    }
    let c = if resp.hovered() { TEXT } else { color };
    icons::paint(ui.painter(), rect.shrink(size * 0.22), icon, c);
    resp.on_hover_text(name)
}

/// Titlebar button: square, red hover for close.
pub fn chrome_button(ui: &mut Ui, icon: Icon, name: &str, danger: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 32.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let t = ui
        .ctx()
        .animate_bool_with_time(resp.id, resp.hovered(), 0.08);
    if t > 0.0 {
        let bg = if danger { DANGER } else { BG_HOVER };
        ui.painter().rect_filled(rect, 4.0, bg.gamma_multiply(t));
    }
    let c = if resp.hovered() { TEXT } else { MUTED };
    icons::paint(ui.painter(), rect.shrink2(vec2(13.0, 9.0)), icon, c);
    resp
}

pub enum Kind {
    Primary,
    Secondary,
    Danger,
    Ghost,
    DangerGhost,
}

/// Text button with optional leading icon.
pub fn button(ui: &mut Ui, kind: Kind, icon: Option<Icon>, text: &str) -> Response {
    let font = FontId::new(13.5, semibold());
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, TEXT);
    let icon_w = if icon.is_some() { 22.0 } else { 0.0 };
    let size = vec2((galley.size().x + icon_w + 28.0).max(84.0), 36.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), text));
    let enabled = ui.is_enabled();
    let hover = ui
        .ctx()
        .animate_bool_with_time(resp.id, resp.hovered() && enabled, 0.1);
    let (bg, fg, stroke) = match kind {
        Kind::Primary => (
            ACCENT.lerp_to_gamma(ACCENT_HOVER, hover),
            BG_DEEP,
            Stroke::NONE,
        ),
        Kind::Secondary => (
            BG_ELEV.lerp_to_gamma(BG_HOVER, hover),
            TEXT,
            Stroke::new(1.0, LINE),
        ),
        Kind::Danger => (
            DANGER.lerp_to_gamma(DANGER_HOVER, hover),
            TEXT,
            Stroke::NONE,
        ),
        Kind::DangerGhost => (
            Color32::TRANSPARENT.lerp_to_gamma(BG_HOVER, hover),
            DANGER_HOVER,
            Stroke::NONE,
        ),
        Kind::Ghost => (
            Color32::TRANSPARENT.lerp_to_gamma(BG_HOVER, hover),
            ACCENT,
            Stroke::NONE,
        ),
    };
    let (bg, fg) = if enabled {
        (bg, fg)
    } else {
        (bg.gamma_multiply(0.4), fg.gamma_multiply(0.6))
    };
    let rect = if resp.is_pointer_button_down_on() {
        rect.shrink(0.5)
    } else {
        rect
    };
    ui.painter().rect(rect, 8.0, bg, stroke, StrokeKind::Inside);
    let total = galley.size().x + icon_w;
    let mut x = rect.center().x - total / 2.0;
    if let Some(i) = icon {
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(egui::pos2(x + 8.0, rect.center().y), Vec2::splat(18.0)),
            i,
            fg,
        );
        x += icon_w;
    }
    ui.painter().galley_with_override_text_color(
        egui::pos2(x, rect.center().y - galley.size().y / 2.0),
        galley,
        fg,
    );
    resp
}

/// iOS-style switch. Returns the response; `on` is flipped on click.
pub fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let size = vec2(40.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, name));
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let enabled = ui.is_enabled();
    let track = LINE.lerp_to_gamma(ACCENT, t);
    let track = if enabled {
        track
    } else {
        track.gamma_multiply(0.45)
    };
    ui.painter().rect_filled(rect, 11.0, track);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    let knob = if enabled { Color32::WHITE } else { MUTED };
    ui.painter()
        .circle_filled(egui::pos2(x, rect.center().y), 8.0, knob);
    resp
}

/// A settings row: title + description on the left, switch on the right.
/// The whole row is clickable.
pub fn setting_row(ui: &mut Ui, on: &mut bool, title: &str, desc: &str) -> bool {
    let before = *on;
    let row = ui.horizontal(|ui| {
        ui.set_min_height(44.0);
        // Text wraps short of the switch (toggle 40 px + gap).
        let text_w = (ui.available_width() - 56.0).max(80.0);
        ui.vertical(|ui| {
            ui.set_max_width(text_w);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add_space(4.0);
            let col = if ui.is_enabled() { TEXT } else { MUTED };
            ui.add(egui::Label::new(RichText::new(title).size(13.5).color(col)).wrap());
            if !desc.is_empty() {
                ui.add(egui::Label::new(RichText::new(desc).size(11.5).color(MUTED)).wrap());
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            toggle(ui, on, title);
        });
    });
    if ui.is_enabled() && row.response.interact(Sense::click()).clicked() && *on == before {
        *on = !*on;
    }
    *on != before
}

pub struct Field<'a> {
    pub label: &'a str,
    pub hint: &'a str,
    pub password: Option<&'a mut bool>, // Some(show) = password field with eye toggle
    pub focus: bool,
    pub error: bool,
}

impl<'a> Field<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            hint: "",
            password: None,
            focus: false,
            error: false,
        }
    }
    pub fn hint(mut self, h: &'a str) -> Self {
        self.hint = h;
        self
    }
    pub fn password(mut self, show: &'a mut bool) -> Self {
        self.password = Some(show);
        self
    }
    pub fn focus(mut self, f: bool) -> Self {
        self.focus = f;
        self
    }
    pub fn error(mut self, e: bool) -> Self {
        self.error = e;
        self
    }

    /// Label + framed single-line input. Returns the TextEdit response.
    pub fn show(self, ui: &mut Ui, value: &mut String) -> Response {
        let lab = ui.label(RichText::new(self.label).size(12.0).color(MUTED));
        let id = Id::unique(("field", self.label, ui.scope_id()));
        let focused = ui.memory(|m| m.has_focus(id));
        let border = if self.error {
            DANGER_HOVER
        } else if focused {
            ACCENT
        } else {
            LINE
        };
        let mut show_pw = self.password;
        let inner = Frame::NONE
            .fill(BG_INPUT)
            .stroke(Stroke::new(if focused { 1.5 } else { 1.0 }, border))
            .corner_radius(8)
            .inner_margin(Margin {
                left: 12,
                right: 6,
                top: 2,
                bottom: 2,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    let eye_w = if show_pw.is_some() { 34.0 } else { 0.0 };
                    let mut te = egui::TextEdit::singleline(value)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .font(FontId::proportional(14.5))
                        .hint_text(RichText::new(self.hint).color(MUTED.gamma_multiply(0.8)))
                        .desired_width(ui.available_width() - eye_w)
                        .align(egui::Align2::LEFT_CENTER);
                    if let Some(show) = show_pw.as_deref() {
                        te = te.password(!*show);
                    }
                    let r = ui.add(te).labelled_by(lab.id);
                    if self.focus {
                        r.request_focus();
                    }
                    if let Some(show) = show_pw.as_deref_mut() {
                        let (icon, name) = if *show {
                            (Icon::EyeOff, "Hide password")
                        } else {
                            (Icon::Eye, "Show password")
                        };
                        if icon_button(ui, icon, name, 30.0, MUTED).clicked() {
                            *show = !*show;
                        }
                    }
                    r
                })
                .inner
            });
        inner.inner
    }
}

/// Coloured circle with the account's initial; colour is stable per name.
pub fn avatar(ui: &mut Ui, name: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_avatar(ui.painter(), rect, name);
}

/// Stable per-account colour (avatars, tray menu dots).
pub fn avatar_color(name: &str) -> Color32 {
    let palette = [
        Color32::from_rgb(0x3D, 0x4E, 0x91),
        Color32::from_rgb(0x6B, 0x41, 0x8F),
        Color32::from_rgb(0x2E, 0x6E, 0x6A),
        Color32::from_rgb(0x8C, 0x5B, 0x2A),
        Color32::from_rgb(0x84, 0x34, 0x52),
        Color32::from_rgb(0x2F, 0x5F, 0x8F),
        Color32::from_rgb(0x58, 0x6B, 0x2E),
    ];
    let h = name
        .to_lowercase()
        .bytes()
        .fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    palette[(h % palette.len() as u32) as usize]
}

/// Avatar circle filling `rect` (square). For rows whose final height isn't
/// known when the avatar is placed: reserve the space, paint it afterwards.
pub fn paint_avatar(painter: &egui::Painter, rect: egui::Rect, name: &str) {
    let size = rect.width().min(rect.height());
    let c = avatar_color(name);
    painter.circle_filled(rect.center(), size / 2.0, c);
    let initial: String = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default();
    // Centre on the glyph's ink, not its line box: Segoe UI has a tall
    // ascent, so centring the line box puts capitals visibly low.
    let galley = painter.layout_no_wrap(initial, FontId::new(size * 0.45, semibold()), TEXT);
    let ink = galley.mesh_bounds;
    let pos = rect.center() - ink.center().to_vec2();
    painter.galley(pos, galley, TEXT);
}

/// Bottom-right grip for resizing the borderless window.
pub fn resize_grip(ui: &mut Ui) {
    let screen = ui.ctx().content_rect();
    let rect = egui::Rect::from_min_size(screen.max - vec2(18.0, 18.0), vec2(18.0, 18.0));
    let resp = ui.interact(rect, Id::unique("resize-grip"), Sense::drag());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Resize window"));
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
    }
    if resp.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::BeginResize(egui::ResizeDirection::SouthEast));
    }
    let col = if resp.hovered() { TEXT } else { MUTED.gamma_multiply(0.8) };
    // Three dots per diagonal row, the usual "size grip" pattern.
    let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("grip-paint")));
    for (dx, dy) in [(3.0, 1.0), (2.0, 2.0), (3.0, 2.0), (1.0, 3.0), (2.0, 3.0), (3.0, 3.0)] {
        let c = egui::pos2(screen.max.x - 4.0 * (4.0 - dx), screen.max.y - 4.0 * (4.0 - dy));
        p.circle_filled(c, 1.1, col);
    }
}

/// Grouped settings card with a small caps heading above it.
pub fn group<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(10.0);
    ui.label(RichText::new(title).size(11.0).color(MUTED).strong());
    ui.add_space(2.0);
    Frame::NONE
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0, LINE_SOFT))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(14, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn divider(ui: &mut Ui) {
    let r = ui.available_rect_before_wrap();
    ui.painter()
        .hline(r.x_range(), r.top(), Stroke::new(1.0, LINE_SOFT));
    ui.add_space(1.0);
}

/// 4-segment passphrase strength bar.
pub fn strength_meter(ui: &mut Ui, score: usize, text: &str) {
    ui.horizontal(|ui| {
        let colors = [DANGER_HOVER, ACCENT, ACCENT, OK];
        for i in 0..4 {
            let (r, _) = ui.allocate_exact_size(vec2(36.0, 4.0), Sense::hover());
            let c = if i < score {
                colors[score.saturating_sub(1).min(3)]
            } else {
                LINE
            };
            ui.painter().rect_filled(r, 2.0, c);
        }
        ui.add_space(4.0);
        ui.label(RichText::new(text).size(11.5).color(MUTED));
    });
}

/// Indeterminate progress strip (only animates while visible).
pub fn progress_strip(ui: &Ui, rect: egui::Rect) {
    let t = ui.input(|i| i.time) as f32;
    let w = rect.width() * 0.3;
    let x = rect.left() + ((t * 0.8).fract() * (rect.width() + w)) - w;
    let seg = egui::Rect::from_min_max(
        egui::pos2(x.max(rect.left()), rect.top()),
        egui::pos2((x + w).min(rect.right()), rect.bottom()),
    );
    ui.painter().rect_filled(rect, 2.0, LINE);
    if seg.width() > 0.0 {
        ui.painter().rect_filled(seg, 2.0, ACCENT);
    }
    // ~30 fps is plenty for a thin strip and halves the cost vs. vsync.
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// Menu row: icon column + label, full-width hover highlight.
pub fn menu_item(ui: &mut Ui, icon: Icon, text: &str, color: Color32) -> Response {
    let width = 184.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::MenuItem, true, text));
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, BG_HOVER);
    }
    let ir = egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), Vec2::splat(15.0));
    icons::paint(ui.painter(), ir, icon, color);
    ui.painter().text(
        egui::pos2(rect.left() + 34.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.5),
        color,
    );
    resp
}

/// Lightweight spinner: an arc that redraws at ~30 fps (egui's own spinner
/// repaints at full refresh rate).
pub fn spinner(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let t = ui.input(|i| i.time) as f32;
    let start = t * 5.0;
    let r = size / 2.0 - 1.5;
    let pts: Vec<egui::Pos2> = (0..=20)
        .map(|i| {
            let a = start + i as f32 / 20.0 * std::f32::consts::PI * 1.4;
            rect.center() + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    ui.painter().add(egui::Shape::line(pts, Stroke::new(2.0, color)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}
