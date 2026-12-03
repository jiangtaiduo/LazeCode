//! Compare filter menus: user/date/ref pickers and view options.

use super::prelude::*;

pub(super) fn draw_compare_view_options_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
) {
    let p = theme.palette;
    let zh = model.settings.language.is_zh();
    let menu_w = 180.0;
    let menu_h = 56.0;
    let rect = popover_rect(rt, screen, menu.anchor, menu_w, menu_h);
    menu_frame(ui, rect, theme);

    ui.painter().text(
        Pos2::new(rect.left() + 10.0, rect.top() + 11.0),
        Align2::LEFT_CENTER,
        if zh { "分组方式" } else { "Group by" },
        FontId::proportional(10.5),
        p.text3,
    );

    let item = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, rect.top() + 20.0),
        Vec2::new(menu_w - 8.0, 24.0),
    );
    let mut close = false;
    let is_grouped = model
        .projects
        .get(project_idx)
        .and_then(|p| p.compare_session.as_ref())
        .map(|s| s.group_by_dir)
        .unwrap_or(false);
    if menu_row(
        ui,
        theme,
        item,
        ui.scope_id().with("cmp-view-dir"),
        if zh { "目录" } else { "Directory" },
        false,
        true,
    ) {
        if let Some(session) = model
            .projects
            .get_mut(project_idx)
            .and_then(|p| p.compare_session.as_mut())
        {
            session.group_by_dir = !session.group_by_dir;
        }
        close = true;
    }
    if is_grouped {
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(item.right() - 34.0, item.center().y),
                Vec2::splat(11.0),
            ),
            Icon::Check,
            p.accent,
        );
    }
    ui.painter().text(
        Pos2::new(item.right() - 8.0, item.center().y),
        Align2::RIGHT_CENTER,
        "^P",
        FontId::proportional(10.5),
        p.text3,
    );

    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}

/// 架藏右键菜单（稳定版 Shelf 页签）：恢复 / 补丁 / 重命名 / 删除。
#[allow(clippy::too_many_arguments)]
/// User 过滤菜单：本侧出现过的作者（首见序）。
pub(super) fn draw_compare_user_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    side: u8,
) {
    let p = theme.palette;
    let (commits, active_author) = match model.ui.compare_branches.sides.as_ref() {
        Some(sides) => {
            let commits = if side == 0 {
                sides.left.commits.clone()
            } else {
                sides.right.commits.clone()
            };
            let active = if side == 0 {
                model.ui.compare_branches.left_view.author.clone()
            } else {
                model.ui.compare_branches.right_view.author.clone()
            };
            (commits, active)
        }
        None => (Vec::new(), None),
    };
    let mut authors: Vec<String> = crate::compare::unique_authors(&commits);
    authors.insert(0, crate::tr!(model, "All authors", "全部作者").to_string());
    let height = (authors.len() as f32 * 24.0 + 16.0).min(320.0);
    let rect = popover_rect(rt, screen, menu.anchor, 220.0, height);
    menu_frame(ui, rect, theme);
    let mut picked: Option<Option<String>> = None;
    let inner = rect.shrink2(Vec2::new(6.0, 6.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("cbuser-scroll", side))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, author) in authors.iter().enumerate() {
                    let (row, response) = ui.allocate_exact_size(
                        Vec2::new(inner.width(), 22.0),
                        Sense::click(),
                    );
                    if response.hovered() {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(3), p.hover);
                    }
                    let is_active = if i == 0 {
                        active_author.is_none()
                    } else {
                        active_author.as_deref() == Some(author.as_str())
                    };
                    if is_active {
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.left() + 10.0, row.center().y),
                                Vec2::splat(11.0),
                            ),
                            Icon::Check,
                            p.accent,
                        );
                    }
                    text_clipped(
                        ui.painter(),
                        Rect::from_min_max(
                            Pos2::new(row.left() + 22.0, row.top()),
                            Pos2::new(row.right() - 4.0, row.bottom()),
                        ),
                        author,
                        FontId::proportional(11.0),
                        p.text,
                        Align2::LEFT_CENTER,
                    );
                    if response.clicked() {
                        picked = Some(if i == 0 {
                            None
                        } else {
                            Some(author.to_string())
                        });
                    }
                }
            });
    });
    if let Some(pick) = picked {
        let view = if side == 0 {
            &mut model.ui.compare_branches.left_view
        } else {
            &mut model.ui.compare_branches.right_view
        };
        view.author = pick;
        return;
    }
    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        return;
    }
    rt.menu = Some(menu);
}

/// Date 过滤菜单：All / Today / Last 7 days / Last 30 days。
pub(super) fn draw_compare_date_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    side: u8,
) {
    let p = theme.palette;
    let items: Vec<(String, Option<lazecode_core::CompareDateFilter>)> = vec![
        (crate::tr!(model, "All", "全部").to_string(), None),
        (
            crate::tr!(model, "Today", "今天").to_string(),
            Some(lazecode_core::CompareDateFilter::Today),
        ),
        (
            crate::tr!(model, "Last 7 days", "最近 7 天").to_string(),
            Some(lazecode_core::CompareDateFilter::Last7Days),
        ),
        (
            crate::tr!(model, "Last 30 days", "最近 30 天").to_string(),
            Some(lazecode_core::CompareDateFilter::Last30Days),
        ),
    ];
    let height = items.len() as f32 * 24.0 + 20.0;
    let rect = popover_rect(rt, screen, menu.anchor, 160.0, height);
    menu_frame(ui, rect, theme);
    let mut picked: Option<Option<lazecode_core::CompareDateFilter>> = None;
    for (i, (label, value)) in items.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(rect.left() + 8.0, rect.top() + 10.0 + i as f32 * 24.0),
            Vec2::new(rect.width() - 16.0, 22.0),
        );
        let response = ui.interact(row, ui.scope_id().with(("cbdate", i)), Sense::click());
        if response.hovered() {
            ui.painter()
                .rect_filled(row, egui::CornerRadius::same(3), p.hover);
        }
        ui.painter().text(
            Pos2::new(row.left() + 10.0, row.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(11.0),
            p.text,
        );
        if response.clicked() {
            picked = Some(*value);
        }
    }
    if let Some(pick) = picked {
        let view = if side == 0 {
            &mut model.ui.compare_branches.left_view
        } else {
            &mut model.ui.compare_branches.right_view
        };
        view.date = pick;
        return;
    }
    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        return;
    }
    rt.menu = Some(menu);
}

/// Branch(ref) 过滤菜单：本侧提交所属的引用名（首见序）。
pub(super) fn draw_compare_ref_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    side: u8,
) {
    let p = theme.palette;
    let (commits, active_ref) = match model.ui.compare_branches.sides.as_ref() {
        Some(sides) => {
            let commits = if side == 0 {
                sides.left.commits.clone()
            } else {
                sides.right.commits.clone()
            };
            let active = if side == 0 {
                model.ui.compare_branches.left_view.selected_ref_filter.clone()
            } else {
                model.ui.compare_branches.right_view.selected_ref_filter.clone()
            };
            (commits, active)
        }
        None => (Vec::new(), None),
    };
    let mut refs = crate::compare::unique_refs(&commits);
    refs.insert(0, crate::tr!(model, "All Branches", "全部分支").to_string());
    let height = (refs.len() as f32 * 24.0 + 16.0).min(320.0);
    let rect = popover_rect(rt, screen, menu.anchor, 240.0, height);
    menu_frame(ui, rect, theme);
    let mut picked: Option<Option<String>> = None;
    let inner = rect.shrink2(Vec2::new(6.0, 6.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("cbref-scroll", side))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, name) in refs.iter().enumerate() {
                    let (row, response) = ui.allocate_exact_size(
                        Vec2::new(inner.width(), 22.0),
                        Sense::click(),
                    );
                    if response.hovered() {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(3), p.hover);
                    }
                    let is_active = if i == 0 {
                        active_ref.is_none()
                    } else {
                        active_ref.as_deref() == Some(name.as_str())
                    };
                    if is_active {
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.left() + 10.0, row.center().y),
                                Vec2::splat(11.0),
                            ),
                            Icon::Check,
                            p.accent,
                        );
                    }
                    text_clipped(
                        ui.painter(),
                        Rect::from_min_max(
                            Pos2::new(row.left() + 22.0, row.top()),
                            Pos2::new(row.right() - 4.0, row.bottom()),
                        ),
                        name,
                        FontId::monospace(10.0),
                        p.text,
                        Align2::LEFT_CENTER,
                    );
                    if response.clicked() {
                        picked = Some(if i == 0 {
                            None
                        } else {
                            Some(name.to_string())
                        });
                    }
                }
            });
    });
    if let Some(pick) = picked {
        let view = if side == 0 {
            &mut model.ui.compare_branches.left_view
        } else {
            &mut model.ui.compare_branches.right_view
        };
        view.selected_ref_filter = pick;
        return;
    }
    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        return;
    }
    rt.menu = Some(menu);
}

enum CmpMenuEntry {
    Row(&'static str, &'static str, u8, bool, bool),
    Sep,
}

const CMP_SEP_H: f32 = 8.0;

#[allow(clippy::too_many_arguments)]
fn draw_cmp_menu_entries(
    ui: &mut Ui,
    model: &AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: &MenuState,
    width: f32,
    id_prefix: &'static str,
    entries: &[CmpMenuEntry],
) -> (Option<u8>, bool) {
    let p = theme.palette;
    let zh = model.settings.language.is_zh();
    let row_count = entries
        .iter()
        .filter(|e| matches!(e, CmpMenuEntry::Row(..)))
        .count();
    let sep_count = entries
        .iter()
        .filter(|e| matches!(e, CmpMenuEntry::Sep))
        .count();
    let height = 8.0 + row_count as f32 * MENU_ROW_H + sep_count as f32 * CMP_SEP_H;
    let rect = popover_rect(rt, screen, menu.anchor, width, height);
    menu_frame(ui, rect, theme);

    let mut action = None;
    let mut y = rect.top() + 4.0;
    for (idx, entry) in entries.iter().enumerate() {
        match entry {
            CmpMenuEntry::Sep => {
                ui.painter().hline(
                    (rect.left() + 8.0)..=(rect.right() - 8.0),
                    y + CMP_SEP_H * 0.5,
                    Stroke::new(1.0, p.border_soft),
                );
                y += CMP_SEP_H;
            }
            CmpMenuEntry::Row(en, cn, code, danger, enabled) => {
                let row = Rect::from_min_size(
                    Pos2::new(rect.left() + 4.0, y),
                    Vec2::new(rect.width() - 8.0, MENU_ROW_H),
                );
                let label = if zh { *cn } else { *en };
                if menu_row(
                    ui,
                    theme,
                    row,
                    ui.scope_id().with((id_prefix, idx)),
                    label,
                    *danger,
                    *enabled,
                ) {
                    action = Some(*code);
                }
                y += MENU_ROW_H;
            }
        }
    }
    let dismiss = should_dismiss(ui, rect, menu.opened_frame, rt.frame_count);
    (action, dismiss)
}

fn reveal_in_files(model: &mut AppModel, rt: &mut UiRuntime, rel: &str) {
    let rel_buf = std::path::PathBuf::from(rel);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = lazecode_core::SidebarView::Files;
    model.ui.tree_selection.clear();
    model.ui.tree_selection.insert(rel_buf.clone());
    model.ui.tree_selected = Some(rel_buf.clone());
    model.ui.tree_reveal = Some((rel_buf, false));
    rt.focus_list_region(model, crate::runtime::ActiveListRegion::FilesTree);
}

fn reveal_in_finder(abs: &std::path::Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(abs)
            .spawn();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let target = if abs.is_dir() {
            abs
        } else {
            abs.parent().unwrap_or(abs)
        };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
}

fn compare_details_files_for_side(
    model: &AppModel,
    side: u8,
) -> Option<Vec<lazecode_git::CompareFile>> {
    let state = &model.ui.compare_branches;
    let sides = state.sides.as_ref()?;
    let (view, side_data) = if side == 0 {
        (&state.left_view, &sides.left)
    } else {
        (&state.right_view, &sides.right)
    };
    if view.select_all || view.selected.is_empty() {
        Some(side_data.files.clone())
    } else {
        view.detail.as_ref().map(|d| d.files.clone())
    }
}

fn all_dir_keys(files: &[lazecode_git::CompareFile]) -> Vec<String> {
    let empty = std::collections::HashSet::new();
    crate::compare::flatten_file_tree(files, &empty)
        .into_iter()
        .filter(|row| row.is_dir)
        .map(|row| row.key)
        .collect()
}

pub(super) fn save_patch_with_dialog(model: &mut AppModel, default_name: &str, patch: &str) {
    let zh = model.settings.language.is_zh();
    let Some(dest) = rfd::FileDialog::new()
        .set_file_name(default_name)
        .add_filter("Patch", &["patch", "diff"])
        .save_file()
    else {
        return;
    };
    match std::fs::write(&dest, patch) {
        Ok(()) => model.toast(
            if zh {
                format!("补丁已保存至 {}", dest.display())
            } else {
                format!("Patch saved to {}", dest.display())
            },
            ToastKind::Success,
        ),
        Err(err) => model.toast(err.to_string(), ToastKind::Error),
    }
}

/// Compare Branches commit-list context menu (single & multi-selection).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_compare_branch_commit_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
    side: u8,
    commit_id: Option<&str>,
) {
    let Some((side_commits, selected_ids)) = model.ui.compare_branches.sides.as_ref().map(|s| {
        let sc = if side == 0 { &s.left } else { &s.right };
        let view = if side == 0 {
            &model.ui.compare_branches.left_view
        } else {
            &model.ui.compare_branches.right_view
        };
        (sc.commits.clone(), view.selected.clone())
    }) else {
        return;
    };
    let target_id = commit_id
        .map(str::to_string)
        .or_else(|| selected_ids.first().cloned());
    let Some(target_id) = target_id else {
        return;
    };
    let Some(commit) = side_commits.iter().find(|c| c.id == target_id).cloned() else {
        return;
    };

    // Order selected commits by display index (side_commits is newest-first).
    let mut selected_with_pos: Vec<(usize, String)> = selected_ids
        .iter()
        .filter_map(|id| {
            side_commits
                .iter()
                .position(|c| &c.id == id)
                .map(|pos| (pos, id.clone()))
        })
        .collect();
    selected_with_pos.sort_by_key(|(pos, _)| *pos);
    let newest_first: Vec<String> = selected_with_pos.into_iter().map(|(_, id)| id).collect();
    let is_multi = newest_first.len() > 1;

    let entries: Vec<CmpMenuEntry> = if is_multi {
        let mut list = vec![CmpMenuEntry::Row(
            "Copy Revision Numbers",
            "复制选中的提交哈希",
            0,
            false,
            true,
        )];
        if newest_first.len() == 2 {
            list.push(CmpMenuEntry::Row(
                "Compare Versions",
                "比较所选两个版本",
                20,
                false,
                true,
            ));
        }
        list.push(CmpMenuEntry::Sep);
        list.push(CmpMenuEntry::Row(
            "Cherry-Pick Selected",
            "Cherry-Pick 选中项",
            21,
            false,
            true,
        ));
        list.push(CmpMenuEntry::Row(
            "Revert Selected",
            "Revert 选中项",
            22,
            false,
            true,
        ));
        list
    } else {
        vec![
            CmpMenuEntry::Row("Copy Revision Number", "复制提交哈希", 0, false, true),
            CmpMenuEntry::Row("Show in Git Log", "在 Git 日志中显示", 1, false, true),
            CmpMenuEntry::Sep,
            CmpMenuEntry::Row("Compare with Local", "与本地比较", 2, false, true),
            CmpMenuEntry::Row("Checkout Revision", "检出该版本", 3, false, true),
            CmpMenuEntry::Row("New Branch from Here…", "从这里新建分支…", 4, false, true),
            CmpMenuEntry::Row(
                "New Tag at This Commit…",
                "在此提交上打标签…",
                5,
                false,
                true,
            ),
            CmpMenuEntry::Sep,
            CmpMenuEntry::Row("Cherry-Pick Commit", "Cherry-Pick 该提交", 6, false, true),
            CmpMenuEntry::Row("Revert Commit", "Revert 该提交", 7, false, true),
            CmpMenuEntry::Row(
                "Reset Current Branch to Here…",
                "重置当前分支到此处…",
                8,
                true,
                true,
            ),
            CmpMenuEntry::Sep,
            CmpMenuEntry::Row("Copy Commit Patch", "复制提交补丁", 9, false, true),
            CmpMenuEntry::Row("Create Patch…", "创建补丁…", 10, false, true),
        ]
    };

    let (action, dismiss) = draw_cmp_menu_entries(
        ui,
        model,
        rt,
        theme,
        screen,
        &menu,
        244.0,
        "cb_commit_ctx",
        &entries,
    );
    let mut close = dismiss;
    if let Some(code) = action {
        let zh = model.settings.language.is_zh();
        match code {
            0 => {
                if is_multi {
                    ui.ctx().copy_text(newest_first.join("\n"));
                    model.toast(
                        if zh {
                            "已复制选中的提交哈希"
                        } else {
                            "Revision numbers copied"
                        }
                        .to_string(),
                        ToastKind::Info,
                    );
                } else {
                    ui.ctx().copy_text(commit.id.clone());
                    model.toast(
                        if zh {
                            "已复制提交哈希"
                        } else {
                            "Revision number copied"
                        }
                        .to_string(),
                        ToastKind::Info,
                    );
                }
            }
            1 => {
                model.ui.panel_visible = true;
                model.ui.panel_tab = lazecode_core::PanelTab::Git;
                model.ui.git_subtab = lazecode_core::GitSubtab::Log;
                if let Some(project) = model.projects.get_mut(project_idx) {
                    let already_loaded = project.log.iter().any(|row| row.id == commit.id);
                    let filtered_out = !project.log_query.text.is_empty()
                        || !project.log_query.author.is_empty()
                        || !project.log_query.path.is_empty()
                        || !matches!(project.log_query.date, lazecode_core::DatePreset::All)
                        || (!project.log_query.all_refs && !project.log_query.branch.is_empty());
                    project.selected_commits = vec![commit.id.clone()];
                    project.selected_commit = Some(commit.id.clone());
                    if !already_loaded || filtered_out {
                        project.log_query = lazecode_core::LogQuery {
                            all_refs: true,
                            ..Default::default()
                        };
                        project.log_loading = true;
                        model.ui.git_jump_to_commit = Some(commit.id.clone());
                        model.queue(Command::LogFilterChanged);
                    } else {
                        model.ui.git_jump_to_commit = Some(commit.id.clone());
                    }
                    model.queue(Command::SelectCommit(commit.id.clone()));
                }
                rt.focus_list_region(model, crate::runtime::ActiveListRegion::GitLogCommits);
            }
            2 => model.queue(Command::OpenCompareWithLocal {
                commit: commit.id.clone(),
            }),
            3 => model.queue(Command::CheckoutRevision(commit.id.clone())),
            4 => {
                rt.dialog = DialogState::NewBranch {
                    value: String::new(),
                    start_point: Some(commit.id.clone()),
                    checkout: true,
                    error: None,
                };
            }
            5 => {
                rt.dialog = DialogState::NewTag {
                    commit: commit.id.clone(),
                    value: String::new(),
                    message: String::new(),
                    error: None,
                };
            }
            6 => model.queue(Command::CherryPick {
                hash: commit.id.clone(),
            }),
            7 => model.queue(Command::RevertCommit {
                hash: commit.id.clone(),
            }),
            8 => {
                rt.dialog = DialogState::Reset {
                    hash: commit.id.clone(),
                    mode: lazecode_git::ResetMode::Mixed,
                };
            }
            9 | 10 => {
                if let Some(root) = model
                    .projects
                    .get(project_idx)
                    .map(|p| p.active_root().to_path_buf())
                {
                    match lazecode_git::commit_patch(&root, &commit.id) {
                        Ok(patch) => {
                            if code == 9 {
                                ui.ctx().copy_text(patch);
                                model.toast(
                                    if zh {
                                        "已复制补丁到剪贴板"
                                    } else {
                                        "Patch copied to clipboard"
                                    }
                                    .to_string(),
                                    ToastKind::Info,
                                );
                            } else {
                                let short = &commit.id[..commit.id.len().min(8)];
                                save_patch_with_dialog(model, &format!("{short}.patch"), &patch);
                            }
                        }
                        Err(err) => model.toast(err.to_string(), ToastKind::Error),
                    }
                }
            }
            20 if newest_first.len() == 2 => {
                model.queue(Command::CompareOpen {
                    from: newest_first[1].clone(),
                    to: newest_first[0].clone(),
                });
            }
            21 => {
                // Cherry-pick chronologically (oldest selected commit first).
                for hash in newest_first.iter().rev() {
                    model.queue(Command::CherryPick { hash: hash.clone() });
                }
            }
            22 => {
                for hash in &newest_first {
                    model.queue(Command::RevertCommit { hash: hash.clone() });
                }
            }
            _ => {}
        }
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}

/// Compare Branches details-tree context menu (root, folder, and file rows).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_compare_branch_file_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
    side: u8,
    payload: &str,
) {
    let mut parts = payload.splitn(3, '\u{1}');
    let Some(kind) = parts.next() else { return };
    let node_path = parts.next().unwrap_or("").to_string();
    let status = parts.next().unwrap_or("").to_string();
    let side_us = usize::from(side);

    let root = model
        .projects
        .get(project_idx)
        .map(|p| p.active_root().to_path_buf());
    let details_files = compare_details_files_for_side(model, side).unwrap_or_default();

    if kind == "r" {
        let entries = [
            CmpMenuEntry::Row("Expand All", "全部展开", 0, false, true),
            CmpMenuEntry::Row("Collapse All", "全部折叠", 1, false, true),
        ];
        let (action, dismiss) = draw_cmp_menu_entries(
            ui,
            model,
            rt,
            theme,
            screen,
            &menu,
            188.0,
            "cb_root_ctx",
            &entries,
        );
        let mut close = dismiss;
        if let Some(code) = action {
            let keys = all_dir_keys(&details_files);
            let view = if side == 0 {
                &mut model.ui.compare_branches.left_view
            } else {
                &mut model.ui.compare_branches.right_view
            };
            match code {
                0 => {
                    view.collapsed_dirs.clear();
                    rt.cb_root_collapsed[side_us] = false;
                }
                1 => {
                    view.collapsed_dirs = keys.into_iter().collect();
                }
                _ => {}
            }
            close = true;
        }
        if !close {
            rt.menu = Some(menu);
        }
        return;
    }

    if kind == "d" {
        let abs = root.as_ref().map(|r| r.join(&node_path));
        let exists = abs.as_ref().is_some_and(|p| p.exists());
        let entries = [
            CmpMenuEntry::Row("Expand All", "全部展开", 0, false, true),
            CmpMenuEntry::Row("Collapse All", "全部折叠", 1, false, true),
            CmpMenuEntry::Sep,
            CmpMenuEntry::Row("Copy Relative Path", "复制相对路径", 2, false, true),
            CmpMenuEntry::Row(
                "Copy Absolute Path",
                "复制完整路径",
                3,
                false,
                abs.is_some(),
            ),
            CmpMenuEntry::Sep,
            CmpMenuEntry::Row("Reveal in Files", "在文件树中定位", 4, false, exists),
            CmpMenuEntry::Row("Reveal in Finder", "在访达中显示", 5, false, exists),
        ];
        let (action, dismiss) = draw_cmp_menu_entries(
            ui,
            model,
            rt,
            theme,
            screen,
            &menu,
            212.0,
            "cb_dir_ctx",
            &entries,
        );
        let mut close = dismiss;
        if let Some(code) = action {
            let zh = model.settings.language.is_zh();
            let prefix = format!("{node_path}/");
            let keys = all_dir_keys(&details_files);
            match code {
                0 => {
                    let view = if side == 0 {
                        &mut model.ui.compare_branches.left_view
                    } else {
                        &mut model.ui.compare_branches.right_view
                    };
                    view.collapsed_dirs
                        .retain(|k| k != &node_path && !k.starts_with(&prefix));
                    rt.cb_root_collapsed[side_us] = false;
                }
                1 => {
                    let view = if side == 0 {
                        &mut model.ui.compare_branches.left_view
                    } else {
                        &mut model.ui.compare_branches.right_view
                    };
                    view.collapsed_dirs.insert(node_path.clone());
                    for k in keys {
                        if k.starts_with(&prefix) {
                            view.collapsed_dirs.insert(k);
                        }
                    }
                }
                2 => {
                    ui.ctx().copy_text(node_path.clone());
                    model.toast(
                        if zh {
                            "已复制相对路径"
                        } else {
                            "Relative path copied"
                        }
                        .to_string(),
                        ToastKind::Info,
                    );
                }
                3 => {
                    if let Some(abs) = abs {
                        ui.ctx().copy_text(abs.to_string_lossy().to_string());
                        model.toast(
                            if zh {
                                "已复制完整路径"
                            } else {
                                "Absolute path copied"
                            }
                            .to_string(),
                            ToastKind::Info,
                        );
                    }
                }
                4 => reveal_in_files(model, rt, &node_path),
                5 => {
                    if let Some(abs) = abs {
                        reveal_in_finder(&abs);
                    }
                }
                _ => {}
            }
            close = true;
        }
        if !close {
            rt.menu = Some(menu);
        }
        return;
    }

    if kind != "f" || node_path.is_empty() {
        return;
    }

    let source = crate::compare::resolve_detail_source(model, side);
    let single_commit = {
        let view = if side == 0 {
            &model.ui.compare_branches.left_view
        } else {
            &model.ui.compare_branches.right_view
        };
        if !view.select_all && view.selected.len() == 1 {
            view.selected.first().cloned()
        } else {
            None
        }
    };
    let target_rev = match &source {
        Some(crate::compare::CompareDetailSource::Single(c)) => Some(c.clone()),
        Some(crate::compare::CompareDetailSource::Range { to, .. }) => Some(to.clone()),
        None => None,
    };
    let is_deleted = status == "D";
    let abs = root.as_ref().map(|r| r.join(&node_path));
    let local_exists = abs.as_ref().is_some_and(|p| p.exists());

    let entries = [
        CmpMenuEntry::Row("Show Diff", "查看差异", 0, false, source.is_some()),
        CmpMenuEntry::Row(
            "Compare with Local",
            "与本地比较",
            1,
            false,
            target_rev.is_some(),
        ),
        CmpMenuEntry::Row(
            "Open Repository Version",
            "打开该版本文件",
            2,
            false,
            target_rev.is_some() && !is_deleted,
        ),
        CmpMenuEntry::Row(
            "Get from Revision",
            "获取此版本",
            3,
            false,
            single_commit.is_some(),
        ),
        CmpMenuEntry::Row("Jump to Source", "跳转到源码", 4, false, local_exists),
        CmpMenuEntry::Sep,
        CmpMenuEntry::Row("Copy Relative Path", "复制相对路径", 5, false, true),
        CmpMenuEntry::Row(
            "Copy Absolute Path",
            "复制完整路径",
            6,
            false,
            abs.is_some(),
        ),
        CmpMenuEntry::Row("Reveal in Files", "在文件树中定位", 7, false, local_exists),
        CmpMenuEntry::Row("Reveal in Finder", "在访达中显示", 8, false, local_exists),
        CmpMenuEntry::Sep,
        CmpMenuEntry::Row(
            "Copy File Patch",
            "复制文件补丁",
            9,
            false,
            source.is_some(),
        ),
        CmpMenuEntry::Row(
            "Create File Patch…",
            "创建文件补丁…",
            10,
            false,
            source.is_some(),
        ),
        CmpMenuEntry::Sep,
        CmpMenuEntry::Row("Expand All", "全部展开", 11, false, true),
        CmpMenuEntry::Row("Collapse All", "全部折叠", 12, false, true),
    ];
    let (action, dismiss) = draw_cmp_menu_entries(
        ui,
        model,
        rt,
        theme,
        screen,
        &menu,
        228.0,
        "cb_file_ctx",
        &entries,
    );
    let mut close = dismiss;
    if let Some(code) = action {
        let zh = model.settings.language.is_zh();
        match code {
            0 => match source {
                Some(crate::compare::CompareDetailSource::Single(commit)) => {
                    model.queue(Command::OpenCommitDiff {
                        commit,
                        path: node_path.clone(),
                    });
                }
                Some(crate::compare::CompareDetailSource::Range { from, to }) => {
                    model.queue(Command::OpenCompareCommitsDiff {
                        from,
                        to,
                        path: node_path.clone(),
                    });
                }
                None => {}
            },
            1 => {
                if let Some(revision) = target_rev {
                    model.queue(Command::OpenCompareWithLocalDiff {
                        commit: revision,
                        path: node_path.clone(),
                    });
                }
            }
            2 => {
                if let Some(revision) = target_rev {
                    model.queue(Command::OpenRevisionVersion {
                        path: node_path.clone(),
                        revision,
                    });
                }
            }
            3 => {
                if let Some(revision) = single_commit {
                    model.queue(Command::GetFileFromRevision {
                        path: node_path.clone(),
                        revision,
                    });
                }
            }
            4 => {
                if let Some(abs_path) = abs {
                    if let Err(err) = model.open_file_in(project_idx, abs_path) {
                        model.toast(err, ToastKind::Error);
                    } else {
                        rt.focus_list_region(model, crate::runtime::ActiveListRegion::Editor);
                    }
                }
            }
            5 => {
                ui.ctx().copy_text(node_path.clone());
                model.toast(
                    if zh {
                        "已复制相对路径"
                    } else {
                        "Relative path copied"
                    }
                    .to_string(),
                    ToastKind::Info,
                );
            }
            6 => {
                if let Some(abs_path) = abs {
                    ui.ctx().copy_text(abs_path.to_string_lossy().to_string());
                    model.toast(
                        if zh {
                            "已复制完整路径"
                        } else {
                            "Absolute path copied"
                        }
                        .to_string(),
                        ToastKind::Info,
                    );
                }
            }
            7 => reveal_in_files(model, rt, &node_path),
            8 => {
                if let Some(abs_path) = abs {
                    reveal_in_finder(&abs_path);
                }
            }
            9 | 10 => {
                if let (Some(root_dir), Some(src)) = (root, source) {
                    let diff_res = match &src {
                        crate::compare::CompareDetailSource::Single(commit) => {
                            lazecode_git::commit_file_diff(&root_dir, commit, &node_path)
                        }
                        crate::compare::CompareDetailSource::Range { from, to } => {
                            lazecode_git::diff_commits(&root_dir, from, to, &node_path)
                        }
                    };
                    match diff_res {
                        Ok(diff) => {
                            let patch = lazecode_text::unified_patch(&diff.path, &diff.diff);
                            if code == 9 {
                                ui.ctx().copy_text(patch);
                                model.toast(
                                    if zh {
                                        "已将文件补丁复制到剪贴板"
                                    } else {
                                        "File patch copied to clipboard"
                                    }
                                    .to_string(),
                                    ToastKind::Info,
                                );
                            } else {
                                let rev_tag = match &src {
                                    crate::compare::CompareDetailSource::Single(c) => {
                                        c[..c.len().min(8)].to_string()
                                    }
                                    crate::compare::CompareDetailSource::Range { from, to } => {
                                        format!(
                                            "{}..{}",
                                            &from[..from.len().min(7)],
                                            &to[..to.len().min(7)]
                                        )
                                    }
                                };
                                let file_name = std::path::Path::new(&node_path)
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("file");
                                save_patch_with_dialog(
                                    model,
                                    &format!("{rev_tag}-{file_name}.patch"),
                                    &patch,
                                );
                            }
                        }
                        Err(err) => model.toast(err.to_string(), ToastKind::Error),
                    }
                }
            }
            11 => {
                let view = if side == 0 {
                    &mut model.ui.compare_branches.left_view
                } else {
                    &mut model.ui.compare_branches.right_view
                };
                view.collapsed_dirs.clear();
                rt.cb_root_collapsed[side_us] = false;
            }
            12 => {
                let keys = all_dir_keys(&details_files);
                let view = if side == 0 {
                    &mut model.ui.compare_branches.left_view
                } else {
                    &mut model.ui.compare_branches.right_view
                };
                view.collapsed_dirs = keys.into_iter().collect();
            }
            _ => {}
        }
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}
