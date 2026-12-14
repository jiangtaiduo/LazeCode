//! Shelf sidebar: saved shelves with restore/patch/rename actions.

use super::active;
use super::prelude::*;

fn shelf_entry_files(patch: &str) -> Vec<String> {
    patch
        .lines()
        .filter_map(|line| line.strip_prefix("+++ b/"))
        .map(str::to_string)
        .collect()
}

/// 架藏时间：unix 秒 → YYYY/M/D。
fn shelf_date(seconds: u64) -> String {
    unsafe {
        let t = seconds as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        format!("{}/{}/{}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
    }
}

/// File rows come from every shelf; a path selection only resolves inside
/// the shelf that owns the row, never across shelves.
fn shelf_file_selected(rt: &UiRuntime, shelf: &str, path: &str) -> bool {
    rt.shelf_selected.as_deref() == Some(shelf)
        && rt.shelf_file_sel.iter().any(|selected| selected == path)
}

/// 稳定版 Shelf 页签：架藏列表（可展开文件）+ Recently Deleted + 右键。
pub(super) fn shelf_view(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    expand_all: bool,
    collapse_all: bool,
) {
    let p = theme.palette;
    let root = active(model).active_root().to_path_buf();
    if rt.shelf_loaded.as_deref() != Some(root.as_path()) {
        rt.shelf_entries = lazecode_git::shelf_list(&root).unwrap_or_default();
        rt.shelf_deleted = lazecode_git::shelf_list_deleted(&root).unwrap_or_default();
        rt.shelf_files_map.clear();
        for entry in &rt.shelf_entries {
            rt.shelf_files_map
                .insert(entry.name.clone(), shelf_entry_files(&entry.patch));
        }
        rt.shelf_loaded = Some(root.clone());
        rt.shelf_selected = None;
        rt.shelf_file_sel.clear();
    }
    if expand_all || collapse_all {
        let keys: Vec<String> = rt
            .shelf_entries
            .iter()
            .map(|entry| format!("__shelf__::{}", entry.name))
            .collect();
        if let Some(project) = model.active_project_mut() {
            for key in keys {
                if expand_all {
                    project.collapsed_lists.remove(&key);
                } else {
                    project.collapsed_lists.insert(key);
                }
            }
        }
    }

    #[derive(Clone)]
    enum ShRow {
        Header {
            name: String,
            deleted: bool,
            count: usize,
        },
        File {
            shelf: String,
            path: String,
            last: bool,
        },
        DeletedBanner {
            count: usize,
        },
    }
    let mut rows: Vec<ShRow> = Vec::new();
    let collapsed = model
        .active_project()
        .map(|project| project.collapsed_lists.clone())
        .unwrap_or_default();
    for entry in &rt.shelf_entries {
        let files = rt
            .shelf_files_map
            .get(&entry.name)
            .cloned()
            .unwrap_or_default();
        rows.push(ShRow::Header {
            name: entry.name.clone(),
            deleted: false,
            count: files.len(),
        });
        if !collapsed.contains(&format!("__shelf__::{}", entry.name)) {
            let total = files.len();
            for (i, path) in files.iter().enumerate() {
                rows.push(ShRow::File {
                    shelf: entry.name.clone(),
                    path: path.clone(),
                    last: i + 1 == total,
                });
            }
        }
    }
    if !rt.shelf_deleted.is_empty() {
        rows.push(ShRow::DeletedBanner {
            count: rt.shelf_deleted.len(),
        });
        for entry in &rt.shelf_deleted {
            let files = shelf_entry_files(&entry.patch);
            rows.push(ShRow::Header {
                name: entry.name.clone(),
                deleted: true,
                count: files.len(),
            });
        }
    }

    let window_focused = crate::widgets::window_focused(ui.ctx());
    let region_focused =
        rt.list_region_focused(crate::runtime::ActiveListRegion::ShelfList, window_focused);
    let keys_free = !rt.blocks_input(model) && !rt.typing_surface_owns_keys(model, ui.ctx());
    let mut nav_scroll: Option<f32> = None;
    let mut toggle_collapse: Option<String> = None;
    if keys_free {
        if let Some(mv) = crate::list_nav::focused_or_hovered_move(ui, rect, region_focused) {
            let entries: Vec<(usize, String)> = rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| match row {
                    ShRow::Header { name, .. } => Some((index, name.clone())),
                    _ => None,
                })
                .collect();
            let current = rt
                .shelf_selected
                .as_ref()
                .and_then(|sel| entries.iter().position(|(_, name)| name == sel));
            if let Some(next) = crate::list_nav::stepped(current, entries.len(), mv) {
                rt.focus_list_region(model, crate::runtime::ActiveListRegion::ShelfList);
                let (row_index, name) = entries[next].clone();
                rt.shelf_selected = Some(name);
                rt.shelf_file_sel.clear();
                nav_scroll = Some((row_index as f32 * 24.0 - rect.height() * 0.5 + 12.0).max(0.0));
            }
        } else if region_focused && !ui.ctx().text_edit_focused() {
            if let Some(sel) = rt.shelf_selected.clone() {
                let key = format!("__shelf__::{sel}");
                let is_collapsed = collapsed.contains(&key);
                let expand = ui.input(|i| i.key_pressed(Key::ArrowRight)) && is_collapsed;
                let collapse = ui.input(|i| i.key_pressed(Key::ArrowLeft)) && !is_collapsed;
                if expand || collapse {
                    toggle_collapse = Some(key);
                }
            }
        }
    }

    let row_selected: Vec<bool> = rows
        .iter()
        .map(|row| match row {
            ShRow::Header { name, .. } => {
                rt.shelf_selected.as_deref() == Some(name.as_str()) && rt.shelf_file_sel.is_empty()
            }
            ShRow::File { shelf, path, .. } => shelf_file_selected(rt, shelf, path),
            ShRow::DeletedBanner { .. } => false,
        })
        .collect();
    let selected_bg = if region_focused {
        p.selected_row
    } else {
        p.active.gamma_multiply(0.55)
    };
    crate::app_ui::region(ui, rect, "shelf-rows", |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("shelf-scroll")
            .auto_shrink([false, false]);
        if let Some(offset) = nav_scroll {
            area = area.vertical_scroll_offset(offset);
        }
        area.show_rows(ui, 24.0, rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row_index in range {
                let Some(row) = rows.get(row_index) else {
                    continue;
                };
                let radius = crate::widgets::contiguous_row_radius(&row_selected, row_index, 4);
                match row {
                    ShRow::DeletedBanner { count } => {
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 24.0),
                            Sense::hover(),
                        );
                        ui.painter().hline(
                            rect.x_range(),
                            rect.top() + 4.0,
                            Stroke::new(1.0, p.border_soft),
                        );
                        ui.painter().text(
                            Pos2::new(rect.left() + 12.0, rect.center().y + 2.0),
                            Align2::LEFT_CENTER,
                            crate::tr!(model, "Recently Deleted · {count}", "最近删除 · {count}")
                                .replace("{count}", &count.to_string()),
                            FontId::proportional(12.0),
                            p.text2,
                        );
                    }
                    ShRow::Header {
                        name,
                        deleted,
                        count,
                    } => {
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 24.0),
                            Sense::click(),
                        );
                        let selected = row_selected[row_index];
                        if selected {
                            ui.painter().rect_filled(
                                rect.shrink2(Vec2::new(2.0, 0.0)),
                                radius,
                                selected_bg,
                            );
                        } else if response.hovered() {
                            ui.painter().rect_filled(
                                rect.shrink2(Vec2::new(2.0, 0.0)),
                                egui::CornerRadius::same(4),
                                p.hover,
                            );
                        }
                        let expanded =
                            !collapsed.contains(&format!("__shelf__::{name}")) && !deleted;
                        let chev_rect = Rect::from_center_size(
                            Pos2::new(rect.left() + 10.0, rect.center().y),
                            Vec2::splat(16.0),
                        );
                        let chev_resp = if *deleted {
                            None
                        } else {
                            Some(ui.interact(
                                chev_rect,
                                ui.scope_id().with(("shelf-chev", name.as_str())),
                                Sense::click(),
                            ))
                        };
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(rect.left() + 10.0, rect.center().y),
                                Vec2::splat(11.0),
                            ),
                            if expanded {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            },
                            p.text3,
                        );
                        if chev_resp.as_ref().is_some_and(egui::Response::clicked) {
                            toggle_collapse = Some(format!("__shelf__::{name}"));
                        }
                        let mut name_rect = rect;
                        name_rect.min.x = rect.left() + 24.0;
                        name_rect.max.x = rect.right() - 140.0;
                        let mut name_color = if *deleted { p.text3 } else { p.text };
                        if response.hovered() && !selected {
                            name_color = p.text_bright;
                        }
                        text_clipped(
                            ui.painter(),
                            name_rect,
                            name,
                            FontId::proportional(12.5),
                            name_color,
                            Align2::LEFT_CENTER,
                        );
                        if *deleted {
                            // 删除行：按真实绘制字宽绘制删除线，避免 CJK 偏短。
                            let strike_w = crate::widgets::text_width(
                                ui.painter(),
                                name,
                                FontId::proportional(12.5),
                            )
                            .min(name_rect.width());
                            ui.painter().hline(
                                (rect.left() + 24.0)..=(rect.left() + 24.0 + strike_w),
                                rect.center().y,
                                Stroke::new(1.0, p.text3),
                            );
                        }
                        let meta_date = shelf_date(
                            rt.shelf_deleted
                                .iter()
                                .chain(rt.shelf_entries.iter())
                                .find(|entry| &entry.name == name)
                                .map(|entry| entry.created)
                                .unwrap_or(0),
                        );
                        let meta_text = if model.settings.language.is_zh() {
                            format!("{count} 个文件，{meta_date}")
                        } else if *count == 1 {
                            format!("1 file, {meta_date}")
                        } else {
                            format!("{count} files, {meta_date}")
                        };
                        ui.painter().text(
                            Pos2::new(rect.right() - 10.0, rect.center().y),
                            Align2::RIGHT_CENTER,
                            meta_text,
                            FontId::proportional(11.0),
                            p.text3,
                        );
                        if response.double_clicked() && !deleted {
                            toggle_collapse = Some(format!("__shelf__::{name}"));
                        }
                        if response.clicked()
                            && !chev_resp.as_ref().is_some_and(egui::Response::clicked)
                        {
                            rt.focus_list_region(
                                model,
                                crate::runtime::ActiveListRegion::ShelfList,
                            );
                            rt.shelf_selected = Some(name.clone());
                            rt.shelf_file_sel.clear();
                        }
                        if response.secondary_clicked() {
                            rt.focus_list_region(
                                model,
                                crate::runtime::ActiveListRegion::ShelfList,
                            );
                            let mut parts = vec![name.clone(), u8::from(*deleted).to_string()];
                            if !deleted {
                                if let Some(files) = rt.shelf_files_map.get(name) {
                                    parts.extend(files.iter().cloned());
                                }
                            }
                            let payload = parts.join("\u{1}");
                            rt.open_menu(
                                crate::runtime::MenuKind::ShelfContext {
                                    project: model.active_project.unwrap_or(0),
                                },
                                rect,
                                Some(payload),
                            );
                        }
                    }
                    ShRow::File { shelf, path, last } => {
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 24.0),
                            Sense::click(),
                        );
                        let row_rect = Rect::from_min_max(
                            Pos2::new(rect.left() + 22.0, rect.top()),
                            Pos2::new(rect.right() - 2.0, rect.bottom()),
                        );
                        let selected = row_selected[row_index];
                        if selected {
                            ui.painter().rect_filled(row_rect, radius, selected_bg);
                        } else if response.hovered() {
                            ui.painter().rect_filled(
                                row_rect,
                                egui::CornerRadius::same(4),
                                p.hover,
                            );
                        }
                        let name = path.rsplit('/').next().unwrap_or(path);
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row_rect.left() + 16.0, row_rect.center().y),
                                Vec2::splat(13.0),
                            ),
                            Icon::File,
                            p.text3,
                        );
                        text_clipped(
                            ui.painter(),
                            Rect::from_min_max(
                                Pos2::new(row_rect.left() + 28.0, row_rect.top()),
                                Pos2::new(row_rect.right() - 120.0, row_rect.bottom()),
                            ),
                            name,
                            FontId::proportional(12.0),
                            p.text,
                            Align2::LEFT_CENTER,
                        );
                        text_clipped(
                            ui.painter(),
                            Rect::from_min_max(
                                Pos2::new(row_rect.right() - 220.0, row_rect.top()),
                                Pos2::new(row_rect.right() - 10.0, row_rect.bottom()),
                            ),
                            path.trim_end_matches(name).trim_end_matches('/'),
                            FontId::proportional(11.0),
                            p.text3,
                            Align2::RIGHT_CENTER,
                        );
                        if response.clicked() {
                            rt.focus_list_region(
                                model,
                                crate::runtime::ActiveListRegion::ShelfList,
                            );
                            if !rt.shelf_selected.as_deref().is_some_and(|s| s == shelf) {
                                rt.shelf_selected = Some(shelf.clone());
                                rt.shelf_file_sel.clear();
                            }
                            if let Some(pos) =
                                rt.shelf_file_sel.iter().position(|entry| entry == path)
                            {
                                rt.shelf_file_sel.remove(pos);
                            } else {
                                rt.shelf_file_sel.push(path.clone());
                            }
                        }
                        if response.secondary_clicked() {
                            rt.focus_list_region(
                                model,
                                crate::runtime::ActiveListRegion::ShelfList,
                            );
                            let paths = if shelf_file_selected(rt, shelf, path) {
                                rt.shelf_file_sel.clone()
                            } else {
                                rt.shelf_selected = Some(shelf.clone());
                                rt.shelf_file_sel = vec![path.clone()];
                                vec![path.clone()]
                            };
                            let payload = std::iter::once(shelf.clone())
                                .chain(std::iter::once("0".to_string()))
                                .chain(paths)
                                .collect::<Vec<_>>()
                                .join("\u{1}");
                            rt.open_menu(
                                crate::runtime::MenuKind::ShelfContext {
                                    project: model.active_project.unwrap_or(0),
                                },
                                row_rect,
                                Some(payload),
                            );
                        }
                        let _ = last;
                    }
                }
            }
        });
    });
    if let Some(key) = toggle_collapse {
        if let Some(project) = model.active_project_mut() {
            if !project.collapsed_lists.remove(&key) {
                project.collapsed_lists.insert(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_selection_does_not_leak_across_shelves() {
        let mut rt = UiRuntime::default();
        rt.shelf_selected = Some("A".to_string());
        rt.shelf_file_sel.push("src/lib.rs".to_string());

        assert!(shelf_file_selected(&rt, "A", "src/lib.rs"));
        assert!(!shelf_file_selected(&rt, "B", "src/lib.rs"));
    }
}
