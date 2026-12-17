//! Colours and style — the same palette as the WPF app.

use egui::{Color32, CornerRadius, Stroke, Visuals};

pub const BG_DEEP: Color32 = Color32::from_rgb(0x0D, 0x0D, 0x1A);
pub const BG_CARD: Color32 = Color32::from_rgb(0x14, 0x14, 0x2A);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x1E, 0x1E, 0x3C);
pub const BG_STATUS: Color32 = Color32::from_rgb(0x0A, 0x0A, 0x18);
pub const LINE: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x4A);
pub const ACCENT: Color32 = Color32::from_rgb(0xC8, 0x9B, 0x3C);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(0x8A, 0x6A, 0x28);
pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xE0, 0xD0);
pub const MUTED: Color32 = Color32::from_rgb(0x7A, 0x7A, 0x9A);
pub const DANGER: Color32 = Color32::from_rgb(0xB0, 0x30, 0x30);
pub const DANGER_HOVER: Color32 = Color32::from_rgb(0xD0, 0x40, 0x40);
pub const OK: Color32 = Color32::from_rgb(0x4C, 0xAF, 0x7A);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xDB, 0xB0, 0x52);
pub const BG_ELEV: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x33);
pub const BG_PRESS: Color32 = Color32::from_rgb(0x28, 0x28, 0x4C);
pub const BG_INPUT: Color32 = Color32::from_rgb(0x0F, 0x0F, 0x20);
pub const LINE_SOFT: Color32 = Color32::from_rgb(0x22, 0x22, 0x3E);

pub fn semibold() -> egui::FontFamily {
    egui::FontFamily::Name("semibold".into())
}

/// Segoe UI (the Windows UI font, as in the WPF app) with Segoe UI Symbol
/// as a fallback for ★ ⚙ ✕ ⋯. Read from the system at startup so the exe
/// stays small; egui's bundled fonts remain as a last resort.
fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    use std::sync::Arc;
    let dir =
        std::path::PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()))
            .join("Fonts");
    let mut fonts = FontDefinitions::default();
    let mut front = vec![];
    let mut back = vec![];
    for (name, file, primary) in [
        ("segoe", "segoeui.ttf", true),
        ("segoe-symbol", "seguisym.ttf", false),
        ("segoe-emoji", "seguiemj.ttf", false),
        ("segoe-sb", "seguisb.ttf", false),
    ] {
        if name == "segoe-sb" {
            if let Ok(bytes) = std::fs::read(dir.join(file)) {
                fonts
                    .font_data
                    .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            }
            continue;
        }
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts
                .font_data
                .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            if primary {
                front.push(name.to_string())
            } else {
                back.push(name.to_string())
            }
        }
    }
    for fam in [FontFamily::Proportional, FontFamily::Monospace] {
        let list = fonts.families.entry(fam.clone()).or_default();
        if fam == FontFamily::Proportional {
            for (i, f) in front.iter().enumerate() {
                list.insert(i, f.clone());
            }
        }
        list.extend(back.iter().cloned());
    }
    // "semibold" family: Segoe UI Semibold, falling back to the regular stack.
    let mut sb: Vec<String> = if fonts.font_data.contains_key("segoe-sb") {
        vec!["segoe-sb".into()]
    } else {
        vec![]
    };
    sb.extend(
        fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default(),
    );
    fonts.families.insert(semibold(), sb);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut v = Visuals::dark();
    v.panel_fill = BG_DEEP;
    v.window_fill = BG_CARD;
    v.window_stroke = Stroke::new(1.0, LINE);
    v.extreme_bg_color = BG_STATUS;
    v.faint_bg_color = BG_CARD;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0, TEXT);
    let r = CornerRadius::same(4);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    v.widgets.inactive.weak_bg_fill = LINE;
    v.widgets.inactive.bg_fill = LINE;
    v.widgets.hovered.weak_bg_fill = BG_HOVER;
    v.widgets.hovered.bg_fill = BG_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_DIM);
    v.widgets.active.weak_bg_fill = ACCENT_DIM;
    v.widgets.active.bg_fill = ACCENT_DIM;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.spacing.scroll.bar_width = 6.0;
        s.visuals.popup_shadow = egui::epaint::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(120),
        };
        s.visuals.menu_corner_radius = CornerRadius::same(8);
    });
}
