//! Find bar: query/options UI, match navigation and jump-to-match.

use super::prelude::*;

pub(super) fn draw_find(
    ui: &mut Ui,
    theme: &Theme,
    rect: Rect,
    project: &mut ProjectState,
    tab_id: u64,
    rt: &mut UiRuntime,
    lang: lazecode_core::Language,
) {
    let p = theme.palette;
    let Some(tab) = project.tab_mut_by_id(tab_id) else {
        return;
    };
    let TabKind::File(file_tab) = &mut tab.kind else {
        return;
    };
    let doc = &mut file_tab.doc;
    let replace_open = rt.find.replace_expanded;
    let panel_h = if replace_open { 106.0 } else { 74.0 };
    let panel = Rect::from_min_size(
        Pos2::new(rect.right() - 446.0, rect.top() + 8.0),
        Vec2::new(434.0, panel_h),
    );
    // The find bar floats above the code column, whose I-beam cursor was set
    // before this function. Reset the chrome to the native arrow here; the
    // query/replace TextEdits below set Text again where appropriate.
    if ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|pos| panel.contains(pos))
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
    }
    // Catch clicks/drags on empty background space of the floating find panel
    // before child controls so pointer events cannot fall through to the editor.
    ui.interact(
        panel,
        ui.scope_id().with("find-panel-bg"),
        Sense::CLICK | Sense::DRAG,
    );
    let r = theme.style.modal_radius.min(10);
    crate::overlays::dialog_shadow(ui.painter(), panel, theme, r as f32, 6.0, 20.0, 56);
    ui.painter()
        .rect_filled(panel, egui::CornerRadius::same(r), p.elev);
    ui.painter().rect_stroke(
        panel,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, p.border_strong),
        StrokeKind::Inside,
    );

    // Expand/collapse Replace row toggle chevron
    let chev_rect = Rect::from_center_size(
        Pos2::new(panel.left() + 14.0, panel.top() + 20.0),
        Vec2::splat(16.0),
    );
    let chev_resp = ui.interact(
        chev_rect,
        ui.scope_id().with("find-replace-toggle"),
        Sense::click(),
    );
    if chev_resp.hovered() {
        ui.painter()
            .rect_filled(chev_rect, egui::CornerRadius::same(4), p.hover);
    }
    paint_icon(
        ui.painter(),
        chev_rect.shrink(3.0),
        if replace_open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        p.text3,
    );
    if chev_resp.clicked() {
        rt.find.replace_expanded = !replace_open;
    }

    // Row 1: Find input + count + close button
    let input_rect = Rect::from_min_size(
        Pos2::new(panel.left() + 26.0, panel.top() + 8.0),
        Vec2::new(panel.width() - 60.0, 24.0),
    );
    crate::widgets::input_frame(ui.painter(), input_rect, false, theme);
    let query_rect = Rect::from_min_max(
        Pos2::new(input_rect.left() + 8.0, input_rect.top() + 2.0),
        Pos2::new(input_rect.right() - 70.0, input_rect.bottom() - 2.0),
    );
    let response = ui.put(
        query_rect,
        TextEdit::singleline(&mut rt.find.query)
            .frame(egui::Frame::NONE)
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(crate::i18n::t(lang, "Find", "查找"))
            .font(FontId::proportional(12.5)),
    );
    if rt.find.focus_requested {
        response.request_focus();
        rt.find.focus_requested = false;
    }
    let signature = format!(
        "{}|{}|{}|{}|{}|{}",
        tab_id,
        rt.find.query,
        rt.find.case_sensitive,
        rt.find.regex,
        rt.find.whole_word,
        doc.revision
    );
    if signature != rt.find.last_signature {
        rt.find.last_signature = signature;
        rt.find.matches = doc.find_all(
            &rt.find.query,
            MatchOptions {
                case_sensitive: rt.find.case_sensitive,
                regex: rt.find.regex,
                whole_word: rt.find.whole_word,
            },
        );
        rt.find.index = 0;
        if !rt.find.matches.is_empty() && !rt.find.query.is_empty() {
            jump_to_match(doc, rt);
        }
    }
    let count = rt.find.matches.len();
    let enter_step =
        (response.has_focus() || response.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
    if enter_step {
        if count > 0 {
            let shift = ui.input(|i| i.modifiers.shift);
            rt.find.index = if shift {
                (rt.find.index + count - 1) % count
            } else {
                (rt.find.index + 1) % count
            };
            jump_to_match(doc, rt);
        }
        response.request_focus();
    }
    ui.painter().text(
        Pos2::new(input_rect.right() - 60.0, input_rect.center().y),
        Align2::LEFT_CENTER,
        if count > 0 {
            format!("{} / {}", (rt.find.index % count) + 1, count)
        } else if rt.find.query.is_empty() {
            String::new()
        } else {
            "0".to_string()
        },
        FontId::monospace(11.5),
        p.text3,
    );
    let close = Rect::from_center_size(
        Pos2::new(panel.right() - 18.0, panel.top() + 20.0),
        Vec2::splat(18.0),
    );
    let close_response = ui.interact(close, ui.scope_id().with("find-close"), Sense::click());
    paint_icon(ui.painter(), close.shrink(3.0), Icon::X, p.text3);
    if close_response.clicked() {
        rt.find.open = false;
    }

    // Row 2: Replace input + [Replace] + [Replace All] (collapsible via ⌘R / chevron)
    if replace_open {
        let replace_rect = Rect::from_min_size(
            Pos2::new(panel.left() + 26.0, panel.top() + 38.0),
            Vec2::new(panel.width() - 192.0, 24.0),
        );
        crate::widgets::input_frame(ui.painter(), replace_rect, false, theme);
        let field = Rect::from_min_max(
            Pos2::new(replace_rect.left() + 8.0, replace_rect.top() + 2.0),
            Pos2::new(replace_rect.right() - 8.0, replace_rect.bottom() - 2.0),
        );
        ui.put(
            field,
            TextEdit::singleline(&mut rt.find.replacement)
                .frame(egui::Frame::NONE)
                .align(egui::Align2::LEFT_CENTER)
                .hint_text(crate::i18n::t(lang, "Replace", "替换为"))
                .font(FontId::proportional(12.5)),
        );

        let replace_btn_rect = Rect::from_min_size(
            Pos2::new(replace_rect.right() + 6.0, panel.top() + 38.0),
            Vec2::new(72.0, 24.0),
        );
        if secondary_button(
            ui,
            replace_btn_rect,
            crate::i18n::t(lang, "Replace", "替换"),
            None,
            theme,
        )
        .clicked()
            && count > 0
        {
            if let Some((start, end)) = rt.find.matches.get(rt.find.index).copied() {
                doc.replace_match_with_options(
                    start,
                    end,
                    &rt.find.query,
                    &rt.find.replacement,
                    MatchOptions {
                        case_sensitive: rt.find.case_sensitive,
                        regex: rt.find.regex,
                        whole_word: rt.find.whole_word,
                    },
                );
                rt.find.last_signature.clear();
            }
        }

        let replace_all_rect = Rect::from_min_size(
            Pos2::new(replace_btn_rect.right() + 6.0, panel.top() + 38.0),
            Vec2::new(82.0, 24.0),
        );
        if secondary_button(
            ui,
            replace_all_rect,
            crate::i18n::t(lang, "Replace all", "全部替换"),
            None,
            theme,
        )
        .clicked()
        {
            doc.replace_all(
                &rt.find.query,
                &rt.find.replacement,
                MatchOptions {
                    case_sensitive: rt.find.case_sensitive,
                    regex: rt.find.regex,
                    whole_word: rt.find.whole_word,
                },
            );
            rt.find.last_signature.clear();
        }
    }

    // Row 3: Toggles (Aa, ab, .*) + Prev (↑) / Next (↓)
    let controls_y = if replace_open {
        panel.top() + 72.0
    } else {
        panel.top() + 40.0
    };
    let mut x = input_rect.left();
    for (label, active, id) in [
        ("Aa", rt.find.case_sensitive, "case"),
        ("ab", rt.find.whole_word, "word"),
        (".*", rt.find.regex, "regex"),
    ] {
        let toggle = Rect::from_min_size(Pos2::new(x, controls_y), Vec2::new(28.0, 22.0));
        x += 32.0;
        let response = ui.interact(
            toggle,
            ui.scope_id().with(("find-toggle", id)),
            Sense::click(),
        );
        ui.painter().rect_filled(
            toggle,
            egui::CornerRadius::same(4),
            if active {
                p.accent_soft
            } else {
                Color32::TRANSPARENT
            },
        );
        ui.painter().text(
            toggle.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace(11.5),
            if active { p.accent } else { p.text3 },
        );
        if response.clicked() {
            match id {
                "case" => rt.find.case_sensitive = !rt.find.case_sensitive,
                "word" => rt.find.whole_word = !rt.find.whole_word,
                _ => rt.find.regex = !rt.find.regex,
            }
            rt.find.last_signature.clear();
        }
    }
    let nav_rect = Rect::from_min_size(
        Pos2::new(input_rect.left() + 106.0, controls_y),
        Vec2::new(28.0, 22.0),
    );
    if secondary_button(ui, nav_rect, "↑", None, theme).clicked() && count > 0 {
        rt.find.index = (rt.find.index + count - 1) % count;
        jump_to_match(doc, rt);
    }
    let nav_rect2 = Rect::from_min_size(
        Pos2::new(nav_rect.right() + 4.0, controls_y),
        Vec2::new(28.0, 22.0),
    );
    if secondary_button(ui, nav_rect2, "↓", None, theme).clicked() && count > 0 {
        rt.find.index = (rt.find.index + 1) % count;
        jump_to_match(doc, rt);
    }
    let _ = (rect, tab_id);
}

pub(super) fn jump_to_match(doc: &mut Document, rt: &mut UiRuntime) {
    if let Some((start, end)) = rt.find.matches.get(rt.find.index).copied() {
        doc.selection = Some(Selection {
            anchor: start,
            head: end,
        });
        doc.cursor = end;
        if start.line < doc.scroll_line as usize || start.line > doc.scroll_line as usize + 30 {
            doc.scroll_line = (start.line.saturating_sub(6)) as f32;
        }
    }
}
