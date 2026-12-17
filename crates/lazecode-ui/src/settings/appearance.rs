//! Appearance section: UI scheme selector, theme mode, theme pairs, translucency,
//! language, interface font, and minimap toggle.

use super::prelude::*;
use super::widgets::*;
use egui::CornerRadius;

/// Architectural thumbnail preview for each of the four UI schemes.
fn scheme_card_preview(
    painter: &egui::Painter,
    rect: Rect,
    scheme: UiScheme,
    skin: ThemeSkin,
    dark: bool,
) {
    let p = crate::skins::palette_for(skin, dark, scheme);
    painter.rect_filled(rect, CornerRadius::same(5), p.shell_bg);

    let title_h = 10.0;
    let header = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + title_h));
    match scheme {
        UiScheme::PrecisionCockpit => {
            painter.rect_filled(
                header,
                CornerRadius {
                    nw: 5,
                    ne: 5,
                    sw: 0,
                    se: 0,
                },
                p.titlebar,
            );
            // Segmented pill in titlebar
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(header.left() + 14.0, header.top() + 2.5),
                    Vec2::new(22.0, 5.0),
                ),
                CornerRadius::same(2),
                p.pill_bg,
            );
            let rail = Rect::from_min_max(
                Pos2::new(rect.left(), header.bottom()),
                Pos2::new(rect.left() + 9.0, rect.bottom() - 5.0),
            );
            painter.rect_filled(rail, CornerRadius::ZERO, p.rail);
            let sidebar = Rect::from_min_max(
                Pos2::new(rail.right(), header.bottom()),
                Pos2::new(rail.right() + rect.width() * 0.22, rect.bottom() - 5.0),
            );
            painter.rect_filled(sidebar, CornerRadius::ZERO, p.sidebar);
            let editor = Rect::from_min_max(
                Pos2::new(sidebar.right(), header.bottom()),
                Pos2::new(rect.right(), rect.bottom() - 5.0),
            );
            painter.rect_filled(editor, CornerRadius::ZERO, p.editor);
            painter.rect_filled(
                Rect::from_min_size(editor.min, Vec2::new(18.0, 2.0)),
                CornerRadius::ZERO,
                p.accent,
            );
            paint_mini_code_lines(painter, editor.shrink2(Vec2::new(4.0, 6.0)), p);
        }
        UiScheme::CupertinoCraft => {
            painter.rect_filled(
                header,
                CornerRadius {
                    nw: 5,
                    ne: 5,
                    sw: 0,
                    se: 0,
                },
                p.titlebar.gamma_multiply(0.85),
            );
            // Centered Spotlight Omni-pill
            let omni = Rect::from_center_size(header.center(), Vec2::new(rect.width() * 0.42, 6.0));
            painter.rect_filled(omni, CornerRadius::same(3), p.elev);
            painter.rect_stroke(
                omni,
                CornerRadius::same(3),
                Stroke::new(0.8, p.border_soft),
                StrokeKind::Inside,
            );
            let sidebar = Rect::from_min_max(
                Pos2::new(rect.left(), header.bottom()),
                Pos2::new(rect.left() + rect.width() * 0.28, rect.bottom()),
            );
            painter.rect_filled(sidebar, CornerRadius::ZERO, p.sidebar.gamma_multiply(0.86));
            let editor = Rect::from_min_max(
                Pos2::new(sidebar.right(), header.bottom()),
                Pos2::new(rect.right(), rect.bottom()),
            );
            painter.rect_filled(editor, CornerRadius::ZERO, p.editor);
            // Capsule tab
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(editor.left() + 4.0, editor.top() + 3.0),
                    Vec2::new(18.0, 5.0),
                ),
                CornerRadius::same(2),
                p.accent_soft,
            );
            paint_mini_code_lines(painter, editor.shrink2(Vec2::new(5.0, 10.0)), p);
        }
        UiScheme::FloatingBento => {
            // Floating pills in titlebar
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(header.left() + 12.0, header.top() + 2.5),
                    Vec2::new(18.0, 5.0),
                ),
                CornerRadius::same(2),
                p.surface_card,
            );
            let gap = 3.0;
            let rail = Rect::from_min_max(
                Pos2::new(rect.left() + gap, header.bottom() + gap * 0.5),
                Pos2::new(rect.left() + gap + 8.0, rect.bottom() - gap),
            );
            painter.rect_filled(rail, CornerRadius::same(3), p.rail);
            let sidebar = Rect::from_min_max(
                Pos2::new(rail.right() + gap, header.bottom() + gap * 0.5),
                Pos2::new(
                    rail.right() + gap + rect.width() * 0.22,
                    rect.bottom() - gap,
                ),
            );
            painter.rect_filled(sidebar, CornerRadius::same(3), p.sidebar);
            let editor = Rect::from_min_max(
                Pos2::new(sidebar.right() + gap, header.bottom() + gap * 0.5),
                Pos2::new(rect.right() - gap, rect.bottom() - gap),
            );
            painter.rect_filled(editor, CornerRadius::same(3), p.editor);
            painter.rect_stroke(
                editor,
                CornerRadius::same(3),
                Stroke::new(1.0, p.accent),
                StrokeKind::Inside,
            );
            paint_mini_code_lines(painter, editor.shrink2(Vec2::new(4.0, 6.0)), p);
        }
        UiScheme::InkSanctuary => {
            painter.rect_filled(
                header,
                CornerRadius {
                    nw: 5,
                    ne: 5,
                    sw: 0,
                    se: 0,
                },
                p.titlebar,
            );
            let gap = 2.0;
            let sidebar = Rect::from_min_max(
                Pos2::new(rect.left() + gap, header.bottom() + gap),
                Pos2::new(rect.left() + rect.width() * 0.25, rect.bottom() - gap),
            );
            painter.rect_filled(sidebar, CornerRadius::same(3), p.sidebar);
            let editor = Rect::from_min_max(
                Pos2::new(sidebar.right() + gap, header.bottom() + gap),
                Pos2::new(rect.right() - gap, rect.bottom() - gap),
            );
            painter.rect_filled(editor, CornerRadius::same(3), p.editor);
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(editor.left() + 6.0, editor.top() + 5.0),
                    Vec2::new(14.0, 1.5),
                ),
                CornerRadius::ZERO,
                p.accent,
            );
            paint_mini_code_lines(painter, editor.shrink2(Vec2::new(7.0, 9.0)), p);
        }
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0, p.border),
        StrokeKind::Inside,
    );
}

fn paint_mini_code_lines(painter: &egui::Painter, rect: Rect, p: crate::theme::Palette) {
    let lines = [
        (0.08, 0.52, p.tok_kw),
        (0.22, 0.44, p.tok_type),
        (0.08, 0.68, p.text2),
        (0.24, 0.36, p.tok_str),
        (0.08, 0.40, p.accent),
    ];
    for (index, (indent, width, color)) in lines.iter().enumerate() {
        let top = rect.top() + 2.0 + index as f32 * 5.0;
        if top + 2.0 > rect.bottom() {
            break;
        }
        let left = rect.left() + rect.width() * indent;
        let right = (left + rect.width() * width).min(rect.right() - 2.0);
        if right > left {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, top + 2.0)),
                CornerRadius::same(1),
                *color,
            );
        }
    }
}

/// Miniature of one theme variant used by the paired picker cards.
pub(super) fn skin_card_preview(
    painter: &egui::Painter,
    rect: Rect,
    palette: &crate::theme::Palette,
) {
    let p = *palette;
    painter.rect_filled(rect, CornerRadius::same(4), p.bg);
    let header = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + 8.0));
    painter.rect_filled(
        header,
        CornerRadius {
            nw: 4,
            ne: 4,
            sw: 0,
            se: 0,
        },
        p.titlebar,
    );
    let sidebar = Rect::from_min_max(
        Pos2::new(rect.left(), rect.top() + 8.0),
        Pos2::new(rect.left() + rect.width() * 0.26, rect.bottom()),
    );
    painter.rect_filled(
        sidebar,
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: 4,
            se: 0,
        },
        p.panel,
    );
    let editor = Rect::from_min_max(
        Pos2::new(sidebar.right() + 2.0, rect.top() + 12.0),
        Pos2::new(rect.right() - 3.0, rect.bottom() - 3.0),
    );
    painter.rect_filled(editor, CornerRadius::same(2), p.editor);
    painter.rect_stroke(
        editor,
        CornerRadius::same(2),
        Stroke::new(0.8, p.border_soft),
        StrokeKind::Inside,
    );
    let lines = [
        (0.10, 0.55, p.text2),
        (0.28, 0.38, p.accent),
        (0.10, 0.72, p.text),
        (0.32, 0.30, p.tok_str),
        (0.10, 0.44, p.tok_kw),
    ];
    for (index, (indent, width, color)) in lines.iter().enumerate() {
        let top = editor.top() + 3.0 + index as f32 * 5.0;
        if top + 2.0 > editor.bottom() {
            break;
        }
        let left = editor.left() + 3.0 + editor.width() * indent;
        let right = (left + editor.width() * width).min(editor.right() - 3.0);
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, top + 2.0)),
            CornerRadius::same(1),
            *color,
        );
    }
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(rect.right() - 18.0, rect.top() + 2.5),
            Pos2::new(rect.right() - 5.0, rect.top() + 6.5),
        ),
        CornerRadius::same(1),
        p.accent,
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, p.border),
        StrokeKind::Inside,
    );
}

pub(super) fn appearance(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
) {
    let p = theme.palette;
    heading(
        ui,
        theme,
        rect,
        crate::tr!(model, "Appearance", "外观"),
        crate::tr!(
            model,
            "UI scheme, theme colours, translucency, language and fonts.",
            "界面风格方案、主题配色、毛玻璃透光、语言与字体。"
        ),
    );

    let body_rect = Rect::from_min_max(Pos2::new(rect.left(), rect.top() + 52.0), rect.max);
    let zh = model.settings.language.is_zh();
    let current_scheme = model.settings.ui_scheme;
    let current_skin = model.settings.skin();
    let is_dark = model.settings.theme == ThemeMode::Dark;

    crate::app_ui::region(ui, body_rect, "settings-appearance-region", |ui| {
        let scroll_id = ui.make_persistent_id("settings-appearance-offset");
        let stored_offset = ui
            .data(|data| data.get_temp::<f32>(scroll_id))
            .unwrap_or(0.0);
        let output = ScrollArea::vertical()
            .id_salt("settings-appearance-scroll")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .vertical_scroll_offset(stored_offset)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = (ui.available_width() - 10.0).max(160.0);
                let scheme_cols = 2usize;
                let scheme_rows = UiScheme::ALL.len().div_ceil(scheme_cols);
                let scheme_gap = 10.0;
                let scheme_card_h = 88.0;
                let skin_cols = 4usize;
                let skin_rows = ThemeSkin::ALL.len().div_ceil(skin_cols);
                let skin_gap = 8.0;
                let skin_card_h = 64.0;
                // Mirrors the sequential `y` advances below (and a 12px bottom margin).
                let total_h = 8.0
                    + 14.0
                    + scheme_rows as f32 * (scheme_card_h + scheme_gap)
                    + 18.0
                    + 38.0
                    + 12.0
                    + skin_rows as f32 * (skin_card_h + skin_gap)
                    + 14.0
                    + 40.0
                    + 40.0
                    + 34.0
                    + 34.0
                    + 20.0;
                let (canvas, _) = ui.allocate_exact_size(Vec2::new(width, total_h), Sense::hover());

                let mut y = canvas.top() + 8.0;

                // 1. UI Design Scheme (4 complete architectural styles)
                ui.painter().text(
                    Pos2::new(canvas.left(), y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Interface style", "界面风格方案"),
                    FontId::proportional(crate::theme::SMALL),
                    p.text2,
                );
                ui.painter().text(
                    Pos2::new(canvas.left() + 160.0, y),
                    Align2::LEFT_CENTER,
                    crate::tr!(
                        model,
                        "Switch layout architecture, materiality and interaction style.",
                        "自由切换布局骨架、面板材质与交互风格。"
                    ),
                    FontId::proportional(11.5),
                    p.text3,
                );

                let scheme_card_w =
                    ((canvas.width() - 12.0 - scheme_gap) / scheme_cols as f32).max(180.0);
                let scheme_top = y + 14.0;
                let mut chosen_scheme = None;

                for (index, scheme) in UiScheme::ALL.into_iter().enumerate() {
                    let col = index % scheme_cols;
                    let row = index / scheme_cols;
                    let card = Rect::from_min_size(
                        Pos2::new(
                            canvas.left() + col as f32 * (scheme_card_w + scheme_gap),
                            scheme_top + row as f32 * (scheme_card_h + scheme_gap),
                        ),
                        Vec2::new(scheme_card_w, scheme_card_h),
                    );
                    let sid = ui.scope_id().with(("ui-scheme-card", scheme.id()));
                    let resp = ui.interact(card, sid, Sense::click());
                    let active = scheme == current_scheme;
                    let ht = crate::widgets::hover_t(
                        ui,
                        sid.with("hov"),
                        !active && resp.hovered(),
                    );
                    let cr = CornerRadius::same(theme.style.control_radius);
                    let fill = if active {
                        p.selected_row
                    } else {
                        crate::widgets::mix_color(p.surface_card, p.hover, ht)
                    };
                    ui.painter().rect_filled(card, cr, fill);
                    let stroke_col = if active {
                        p.accent
                    } else {
                        crate::widgets::mix_color(p.border, p.border_strong, ht)
                    };
                    ui.painter().rect_stroke(
                        card,
                        cr,
                        Stroke::new(if active { 1.5 } else { 1.0 }, stroke_col),
                        StrokeKind::Inside,
                    );
                    if card.width() > 16.0 {
                        ui.painter().hline(
                            (card.left() + 6.0)..=(card.right() - 6.0),
                            card.top() + 1.0,
                            Stroke::new(1.0, p.rim_highlight),
                        );
                    }

                    let thumb_w = 108.0;
                    let thumb_rect = Rect::from_min_size(
                        Pos2::new(card.left() + 8.0, card.top() + 8.0),
                        Vec2::new(thumb_w, card.height() - 16.0),
                    );
                    scheme_card_preview(ui.painter(), thumb_rect, scheme, current_skin, is_dark);

                    let text_left = thumb_rect.right() + 10.0;
                    text_clipped(
                        ui.painter(),
                        Rect::from_min_max(
                            Pos2::new(text_left, card.top() + 10.0),
                            Pos2::new(card.right() - 22.0, card.top() + 28.0),
                        ),
                        crate::skins::scheme_name(scheme, zh),
                        FontId::proportional(12.5),
                        if active { p.text_bright } else { p.text },
                        Align2::LEFT_CENTER,
                    );
                    if active {
                        ui.painter().circle_filled(
                            Pos2::new(card.right() - 12.0, card.top() + 19.0),
                            3.5,
                            p.accent,
                        );
                    }
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = (card.right() - 10.0 - text_left).max(40.0);
                    job.wrap.max_rows = 2;
                    job.append(
                        crate::skins::scheme_subtitle(scheme, zh),
                        0.0,
                        egui::TextFormat {
                            font_id: FontId::proportional(11.0),
                            color: if active { p.text2 } else { p.text3 },
                            ..Default::default()
                        },
                    );
                    let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
                    ui.painter().with_clip_rect(card.shrink(6.0)).galley(
                        Pos2::new(text_left, card.top() + 33.0),
                        galley,
                        p.text3,
                    );

                    if resp.clicked() {
                        chosen_scheme = Some(scheme);
                    }
                }
                if let Some(scheme) = chosen_scheme {
                    model.settings.ui_scheme = scheme;
                    rt.applied_theme = None;
                    model.save_settings();
                }

                y = scheme_top + scheme_rows as f32 * (scheme_card_h + scheme_gap) + 18.0;

                // 2. Theme mode (Dark / Light)
                ui.painter().text(
                    Pos2::new(canvas.left(), y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Theme", "明暗模式"),
                    FontId::proportional(crate::theme::SMALL),
                    p.text2,
                );
                let dark_rect = Rect::from_min_size(
                    Pos2::new(canvas.left() + 160.0, y - 13.0),
                    Vec2::new(96.0, 26.0),
                );
                let light_rect = Rect::from_min_size(
                    Pos2::new(dark_rect.right() + 8.0, y - 13.0),
                    Vec2::new(96.0, 26.0),
                );
                if option_button(
                    ui,
                    dark_rect,
                    crate::tr!(model, "Dark", "深色"),
                    is_dark,
                    Some(Icon::Moon),
                    theme,
                )
                .clicked()
                    && !is_dark
                {
                    model.settings.theme = ThemeMode::Dark;
                    rt.applied_theme = None;
                    model.save_settings();
                }
                if option_button(
                    ui,
                    light_rect,
                    crate::tr!(model, "Light", "浅色"),
                    !is_dark,
                    Some(Icon::Sun),
                    theme,
                )
                .clicked()
                    && is_dark
                {
                    model.settings.theme = ThemeMode::Light;
                    rt.applied_theme = None;
                    model.save_settings();
                }

                y += 38.0;
                // 3. Theme pairs (7 curated OKLCH skins in a crisp 4-column grid)
                ui.painter().text(
                    Pos2::new(canvas.left(), y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Theme pair", "主题配色"),
                    FontId::proportional(crate::theme::SMALL),
                    p.text2,
                );
                ui.painter().text(
                    Pos2::new(canvas.left() + 160.0, y),
                    Align2::LEFT_CENTER,
                    crate::tr!(
                        model,
                        "One selection applies to dark and light.",
                        "一次选择同时应用于深色与浅色。"
                    ),
                    FontId::proportional(11.5),
                    p.text3,
                );
                let card_w = ((canvas.width()
                    - 12.0
                    - skin_gap * (skin_cols as f32 - 1.0))
                    / skin_cols as f32)
                    .max(98.0);
                let grid_top = y + 12.0;
                let mut chosen_skin = None;
                for (index, skin) in ThemeSkin::ALL.into_iter().enumerate() {
                    let col = index % skin_cols;
                    let row = index / skin_cols;
                    let card = Rect::from_min_size(
                        Pos2::new(
                            canvas.left() + col as f32 * (card_w + skin_gap),
                            grid_top + row as f32 * (skin_card_h + skin_gap),
                        ),
                        Vec2::new(card_w, skin_card_h),
                    );
                    let sid = ui.scope_id().with(("theme-card", skin.id()));
                    let response = ui.interact(card, sid, Sense::click());
                    let active = skin == current_skin;
                    let ht = crate::widgets::hover_t(
                        ui,
                        sid.with("hov"),
                        !active && response.hovered(),
                    );
                    let cr = CornerRadius::same(theme.style.control_radius);
                    let fill = if active {
                        p.selected_row
                    } else {
                        crate::widgets::mix_color(p.surface_card, p.hover, ht)
                    };
                    ui.painter().rect_filled(card, cr, fill);
                    let border_col = if active {
                        p.accent
                    } else {
                        crate::widgets::mix_color(p.border, p.border_strong, ht)
                    };
                    ui.painter().rect_stroke(
                        card,
                        cr,
                        Stroke::new(if active { 1.5 } else { 1.0 }, border_col),
                        StrokeKind::Inside,
                    );
                    crate::widgets::text_clipped(
                        ui.painter(),
                        Rect::from_min_max(
                            Pos2::new(card.left() + 8.0, card.top() + 2.0),
                            Pos2::new(card.right() - 14.0, card.top() + 20.0),
                        ),
                        crate::skins::display_name(skin, zh),
                        FontId::proportional(11.5),
                        if active { p.text } else { p.text2 },
                        Align2::LEFT_CENTER,
                    );
                    if active {
                        ui.painter().circle_filled(
                            Pos2::new(card.right() - 9.0, card.top() + 10.0),
                            3.0,
                            p.accent,
                        );
                    }
                    let preview_w = ((card.width() - 20.0) / 2.0).max(1.0);
                    let preview_h = (card.height() - 28.0).max(1.0);
                    let preview_y = card.top() + 22.0;
                    skin_card_preview(
                        ui.painter(),
                        Rect::from_min_size(
                            Pos2::new(card.left() + 6.0, preview_y),
                            Vec2::new(preview_w, preview_h),
                        ),
                        &crate::skins::palette_for(skin, true, current_scheme),
                    );
                    skin_card_preview(
                        ui.painter(),
                        Rect::from_min_size(
                            Pos2::new(card.left() + 14.0 + preview_w, preview_y),
                            Vec2::new(preview_w, preview_h),
                        ),
                        &crate::skins::palette_for(skin, false, current_scheme),
                    );
                    if response.clicked() {
                        chosen_skin = Some(skin);
                    }
                }
                if let Some(skin) = chosen_skin {
                    model.settings.set_skin(skin);
                    rt.applied_theme = None;
                    model.save_settings();
                }
                y = grid_top + skin_rows as f32 * (skin_card_h + skin_gap) + 14.0;

                // 4. Language
                ui.painter().text(
                    Pos2::new(canvas.left(), y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Language", "语言"),
                    FontId::proportional(crate::theme::SMALL),
                    p.text2,
                );
                let en_rect = Rect::from_min_size(
                    Pos2::new(canvas.left() + 160.0, y - 13.0),
                    Vec2::new(70.0, 26.0),
                );
                let zh_rect = Rect::from_min_size(
                    Pos2::new(en_rect.right() + 8.0, y - 13.0),
                    Vec2::new(70.0, 26.0),
                );
                let is_english = model.settings.language == Language::English;
                if option_button(ui, en_rect, "English", is_english, None, theme).clicked()
                    && !is_english
                {
                    model.set_language(Language::English);
                    rt.fonts_dirty = true;
                }
                if option_button(ui, zh_rect, "中文", !is_english, None, theme).clicked()
                    && is_english
                {
                    model.set_language(Language::Chinese);
                    rt.fonts_dirty = true;
                }

                y += 40.0;
                // 5. Interface font
                font_picker(
                    ui,
                    model,
                    rt,
                    theme,
                    FontPicker {
                        rect: canvas,
                        y,
                        label: crate::tr!(model, "Interface font", "界面字体"),
                        target: FontTarget::Ui,
                        monospaced_only: false,
                    },
                );

                y += 40.0;
                // 6. Minimap + Translucent chrome + Zen mode toggles
                ui.painter().text(
                    Pos2::new(canvas.left(), y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Minimap", "缩略图"),
                    FontId::proportional(crate::theme::SMALL),
                    p.text2,
                );
                let check =
                    Rect::from_center_size(Pos2::new(canvas.left() + 170.0, y), Vec2::splat(18.0));
                if checkbox(ui, check, model.ui.show_minimap, theme).clicked() {
                    model.ui.show_minimap = !model.ui.show_minimap;
                    model.settings.editor.show_minimap = model.ui.show_minimap;
                    model.save_settings();
                }

                y += 34.0;
                ui.painter().text(
                    Pos2::new(canvas.left(), y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Translucent chrome", "毛玻璃半透边栏"),
                    FontId::proportional(crate::theme::SMALL),
                    p.text2,
                );
                let trans_check =
                    Rect::from_center_size(Pos2::new(canvas.left() + 170.0, y), Vec2::splat(18.0));
                if checkbox(ui, trans_check, model.settings.window_translucency, theme).clicked() {
                    model.settings.window_translucency = !model.settings.window_translucency;
                    rt.applied_theme = None;
                    model.save_settings();
                }
                ui.painter().text(
                    Pos2::new(canvas.left() + 190.0, y),
                    Align2::LEFT_CENTER,
                    crate::tr!(
                        model,
                        "Used by Cupertino Craft style",
                        "应用于「静谧原生」风格"
                    ),
                    FontId::proportional(11.5),
                    p.text3,
                );

                y += 34.0;
                ui.painter().text(
                    Pos2::new(canvas.left(), y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Zen focus mode", "Zen 专注模式"),
                    FontId::proportional(crate::theme::SMALL),
                    p.text2,
                );
                let zen_check =
                    Rect::from_center_size(Pos2::new(canvas.left() + 170.0, y), Vec2::splat(18.0));
                if checkbox(ui, zen_check, model.ui.zen_mode, theme).clicked() {
                    model.ui.zen_mode = !model.ui.zen_mode;
                }
            });
        let current_offset = output.state.clamped_offset().y;
        ui.data_mut(|data| data.insert_temp(scroll_id, current_offset));
        let track = Rect::from_min_max(
            Pos2::new(body_rect.right() - 8.0, body_rect.top()),
            body_rect.max,
        );
        let mut next_offset = current_offset;
        if crate::widgets::scrollbar(
            ui,
            track,
            output.content_size.y,
            output.inner_rect.height(),
            &mut next_offset,
            theme,
        ) {
            ui.data_mut(|data| data.insert_temp(scroll_id, next_offset));
            ui.ctx().request_repaint();
        }
    });
}
