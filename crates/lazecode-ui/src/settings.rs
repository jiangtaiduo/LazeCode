//! Settings window: navigation plus one module per section.

mod about;
mod agents;
mod appearance;
mod editor;
mod files;
mod keybindings;
mod prelude;
mod terminal;
mod updates;
mod widgets;

use about::*;
use agents::*;
use appearance::*;
use editor::*;
use files::*;
use keybindings::*;
use terminal::*;
use updates::*;

use egui::{Align2, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use lazecode_core::AppModel;

use crate::icons::{paint as paint_icon, Icon};
use crate::runtime::UiRuntime;
use crate::theme::Theme;

const SECTIONS_EN: [&str; 8] = [
    "Appearance",
    "Editor",
    "Terminal",
    "Coding Agents",
    "Files",
    "Shortcuts",
    "Updates",
    "About",
];
const SECTIONS_ZH: [&str; 8] = [
    "外观",
    "编辑器",
    "终端",
    "编码智能体",
    "文件",
    "快捷键",
    "更新",
    "关于",
];

pub fn draw(ui: &mut Ui, model: &mut AppModel, rt: &mut UiRuntime, theme: &Theme) {
    let p = theme.palette;
    let screen = ui.max_rect();
    let open_t = crate::overlays::modal_open_t(ui, "settings-modal");
    crate::overlays::dialog_scrim_t(ui.painter(), screen, theme, open_t);
    let panel = Rect::from_center_size(
        screen.center(),
        Vec2::new(
            screen.width().min(880.0) - 80.0,
            screen.height().min(640.0) - 80.0,
        ),
    );
    let r = theme.style.modal_radius;
    let backdrop = if open_t < 0.999 {
        crate::motion::scale_rect_around(panel, panel.center(), crate::motion::lerp(0.97, 1.0, open_t))
    } else {
        panel
    };
    crate::overlays::dialog_shadow(
        ui.painter(),
        backdrop,
        theme,
        r as f32,
        10.0,
        32.0,
        (72.0 * open_t).round() as u8,
    );
    ui.painter()
        .rect_filled(backdrop, egui::CornerRadius::same(r), p.elev);
    ui.painter().rect_stroke(
        backdrop,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, p.border_strong),
        StrokeKind::Inside,
    );
    ui.painter().hline(
        (backdrop.left() + r as f32)..=(backdrop.right() - r as f32),
        backdrop.top() + 1.0,
        Stroke::new(1.0, p.rim_highlight),
    );
    let nav = Rect::from_min_max(backdrop.min, Pos2::new(backdrop.left() + 190.0, backdrop.bottom()));
    ui.painter().rect_filled(
        nav,
        egui::CornerRadius {
            nw: r,
            sw: r,
            ne: 0,
            se: 0,
        },
        p.panel,
    );
    ui.painter().vline(
        nav.right(),
        nav.y_range(),
        Stroke::new(1.0, p.border_soft),
    );
    ui.painter().text(
        Pos2::new(nav.left() + 22.0, nav.top() + 34.0),
        Align2::LEFT_CENTER,
        crate::tr!(model, "Settings", "设置"),
        FontId::proportional(15.5),
        p.text,
    );
    let mut y = nav.top() + 66.0;
    let sections: &[&str; 8] = if model.settings.language.is_zh() {
        &SECTIONS_ZH
    } else {
        &SECTIONS_EN
    };
    let active_sec = model.ui.settings_section.min(sections.len() - 1);
    let slide_sec = crate::motion::anim_value(
        ui.ctx(),
        crate::motion::id("settings-nav-slide"),
        active_sec as f32,
        crate::motion::INDICATOR_SECS,
    );
    let nav_r = theme.style.control_radius.min(6);
    let active_pill = Rect::from_min_size(
        Pos2::new(nav.left() + 10.0, nav.top() + 66.0 + slide_sec * 35.0),
        Vec2::new(nav.width() - 20.0, 32.0),
    );
    ui.painter()
        .rect_filled(active_pill, egui::CornerRadius::same(nav_r), p.active);
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(active_pill.left(), active_pill.top() + 6.0),
            Vec2::new(2.5, 20.0),
        ),
        egui::CornerRadius::same(1),
        p.accent,
    );
    for (index, label) in sections.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(nav.left() + 10.0, y),
            Vec2::new(nav.width() - 20.0, 32.0),
        );
        let sid = ui.scope_id().with(("settings-section", index));
        let response = ui.interact(row, sid, Sense::click());
        let selected = model.ui.settings_section == index;
        let ht = crate::widgets::hover_t(ui, sid.with("hov"), !selected && response.hovered());
        if ht > 0.01 {
            ui.painter().rect_filled(
                row,
                egui::CornerRadius::same(nav_r),
                p.hover.gamma_multiply(ht),
            );
        }
        let active_blend = (1.0 - (slide_sec - index as f32).abs()).clamp(0.0, 1.0);
        ui.painter().text(
            Pos2::new(row.left() + 16.0, row.center().y),
            Align2::LEFT_CENTER,
            *label,
            FontId::proportional(13.0),
            crate::widgets::mix_color(crate::widgets::mix_color(p.text2, p.text, ht), p.text, active_blend),
        );
        if response.clicked() {
            model.ui.settings_section = index;
        }
        y += 35.0;
    }
    ui.painter().text(
        Pos2::new(nav.left() + 22.0, nav.bottom() - 24.0),
        Align2::LEFT_CENTER,
        format!("LazeCode {}", model.version),
        FontId::proportional(crate::theme::MICRO),
        p.text3,
    );

    let content = Rect::from_min_max(
        Pos2::new(panel.left() + 214.0, panel.top() + 30.0),
        Pos2::new(panel.right() - 24.0, panel.bottom() - 24.0),
    );
    let close = Rect::from_center_size(
        Pos2::new(panel.right() - 20.0, panel.top() + 18.0),
        Vec2::splat(22.0),
    );
    let close_id = ui.scope_id().with("settings-close");
    let close_response = ui.interact(close, close_id, Sense::click());
    let close_ht = crate::widgets::hover_t(ui, close_id.with("hov"), close_response.hovered());
    if close_ht > 0.01 {
        ui.painter().rect_filled(
            close,
            egui::CornerRadius::same(theme.style.control_radius.min(6)),
            p.hover.gamma_multiply(close_ht),
        );
    }
    paint_icon(
        ui.painter(),
        close.shrink(4.0),
        Icon::X,
        crate::widgets::mix_color(p.text3, p.text, close_ht),
    );
    if close_response.clicked() {
        rt.settings_open = false;
        model.save_settings();
    }

    match model.ui.settings_section {
        0 => appearance(ui, model, rt, theme, content),
        1 => editor(ui, model, rt, theme, content),
        2 => terminal(ui, model, rt, theme, content),
        3 => agents(ui, model, theme, content),
        4 => files(ui, model, rt, theme, content),
        5 => keybindings_section(ui, model, rt, theme, content),
        6 => updates(ui, model, rt, theme, content),
        _ => about(ui, model, theme, content),
    }
}

#[cfg(test)]
mod skin_ui_tests {
    use super::terminal::scrollback_options;
    use super::*;
    use lazecode_core::{Settings, ThemeMode, ThemeSkin};

    #[test]
    fn appearance_screen_renders_for_every_skin_and_scheme() {
        let mut model = AppModel::new(Settings::default(), None);
        model.ui.settings_section = 0;
        let mut rt = UiRuntime::default();
        for scheme in lazecode_core::UiScheme::ALL {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                for skin in ThemeSkin::ALL {
                    model.settings.theme = mode;
                    model.settings.ui_scheme = scheme;
                    model.settings.set_skin(skin);
                    let theme = Theme::with_scheme(mode, skin, scheme, true);
                    let ctx = egui::Context::default();
                    let input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            Vec2::new(1000.0, 700.0),
                        )),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        draw(ui, &mut model, &mut rt, &theme);
                    });
                    let shapes = output.shapes.len();
                    output.textures_delta.clear();
                    assert!(
                        shapes > 80,
                        "{} {} {:?}: settings screen drew {} shapes",
                        scheme.id(),
                        skin.id(),
                        mode,
                        shapes
                    );
                }
            }
        }
    }

    #[test]
    fn scrollback_options_keep_default_and_custom_value_selectable() {
        let defaults = scrollback_options(10_000);
        assert_eq!(defaults, vec![5_000, 10_000, 20_000, 50_000]);
        let custom = scrollback_options(100_000);
        assert_eq!(custom, vec![5_000, 10_000, 20_000, 50_000, 100_000]);
        let odd = scrollback_options(1_500);
        assert_eq!(odd, vec![1_500, 5_000, 10_000, 20_000, 50_000]);
    }
}
