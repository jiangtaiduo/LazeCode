//! Git log, commit, tag and branch-tree context menus.

use super::prelude::*;

pub(super) fn draw_log_branch_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    index: usize,
) {
    let p = theme.palette;
    let Some(model_project) = model.projects.get(index) else {
        return;
    };
    // Payload present: the caller supplied author names; otherwise the branch
    // list.
    let (is_author_menu, rows_vec, active) = if let Some(payload) = menu.payload.clone() {
        (
            true,
            payload.lines().map(str::to_string).collect::<Vec<_>>(),
            model_project.log_query.author.clone(),
        )
    } else {
        let branches = model_project
            .branches
            .iter()
            .map(|branch| branch.name.clone())
            .collect();
        let active = if model_project.log_query.all_refs {
            "__all__".to_string()
        } else {
            model_project.log_query.branch.clone()
        };
        (false, branches, active)
    };
    // The immutable borrow of `model.projects` ended above; the overlay only
    // reads cloned data afterwards.
    let height = 12.0 + (rows_vec.len() as f32 * 24.0 + 26.0).min(320.0);
    let rect = popover_rect(rt, screen, menu.anchor, 260.0, height);
    menu_frame(ui, rect, theme);
    let mut pick: Option<Option<String>> = None;
    let rows = Rect::from_min_max(
        Pos2::new(rect.left() + 6.0, rect.top() + 6.0),
        Pos2::new(rect.right() - 6.0, rect.bottom() - 6.0),
    );
    crate::app_ui::region(ui, rows, "log-branch-menu", |ui| {
        egui::ScrollArea::vertical()
            .id_salt("log-branch-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if is_author_menu {
                    // Author rows. "All" row first.
                    let (row, response) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
                    if response.hovered() {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                    }
                    ui.painter().text(
                        Pos2::new(row.left() + 14.0, row.center().y),
                        Align2::LEFT_CENTER,
                        crate::tr!(model, "All authors", "全部作者"),
                        FontId::proportional(12.5),
                        p.text,
                    );
                    if active.is_empty() {
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.right() - 16.0, row.center().y),
                                Vec2::splat(10.0),
                            ),
                            Icon::Check,
                            p.accent,
                        );
                    }
                    if response.clicked() {
                        pick = Some(None);
                    }
                    for name in &rows_vec {
                        let (row, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 22.0),
                            Sense::click(),
                        );
                        if response.hovered() {
                            ui.painter()
                                .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                        }
                        ui.painter().circle_filled(
                            Pos2::new(row.left() + 14.0, row.center().y),
                            3.2,
                            p.accent,
                        );
                        ui.painter().text(
                            Pos2::new(row.left() + 32.0, row.center().y),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(12.5),
                            p.text,
                        );
                        if active == *name {
                            paint_icon(
                                ui.painter(),
                                Rect::from_center_size(
                                    Pos2::new(row.right() - 16.0, row.center().y),
                                    Vec2::splat(10.0),
                                ),
                                Icon::Check,
                                p.accent,
                            );
                        }
                        if response.clicked() {
                            pick = Some(Some(name.clone()));
                        }
                    }
                    return;
                }
                // Branch menu: All branches row.
                let (row, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
                if response.hovered() {
                    ui.painter()
                        .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                }
                paint_icon(
                    ui.painter(),
                    Rect::from_center_size(
                        Pos2::new(row.left() + 14.0, row.center().y),
                        Vec2::splat(12.0),
                    ),
                    Icon::GitLog,
                    p.text2,
                );
                ui.painter().text(
                    Pos2::new(row.left() + 32.0, row.center().y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "All branches", "全部分支"),
                    FontId::proportional(12.5),
                    p.text,
                );
                if active == "__all__" {
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(row.right() - 16.0, row.center().y),
                            Vec2::splat(10.0),
                        ),
                        Icon::Check,
                        p.accent,
                    );
                }
                if response.clicked() {
                    pick = Some(Some("__all__".to_string()));
                }
                for name in &rows_vec {
                    let (row, response) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
                    if response.hovered() {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                    }
                    ui.painter().circle_filled(
                        Pos2::new(row.left() + 14.0, row.center().y),
                        3.2,
                        p.green,
                    );
                    ui.painter().text(
                        Pos2::new(row.left() + 32.0, row.center().y),
                        Align2::LEFT_CENTER,
                        name,
                        FontId::proportional(12.5),
                        p.text,
                    );
                    if active == *name {
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.right() - 16.0, row.center().y),
                                Vec2::splat(10.0),
                            ),
                            Icon::Check,
                            p.accent,
                        );
                    }
                    if response.clicked() {
                        pick = Some(Some(name.clone()));
                    }
                }
                // Head row (default).
                let (row, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
                if response.hovered() {
                    ui.painter()
                        .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                }
                ui.painter().circle_filled(
                    Pos2::new(row.left() + 14.0, row.center().y),
                    3.2,
                    p.accent,
                );
                ui.painter().text(
                    Pos2::new(row.left() + 32.0, row.center().y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Current branch only", "仅当前分支"),
                    FontId::proportional(12.5),
                    p.text,
                );
                if active.is_empty() {
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(row.right() - 16.0, row.center().y),
                            Vec2::splat(10.0),
                        ),
                        Icon::Check,
                        p.accent,
                    );
                }
                if response.clicked() {
                    pick = Some(None);
                }
            });
    });
    let mut close = false;
    if let Some(picked) = pick {
        if is_author_menu {
            model.ui.log_author_pick = Some((index, picked));
        } else {
            model.ui.log_branch_pick = Some((index, picked));
        }
        close = true;
    }
    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}
pub(super) fn draw_log_date_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
) {
    let p = theme.palette;
    let current_date = model
        .projects
        .get(project_idx)
        .map(|p| p.log_query.date)
        .unwrap_or_default();
    let items = [
        (
            lazecode_core::DatePreset::All,
            crate::tr!(model, "All", "全部"),
        ),
        (
            lazecode_core::DatePreset::Today,
            crate::tr!(model, "Today", "今天"),
        ),
        (
            lazecode_core::DatePreset::Week,
            crate::tr!(model, "Last 7 days", "最近 7 天"),
        ),
        (
            lazecode_core::DatePreset::Month,
            crate::tr!(model, "Last 30 days", "最近 30 天"),
        ),
    ];
    let height = items.len() as f32 * 26.0 + 12.0;
    let rect = popover_rect(rt, screen, menu.anchor, 160.0, height);
    menu_frame(ui, rect, theme);

    let mut pick: Option<lazecode_core::DatePreset> = None;
    let mut y = rect.top() + 6.0;
    for (preset, label) in items {
        let row = Rect::from_min_size(
            Pos2::new(rect.left() + 6.0, y),
            Vec2::new(rect.width() - 12.0, 24.0),
        );
        let response = ui.interact(
            row,
            ui.scope_id().with(("log-date-opt", preset as u8)),
            Sense::click(),
        );
        if response.hovered() {
            ui.painter()
                .rect_filled(row, egui::CornerRadius::same(4), p.hover);
        }
        ui.painter().text(
            Pos2::new(row.left() + 12.0, row.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.5),
            if current_date == preset {
                p.accent
            } else {
                p.text
            },
        );
        if current_date == preset {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(
                    Pos2::new(row.right() - 14.0, row.center().y),
                    Vec2::splat(12.0),
                ),
                Icon::Check,
                p.accent,
            );
        }
        if response.clicked() {
            pick = Some(preset);
        }
        y += 26.0;
    }

    let mut close = false;
    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        close = true;
    }
    if let Some(preset) = pick {
        if let Some(project) = model.projects.get_mut(project_idx) {
            project.log_query.date = preset;
        }
        model.queue(Command::LogFilterChanged);
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}

/// Commit context menu: read-only actions in this milestone
/// (copy hash / go to parent / child; history rewrite arrives with M5).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_commit_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    index: usize,
    commit_id: Option<&str>,
) {
    let Some(commit_id) = commit_id else { return };
    let _p = theme.palette;
    let Some(commit) = model.projects[index]
        .log
        .iter()
        .find(|commit| commit.id == commit_id)
        .cloned()
    else {
        return;
    };
    let selected_commits = model.projects[index].selected_commits.clone();
    let is_multi = selected_commits.len() > 1;
    let is_head = model.projects[index]
        .active_git()
        .and_then(|git| git.head.as_ref())
        .map(|head| head.id == commit.id)
        .unwrap_or(false);
    #[derive(Clone, Copy)]
    enum CommitMenuEntry {
        Row(&'static str, u8),
        Sep,
    }
    let items: Vec<CommitMenuEntry> = if is_multi {
        let mut list = vec![CommitMenuEntry::Row(
            crate::tr!(model, "Copy revision numbers", "复制选中的提交哈希"),
            0,
        )];
        if selected_commits.len() == 2 {
            list.push(CommitMenuEntry::Row(
                crate::tr!(model, "Compare versions", "比较所选两个版本"),
                24,
            ));
        }
        list.push(CommitMenuEntry::Sep);
        list.push(CommitMenuEntry::Row(
            crate::tr!(model, "Squash commits…", "压缩选中的提交…"),
            20,
        ));
        list.push(CommitMenuEntry::Row(
            crate::tr!(model, "Cherry-pick selected", "Cherry-pick 选中项"),
            21,
        ));
        list.push(CommitMenuEntry::Row(
            crate::tr!(model, "Revert selected", "Revert 选中项"),
            22,
        ));
        list.push(CommitMenuEntry::Sep);
        list.push(CommitMenuEntry::Row(
            crate::tr!(model, "Drop selected", "Drop 选中项"),
            23,
        ));
        list
    } else {
        let mut list = vec![
            CommitMenuEntry::Row(crate::tr!(model, "Copy revision number", "复制提交哈希"), 0),
            CommitMenuEntry::Row(crate::tr!(model, "Compare with local", "与本地比较"), 1),
            CommitMenuEntry::Sep,
            CommitMenuEntry::Row(
                crate::tr!(model, "Interactive rebase from here…", "从此提交开始变基…"),
                10,
            ),
            CommitMenuEntry::Row(crate::tr!(model, "Checkout revision", "检出该版本"), 11),
            CommitMenuEntry::Row(
                crate::tr!(model, "New branch from here…", "从这里新建分支…"),
                12,
            ),
            CommitMenuEntry::Row(
                crate::tr!(model, "New tag at this commit…", "在此提交上打标签…"),
                8,
            ),
            CommitMenuEntry::Sep,
            CommitMenuEntry::Row(crate::tr!(model, "Go to parent commit", "跳转到父提交"), 2),
            CommitMenuEntry::Row(crate::tr!(model, "Go to child commit", "跳转到子提交"), 3),
            CommitMenuEntry::Sep,
            CommitMenuEntry::Row(
                crate::tr!(model, "Cherry-pick commit", "Cherry-pick 该提交"),
                4,
            ),
            CommitMenuEntry::Row(crate::tr!(model, "Revert commit", "Revert 该提交"), 5),
            CommitMenuEntry::Row(
                crate::tr!(model, "Reset current branch to here…", "重置分支到此处…"),
                7,
            ),
            CommitMenuEntry::Row(crate::tr!(model, "Drop commit", "Drop 该提交"), 6),
            CommitMenuEntry::Sep,
            CommitMenuEntry::Row(crate::tr!(model, "Copy commit patch", "复制提交补丁"), 15),
        ];
        if is_head {
            list.push(CommitMenuEntry::Row(
                crate::tr!(model, "Undo HEAD commit", "撤销 HEAD 提交"),
                14,
            ));
        }
        list
    };
    let p = theme.palette;
    let height: f32 = items
        .iter()
        .map(|item| match item {
            CommitMenuEntry::Row(..) => MENU_ROW_H,
            CommitMenuEntry::Sep => 7.0,
        })
        .sum::<f32>()
        + 8.0;
    let rect = popover_rect(rt, screen, menu.anchor, 260.0, height);
    menu_frame(ui, rect, theme);
    // 稳定版提交右键菜单（CommitContextMenu）没有标题行。
    let mut action: Option<u8> = None;
    let mut y = rect.top() + 4.0;
    for (i, entry) in items.iter().enumerate() {
        match entry {
            CommitMenuEntry::Sep => {
                ui.painter().hline(
                    (rect.left() + 8.0)..=(rect.right() - 8.0),
                    y + 3.0,
                    Stroke::new(1.0, p.border_soft),
                );
                y += 7.0;
            }
            CommitMenuEntry::Row(label, code) => {
                let row = Rect::from_min_size(
                    Pos2::new(rect.left() + 4.0, y),
                    Vec2::new(rect.width() - 8.0, MENU_ROW_H),
                );
                let danger = matches!(*code, 6 | 23 | 14);
                if menu_row(
                    ui,
                    theme,
                    row,
                    ui.scope_id().with(("commitmenu", i)),
                    label,
                    danger,
                    true,
                ) {
                    action = Some(*code);
                }
                y += MENU_ROW_H;
            }
        }
    }
    let mut close = false;
    if let Some(code) = action {
        match code {
            0 => {
                if is_multi {
                    ui.ctx().copy_text(selected_commits.join("\n"));
                } else {
                    copy_to_clipboard(ui, &commit.id);
                }
            }
            1 => {
                // 「与本地比较」：打开 Compare 抽屉，列出该提交与本地
                // 工作区之间的全部差异文件（含未提交改动），而不是只开
                // 单个文件 diff。
                model.queue(Command::OpenCompareWithLocal {
                    commit: commit.id.clone(),
                });
            }
            2 => {
                if let Some(parent) = commit.parents.first() {
                    let parent = parent.clone();
                    model.projects[index].selected_commits = vec![parent.clone()];
                    model.projects[index].selected_commit = Some(parent.clone());
                    model.projects[index].log_anchor = Some(parent.clone());
                    model.queue(Command::SelectCommit(parent));
                }
            }
            3 => {
                if let Some(child) = model.projects[index]
                    .log
                    .iter()
                    .find(|probe| probe.parents.iter().any(|parent| parent == &commit.id))
                    .map(|child| child.id.clone())
                {
                    model.projects[index].selected_commits = vec![child.clone()];
                    model.projects[index].selected_commit = Some(child.clone());
                    model.projects[index].log_anchor = Some(child.clone());
                    model.queue(Command::SelectCommit(child));
                }
            }
            4 => model.queue(Command::CherryPick {
                hash: commit.id.clone(),
            }),
            5 => model.queue(Command::RevertCommit {
                hash: commit.id.clone(),
            }),
            6 => model.queue(Command::DropCommit {
                hash: commit.id.clone(),
                force: false,
            }),
            7 => {
                rt.dialog = DialogState::Reset {
                    hash: commit.id.clone(),
                    mode: lazecode_git::ResetMode::Mixed,
                };
            }
            8 => {
                rt.dialog = DialogState::NewTag {
                    commit: commit.id.clone(),
                    value: String::new(),
                    message: String::new(),
                    error: None,
                };
            }
            10 => {
                if commit.in_head == Some(false) {
                    model.toast(
                        crate::tr!(
                            model,
                            "Only commits in the current branch history can be rebased from here",
                            "只能从当前分支历史中的提交开始交互式变基"
                        )
                        .to_string(),
                        ToastKind::Warning,
                    );
                } else {
                    // `git rebase -i <onto>` lists the commits *after* onto,
                    // oldest first. The log is newest-first, so walk backwards
                    // from the clicked row to HEAD and reverse.
                    let mut todos = Vec::new();
                    if let Some(project) = model.projects.get(index) {
                        if let Some(position) =
                            project.log.iter().position(|row| row.id == commit.id)
                        {
                            for row in project.log[..position].iter().rev() {
                                if row.parents.len() > 1 || row.in_head != Some(true) {
                                    continue;
                                }
                                todos.push(crate::runtime::RebaseTodoRow {
                                    action: "pick".to_string(),
                                    commit: row.id.clone(),
                                    message: row.message.lines().next().unwrap_or("").to_string(),
                                });
                            }
                        }
                    }
                    rt.dialog = DialogState::InteractiveRebase {
                        onto: commit.id.clone(),
                        todos,
                    };
                }
            }
            11 => {
                model.queue(Command::CheckoutRevision(commit.id.clone()));
            }
            12 => {
                rt.dialog = DialogState::NewBranch {
                    value: String::new(),
                    start_point: Some(commit.id.clone()),
                    checkout: true,
                    error: None,
                };
            }
            14 => {
                model.queue(Command::UndoCommitHead);
            }
            20 => {
                let commits = selected_commits.clone();
                let default_msg = model.projects[index]
                    .log
                    .iter()
                    .filter(|c| commits.contains(&c.id))
                    .map(|c| c.message.trim())
                    .filter(|m| !m.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                rt.dialog = DialogState::Squash {
                    commits,
                    value: default_msg,
                    error: None,
                };
            }
            21..=24 => {
                // Normalize selection to log display order (newest-first) so
                // multi-commit Cherry-Pick/Revert/Drop/Compare behave identically
                // regardless of click order.
                let newest_first: Vec<String> = if let Some(proj) = model.projects.get(index) {
                    let mut indexed: Vec<(usize, String)> = selected_commits
                        .iter()
                        .map(|hash| {
                            let pos = proj
                                .log
                                .iter()
                                .position(|c| c.id == *hash)
                                .unwrap_or(usize::MAX);
                            (pos, hash.clone())
                        })
                        .collect();
                    indexed.sort_by_key(|(pos, _)| *pos);
                    indexed.into_iter().map(|(_, h)| h).collect()
                } else {
                    selected_commits.clone()
                };
                match code {
                    21 => {
                        model.queue(Command::CherryPickMany(
                            newest_first.into_iter().rev().collect(),
                        ));
                    }
                    22 => {
                        model.queue(Command::RevertMany(newest_first));
                    }
                    23 => {
                        model.queue(Command::DropCommits {
                            hashes: newest_first,
                            force: false,
                        });
                    }
                    24 if newest_first.len() == 2 => {
                        model.queue(Command::CompareOpen {
                            from: newest_first[1].clone(),
                            to: newest_first[0].clone(),
                        });
                    }
                    _ => {}
                }
            }
            15 => {
                if let Some(project) = model.projects.get(index) {
                    match lazecode_git::commit_patch(project.active_root(), &commit.id) {
                        Ok(patch) => {
                            ui.ctx().copy_text(patch);
                            model.toast(
                                crate::tr!(
                                    model,
                                    "Patch copied to clipboard",
                                    "已复制补丁到剪贴板"
                                )
                                .to_string(),
                                ToastKind::Info,
                            );
                        }
                        Err(err) => model.toast(err.to_string(), ToastKind::Error),
                    }
                }
            }
            _ => {}
        }
        close = true;
    }
    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}

fn copy_to_clipboard(ui: &mut Ui, text: &str) {
    ui.ctx().copy_text(text.to_owned());
}

/// Context menu for a tag row: checkout, working-tree diff, merge, push,
/// delete, favorite.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_tag_context_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    index: usize,
    payload: Option<&str>,
) {
    let Some(tag) = payload else { return };
    let p = theme.palette;
    let current = model.projects[index].branch();
    let favorite_root = model.projects[index].root.clone();
    let fav_key = lazecode_core::gitref::tag_favorite_key(tag);
    let is_fav = model.is_favorite_branch(&favorite_root, &fav_key);
    let has_remotes = !model.projects[index].remotes.is_empty();
    let remote = model.projects[index]
        .remotes
        .iter()
        .find(|r| r.name == "origin")
        .or_else(|| model.projects[index].remotes.first())
        .map(|remote| remote.name.clone())
        .unwrap_or_else(|| "origin".to_string());

    enum TagCtxItem {
        Row(String, u8, bool, bool),
        Sep,
    }
    let items = [
        TagCtxItem::Row(
            crate::tr!(model, "Checkout", "检出").to_string(),
            0,
            false,
            true,
        ),
        TagCtxItem::Sep,
        TagCtxItem::Row(
            crate::tr!(model, "Show Diff with Working Tree", "与工作区比较差异").to_string(),
            1,
            false,
            true,
        ),
        TagCtxItem::Sep,
        TagCtxItem::Row(
            format!(
                "{} '{tag}' {} '{current}'",
                crate::tr!(model, "Merge", "合并"),
                crate::tr!(model, "into", "到")
            ),
            2,
            false,
            true,
        ),
        TagCtxItem::Sep,
        TagCtxItem::Row(
            format!("{} {remote}", crate::tr!(model, "Push to", "推送到")),
            3,
            false,
            has_remotes,
        ),
        TagCtxItem::Sep,
        TagCtxItem::Row(
            if is_fav {
                crate::tr!(model, "Remove favorite", "取消收藏").to_string()
            } else {
                crate::tr!(model, "Mark favorite", "标记收藏").to_string()
            },
            5,
            false,
            true,
        ),
        TagCtxItem::Sep,
        TagCtxItem::Row(
            crate::tr!(model, "Delete", "删除").to_string(),
            4,
            true,
            true,
        ),
    ];
    let height = items
        .iter()
        .map(|it| match it {
            TagCtxItem::Row(..) => MENU_ROW_H,
            TagCtxItem::Sep => 7.0,
        })
        .sum::<f32>()
        + 8.0;
    let width = menu_width(
        ui,
        items.iter().filter_map(|it| match it {
            TagCtxItem::Row(label, ..) => Some(label.as_str()),
            TagCtxItem::Sep => None,
        }),
        240.0,
    );
    let rect = popover_rect(rt, screen, menu.anchor, width, height);
    menu_frame(ui, rect, theme);
    let mut action = None;
    let mut y = rect.top() + 4.0;
    for (i, item) in items.iter().enumerate() {
        match item {
            TagCtxItem::Sep => {
                ui.painter().hline(
                    (rect.left() + 8.0)..=(rect.right() - 8.0),
                    y + 3.0,
                    Stroke::new(1.0, p.border_soft),
                );
                y += 7.0;
            }
            TagCtxItem::Row(label, code, danger, enabled) => {
                let row = Rect::from_min_size(
                    Pos2::new(rect.left() + 4.0, y),
                    Vec2::new(rect.width() - 8.0, MENU_ROW_H),
                );
                if menu_row(
                    ui,
                    theme,
                    row,
                    ui.scope_id().with(("tagctx", i)),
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
    let mut close = false;
    if let Some(code) = action {
        match code {
            0 => model.queue(Command::CheckoutRevision(tag.to_string())),
            1 => model.queue(Command::OpenCompareWithLocal {
                commit: tag.to_string(),
            }),
            2 => model.queue(Command::Merge {
                ref_name: tag.to_string(),
            }),
            3 => model.queue(Command::PushTag {
                remote: remote.clone(),
                tag: tag.to_string(),
            }),
            4 => model.queue(Command::DeleteTag(tag.to_string())),
            5 => {
                model.toggle_favorite_branch(&favorite_root, &fav_key);
                model.save_workspace();
            }
            _ => {}
        }
        close = true;
    }
    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}

/// Git log branch tree context menu. Items differ by remote/local.
/// Payload format: `name\u{1}local|remote`.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_commit_history_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
) {
    let p = theme.palette;
    let history = model.settings.commit_history.clone();
    let mut items: Vec<(String, u8)> = history
        .iter()
        .enumerate()
        .map(|(index, message)| (message.clone(), index as u8))
        .collect();
    if !items.is_empty() {
        items.push((
            crate::tr!(
                model,
                "Clear history (also removes it from this machine)",
                "清除历史（同时从本机删除）"
            )
            .to_string(),
            255,
        ));
    } else {
        items.push((
            crate::tr!(
                model,
                "Nothing has been committed on this machine yet",
                "本机还没有提交过"
            )
            .to_string(),
            254,
        ));
    }

    let height = items.len() as f32 * 26.0 + 24.0;
    let rect = popover_rect(rt, screen, menu.anchor, 320.0, height);
    menu_frame(ui, rect, theme);

    let mut action: Option<u8> = None;
    let mut close = false;
    for (i, (label, code)) in items.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(rect.left() + 8.0, rect.top() + 12.0 + i as f32 * 26.0),
            Vec2::new(rect.width() - 16.0, 24.0),
        );
        let response = ui.interact(row, ui.scope_id().with(("hist", i)), Sense::click());
        if response.hovered() && *code < 254 {
            ui.painter()
                .rect_filled(row, egui::CornerRadius::same(3), p.hover);
        }
        text_clipped(
            ui.painter(),
            row,
            label,
            FontId::proportional(11.5),
            if *code == 255 { p.rose } else { p.text2 },
            Align2::LEFT_CENTER,
        );
        if *code != 254 && response.clicked() {
            action = Some(*code);
        }
    }

    if let Some(code) = action {
        if code == 255 {
            model.settings.commit_history.clear();
            model.save_settings();
        } else if let Some(entry) = history.get(code as usize) {
            if let Some(project) = model.projects.get_mut(project_idx) {
                project.commit_message = entry.clone();
            }
        }
        close = true;
    }

    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_log_sort_options_menu(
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
    let rect = popover_rect(rt, screen, menu.anchor, 220.0, 160.0);
    menu_frame(ui, rect, theme);

    let (topo, first_parent, no_merges) = {
        let q = &model.projects[project_idx].log_query;
        (q.topo_order, q.first_parent, q.no_merges)
    };

    let mut y = rect.top() + 6.0;
    // Header 1: Sort by
    ui.painter().text(
        Pos2::new(rect.left() + 12.0, y + 8.0),
        Align2::LEFT_CENTER,
        if zh { "排序方式" } else { "Sort by" },
        FontId::proportional(11.0),
        p.text3,
    );
    y += 20.0;

    // Item 1: Date Order
    let item1 = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, y),
        Vec2::new(rect.width() - 8.0, 24.0),
    );
    let resp1 = ui.interact(item1, ui.scope_id().with("sort-date"), Sense::click());
    if resp1.hovered() {
        ui.painter()
            .rect_filled(item1, egui::CornerRadius::same(4), p.hover);
    }
    if !topo {
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(item1.left() + 14.0, item1.center().y),
                Vec2::splat(11.0),
            ),
            Icon::Check,
            p.accent,
        );
    }
    ui.painter().text(
        Pos2::new(item1.left() + 26.0, item1.center().y),
        Align2::LEFT_CENTER,
        if zh {
            "按提交日期"
        } else {
            "By Commit Date"
        },
        FontId::proportional(12.0),
        p.text,
    );
    if resp1.clicked() {
        model.projects[project_idx].log_query.topo_order = false;
        model.queue(Command::LogFilterChanged);
    }
    y += 25.0;

    // Item 2: Topo Order
    let item2 = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, y),
        Vec2::new(rect.width() - 8.0, 24.0),
    );
    let resp2 = ui.interact(item2, ui.scope_id().with("sort-topo"), Sense::click());
    if resp2.hovered() {
        ui.painter()
            .rect_filled(item2, egui::CornerRadius::same(4), p.hover);
    }
    if topo {
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(item2.left() + 14.0, item2.center().y),
                Vec2::splat(11.0),
            ),
            Icon::Check,
            p.accent,
        );
    }
    ui.painter().text(
        Pos2::new(item2.left() + 26.0, item2.center().y),
        Align2::LEFT_CENTER,
        if zh {
            "按拓扑排序"
        } else {
            "Topologically"
        },
        FontId::proportional(12.0),
        p.text,
    );
    if resp2.clicked() {
        model.projects[project_idx].log_query.topo_order = true;
        model.queue(Command::LogFilterChanged);
    }
    y += 27.0;

    ui.painter().hline(
        (rect.left() + 8.0)..=(rect.right() - 8.0),
        y,
        Stroke::new(1.0, p.border_soft),
    );
    y += 4.0;

    // Header 2: Options
    ui.painter().text(
        Pos2::new(rect.left() + 12.0, y + 8.0),
        Align2::LEFT_CENTER,
        if zh { "选项" } else { "Options" },
        FontId::proportional(11.0),
        p.text3,
    );
    y += 20.0;

    // Item 3: First Parent
    let item3 = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, y),
        Vec2::new(rect.width() - 8.0, 24.0),
    );
    let resp3 = ui.interact(
        item3,
        ui.scope_id().with("opt-first-parent"),
        Sense::click(),
    );
    if resp3.hovered() {
        ui.painter()
            .rect_filled(item3, egui::CornerRadius::same(4), p.hover);
    }
    if first_parent {
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(item3.left() + 14.0, item3.center().y),
                Vec2::splat(11.0),
            ),
            Icon::Check,
            p.accent,
        );
    }
    ui.painter().text(
        Pos2::new(item3.left() + 26.0, item3.center().y),
        Align2::LEFT_CENTER,
        if zh {
            "仅第一父提交"
        } else {
            "First Parent"
        },
        FontId::proportional(12.0),
        p.text,
    );
    if resp3.clicked() {
        model.projects[project_idx].log_query.first_parent = !first_parent;
        model.queue(Command::LogFilterChanged);
    }
    y += 25.0;

    // Item 4: No Merges
    let item4 = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, y),
        Vec2::new(rect.width() - 8.0, 24.0),
    );
    let resp4 = ui.interact(item4, ui.scope_id().with("opt-no-merges"), Sense::click());
    if resp4.hovered() {
        ui.painter()
            .rect_filled(item4, egui::CornerRadius::same(4), p.hover);
    }
    if no_merges {
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(item4.left() + 14.0, item4.center().y),
                Vec2::splat(11.0),
            ),
            Icon::Check,
            p.accent,
        );
    }
    ui.painter().text(
        Pos2::new(item4.left() + 26.0, item4.center().y),
        Align2::LEFT_CENTER,
        if zh {
            "不显示合并提交 (--no-merges)"
        } else {
            "No Merges"
        },
        FontId::proportional(12.0),
        p.text,
    );
    if resp4.clicked() {
        model.projects[project_idx].log_query.no_merges = !no_merges;
        model.queue(Command::LogFilterChanged);
    }

    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count)
        || resp1.clicked()
        || resp2.clicked()
    {
        rt.menu = None;
    } else {
        rt.menu = Some(menu);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_log_path_filter_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
    _initial_path: &str,
) {
    let p = theme.palette;
    let zh = model.settings.language.is_zh();
    let rect = popover_rect(rt, screen, menu.anchor, 260.0, 84.0);
    menu_frame(ui, rect, theme);

    let mut current_path = model.projects[project_idx].log_query.path.clone();
    let input_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 10.0, rect.top() + 10.0),
        Vec2::new(rect.width() - 20.0, 26.0),
    );
    let input_r = theme.style.control_radius.min(6);
    ui.painter().rect_filled(
        input_rect,
        egui::CornerRadius::same(input_r),
        p.surface_sunken,
    );
    ui.painter().rect_stroke(
        input_rect,
        egui::CornerRadius::same(input_r),
        Stroke::new(1.0, p.border),
        StrokeKind::Inside,
    );

    let resp = ui.put(
        input_rect.shrink2(Vec2::new(6.0, 2.0)),
        TextEdit::singleline(&mut current_path)
            .frame(egui::Frame::NONE)
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(if zh {
                "路径，如 src/main.rs"
            } else {
                "e.g. src/main.rs"
            })
            .font(FontId::monospace(11.0)),
    );
    if resp.changed() {
        model.projects[project_idx].log_query.path = current_path.clone();
    }
    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));

    let apply_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 10.0, input_rect.bottom() + 8.0),
        Vec2::new(60.0, 24.0),
    );
    let apply_clicked = primary_button(
        ui,
        apply_rect,
        if zh { "应用" } else { "Apply" },
        None,
        true,
        theme,
    )
    .clicked()
        || enter;
    if apply_clicked {
        model.queue(Command::LogFilterChanged);
    }

    let clear_rect = Rect::from_min_size(
        Pos2::new(apply_rect.right() + 8.0, input_rect.bottom() + 8.0),
        Vec2::new(60.0, 24.0),
    );
    if secondary_button(
        ui,
        clear_rect,
        if zh { "清除" } else { "Clear" },
        None,
        theme,
    )
    .clicked()
    {
        model.projects[project_idx].log_query.path.clear();
        model.queue(Command::LogFilterChanged);
    }

    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) || apply_clicked {
        rt.menu = None;
    } else {
        rt.menu = Some(menu);
    }
}
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_commit_details_file_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
    payload: &str,
) {
    // Multi-commit detail rows carry `r\x01from\x01to\x01path`; only a range
    // diff makes sense there, so use a dedicated one-item menu.
    if let Some(rest) = payload.strip_prefix("r\u{1}") {
        let mut parts = rest.splitn(3, '\u{1}');
        if let (Some(from), Some(to), Some(path)) = (parts.next(), parts.next(), parts.next()) {
            if !from.is_empty() && !to.is_empty() && !path.is_empty() {
                draw_commit_range_file_menu(ui, model, rt, theme, screen, menu, from, to, path);
            }
        }
        return;
    }

    let Some((commit_id, file_path)) = payload.split_once('\u{1}') else {
        return;
    };
    let commit_id = commit_id.to_string();
    let file_path = file_path.to_string();
    let zh = model.settings.language.is_zh();
    let items = [
        (if zh { "查看差异" } else { "Show Diff" }, 0),
        (
            if zh {
                "与本地比较"
            } else {
                "Compare with Local"
            },
            1,
        ),
        (
            if zh {
                "获取此版本"
            } else {
                "Get from Revision"
            },
            2,
        ),
        (
            if zh {
                "复制文件补丁"
            } else {
                "Copy File Patch"
            },
            3,
        ),
        (
            if zh {
                "创建文件补丁…"
            } else {
                "Create File Patch…"
            },
            4,
        ),
    ];
    let height = items.len() as f32 * MENU_ROW_H + 8.0;
    let rect = popover_rect(rt, screen, menu.anchor, 220.0, height);
    menu_frame(ui, rect, theme);
    let mut action: Option<u8> = None;
    let row_start = rect.top() + 4.0;
    for (i, (label, code)) in items.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(rect.left() + 4.0, row_start + i as f32 * MENU_ROW_H),
            Vec2::new(rect.width() - 8.0, MENU_ROW_H),
        );
        if menu_row(
            ui,
            theme,
            row,
            ui.scope_id().with(("cd_f_ctx", i)),
            label,
            false,
            true,
        ) {
            action = Some(*code);
        }
    }
    let mut close = false;
    if let Some(code) = action {
        match code {
            0 => {
                model.queue(Command::OpenCommitDiff {
                    commit: commit_id,
                    path: file_path,
                });
            }
            1 => {
                model.queue(Command::OpenCompareWithLocalDiff {
                    commit: commit_id,
                    path: file_path,
                });
            }
            2 => model.queue(Command::GetFileFromRevision {
                path: file_path,
                revision: commit_id,
            }),
            3 => {
                let root = model.projects[project_idx].active_root().to_path_buf();
                match lazecode_git::commit_file_diff(&root, &commit_id, &file_path) {
                    Ok(diff) => {
                        let patch = lazecode_text::unified_patch(&diff.path, &diff.diff);
                        ui.ctx().copy_text(patch);
                        model.toast(
                            if zh {
                                "已将文件补丁复制到剪贴板"
                            } else {
                                "File patch copied to clipboard"
                            },
                            ToastKind::Info,
                        );
                    }
                    Err(err) => model.toast(err.to_string(), ToastKind::Error),
                }
            }
            4 => {
                let root = model.projects[project_idx].active_root().to_path_buf();
                match lazecode_git::commit_file_diff(&root, &commit_id, &file_path) {
                    Ok(diff) => {
                        let patch = lazecode_text::unified_patch(&diff.path, &diff.diff);
                        let short = &commit_id[..commit_id.len().min(8)];
                        let name = std::path::Path::new(&file_path)
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("file");
                        let default_name = format!("{short}-{name}.patch");
                        super::compare::save_patch_with_dialog(model, &default_name, &patch);
                    }
                    Err(err) => model.toast(err.to_string(), ToastKind::Error),
                }
            }
            _ => {}
        }
        close = true;
    }
    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_commit_range_file_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    from: &str,
    to: &str,
    path: &str,
) {
    let zh = model.settings.language.is_zh();
    let items = [(if zh { "查看差异" } else { "Show Diff" }, 0u8)];
    let height = items.len() as f32 * MENU_ROW_H + 8.0;
    let rect = popover_rect(rt, screen, menu.anchor, 220.0, height);
    menu_frame(ui, rect, theme);
    let mut action = None;
    for (index, (label, code)) in items.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(
                rect.left() + 4.0,
                rect.top() + 4.0 + index as f32 * MENU_ROW_H,
            ),
            Vec2::new(rect.width() - 8.0, MENU_ROW_H),
        );
        if menu_row(
            ui,
            theme,
            row,
            ui.scope_id().with(("cd_range_ctx", index)),
            label,
            false,
            true,
        ) {
            action = Some(*code);
        }
    }
    let mut close = false;
    if action == Some(0) {
        model.queue(Command::OpenCompareCommitsDiff {
            from: from.to_string(),
            to: to.to_string(),
            path: path.to_string(),
        });
        close = true;
    }
    if should_dismiss(ui, rect, menu.opened_frame, rt.frame_count) {
        close = true;
    }
    if !close {
        rt.menu = Some(menu);
    }
}
