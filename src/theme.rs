//! Original Hearth visual system: light/dark palettes, typography, and egui style.

use std::collections::BTreeMap;

use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Visuals};

use crate::models::ThemeMode;

/// Resolved color palette for the active appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    pub bg_main: Color32,
    pub bg_sidebar: Color32,
    pub bg_elevated: Color32,
    pub bg_hover: Color32,
    pub bg_selected: Color32,
    pub bg_user_bubble: Color32,
    pub bg_input: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_text: Color32,
    pub code_bg: Color32,
    pub code_header: Color32,
    pub quote_bg: Color32,
    pub danger: Color32,
    pub success: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    )
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            dark: true,
            bg_main: rgb(0x21201E),
            bg_sidebar: rgb(0x181716),
            bg_elevated: rgb(0x2A2825),
            bg_hover: rgb(0x2E2C29),
            bg_selected: rgb(0x383530),
            bg_user_bubble: rgb(0x2F2C28),
            bg_input: rgb(0x262421),
            border: rgb(0x383530),
            border_strong: rgb(0x4A463F),
            text_primary: rgb(0xECEAE6),
            text_secondary: rgb(0xB5B0A6),
            text_muted: rgb(0x8A857B),
            accent: rgb(0xE08A63),
            accent_hover: rgb(0xEC9B76),
            accent_text: rgb(0x1F1D1A),
            code_bg: rgb(0x1B1A18),
            code_header: rgb(0x2A2825),
            quote_bg: rgb(0x272522),
            danger: rgb(0xE06C5C),
            success: rgb(0x7BB894),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            bg_main: rgb(0xFFFFFF),
            bg_sidebar: rgb(0xF6F4F1),
            bg_elevated: rgb(0xFFFFFF),
            bg_hover: rgb(0xECE9E4),
            bg_selected: rgb(0xE8E3DC),
            bg_user_bubble: rgb(0xF2EFEA),
            bg_input: rgb(0xFFFFFF),
            border: rgb(0xE5E1DA),
            border_strong: rgb(0xD4CEC4),
            text_primary: rgb(0x1F1D1A),
            text_secondary: rgb(0x5F5A52),
            text_muted: rgb(0x8B8478),
            accent: rgb(0xC96442),
            accent_hover: rgb(0xB45435),
            accent_text: rgb(0xFFFFFF),
            code_bg: rgb(0xF7F5F2),
            code_header: rgb(0xEEEAE4),
            quote_bg: rgb(0xF6F4F1),
            danger: rgb(0xB33A2B),
            success: rgb(0x3F7A57),
        }
    }

    pub fn for_dark(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }
}

/// Resolve the effective dark/light appearance from settings and the OS theme.
pub fn resolve_dark(ctx: &egui::Context, mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => matches!(ctx.system_theme(), Some(egui::Theme::Dark)),
    }
}

fn text_styles(scale: f32) -> BTreeMap<TextStyle, FontId> {
    let mut styles = BTreeMap::new();
    styles.insert(
        TextStyle::Body,
        FontId::new(14.5 * scale, FontFamily::Proportional),
    );
    styles.insert(
        TextStyle::Button,
        FontId::new(13.5 * scale, FontFamily::Proportional),
    );
    styles.insert(
        TextStyle::Small,
        FontId::new(11.5 * scale, FontFamily::Proportional),
    );
    styles.insert(
        TextStyle::Heading,
        FontId::new(21.0 * scale, FontFamily::Proportional),
    );
    styles.insert(
        TextStyle::Monospace,
        FontId::new(13.0 * scale, FontFamily::Monospace),
    );
    styles
}

/// Apply palette, typography, and spacing to the egui context.
pub fn apply(ctx: &egui::Context, pal: &Palette, font_scale: f32, dark: bool) {
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.dark_mode = dark;
    visuals.panel_fill = pal.bg_main;
    visuals.window_fill = pal.bg_elevated;
    visuals.window_stroke = Stroke::new(1.0, pal.border);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.extreme_bg_color = pal.code_bg;
    visuals.faint_bg_color = pal.bg_sidebar;
    visuals.text_edit_bg_color = Some(pal.bg_input);
    visuals.hyperlink_color = pal.accent;
    visuals.warn_fg_color = pal.accent;
    visuals.error_fg_color = pal.danger;
    visuals.selection.bg_fill =
        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 96);
    visuals.selection.stroke = Stroke::new(1.0, pal.accent);

    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.text_primary);
    visuals.widgets.inactive.bg_fill = pal.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = pal.bg_elevated;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.bg_fill = pal.bg_hover;
    visuals.widgets.hovered.weak_bg_fill = pal.bg_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, pal.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.bg_fill = pal.bg_selected;
    visuals.widgets.active.weak_bg_fill = pal.bg_selected;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, pal.border_strong);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, pal.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    visuals.widgets.open = visuals.widgets.active;

    ctx.set_visuals(visuals);
    ctx.all_styles_mut(|style| {
        style.text_styles = text_styles(font_scale);
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.menu_margin = Margin::same(8);
        style.spacing.interact_size.y = 30.0;
    });
}
