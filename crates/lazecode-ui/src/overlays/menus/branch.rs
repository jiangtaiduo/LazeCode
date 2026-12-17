//! Branch tree context menu and the branch/global picker.

use std::collections::HashSet;

use lazecode_core::gitref::{
    build_ref_tree, flatten_ref_tree, ref_dir_key, sort_local_branches, tag_favorite_key,
    RefTreeEntry, RefTreeNode,
};

use crate::runtime::{BranchSubmenuState, BranchSubmenuTarget};

use super::prelude::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_branch_context_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
    index: usize,
    payload: Option<&str>,
) {
    let Some((name, remote_flag)) = payload.and_then(|p| {
        let (name, kind) = p.split_once('\u{1}')?;
        Some((name.to_string(), kind.to_string()))
    }) else {
        return;
    };
    let remote = remote_flag == "remote";
    let current = model.projects[index].branch();
    let is_current = !remote && name == current;
    let selected_refs: Vec<String> = model.projects[index].ref_selection.clone();
    let is_multi = selected_refs.len() > 1;
    let items: Vec<(&str, u8)> = if is_multi {
        let mut list = Vec::new();
        if selected_refs.len() == 2 {
            list.push((
                crate::tr!(model, "Compare branches…", "比较所选两个分支…"),
                70,
            ));
            list.push((crate::tr!(model, "Show files diff…", "显示文件差异…"), 73));
        }
        list.push((crate::tr!(model, "Update selected", "更新选中项"), 72));
        list.push((
            crate::tr!(model, "Delete selected branches", "删除选中的分支"),
            71,
        ));
        list
    } else if is_current {
        vec![
            (
                crate::tr!(model, "New branch from here", "从这里新建分支"),
                1,
            ),
            (
                crate::tr!(model, "Show Diff with Working Tree", "与工作区比较差异"),
                4,
            ),
            (crate::tr!(model, "Rename branch", "重命名"), 2),
            (crate::tr!(model, "Set log filter", "设为日志过滤"), 6),
        ]
    } else if remote {
        vec![
            (crate::tr!(model, "Checkout branch", "检出分支"), 0),
            (
                crate::tr!(model, "New branch from here", "从这里新建分支"),
                1,
            ),
            (crate::tr!(model, "Compare branches…", "比较分支…"), 7),
            (
                crate::tr!(model, "Show Diff with Working Tree", "与工作区比较差异"),
                4,
            ),
            (crate::tr!(model, "Merge into current", "合并到当前分支"), 8),
            (
                crate::tr!(model, "Rebase current onto", "变基当前分支到此处"),
                9,
            ),
            (crate::tr!(model, "Set log filter", "设为日志过滤"), 6),
            (crate::tr!(model, "Delete branch", "删除分支"), 3),
        ]
    } else {
        vec![
            (crate::tr!(model, "Checkout branch", "检出分支"), 0),
            (
                crate::tr!(model, "New branch from here", "从这里新建分支"),
                1,
            ),
            (crate::tr!(model, "Rename branch", "重命名"), 2),
            (crate::tr!(model, "Delete branch", "删除分支"), 3),
            (crate::tr!(model, "Compare branches…", "比较分支…"), 7),
            (
                crate::tr!(model, "Show Diff with Working Tree", "与工作区比较差异"),
                4,
            ),
            (crate::tr!(model, "Merge into current", "合并到当前分支"), 8),
            (
                crate::tr!(model, "Rebase current onto", "变基当前分支到此处"),
                9,
            ),
            (crate::tr!(model, "Set log filter", "设为日志过滤"), 6),
        ]
    };
    let favorite_root = model.projects[index].root.clone();
    let is_fav = model.is_favorite_branch(&favorite_root, &name);
    let fav_label = if is_fav {
        crate::tr!(model, "Remove favorite", "取消收藏")
    } else {
        crate::tr!(model, "Mark favorite", "标记收藏")
    };
    // The favorite row is drawn after `items`, so include it in the frame.
    let extra_row = if is_multi { 0.0 } else { MENU_ROW_H };
    let height = items.len() as f32 * MENU_ROW_H + extra_row + 8.0;
    let rect = popover_rect(rt, screen, menu.anchor, 260.0, height);
    menu_frame(ui, rect, theme);
    // 稳定版分支右键菜单没有标题行（BranchContextMenu 无 header）。
    let mut action: Option<u8> = None;
    let mut toggle_fav = false;
    let row_start = rect.top() + 4.0;
    for (i, (label, code)) in items.iter().enumerate() {
        let row = Rect::from_min_size(
            Pos2::new(rect.left() + 4.0, row_start + i as f32 * MENU_ROW_H),
            Vec2::new(rect.width() - 8.0, MENU_ROW_H),
        );
        let danger = matches!(*code, 3 | 71);
        if menu_row(
            ui,
            theme,
            row,
            ui.scope_id().with(("bctx", i)),
            label,
            danger,
            true,
        ) {
            action = Some(*code);
        }
    }
    // favorite row last.
    if !is_multi {
        let fav_row = Rect::from_min_size(
            Pos2::new(
                rect.left() + 4.0,
                row_start + items.len() as f32 * MENU_ROW_H,
            ),
            Vec2::new(rect.width() - 8.0, MENU_ROW_H),
        );
        if menu_row(
            ui,
            theme,
            fav_row,
            ui.scope_id().with("bctx-fav"),
            fav_label,
            false,
            true,
        ) {
            toggle_fav = true;
        }
    }
    let mut close = false;
    if toggle_fav {
        model.toggle_favorite_branch(&favorite_root, &name);
        model.save_workspace();
        close = true;
    }
    if let Some(code) = action {
        match code {
            0 => model.queue(Command::CheckoutBranch(name.clone())),
            1 => {
                rt.dialog = DialogState::NewBranch {
                    value: String::new(),
                    start_point: Some(name.clone()),
                    checkout: true,
                    error: None,
                };
            }
            2 => {
                rt.dialog = DialogState::RenameBranch {
                    from: name.clone(),
                    value: name.clone(),
                    error: None,
                };
            }
            3 => {
                rt.dialog = DialogState::DeleteBranch {
                    name: name.clone(),
                    force: false,
                    remote,
                    error: None,
                };
            }
            4 => {
                model.queue(Command::OpenCompareWithLocal {
                    commit: name.clone(),
                });
            }
            6 => {
                if let Some(project) = model.projects.get_mut(index) {
                    project.log_query.branch = name.clone();
                    project.log_query.all_refs = false;
                    project.log_loading = true;
                }
                model.queue(Command::LogFilterChanged);
            }
            7 => {
                let current = model.projects[index].branch();
                crate::editor::open_compare_page(model, current, name.clone());
            }
            8 => {
                model.queue(Command::Merge {
                    ref_name: name.clone(),
                });
            }
            9 => {
                model.queue(Command::Rebase { onto: name.clone() });
            }
            70 => {
                if selected_refs.len() == 2 {
                    crate::editor::open_compare_page(
                        model,
                        selected_refs[0].clone(),
                        selected_refs[1].clone(),
                    );
                }
            }
            72 => {
                model.queue(Command::UpdateBranches(selected_refs));
            }
            73 => {
                if selected_refs.len() == 2 {
                    model.queue(Command::CompareOpen {
                        from: selected_refs[0].clone(),
                        to: selected_refs[1].clone(),
                    });
                    model.ui.sidebar_view = lazecode_core::SidebarView::Compare;
                }
            }
            71 => {
                rt.dialog = DialogState::ConfirmDeleteBranches {
                    names: selected_refs,
                    force: false,
                };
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

#[derive(Clone, Copy)]
struct BranchMenuAction {
    id: u8,
    label: &'static str,
    label_zh: &'static str,
    icon: Icon,
    icon_accent: bool,
    shortcut: &'static str,
    keybind: Option<crate::keybindings::Action>,
    show_unfiltered: bool,
}

const BRANCH_TOP_ACTIONS: &[BranchMenuAction] = &[
    BranchMenuAction {
        id: 1,
        label: "Update Project...",
        label_zh: "更新项目...",
        icon: Icon::ArrowDown,
        icon_accent: true,
        shortcut: "",
        keybind: None,
        show_unfiltered: true,
    },
    BranchMenuAction {
        id: 2,
        label: "Commit...",
        label_zh: "提交...",
        icon: Icon::Commit,
        icon_accent: false,
        shortcut: "⌘K",
        keybind: Some(crate::keybindings::Action::OpenCommit),
        show_unfiltered: true,
    },
    BranchMenuAction {
        id: 3,
        label: "Push...",
        label_zh: "推送...",
        icon: Icon::ArrowUp,
        icon_accent: false,
        shortcut: "",
        keybind: None,
        show_unfiltered: true,
    },
    BranchMenuAction {
        id: 4,
        label: "New Branch...",
        label_zh: "新建分支...",
        icon: Icon::Plus,
        icon_accent: false,
        shortcut: "",
        keybind: None,
        show_unfiltered: true,
    },
    BranchMenuAction {
        id: 5,
        label: "Checkout Tag or Revision...",
        label_zh: "检出标签或修订...",
        icon: Icon::Tag,
        icon_accent: false,
        shortcut: "",
        keybind: None,
        show_unfiltered: false,
    },
];

fn sort_ref_tree(
    node: &mut RefTreeNode,
    current_branch: &str,
    is_local: bool,
    favorites: &HashSet<String>,
) {
    fn entry_priority(
        entry: &RefTreeEntry,
        current_branch: &str,
        is_local: bool,
        favorites: &HashSet<String>,
    ) -> u8 {
        match entry {
            RefTreeEntry::Ref(branch) => {
                if is_local && !branch.remote && branch.name == current_branch {
                    0
                } else if favorites.contains(&branch.name) {
                    1
                } else {
                    3
                }
            }
            RefTreeEntry::Dir(_) => 2,
            RefTreeEntry::Tag { .. } => 3,
        }
    }
    fn entry_name(entry: &RefTreeEntry) -> &str {
        match entry {
            RefTreeEntry::Dir(dir) => &dir.name,
            RefTreeEntry::Ref(branch) => &branch.name,
            RefTreeEntry::Tag { name, .. } => name,
        }
    }
    node.entries.sort_by(|a, b| {
        entry_priority(a, current_branch, is_local, favorites)
            .cmp(&entry_priority(b, current_branch, is_local, favorites))
            .then_with(|| entry_name(a).cmp(entry_name(b)))
    });
    for entry in &mut node.entries {
        if let RefTreeEntry::Dir(dir) = entry {
            sort_ref_tree(dir, current_branch, is_local, favorites);
        }
    }
}

fn action_shortcut_label(model: &AppModel, action: &BranchMenuAction) -> String {
    match action.keybind {
        Some(kb) => crate::keybindings::resolved(model, kb)
            .map(|binding| crate::keybindings::binding_display(Some(binding)))
            .unwrap_or_default(),
        None => action.shortcut.to_string(),
    }
}

fn execute_top_action(
    model: &mut AppModel,
    rt: &mut UiRuntime,
    action_id: u8,
    current_branch: &str,
    default_remote: &str,
) {
    match action_id {
        1 => {
            rt.dialog = DialogState::Pull {
                mode: lazecode_git::PullMode::Merge,
                status: None,
            };
        }
        2 => {
            model.ui.sidebar_view = lazecode_core::SidebarView::Git;
            model.ui.sidebar_visible = true;
            rt.commit_tab = crate::runtime::CommitTab::Commit;
        }
        3 => {
            if let Some(project) = model.active_project() {
                rt.dialog = push_dialog_state(
                    project,
                    default_remote.to_string(),
                    current_branch.to_string(),
                );
            }
        }
        4 => {
            rt.dialog = DialogState::NewBranch {
                value: String::new(),
                start_point: None,
                checkout: true,
                error: None,
            };
        }
        5 => {
            rt.dialog = DialogState::CheckoutRevision {
                value: String::new(),
                error: None,
            };
        }
        _ => {}
    }
}

#[derive(Clone)]
enum BranchNavEntry {
    Action(u8),
    Dir {
        key: String,
        dir_key: String,
        expanded: bool,
    },
    Ref {
        key: String,
        name: String,
        target: BranchSubmenuTarget,
        is_current: bool,
        tracking: Option<String>,
        source_section: &'static str,
        anchor: Rect,
    },
}

impl BranchNavEntry {
    fn key(&self) -> String {
        match self {
            Self::Action(id) => format!("act:{id}"),
            Self::Dir { key, .. } | Self::Ref { key, .. } => key.clone(),
        }
    }
}

enum SubItem {
    Row(&'static str, &'static str, u8, bool, &'static str, bool),
    Sep,
}

fn build_submenu_items(
    sub: &BranchSubmenuState,
    default_remote: &str,
    has_remotes: bool,
) -> Vec<SubItem> {
    if sub.is_tag() {
        vec![
            SubItem::Row("Checkout", "检出", 30, false, "", true),
            SubItem::Sep,
            SubItem::Row(
                "Show Diff with Working Tree",
                "与工作区比较差异",
                2,
                false,
                "",
                true,
            ),
            SubItem::Sep,
            SubItem::Row("Merge into current", "合并到当前分支", 14, false, "", true),
            SubItem::Sep,
            SubItem::Row("Push to", "推送到", 31, false, "", has_remotes),
            SubItem::Sep,
            SubItem::Row("Delete", "删除", 32, true, "", true),
        ]
    } else if sub.is_current {
        vec![
            SubItem::Row("New Branch from", "基于此新建分支", 1, false, "", true),
            SubItem::Row(
                "Show Diff with Working Tree",
                "与工作区比较差异",
                2,
                false,
                "",
                true,
            ),
            SubItem::Sep,
            SubItem::Row("Update", "更新", 3, false, "", true),
            SubItem::Row(
                "Push...",
                "推送...",
                4,
                false,
                "",
                has_remotes || !default_remote.is_empty(),
            ),
            SubItem::Sep,
            SubItem::Row("Rename...", "重命名...", 5, false, "F2", true),
        ]
    } else if sub.is_remote() {
        vec![
            SubItem::Row("Checkout", "检出", 10, false, "", true),
            SubItem::Row("New Branch from", "基于此新建分支", 1, false, "", true),
            SubItem::Row(
                "Checkout and Rebase onto",
                "检出并变基到",
                11,
                false,
                "",
                true,
            ),
            SubItem::Sep,
            SubItem::Row(
                "Compare with Current",
                "与当前分支比较",
                12,
                false,
                "",
                true,
            ),
            SubItem::Row(
                "Show Diff with Working Tree",
                "与工作区比较差异",
                2,
                false,
                "",
                true,
            ),
            SubItem::Sep,
            SubItem::Row("Rebase onto", "变基到当前分支", 13, false, "", true),
            SubItem::Row("Merge into current", "合并到当前分支", 14, false, "", true),
            SubItem::Sep,
            SubItem::Row(
                "Pull into current Using Rebase",
                "使用变基拉取到当前分支",
                15,
                false,
                "",
                true,
            ),
            SubItem::Row(
                "Pull into current Using Merge",
                "使用合并拉取到当前分支",
                16,
                false,
                "",
                true,
            ),
            SubItem::Sep,
            SubItem::Row("Delete", "删除", 20, true, "", true),
        ]
    } else {
        vec![
            SubItem::Row("Checkout", "检出", 10, false, "", true),
            SubItem::Row("New Branch from", "基于此新建分支", 1, false, "", true),
            SubItem::Row(
                "Checkout and Rebase onto",
                "检出并变基到",
                11,
                false,
                "",
                true,
            ),
            SubItem::Sep,
            SubItem::Row(
                "Compare with Current",
                "与当前分支比较",
                12,
                false,
                "",
                true,
            ),
            SubItem::Row(
                "Show Diff with Working Tree",
                "与工作区比较差异",
                2,
                false,
                "",
                true,
            ),
            SubItem::Sep,
            SubItem::Row("Rebase onto", "变基到当前分支", 13, false, "", true),
            SubItem::Row("Merge into current", "合并到当前分支", 14, false, "", true),
            SubItem::Sep,
            SubItem::Row("Update", "更新", 3, false, "", true),
            SubItem::Row("Push...", "推送...", 4, false, "", true),
            SubItem::Sep,
            SubItem::Row("Rename...", "重命名...", 5, false, "F2", true),
            SubItem::Row("Delete", "删除", 20, true, "", true),
        ]
    }
}

fn submenu_rect_for(
    sub: &BranchSubmenuState,
    main_rect: Rect,
    screen: Rect,
    items: &[SubItem],
) -> Rect {
    let sub_w =
        if sub.is_tag() { 268.0f32 } else { 340.0f32 }.min((screen.width() - 16.0).max(220.0));
    let sub_h = items
        .iter()
        .map(|it| match it {
            SubItem::Row(..) => 24.0,
            SubItem::Sep => 9.0,
        })
        .sum::<f32>()
        + 12.0;

    let sub_x = if main_rect.right() + 4.0 + sub_w <= screen.right() - 4.0 {
        main_rect.right() + 4.0
    } else {
        (main_rect.left() - sub_w - 4.0).max(screen.left() + 4.0)
    };
    let sub_y = sub.anchor.top().clamp(
        screen.top() + 8.0,
        (screen.bottom() - sub_h - 8.0).max(screen.top() + 8.0),
    );
    Rect::from_min_size(Pos2::new(sub_x, sub_y), Vec2::new(sub_w, sub_h))
}

fn remote_for_branch(tracking: Option<&str>, default_remote: &str) -> String {
    tracking
        .and_then(|tr| tr.split('/').next())
        .filter(|r| !r.is_empty())
        .unwrap_or(default_remote)
        .to_string()
}

fn execute_submenu_action(
    model: &mut AppModel,
    rt: &mut UiRuntime,
    sub: &BranchSubmenuState,
    code: u8,
    current_branch: &str,
    default_remote: &str,
) {
    let bname = &sub.branch_name;
    match code {
        1 => {
            rt.dialog = DialogState::NewBranch {
                value: String::new(),
                start_point: Some(bname.clone()),
                checkout: true,
                error: None,
            };
        }
        2 => {
            model.queue(Command::OpenCompareWithLocal {
                commit: bname.clone(),
            });
        }
        3 => {
            if sub.is_current {
                rt.dialog = DialogState::Pull {
                    mode: lazecode_git::PullMode::Merge,
                    status: None,
                };
            } else {
                model.queue(Command::UpdateBranches(vec![bname.clone()]));
            }
        }
        4 => {
            if let Some(project) = model.active_project() {
                let remote = remote_for_branch(sub.tracking.as_deref(), default_remote);
                rt.dialog = push_dialog_state(project, remote, bname.clone());
            }
        }
        5 => {
            rt.dialog = DialogState::RenameBranch {
                from: bname.clone(),
                value: bname.clone(),
                error: None,
            };
        }
        10 => model.queue(Command::CheckoutBranch(bname.clone())),
        11 => model.queue(Command::CheckoutAndRebase {
            branch: bname.clone(),
            onto: current_branch.to_string(),
        }),
        12 => crate::editor::open_compare_page(model, current_branch.to_string(), bname.clone()),
        13 => model.queue(Command::Rebase {
            onto: bname.clone(),
        }),
        14 => model.queue(Command::Merge {
            ref_name: bname.clone(),
        }),
        15 => {
            model.queue(Command::PullBranch {
                remote_branch: bname.clone(),
                mode: lazecode_git::PullMode::Rebase,
            });
        }
        16 => {
            model.queue(Command::PullBranch {
                remote_branch: bname.clone(),
                mode: lazecode_git::PullMode::Merge,
            });
        }
        20 => {
            rt.dialog = DialogState::DeleteBranch {
                name: bname.clone(),
                force: false,
                remote: sub.is_remote(),
                error: None,
            };
        }
        30 => model.queue(Command::CheckoutRevision(bname.clone())),
        31 => model.queue(Command::PushTag {
            remote: default_remote.to_string(),
            tag: bname.clone(),
        }),
        32 => model.queue(Command::DeleteTag(bname.clone())),
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_branch_menu(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    menu: MenuState,
) {
    let p = theme.palette;
    let Some(index) = model.active_project else {
        return;
    };
    let current_branch = model.projects[index].branch();
    let favorite_root = model.projects[index].root.clone();
    let mut query = model.projects[index].branch_query.clone();
    let query_lower = query.trim().to_lowercase();
    let has_filter = !query_lower.is_empty();
    let has_remotes = !model.projects[index].remotes.is_empty();
    let default_remote = model.projects[index]
        .remotes
        .iter()
        .find(|r| r.name == "origin")
        .or_else(|| model.projects[index].remotes.first())
        .map(|r| r.name.clone())
        .unwrap_or_else(|| "origin".to_string());

    let favorites_for_root: HashSet<String> = {
        let prefix = format!("{}\u{1}", favorite_root.to_string_lossy());
        model
            .favorite_branches
            .iter()
            .filter_map(|entry| entry.strip_prefix(&prefix).map(str::to_string))
            .collect()
    };

    let all_branches = model.projects[index].branches.clone();
    let all_tags = model.projects[index].tags.clone();
    let expanded_dirs = model.projects[index].ref_dirs_expanded.clone();

    let mut local_branches: Vec<lazecode_git::BranchInfo> = all_branches
        .iter()
        .filter(|b| {
            !b.remote && (query_lower.is_empty() || b.name.to_lowercase().contains(&query_lower))
        })
        .cloned()
        .collect();
    sort_local_branches(&mut local_branches, &current_branch, &favorites_for_root);

    let mut remote_branches: Vec<lazecode_git::BranchInfo> = all_branches
        .iter()
        .filter(|b| {
            b.remote && (query_lower.is_empty() || b.name.to_lowercase().contains(&query_lower))
        })
        .cloned()
        .collect();
    remote_branches.sort_by(|a, b| {
        favorites_for_root
            .contains(&b.name)
            .cmp(&favorites_for_root.contains(&a.name))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut filtered_tags: Vec<String> = all_tags
        .iter()
        .filter(|t| query_lower.is_empty() || t.to_lowercase().contains(&query_lower))
        .cloned()
        .collect();
    filtered_tags.sort_by(|a, b| {
        favorites_for_root
            .contains(&tag_favorite_key(b))
            .cmp(&favorites_for_root.contains(&tag_favorite_key(a)))
    });

    let recent_branches: Vec<lazecode_git::BranchInfo> = {
        let mut list = Vec::new();
        if let Some(cur) = local_branches
            .iter()
            .find(|b| !b.remote && b.name == current_branch)
        {
            list.push(cur.clone());
        }
        for b in &local_branches {
            if b.name != current_branch && list.len() < 4 {
                list.push(b.clone());
            }
        }
        list
    };

    let local_flat = if has_filter {
        Vec::new()
    } else {
        let mut tree = build_ref_tree(&local_branches);
        sort_ref_tree(&mut tree, &current_branch, true, &favorites_for_root);
        flatten_ref_tree(&tree, &expanded_dirs)
    };
    let remote_flat = if has_filter {
        Vec::new()
    } else {
        let mut tree = build_ref_tree(&remote_branches);
        sort_ref_tree(&mut tree, &current_branch, false, &favorites_for_root);
        flatten_ref_tree(&tree, &expanded_dirs)
    };

    let filtered_actions: Vec<&BranchMenuAction> = if has_filter {
        BRANCH_TOP_ACTIONS
            .iter()
            .filter(|act| {
                act.label.to_lowercase().contains(&query_lower)
                    || act.label_zh.to_lowercase().contains(&query_lower)
            })
            .collect()
    } else {
        Vec::new()
    };

    // 下拉菜单最大高度为app窗口高度的80%，内容未超限时用内容撑起高度
    let top_h = if has_filter { 42.0 } else { 148.0 };
    let mut sections_h = 0.0f32;
    if !filtered_actions.is_empty() {
        sections_h += filtered_actions.len() as f32 * 24.0 + 8.0;
    }
    if !has_filter && !recent_branches.is_empty() {
        sections_h += 22.0;
        if !rt.branch_sections_collapsed.contains("recent") {
            sections_h += recent_branches.len() as f32 * 26.0 + 4.0;
        }
    }
    let local_row_count = if has_filter {
        local_branches.len()
    } else {
        local_flat.len()
    };
    if local_row_count > 0 {
        sections_h += 22.0;
        if has_filter || !rt.branch_sections_collapsed.contains("local") {
            sections_h += local_row_count as f32 * 26.0 + 4.0;
        }
    }
    let remote_row_count = if has_filter {
        remote_branches.len()
    } else {
        remote_flat.len()
    };
    if remote_row_count > 0 {
        sections_h += 22.0;
        if has_filter || !rt.branch_sections_collapsed.contains("remote") {
            sections_h += remote_row_count as f32 * 26.0 + 4.0;
        }
    }
    if !filtered_tags.is_empty() {
        sections_h += 22.0;
        if has_filter || !rt.branch_sections_collapsed.contains("tags") {
            sections_h += filtered_tags.len() as f32 * 26.0 + 4.0;
        }
    }
    let max_height = (screen.height() * 0.8).max(180.0);
    let needed_height = top_h + sections_h + 16.0;
    let height = needed_height.clamp(140.0, max_height);
    let rect = popover_rect(rt, screen, menu.anchor, 330.0, height);
    menu_frame(ui, rect, theme);

    let current_pointer = ui.input(|i| i.pointer.hover_pos());

    let mut close = false;

    // 1. Search Bar Header
    let input_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 10.0, rect.top() + 8.0),
        Vec2::new(rect.width() - 20.0, 28.0),
    );
    let input_r = theme.style.control_radius.min(6);
    ui.painter().rect_filled(
        input_rect,
        egui::CornerRadius::same(input_r),
        p.surface_sunken,
    );

    paint_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(input_rect.left() + 14.0, input_rect.center().y),
            Vec2::splat(12.0),
        ),
        Icon::Search,
        p.text3,
    );

    let gear_rect = Rect::from_center_size(
        Pos2::new(input_rect.right() - 14.0, input_rect.center().y),
        Vec2::splat(18.0),
    );
    let gear_resp = ui.interact(
        gear_rect,
        ui.scope_id().with("branch-menu-gear"),
        Sense::click(),
    );
    if gear_resp.hovered() {
        ui.painter()
            .rect_filled(gear_rect, egui::CornerRadius::same(input_r.min(4)), p.hover);
    }
    paint_icon(
        ui.painter(),
        gear_rect.shrink(3.0),
        Icon::Settings,
        if gear_resp.hovered() { p.text } else { p.text3 },
    );
    if gear_resp.clicked() {
        rt.settings_open = true;
        close = true;
    }

    let text_rect = Rect::from_min_max(
        Pos2::new(input_rect.left() + 26.0, input_rect.top() + 2.0),
        Pos2::new(input_rect.right() - 26.0, input_rect.bottom() - 2.0),
    );
    let query_resp = ui.put(
        text_rect,
        TextEdit::singleline(&mut query)
            .frame(egui::Frame::NONE)
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(crate::tr!(
                model,
                "Search for branches and actions",
                "过滤分支与操作"
            ))
            .font(FontId::proportional(12.0)),
    );
    if rt.branch_menu_focus_input {
        query_resp.request_focus();
        rt.branch_menu_focus_input = false;
    }
    ui.painter().rect_stroke(
        input_rect,
        egui::CornerRadius::same(input_r),
        Stroke::new(
            1.0,
            if query_resp.has_focus() {
                p.accent_line
            } else {
                p.border
            },
        ),
        StrokeKind::Inside,
    );
    if query_resp.changed() {
        model.projects[index].branch_query = query.clone();
        rt.branch_submenu = None;
        rt.branch_menu_selected = None;
    }
    let mut cur_y = input_rect.bottom() + 6.0;

    // 2. Top Action Rows (when filter is empty)
    if !has_filter {
        for act in BRANCH_TOP_ACTIONS.iter().filter(|a| a.show_unfiltered) {
            let row = Rect::from_min_size(
                Pos2::new(rect.left() + 6.0, cur_y),
                Vec2::new(rect.width() - 12.0, 24.0),
            );
            let resp = ui.interact(row, ui.scope_id().with(("top-act", act.id)), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(
                    row,
                    egui::CornerRadius::same(theme.style.control_radius.min(6)),
                    p.hover,
                );
            }
            paint_icon(
                ui.painter(),
                Rect::from_center_size(
                    Pos2::new(row.left() + 14.0, row.center().y),
                    Vec2::splat(13.0),
                ),
                act.icon,
                if act.icon_accent { p.accent } else { p.text2 },
            );
            ui.painter().text(
                Pos2::new(row.left() + 28.0, row.center().y),
                Align2::LEFT_CENTER,
                crate::tr!(model, act.label, act.label_zh),
                FontId::proportional(12.5),
                p.text,
            );
            let shortcut = action_shortcut_label(model, act);
            if !shortcut.is_empty() {
                ui.painter().text(
                    Pos2::new(row.right() - 8.0, row.center().y),
                    Align2::RIGHT_CENTER,
                    shortcut,
                    FontId::proportional(11.0),
                    p.text3,
                );
            }
            if resp.clicked() {
                execute_top_action(model, rt, act.id, &current_branch, &default_remote);
                close = true;
            }
            cur_y += 24.0;
        }

        ui.painter().line_segment(
            [
                Pos2::new(rect.left() + 6.0, cur_y + 3.0),
                Pos2::new(rect.right() - 6.0, cur_y + 3.0),
            ],
            Stroke::new(1.0, p.border_soft),
        );
        cur_y += 8.0;
    }

    // 3. Scrollable Sections (Filtered Actions, Recent, Local, Remote, Tags)
    let scroll_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 6.0, cur_y),
        Pos2::new(rect.right() - 6.0, rect.bottom() - 6.0),
    );

    struct BranchScrollState<'a> {
        theme: &'a Theme,
        has_filter: bool,
        favorites: &'a HashSet<String>,
        expanded_dirs: &'a HashSet<String>,
        collapsed_sections: &'a HashSet<String>,
        active_sub: Option<&'a BranchSubmenuState>,
        active_selected: Option<&'a str>,
        next_submenu: Option<BranchSubmenuState>,
        clear_submenu: bool,
        next_selected: Option<String>,
        toggle_section: Option<&'static str>,
        toggle_fav: Option<String>,
        toggle_dir: Option<String>,
        clicked_top_action: Option<u8>,
        nav_entries: Vec<BranchNavEntry>,
    }

    fn draw_scroll_header(
        ui: &mut Ui,
        state: &mut BranchScrollState<'_>,
        title: &str,
        sec_key: &'static str,
    ) -> bool {
        let p = state.theme.palette;
        let is_collapsed = !state.has_filter && state.collapsed_sections.contains(sec_key);
        let (hdr_rect, hdr_resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::click());
        if hdr_resp.hovered() {
            ui.painter()
                .rect_filled(hdr_rect, egui::CornerRadius::same(3), p.hover);
        }
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(hdr_rect.left() + 6.0, hdr_rect.center().y),
                Vec2::splat(9.0),
            ),
            if is_collapsed {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            p.text3,
        );
        ui.painter().text(
            Pos2::new(hdr_rect.left() + 16.0, hdr_rect.center().y),
            Align2::LEFT_CENTER,
            title,
            FontId::proportional(11.0),
            p.text3,
        );
        if hdr_resp.clicked() {
            state.toggle_section = Some(sec_key);
            state.clear_submenu = true;
        }
        is_collapsed
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_scroll_ref_row(
        ui: &mut Ui,
        state: &mut BranchScrollState<'_>,
        sec_key: &'static str,
        row_key: String,
        display_label: &str,
        full_name: &str,
        fav_key: String,
        depth: usize,
        target: BranchSubmenuTarget,
        is_current: bool,
        tracking: Option<&str>,
        ahead: usize,
        behind: usize,
    ) {
        let p = state.theme.palette;
        let is_tag = target == BranchSubmenuTarget::Tag;
        let is_remote = target == BranchSubmenuTarget::RemoteBranch;
        let (row_rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::hover());
        let row_screen = Rect::from_min_size(row_rect.min, row_rect.size());
        let submenu_matches = state.active_sub.is_some_and(|s| {
            s.branch_name == full_name && s.target == target && s.source_section == sec_key
        });
        let is_selected = submenu_matches || state.active_selected == Some(row_key.as_str());

        let indent = depth as f32 * 14.0;
        let star_rect = Rect::from_center_size(
            Pos2::new(row_rect.left() + 10.0 + indent, row_rect.center().y),
            Vec2::splat(18.0),
        );
        let star_hit_rect = Rect::from_min_max(
            Pos2::new(row_rect.left() + indent, row_rect.top()),
            Pos2::new(
                (row_rect.left() + 21.0 + indent).min(row_rect.right()),
                row_rect.bottom(),
            ),
        );
        let body_hit_rect = Rect::from_min_max(
            Pos2::new(star_hit_rect.right(), row_rect.top()),
            row_rect.max,
        );
        let star_resp = ui.interact(
            star_hit_rect,
            ui.scope_id().with(("bmenu-star", &row_key)),
            Sense::click(),
        );
        let resp = ui.interact(
            body_hit_rect,
            ui.scope_id().with(("bmenu-row", &row_key)),
            Sense::click(),
        );
        let row_hovered = resp.hovered() || star_resp.hovered();

        if is_selected {
            ui.painter()
                .rect_filled(row_rect, egui::CornerRadius::same(4), p.jb_accent);
        } else if row_hovered {
            ui.painter()
                .rect_filled(row_rect, egui::CornerRadius::same(4), p.hover);
        }

        let is_fav = state.favorites.contains(&fav_key);
        let (icon, icon_color) = if is_fav {
            (Icon::Star, p.amber)
        } else if is_selected || row_hovered {
            (Icon::StarOutline, p.amber)
        } else if is_tag {
            (Icon::Tag, p.text3)
        } else if is_current {
            (Icon::Tag, p.amber)
        } else {
            (Icon::Branch, if is_remote { p.text3 } else { p.text2 })
        };
        paint_icon(
            ui.painter(),
            Rect::from_center_size(star_rect.center(), Vec2::splat(12.0)),
            icon,
            icon_color,
        );

        let name_x = row_rect.left() + 22.0 + indent;
        let mut end_x = row_rect.right() - 18.0;

        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(row_rect.right() - 8.0, row_rect.center().y),
                Vec2::splat(10.0),
            ),
            Icon::ChevronRight,
            if is_selected {
                p.accent_on_fill.gamma_multiply(0.9)
            } else {
                p.text3
            },
        );

        if let Some(tr) = tracking {
            let tr_color = if is_selected {
                p.accent_on_fill.gamma_multiply(0.85)
            } else {
                p.text3
            };
            let tr_font = FontId::proportional(11.0);
            let tr_w = ui
                .painter()
                .layout_no_wrap(tr.to_string(), tr_font.clone(), tr_color)
                .size()
                .x;
            end_x -= tr_w + 6.0;
            ui.painter().text(
                Pos2::new(end_x, row_rect.center().y),
                Align2::LEFT_CENTER,
                tr,
                tr_font,
                tr_color,
            );
        }

        if behind > 0 {
            let badge_text = format!("↙{behind}");
            let badge_color = if is_selected {
                p.accent_on_fill
            } else {
                p.orange
            };
            let badge_font = FontId::proportional(11.0);
            let badge_w = ui
                .painter()
                .layout_no_wrap(badge_text.clone(), badge_font.clone(), badge_color)
                .size()
                .x;
            end_x -= badge_w + 5.0;
            ui.painter().text(
                Pos2::new(end_x, row_rect.center().y),
                Align2::LEFT_CENTER,
                badge_text,
                badge_font,
                badge_color,
            );
        }

        if ahead > 0 {
            let badge_text = format!("↗{ahead}");
            let badge_color = if is_selected {
                p.accent_on_fill
            } else {
                p.green
            };
            let badge_font = FontId::proportional(11.0);
            let badge_w = ui
                .painter()
                .layout_no_wrap(badge_text.clone(), badge_font.clone(), badge_color)
                .size()
                .x;
            end_x -= badge_w + 5.0;
            ui.painter().text(
                Pos2::new(end_x, row_rect.center().y),
                Align2::LEFT_CENTER,
                badge_text,
                badge_font,
                badge_color,
            );
        }

        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(name_x, row_rect.top()),
                Pos2::new(end_x.max(name_x + 10.0), row_rect.bottom()),
            ),
            display_label,
            FontId::proportional(12.5),
            if is_selected {
                p.accent_on_fill
            } else if is_remote {
                p.text2
            } else {
                p.text
            },
            Align2::LEFT_CENTER,
        );

        if star_resp.clicked() {
            state.toggle_fav = Some(fav_key);
        } else if resp.clicked() && submenu_matches {
            state.next_selected = Some(row_key.clone());
            state.clear_submenu = true;
        } else if resp.clicked() || resp.secondary_clicked() {
            state.next_selected = Some(row_key.clone());
            state.next_submenu = Some(BranchSubmenuState {
                branch_name: full_name.to_string(),
                target,
                is_current,
                tracking: tracking.map(str::to_string),
                source_section: sec_key,
                anchor: row_screen,
                selected_row: 0,
            });
        }

        state.nav_entries.push(BranchNavEntry::Ref {
            key: row_key,
            name: full_name.to_string(),
            target,
            is_current,
            tracking: tracking.map(str::to_string),
            source_section: sec_key,
            anchor: row_screen,
        });
    }

    fn draw_scroll_dir(
        ui: &mut Ui,
        state: &mut BranchScrollState<'_>,
        sec_key: &'static str,
        label: &str,
        path: &str,
        depth: usize,
    ) {
        let p = state.theme.palette;
        let dir_key = ref_dir_key(path);
        let row_key = format!("dir:{sec_key}:{path}");
        let expanded = state.expanded_dirs.contains(&dir_key);
        let (row_rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
        let is_selected = state.active_selected == Some(row_key.as_str());
        if is_selected {
            ui.painter()
                .rect_filled(row_rect, egui::CornerRadius::same(4), p.jb_accent);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(row_rect, egui::CornerRadius::same(4), p.hover);
        }
        let indent = depth as f32 * 14.0;
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(row_rect.left() + 8.0 + indent, row_rect.center().y),
                Vec2::splat(10.0),
            ),
            if expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            if is_selected {
                p.accent_on_fill
            } else {
                p.text3
            },
        );
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(row_rect.left() + 21.0 + indent, row_rect.center().y),
                Vec2::splat(12.5),
            ),
            Icon::Folder,
            if is_selected {
                p.accent_on_fill
            } else {
                p.text3
            },
        );
        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(row_rect.left() + 32.0 + indent, row_rect.top()),
                Pos2::new(row_rect.right() - 8.0, row_rect.bottom()),
            ),
            label,
            FontId::proportional(12.5),
            if is_selected {
                p.accent_on_fill
            } else {
                p.text2
            },
            Align2::LEFT_CENTER,
        );
        if resp.clicked() {
            state.next_selected = Some(row_key.clone());
            state.toggle_dir = Some(dir_key.clone());
        }
        state.nav_entries.push(BranchNavEntry::Dir {
            key: row_key,
            dir_key,
            expanded,
        });
    }

    let mut scroll_state = BranchScrollState {
        theme,
        has_filter,
        favorites: &favorites_for_root,
        expanded_dirs: &expanded_dirs,
        collapsed_sections: &rt.branch_sections_collapsed,
        active_sub: rt.branch_submenu.as_ref(),
        active_selected: rt.branch_menu_selected.as_deref(),
        next_submenu: None,
        clear_submenu: false,
        next_selected: None,
        toggle_section: None,
        toggle_fav: None,
        toggle_dir: None,
        clicked_top_action: None,
        nav_entries: Vec::new(),
    };

    crate::app_ui::region(ui, scroll_rect, "branch-menu-sections", |ui| {
        egui::ScrollArea::vertical()
            .id_salt("branch-menu-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if !filtered_actions.is_empty() {
                    for act in &filtered_actions {
                        let nav_key = format!("act:{}", act.id);
                        let (row, resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 24.0),
                            Sense::click(),
                        );
                        let is_sel = scroll_state.active_selected == Some(nav_key.as_str());
                        if is_sel {
                            ui.painter()
                                .rect_filled(row, egui::CornerRadius::same(4), p.jb_accent);
                        } else if resp.hovered() {
                            ui.painter()
                                .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                        }
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.left() + 12.0, row.center().y),
                                Vec2::splat(12.5),
                            ),
                            act.icon,
                            if is_sel {
                                p.accent_on_fill
                            } else if act.icon_accent {
                                p.accent
                            } else {
                                p.text2
                            },
                        );
                        ui.painter().text(
                            Pos2::new(row.left() + 26.0, row.center().y),
                            Align2::LEFT_CENTER,
                            crate::tr!(model, act.label, act.label_zh),
                            FontId::proportional(12.5),
                            if is_sel { p.accent_on_fill } else { p.text },
                        );
                        let shortcut = action_shortcut_label(model, act);
                        if !shortcut.is_empty() {
                            ui.painter().text(
                                Pos2::new(row.right() - 8.0, row.center().y),
                                Align2::RIGHT_CENTER,
                                shortcut,
                                FontId::proportional(11.0),
                                if is_sel {
                                    p.accent_on_fill.gamma_multiply(0.85)
                                } else {
                                    p.text3
                                },
                            );
                        }
                        if resp.clicked() {
                            scroll_state.clicked_top_action = Some(act.id);
                        }
                        scroll_state
                            .nav_entries
                            .push(BranchNavEntry::Action(act.id));
                    }
                    ui.add_space(4.0);
                    let (sep_rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 4.0), Sense::hover());
                    ui.painter().line_segment(
                        [
                            Pos2::new(sep_rect.left(), sep_rect.center().y),
                            Pos2::new(sep_rect.right(), sep_rect.center().y),
                        ],
                        Stroke::new(1.0, p.border_soft),
                    );
                }

                if !has_filter
                    && !recent_branches.is_empty()
                    && !draw_scroll_header(
                        ui,
                        &mut scroll_state,
                        crate::tr!(model, "Recent", "最近"),
                        "recent",
                    )
                {
                    for b in &recent_branches {
                        let is_curr = !b.remote && b.name == current_branch;
                        let target = if b.remote {
                            BranchSubmenuTarget::RemoteBranch
                        } else {
                            BranchSubmenuTarget::LocalBranch
                        };
                        draw_scroll_ref_row(
                            ui,
                            &mut scroll_state,
                            "recent",
                            format!("branch:recent:{}", b.name),
                            &b.name,
                            &b.name,
                            b.name.clone(),
                            0,
                            target,
                            is_curr,
                            b.tracking.as_deref(),
                            b.ahead,
                            b.behind,
                        );
                    }
                    ui.add_space(4.0);
                }

                if local_row_count > 0
                    && !draw_scroll_header(
                        ui,
                        &mut scroll_state,
                        crate::tr!(model, "Local", "本地"),
                        "local",
                    )
                {
                    if has_filter {
                        for b in &local_branches {
                            let is_curr = !b.remote && b.name == current_branch;
                            draw_scroll_ref_row(
                                ui,
                                &mut scroll_state,
                                "local",
                                format!("branch:local:{}", b.name),
                                &b.name,
                                &b.name,
                                b.name.clone(),
                                0,
                                BranchSubmenuTarget::LocalBranch,
                                is_curr,
                                b.tracking.as_deref(),
                                b.ahead,
                                b.behind,
                            );
                        }
                    } else {
                        for row_ref in &local_flat {
                            if row_ref.dir {
                                draw_scroll_dir(
                                    ui,
                                    &mut scroll_state,
                                    "local",
                                    &row_ref.label,
                                    &row_ref.path,
                                    row_ref.depth,
                                );
                            } else if let Some(b) = row_ref.branch.as_ref() {
                                let is_curr = !b.remote && b.name == current_branch;
                                draw_scroll_ref_row(
                                    ui,
                                    &mut scroll_state,
                                    "local",
                                    format!("branch:local:{}", b.name),
                                    &row_ref.label,
                                    &b.name,
                                    b.name.clone(),
                                    row_ref.depth,
                                    BranchSubmenuTarget::LocalBranch,
                                    is_curr,
                                    b.tracking.as_deref(),
                                    b.ahead,
                                    b.behind,
                                );
                            }
                        }
                    }
                    ui.add_space(4.0);
                }

                if remote_row_count > 0
                    && !draw_scroll_header(
                        ui,
                        &mut scroll_state,
                        crate::tr!(model, "Remote", "远程"),
                        "remote",
                    )
                {
                    if has_filter {
                        for b in &remote_branches {
                            draw_scroll_ref_row(
                                ui,
                                &mut scroll_state,
                                "remote",
                                format!("branch:remote:{}", b.name),
                                &b.name,
                                &b.name,
                                b.name.clone(),
                                0,
                                BranchSubmenuTarget::RemoteBranch,
                                false,
                                b.tracking.as_deref(),
                                b.ahead,
                                b.behind,
                            );
                        }
                    } else {
                        for row_ref in &remote_flat {
                            if row_ref.dir {
                                draw_scroll_dir(
                                    ui,
                                    &mut scroll_state,
                                    "remote",
                                    &row_ref.label,
                                    &row_ref.path,
                                    row_ref.depth,
                                );
                            } else if let Some(b) = row_ref.branch.as_ref() {
                                draw_scroll_ref_row(
                                    ui,
                                    &mut scroll_state,
                                    "remote",
                                    format!("branch:remote:{}", b.name),
                                    &row_ref.label,
                                    &b.name,
                                    b.name.clone(),
                                    row_ref.depth,
                                    BranchSubmenuTarget::RemoteBranch,
                                    false,
                                    b.tracking.as_deref(),
                                    b.ahead,
                                    b.behind,
                                );
                            }
                        }
                    }
                    ui.add_space(4.0);
                }

                if !filtered_tags.is_empty()
                    && !draw_scroll_header(
                        ui,
                        &mut scroll_state,
                        crate::tr!(model, "Tags", "标签"),
                        "tags",
                    )
                {
                    for tag in &filtered_tags {
                        draw_scroll_ref_row(
                            ui,
                            &mut scroll_state,
                            "tags",
                            format!("tag:{tag}"),
                            tag,
                            tag,
                            tag_favorite_key(tag),
                            0,
                            BranchSubmenuTarget::Tag,
                            false,
                            None,
                            0,
                            0,
                        );
                    }
                    ui.add_space(4.0);
                }
            });
    });

    let BranchScrollState {
        next_submenu,
        clear_submenu,
        next_selected,
        toggle_section,
        toggle_fav,
        toggle_dir,
        clicked_top_action,
        nav_entries,
        ..
    } = scroll_state;

    if clear_submenu {
        rt.branch_submenu = None;
    }
    if let Some(sel) = next_selected {
        rt.branch_menu_selected = Some(sel);
    }
    if let Some(sec) = toggle_section {
        if rt.branch_sections_collapsed.contains(sec) {
            rt.branch_sections_collapsed.remove(sec);
        } else {
            rt.branch_sections_collapsed.insert(sec.to_string());
        }
    }
    if let Some(fav_key) = toggle_fav {
        model.toggle_favorite_branch(&favorite_root, &fav_key);
        model.save_workspace();
    }
    if let Some(dir_key) = toggle_dir {
        let expanded = &mut model.projects[index].ref_dirs_expanded;
        if expanded.contains(&dir_key) {
            expanded.remove(&dir_key);
        } else {
            expanded.insert(dir_key);
        }
        rt.branch_submenu = None;
    }
    if let Some(action_id) = clicked_top_action {
        execute_top_action(model, rt, action_id, &current_branch, &default_remote);
        close = true;
    }
    if let Some(sub) = next_submenu {
        rt.branch_submenu = Some(sub);
    }

    // Keyboard navigation across popup rows and open cascade submenu.
    let mut esc_consumed_for_sub = false;
    let key_up = ui.input(|i| i.key_pressed(Key::ArrowUp));
    let key_down = ui.input(|i| i.key_pressed(Key::ArrowDown));
    let key_right = ui.input(|i| i.key_pressed(Key::ArrowRight));
    let key_left = ui.input(|i| i.key_pressed(Key::ArrowLeft));
    let key_enter = ui.input(|i| i.key_pressed(Key::Enter));
    let key_esc = ui.input(|i| i.key_pressed(Key::Escape));
    let key_f2 = ui.input(|i| i.key_pressed(Key::F2));

    if let Some(mut sub) = rt.branch_submenu.take() {
        let items = build_submenu_items(&sub, &default_remote, has_remotes);
        let actionable_codes: Vec<u8> = items
            .iter()
            .filter_map(|it| match it {
                SubItem::Row(_, _, code, _, _, enabled) if *enabled => Some(*code),
                _ => None,
            })
            .collect();
        if !actionable_codes.is_empty() && sub.selected_row >= actionable_codes.len() {
            sub.selected_row = 0;
        }
        if key_esc {
            esc_consumed_for_sub = true;
            rt.escape_handled_frame = rt.frame_count;
        } else if key_left && !query_resp.has_focus() {
            // Left arrow closes submenu when query caret isn't consuming it.
        } else if key_left && query.is_empty() {
            // Also close submenu on Left arrow if filter box is empty.
        } else {
            if key_down && !actionable_codes.is_empty() {
                sub.selected_row = (sub.selected_row + 1) % actionable_codes.len();
            } else if key_up && !actionable_codes.is_empty() {
                sub.selected_row = if sub.selected_row == 0 {
                    actionable_codes.len() - 1
                } else {
                    sub.selected_row - 1
                };
            }
            if key_enter {
                if let Some(&code) = actionable_codes.get(sub.selected_row) {
                    execute_submenu_action(model, rt, &sub, code, &current_branch, &default_remote);
                    close = true;
                }
            } else if key_f2 && sub.target == BranchSubmenuTarget::LocalBranch {
                execute_submenu_action(model, rt, &sub, 5, &current_branch, &default_remote);
                close = true;
            } else {
                rt.branch_submenu = Some(sub);
            }
        }
    } else if !nav_entries.is_empty() {
        let cur_idx = rt
            .branch_menu_selected
            .as_deref()
            .and_then(|sel| nav_entries.iter().position(|e| e.key() == sel));
        if key_down {
            let next = cur_idx.map(|i| (i + 1) % nav_entries.len()).unwrap_or(0);
            rt.branch_menu_selected = Some(nav_entries[next].key());
        } else if key_up {
            let next = cur_idx
                .map(|i| if i == 0 { nav_entries.len() - 1 } else { i - 1 })
                .unwrap_or(nav_entries.len() - 1);
            rt.branch_menu_selected = Some(nav_entries[next].key());
        } else if let Some(idx) = cur_idx {
            match &nav_entries[idx] {
                BranchNavEntry::Action(id) if key_enter => {
                    execute_top_action(model, rt, *id, &current_branch, &default_remote);
                    close = true;
                }
                BranchNavEntry::Dir {
                    dir_key, expanded, ..
                } if key_enter || (key_right && !expanded) || (key_left && *expanded) => {
                    let dirs = &mut model.projects[index].ref_dirs_expanded;
                    if dirs.contains(dir_key) {
                        dirs.remove(dir_key);
                    } else {
                        dirs.insert(dir_key.clone());
                    }
                }
                BranchNavEntry::Ref {
                    name,
                    target,
                    is_current,
                    tracking,
                    source_section,
                    anchor,
                    ..
                } => {
                    if key_right || key_enter {
                        rt.branch_submenu = Some(BranchSubmenuState {
                            branch_name: name.clone(),
                            target: *target,
                            is_current: *is_current,
                            tracking: tracking.clone(),
                            source_section,
                            anchor: *anchor,
                            selected_row: 0,
                        });
                    } else if key_f2 && *target == BranchSubmenuTarget::LocalBranch {
                        rt.dialog = DialogState::RenameBranch {
                            from: name.clone(),
                            value: name.clone(),
                            error: None,
                        };
                        close = true;
                    }
                }
                _ => {}
            }
        }
    }

    // 4. Cascade Submenu Rendering
    let mut sub_rect_opt: Option<Rect> = None;
    if !close {
        if let Some(mut sub) = rt.branch_submenu.take() {
            let bname = sub.branch_name.clone();
            let items = build_submenu_items(&sub, &default_remote, has_remotes);
            let sub_rect = submenu_rect_for(&sub, rect, screen, &items);
            sub_rect_opt = Some(sub_rect);
            rt.menu_hit_rects.push(sub_rect);

            menu_frame(ui, sub_rect, theme);

            let mut action: Option<u8> = None;
            let mut sy = sub_rect.top() + 6.0;
            let mut action_idx = 0usize;

            for (i, item) in items.iter().enumerate() {
                match item {
                    SubItem::Sep => {
                        ui.painter().line_segment(
                            [
                                Pos2::new(sub_rect.left() + 6.0, sy + 4.0),
                                Pos2::new(sub_rect.right() - 6.0, sy + 4.0),
                            ],
                            Stroke::new(1.0, p.border_soft),
                        );
                        sy += 9.0;
                    }
                    SubItem::Row(label, label_zh, code, is_danger, shortcut, enabled) => {
                        let row = Rect::from_min_size(
                            Pos2::new(sub_rect.left() + 6.0, sy),
                            Vec2::new(sub_rect.width() - 12.0, 24.0),
                        );
                        let resp = ui.interact(
                            row,
                            ui.scope_id().with(("bsub", i, *code)),
                            if *enabled {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        );
                        let cur_action_idx = if *enabled {
                            let idx = action_idx;
                            action_idx += 1;
                            Some(idx)
                        } else {
                            None
                        };
                        if resp.hovered() && *enabled {
                            if let Some(idx) = cur_action_idx {
                                sub.selected_row = idx;
                            }
                        }
                        let is_highlighted = *enabled && cur_action_idx == Some(sub.selected_row);
                        let sub_hl = crate::widgets::hover_t(
                            ui,
                            ui.scope_id().with(("bsub-hl", i, *code)),
                            is_highlighted,
                        );
                        if sub_hl > 0.01 {
                            ui.painter().rect_filled(
                                row,
                                egui::CornerRadius::same(theme.style.control_radius.min(6)),
                                p.jb_accent.gamma_multiply(sub_hl),
                            );
                        }

                        let display_text = match *code {
                            1 => {
                                if model.settings.language.is_zh() {
                                    format!("基于 '{bname}' 新建分支…")
                                } else {
                                    format!("New Branch from '{bname}'...")
                                }
                            }
                            10 => format!("{} '{bname}'", crate::tr!(model, "Checkout", "检出")),
                            11 => format!(
                                "{} '{current_branch}'...",
                                crate::tr!(model, "Checkout and Rebase onto", "检出并变基到")
                            ),
                            13 => {
                                if model.settings.language.is_zh() {
                                    format!("将 '{current_branch}' 变基到 '{bname}'...")
                                } else {
                                    format!("Rebase '{current_branch}' onto '{bname}'...")
                                }
                            }
                            14 => {
                                if model.settings.language.is_zh() {
                                    format!("将 '{bname}' 合并到 '{current_branch}'")
                                } else {
                                    format!("Merge '{bname}' into '{current_branch}'")
                                }
                            }
                            15 => {
                                if model.settings.language.is_zh() {
                                    format!("使用变基将 '{bname}' 拉取到 '{current_branch}'")
                                } else {
                                    format!("Pull into '{current_branch}' Using Rebase")
                                }
                            }
                            16 => {
                                if model.settings.language.is_zh() {
                                    format!("使用合并将 '{bname}' 拉取到 '{current_branch}'")
                                } else {
                                    format!("Pull into '{current_branch}' Using Merge")
                                }
                            }
                            31 => format!(
                                "{} {default_remote}",
                                crate::tr!(model, "Push to", "推送到")
                            ),
                            _ => crate::tr!(model, *label, *label_zh).to_string(),
                        };

                        let text_color = if !*enabled {
                            p.text3
                        } else if is_highlighted {
                            p.accent_on_fill
                        } else if *is_danger {
                            p.rose
                        } else {
                            p.text
                        };
                        text_clipped(
                            ui.painter(),
                            Rect::from_min_max(
                                Pos2::new(row.left() + 10.0, row.top()),
                                Pos2::new(row.right() - 8.0, row.bottom()),
                            ),
                            &display_text,
                            FontId::proportional(12.0),
                            text_color,
                            Align2::LEFT_CENTER,
                        );

                        if !shortcut.is_empty() {
                            ui.painter().text(
                                Pos2::new(row.right() - 8.0, row.center().y),
                                Align2::RIGHT_CENTER,
                                *shortcut,
                                FontId::proportional(11.0),
                                if is_highlighted {
                                    p.accent_on_fill.gamma_multiply(0.85)
                                } else {
                                    p.text3
                                },
                            );
                        }

                        if resp.clicked() && *enabled {
                            action = Some(*code);
                        }
                        sy += 24.0;
                    }
                }
            }

            if let Some(code) = action {
                execute_submenu_action(model, rt, &sub, code, &current_branch, &default_remote);
                close = true;
            } else {
                rt.branch_submenu = Some(sub);
            }
        }
    }

    let dismiss_main =
        !esc_consumed_for_sub && should_dismiss(ui, rect, menu.opened_frame, rt.frame_count);
    let in_sub = sub_rect_opt.is_some_and(|sr| {
        ui.input(|i| i.pointer.hover_pos())
            .is_some_and(|p| sr.contains(p))
    });
    if dismiss_main && !in_sub {
        close = true;
    }
    rt.branch_menu_last_pointer = current_pointer;
    if close {
        rt.branch_submenu = None;
        rt.branch_menu_selected = None;
        rt.branch_menu_last_pointer = None;
        rt.branch_menu_focus_input = false;
    } else {
        rt.menu = Some(menu);
    }
}
