//! PyCharm-style `Unversioned Files` modal browser (`browse` target when
//! unversioned files exceed `UNVERSIONED_INLINE_LIMIT`).

use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use egui::{Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use lazecode_core::{AppModel, Command, ToastKind};

use crate::icons::{paint as paint_icon, paint_file, Icon};
use crate::overlays::{menu_frame, menu_row, menu_width, MENU_ROW_H};
use crate::runtime::{UnversionedDialogUi, UnversionedRow};
use crate::sidebar::{
    build_compressed_dirs, format_file_count, CompressedDir, UNVERSIONED_INLINE_LIMIT,
};
use crate::theme::Theme;
use crate::widgets::{
    icon_button_enabled, primary_button, secondary_button, text_clipped, text_width,
};

use super::frame;

const HEADER_H: f32 = 44.0;
const TOOLBAR_H: f32 = 28.0;
const FOOTER_H: f32 = 44.0;
const ROW_H: f32 = 22.0;

fn collect_dir_keys_with_depth(
    nodes: &[CompressedDir],
    depth: usize,
    all_keys: &mut Vec<String>,
    deep_keys: &mut HashSet<String>,
) {
    for node in nodes {
        all_keys.push(node.path.clone());
        if depth >= 1 {
            deep_keys.insert(node.path.clone());
        }
        collect_dir_keys_with_depth(&node.sub, depth + 1, all_keys, deep_keys);
    }
}

fn ensure_cache(state: &mut UnversionedDialogUi, project: &lazecode_core::ProjectState) {
    let mut hasher = DefaultHasher::new();
    project.active_root().hash(&mut hasher);
    state.tree_view.hash(&mut hasher);
    let mut count = 0usize;
    for change in project.changes() {
        if change.untracked {
            change.path.hash(&mut hasher);
            count += 1;
        }
    }
    count.hash(&mut hasher);
    let fp = hasher.finish();

    if state.cached_fingerprint != fp {
        state.cached_fingerprint = fp;
        state.untracked_paths.clear();
        state.untracked_paths.reserve(count);
        for change in project.changes() {
            if change.untracked {
                state.untracked_paths.push(change.path.clone());
            }
        }
        state.untracked_paths.sort();

        let indices: Vec<usize> = (0..state.untracked_paths.len()).collect();
        state.roots = build_compressed_dirs(&indices, |idx| state.untracked_paths[idx].as_str());
        state.all_dir_keys.clear();
        let mut deep_keys = HashSet::new();
        collect_dir_keys_with_depth(&state.roots, 0, &mut state.all_dir_keys, &mut deep_keys);

        let valid_dirs: HashSet<&str> = state.all_dir_keys.iter().map(String::as_str).collect();
        if state.selected_keys.is_empty()
            && state.collapsed_dirs.is_empty()
            && count > UNVERSIONED_INLINE_LIMIT
        {
            // PyCharm default for large sets: top-level roots expanded, child folders collapsed.
            state.collapsed_dirs = deep_keys;
        } else {
            state
                .collapsed_dirs
                .retain(|key| valid_dirs.contains(key.as_str()));
        }
        let valid_files: HashSet<&str> = state.untracked_paths.iter().map(String::as_str).collect();
        state
            .selected_keys
            .retain(|key| valid_dirs.contains(key.as_str()) || valid_files.contains(key.as_str()));
        if let Some(anchor) = &state.anchor_key {
            if !valid_dirs.contains(anchor.as_str()) && !valid_files.contains(anchor.as_str()) {
                state.anchor_key = None;
            }
        }
        state.rows_dirty = true;
    }

    if state.rows_dirty {
        rebuild_rows(state);
        state.rows_dirty = false;
    }
}

fn rebuild_rows(state: &mut UnversionedDialogUi) {
    state.rows.clear();
    if !state.tree_view {
        for path in &state.untracked_paths {
            let (dir_hint, label) = match path.rsplit_once('/') {
                Some((parent, name)) => (parent.to_string(), name.to_string()),
                None => (String::new(), path.clone()),
            };
            state.rows.push(UnversionedRow {
                key: path.clone(),
                label,
                depth: 0,
                is_dir: false,
                count: 0,
                dir_hint,
            });
        }
        return;
    }

    for path in &state.untracked_paths {
        if !path.contains('/') {
            state.rows.push(UnversionedRow {
                key: path.clone(),
                label: path.clone(),
                depth: 0,
                is_dir: false,
                count: 0,
                dir_hint: String::new(),
            });
        }
    }

    fn push_dir(
        node: &CompressedDir,
        depth: usize,
        state: &UnversionedDialogUi,
        out: &mut Vec<UnversionedRow>,
    ) {
        out.push(UnversionedRow {
            key: node.path.clone(),
            label: node.seg.clone(),
            depth,
            is_dir: true,
            count: node.total_file_count,
            dir_hint: String::new(),
        });
        if !state.collapsed_dirs.contains(&node.path) {
            for sub in &node.sub {
                push_dir(sub, depth + 1, state, out);
            }
            for &file_idx in &node.files {
                let full_path = &state.untracked_paths[file_idx];
                let name = full_path.rsplit('/').next().unwrap_or(full_path);
                out.push(UnversionedRow {
                    key: full_path.clone(),
                    label: name.to_string(),
                    depth: depth + 1,
                    is_dir: false,
                    count: 0,
                    dir_hint: String::new(),
                });
            }
        }
    }

    let mut rows = std::mem::take(&mut state.rows);
    for root in &state.roots {
        push_dir(root, 0, state, &mut rows);
    }
    state.rows = rows;
}

fn collect_descendant_files(node: &CompressedDir, all_paths: &[String], out: &mut Vec<String>) {
    for sub in &node.sub {
        collect_descendant_files(sub, all_paths, out);
    }
    for &idx in &node.files {
        out.push(all_paths[idx].clone());
    }
}

fn resolve_selected_files(state: &UnversionedDialogUi) -> Vec<String> {
    if state.selected_keys.is_empty() {
        return Vec::new();
    }
    if !state.tree_view {
        return state
            .untracked_paths
            .iter()
            .filter(|p| state.selected_keys.contains(*p))
            .cloned()
            .collect();
    }
    let mut out = Vec::new();
    for path in &state.untracked_paths {
        if !path.contains('/') && state.selected_keys.contains(path) {
            out.push(path.clone());
        }
    }
    fn walk_dir(node: &CompressedDir, state: &UnversionedDialogUi, out: &mut Vec<String>) {
        if state.selected_keys.contains(&node.path) {
            collect_descendant_files(node, &state.untracked_paths, out);
            return;
        }
        for sub in &node.sub {
            walk_dir(sub, state, out);
        }
        for &idx in &node.files {
            let path = &state.untracked_paths[idx];
            if state.selected_keys.contains(path) {
                out.push(path.clone());
            }
        }
    }
    for root in &state.roots {
        walk_dir(root, state, &mut out);
    }
    out
}

fn single_selected_file(state: &UnversionedDialogUi) -> Option<String> {
    if state.selected_keys.len() != 1 {
        return None;
    }
    let key = state.selected_keys.iter().next()?;
    let is_dir = state.all_dir_keys.iter().any(|d| d == key);
    (!is_dir).then(|| key.clone())
}

pub(super) fn draw_unversioned_dialog(
    ui: &mut Ui,
    model: &mut AppModel,
    theme: &Theme,
    screen: Rect,
    state: &mut UnversionedDialogUi,
    close: &mut bool,
) {
    let p = theme.palette;
    let zh = model.settings.language.is_zh();

    if ui.input(|i| i.key_pressed(Key::Escape)) {
        if state.pending_delete.is_some() {
            state.pending_delete = None;
        } else if state.context_menu.is_some() {
            state.context_menu = None;
        } else if state.view_menu_open {
            state.view_menu_open = false;
        } else {
            *close = true;
            return;
        }
    }

    let Some(project_idx) = model.active_project else {
        *close = true;
        return;
    };
    let project_root = model.projects[project_idx].active_root().to_path_buf();
    ensure_cache(state, &model.projects[project_idx]);
    if state.untracked_paths.is_empty() {
        *close = true;
        return;
    }

    crate::overlays::dialog_scrim(ui.painter(), screen, theme);
    let width = (screen.width() - 80.0).clamp(440.0, 620.0);
    let height = (screen.height() - 80.0).clamp(360.0, 560.0);
    let rect = Rect::from_center_size(screen.center(), Vec2::new(width, height));
    frame(ui, rect, theme);

    let header = crate::overlays::dialog_header(ui.painter(), rect, theme);
    debug_assert!((header.height() - HEADER_H).abs() < 1.0);
    ui.painter().text(
        Pos2::new(header.left() + 16.0, header.center().y),
        Align2::LEFT_CENTER,
        crate::tr!(model, "Unversioned Files", "未版本控制的文件"),
        FontId::proportional(13.0),
        p.text,
    );
    let total_label = format_file_count(state.untracked_paths.len(), zh);
    ui.painter().text(
        Pos2::new(header.right() - 16.0, header.center().y),
        Align2::RIGHT_CENTER,
        total_label,
        FontId::proportional(11.5),
        p.text3,
    );

    // Toolbar (`+`, `-`, `|`, Eye View Options, right: Expand All, Collapse All)
    let toolbar = Rect::from_min_size(
        Pos2::new(rect.left(), header.bottom()),
        Vec2::new(rect.width(), TOOLBAR_H),
    );
    ui.painter().hline(
        toolbar.x_range(),
        toolbar.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );

    let has_selection = !state.selected_keys.is_empty();
    let has_dirs = state.tree_view && !state.all_dir_keys.is_empty();
    let btn_y = toolbar.center().y;
    let add_rect =
        Rect::from_center_size(Pos2::new(toolbar.left() + 18.0, btn_y), Vec2::splat(22.0));
    let del_rect =
        Rect::from_center_size(Pos2::new(toolbar.left() + 42.0, btn_y), Vec2::splat(22.0));
    let sep_x = toolbar.left() + 57.0;
    let eye_rect =
        Rect::from_center_size(Pos2::new(toolbar.left() + 72.0, btn_y), Vec2::splat(22.0));
    let expand_rect =
        Rect::from_center_size(Pos2::new(toolbar.right() - 42.0, btn_y), Vec2::splat(22.0));
    let collapse_rect =
        Rect::from_center_size(Pos2::new(toolbar.right() - 18.0, btn_y), Vec2::splat(22.0));

    let add_clicked =
        icon_button_enabled(ui, add_rect, Icon::Plus, false, has_selection, theme).clicked();
    let del_clicked =
        icon_button_enabled(ui, del_rect, Icon::Minus, false, has_selection, theme).clicked();
    ui.painter().vline(
        sep_x,
        (toolbar.top() + 5.0)..=(toolbar.bottom() - 5.0),
        Stroke::new(1.0, p.border_soft),
    );
    if icon_button_enabled(
        ui,
        eye_rect,
        Icon::ViewOptions,
        state.view_menu_open,
        true,
        theme,
    )
    .clicked()
    {
        state.view_menu_open = !state.view_menu_open;
        state.context_menu = None;
    }
    if icon_button_enabled(ui, expand_rect, Icon::ExpandAll, false, has_dirs, theme).clicked()
        && has_dirs
    {
        state.collapsed_dirs.clear();
        state.rows_dirty = true;
    }
    if icon_button_enabled(ui, collapse_rect, Icon::CollapseAll, false, has_dirs, theme).clicked()
        && has_dirs
    {
        state.collapsed_dirs = state.all_dir_keys.iter().cloned().collect();
        state.rows_dirty = true;
    }

    let mut trigger_add = add_clicked && has_selection;
    let mut trigger_delete = del_clicked && has_selection;
    let mut open_file_rel: Option<String> = None;

    // Tree body + keyboard navigation
    let list_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 8.0, toolbar.bottom() + 4.0),
        Pos2::new(rect.right() - 8.0, rect.bottom() - FOOTER_H - 4.0),
    );
    let mut nav_scroll: Option<f32> = None;
    let modal_interactive =
        state.pending_delete.is_none() && state.context_menu.is_none() && !state.view_menu_open;
    if modal_interactive && !state.rows.is_empty() {
        if let Some(mv) = crate::list_nav::modal_move(ui) {
            let current = state
                .anchor_key
                .as_deref()
                .and_then(|key| state.rows.iter().position(|r| r.key == key))
                .or_else(|| {
                    state
                        .rows
                        .iter()
                        .position(|r| state.selected_keys.contains(&r.key))
                });
            if let Some(next) = crate::list_nav::stepped(current, state.rows.len(), mv) {
                let key = state.rows[next].key.clone();
                state.selected_keys.clear();
                state.selected_keys.insert(key.clone());
                state.anchor_key = Some(key);
                nav_scroll = Some(crate::list_nav::centered_scroll(
                    next,
                    ROW_H,
                    list_rect.height(),
                ));
            }
        } else {
            let (left, right, enter) = ui.input(|i| {
                (
                    i.key_pressed(Key::ArrowLeft),
                    i.key_pressed(Key::ArrowRight),
                    i.key_pressed(Key::Enter),
                )
            });
            if let Some(anchor) = state.anchor_key.clone() {
                if let Some(row) = state.rows.iter().find(|r| r.key == anchor) {
                    if row.is_dir {
                        let expanded = !state.collapsed_dirs.contains(&row.key);
                        if left && expanded {
                            state.collapsed_dirs.insert(row.key.clone());
                            state.rows_dirty = true;
                        } else if right && !expanded {
                            state.collapsed_dirs.remove(&row.key);
                            state.rows_dirty = true;
                        } else if enter {
                            if expanded {
                                state.collapsed_dirs.insert(row.key.clone());
                            } else {
                                state.collapsed_dirs.remove(&row.key);
                            }
                            state.rows_dirty = true;
                        }
                    } else if enter {
                        open_file_rel = Some(row.key.clone());
                    }
                }
            }
        }
    }
    if state.rows_dirty {
        rebuild_rows(state);
        state.rows_dirty = false;
    }

    let modifiers = ui.input(|i| i.modifiers);
    let mut toggle_dir: Option<String> = None;
    let mut clicked_row: Option<(usize, String, bool)> = None;
    let mut secondary_row: Option<(Pos2, String)> = None;

    crate::app_ui::region(ui, list_rect, "unversioned-tree", |ui| {
        let mut area = egui::ScrollArea::vertical()
            .id_salt("unversioned-dialog-scroll")
            .auto_shrink([false, false]);
        if let Some(offset) = nav_scroll {
            area = area.vertical_scroll_offset(offset);
        }
        area.show_rows(ui, ROW_H, state.rows.len(), |ui, range| {
            for row_idx in range {
                let row_item = &state.rows[row_idx];
                let (row, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
                let is_sel = state.selected_keys.contains(&row_item.key);
                let resp = ui.interact(
                    row,
                    ui.scope_id().with(("unv_row", row_idx)),
                    Sense::click(),
                );
                if is_sel {
                    ui.painter()
                        .rect_filled(row, egui::CornerRadius::same(3), p.jb_accent);
                } else if resp.hovered() {
                    ui.painter()
                        .rect_filled(row, egui::CornerRadius::same(3), p.hover);
                }

                let indent = 6.0 + row_item.depth as f32 * 14.0;
                let mut chev_clicked = false;
                if row_item.is_dir {
                    let expanded = !state.collapsed_dirs.contains(&row_item.key);
                    let chevron_rect = Rect::from_center_size(
                        Pos2::new(row.left() + indent + 6.0, row.center().y),
                        Vec2::splat(14.0),
                    );
                    let chev_resp = ui.interact(
                        chevron_rect,
                        ui.scope_id().with(("unv_chev", row_idx)),
                        Sense::click(),
                    );
                    chev_clicked = chev_resp.clicked();
                    if chev_clicked {
                        toggle_dir = Some(row_item.key.clone());
                    }
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(chevron_rect.center(), Vec2::splat(11.0)),
                        if expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        if is_sel { p.accent_on_fill } else { p.text3 },
                    );
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(row.left() + indent + 20.0, row.center().y),
                            Vec2::splat(13.0),
                        ),
                        Icon::Folder,
                        if is_sel { p.accent_on_fill } else { p.text3 },
                    );
                    let label_x = row.left() + indent + 32.0;
                    let name_font = FontId::proportional(12.5);
                    let name_w = text_width(ui.painter(), &row_item.label, name_font.clone());
                    let count_str = format_file_count(row_item.count, zh);
                    let count_font = FontId::proportional(11.5);
                    let count_w = text_width(ui.painter(), &count_str, count_font.clone());
                    let max_label_right = (row.right() - count_w - 14.0).max(label_x + 24.0);
                    if label_x + name_w <= max_label_right {
                        ui.painter().text(
                            Pos2::new(label_x, row.center().y),
                            Align2::LEFT_CENTER,
                            &row_item.label,
                            name_font,
                            if is_sel { p.accent_on_fill } else { p.text },
                        );
                        ui.painter().text(
                            Pos2::new(label_x + name_w + 8.0, row.center().y),
                            Align2::LEFT_CENTER,
                            &count_str,
                            count_font,
                            if is_sel {
                                p.accent_on_fill.gamma_multiply(0.85)
                            } else {
                                p.text3
                            },
                        );
                    } else {
                        text_clipped(
                            ui.painter(),
                            Rect::from_min_max(
                                Pos2::new(label_x, row.top()),
                                Pos2::new(max_label_right, row.bottom()),
                            ),
                            &row_item.label,
                            name_font,
                            if is_sel { p.accent_on_fill } else { p.text },
                            Align2::LEFT_CENTER,
                        );
                        ui.painter().text(
                            Pos2::new(row.right() - 8.0, row.center().y),
                            Align2::RIGHT_CENTER,
                            &count_str,
                            count_font,
                            if is_sel {
                                p.accent_on_fill.gamma_multiply(0.85)
                            } else {
                                p.text3
                            },
                        );
                    }
                } else {
                    let icon_x = row.left() + indent + 20.0;
                    paint_file(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(icon_x, row.center().y),
                            Vec2::splat(13.0),
                        ),
                        &row_item.label,
                        theme,
                        false,
                    );
                    let text_x = row.left() + indent + 32.0;
                    let name_font = FontId::proportional(12.5);
                    let name_color = if is_sel {
                        p.accent_on_fill
                    } else {
                        p.git_untracked
                    };
                    let name_w = text_width(ui.painter(), &row_item.label, name_font.clone());
                    let max_r = row.right() - 8.0;
                    if text_x + name_w > max_r {
                        text_clipped(
                            ui.painter(),
                            Rect::from_min_max(
                                Pos2::new(text_x, row.top()),
                                Pos2::new(max_r, row.bottom()),
                            ),
                            &row_item.label,
                            name_font,
                            name_color,
                            Align2::LEFT_CENTER,
                        );
                    } else {
                        ui.painter().text(
                            Pos2::new(text_x, row.center().y),
                            Align2::LEFT_CENTER,
                            &row_item.label,
                            name_font,
                            name_color,
                        );
                        if !row_item.dir_hint.is_empty() {
                            let hint_x = text_x + name_w + 8.0;
                            if hint_x + 12.0 < max_r {
                                text_clipped(
                                    ui.painter(),
                                    Rect::from_min_max(
                                        Pos2::new(hint_x, row.top()),
                                        Pos2::new(max_r, row.bottom()),
                                    ),
                                    &row_item.dir_hint,
                                    FontId::proportional(11.5),
                                    if is_sel {
                                        p.accent_on_fill.gamma_multiply(0.85)
                                    } else {
                                        p.text3
                                    },
                                    Align2::LEFT_CENTER,
                                );
                            }
                        }
                    }
                }

                if resp.secondary_clicked() {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                        secondary_row = Some((pos, row_item.key.clone()));
                    } else {
                        secondary_row = Some((row.center(), row_item.key.clone()));
                    }
                } else if resp.double_clicked() && !chev_clicked {
                    if row_item.is_dir {
                        toggle_dir = Some(row_item.key.clone());
                    } else {
                        open_file_rel = Some(row_item.key.clone());
                    }
                } else if resp.clicked() && !chev_clicked {
                    clicked_row = Some((row_idx, row_item.key.clone(), row_item.is_dir));
                }
            }
        });
    });

    if let Some((row_idx, key, _is_dir)) = clicked_row {
        state.context_menu = None;
        state.view_menu_open = false;
        if modifiers.shift {
            if let Some(anchor) = state.anchor_key.clone() {
                if let Some(start) = state.rows.iter().position(|r| r.key == anchor) {
                    let (lo, hi) = if start <= row_idx {
                        (start, row_idx)
                    } else {
                        (row_idx, start)
                    };
                    state.selected_keys.clear();
                    for r in &state.rows[lo..=hi] {
                        state.selected_keys.insert(r.key.clone());
                    }
                } else {
                    state.selected_keys.clear();
                    state.selected_keys.insert(key.clone());
                    state.anchor_key = Some(key);
                }
            } else {
                state.selected_keys.clear();
                state.selected_keys.insert(key.clone());
                state.anchor_key = Some(key);
            }
        } else if modifiers.command || modifiers.ctrl {
            if !state.selected_keys.remove(&key) {
                state.selected_keys.insert(key.clone());
            }
            state.anchor_key = Some(key);
        } else {
            state.selected_keys.clear();
            state.selected_keys.insert(key.clone());
            state.anchor_key = Some(key);
        }
    }
    if let Some(dir_key) = toggle_dir {
        if !state.collapsed_dirs.remove(&dir_key) {
            state.collapsed_dirs.insert(dir_key);
        }
        state.rows_dirty = true;
    }
    if let Some((pos, key)) = secondary_row {
        state.view_menu_open = false;
        if !state.selected_keys.contains(&key) {
            state.selected_keys.clear();
            state.selected_keys.insert(key.clone());
            state.anchor_key = Some(key);
        }
        state.context_menu = Some(pos);
    }

    // Footer with bottom-right `Close` button
    let footer = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - FOOTER_H), rect.max);
    ui.painter().hline(
        footer.x_range(),
        footer.top() + 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let close_rect = Rect::from_min_size(
        Pos2::new(footer.right() - 88.0, footer.center().y - 13.0),
        Vec2::new(72.0, 26.0),
    );
    if secondary_button(
        ui,
        close_rect,
        crate::tr!(model, "Close", "关闭"),
        None,
        theme,
    )
    .clicked()
    {
        *close = true;
    }

    // View options popover (`Group by Directory`)
    if state.view_menu_open {
        let label = crate::tr!(model, "Group by Directory", "按目录分组");
        let w = menu_width(ui, [label], 172.0);
        let menu_rect = Rect::from_min_size(
            Pos2::new(eye_rect.left(), eye_rect.bottom() + 4.0),
            Vec2::new(w, MENU_ROW_H + 8.0),
        );
        menu_frame(ui, menu_rect, theme);
        let row = Rect::from_min_size(
            Pos2::new(menu_rect.left() + 4.0, menu_rect.top() + 4.0),
            Vec2::new(w - 8.0, MENU_ROW_H),
        );
        let clicked = menu_row(
            ui,
            theme,
            row,
            ui.scope_id().with("unv-view-dir"),
            label,
            false,
            true,
        );
        if state.tree_view {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(
                    Pos2::new(row.right() - 12.0, row.center().y),
                    Vec2::splat(11.0),
                ),
                Icon::Check,
                p.accent,
            );
        }
        if clicked {
            state.tree_view = !state.tree_view;
            state.view_menu_open = false;
        } else if ui.input(|i| i.pointer.any_pressed())
            && !ui.rect_contains_pointer(menu_rect)
            && !ui.rect_contains_pointer(eye_rect)
        {
            state.view_menu_open = false;
        }
    }

    // Row right-click context menu
    if let Some(pos) = state.context_menu {
        let single_file = single_selected_file(state);
        let add_label = crate::tr!(model, "Add to VCS", "添加到 VCS");
        let jump_label = crate::tr!(model, "Jump to Source", "跳转到源代码");
        let del_label = crate::tr!(model, "Delete…", "删除…");
        let labels: Vec<&str> = if single_file.is_some() {
            vec![add_label, jump_label, del_label]
        } else {
            vec![add_label, del_label]
        };
        let menu_w = menu_width(ui, labels.iter().copied(), 168.0);
        let menu_h = labels.len() as f32 * MENU_ROW_H + 8.0;
        let mx = pos
            .x
            .min(rect.right() - menu_w - 8.0)
            .max(rect.left() + 8.0);
        let my = pos
            .y
            .min(rect.bottom() - menu_h - 8.0)
            .max(rect.top() + 8.0);
        let menu_rect = Rect::from_min_size(Pos2::new(mx, my), Vec2::new(menu_w, menu_h));
        menu_frame(ui, menu_rect, theme);

        let mut y = menu_rect.top() + 4.0;
        let add_row = Rect::from_min_size(
            Pos2::new(menu_rect.left() + 4.0, y),
            Vec2::new(menu_w - 8.0, MENU_ROW_H),
        );
        if menu_row(
            ui,
            theme,
            add_row,
            ui.scope_id().with("unv-ctx-add"),
            add_label,
            false,
            true,
        ) {
            trigger_add = true;
            state.context_menu = None;
        }
        y += MENU_ROW_H;

        if let Some(file_rel) = single_file {
            let jump_row = Rect::from_min_size(
                Pos2::new(menu_rect.left() + 4.0, y),
                Vec2::new(menu_w - 8.0, MENU_ROW_H),
            );
            if menu_row(
                ui,
                theme,
                jump_row,
                ui.scope_id().with("unv-ctx-jump"),
                jump_label,
                false,
                true,
            ) {
                open_file_rel = Some(file_rel);
                state.context_menu = None;
            }
            y += MENU_ROW_H;
        }

        let del_row = Rect::from_min_size(
            Pos2::new(menu_rect.left() + 4.0, y),
            Vec2::new(menu_w - 8.0, MENU_ROW_H),
        );
        if menu_row(
            ui,
            theme,
            del_row,
            ui.scope_id().with("unv-ctx-del"),
            del_label,
            true,
            true,
        ) {
            trigger_delete = true;
            state.context_menu = None;
        } else if ui.input(|i| i.pointer.any_pressed()) && !ui.rect_contains_pointer(menu_rect) {
            state.context_menu = None;
        }
    }

    if trigger_add {
        let files = resolve_selected_files(state);
        if !files.is_empty() {
            model.queue(Command::AddToVcs(files));
        }
    }
    if trigger_delete {
        let files = resolve_selected_files(state);
        if !files.is_empty() {
            state.pending_delete = Some(files);
        }
    }
    if let Some(rel) = open_file_rel {
        let abs = project_root.join(&rel);
        if let Err(err) = model.open_file_in(project_idx, abs) {
            model.toast(err, ToastKind::Error);
        }
    }

    // Inline delete confirmation card so selection/scroll state stays intact
    if let Some(paths) = state.pending_delete.clone() {
        let scrim = Color32::from_black_alpha(120);
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(theme.style.modal_radius),
            scrim,
        );
        let confirm_rect = Rect::from_center_size(
            rect.center(),
            Vec2::new((rect.width() - 64.0).min(420.0), 146.0),
        );
        frame(ui, confirm_rect, theme);
        let title = if zh {
            "删除未版本控制的文件"
        } else {
            "Delete Unversioned Files"
        };
        let count_str = format_file_count(paths.len(), zh);
        let body = if zh {
            format!("确定将选中的 {count_str}移入系统废纸篓？")
        } else {
            format!("Move {count_str} to the trash?")
        };
        ui.painter().text(
            Pos2::new(confirm_rect.left() + 20.0, confirm_rect.top() + 28.0),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(13.5),
            p.text,
        );
        ui.painter().text(
            Pos2::new(confirm_rect.left() + 20.0, confirm_rect.top() + 58.0),
            Align2::LEFT_CENTER,
            body,
            FontId::proportional(12.0),
            p.text2,
        );
        let cancel_btn = Rect::from_min_size(
            Pos2::new(confirm_rect.right() - 172.0, confirm_rect.bottom() - 42.0),
            Vec2::new(72.0, 26.0),
        );
        let ok_btn = Rect::from_min_size(
            Pos2::new(confirm_rect.right() - 92.0, confirm_rect.bottom() - 42.0),
            Vec2::new(72.0, 26.0),
        );
        if secondary_button(
            ui,
            cancel_btn,
            crate::tr!(model, "Cancel", "取消"),
            None,
            theme,
        )
        .clicked()
        {
            state.pending_delete = None;
        }
        if primary_button(
            ui,
            ok_btn,
            crate::tr!(model, "Delete", "删除"),
            None,
            true,
            theme,
        )
        .clicked()
            || ui.input(|i| i.key_pressed(Key::Enter))
        {
            state.pending_delete = None;
            model.queue(Command::DeleteUntrackedPaths(paths));
        }
    }
}
