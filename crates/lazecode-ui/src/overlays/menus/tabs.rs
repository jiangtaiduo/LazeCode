//! Tree, editor-tab, terminal-tab and editor context menus.

use super::prelude::*;

fn relative_to_root(root: Option<&std::path::Path>, path: &str) -> String {
    root.and_then(|base| std::path::Path::new(path).strip_prefix(base).ok())
        .map(|rel| rel.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_tree_context_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
    rel_path: &str,
    is_dir: bool,
) {
    let p = theme.palette;
    let is_root = rel_path.is_empty();
    let project = &model.projects[project_idx];
    let abs_path = if rel_path.is_empty() {
        project.active_root().to_path_buf()
    } else {
        project.active_root().join(rel_path)
    };
    let dir_for_new = if is_dir {
        abs_path.clone()
    } else {
        abs_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| project.active_root().to_path_buf())
    };

    let zh = model.settings.language.is_zh();
    let is_batch = model.ui.tree_selection.len() > 1
        && model
            .ui
            .tree_selection
            .contains(&std::path::PathBuf::from(rel_path));

    enum Item {
        Row(&'static str, &'static str, u8, bool, bool),
        Sub(&'static str, &'static str, &'static str),
        Sep,
    }

    let has_tree_clipboard = rt
        .tree_clipboard
        .as_ref()
        .is_some_and(|c| !c.paths.is_empty());
    let items: Vec<Item> = if is_batch {
        vec![
            Item::Row("Cut", "剪切", 101, false, false),
            Item::Row("Copy", "复制", 102, false, false),
            Item::Sep,
            Item::Row("Delete…", "删除…", 50, true, false),
        ]
    } else {
        let mut list = vec![
            Item::Sub("New", "新建", "new"),
            Item::Row("Cut", "剪切", 101, false, is_root),
            Item::Row("Copy", "复制", 102, false, is_root),
            Item::Sub("Copy Path/Reference...", "复制路径/引用…", "copy-path"),
            Item::Row("Paste", "粘贴", 103, false, !has_tree_clipboard),
            Item::Sep,
            Item::Row("Rename...", "重命名…", 4, false, is_root),
            Item::Sep,
            Item::Row("Find in Files...", "在文件中查找…", 104, false, false),
            Item::Sep,
            Item::Sub("Git", "Git", "git"),
            Item::Sep,
            Item::Row("Delete", "删除", 5, true, is_root),
            Item::Sep,
        ];
        if is_dir {
            list.push(Item::Row("Expand All", "全部展开", 105, false, false));
            list.push(Item::Row("Collapse All", "全部折叠", 106, false, false));
        }
        list.push(Item::Row(
            "Reload from Disk",
            "从磁盘重新加载",
            107,
            false,
            false,
        ));
        list.push(Item::Sub("Open In", "打开方式", "open-in"));
        list.push(Item::Sub("Local History", "本地历史", "local-history"));
        if !is_dir {
            list.push(Item::Sep);
            list.push(Item::Row("Compare With...", "与本地比较…", 9, false, false));
        }
        list
    };

    let row_count = items.iter().filter(|i| !matches!(i, Item::Sep)).count();
    let sep_count = items.iter().filter(|i| matches!(i, Item::Sep)).count();
    let height = 12.0 + row_count as f32 * 24.0 + sep_count as f32 * 8.0;
    let width = if is_batch { 160.0 } else { 200.0 };
    let rect = popover_rect(rt, screen, menu.anchor, width, height);
    menu_frame(ui, rect, theme);

    let mut action: Option<u8> = None;
    let mut close = false;
    let mut y = rect.top() + 6.0;
    let mut hovered_sub: Option<(&'static str, Rect)> = None;

    for item in &items {
        match item {
            Item::Sep => {
                ui.painter().hline(
                    (rect.left() + 8.0)..=(rect.right() - 8.0),
                    y + 3.5,
                    Stroke::new(1.0, p.border_soft),
                );
                y += 8.0;
            }
            Item::Row(en, cn, code, danger, disabled) => {
                let row = Rect::from_min_size(
                    Pos2::new(rect.left() + 4.0, y),
                    Vec2::new(rect.width() - 8.0, 22.0),
                );
                let resp = ui.interact(row, ui.scope_id().with(("tctx", *code)), Sense::click());
                let row_r = theme.style.control_radius.min(6);
                if !*disabled && resp.hovered() {
                    ui.painter()
                        .rect_filled(row, egui::CornerRadius::same(row_r), p.hover);
                }
                let text_col = if *disabled {
                    p.text3
                } else if *danger {
                    p.rose
                } else {
                    p.text
                };
                let label = if *code == 50 {
                    if zh {
                        format!("删除 ({} 项)", model.ui.tree_selection.len())
                    } else {
                        format!("Delete ({} items)", model.ui.tree_selection.len())
                    }
                } else {
                    (if zh { *cn } else { *en }).to_string()
                };
                ui.painter().text(
                    Pos2::new(row.left() + 10.0, row.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.5),
                    text_col,
                );
                if !*disabled && resp.clicked() {
                    action = Some(*code);
                }
                y += 24.0;
            }
            Item::Sub(en, cn, sub_id) => {
                let row = Rect::from_min_size(
                    Pos2::new(rect.left() + 4.0, y),
                    Vec2::new(rect.width() - 8.0, 22.0),
                );
                let resp = ui.interact(
                    row,
                    ui.scope_id().with(("tctx-sub", *sub_id)),
                    Sense::hover(),
                );
                let is_active_sub = rt.tree_submenu.as_ref().is_some_and(|(s, _)| s == *sub_id);
                let row_r = theme.style.control_radius.min(6);
                if resp.hovered() || is_active_sub {
                    ui.painter()
                        .rect_filled(row, egui::CornerRadius::same(row_r), p.hover);
                }
                ui.painter().text(
                    Pos2::new(row.left() + 10.0, row.center().y),
                    Align2::LEFT_CENTER,
                    if zh { *cn } else { *en },
                    FontId::proportional(12.5),
                    p.text,
                );
                paint_icon(
                    ui.painter(),
                    Rect::from_center_size(
                        Pos2::new(row.right() - 12.0, row.center().y),
                        Vec2::splat(10.0),
                    ),
                    Icon::ChevronRight,
                    p.text3,
                );
                if resp.hovered() {
                    hovered_sub = Some((*sub_id, row));
                }
                y += 24.0;
            }
        }
    }

    if let Some((sub_id, sub_row)) = hovered_sub {
        rt.tree_submenu = Some((sub_id.to_string(), sub_row));
    }

    let mut sub_rect_opt: Option<Rect> = None;
    if let Some((sub_id, anchor_row)) = rt.tree_submenu.clone() {
        let sub_items: Vec<(&str, &str, u8)> = match sub_id.as_str() {
            "new" => vec![("File…", "文件…", 0), ("Directory…", "目录…", 1)],
            "copy-path" => vec![
                ("Absolute Path", "绝对路径", 2),
                ("Relative Path", "相对路径", 3),
                ("Path from Repository Root", "从仓库根目录的相对路径", 201),
                ("File Name", "文件名", 202),
            ],
            "git" => {
                let staged =
                    matching_tree_paths(&model.projects[project_idx], rel_path, is_dir, |c| {
                        c.staged.is_some()
                    });
                let all_added = !staged.is_empty()
                    && model.projects[project_idx].active_git().is_some_and(|git| {
                        staged.iter().all(|p| {
                            git.changes.iter().any(|c| {
                                &c.path == p && c.staged == Some(lazecode_git::ChangeKind::Added)
                            })
                        })
                    });
                let mut list = vec![("Add", "添加到暂存区", 210)];
                if !staged.is_empty() {
                    if all_added {
                        list.push((
                            "Remove from VCS (Unstage)",
                            "移出暂存区（恢复为未跟踪）",
                            212,
                        ));
                    } else {
                        list.push(("Unstage", "取消暂存", 212));
                    }
                }
                if !is_dir {
                    list.extend([
                        ("Show Diff", "显示差异", 8),
                        ("Show History", "显示历史", 10),
                        ("Annotate with Git Blame", "显示代码追溯 (Blame)", 211),
                    ]);
                }
                list.push(("Rollback…", "回滚…", 11));
                list
            }
            "open-in" => vec![
                ("Finder", "访达 (Finder)", 6),
                ("Terminal", "终端 (Terminal)", 7),
            ],
            "local-history" => vec![
                ("Show History…", "显示历史…", 220),
                ("Operation Stack & Log…", "操作栈与记录…", 221),
                ("Undo Workspace Operation…", "撤销工作区操作…", 222),
                ("Redo Workspace Operation…", "重做工作区操作…", 223),
            ],
            _ => Vec::new(),
        };

        if !sub_items.is_empty() {
            let sub_w = menu_width(
                ui,
                sub_items
                    .iter()
                    .map(|(sub_en, sub_cn, _)| if zh { *sub_cn } else { *sub_en }),
                200.0,
            );
            let sub_h = 12.0 + sub_items.len() as f32 * 24.0;
            let sub_x = if anchor_row.right() + sub_w < screen.right() - 8.0 {
                anchor_row.right() + 2.0
            } else {
                anchor_row.left() - sub_w - 2.0
            };
            let sub_y = anchor_row
                .top()
                .clamp(screen.top() + 8.0, screen.bottom() - sub_h - 8.0);
            let sub_rect = Rect::from_min_size(Pos2::new(sub_x, sub_y), Vec2::new(sub_w, sub_h));
            sub_rect_opt = Some(sub_rect);
            rt.menu_hit_rects.push(sub_rect);
            menu_frame(ui, sub_rect, theme);

            let row_r = theme.style.control_radius.min(6);
            let mut sy = sub_rect.top() + 6.0;
            for (sub_en, sub_cn, sub_code) in sub_items {
                let s_row = Rect::from_min_size(
                    Pos2::new(sub_rect.left() + 4.0, sy),
                    Vec2::new(sub_rect.width() - 8.0, 22.0),
                );
                let sid = ui.scope_id().with(("tsub", sub_code));
                let s_resp = ui.interact(s_row, sid, Sense::click());
                let s_ht = crate::widgets::hover_t(ui, sid.with("hov"), s_resp.hovered());
                if s_ht > 0.01 {
                    ui.painter().rect_filled(
                        s_row,
                        egui::CornerRadius::same(row_r),
                        p.hover.gamma_multiply(s_ht),
                    );
                }
                ui.painter().text(
                    Pos2::new(s_row.left() + 10.0, s_row.center().y),
                    Align2::LEFT_CENTER,
                    if zh { sub_cn } else { sub_en },
                    FontId::proportional(12.5),
                    p.text,
                );
                if s_resp.clicked() {
                    action = Some(sub_code);
                }
                sy += 24.0;
            }
        }
    }

    // A flyout stays open only while the pointer is still on its parent row
    // or on the flyout itself. Otherwise moving away leaves a stale menu
    // pinned to the last hovered row.
    if hovered_sub.is_none() {
        let pointer = ui.input(|input| input.pointer.interact_pos());
        let still_over_menu = pointer.is_some_and(|pos| {
            rect.expand(4.0).contains(pos) || sub_rect_opt.is_some_and(|sub| sub.contains(pos))
        });
        if !still_over_menu {
            rt.tree_submenu = None;
        }
    }

    if let Some(code) = action {
        match code {
            0 => {
                rt.dialog = DialogState::NewFile {
                    dir: dir_for_new,
                    value: String::new(),
                    error: None,
                };
            }
            1 => {
                rt.dialog = DialogState::NewDirectory {
                    dir: dir_for_new,
                    value: String::new(),
                    error: None,
                };
            }
            2 => {
                ui.ctx().copy_text(abs_path.to_string_lossy().to_string());
                model.toast(
                    if zh {
                        "已复制绝对路径"
                    } else {
                        "Absolute path copied"
                    },
                    ToastKind::Info,
                );
            }
            3 => {
                ui.ctx().copy_text(rel_path.to_string());
                model.toast(
                    if zh {
                        "已复制相对路径"
                    } else {
                        "Relative path copied"
                    },
                    ToastKind::Info,
                );
            }
            201 => {
                let from_repo = abs_path
                    .strip_prefix(&project.root)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| rel_path.to_string());
                ui.ctx().copy_text(from_repo);
                model.toast(
                    if zh {
                        "已复制仓库相对路径"
                    } else {
                        "Repository-relative path copied"
                    },
                    ToastKind::Info,
                );
            }
            202 => {
                let name = abs_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(rel_path)
                    .to_string();
                ui.ctx().copy_text(name);
                model.toast(
                    if zh {
                        "已复制文件名"
                    } else {
                        "File name copied"
                    },
                    ToastKind::Info,
                );
            }
            4 => {
                if !is_root {
                    let name = abs_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    rt.dialog = DialogState::RenamePath {
                        old_path: abs_path,
                        value: name,
                        error: None,
                    };
                }
            }
            5 => {
                if !is_root {
                    rt.dialog = DialogState::DeletePath {
                        path: abs_path,
                        is_dir,
                    };
                }
            }
            6 => {
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("open")
                        .arg("-R")
                        .arg(&abs_path)
                        .spawn();
                }
                #[cfg(not(target_os = "macos"))]
                {
                    if let Some(parent) = abs_path.parent() {
                        let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
                    }
                }
            }
            7 => {
                let term_cwd = if is_dir {
                    abs_path
                } else {
                    abs_path.parent().unwrap_or(&abs_path).to_path_buf()
                };
                model.queue(Command::NewTerminalCommand {
                    title: term_cwd
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("shell")
                        .to_string(),
                    command: format!("cd {:?}", term_cwd),
                });
            }
            8 => {
                model.queue(Command::OpenDiff(rel_path.to_string()));
            }
            9 => {
                model.queue(Command::OpenCompareWithLocalDiff {
                    commit: "HEAD".to_string(),
                    path: rel_path.to_string(),
                });
            }
            10 => {
                rt.dialog = DialogState::FileHistory {
                    path: rel_path.to_string(),
                    entries: Vec::new(),
                    selected: 0,
                    loaded: false,
                };
            }
            11 => {
                let prefix = format!("{rel_path}/");
                let changes: Vec<(String, bool)> = model.projects[project_idx]
                    .active_git()
                    .map(|git| {
                        git.changes
                            .iter()
                            .map(|change| (change.path.clone(), change.untracked))
                            .collect()
                    })
                    .unwrap_or_default();
                if is_dir {
                    // `discard_file_changes` removes a directory recursively
                    // when it has no HEAD entry. Expand the directory to its
                    // changed tracked files instead, and never touch untracked
                    // content from a Rollback command.
                    let paths: Vec<String> = changes
                        .iter()
                        .filter(|(path, untracked)| {
                            !untracked
                                && (rel_path.is_empty()
                                    || path == rel_path
                                    || path.starts_with(&prefix))
                        })
                        .map(|(path, _)| path.clone())
                        .collect();
                    if paths.is_empty() {
                        model.toast(
                            crate::tr!(
                                model,
                                "No tracked changes under this folder",
                                "该目录下没有已跟踪的更改"
                            )
                            .to_string(),
                            ToastKind::Warning,
                        );
                    } else {
                        rt.dialog = DialogState::ConfirmDiscard { paths };
                    }
                } else if changes
                    .iter()
                    .any(|(path, untracked)| *untracked && path == rel_path)
                {
                    // Untracked files have a trash-based Delete flow; Rollback
                    // must not permanently unlink them.
                    rt.dialog = DialogState::ConfirmDeleteUntracked {
                        paths: vec![abs_path],
                    };
                } else {
                    rt.dialog = DialogState::ConfirmDiscard {
                        paths: vec![rel_path.to_string()],
                    };
                }
            }
            50 => {
                let paths: Vec<std::path::PathBuf> = model
                    .ui
                    .tree_selection
                    .iter()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| project.active_root().join(p))
                    .filter(|path| path != project.active_root())
                    .collect();
                rt.dialog = DialogState::ConfirmDeleteUntracked { paths };
            }
            101 | 102 => {
                let mode = if code == 101 {
                    crate::runtime::TreeClipboardMode::Cut
                } else {
                    crate::runtime::TreeClipboardMode::Copy
                };
                let mut paths: Vec<std::path::PathBuf> = if is_batch {
                    model
                        .ui
                        .tree_selection
                        .iter()
                        .filter(|p| !p.as_os_str().is_empty())
                        .map(|p| project.active_root().join(p))
                        .collect()
                } else if !is_root {
                    vec![abs_path]
                } else {
                    Vec::new()
                };
                paths.sort();
                rt.set_tree_clipboard(ui.ctx(), model, mode, paths);
            }
            103 => {
                rt.paste_tree_clipboard(model, &dir_for_new);
            }
            104 => {
                rt.search.open = true;
                rt.search.focus_requested = true;
                rt.search.file_mask = rel_path.to_string();
            }
            105 => {
                fn folder_paths(
                    nodes: &[lazecode_fs::tree::TreeNode],
                    out: &mut Vec<std::path::PathBuf>,
                ) {
                    for node in nodes {
                        if node.kind == lazecode_fs::tree::NodeKind::Folder {
                            out.push(node.path.clone());
                            folder_paths(&node.children, out);
                        }
                    }
                }
                let ignored = model.settings.ignored_patterns.clone();
                if let Some(project) = model.projects.get_mut(project_idx) {
                    let base = std::path::Path::new(rel_path);
                    let mut pending = Vec::new();
                    if base.as_os_str().is_empty() {
                        project.root_expanded = true;
                        folder_paths(&project.active_tree().nodes, &mut pending);
                    } else {
                        project.expanded.insert(base.to_path_buf());
                        pending.push(base.to_path_buf());
                    }
                    // Bounded scans defer subtrees; expanding them must load
                    // their children, including folders discovered on the way.
                    while let Some(path) = pending.pop() {
                        project.expanded.insert(path.clone());
                        let _ = project.ensure_tree_children(&path, &ignored);
                        let discovered = {
                            let tree = &mut project.active_worktree_mut().tree;
                            let mut found = Vec::new();
                            if let Some(node) = lazecode_fs::tree::find_mut(tree, &path) {
                                folder_paths(&node.children, &mut found);
                            }
                            found
                        };
                        for child in discovered {
                            project.expanded.insert(child.clone());
                            pending.push(child);
                        }
                    }
                }
            }
            106 => {
                if let Some(project) = model.projects.get_mut(project_idx) {
                    let base = std::path::Path::new(rel_path);
                    project
                        .expanded
                        .retain(|p| !p.starts_with(base) || p == base);
                    project.expanded.remove(base);
                }
            }
            107 => {
                let settings = model.settings.clone();
                let small = model.projects.get(project_idx).is_some_and(|project| {
                    let tree = project.active_tree();
                    !tree.truncated && tree.file_count <= 4_000
                });
                if small {
                    if let Some(project) = model.projects.get_mut(project_idx) {
                        project.reload_tree(&settings);
                    }
                } else {
                    model.queue(Command::ReloadTree);
                }
                model.queue(Command::ReloadGit);
            }
            210 => {
                if is_dir {
                    let paths =
                        matching_tree_paths(&model.projects[project_idx], rel_path, true, |c| {
                            c.unstaged.is_some() || c.untracked || c.conflicted
                        });
                    if paths.is_empty() {
                        model.toast(
                            crate::tr!(
                                model,
                                "No unstaged or untracked changes under this folder",
                                "该目录下没有未暂存或未跟踪的更改"
                            )
                            .to_string(),
                            ToastKind::Warning,
                        );
                    } else {
                        model.queue(Command::Stage(paths));
                    }
                } else {
                    model.queue(Command::Stage(vec![rel_path.to_string()]));
                }
            }
            212 => {
                let paths =
                    matching_tree_paths(&model.projects[project_idx], rel_path, is_dir, |c| {
                        c.staged.is_some()
                    });
                if !paths.is_empty() {
                    model.queue(Command::Unstage(paths));
                }
            }
            211 => {
                if let Ok(id) = model.open_file_in(project_idx, abs_path.clone()) {
                    rt.set_editor_focus(id);
                    let root = model.projects[project_idx].active_root().to_path_buf();
                    let blame = lazecode_git::blame(&root, rel_path).ok();
                    if let Some(tab) = model.projects[project_idx].tab_mut_by_id(id) {
                        if let lazecode_core::TabKind::File(file_tab) = &mut tab.kind {
                            file_tab.annotate = true;
                            if file_tab.blame.is_none() {
                                file_tab.blame = blame;
                            }
                        }
                    }
                }
            }
            220 => {
                rt.open_local_history(
                    model,
                    rel_path.to_string(),
                    is_dir,
                    crate::runtime::HistoryDialogTab::Timeline,
                );
            }
            221 => {
                rt.open_local_history(
                    model,
                    rel_path.to_string(),
                    true,
                    crate::runtime::HistoryDialogTab::OperationStack,
                );
            }
            222 => {
                rt.trigger_workspace_undo_or_toast(model, false);
            }
            223 => {
                rt.trigger_workspace_undo_or_toast(model, true);
            }
            _ => {}
        }
        close = true;
        rt.tree_submenu = None;
    }

    let dismiss_main = should_dismiss(ui, rect, menu.opened_frame, rt.frame_count);
    let in_sub = sub_rect_opt.is_some_and(|sr| {
        ui.input(|i| i.pointer.hover_pos())
            .is_some_and(|p| sr.contains(p))
    });
    if dismiss_main && !in_sub {
        close = true;
        rt.tree_submenu = None;
    }
    if !close {
        rt.menu = Some(menu);
    }
}

#[allow(clippy::too_many_arguments)]
fn matching_tree_paths(
    project: &lazecode_core::ProjectState,
    rel_path: &str,
    is_dir: bool,
    predicate: impl Fn(&lazecode_git::Change) -> bool,
) -> Vec<String> {
    let prefix = format!("{rel_path}/");
    project
        .active_git()
        .map(|git| {
            git.changes
                .iter()
                .filter(|c| {
                    predicate(c)
                        && if is_dir {
                            rel_path.is_empty() || c.path == rel_path || c.path.starts_with(&prefix)
                        } else {
                            c.path == rel_path
                        }
                })
                .map(|c| c.path.clone())
                .collect()
        })
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_editor_tab_context_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
    tab_id: u64,
    path: &str,
) {
    let p = theme.palette;
    // 条目与禁用规则对齐稳定版 EditorTabBar 菜单：关闭左侧在首标签禁用，
    // 关闭右侧在末标签禁用；「关闭未修改」与路径三件套是新版补充项。
    let (tab_count, is_first, is_last) = model
        .projects
        .get(project_idx)
        .map(|project| {
            let count = project.active_worktree_tabs().count();
            let pos = project
                .active_worktree_tabs()
                .position(|tab| tab.id == tab_id);
            (count, pos == Some(0), pos == Some(count.saturating_sub(1)))
        })
        .unwrap_or((0, false, false));
    let can_reopen = model
        .projects
        .get(project_idx)
        .is_some_and(|project| !project.closed_tabs.is_empty());
    let items: Vec<(String, u8, bool)> = vec![
        (crate::tr!(model, "Close", "关闭").to_string(), 0, true),
        (
            crate::tr!(model, "Close others", "关闭其他").to_string(),
            1,
            tab_count > 1,
        ),
        (
            crate::tr!(model, "Close to the left", "关闭左侧标签").to_string(),
            8,
            !is_first,
        ),
        (
            crate::tr!(model, "Close to the right", "关闭右侧标签").to_string(),
            2,
            !is_last,
        ),
        (String::new(), u8::MAX, true),
        (
            crate::tr!(model, "Close all", "关闭全部").to_string(),
            4,
            true,
        ),
        (
            crate::tr!(model, "Close unmodified", "关闭未修改标签").to_string(),
            3,
            true,
        ),
        (
            crate::tr!(model, "Reopen closed tab", "重新打开已关闭标签页").to_string(),
            10,
            can_reopen,
        ),
        (String::new(), u8::MAX, true),
        (
            crate::tr!(model, "Copy path", "复制绝对路径").to_string(),
            5,
            true,
        ),
        (
            crate::tr!(model, "Copy relative path", "复制相对路径").to_string(),
            6,
            true,
        ),
        (
            crate::tr!(model, "Local History…", "本地历史…").to_string(),
            9,
            true,
        ),
        (
            crate::tr!(model, "Reveal in Finder", "在访达中显示").to_string(),
            7,
            true,
        ),
    ];

    let height = items.len() as f32 * MENU_ROW_H + 8.0;
    let rect = popover_rect(rt, screen, menu.anchor, 212.0, height);
    menu_frame(ui, rect, theme);

    // 稳定版右键菜单没有标题行（对齐 EditorTabBar ctx menu），直接列菜单项。
    let mut action: Option<u8> = None;
    let mut close = false;
    let row_start = rect.top() + 4.0;
    for (i, (label, code, enabled)) in items.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(rect.left() + 8.0, row_start + i as f32 * MENU_ROW_H),
            Vec2::new(rect.width() - 16.0, 26.0),
        );
        if *code == u8::MAX {
            // 分隔线（稳定版菜单在关闭组与全部组之间有分隔线）。
            ui.painter().line_segment(
                [
                    Pos2::new(row.left() + 8.0, row.center().y),
                    Pos2::new(row.right() - 8.0, row.center().y),
                ],
                egui::Stroke::new(1.0, p.border),
            );
            continue;
        }
        let response = ui.interact(row, ui.scope_id().with(("etab_ctx", i)), Sense::click());
        if response.hovered() && *enabled {
            ui.painter()
                .rect_filled(row, egui::CornerRadius::same(3), p.hover);
        }
        ui.painter().text(
            Pos2::new(row.left() + 10.0, row.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.5),
            if *enabled { p.text } else { p.text3 },
        );
        if response.clicked() && *enabled {
            action = Some(*code);
        }
    }

    if let Some(code) = action {
        let relative_root = model
            .projects
            .get(project_idx)
            .map(|project| project.active_root().to_path_buf());
        match code {
            0 => model.close_tab(project_idx, tab_id),
            1 => model.close_other_tabs(project_idx, tab_id),
            2 => model.close_tabs_to_right(project_idx, tab_id),
            3 => model.close_unmodified_tabs(project_idx),
            4 => model.close_all_tabs(project_idx),
            8 => model.close_tabs_to_left(project_idx, tab_id),
            5 => {
                ui.ctx().copy_text(path.to_string());
                model.toast(
                    crate::tr!(model, "Path copied", "已复制路径").to_string(),
                    ToastKind::Info,
                );
            }
            6 => {
                let rel = relative_to_root(relative_root.as_deref(), path);
                ui.ctx().copy_text(rel);
                model.toast(
                    crate::tr!(model, "Relative path copied", "已复制相对路径").to_string(),
                    ToastKind::Info,
                );
            }
            9 => {
                let rel = relative_to_root(relative_root.as_deref(), path);
                rt.open_local_history(
                    model,
                    rel,
                    false,
                    crate::runtime::HistoryDialogTab::Timeline,
                );
            }
            10 => model.queue(Command::ReopenClosedTab),
            7 => {
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("open")
                        .arg("-R")
                        .arg(path)
                        .spawn();
                }
                #[cfg(not(target_os = "macos"))]
                {
                    if let Some(parent) = std::path::Path::new(path).parent() {
                        let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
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

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_terminal_tab_context_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
    tab_id: u64,
    terminal_id: u64,
    title: &str,
) {
    let p = theme.palette;
    // 与稳定版 TerminalTabContextMenu 同序：Copy / 分屏 / 关闭 / 标签批量关闭 / 重命名。
    let tab_info = model.projects.get(project_idx).and_then(|project| {
        project.worktrees.iter().find_map(|worktree| {
            worktree
                .tab_by_id(tab_id)
                .map(|tab| (tab.panes.len(), worktree.path.clone()))
        })
    });
    let pane_count = tab_info.as_ref().map_or(0, |(count, _)| *count);
    let tab_path = tab_info.map(|(_, path)| path).unwrap_or_default();
    let can_split = pane_count < lazecode_core::MAX_PANES_PER_TAB;
    let can_close_pane = pane_count > 1;

    #[derive(Clone, Copy)]
    enum Item {
        Row(&'static str, &'static str, u8, bool),
        Sep,
    }
    let items = [
        Item::Row(
            "Copy Working Directory",
            "复制工作目录",
            0,
            tab_path.as_os_str().is_empty(),
        ),
        Item::Sep,
        Item::Row("Split Right", "向右分屏", 1, !can_split),
        Item::Row("Split Down", "向下分屏", 2, !can_split),
        Item::Row("Close Pane", "关闭分屏", 3, !can_close_pane),
        Item::Sep,
        Item::Row("Close", "关闭", 4, false),
        Item::Sep,
        Item::Row("Close Others", "关闭其他", 5, false),
        Item::Row("Close All", "关闭全部", 6, false),
        Item::Sep,
        Item::Row("Rename…", "重命名…", 7, false),
    ];

    let rows = items
        .iter()
        .filter(|item| !matches!(item, Item::Sep))
        .count();
    let seps = items.len() - rows;
    let height = rows as f32 * MENU_ROW_H + seps as f32 * 8.0 + 12.0;
    let rect = popover_rect(rt, screen, menu.anchor, 200.0, height);
    menu_frame(ui, rect, theme);

    let zh = model.settings.language.is_zh();
    let mut action: Option<u8> = None;
    let mut close = false;
    let mut y = rect.top() + 6.0;
    let mut row_index = 0usize;
    for item in &items {
        match item {
            Item::Sep => {
                ui.painter().hline(
                    (rect.left() + 8.0)..=(rect.right() - 8.0),
                    y + 3.5,
                    Stroke::new(1.0, p.border_soft),
                );
                y += 8.0;
            }
            Item::Row(en, cn, code, disabled) => {
                let row = Rect::from_min_size(
                    Pos2::new(rect.left() + 4.0, y),
                    Vec2::new(rect.width() - 8.0, 22.0),
                );
                let response = ui.interact(
                    row,
                    ui.scope_id().with(("ttab_ctx", row_index)),
                    Sense::click(),
                );
                if !*disabled && response.hovered() {
                    ui.painter()
                        .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                }
                ui.painter().text(
                    Pos2::new(row.left() + 10.0, row.center().y),
                    Align2::LEFT_CENTER,
                    if zh { *cn } else { *en },
                    FontId::proportional(12.5),
                    if *disabled { p.text3 } else { p.text },
                );
                if !*disabled && response.clicked() {
                    action = Some(*code);
                }
                y += MENU_ROW_H;
                row_index += 1;
            }
        }
    }

    if let Some(code) = action {
        // Collect the panes a close operation tears down so their cached
        // render state can be dropped afterwards.
        let settings = model.settings.clone();
        let notifier = model.notifier.clone();
        let mut notice: Option<String> = None;
        let mut focus: Option<u64> = None;
        let mut terminal_action: Option<crate::runtime::TerminalCloseAction> = None;
        if let Some(project) = model.projects.get_mut(project_idx) {
            match code {
                0 => {
                    if tab_path.as_os_str().is_empty() {
                        // Disabled row; nothing to copy.
                    } else {
                        ui.ctx().copy_text(tab_path.display().to_string());
                    }
                }
                1 | 2 => {
                    let direction = if code == 1 {
                        lazecode_core::PaneSplit::Row
                    } else {
                        lazecode_core::PaneSplit::Column
                    };
                    match project.split_terminal(terminal_id, direction, &settings, notifier) {
                        Ok(id) => focus = Some(id),
                        Err(err) => notice = Some(err),
                    }
                }
                3 => {
                    terminal_action = Some(crate::runtime::TerminalCloseAction::Pane(terminal_id));
                }
                4 => {
                    terminal_action = Some(crate::runtime::TerminalCloseAction::Tab(tab_id));
                }
                5 => {
                    terminal_action =
                        Some(crate::runtime::TerminalCloseAction::Others(terminal_id));
                }
                6 => {
                    terminal_action = Some(crate::runtime::TerminalCloseAction::All);
                }
                7 => {
                    rt.dialog = DialogState::RenameTerminal {
                        terminal_id,
                        value: title.to_string(),
                        error: None,
                    };
                }
                _ => {}
            }
        }
        if let Some(action) = terminal_action {
            rt.request_terminal_close(model, action);
        }
        if let Some(id) = focus {
            rt.set_terminal_focus(id);
        }
        if code == 0 && !tab_path.as_os_str().is_empty() {
            model.toast(
                crate::tr!(model, "Working directory copied", "已复制工作目录").to_string(),
                ToastKind::Info,
            );
        }
        if let Some(message) = notice {
            model.toast(message, ToastKind::Error);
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
pub(super) fn draw_editor_context_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    project_idx: usize,
    path_str: &str,
) {
    let zh = model.settings.language.is_zh();
    let p = theme.palette;
    let mut items = vec![
        (if zh { "剪切" } else { "Cut" }, 0),
        (if zh { "复制" } else { "Copy" }, 1),
        (if zh { "粘贴" } else { "Paste" }, 2),
        (if zh { "全选" } else { "Select All" }, 3),
        ("", u8::MAX),
        (
            if zh {
                "跳转到行…"
            } else {
                "Go to Line…"
            },
            4,
        ),
        (
            if zh {
                "切换行注释"
            } else {
                "Toggle Line Comment"
            },
            5,
        ),
        ("", u8::MAX),
        (if zh { "文件历史" } else { "File History" }, 6),
        (
            if zh {
                "本地历史…"
            } else {
                "Local History…"
            },
            10,
        ),
        (
            if zh {
                "显示 Git 追溯标注"
            } else {
                "Annotate with Git Blame"
            },
            7,
        ),
    ];
    if lazecode_core::is_json_path(std::path::Path::new(path_str)) {
        items.push(("", u8::MAX));
        items.push((if zh { "格式化 JSON" } else { "Format JSON" }, 8));
        items.push((if zh { "压缩 JSON" } else { "Minify JSON" }, 9));
    }
    let sep_h = 7.0f32;
    let height: f32 = items
        .iter()
        .map(|(_, code)| if *code == u8::MAX { sep_h } else { MENU_ROW_H })
        .sum::<f32>()
        + 8.0;
    let rect = popover_rect(rt, screen, menu.anchor, 200.0, height);
    menu_frame(ui, rect, theme);
    let mut action: Option<u8> = None;
    let mut y = rect.top() + 4.0;
    for (i, (label, code)) in items.iter().enumerate() {
        if *code == u8::MAX {
            ui.painter().hline(
                (rect.left() + 8.0)..=(rect.right() - 8.0),
                y + 3.0,
                Stroke::new(1.0, p.border_soft),
            );
            y += sep_h;
            continue;
        }
        let row = Rect::from_min_size(
            Pos2::new(rect.left() + 4.0, y),
            Vec2::new(rect.width() - 8.0, MENU_ROW_H),
        );
        if menu_row(
            ui,
            theme,
            row,
            ui.scope_id().with(("ed_ctx", i)),
            label,
            false,
            true,
        ) {
            action = Some(*code);
        }
        y += MENU_ROW_H;
    }
    let mut close = false;
    if let Some(code) = action {
        let active_tab_id = model.projects[project_idx].active_tab;
        match code {
            0 => {
                if let Some(id) = active_tab_id {
                    if let Some(tab) = model.projects[project_idx].tab_mut_by_id(id) {
                        if let lazecode_core::TabKind::File(file) = &mut tab.kind {
                            if let Some(text) = file.doc.selected_text() {
                                ui.ctx().copy_text(text);
                                file.doc.delete_selection();
                            }
                        }
                    }
                }
            }
            1 => {
                if let Some(id) = active_tab_id {
                    if let Some(tab) = model.projects[project_idx].tab_by_id(id) {
                        if let lazecode_core::TabKind::File(file) = &tab.kind {
                            if let Some(text) = file.doc.selected_text() {
                                ui.ctx().copy_text(text);
                            } else {
                                let line = file.doc.cursor_line_text();
                                ui.ctx().copy_text(line);
                            }
                        }
                    }
                }
            }
            2 => {
                if let Some(id) = active_tab_id {
                    #[cfg(target_os = "macos")]
                    let text = std::process::Command::new("pbpaste")
                        .output()
                        .ok()
                        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                        .unwrap_or_default();
                    #[cfg(not(target_os = "macos"))]
                    let text = String::new();
                    if !text.is_empty() {
                        if let Some(tab) = model.projects[project_idx].tab_mut_by_id(id) {
                            if let lazecode_core::TabKind::File(file) = &mut tab.kind {
                                file.doc.insert_text(&text);
                            }
                        }
                    }
                }
            }
            3 => {
                if let Some(id) = active_tab_id {
                    if let Some(tab) = model.projects[project_idx].tab_mut_by_id(id) {
                        if let lazecode_core::TabKind::File(file) = &mut tab.kind {
                            file.doc.select_all();
                        }
                    }
                }
            }
            4 => {
                rt.dialog = DialogState::GoToLine {
                    value: String::new(),
                    error: None,
                };
            }
            5 => {
                if let Some(id) = active_tab_id {
                    if let Some(tab) = model.projects[project_idx].tab_mut_by_id(id) {
                        if let lazecode_core::TabKind::File(file) = &mut tab.kind {
                            file.doc.toggle_comment();
                        }
                    }
                }
            }
            6 | 10 => {
                let root = model.projects[project_idx].active_root().to_path_buf();
                let rel = relative_to_root(Some(root.as_path()), path_str);
                if code == 10 {
                    rt.open_local_history(
                        model,
                        rel,
                        false,
                        crate::runtime::HistoryDialogTab::Timeline,
                    );
                } else {
                    rt.dialog = DialogState::FileHistory {
                        path: rel,
                        entries: Vec::new(),
                        selected: 0,
                        loaded: false,
                    };
                }
            }
            7 => {
                if let Some(id) = active_tab_id {
                    crate::editor::toggle_tab_blame(model, project_idx, id);
                }
            }
            8 | 9 => {
                if let Some(id) = active_tab_id {
                    crate::editor::format_json_tab(model, project_idx, id, code == 9);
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
