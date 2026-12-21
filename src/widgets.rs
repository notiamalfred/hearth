//! Original Hearth vector mark and accessible egui controls.

use egui::{
    Align2, Color32, CornerRadius, FontId, Response, Role, Sense, Shape, Stroke, Ui, WidgetInfo,
    pos2, vec2,
};

use crate::theme::Palette;

/// Paint the original Hearth mark (rounded ember tile with a flame glyph).
pub fn paint_mark(painter: &egui::Painter, rect: egui::Rect, pal: &Palette) {
    let radius = ((rect.width() * 0.28).round() as u8).max(2);
    painter.rect_filled(rect, CornerRadius::same(radius), pal.accent);
    let cream = Color32::from_rgb(255, 246, 236);
    let c = rect.center();
    let w = rect.width();
    let h = rect.height();

    // Outer flame: rounded base plus a pointed tip.
    painter.circle_filled(pos2(c.x, c.y + h * 0.11), w * 0.235, cream);
    let outer = vec![
        pos2(c.x, rect.top() + h * 0.14),
        pos2(c.x + w * 0.22, c.y + h * 0.13),
        pos2(c.x - w * 0.22, c.y + h * 0.13),
    ];
    painter.add(Shape::convex_polygon(outer, cream, Stroke::NONE));

    // Inner ember cutout.
    painter.circle_filled(pos2(c.x, c.y + h * 0.18), w * 0.10, pal.accent);
    let inner = vec![
        pos2(c.x, c.y - h * 0.02),
        pos2(c.x + w * 0.11, c.y + h * 0.20),
        pos2(c.x - w * 0.11, c.y + h * 0.20),
    ];
    painter.add(Shape::convex_polygon(inner, pal.accent, Stroke::NONE));
}

/// Allocate and paint the Hearth mark; returns a hover response.
pub fn mark(ui: &mut Ui, size: f32, pal: &Palette) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_mark(ui.painter(), rect, pal);
    response
}

/// Full-width sidebar row with left-aligned label and optional right-aligned meta text.
pub fn sidebar_row(
    ui: &mut Ui,
    label: &str,
    meta: &str,
    selected: bool,
    pal: &Palette,
    font_scale: f32,
) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    let bg = if selected {
        pal.bg_selected
    } else if response.hovered() {
        pal.bg_hover
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    }
    let text_color = if selected {
        pal.text_primary
    } else {
        pal.text_secondary
    };
    let text_rect = rect.shrink2(vec2(10.0, 0.0));
    let font = FontId::proportional(13.5 * font_scale);
    let meta_font = FontId::proportional(11.0 * font_scale);
    let meta_width = if meta.is_empty() {
        0.0
    } else {
        meta.chars().count() as f32 * meta_font.size * 0.62 + 10.0
    };
    let label_clip = egui::Rect::from_min_max(
        text_rect.left_top(),
        egui::pos2(
            (text_rect.right() - meta_width).max(text_rect.left()),
            text_rect.bottom(),
        ),
    );
    ui.painter().with_clip_rect(label_clip).text(
        text_rect.left_center(),
        Align2::LEFT_CENTER,
        label,
        font,
        text_color,
    );
    if !meta.is_empty() {
        ui.painter().text(
            text_rect.right_center(),
            Align2::RIGHT_CENTER,
            meta,
            meta_font,
            pal.text_muted,
        );
    }
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, label));
    response
}

/// Accent-filled rounded action button with accessible label.
pub fn primary_button(ui: &mut Ui, label: &str, pal: &Palette, enabled: bool) -> Response {
    let fill = if enabled { pal.accent } else { pal.border };
    let text_color = if enabled {
        pal.accent_text
    } else {
        pal.text_muted
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(egui::RichText::new(label).color(text_color).size(13.5))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(18)
            .min_size(vec2(72.0, 34.0)),
    )
}

/// Subtle outlined/secondary button.
pub fn secondary_button(ui: &mut Ui, label: &str, pal: &Palette) -> Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(label)
                .color(pal.text_primary)
                .size(13.0),
        )
        .fill(pal.bg_elevated)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(10)
        .min_size(vec2(0.0, 30.0)),
    )
}

/// Small, compact text button for headers and message actions.
pub fn small_button(ui: &mut Ui, label: &str, pal: &Palette, enabled: bool) -> Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(
            egui::RichText::new(label)
                .color(pal.text_secondary)
                .size(12.0),
        )
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(6)
        .min_size(vec2(0.0, 26.0)),
    )
    .on_hover_text(label)
}

/// Small rounded chip used for project tags and status labels.
pub fn chip(ui: &mut Ui, text: &str, pal: &Palette) {
    egui::Frame::new()
        .fill(pal.bg_hover)
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(11.0)
                    .color(pal.text_secondary),
            );
        });
}
