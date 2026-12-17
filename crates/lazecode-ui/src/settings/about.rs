//! About section.

use super::prelude::*;
use super::widgets::*;

pub(super) fn about(ui: &mut Ui, model: &AppModel, theme: &Theme, rect: Rect) {
    let p = theme.palette;
    heading(
        ui,
        theme,
        rect,
        crate::tr!(model, "About LazeCode", "关于 LazeCode"),
        crate::tr!(
            model,
            "A native, pure-Rust workspace for code, Git and terminals.",
            "纯 Rust 的代码、Git 与终端工作空间。"
        ),
    );
    let rows = [
        (
            crate::tr!(model, "Version", "版本"),
            model.version.to_string(),
        ),
        (
            crate::tr!(model, "Interface style", "界面风格"),
            crate::skins::scheme_name(model.settings.ui_scheme, model.settings.language.is_zh())
                .to_string(),
        ),
        (
            crate::tr!(model, "UI", "界面"),
            "winit + egui + wgpu (Metal)".to_string(),
        ),
        (
            crate::tr!(model, "Terminal", "终端"),
            "alacritty_terminal + portable-pty".to_string(),
        ),
        ("Git", "gix (gitoxide)".to_string()),
        (
            crate::tr!(model, "Editor", "编辑器"),
            "ropey + syntect".to_string(),
        ),
        (crate::tr!(model, "License", "许可证"), "MIT".to_string()),
    ];
    let card_r = theme.style.control_radius.max(8);
    let card = Rect::from_min_size(
        Pos2::new(rect.left(), rect.top() + 62.0),
        Vec2::new(rect.width().min(540.0), rows.len() as f32 * 28.0 + 18.0),
    );
    ui.painter()
        .rect_filled(card, egui::CornerRadius::same(card_r), p.surface_card);
    ui.painter().rect_stroke(
        card,
        egui::CornerRadius::same(card_r),
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );
    let mut y = card.top() + 23.0;
    for (idx, (label, value)) in rows.iter().enumerate() {
        if idx > 0 {
            ui.painter().hline(
                (card.left() + 14.0)..=(card.right() - 14.0),
                y - 14.0,
                Stroke::new(1.0, p.hairline),
            );
        }
        ui.painter().text(
            Pos2::new(card.left() + 16.0, y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(crate::theme::CAPTION),
            p.text3,
        );
        ui.painter().text(
            Pos2::new(card.left() + 146.0, y),
            Align2::LEFT_CENTER,
            value,
            FontId::monospace(11.5),
            p.text,
        );
        y += 28.0;
    }
    let mut y = card.bottom() + 22.0;
    ui.painter().text(
        Pos2::new(rect.left(), y),
        Align2::LEFT_CENTER,
        crate::tr!(
            model,
            "No WebView, no bundled JavaScript, no telemetry.",
            "无 WebView、无内置 JavaScript、无遥测。"
        ),
        FontId::proportional(crate::theme::CAPTION),
        p.text2,
    );
    y += 22.0;
    ui.painter().text(
        Pos2::new(rect.left(), y),
        Align2::LEFT_CENTER,
        "github.com/jiangtaiduo/LazeCode",
        FontId::proportional(crate::theme::TINY),
        p.blue,
    );
    let _ = (primary_button, text_clipped);
}
