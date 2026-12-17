//! File-tab rendering: lines, gutter, cursor/selection painting, minimap.

use super::*;

pub(super) fn draw_file(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    index: usize,
    tab_id: u64,
) {
    let p = theme.palette;
    let (is_md, md_mode, annotate, blame) = {
        let Some(tab) = model.projects[index].tab_by_id(tab_id) else {
            return;
        };
        let TabKind::File(file) = &tab.kind else {
            return;
        };
        let is_md = file
            .doc
            .path
            .extension()
            .is_some_and(|ext| ext == "md" || ext == "markdown");
        (is_md, file.md_mode, file.annotate, file.blame.clone())
    };

    if is_md && md_mode == lazecode_core::MarkdownViewMode::Preview {
        let revision = {
            let Some(tab) = model.projects[index].tab_by_id(tab_id) else {
                return;
            };
            let TabKind::File(file) = &tab.kind else {
                return;
            };
            let rev = file.doc.revision;
            if rt
                .md_text_cache
                .as_ref()
                .is_none_or(|(id, r, _)| *id != tab_id || *r != rev)
            {
                rt.md_text_cache = Some((tab_id, rev, file.doc.rope.to_string()));
            }
            rev
        };
        let _ = revision;
        let text = rt
            .md_text_cache
            .take()
            .map(|(_, _, text)| text)
            .unwrap_or_default();
        draw_markdown_view(ui, rt, p, theme, rect, &text, tab_id);
        rt.md_text_cache = Some((tab_id, revision, text));
        return;
    }

    if is_md && md_mode == lazecode_core::MarkdownViewMode::Split {
        let half_w = ((rect.width() - 1.0) / 2.0).floor();
        let left_rect = Rect::from_min_size(rect.min, Vec2::new(half_w, rect.height()));
        let right_rect = Rect::from_min_size(
            Pos2::new(rect.min.x + half_w + 1.0, rect.min.y),
            Vec2::new(half_w, rect.height()),
        );
        ui.painter().vline(
            rect.min.x + half_w + 0.5,
            rect.y_range(),
            Stroke::new(1.0, p.border_soft),
        );

        draw_file_inner(
            ui, model, rt, theme, left_rect, index, tab_id, annotate, &blame,
        );

        let revision = {
            let Some(tab) = model.projects[index].tab_by_id(tab_id) else {
                return;
            };
            let TabKind::File(file) = &tab.kind else {
                return;
            };
            let rev = file.doc.revision;
            if rt
                .md_text_cache
                .as_ref()
                .is_none_or(|(id, r, _)| *id != tab_id || *r != rev)
            {
                rt.md_text_cache = Some((tab_id, rev, file.doc.rope.to_string()));
            }
            rev
        };
        let text = rt
            .md_text_cache
            .take()
            .map(|(_, _, text)| text)
            .unwrap_or_default();
        draw_markdown_view(ui, rt, p, theme, right_rect, &text, tab_id);
        rt.md_text_cache = Some((tab_id, revision, text));
        return;
    }

    draw_file_inner(ui, model, rt, theme, rect, index, tab_id, annotate, &blame);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_file_inner(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    index: usize,
    tab_id: u64,
    annotate: bool,
    blame: &Option<Vec<lazecode_git::BlameLine>>,
) {
    let p = theme.palette;
    let settings = model.settings.editor.clone();
    let Some(path) = model
        .projects
        .get(index)
        .and_then(|project| project.tab_by_id(tab_id))
        .and_then(|tab| match &tab.kind {
            TabKind::File(file) => Some(file.doc.path.clone()),
            _ => None,
        })
    else {
        return;
    };
    if rt
        .lsp
        .completion
        .as_ref()
        .is_some_and(|state| state.tab_id != tab_id)
    {
        if let Some(state) = rt.lsp.completion.take() {
            if let Some(id) = state.request {
                model.lsp.cancel(id);
            }
        }
    }
    if rt
        .lsp
        .symbols
        .as_ref()
        .is_some_and(|state| state.tab_id != tab_id)
    {
        if let Some(state) = rt.lsp.symbols.take() {
            if let Some(id) = state.request {
                model.lsp.cancel(id);
            }
        }
    }
    let diagnostics = model.lsp.diagnostics(&path);
    let (font_size, tab_width, line_numbers, current_line, minimap) = (
        settings.font_size,
        settings.tab_width,
        settings.show_line_numbers,
        settings.highlight_current_line,
        model.ui.show_minimap,
    );
    let line_h = (font_size * theme.style.editor_line_height_mult)
        .round()
        .max(18.0);
    let char_w = mono_char_width(ui.ctx(), font_size);
    let font = FontId::monospace(font_size);

    let annotate_w = if annotate { 130.0 } else { 0.0 };
    let pad_left = theme.style.editor_content_pad;
    let gutter_w = (if line_numbers { GUTTER } else { 10.0 }) + annotate_w + pad_left * 0.5;
    let minimap_w = if minimap { theme.style.minimap_w } else { 0.0 };
    let content = Rect::from_min_max(
        Pos2::new(rect.left() + gutter_w + pad_left * 0.5, rect.top()),
        Pos2::new(rect.right() - SCROLLBAR_W - minimap_w, rect.bottom()),
    );
    let gutter = Rect::from_min_max(
        Pos2::new(rect.left(), rect.top()),
        Pos2::new(rect.left() + gutter_w, rect.bottom()),
    );
    let minimap_rect = Rect::from_min_max(
        Pos2::new(rect.right() - SCROLLBAR_W - minimap_w, rect.top()),
        Pos2::new(rect.right() - SCROLLBAR_W, rect.bottom()),
    );
    if theme.style.island_radius == 0 {
        ui.painter().rect_filled(gutter, 0.0, p.editor);
    }
    ui.painter().vline(
        gutter.right() - 0.5,
        gutter.y_range(),
        Stroke::new(1.0, p.hairline),
    );
    if minimap {
        ui.painter()
            .rect_filled(minimap_rect, 0.0, p.editor.gamma_multiply(0.98));
        ui.painter().vline(
            minimap_rect.left() + 0.5,
            minimap_rect.y_range(),
            Stroke::new(1.0, p.border_soft),
        );
    }

    let focused = rt.editor_focus == Some(tab_id);
    let mut focus_editor = false;
    let window_focused = crate::widgets::window_focused(ui.ctx());
    let now_t = ui.input(|input| input.time);
    let (blink_visible, blink_delay) =
        crate::widgets::cursor_blink_state(now_t - rt.editor_cursor_moved_at.unwrap_or(0.0));
    if focused && window_focused {
        // Schedule the exact next blink edge so the cursor never drifts.
        ui.ctx().request_repaint_after(blink_delay);
    }
    // A modal surface owns the keyboard even without a text field; otherwise
    // typing would edit the focused buffer behind it.
    let overlays_open = rt.blocks_input(model);
    // Popover submenus do not block typing, but they are still drawn above the
    // code and must not inherit its I-beam cursor.
    let cursor_blocked = overlays_open || rt.tree_submenu.is_some() || rt.branch_submenu.is_some();
    let mut pending: Vec<Command> = Vec::new();
    let mut hover_cursor: Option<Cursor> = None;
    let mut diag_tooltip: Option<(String, lazecode_core::lsp::DiagnosticSeverity)> = None;

    {
        let project = &mut model.projects[index];
        let Some(tab) = project.tab_mut_by_id(tab_id) else {
            return;
        };
        let TabKind::File(file_tab) = &mut tab.kind else {
            return;
        };
        let doc = &mut file_tab.doc;
        let mut lines = doc.line_count();
        let view_h = content.height();
        let visible_rows = (view_h / line_h).ceil() as usize + 2;
        let scroll_offset = doc.scroll_line * line_h;
        let mut max_scroll = ((lines as f32 * line_h) - view_h).max(0.0);
        doc.scroll_line = (scroll_offset / line_h).clamp(0.0, max_scroll / line_h);
        let mut first = doc.scroll_line.floor() as usize;
        let mut last = (first + visible_rows).min(lines.saturating_sub(1));
        doc.ensure_highlight(
            first.saturating_sub(20),
            (last + 20).min(lines.saturating_sub(1)),
        );

        let input_rect = Rect::from_min_max(
            Pos2::new(gutter.left(), rect.top()),
            Pos2::new(minimap_rect.left(), rect.bottom()),
        );
        let response = ui.interact(
            input_rect,
            ui.scope_id().with(("editor", tab_id)),
            Sense::click_and_drag(),
        );
        // Only the code column is a text surface. The gutter/annotations and
        // the padding strip use the native arrow; `content` excludes both.
        // A raw containment check (rather than `Response::hovered`) keeps the
        // I-beam over code when a transparent editor-area interaction exists;
        // editor-local popups (find bar, completion list) paint their own
        // arrow afterwards.
        if !cursor_blocked {
            if let Some(pos) = ui.input(|input| input.pointer.hover_pos()) {
                if content.contains(pos) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                } else if input_rect.contains(pos) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
                }
            }
        }
        if overlays_open {
            if rt.editor_drag == Some(tab_id) {
                rt.editor_drag = None;
            }
        } else {
            let (
                primary_pressed,
                primary_down,
                primary_released,
                shift,
                command,
                latest_pos,
                escape_pressed,
                dt,
            ) = ui.input(|input| {
                (
                    input.pointer.primary_pressed(),
                    input.pointer.primary_down(),
                    input.pointer.primary_released(),
                    input.modifiers.shift,
                    input.modifiers.command,
                    input.pointer.latest_pos(),
                    input.key_pressed(Key::Escape),
                    input.stable_dt,
                )
            });
            let pointer = response.interact_pointer_pos();
            let focus_and_place = |rt: &mut UiRuntime,
                                   doc: &mut Document,
                                   pos: Option<Pos2>,
                                   extend: bool,
                                   goto: bool| {
                rt.set_editor_focus(tab_id);
                UiRuntime::clear_egui_focus(ui.ctx());
                rt.editor_cursor_moved_at = Some(now_t);
                if let Some(pos) = pos {
                    let cursor = cursor_from_pos(
                        ui.ctx(),
                        pos,
                        content,
                        gutter.right(),
                        doc,
                        &font,
                        theme,
                        line_h,
                        tab_width,
                    );
                    doc.set_cursor(cursor, extend);
                    if goto {
                        rt.lsp.goto_request = Some((tab_id, cursor));
                    }
                }
            };
            let focus_and_select_word =
                |rt: &mut UiRuntime, doc: &mut Document, pos: Option<Pos2>| {
                    rt.set_editor_focus(tab_id);
                    UiRuntime::clear_egui_focus(ui.ctx());
                    rt.editor_cursor_moved_at = Some(now_t);
                    if let Some(pos) = pos {
                        let cursor = cursor_from_pos(
                            ui.ctx(),
                            pos,
                            content,
                            gutter.right(),
                            doc,
                            &font,
                            theme,
                            line_h,
                            tab_width,
                        );
                        select_word(doc, cursor);
                    }
                };

            let was_dragging = rt.editor_drag == Some(tab_id);
            if response.is_pointer_button_down_on() && primary_pressed {
                focus_editor = true;
                focus_and_place(rt, doc, pointer, shift, false);
                rt.editor_drag = Some(tab_id);
            } else if was_dragging && escape_pressed {
                rt.editor_drag = None;
            } else if response.double_clicked() {
                focus_editor = true;
                focus_and_select_word(rt, doc, pointer);
                if was_dragging {
                    rt.editor_drag = None;
                }
            } else if response.clicked_by(egui::PointerButton::Primary) {
                focus_editor = true;
                focus_and_place(rt, doc, pointer, shift, command);
                if was_dragging {
                    rt.editor_drag = None;
                }
            } else if was_dragging {
                if primary_down || primary_released {
                    focus_editor = true;
                    let drag_pos = pointer.or(latest_pos);
                    if let Some(pos) = drag_pos {
                        if primary_down {
                            auto_scroll_editor_drag(
                                ui, doc, pos, content, line_h, char_w, &font, theme, tab_width,
                                max_scroll, dt,
                            );
                        }
                    }
                    focus_and_place(rt, doc, drag_pos, true, false);
                    if primary_released {
                        if doc.selection.is_some_and(|s| s.anchor == s.head) {
                            doc.selection = None;
                        }
                        rt.editor_drag = None;
                    }
                } else {
                    rt.editor_drag = None;
                }
            }

            if response.secondary_clicked() {
                focus_editor = true;
                rt.set_editor_focus(tab_id);
                UiRuntime::clear_egui_focus(ui.ctx());
                let path_str = doc.path.to_string_lossy().to_string();
                let anchor = ui
                    .input(|i| i.pointer.hover_pos())
                    .map(|p| Rect::from_min_size(p, Vec2::splat(1.0)))
                    .unwrap_or(input_rect);
                rt.open_menu(
                    crate::runtime::MenuKind::EditorContext { project: index },
                    anchor,
                    Some(path_str),
                );
            }
            // Wheel scrolling.
            if response.hovered() {
                let (dy, dx, shift) = ui.input(|input| {
                    (
                        input.smooth_scroll_delta.y,
                        input.smooth_scroll_delta.x,
                        input.modifiers.shift,
                    )
                });
                if dy.abs() > 0.0 || dx.abs() > 0.0 {
                    if shift {
                        doc.scroll_x = (doc.scroll_x - dy).max(0.0);
                    } else {
                        doc.scroll_line = (doc.scroll_line - dy / line_h)
                            .clamp(0.0, (max_scroll / line_h).max(0.0));
                        doc.scroll_x = (doc.scroll_x - dx).max(0.0);
                    }
                }
            }
        }

        // `text_edit_focused` (not `egui_wants_keyboard_input`): egui's Tab
        // navigation moving focus onto some button must not mute the editor.
        if focused && !overlays_open && !ui.ctx().text_edit_focused() {
            let prev_cursor = doc.cursor;
            let prev_rev = doc.revision;
            let prev_dirty = doc.dirty;
            handle_editor_input(ui, doc, &mut pending, tab_id, rt);
            if doc.cursor != prev_cursor || !pending.is_empty() || !rt.ime_preedit.is_empty() {
                rt.editor_cursor_moved_at = Some(now_t);
            }
            if doc.dirty != prev_dirty {
                ui.ctx().request_repaint();
            }
            if doc.revision != prev_rev {
                lines = doc.line_count();
                max_scroll = ((lines as f32 * line_h) - view_h).max(0.0);
                doc.scroll_line = doc.scroll_line.clamp(0.0, max_scroll / line_h);
                first = doc.scroll_line.floor() as usize;
                last = (first + visible_rows).min(lines.saturating_sub(1));
                doc.ensure_highlight(
                    first.saturating_sub(20),
                    (last + 20).min(lines.saturating_sub(1)),
                );
            }
        }

        let scroll_rect =
            Rect::from_min_max(Pos2::new(rect.right() - SCROLLBAR_W, rect.top()), rect.max);
        let mut offset = doc.scroll_line * line_h;
        if crate::widgets::scrollbar(
            ui,
            scroll_rect,
            lines as f32 * line_h,
            view_h,
            &mut offset,
            theme,
        ) {
            doc.scroll_line = (offset / line_h).clamp(0.0, (max_scroll / line_h).max(0.0));
        }

        // Text is clipped to the content column; the gutter needs its own clip
        // because it lives to the left of `content`.
        let painter = ui.painter().with_clip_rect(content);
        let gutter_painter = ui.painter().with_clip_rect(gutter);
        let sel = doc.selection_char_range();
        let cursor = doc.cursor;
        let scroll_line = doc.scroll_line;
        let scroll_x = doc.scroll_x;
        let tab_w = tab_width.max(1);
        for line_index in first..=last {
            let y = content.top() + (line_index as f32 - scroll_line) * line_h;
            let text = doc.line_content(line_index);
            let line_layout = layout_line(
                ui.ctx(),
                &text,
                doc.highlighter.spans(line_index),
                &font,
                theme,
                tab_w,
            );
            if line_index == first && scroll_line.fract() > 0.0 {
                // still draw; clipping handles the partial row
            }
            if current_line && line_index == cursor.line && focused {
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(gutter.left(), y),
                        Pos2::new(rect.right() - SCROLLBAR_W, y + line_h),
                    ),
                    0.0,
                    p.current_line,
                );
            }
            if rt.find.open && !rt.find.matches.is_empty() {
                let active_idx = rt.find.index % rt.find.matches.len();
                for (mi, &(m_start, m_end)) in rt.find.matches.iter().enumerate() {
                    if m_end.line < line_index || m_start.line > line_index {
                        continue;
                    }
                    let c0 = if m_start.line == line_index {
                        m_start.col
                    } else {
                        0
                    };
                    let c1 = if m_end.line == line_index {
                        m_end.col
                    } else {
                        doc.line_content_len(line_index)
                    };
                    if c0 < c1 {
                        let x0 = line_layout.x_at(c0);
                        let x1 = line_layout.x_at(c1);
                        let m_rect = Rect::from_min_size(
                            Pos2::new(content.left() + x0 - scroll_x, y),
                            Vec2::new((x1 - x0).max(2.0), line_h),
                        );
                        let is_cur = mi == active_idx;
                        painter.rect_filled(
                            m_rect,
                            egui::CornerRadius::same(2),
                            p.amber.gamma_multiply(if is_cur { 0.34 } else { 0.18 }),
                        );
                        if is_cur {
                            painter.rect_stroke(
                                m_rect,
                                egui::CornerRadius::same(2),
                                Stroke::new(1.0, p.amber),
                                StrokeKind::Inside,
                            );
                        }
                    }
                }
            }
            if let Some((start, end)) = sel {
                let line_start = doc.rope.line_to_char(line_index);
                let line_len = doc.line_content_len(line_index);
                let a = start.max(line_start);
                let b = end.min(line_start + line_len);
                if a < b {
                    let x0 = line_layout.x_at(a - line_start);
                    let x1 = line_layout.x_at(b - line_start);
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(content.left() + x0 - scroll_x, y),
                            Vec2::new((x1 - x0).max(2.0), line_h),
                        ),
                        0.0,
                        p.selection,
                    );
                }
            }
            if annotate {
                if let Some(blame_lines) = blame {
                    if let Some(bl) = blame_lines.get(line_index) {
                        gutter_painter.text(
                            Pos2::new(gutter.left() + 6.0, y + line_h * 0.5),
                            Align2::LEFT_CENTER,
                            format!("{} {}", bl.short, bl.author),
                            FontId::monospace(11.0),
                            p.accent,
                        );
                    }
                }
            }
            if line_numbers {
                gutter_painter.text(
                    Pos2::new(gutter.right() - 10.0, y + line_h * 0.5),
                    Align2::RIGHT_CENTER,
                    (line_index + 1).to_string(),
                    FontId::monospace((font_size - 1.5).max(11.5)),
                    if line_index == cursor.line && focused {
                        p.text3
                    } else {
                        p.text3.gamma_multiply(0.72)
                    },
                );
            }
            paint_line_layout(
                &painter,
                &line_layout,
                content.left() - scroll_x,
                y + line_h * 0.5,
            );
            // LSP diagnostics: one underline per diagnostic per visible line.
            // Multi-line ranges clip to the current row.
            if !diagnostics.is_empty() {
                let text_len = text.chars().count();
                let line_u32 = line_index as u32;
                for diagnostic in diagnostics {
                    let start = diagnostic.range.start;
                    let end = diagnostic.range.end;
                    if line_u32 < start.line || line_u32 > end.line {
                        continue;
                    }
                    let start_col = if line_u32 == start.line {
                        lazecode_text::lsp::char_col_for_utf16(&text, start.character)
                    } else {
                        0
                    }
                    .min(text_len);
                    let mut end_col = if line_u32 == end.line {
                        lazecode_text::lsp::char_col_for_utf16(&text, end.character)
                    } else {
                        text_len
                    }
                    .min(text_len);
                    if end_col <= start_col {
                        if start.line != end.line {
                            continue;
                        }
                        end_col = (start_col + 1).min(text_len);
                    }
                    let x0 = (content.left() + line_layout.x_at(start_col) - scroll_x)
                        .max(content.left());
                    let x1 = (content.left() + line_layout.x_at(end_col) - scroll_x)
                        .max(x0 + 2.0)
                        .min(content.right());
                    if x1 <= content.left() || x0 >= content.right() {
                        continue;
                    }
                    let y_line = y + line_h - 2.0;
                    painter.line_segment(
                        [Pos2::new(x0, y_line), Pos2::new(x1, y_line)],
                        Stroke::new(
                            1.5,
                            crate::lsp_ui::diagnostic_color(theme, diagnostic.severity),
                        ),
                    );
                }
            }
            let leading_spaces = text.chars().take_while(|c| *c == ' ').count();
            let leading_tabs = text.chars().take_while(|c| *c == '\t').count();
            let total_indent_cols = leading_tabs * tab_w + leading_spaces;
            if total_indent_cols >= tab_w {
                for col in (tab_w..total_indent_cols).step_by(tab_w) {
                    let gx = content.left() + col as f32 * char_w - scroll_x;
                    if gx >= content.left() && gx <= content.right() {
                        painter.vline(
                            gx,
                            egui::Rangef::new(y, y + line_h),
                            Stroke::new(1.0, p.hairline),
                        );
                    }
                }
            }
        }

        // Cursor + preedit + IME activation.
        if focused && !overlays_open {
            let line = cursor.line.min(lines.saturating_sub(1));
            let line_text = doc.line_content(line);
            let line_layout = layout_line(
                ui.ctx(),
                &line_text,
                doc.highlighter.spans(line),
                &font,
                theme,
                tab_w,
            );
            let x = content.left() + line_layout.x_at(cursor.col) - doc.scroll_x;
            let y = content.top() + (line as f32 - doc.scroll_line) * line_h;
            let cursor_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(char_w, line_h));
            if let Some(state) = rt.lsp.completion.as_mut() {
                if state.tab_id == tab_id {
                    state.anchor = Pos2::new(x, y);
                }
            }
            ui.ctx().output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Normal,
                    rect: content,
                    cursor_rect,
                    should_interrupt_composition: false,
                });
            });
            if y + line_h > content.top() && y < content.bottom() && x >= content.left() - 1.0 {
                if !window_focused {
                    ui.painter().rect_filled(
                        Rect::from_min_size(Pos2::new(x, y + 1.0), Vec2::new(1.8, line_h - 2.0)),
                        0.0,
                        p.accent.gamma_multiply(0.45),
                    );
                } else if blink_visible || !rt.ime_preedit.is_empty() {
                    ui.painter().rect_filled(
                        Rect::from_min_size(Pos2::new(x, y + 1.0), Vec2::new(1.8, line_h - 2.0)),
                        0.0,
                        p.accent,
                    );
                }
                if !rt.ime_preedit.is_empty() {
                    let preedit =
                        ui.painter()
                            .layout_no_wrap(rt.ime_preedit.clone(), font.clone(), p.text);
                    let preedit_size = preedit.size();
                    let preedit_left = x;
                    let preedit_bottom = y + line_h - 1.0;
                    ui.painter().galley(
                        Pos2::new(x, y + line_h * 0.5 - preedit_size.y * 0.5),
                        preedit,
                        p.text,
                    );
                    ui.painter().line_segment(
                        [
                            Pos2::new(preedit_left, preedit_bottom),
                            Pos2::new(preedit_left + preedit_size.x, preedit_bottom),
                        ],
                        Stroke::new(1.0, p.accent),
                    );
                }
            }
        }

        if minimap {
            draw_minimap(ui, doc, theme, minimap_rect, view_h, line_h);
        }
        if !overlays_open {
            hover_cursor = ui
                .input(|input| input.pointer.hover_pos())
                .filter(|pos| content.contains(*pos) && !ui.input(|input| input.pointer.any_down()))
                .map(|pos| {
                    cursor_from_pos(
                        ui.ctx(),
                        pos,
                        content,
                        gutter.right(),
                        doc,
                        &font,
                        theme,
                        line_h,
                        tab_w,
                    )
                });
        }
        if let Some(cursor) = hover_cursor {
            diag_tooltip = crate::lsp_ui::diagnostic_at(doc, diagnostics, cursor)
                .map(|diagnostic| (diagnostic.message.clone(), diagnostic.severity));
        }
        let _ = MONO;
    }

    if focus_editor {
        rt.focus_list_region(model, crate::runtime::ActiveListRegion::Editor);
    }
    for command in pending {
        model.queue(command);
    }
    crate::lsp_ui::update_hover(ui.ctx(), model, rt, tab_id, hover_cursor);
    if rt
        .lsp
        .hover
        .as_ref()
        .and_then(|state| state.result.as_ref())
        .is_none()
    {
        if let Some((message, severity)) = diag_tooltip {
            let color = crate::lsp_ui::diagnostic_color(theme, severity);
            egui::Tooltip::always_open(
                ui.ctx().clone(),
                ui.layer_id(),
                egui::Id::unique(("lsp-diagnostic", tab_id)),
                egui::PopupAnchor::Pointer,
            )
            .show(|ui| {
                ui.set_max_width(520.0);
                ui.label(egui::RichText::new(message).size(12.0).color(color));
            });
        }
    }
    let _ = (p, rect, tab_id);
    // Find overlay sits above the text and animates smoothly on open/close.
    let find_t = crate::motion::ease_out_cubic(crate::motion::anim_bool(
        ui.ctx(),
        crate::motion::id(("anim-find-bar", tab_id)),
        rt.find.open,
        crate::motion::MODAL_SECS,
    ));
    if find_t > 0.02 {
        let clip = ui.clip_rect();
        let mut overlay =
            egui::UiBuilder::new().max_rect(rect).id_salt("find-overlay");
        if !rt.find.open {
            overlay = overlay.disabled();
        }
        ui.scope_builder(overlay, |sub| {
            sub.set_clip_rect(clip);
            sub.multiply_opacity(find_t);
            draw_find(
                sub,
                theme,
                rect,
                &mut model.projects[index],
                tab_id,
                rt,
                model.settings.language,
                find_t,
            );
        });
    }
}

/// A single editor line laid out with the font's real glyph metrics.
///
/// The editor used to position text, selections and the caret on a
/// `unicode-width` grid (`CJK = 2 × monospace cell`). On macOS the CJK
/// fallback fonts (PingFang/Hiragino) advance by one em, which is narrower
/// than two Menlo cells, so the rendered line ended before the grid cursor and
/// every CJK character added another sliver of phantom trailing space. Laying
/// the line out through egui keeps painting, highlights, hit-testing and the
/// caret on the same measured coordinates.
struct LineLayout {
    galley: Option<std::sync::Arc<egui::Galley>>,
    /// Caret x offset (relative to the line start) for every source character
    /// boundary, including the end of the line.
    x: Vec<f32>,
}

impl LineLayout {
    fn x_at(&self, col: usize) -> f32 {
        let last = self.x.len().saturating_sub(1);
        self.x.get(col.min(last)).copied().unwrap_or(0.0)
    }

    fn width(&self) -> f32 {
        self.x.last().copied().unwrap_or(0.0)
    }

    /// Source column whose caret boundary is closest to `x`.
    fn col_at_x(&self, x: f32) -> usize {
        if self.x.len() <= 1 {
            return 0;
        }
        let index = self.x.partition_point(|&boundary| boundary < x);
        if index == 0 {
            0
        } else if index >= self.x.len() {
            self.x.len() - 1
        } else if x - self.x[index - 1] <= self.x[index] - x {
            index - 1
        } else {
            index
        }
    }
}

fn layout_line(
    ctx: &egui::Context,
    text: &str,
    spans: &[HighlightSpan],
    font: &FontId,
    theme: &Theme,
    tab_width: usize,
) -> LineLayout {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut kinds = vec![TokenKind::Text; len];
    for span in spans {
        for kind in kinds.iter_mut().take(span.end.min(len)).skip(span.start) {
            *kind = span.kind;
        }
    }

    let mut job = egui::text::LayoutJob::default();
    job.wrap = egui::text::TextWrapping::no_max_width();
    job.break_on_newline = false;
    let mut source_to_expanded = Vec::with_capacity(len + 1);
    source_to_expanded.push(0usize);
    let mut expanded_chars = 0usize;
    let mut visual = 0usize;
    let mut index = 0usize;
    while index < len {
        let kind = kinds[index];
        let mut run = String::new();
        while index < len && kinds[index] == kind {
            let ch = chars[index];
            if ch == '\t' {
                let width = tab_width.max(1) - (visual % tab_width.max(1));
                for _ in 0..width {
                    run.push(' ');
                    expanded_chars += 1;
                }
                visual += width;
            } else {
                run.push(ch);
                expanded_chars += 1;
                visual += unicode_width::UnicodeWidthChar::width(ch)
                    .unwrap_or(1)
                    .max(1);
            }
            source_to_expanded.push(expanded_chars);
            index += 1;
        }
        if !run.is_empty() {
            job.append(
                &run,
                0.0,
                egui::TextFormat {
                    font_id: font.clone(),
                    color: token_color(kind, theme),
                    ..Default::default()
                },
            );
        }
    }

    if expanded_chars == 0 {
        return LineLayout {
            galley: None,
            x: vec![0.0],
        };
    }
    let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
    let x = source_to_expanded
        .into_iter()
        .map(|col| {
            if galley.rows.is_empty() {
                0.0
            } else {
                galley.pos_from_cursor(egui::text::CCursor::new(col)).left()
            }
        })
        .collect();
    LineLayout {
        galley: Some(galley),
        x,
    }
}

fn paint_line_layout(painter: &egui::Painter, layout: &LineLayout, x: f32, center_y: f32) {
    let Some(galley) = layout.galley.as_ref() else {
        return;
    };
    let pos = Pos2::new(x, center_y - galley.size().y * 0.5);
    painter.galley(pos, galley.clone(), Color32::WHITE);
}

#[allow(clippy::too_many_arguments)]
fn auto_scroll_editor_drag(
    ui: &Ui,
    doc: &mut Document,
    pos: Pos2,
    content: Rect,
    line_h: f32,
    char_w: f32,
    font: &FontId,
    theme: &Theme,
    tab_width: usize,
    max_scroll: f32,
    dt: f32,
) {
    let dt = dt.clamp(1.0 / 120.0, 0.05);
    if max_scroll > 0.0 {
        if pos.y < content.top() {
            let speed = ((content.top() - pos.y) * 6.0).clamp(60.0, 900.0);
            doc.scroll_line = (doc.scroll_line - speed * dt / line_h).max(0.0);
            ui.ctx().request_repaint();
        } else if pos.y > content.bottom() {
            let speed = ((pos.y - content.bottom()) * 6.0).clamp(60.0, 900.0);
            doc.scroll_line = (doc.scroll_line + speed * dt / line_h).min(max_scroll / line_h);
            ui.ctx().request_repaint();
        }
    }
    if pos.x < content.left() && doc.scroll_x > 0.0 {
        let speed = ((content.left() - pos.x) * 6.0).clamp(60.0, 900.0);
        doc.scroll_x = (doc.scroll_x - speed * dt).max(0.0);
        ui.ctx().request_repaint();
    } else if pos.x > content.right() {
        let line = ((pos.y - content.top()) / line_h + doc.scroll_line)
            .floor()
            .max(0.0) as usize;
        let line = line.min(doc.line_count().saturating_sub(1));
        let line_text = doc.line_content(line);
        let line_layout = layout_line(
            ui.ctx(),
            &line_text,
            doc.highlighter.spans(line),
            font,
            theme,
            tab_width.max(1),
        );
        let max_line_scroll_x = (line_layout.width() + 2.0 * char_w - content.width()).max(0.0);
        if doc.scroll_x < max_line_scroll_x {
            let speed = ((pos.x - content.right()) * 6.0).clamp(60.0, 900.0);
            doc.scroll_x = (doc.scroll_x + speed * dt).min(max_line_scroll_x);
            ui.ctx().request_repaint();
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn cursor_from_pos(
    ctx: &egui::Context,
    pos: Pos2,
    content: Rect,
    gutter_right: f32,
    doc: &Document,
    font: &FontId,
    theme: &Theme,
    line_h: f32,
    tab_width: usize,
) -> Cursor {
    let line = ((pos.y - content.top()) / line_h + doc.scroll_line).floor();
    let line = (line.max(0.0) as usize).min(doc.line_count().saturating_sub(1));
    let line_x = if pos.x <= gutter_right {
        0.0
    } else {
        (pos.x - content.left() + doc.scroll_x).max(0.0)
    };
    let text = doc.line_content(line);
    let layout = layout_line(
        ctx,
        &text,
        doc.highlighter.spans(line),
        font,
        theme,
        tab_width.max(1),
    );
    Cursor {
        line,
        col: layout.col_at_x(line_x),
    }
}

pub(super) fn select_word(doc: &mut Document, cursor: Cursor) {
    let text = doc.line_content(cursor.line);
    let chars: Vec<char> = text.chars().collect();
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut start = cursor.col.min(chars.len());
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = cursor.col.min(chars.len());
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    if start == end && end < chars.len() {
        end += 1;
    }
    doc.selection = Some(Selection {
        anchor: Cursor {
            line: cursor.line,
            col: start,
        },
        head: Cursor {
            line: cursor.line,
            col: end,
        },
    });
    doc.cursor = Cursor {
        line: cursor.line,
        col: end,
    };
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_minimap(
    ui: &mut Ui,
    doc: &mut Document,
    theme: &Theme,
    rect: Rect,
    view_h: f32,
    line_h: f32,
) {
    let p = theme.palette;
    let total = doc.line_count().max(1);
    let visible_lines = (view_h / line_h).max(1.0);
    let painter = ui.painter().with_clip_rect(rect);

    // 对齐 Monaco Editor Minimap 核心机制：
    // 每行固定行高 2.0px（Monaco scale: 1 默认值），缩进与代码宽度等比投影。
    const MINIMAP_LINE_H: f32 = 2.0;
    let minimap_content_h = total as f32 * MINIMAP_LINE_H;
    let max_editor_scroll = ((total as f32 * line_h) - view_h).max(0.0) / line_h;
    let scroll_ratio = if max_editor_scroll > 0.0 {
        (doc.scroll_line / max_editor_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let (minimap_scroll_y, slider_top, slider_h) = if minimap_content_h <= rect.height() {
        // 短文件：Minimap 不滚动，代码从顶部画起；滑块高度与当前可见行严格同比例覆盖
        let s_top = rect.top() + doc.scroll_line * MINIMAP_LINE_H;
        let s_h = (visible_lines * MINIMAP_LINE_H).clamp(18.0, minimap_content_h.max(18.0));
        let s_top = s_top.clamp(
            rect.top(),
            (rect.top() + minimap_content_h - s_h).max(rect.top()),
        );
        (0.0, s_top, s_h)
    } else {
        // 长文件：Minimap 随编辑器滚动同步平滑滚动（Monaco 滚动映射）
        let max_minimap_scroll = minimap_content_h - rect.height();
        let m_scroll = scroll_ratio * max_minimap_scroll;
        let s_h = (visible_lines * MINIMAP_LINE_H).clamp(20.0, rect.height().max(20.0));
        let s_top = rect.top() + doc.scroll_line * MINIMAP_LINE_H - m_scroll;
        let s_top = s_top.clamp(rect.top(), (rect.bottom() - s_h).max(rect.top()));
        (m_scroll, s_top, s_h)
    };

    // 绘制代码微缩行（带缩进投影，与编辑器代码轮廓一比一对应）。
    // Only iterate rows inside the minimap viewport: scanning from line 0
    // made every frame O(total lines) for large files even when scrolled.
    let first_visible = ((minimap_scroll_y / MINIMAP_LINE_H).floor() as usize).min(total);
    let last_visible =
        (((minimap_scroll_y + rect.height()) / MINIMAP_LINE_H).ceil() as usize + 1).min(total);
    for line_index in first_visible..last_visible {
        let y = rect.top() + line_index as f32 * MINIMAP_LINE_H - minimap_scroll_y;
        if y + MINIMAP_LINE_H < rect.top() || y > rect.bottom() {
            continue;
        }
        let text = doc.line_content(line_index);
        let trimmed = text.trim_start();
        let indent = text.len() - trimmed.len();
        let indent_x = (indent as f32 * 0.8).min(rect.width() * 0.35);
        let width = (trimmed.trim_end().chars().count() as f32 * 0.65)
            .clamp(0.0, rect.width() - 8.0 - indent_x);
        if width > 1.0 {
            let color = if trimmed.starts_with("//") || trimmed.starts_with('#') {
                p.tok_com
            } else {
                p.text3
            };
            let bar_alpha = if theme.dark { 0.34 } else { 0.44 };
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(rect.left() + 4.0 + indent_x, y),
                    Vec2::new(width, 1.5),
                ),
                0.0,
                color.gamma_multiply(bar_alpha),
            );
        }
    }

    let slider_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 1.0, slider_top),
        Vec2::new(rect.width() - 2.0, slider_h),
    );

    // 交互：点击或拖拽 minimap 滚动编辑器
    let response = ui.interact(rect, ui.scope_id().with("minimap"), Sense::click_and_drag());
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let primary_dragging = response.is_pointer_button_down_on() && primary_down;
    let primary_active = primary_dragging
        || response.clicked_by(egui::PointerButton::Primary)
        || response.drag_stopped_by(egui::PointerButton::Primary);
    if primary_active && max_editor_scroll > 0.0 {
        if let Some(pos) = response.interact_pointer_pos() {
            let before = doc.scroll_line;
            if minimap_content_h <= rect.height() {
                let clicked_line = ((pos.y - rect.top()) / MINIMAP_LINE_H).max(0.0);
                let target_line = clicked_line - visible_lines * 0.5;
                doc.scroll_line = target_line.clamp(0.0, max_editor_scroll);
            } else {
                let rel_y = ((pos.y - rect.top() - slider_h * 0.5)
                    / (rect.height() - slider_h).max(1.0))
                .clamp(0.0, 1.0);
                doc.scroll_line = (rel_y * max_editor_scroll).clamp(0.0, max_editor_scroll);
            }
            if doc.scroll_line != before {
                // The code lines were painted before the minimap updated the
                // scroll position; repaint so the new viewport shows now.
                ui.ctx().request_repaint();
            }
        }
    }

    let (slider_bg, slider_stroke) = if theme.dark {
        let a = if primary_dragging {
            36
        } else if response.hovered() {
            26
        } else {
            16
        };
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, a),
            Color32::from_rgba_unmultiplied(255, 255, 255, 45),
        )
    } else {
        let a = if primary_dragging {
            32
        } else if response.hovered() {
            22
        } else {
            12
        };
        (
            Color32::from_rgba_unmultiplied(0, 0, 0, a),
            Color32::from_rgba_unmultiplied(0, 0, 0, 48),
        )
    };
    ui.painter()
        .rect_filled(slider_rect, egui::CornerRadius::same(3), slider_bg);
    ui.painter().rect_stroke(
        slider_rect,
        egui::CornerRadius::same(3),
        Stroke::new(1.0, slider_stroke),
        StrokeKind::Inside,
    );
}
