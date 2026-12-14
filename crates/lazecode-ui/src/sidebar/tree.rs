//! Explorer tree: file tree, git decorations and search matches.

use super::prelude::*;
use super::{side_head, SideAction, HEAD_H, ROW_H};
use egui::Key;
use std::path::Path;

pub(super) fn explorer(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
) {
    let head = Rect::from_min_size(rect.min, Vec2::new(rect.width(), HEAD_H));
    let actions = [
        SideAction {
            icon: Icon::Locate,
            id: "locate",
            active: false,
            tooltip: crate::tr!(model, "Select Opened File", "在树中定位已打开的文件").to_string(),
        },
        SideAction {
            icon: Icon::AutoLocate,
            id: "auto-locate",
            active: model.ui.auto_locate,
            tooltip: crate::tr!(model, "Always Select Opened File", "自动定位树中打开的文件")
                .to_string(),
        },
        SideAction {
            icon: Icon::CollapseAll,
            id: "collapse-all",
            active: false,
            tooltip: crate::tr!(model, "Collapse All", "全部折叠").to_string(),
        },
        SideAction {
            icon: Icon::Folder,
            id: "open-folder",
            active: false,
            tooltip: crate::tr!(model, "Open Project...", "打开项目...").to_string(),
        },
    ];
    if let Some(action) = side_head(
        ui,
        theme,
        head,
        crate::tr!(model, "Project", "项目"),
        &actions,
    ) {
        match action {
            0 => {
                model.locate_active_file(false);
            }
            1 => {
                model.ui.auto_locate = !model.ui.auto_locate;
                if model.ui.auto_locate {
                    model.locate_active_file(true);
                }
                model.save_workspace();
            }
            2 => {
                if let Some(project) = model.active_project_mut() {
                    project.expanded.clear();
                    project.root_expanded = false;
                }
            }
            3 => {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    let _ = model.open_project(folder);
                }
            }
            _ => {}
        }
    }

    let list = Rect::from_min_max(Pos2::new(rect.left(), head.bottom()), rect.max);
    if theme.style.island_radius == 0 {
        ui.painter().rect_filled(list, 0.0, theme.chrome_sidebar());
    }
    draw_tree(ui, model, rt, theme, list);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TreeKeyOutcome {
    ToggleFolder,
    Select(usize),
    None,
}

/// Right expands a closed folder or steps into an open one; Left collapses an
/// open folder or steps out to its parent. Matches PyCharm's tree behaviour.
fn tree_key_outcome(rows: &[VisibleRow], index: usize, right: bool) -> TreeKeyOutcome {
    let row = &rows[index];
    if right {
        if row.kind == NodeKind::Folder && !row.expanded {
            TreeKeyOutcome::ToggleFolder
        } else if index + 1 < rows.len() && rows[index + 1].depth > row.depth {
            TreeKeyOutcome::Select(index + 1)
        } else {
            TreeKeyOutcome::None
        }
    } else if row.kind == NodeKind::Folder && row.expanded {
        TreeKeyOutcome::ToggleFolder
    } else {
        rows[..index]
            .iter()
            .rposition(|candidate| candidate.depth < row.depth)
            .map_or(TreeKeyOutcome::None, TreeKeyOutcome::Select)
    }
}

pub(super) fn draw_tree(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
) {
    let p = theme.palette;
    let active_index = model
        .active_project
        .expect("sidebar drawn without an active project");
    let filter = model.ui.tree_filter.to_lowercase();
    let (rows, changes): (Vec<VisibleRow>, HashMap<String, char>) = {
        let project = &model.projects[active_index];
        let tree = project.active_tree();
        let changes = project
            .changes()
            .iter()
            .map(|change| (change.path.clone(), change.letter()))
            .collect();
        let mut rows = Vec::new();
        if project.is_single_file {
            if filter.is_empty() {
                rows = visible_rows(tree, &project.expanded);
            } else {
                collect_matches(&tree.nodes, &filter, 0, &mut rows);
            }
        } else {
            // 对齐稳定版：第一行为项目根目录节点 (ProjectDrawer tree-root-item)
            rows.push(VisibleRow {
                path: std::path::PathBuf::new(),
                name: project.name.clone(),
                kind: NodeKind::Folder,
                depth: 0,
                expanded: project.root_expanded,
            });
            if filter.is_empty() {
                if project.root_expanded {
                    for mut r in visible_rows(tree, &project.expanded) {
                        r.depth += 1;
                        rows.push(r);
                    }
                }
            } else {
                // Filtering searches the whole tree: the root being collapsed
                // must not hide matches the user explicitly asked to see.
                let mut matches = Vec::new();
                collect_matches(&tree.nodes, &filter, 1, &mut matches);
                rows.extend(matches);
            }
        }
        (rows, changes)
    };

    let show_filter = !model.ui.tree_filter.is_empty();
    let list_rect = if show_filter {
        let input_rect = Rect::from_min_size(
            Pos2::new(rect.left() + 10.0, rect.top() + 6.0),
            Vec2::new(rect.width() - 20.0, 24.0),
        );
        ui.painter()
            .rect_filled(input_rect, egui::CornerRadius::same(5), p.panel);
        ui.painter().rect_stroke(
            input_rect,
            egui::CornerRadius::same(5),
            Stroke::new(1.0, p.border_soft),
            StrokeKind::Inside,
        );
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(input_rect.left() + 13.0, input_rect.center().y),
                Vec2::splat(12.0),
            ),
            Icon::Search,
            p.text3,
        );
        let field = Rect::from_min_max(
            Pos2::new(input_rect.left() + 24.0, input_rect.top() + 2.0),
            Pos2::new(input_rect.right() - 26.0, input_rect.bottom() - 2.0),
        );
        let mut filter_value = model.ui.tree_filter.clone();
        let response = ui.put(
            field,
            TextEdit::singleline(&mut filter_value)
                .frame(egui::Frame::NONE)
                .align(egui::Align2::LEFT_CENTER)
                .hint_text(crate::tr!(model, "Filter files", "过滤文件"))
                .font(FontId::proportional(12.5)),
        );
        if response.changed() {
            model.ui.tree_filter = filter_value;
        }
        let clear_rect = Rect::from_center_size(
            Pos2::new(input_rect.right() - 13.0, input_rect.center().y),
            Vec2::splat(16.0),
        );
        if crate::widgets::icon_button(ui, clear_rect, Icon::X, false, theme).clicked() {
            model.ui.tree_filter.clear();
        }
        Rect::from_min_max(Pos2::new(rect.left(), input_rect.bottom() + 4.0), rect.max)
    } else {
        Rect::from_min_max(Pos2::new(rect.left(), rect.top() + 2.0), rect.max)
    };
    let _active_tab = model.projects[active_index].active_tab;
    let active_rel = model.projects[active_index]
        .active_tab
        .and_then(|id| model.projects[active_index].tab_by_id(id))
        .and_then(|tab| {
            tab.path().map(|path| {
                std::path::Path::new(path)
                    .strip_prefix(model.projects[active_index].active_root())
                    .map(|rel| rel.to_path_buf())
                    .unwrap_or_else(|_| std::path::PathBuf::from(path))
            })
        });
    let window_focused = crate::widgets::window_focused(ui.ctx());
    let tree_focused =
        rt.list_region_focused(crate::runtime::ActiveListRegion::FilesTree, window_focused);
    // Keyboard: ↑/↓/Home/End move selection while the pointer is over the tree.
    let keys_free = crate::list_nav::keys_free(ui, model, rt);
    if keys_free {
        if let Some(mv) = crate::list_nav::hovered_move(ui, list_rect) {
            let current = model
                .ui
                .tree_selected
                .as_ref()
                .and_then(|sel| rows.iter().position(|row| &row.path == sel))
                .or_else(|| {
                    active_rel
                        .as_ref()
                        .and_then(|rel| rows.iter().position(|row| rel == &row.path))
                });
            if let Some(next) = crate::list_nav::stepped(current, rows.len(), mv) {
                rt.focus_list_region(model, crate::runtime::ActiveListRegion::FilesTree);
                let path = rows[next].path.clone();
                model.ui.tree_selected = Some(path.clone());
                model.ui.tree_selection.clear();
                model.ui.tree_selection.insert(path.clone());
                model.ui.tree_reveal = Some((path, true));
            }
        }
    }

    // PyCharm-style horizontal moves & focused tree actions (Enter / F2 / Delete / Speed Search).
    if keys_free && ui.rect_contains_pointer(list_rect) && !ui.ctx().text_edit_focused() {
        let horizontal = ui.input(|input| {
            let plain = !input.modifiers.command && !input.modifiers.ctrl && !input.modifiers.alt;
            if !plain {
                None
            } else if input.key_pressed(Key::ArrowRight) {
                Some(true)
            } else if input.key_pressed(Key::ArrowLeft) {
                Some(false)
            } else {
                None
            }
        });
        if let Some(right) = horizontal {
            let current = model
                .ui
                .tree_selected
                .as_ref()
                .and_then(|sel| rows.iter().position(|row| &row.path == sel))
                .or_else(|| {
                    active_rel
                        .as_ref()
                        .and_then(|rel| rows.iter().position(|row| rel == &row.path))
                });
            if let Some(index) = current {
                match tree_key_outcome(&rows, index, right) {
                    TreeKeyOutcome::ToggleFolder => {
                        toggle_folder(model, active_index, &rows[index].path);
                    }
                    TreeKeyOutcome::Select(next) => {
                        rt.focus_list_region(model, crate::runtime::ActiveListRegion::FilesTree);
                        let path = rows[next].path.clone();
                        model.ui.tree_selected = Some(path.clone());
                        model.ui.tree_selection.clear();
                        model.ui.tree_selection.insert(path.clone());
                        model.ui.tree_reveal = Some((path, true));
                    }
                    TreeKeyOutcome::None => {}
                }
            }
        }
    }
    if keys_free && tree_focused && !ui.ctx().text_edit_focused() {
        let (enter, f2, delete_pressed, esc, copy_key, cut_key, paste_key, typed) =
            ui.input(|input| {
                let plain =
                    !input.modifiers.command && !input.modifiers.ctrl && !input.modifiers.alt;
                let cmd_only = input.modifiers.command
                    && !input.modifiers.shift
                    && !input.modifiers.alt
                    && !input.modifiers.ctrl;
                let text: String = if plain {
                    input
                        .events
                        .iter()
                        .filter_map(|ev| match ev {
                            egui::Event::Text(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect()
                } else {
                    String::new()
                };
                let is_plain_cmd_key = |target: Key| {
                    (cmd_only && input.key_pressed(target))
                        || input.events.iter().any(|ev| {
                            matches!(
                                ev,
                                egui::Event::Key {
                                    key,
                                    pressed: true,
                                    modifiers,
                                    ..
                                } if *key == target
                                    && modifiers.command
                                    && !modifiers.shift
                                    && !modifiers.alt
                                    && !modifiers.ctrl
                            )
                        })
                };
                let copy_ev = tree_focused
                    && (input
                        .events
                        .iter()
                        .any(|ev| matches!(ev, egui::Event::Copy))
                        || is_plain_cmd_key(Key::C));
                let cut_ev = tree_focused
                    && (input.events.iter().any(|ev| matches!(ev, egui::Event::Cut))
                        || is_plain_cmd_key(Key::X));
                let paste_ev = tree_focused
                    && (input
                        .events
                        .iter()
                        .any(|ev| matches!(ev, egui::Event::Paste(_)))
                        || is_plain_cmd_key(Key::V));
                (
                    plain && input.key_pressed(Key::Enter),
                    plain && input.key_pressed(Key::F2),
                    input.key_pressed(Key::Delete)
                        || (input.modifiers.command && input.key_pressed(Key::Backspace)),
                    input.key_pressed(Key::Escape),
                    copy_ev,
                    cut_ev,
                    paste_ev,
                    text,
                )
            });
        if esc && !model.ui.tree_filter.is_empty() {
            model.ui.tree_filter.clear();
        } else if !typed.is_empty() && typed.chars().all(|c| !c.is_control()) {
            model.ui.tree_filter.push_str(&typed);
        }
        let selected_row = model
            .ui
            .tree_selected
            .as_ref()
            .and_then(|sel| rows.iter().find(|row| &row.path == sel));
        if enter {
            if let Some(row) = selected_row {
                match row.kind {
                    NodeKind::Folder => {
                        if row.path.as_os_str().is_empty() {
                            let project = &mut model.projects[active_index];
                            project.root_expanded = !project.root_expanded;
                        } else {
                            toggle_folder(model, active_index, &row.path);
                        }
                    }
                    NodeKind::File => {
                        let path = model.projects[active_index].active_root().join(&row.path);
                        match model.open_file_in(active_index, path) {
                            Ok(id) => {
                                model.ui.reveal_editor_area();
                                rt.set_editor_focus(id);
                                rt.focus_list_region(
                                    model,
                                    crate::runtime::ActiveListRegion::Editor,
                                );
                            }
                            Err(err) => model.toast(err, ToastKind::Error),
                        }
                    }
                }
            }
        } else if f2 {
            if let Some(row) = selected_row {
                if !row.path.as_os_str().is_empty() {
                    let abs = model.projects[active_index].active_root().join(&row.path);
                    let name = abs
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    rt.dialog = crate::runtime::DialogState::RenamePath {
                        old_path: abs,
                        value: name,
                        error: None,
                    };
                }
            }
        } else if delete_pressed {
            let root = model.projects[active_index].active_root().to_path_buf();
            if model.ui.tree_selection.len() > 1 {
                let paths: Vec<std::path::PathBuf> = model
                    .ui
                    .tree_selection
                    .iter()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| root.join(p))
                    .collect();
                if !paths.is_empty() {
                    rt.dialog = crate::runtime::DialogState::ConfirmDeleteUntracked { paths };
                }
            } else if let Some(row) = selected_row {
                if !row.path.as_os_str().is_empty() {
                    rt.dialog = crate::runtime::DialogState::DeletePath {
                        path: root.join(&row.path),
                        is_dir: row.kind == NodeKind::Folder,
                    };
                }
            }
        } else if copy_key || cut_key {
            let root = model.projects[active_index].active_root().to_path_buf();
            let mut paths: Vec<std::path::PathBuf> = if !model.ui.tree_selection.is_empty() {
                model
                    .ui
                    .tree_selection
                    .iter()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| root.join(p))
                    .collect()
            } else if let Some(row) = selected_row {
                if !row.path.as_os_str().is_empty() {
                    vec![root.join(&row.path)]
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            paths.sort();
            let mode = if cut_key {
                crate::runtime::TreeClipboardMode::Cut
            } else {
                crate::runtime::TreeClipboardMode::Copy
            };
            rt.set_tree_clipboard(ui.ctx(), model, mode, paths);
        } else if paste_key {
            let root = model.projects[active_index].active_root().to_path_buf();
            let target_dir = if let Some(row) = selected_row {
                if row.kind == NodeKind::Folder {
                    if row.path.as_os_str().is_empty() {
                        root
                    } else {
                        root.join(&row.path)
                    }
                } else {
                    let abs = root.join(&row.path);
                    abs.parent().unwrap_or(&root).to_path_buf()
                }
            } else {
                root
            };
            rt.paste_tree_clipboard(model, &target_dir);
        }
    }
    let mut chevron_click: Option<std::path::PathBuf> = None;
    let mut drop_target_dir: Option<std::path::PathBuf> = None;
    let target_reveal = model.ui.tree_reveal.clone();
    // `show_rows` only builds visible rows, so scroll before virtualization
    // and clear the request after the frame.
    let reveal_offset = target_reveal
        .as_ref()
        .filter(|(_, quiet)| !*quiet)
        .and_then(|(rel, _)| rows.iter().position(|row| &row.path == rel))
        .map(|index| crate::list_nav::centered_scroll(index, ROW_H, list_rect.height()));
    let row_selected: Vec<bool> = rows
        .iter()
        .map(|row| {
            model.ui.tree_selection.contains(&row.path)
                || (model.ui.tree_selection.is_empty()
                    && (model
                        .ui
                        .tree_selected
                        .as_ref()
                        .is_some_and(|sel| sel == &row.path)
                        || (model.ui.tree_selected.is_none()
                            && tree_focused
                            && active_rel.as_ref().is_some_and(|rel| rel == &row.path))))
        })
        .collect();
    crate::app_ui::region(ui, list_rect, "tree-scroll", |ui| {
        // `show_rows` adds item spacing between virtual rows; the rows already
        // have a fixed height, so drop the gap.
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("tree")
            .auto_shrink([false, false]);
        if let Some(offset) = reveal_offset {
            area = area.vertical_scroll_offset(offset);
        }
        area.show_rows(ui, ROW_H, rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let root_abs = model.projects[active_index].active_root().to_path_buf();
            for index in range {
                let row = &rows[index];
                let sense = if row.path.as_os_str().is_empty() {
                    Sense::click()
                } else {
                    Sense::click_and_drag()
                };
                let (draw_rect, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), sense);
                if response.drag_started_by(egui::PointerButton::Primary)
                    && !row.path.as_os_str().is_empty()
                {
                    let mut drag_rel: Vec<std::path::PathBuf> =
                        if model.ui.tree_selection.contains(&row.path) {
                            model
                                .ui
                                .tree_selection
                                .iter()
                                .filter(|p| !p.as_os_str().is_empty())
                                .cloned()
                                .collect()
                        } else {
                            vec![row.path.clone()]
                        };
                    drag_rel.sort();
                    let drag_abs: Vec<std::path::PathBuf> =
                        drag_rel.into_iter().map(|rel| root_abs.join(rel)).collect();
                    if !drag_abs.is_empty() {
                        rt.tree_drag_paths = Some(drag_abs);
                    }
                }
                if let Some(drag_paths) = &rt.tree_drag_paths {
                    if ui.rect_contains_pointer(draw_rect) {
                        let cand_dir = if row.kind == NodeKind::Folder {
                            if row.path.as_os_str().is_empty() {
                                root_abs.clone()
                            } else {
                                root_abs.join(&row.path)
                            }
                        } else {
                            let abs = root_abs.join(&row.path);
                            abs.parent().unwrap_or(&root_abs).to_path_buf()
                        };
                        let valid = !drag_paths.iter().any(|src| {
                            *src == cand_dir
                                || src.parent() == Some(cand_dir.as_path())
                                || (src.is_dir() && cand_dir.starts_with(src))
                        });
                        if valid {
                            drop_target_dir = Some(cand_dir);
                            if row.kind == NodeKind::Folder {
                                ui.painter().rect_stroke(
                                    draw_rect.shrink(0.5),
                                    egui::CornerRadius::same(4),
                                    Stroke::new(1.5, p.accent_line),
                                    StrokeKind::Inside,
                                );
                            }
                        }
                    }
                }
                let selected = row_selected[index];
                if selected {
                    let bg = if window_focused {
                        p.active
                    } else {
                        p.active.gamma_multiply(0.55)
                    };
                    ui.painter().rect_filled(
                        draw_rect,
                        crate::widgets::contiguous_row_radius(&row_selected, index, 4),
                        bg,
                    );
                } else if response.hovered() {
                    ui.painter()
                        .rect_filled(draw_rect, egui::CornerRadius::same(4), p.hover);
                }
                // The active editor file keeps its own marker, independent of
                // the multi-selection: locating a tab must not wipe the work
                // set, and a stale selection must not hide where the active
                // file lives.
                if active_rel.as_ref().is_some_and(|rel| rel == &row.path) {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            Pos2::new(draw_rect.left() + 1.0, draw_rect.top() + 3.0),
                            Vec2::new(2.0, ROW_H - 6.0),
                        ),
                        egui::CornerRadius::same(1),
                        p.accent,
                    );
                }
                if let Some((target_rel, quiet)) = &target_reveal {
                    if &row.path == target_rel {
                        if *quiet {
                            response.scroll_to_me(None);
                        } else {
                            response.scroll_to_me(Some(egui::Align::Center));
                        }
                    }
                }
                if let Some((flash_path, at)) = &model.ui.locate_flash {
                    if flash_path == &row.path {
                        let elapsed = at.elapsed().as_secs_f32();
                        if elapsed < 1.5 {
                            let pulse = ((1.5 - elapsed) / 1.5).max(0.0);
                            ui.painter().rect_filled(
                                draw_rect,
                                egui::CornerRadius::same(4),
                                p.accent.gamma_multiply(pulse * 0.45),
                            );
                        }
                    }
                }
                let is_git_ignored = model.projects[active_index].is_git_ignored(&row.path);
                let pad = 7.0 + row.depth as f32 * 13.0;
                // Subtle indent guides for nested directory clarity.
                if row.depth > 1 {
                    for d in 1..row.depth {
                        let gx = draw_rect.left() + 7.0 + d as f32 * 13.0 + 6.0;
                        ui.painter()
                            .vline(gx, draw_rect.y_range(), Stroke::new(1.0, p.hairline));
                    }
                }
                let twisty = Rect::from_center_size(
                    Pos2::new(draw_rect.left() + pad + 6.0, draw_rect.center().y),
                    Vec2::splat(12.0),
                );
                if row.kind == NodeKind::Folder {
                    paint_icon(
                        ui.painter(),
                        twisty,
                        if row.expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        if is_git_ignored {
                            p.git_ignored
                        } else {
                            p.text3
                        },
                    );
                    let hit = twisty.expand(1.0);
                    let chevron = ui.interact(
                        hit,
                        ui.scope_id().with(("tree-chevron", row.path.clone())),
                        Sense::click(),
                    );
                    if chevron.clicked() {
                        chevron_click = Some(row.path.clone());
                    }
                }
                let icon_rect = Rect::from_center_size(
                    Pos2::new(draw_rect.left() + pad + 24.0, draw_rect.center().y),
                    Vec2::splat(14.0),
                );
                match row.kind {
                    NodeKind::Folder => paint_icon(
                        ui.painter(),
                        icon_rect,
                        if row.expanded {
                            Icon::FolderOpen
                        } else {
                            Icon::Folder
                        },
                        if is_git_ignored {
                            p.git_ignored
                        } else if theme.style.duotone_icons {
                            p.accent.gamma_multiply(0.85)
                        } else {
                            p.text3
                        },
                    ),
                    NodeKind::File => {
                        crate::icons::paint_file(
                            ui.painter(),
                            icon_rect,
                            &row.name,
                            theme,
                            is_git_ignored,
                        );
                    }
                }
                let letter = changes.get(row.path.to_string_lossy().as_ref()).copied();
                let text_rect = Rect::from_min_max(
                    Pos2::new(draw_rect.left() + pad + 34.0, draw_rect.top()),
                    Pos2::new(
                        draw_rect.right() - if letter.is_some() { 30.0 } else { 8.0 },
                        draw_rect.bottom(),
                    ),
                );
                let text_color = if let Some(letter) = letter {
                    match letter {
                        'M' => p.blue,
                        'A' => p.green,
                        'D' => p.rose,
                        'U' => p.git_untracked,
                        'C' => p.rose,
                        _ => p.blue,
                    }
                } else if is_git_ignored {
                    p.git_ignored
                } else if row.kind == NodeKind::Folder {
                    p.text
                } else {
                    p.text2
                };
                if row.path.as_os_str().is_empty() {
                    // Project Root Row (对齐稳定版 ProjectDrawer tree-root-item)
                    let text_color = if selected { p.text_bright } else { p.text };
                    let name_galley = ui.painter().layout_no_wrap(
                        row.name.clone(),
                        FontId::proportional(13.0),
                        text_color,
                    );
                    let name_w = name_galley.rect.width();
                    ui.painter().galley(
                        Pos2::new(
                            draw_rect.left() + pad + 34.0,
                            draw_rect.center().y - name_galley.rect.height() / 2.0,
                        ),
                        name_galley,
                        text_color,
                    );
                    let display_path =
                        lazecode_fs::display_path(model.projects[active_index].active_root());
                    let path_rect = Rect::from_min_max(
                        Pos2::new(draw_rect.left() + pad + 38.0 + name_w, draw_rect.top()),
                        Pos2::new(draw_rect.right() - 8.0, draw_rect.bottom()),
                    );
                    if path_rect.width() > 10.0 {
                        text_clipped(
                            ui.painter(),
                            path_rect,
                            &display_path,
                            FontId::proportional(11.0),
                            p.text3,
                            Align2::LEFT_CENTER,
                        );
                    }
                } else {
                    text_clipped(
                        ui.painter(),
                        text_rect,
                        &row.name,
                        FontId::proportional(13.0),
                        if selected { p.text_bright } else { text_color },
                        Align2::LEFT_CENTER,
                    );
                }
                if let Some(letter) = letter {
                    ui.painter().text(
                        Pos2::new(draw_rect.right() - 14.0, draw_rect.center().y),
                        Align2::CENTER_CENTER,
                        letter.to_string(),
                        FontId::monospace(11.0),
                        match letter {
                            'U' => p.git_untracked,
                            'D' => p.rose,
                            'A' => p.green,
                            'M' => p.blue,
                            _ => p.amber,
                        },
                    );
                } else if row.kind == NodeKind::Folder {
                    let has_child_change = if row.path.as_os_str().is_empty() {
                        !changes.is_empty()
                    } else {
                        let folder_prefix = format!("{}/", row.path.display());
                        changes.keys().any(|k| k.starts_with(&folder_prefix))
                    };
                    if has_child_change {
                        ui.painter().circle_filled(
                            Pos2::new(draw_rect.right() - 14.0, draw_rect.center().y),
                            3.2,
                            p.blue,
                        );
                    }
                }
                if response.secondary_clicked() {
                    rt.focus_list_region(model, crate::runtime::ActiveListRegion::FilesTree);
                    if !model.ui.tree_selection.contains(&row.path) {
                        model.ui.tree_selection.clear();
                        model.ui.tree_selection.insert(row.path.clone());
                        model.ui.tree_selected = Some(row.path.clone());
                    }
                    let anchor = ui
                        .input(|i| i.pointer.hover_pos())
                        .map(|p| Rect::from_min_size(p, Vec2::splat(1.0)))
                        .unwrap_or(response.rect);
                    rt.open_menu(
                        crate::runtime::MenuKind::TreeContext {
                            project: active_index,
                            is_dir: matches!(row.kind, NodeKind::Folder),
                        },
                        anchor,
                        Some(row.path.to_string_lossy().to_string()),
                    );
                }
                if response.double_clicked() {
                    match row.kind {
                        NodeKind::Folder => {
                            rt.focus_list_region(
                                model,
                                crate::runtime::ActiveListRegion::FilesTree,
                            );
                            if row.path.as_os_str().is_empty() {
                                let project = &mut model.projects[active_index];
                                project.root_expanded = !project.root_expanded;
                            } else {
                                toggle_folder(model, active_index, &row.path);
                            }
                        }
                        NodeKind::File => {
                            let path = model.projects[active_index].active_root().join(&row.path);
                            match model.open_file_in(active_index, path) {
                                Ok(id) => {
                                    model.ui.reveal_editor_area();
                                    rt.set_editor_focus(id);
                                    rt.focus_list_region(
                                        model,
                                        crate::runtime::ActiveListRegion::Editor,
                                    );
                                }
                                Err(err) => model.toast(err, ToastKind::Error),
                            }
                        }
                    }
                } else if response.clicked() {
                    rt.focus_list_region(model, crate::runtime::ActiveListRegion::FilesTree);
                    let cmd_down = ui.input(|i| i.modifiers.command);
                    let shift_down = ui.input(|i| i.modifiers.shift);
                    if cmd_down {
                        cmd_toggle_tree_row(
                            &mut model.ui.tree_selection,
                            &mut model.ui.tree_selected,
                            &row.path,
                        );
                    } else if shift_down {
                        let anchor = model.ui.tree_selected.clone();
                        if let Some(anchor) = anchor {
                            let anchor_idx =
                                rows.iter().position(|r| r.path == anchor).unwrap_or(index);
                            let (start, end) = if anchor_idx < index {
                                (anchor_idx, index)
                            } else {
                                (index, anchor_idx)
                            };
                            model.ui.tree_selection.clear();
                            for r in &rows[start..=end] {
                                model.ui.tree_selection.insert(r.path.clone());
                            }
                        } else {
                            model.ui.tree_selection.insert(row.path.clone());
                            model.ui.tree_selected = Some(row.path.clone());
                        }
                    } else {
                        model.ui.tree_selection.clear();
                        model.ui.tree_selection.insert(row.path.clone());
                        model.ui.tree_selected = Some(row.path.clone());
                        // Plain click selects; expansion is driven by the
                        // chevron, double-click or the arrow keys.
                    }
                }
            }
        });
    });
    if let Some(drag_paths) = rt.tree_drag_paths.clone() {
        if ui.input(|i| i.pointer.primary_released()) {
            rt.tree_drag_paths = None;
            if let Some(dest_dir) = drop_target_dir {
                let mut moves = Vec::new();
                for src in drag_paths {
                    if let Some(name) = src.file_name() {
                        moves.push((src.clone(), dest_dir.join(name)));
                    }
                }
                match model.move_paths_recorded(moves) {
                    Ok(count) if count > 0 => {
                        let zh = model.settings.language.is_zh();
                        model.toast(
                            if zh {
                                format!("已移动 {count} 项（可按 ⌘Z 撤销）")
                            } else {
                                format!("Moved {count} item(s) (⌘Z to undo)")
                            },
                            ToastKind::Success,
                        );
                    }
                    Ok(_) => {}
                    Err(err) => model.toast(err, ToastKind::Error),
                }
            }
        } else if let Some(pointer) = ui.ctx().pointer_hover_pos() {
            let zh = model.settings.language.is_zh();
            let text = if zh {
                format!("移动 {} 项", drag_paths.len())
            } else {
                format!("Move {} item(s)", drag_paths.len())
            };
            let pill = Rect::from_min_size(pointer + Vec2::new(12.0, 12.0), Vec2::new(96.0, 22.0));
            ui.painter()
                .rect_filled(pill, egui::CornerRadius::same(5), p.panel);
            ui.painter().rect_stroke(
                pill,
                egui::CornerRadius::same(5),
                Stroke::new(1.0, p.accent_line),
                StrokeKind::Inside,
            );
            ui.painter().text(
                pill.center(),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(11.0),
                p.text,
            );
        }
    }
    if let Some(path) = chevron_click {
        rt.focus_list_region(model, crate::runtime::ActiveListRegion::FilesTree);
        if path.as_os_str().is_empty() {
            let project = &mut model.projects[active_index];
            project.root_expanded = !project.root_expanded;
        } else {
            toggle_folder(model, active_index, &path);
        }
    }
    if target_reveal.is_some() {
        model.ui.tree_reveal = None;
    }
}

fn toggle_folder(model: &mut AppModel, index: usize, rel: &Path) {
    let project = &mut model.projects[index];
    if project.expanded.contains(rel) {
        project.expanded.remove(rel);
    } else {
        project.expanded.insert(rel.to_path_buf());
        project.ensure_tree_children(rel, &model.settings.ignored_patterns);
    }
}

fn collect_matches(
    nodes: &[lazecode_fs::tree::TreeNode],
    filter: &str,
    depth: usize,
    out: &mut Vec<VisibleRow>,
) {
    for node in nodes {
        match node.kind {
            NodeKind::Folder => {
                collect_matches(&node.children, filter, depth + 1, out);
            }
            NodeKind::File => {
                if node.path.to_string_lossy().to_lowercase().contains(filter) {
                    out.push(VisibleRow {
                        path: node.path.clone(),
                        name: node.name.clone(),
                        kind: NodeKind::File,
                        depth,
                        expanded: false,
                    });
                }
            }
        }
    }
}

/// Cmd/Ctrl-click toggles one row. Removing the last row must clear the
/// single selection too: the draw fallback would otherwise re-highlight the
/// row the user just deselected.
fn cmd_toggle_tree_row(
    selection: &mut std::collections::HashSet<std::path::PathBuf>,
    selected: &mut Option<std::path::PathBuf>,
    path: &Path,
) {
    if selection.remove(path) {
        if selected.as_deref() == Some(path) {
            *selected = selection.iter().next().cloned();
        }
        if selection.is_empty() {
            *selected = None;
        }
    } else {
        selection.insert(path.to_path_buf());
        *selected = Some(path.to_path_buf());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lazecode_core::{ProjectState, Settings, UiState};

    fn row(path: &str, kind: NodeKind, depth: usize, expanded: bool) -> VisibleRow {
        VisibleRow {
            path: std::path::PathBuf::from(path),
            name: path.to_string(),
            kind,
            depth,
            expanded,
        }
    }

    #[test]
    fn arrow_keys_follow_pycharm_tree_rules() {
        let rows = vec![
            row("", NodeKind::Folder, 0, true),
            row("backup", NodeKind::Folder, 1, false),
            row("backup/file.txt", NodeKind::File, 2, false),
            row("theme", NodeKind::File, 1, false),
        ];
        assert_eq!(tree_key_outcome(&rows, 0, true), TreeKeyOutcome::Select(1));
        assert_eq!(
            tree_key_outcome(&rows, 1, true),
            TreeKeyOutcome::ToggleFolder
        );
        assert_eq!(tree_key_outcome(&rows, 2, false), TreeKeyOutcome::Select(1));
        assert_eq!(tree_key_outcome(&rows, 3, false), TreeKeyOutcome::Select(0));

        let open = [rows[0].clone(), row("backup", NodeKind::Folder, 1, true)];
        assert_eq!(
            tree_key_outcome(&open, 1, false),
            TreeKeyOutcome::ToggleFolder
        );
        assert_eq!(tree_key_outcome(&open, 1, true), TreeKeyOutcome::None);
    }

    #[test]
    fn expanding_a_folder_loads_its_skipped_children() {
        let root = std::env::temp_dir().join(format!("lazecode-ui-lazy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("late")).unwrap();
        std::fs::write(root.join("late/child.txt"), "").unwrap();

        let settings = Settings::default();
        let project = ProjectState::open(root.clone(), &settings, None).unwrap();
        let mut model = AppModel {
            settings: settings.clone(),
            projects: Vec::new(),
            active_project: None,
            ui: UiState::default(),
            toasts: Vec::new(),
            recent: Vec::new(),
            recent_files: Vec::new(),
            commands: Vec::new(),
            notifier: None,
            lsp: lazecode_core::LspManager::new(false, None),
            should_quit: false,
            version: "test",
            favorite_branches: HashSet::new(),
            git_cmd_log: Vec::new(),
        };
        model.projects.push(project);
        model.active_project = Some(0);
        {
            let node = lazecode_fs::tree::find_mut(
                &mut model.projects[0].active_worktree_mut().tree,
                Path::new("late"),
            )
            .unwrap();
            node.children.clear();
            node.children_loaded = false;
        }

        toggle_folder(&mut model, 0, Path::new("late"));

        let node = lazecode_fs::tree::find_mut(
            &mut model.projects[0].active_worktree_mut().tree,
            Path::new("late"),
        )
        .unwrap();
        assert!(node.children_loaded);
        assert_eq!(node.children.len(), 1);
        assert_eq!(node.children[0].path, Path::new("late/child.txt"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cmd_click_removing_a_row_keeps_selection_in_sync() {
        let mut selection = std::collections::HashSet::from([std::path::PathBuf::from("a.rs")]);
        let mut selected = Some(std::path::PathBuf::from("a.rs"));

        cmd_toggle_tree_row(&mut selection, &mut selected, Path::new("a.rs"));
        assert!(selection.is_empty());
        assert_eq!(selected, None);

        cmd_toggle_tree_row(&mut selection, &mut selected, Path::new("b.rs"));
        cmd_toggle_tree_row(&mut selection, &mut selected, Path::new("a.rs"));
        assert_eq!(selection.len(), 2);
        assert_eq!(selected.as_deref(), Some(Path::new("a.rs")));

        cmd_toggle_tree_row(&mut selection, &mut selected, Path::new("a.rs"));
        assert_eq!(selected.as_deref(), Some(Path::new("b.rs")));
    }
}
