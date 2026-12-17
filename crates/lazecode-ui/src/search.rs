use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2};
use lazecode_core::{AppModel, Command, TabKind};

use crate::icons::{paint as paint_icon, Icon};
use crate::runtime::{SearchState, UiRuntime};
use crate::theme::Theme;
use crate::widgets::{secondary_button, text_clipped};

const RESULT_ROW_H: f32 = 24.0;
/// Space above the result tree for the "N matches" header line.
const RESULT_HEADER_H: f32 = 22.0;

/// A flattened results-tree row. File rows carry every match of that file,
/// like PyCharm's grouped Find results.
enum ResultRow {
    File {
        path: PathBuf,
        count: usize,
        collapsed: bool,
    },
    Hit(usize),
}

/// Group hits by file (preserving first-seen order) and remember which row
/// each hit occupies for keyboard scrolling. Collapsed files contribute only
/// their header row; `visible_hits` drives keyboard navigation.
fn result_rows(
    results: &[lazecode_fs::SearchHit],
    collapsed: &HashSet<PathBuf>,
) -> (Vec<ResultRow>, Vec<usize>, Vec<usize>) {
    let mut group_index: HashMap<&std::path::Path, usize> = HashMap::new();
    let mut groups: Vec<(PathBuf, Vec<usize>)> = Vec::new();
    for (index, hit) in results.iter().enumerate() {
        if let Some(&group) = group_index.get(hit.path.as_path()) {
            groups[group].1.push(index);
        } else {
            group_index.insert(hit.path.as_path(), groups.len());
            groups.push((hit.path.clone(), vec![index]));
        }
    }
    let mut rows = Vec::with_capacity(results.len() + groups.len());
    let mut hit_rows = vec![0usize; results.len()];
    let mut visible_hits = Vec::new();
    for (path, hits) in groups {
        let count = hits.len();
        let is_collapsed = collapsed.contains(&path);
        rows.push(ResultRow::File {
            path,
            count,
            collapsed: is_collapsed,
        });
        if is_collapsed {
            continue;
        }
        for index in hits {
            hit_rows[index] = rows.len();
            visible_hits.push(index);
            rows.push(ResultRow::Hit(index));
        }
    }
    (rows, hit_rows, visible_hits)
}

/// Draw one match line with the matched span highlighted and leading
/// indentation trimmed, so rows form a clean left-aligned column.
fn paint_match_line(ui: &Ui, rect: Rect, hit: &lazecode_fs::SearchHit, theme: &Theme) {
    let p = theme.palette;
    let raw = hit.line_text.as_str();
    let mut start = hit.start.min(raw.len());
    let mut end = hit.end.min(raw.len()).max(start);
    let trimmed = raw.trim_start();
    let removed = raw.len() - trimmed.len();
    if start >= removed {
        start -= removed;
        end = end.saturating_sub(removed);
    } else {
        start = 0;
        end = end.saturating_sub(removed);
    }
    let text = trimmed;
    let start = start.min(text.len());
    let end = end.min(text.len()).max(start);
    let (before, matched, after) = match (text.get(..start), text.get(start..end), text.get(end..))
    {
        (Some(before), Some(matched), Some(after)) => (before, matched, after),
        _ => (text, "", ""),
    };
    let font = FontId::monospace(11.5);
    let layout = |value: &str, color: Color32| {
        ui.painter()
            .layout_no_wrap(value.replace('\t', "    "), font.clone(), color)
    };
    let before = layout(before, p.text);
    let matched = layout(matched, p.accent);
    let after = layout(after, p.text);
    let heights = before.size().y.max(matched.size().y).max(after.size().y);
    let y = rect.center().y - heights * 0.5;
    let painter = ui.painter().with_clip_rect(rect);
    painter.galley(Pos2::new(rect.left(), y), before.clone(), p.text);
    let match_x = rect.left() + before.size().x;
    if matched.size().x > 0.0 {
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(match_x, y), matched.size()),
            egui::CornerRadius::same(2),
            p.accent_soft,
        );
        painter.galley(Pos2::new(match_x, y), matched.clone(), p.accent);
    }
    let after_x = match_x + matched.size().x;
    painter.galley(Pos2::new(after_x, y), after, p.text);
}

pub fn draw(ui: &mut Ui, model: &mut AppModel, rt: &mut UiRuntime, theme: &Theme) {
    let p = theme.palette;
    let now = ui.input(|input| input.time);
    let screen = ui.max_rect();
    let open_t = crate::overlays::modal_open_t(ui, "search-modal");
    crate::overlays::dialog_scrim_t(ui.painter(), screen, theme, open_t);
    let panel = Rect::from_center_size(
        screen.center(),
        Vec2::new(
            screen.width().min(760.0) - 80.0,
            screen.height().min(600.0) - 100.0,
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
        28.0,
        (64.0 * open_t).round() as u8,
    );
    ui.painter()
        .rect_filled(backdrop, egui::CornerRadius::same(r), p.elev);
    ui.painter().rect_stroke(
        backdrop,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, p.border_strong),
        StrokeKind::Inside,
    );
    let other_overlay = rt.other_overlay_open(model);
    let esc_overlay_owns_key = rt.overlay_snapshot.had_esc_overlay();
    let state = &mut rt.search;
    let replace_open = state.replace_mode;
    // PyCharm's Find in Path always exposes the file mask, not only while
    // the replace row is open.
    let bar_height = 74.0;
    let input = Rect::from_min_size(
        Pos2::new(panel.left() + 16.0, panel.top() + 14.0),
        Vec2::new(panel.width() - 32.0, bar_height),
    );
    ui.painter()
        .rect_filled(input, egui::CornerRadius::same(6), p.panel2);
    ui.painter().rect_stroke(
        input,
        egui::CornerRadius::same(6),
        Stroke::new(1.0, p.border),
        StrokeKind::Inside,
    );

    // Row 1: Search icon + query field + flags (Aa, ab, .*) + replace toggle + close
    let row1 = Rect::from_min_size(input.min, Vec2::new(input.width(), 34.0));
    paint_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(row1.left() + 16.0, row1.center().y),
            Vec2::splat(14.0),
        ),
        Icon::Search,
        p.text3,
    );
    let field = Rect::from_min_max(
        Pos2::new(row1.left() + 32.0, row1.top() + 4.0),
        Pos2::new(row1.right() - 210.0, row1.bottom() - 4.0),
    );
    let query_bar_rect =
        Rect::from_min_max(row1.min, Pos2::new(row1.right() - 210.0, row1.bottom()));
    let query_bar = ui.interact(
        query_bar_rect,
        ui.scope_id().with("search-query-bar"),
        Sense::click(),
    );
    if query_bar.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    let response = ui.put(
        field,
        TextEdit::singleline(&mut state.query)
            .frame(egui::Frame::NONE)
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(crate::tr!(
                model,
                "Search file contents across the project",
                "在项目中搜索文件内容"
            ))
            .font(FontId::proportional(13.0)),
    );
    if query_bar.clicked() {
        response.request_focus();
    }
    if state.focus_requested {
        response.request_focus();
        state.focus_requested = false;
    }
    // Arrows/Enter belong to the panel only when its own query field is the
    // focused surface and no other overlay is stacked on top of it.
    let query_owns_keys = response.has_focus() && !other_overlay;
    let enter_pressed = query_owns_keys && ui.input(|input| input.key_pressed(egui::Key::Enter));

    // Flags: Aa, ab, .*
    let mut flag_x = row1.right() - 200.0;
    for (label, active, id) in [
        ("Aa", state.case_sensitive, "case"),
        ("ab", state.whole_word, "word"),
        (".*", state.regex, "regex"),
    ] {
        let toggle = Rect::from_min_size(
            Pos2::new(flag_x, row1.center().y - 11.0),
            Vec2::new(26.0, 22.0),
        );
        flag_x += 28.0;
        let fid = ui.scope_id().with(("search-flag", id));
        let t_resp = ui.interact(toggle, fid, Sense::click());
        let ht = crate::widgets::hover_t(ui, fid.with("hov"), !active && t_resp.hovered());
        let act_t = crate::widgets::hover_t(ui, fid.with("act"), active);
        if act_t > 0.01 {
            ui.painter().rect_filled(
                toggle,
                egui::CornerRadius::same(4),
                p.accent_soft.gamma_multiply(act_t),
            );
        } else if ht > 0.01 {
            ui.painter().rect_filled(
                toggle,
                egui::CornerRadius::same(4),
                p.hover.gamma_multiply(ht),
            );
        }
        ui.painter().text(
            toggle.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace(11.0),
            crate::widgets::mix_color(crate::widgets::mix_color(p.text3, p.text, ht), p.accent, act_t),
        );
        if t_resp.clicked() {
            match id {
                "case" => state.case_sensitive = !state.case_sensitive,
                "word" => state.whole_word = !state.whole_word,
                _ => state.regex = !state.regex,
            }
        }
    }

    // Replace mode toggle button
    let rep_btn_rect = Rect::from_min_size(
        Pos2::new(flag_x + 6.0, row1.center().y - 11.0),
        Vec2::new(76.0, 22.0),
    );
    let rep_btn_label = if state.replace_mode {
        crate::tr!(model, "Hide", "隐藏")
    } else {
        crate::tr!(model, "Replace", "替换")
    };
    let rep_btn_icon = if state.replace_mode {
        Icon::ChevronUp
    } else {
        Icon::Swap
    };
    if secondary_button(ui, rep_btn_rect, rep_btn_label, Some(rep_btn_icon), theme).clicked() {
        state.replace_mode = !state.replace_mode;
    }

    // Close button
    let close = Rect::from_center_size(
        Pos2::new(row1.right() - 14.0, row1.center().y),
        Vec2::splat(18.0),
    );
    let close_response = ui.interact(close, ui.scope_id().with("search-close"), Sense::click());
    paint_icon(ui.painter(), close.shrink(3.0), Icon::X, p.text3);
    if close_response.clicked() {
        state.open = false;
    }

    // Row 2: File mask is always available (Find in Path parity); replace
    // mode adds the replacement field and the Replace all button.
    {
        let row2 = Rect::from_min_size(
            Pos2::new(input.left(), input.top() + 38.0),
            Vec2::new(input.width(), 32.0),
        );
        ui.painter()
            .hline(input.x_range(), row2.top(), Stroke::new(1.0, p.border_soft));

        if replace_open {
            let rep_field_rect = Rect::from_min_max(
                Pos2::new(row2.left() + 14.0, row2.top() + 4.0),
                Pos2::new(row2.left() + 240.0, row2.bottom() - 4.0),
            );
            ui.put(
                rep_field_rect,
                TextEdit::singleline(&mut state.replacement)
                    .frame(egui::Frame::NONE)
                    .align(egui::Align2::LEFT_CENTER)
                    .hint_text(crate::tr!(model, "Replace with…", "替换为…"))
                    .font(FontId::proportional(12.5)),
            );
        }

        let mask_left = if replace_open {
            row2.left() + 250.0
        } else {
            row2.left() + 14.0
        };
        let mask_right = row2.right() - if replace_open { 110.0 } else { 14.0 };
        let mask_field_rect = Rect::from_min_max(
            Pos2::new(mask_left, row2.top() + 4.0),
            Pos2::new(mask_right, row2.bottom() - 4.0),
        );
        ui.put(
            mask_field_rect,
            TextEdit::singleline(&mut state.file_mask)
                .frame(egui::Frame::NONE)
                .align(egui::Align2::LEFT_CENTER)
                .hint_text(crate::tr!(
                    model,
                    "File mask (e.g. *.rs, *.ts, !*.d.ts)",
                    "文件掩码 (如 *.rs, *.ts, !*.d.ts)"
                ))
                .font(FontId::monospace(10.5)),
        );

        if replace_open {
            let rep_all_rect = Rect::from_min_size(
                Pos2::new(row2.right() - 98.0, row2.center().y - 11.0),
                Vec2::new(90.0, 22.0),
            );
            if secondary_button(
                ui,
                rep_all_rect,
                crate::tr!(model, "Replace all", "全部替换"),
                None,
                theme,
            )
            .clicked()
            {
                let options = lazecode_fs::SearchOptions {
                    case_sensitive: state.case_sensitive,
                    whole_word: state.whole_word,
                    regex: state.regex,
                    include: (!state.file_mask.trim().is_empty())
                        .then(|| state.file_mask.trim().to_string()),
                    max_results: 5000,
                    ..Default::default()
                };
                model.queue(Command::ReplaceInFiles {
                    query: state.query.clone(),
                    replacement: state.replacement.clone(),
                    options,
                });
            }
        }
    }

    // Find in Files searches while you type (160ms debounce); invalidate old
    // results as soon as the query or a flag changes.
    let project_root = model
        .active_project()
        .map(|project| project.active_root().display().to_string())
        .unwrap_or_default();
    let signature = format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        project_root,
        state.query,
        state.case_sensitive,
        state.whole_word,
        state.regex,
        state.file_mask
    );
    if signature != state.signature {
        state.signature = signature;
        state.request_id = state.request_id.wrapping_add(1);
        state.results.clear();
        state.selected = 0;
        state.searched = false;
        state.searching = !state.query.trim().is_empty();
        state.dirty_since = Some(now);
        state.collapsed.clear();
    }
    if state.query.trim().is_empty() {
        state.results.clear();
        state.searched = false;
        state.searching = false;
        state.dirty_since = None;
    } else if enter_pressed
        || state
            .dirty_since
            .is_some_and(|since| (now - since).max(0.0) >= 0.16)
    {
        run(model, state);
    } else if let Some(since) = state.dirty_since {
        let wait_ms = ((0.16 - (now - since).max(0.0)) * 1000.0).max(16.0);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(wait_ms as u64));
    }
    let result_area = Rect::from_min_max(
        Pos2::new(panel.left() + 10.0, input.bottom() + RESULT_HEADER_H),
        Pos2::new(panel.right() - 10.0, panel.bottom() - 10.0),
    );
    if state.results.is_empty() {
        let (message, position) = if state.searching {
            (
                crate::tr!(model, "Searching…", "正在搜索…"),
                result_area.center(),
            )
        } else if state.searched {
            (
                crate::tr!(model, "No matches", "没有匹配"),
                result_area.center(),
            )
        } else {
            (
                crate::tr!(
                    model,
                    "Type to search across the project",
                    "输入内容以搜索项目"
                ),
                result_area.center(),
            )
        };
        ui.painter().text(
            position,
            Align2::CENTER_CENTER,
            message,
            FontId::proportional(12.5),
            p.text3,
        );
    } else {
        ui.painter().text(
            Pos2::new(panel.left() + 18.0, input.bottom() + RESULT_HEADER_H * 0.5),
            Align2::LEFT_CENTER,
            if model.settings.language.is_zh() {
                format!("{} 个匹配", state.results.len())
            } else {
                format!("{} matches", state.results.len())
            },
            FontId::proportional(11.5),
            p.text3,
        );
    }
    let mut activate: Option<usize> = None;
    let mut toggle: Option<PathBuf> = None;
    // Move the hits out instead of cloning every line/path each frame; they
    // are restored before the frame ends.
    let results = std::mem::take(&mut state.results);
    let (rows, hit_rows, visible_hits) = result_rows(&results, &state.collapsed);

    // Keyboard: ↑/↓ step the matches while the query field owns the keyboard
    // (its caret keys are single-line left/right, so vertical arrows are
    // free); the selected row scrolls into view.
    let mut nav_scroll: Option<f32> = None;
    if !visible_hits.is_empty() {
        if let Some(mv) = crate::list_nav::panel_move(ui, query_owns_keys) {
            let current = visible_hits
                .iter()
                .position(|index| *index == state.selected);
            if let Some(next) = crate::list_nav::stepped(current, visible_hits.len(), mv) {
                let hit = visible_hits[next];
                state.selected = hit;
                nav_scroll = Some(crate::list_nav::centered_scroll(
                    hit_rows[hit],
                    RESULT_ROW_H,
                    result_area.height(),
                ));
            }
        }
    }

    super::app_ui::region(ui, result_area, "search-results", |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("search-results-scroll")
            .auto_shrink([false, false]);
        if let Some(offset) = nav_scroll {
            area = area.vertical_scroll_offset(offset);
        }
        area.show_rows(ui, RESULT_ROW_H, rows.len(), |ui, range| {
            for row_index in range {
                let (row, response) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), RESULT_ROW_H),
                    Sense::click(),
                );
                match &rows[row_index] {
                    ResultRow::File {
                        path,
                        count,
                        collapsed,
                    } => {
                        if response.hovered() {
                            ui.painter()
                                .rect_filled(row, egui::CornerRadius::same(3), p.hover);
                        }
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.left() + 9.0, row.center().y),
                                Vec2::splat(9.0),
                            ),
                            if *collapsed {
                                Icon::ChevronRight
                            } else {
                                Icon::ChevronDown
                            },
                            p.text3,
                        );
                        let (icon, tone) = file_icon(path.to_str().unwrap_or_default(), theme);
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.left() + 23.0, row.center().y),
                                Vec2::splat(12.0),
                            ),
                            icon,
                            tone,
                        );
                        text_clipped(
                            ui.painter(),
                            Rect::from_min_max(
                                Pos2::new(row.left() + 33.0, row.top() + 2.0),
                                Pos2::new(row.right() - 28.0, row.bottom() - 2.0),
                            ),
                            &path.display().to_string(),
                            FontId::proportional(12.0),
                            p.text2,
                            Align2::LEFT_CENTER,
                        );
                        ui.painter().text(
                            Pos2::new(row.right() - 8.0, row.center().y),
                            Align2::RIGHT_CENTER,
                            count.to_string(),
                            FontId::monospace(11.0),
                            p.text3,
                        );
                        ui.painter().hline(
                            row.x_range(),
                            row.bottom(),
                            Stroke::new(1.0, p.border_soft),
                        );
                        if response.clicked() {
                            toggle = Some(path.clone());
                        }
                    }
                    ResultRow::Hit(index) => {
                        let selected = *index == state.selected;
                        let ht = crate::widgets::hover_t(
                            ui,
                            ui.scope_id().with(("search-hit-hov", *index)),
                            !selected && response.hovered(),
                        );
                        if selected {
                            ui.painter().rect_filled(
                                row,
                                egui::CornerRadius::same(4),
                                p.active,
                            );
                        } else if ht > 0.01 {
                            ui.painter().rect_filled(
                                row,
                                egui::CornerRadius::same(4),
                                p.hover.gamma_multiply(ht),
                            );
                        }
                        let hit = &results[*index];
                        ui.painter().text(
                            Pos2::new(row.left() + 32.0, row.center().y),
                            Align2::RIGHT_CENTER,
                            hit.line.to_string(),
                            FontId::monospace(11.0),
                            if selected { p.text2 } else { p.text3 },
                        );
                        paint_match_line(
                            ui,
                            Rect::from_min_max(
                                Pos2::new(row.left() + 40.0, row.top()),
                                Pos2::new(row.right() - 8.0, row.bottom()),
                            ),
                            hit,
                            theme,
                        );
                        if response.clicked() {
                            activate = Some(*index);
                        }
                    }
                }
            }
        });
    });
    if let Some(path) = toggle {
        if !state.collapsed.remove(&path) {
            state.collapsed.insert(path);
        }
        // Clicking a group header is not a text field; return keyboard focus
        // to the query so arrows/Enter keep working.
        state.focus_requested = true;
        let visible: Vec<usize> = results
            .iter()
            .enumerate()
            .filter(|(_, hit)| !state.collapsed.contains(&hit.path))
            .map(|(index, _)| index)
            .collect();
        if !visible.contains(&state.selected) {
            state.selected = visible.first().copied().unwrap_or(0);
        }
    }
    // Clone only the activated hit, then return the full result set to the
    // runtime so `rt` is no longer blocked by the `state` borrow below.
    let activated_hit = activate.and_then(|index| results.get(index).cloned());
    state.results = results;
    if let Some(hit) = activated_hit {
        if let Some(active) = model.active_project {
            let path = model.projects[active].active_root().join(&hit.path);
            if let Ok(id) = model.open_file_in(active, path) {
                // Open on the matching column, not at column 0.
                let col = hit
                    .line_text
                    .get(..hit.start)
                    .map(|prefix| prefix.chars().count())
                    .unwrap_or(0);
                if let Some(tab) = model.projects[active].tab_mut_by_id(id) {
                    if let TabKind::File(file) = &mut tab.kind {
                        file.doc.set_cursor(
                            lazecode_text::Cursor {
                                line: hit.line.saturating_sub(1),
                                col,
                            },
                            false,
                        );
                        file.doc.scroll_line = hit.line.saturating_sub(6) as f32;
                    }
                }
                rt.set_editor_focus(id);
            }
        }
        rt.search.open = false;
    }
    let escape_pressed = ui.input(|input| input.key_pressed(egui::Key::Escape));
    if (escape_pressed && !esc_overlay_owns_key)
        || (rt.search.opened_frame != rt.frame_count
            && ui.input(|input| {
                input.pointer.any_click()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|pos| !panel.contains(pos))
            }))
    {
        rt.search.open = false;
        if escape_pressed {
            rt.escape_handled_frame = rt.frame_count;
        }
    }
}

fn run(model: &mut AppModel, state: &mut SearchState) {
    if model.active_project().is_none() {
        return;
    }
    state.request_id = state.request_id.wrapping_add(1);
    state.results.clear();
    state.selected = 0;
    state.searched = false;
    state.searching = true;
    state.dirty_since = None;
    let options = lazecode_fs::SearchOptions {
        case_sensitive: state.case_sensitive,
        whole_word: state.whole_word,
        regex: state.regex,
        include: (!state.file_mask.trim().is_empty()).then(|| state.file_mask.trim().to_string()),
        max_results: 500,
        ..Default::default()
    };
    model.queue(Command::Search {
        query: state.query.clone(),
        request_id: state.request_id,
        options,
    });
}

fn file_icon(path: &str, theme: &Theme) -> (Icon, Color32) {
    let p = theme.palette;
    let color = match path.rsplit('.').next().unwrap_or_default() {
        "rs" => p.orange,
        "ts" | "tsx" => p.blue,
        "js" | "jsx" => p.amber,
        "json" => p.amber,
        "md" => p.text2,
        _ => p.text3,
    };
    (Icon::File, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &str, line: usize) -> lazecode_fs::SearchHit {
        lazecode_fs::SearchHit {
            path: PathBuf::from(path),
            line,
            start: 0,
            end: 1,
            line_text: "x".to_string(),
        }
    }

    #[test]
    fn result_rows_group_by_file_and_track_hit_rows() {
        let hits = vec![hit("a.rs", 1), hit("b.rs", 2), hit("a.rs", 3)];
        let (rows, hit_rows, visible) = result_rows(&hits, &std::collections::HashSet::new());
        assert_eq!(rows.len(), 5);
        assert!(matches!(
            &rows[0],
            ResultRow::File { path, count, .. }
                if path == &PathBuf::from("a.rs") && *count == 2
        ));
        assert!(matches!(&rows[1], ResultRow::Hit(0)));
        assert!(matches!(&rows[2], ResultRow::Hit(2)));
        assert!(matches!(
            &rows[3],
            ResultRow::File { path, count, .. }
                if path == &PathBuf::from("b.rs") && *count == 1
        ));
        assert!(matches!(&rows[4], ResultRow::Hit(1)));
        assert_eq!(hit_rows, [1, 4, 2]);
        assert_eq!(visible, [0, 2, 1]);
    }

    #[test]
    fn collapsed_files_keep_only_the_header_row() {
        let hits = vec![hit("a.rs", 1), hit("b.rs", 2), hit("a.rs", 3)];
        let mut collapsed = std::collections::HashSet::new();
        collapsed.insert(PathBuf::from("b.rs"));
        let (rows, hit_rows, visible) = result_rows(&hits, &collapsed);
        assert_eq!(rows.len(), 4);
        assert!(matches!(
            &rows[3],
            ResultRow::File {
                collapsed: true,
                ..
            }
        ));
        assert_eq!(visible, [0, 2]);
        // Hidden hits keep a placeholder row index; navigation never asks for
        // it because `visible_hits` excludes them.
        assert_eq!(hit_rows, [1, 0, 2]);
    }
}
