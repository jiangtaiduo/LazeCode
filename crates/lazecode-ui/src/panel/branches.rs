//! Git panel branch list.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;

use super::prelude::*;

/// Section headers and directories previously shared one key set, so a
/// `Local` folder could silently toggle the `Local` section. The core helpers
/// namespace directory keys; these wrappers keep both lookups in one place.
pub fn branch_section_key(name: &str) -> String {
    lazecode_core::gitref::ref_section_key(name)
}

pub fn branch_dir_key(path: &str) -> String {
    lazecode_core::gitref::ref_dir_key(path)
}

pub fn branch_section_expanded(expanded: &HashSet<String>, name: &str) -> bool {
    expanded.contains(&branch_section_key(name))
}

pub fn branch_dir_expanded(expanded: &HashSet<String>, path: &str) -> bool {
    expanded.contains(&branch_dir_key(path))
}

/// Mix a slice/set hash order-independently with zero heap allocation.
fn hash_unordered<T, I: IntoIterator<Item = T>>(
    iter: I,
    hasher: &mut impl Hasher,
    mut feed: impl FnMut(T, &mut DefaultHasher),
) {
    let mut xor = 0u64;
    let mut sum = 0u64;
    let mut count = 0usize;
    for item in iter {
        let mut item_hasher = DefaultHasher::new();
        feed(item, &mut item_hasher);
        let h = item_hasher.finish();
        xor ^= h;
        sum = sum.wrapping_add(h);
        count += 1;
    }
    count.hash(hasher);
    xor.hash(hasher);
    sum.hash(hasher);
}

/// Stable fingerprint of everything the branch tree derives from. Order-
/// independent across `HashSet` fields so switching views reuses the cache
/// between identical frames without allocating or sorting.
pub fn ref_list_cache_key(
    branches: &[lazecode_git::BranchInfo],
    current: &str,
    tags: &[String],
    query: &str,
    project_root: &Path,
    favorites: &HashSet<String>,
    expanded_dirs: &HashSet<String>,
) -> String {
    let mut hasher = DefaultHasher::new();
    current.hash(&mut hasher);
    for ch in query.chars().flat_map(char::to_lowercase) {
        ch.hash(&mut hasher);
    }
    project_root.as_os_str().to_string_lossy().hash(&mut hasher);
    hash_unordered(branches.iter(), &mut hasher, |branch, h| {
        branch.name.hash(h);
        branch.remote.hash(h);
        branch.ahead.hash(h);
        branch.behind.hash(h);
        branch.target.hash(h);
    });
    hash_unordered(tags.iter(), &mut hasher, |tag, h| tag.hash(h));
    hash_unordered(favorites.iter(), &mut hasher, |fav, h| fav.hash(h));
    hash_unordered(expanded_dirs.iter(), &mut hasher, |dir, h| dir.hash(h));
    format!("{:016x}", hasher.finish())
}

/// Cmd+C only belongs to the branch tree when no text surface owns keyboard
/// input; otherwise the focused `TextEdit` must handle its own copy.
pub fn copy_selected_refs(
    ui: &Ui,
    selection: &[String],
    editor_focus: Option<u64>,
    terminal_focus: Option<u64>,
) -> bool {
    if selection.is_empty()
        || ui.ctx().text_edit_focused()
        || editor_focus.is_some()
        || terminal_focus.is_some()
    {
        return false;
    }
    ui.ctx().copy_text(selection.join("\n"));
    true
}

/// PyCharm branch-tree geometry: 20px rows, 16px indent, and the SVG tree
/// columns measured from the reference (chevron / icon / text).
const ROW_H: f32 = 20.0;
const ROW_MARGIN: f32 = 4.0;
const TREE_X: f32 = 18.0;
const HEADER_TEXT_X: f32 = 30.0;
const INDENT_STEP: f32 = 16.0;
const CHEVRON_COL: f32 = 13.0;
const ICON_COL: f32 = 30.0;
const TEXT_COL: f32 = 45.0;

/// The tree already gives a ref its parent folder's depth: a root-level ref is
/// depth 0 and sits with folders, a ref inside `backup` is depth 1 and sits one
/// column deeper.
fn ref_shift(depth: usize, _is_current: bool) -> f32 {
    depth as f32 * INDENT_STEP
}

enum BranchNavItem {
    Section(String),
    Dir {
        key: String,
    },
    Branch {
        name: String,
        remote: bool,
        parent_dir: Option<String>,
    },
    Tag(String),
}

impl BranchNavItem {
    fn cursor_key(&self) -> String {
        match self {
            Self::Section(k) | Self::Dir { key: k } => k.clone(),
            Self::Branch { name, .. } => format!("branch:{name}"),
            Self::Tag(t) => format!("tag:{t}"),
        }
    }
}

fn update_ref_selection_click(
    selection: &mut Vec<String>,
    ordered: &[String],
    clicked: &str,
    cmd: bool,
    shift: bool,
) {
    if cmd {
        if let Some(pos) = selection.iter().position(|n| n == clicked) {
            selection.remove(pos);
        } else {
            selection.push(clicked.to_string());
        }
    } else if shift && !selection.is_empty() {
        let anchor = selection
            .first()
            .cloned()
            .unwrap_or_else(|| clicked.to_string());
        let pos1 = ordered.iter().position(|n| n == &anchor).unwrap_or(0);
        let pos2 = ordered.iter().position(|n| n == clicked).unwrap_or(0);
        let (start, end) = (pos1.min(pos2), pos1.max(pos2));
        for n in &ordered[start..=end] {
            if !selection.contains(n) {
                selection.push(n.clone());
            }
        }
    } else {
        selection.clear();
        selection.push(clicked.to_string());
    }
}

fn ref_entry_name(entry: &lazecode_core::gitref::RefTreeEntry) -> &str {
    match entry {
        lazecode_core::gitref::RefTreeEntry::Dir(dir) => &dir.name,
        lazecode_core::gitref::RefTreeEntry::Ref(branch) => &branch.name,
        lazecode_core::gitref::RefTreeEntry::Tag { name, .. } => name,
    }
}

/// PyCharm puts the pinned/favourite ref first, then folders, then other refs.
fn sort_ref_entries(
    node: &mut lazecode_core::gitref::RefTreeNode,
    priority: &dyn Fn(&lazecode_core::gitref::RefTreeEntry) -> u8,
) {
    use lazecode_core::gitref::RefTreeEntry;
    node.entries.sort_by(|a, b| {
        priority(a)
            .cmp(&priority(b))
            .then_with(|| ref_entry_name(a).cmp(ref_entry_name(b)))
    });
    for entry in &mut node.entries {
        if let RefTreeEntry::Dir(dir) = entry {
            sort_ref_entries(dir, priority);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_branch_list(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    index: usize,
    branches: &[lazecode_git::BranchInfo],
    current: &str,
    tags: &[String],
    _tag_targets: &[(String, String)],
) {
    let p = theme.palette;
    let favorite_root = model.projects[index].root.clone();
    ui.painter().rect_filled(rect, 0.0, p.panel);
    ui.painter().vline(
        rect.right() - 0.5,
        rect.y_range(),
        Stroke::new(1.0, p.border_soft),
    );

    // 分支搜索框：稳定版 branchSearchOpen，🔍 工具条按钮切换显示。
    let search_open = model.ui.branch_search_open;
    let search_h = if search_open { 26.0 } else { 4.0 };
    let search_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 6.0, rect.top() + 5.0),
        Vec2::new(rect.width() - 12.0, 22.0),
    );
    if search_open {
        ui.painter()
            .rect_filled(search_rect, egui::CornerRadius::same(4), p.scrim_subtle);
        ui.painter().rect_stroke(
            search_rect,
            egui::CornerRadius::same(4),
            Stroke::new(1.0, p.border_soft),
            StrokeKind::Inside,
        );
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(search_rect.left() + 12.0, search_rect.center().y),
                Vec2::splat(11.0),
            ),
            Icon::Search,
            p.text3,
        );
        let mut query_value = model.projects[index].branch_query.clone();
        let response = ui.put(
            Rect::from_min_max(
                Pos2::new(search_rect.left() + 24.0, search_rect.top() + 2.0),
                Pos2::new(search_rect.right() - 6.0, search_rect.bottom() - 2.0),
            ),
            TextEdit::singleline(&mut query_value)
                .frame(egui::Frame::NONE)
                .align(egui::Align2::LEFT_CENTER)
                .hint_text(crate::tr!(model, "Filter branches", "过滤分支"))
                .font(FontId::proportional(11.0)),
        );
        if response.changed() {
            model.projects[index].branch_query = query_value;
        }
    }
    let needle = model.projects[index].branch_query.to_lowercase();
    let matches = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);
    let local_key = branch_section_key("Local");
    let remote_key = branch_section_key("Remote");
    let tags_key = branch_section_key("Tags");
    let mut expanded_dirs: HashSet<String> = model.projects[index].ref_dirs_expanded.clone();
    if !needle.is_empty() {
        expanded_dirs.insert(local_key.clone());
        expanded_dirs.insert(remote_key.clone());
        expanded_dirs.insert(tags_key.clone());
        for b in branches {
            if matches(&b.name) {
                let mut path = String::new();
                for part in b.name.split('/').filter(|part| !part.is_empty()) {
                    path = if path.is_empty() {
                        part.to_string()
                    } else {
                        format!("{path}/{part}")
                    };
                    expanded_dirs.insert(branch_dir_key(&path));
                }
            }
        }
    }
    let window_focused = crate::widgets::window_focused(ui.ctx());
    let branches_focused = rt.list_region_focused(
        crate::runtime::ActiveListRegion::GitBranchesTree,
        window_focused,
    );
    let selected_bg = if branches_focused {
        p.selected_row
    } else {
        p.active.gamma_multiply(0.55)
    };
    let cache_key = ref_list_cache_key(
        branches,
        current,
        tags,
        &needle,
        &favorite_root,
        &model.favorite_branches,
        &expanded_dirs,
    );
    // Filtering, recursive sorting and flattening used to run on every frame
    // even when the branch list, filter and expansion state were unchanged.
    let (local, remote, tags, local_flat, remote_flat) = match rt.ref_list_cache.take() {
        Some(cached) if cached.key == cache_key => (
            cached.local,
            cached.remote,
            cached.tags,
            cached.local_flat,
            cached.remote_flat,
        ),
        _ => {
            let local: Vec<lazecode_git::BranchInfo> = branches
                .iter()
                .filter(|branch| !branch.remote && matches(&branch.name))
                .cloned()
                .collect();
            let remote: Vec<lazecode_git::BranchInfo> = branches
                .iter()
                .filter(|branch| branch.remote && matches(&branch.name))
                .cloned()
                .collect();
            let mut tags: Vec<String> = tags.iter().filter(|tag| matches(tag)).cloned().collect();
            tags.sort_by(|a, b| {
                let fa = model.is_favorite_branch(
                    &favorite_root,
                    &lazecode_core::gitref::tag_favorite_key(a),
                );
                let fb = model.is_favorite_branch(
                    &favorite_root,
                    &lazecode_core::gitref::tag_favorite_key(b),
                );
                fb.cmp(&fa)
            });
            let mut local_tree = lazecode_core::gitref::build_ref_tree(&local);
            sort_ref_entries(&mut local_tree, &|entry| match entry {
                lazecode_core::gitref::RefTreeEntry::Ref(branch) if branch.name == current => 0,
                lazecode_core::gitref::RefTreeEntry::Ref(branch)
                    if model.is_favorite_branch(&favorite_root, &branch.name) =>
                {
                    1
                }
                lazecode_core::gitref::RefTreeEntry::Dir(_) => 2,
                _ => 3,
            });
            let local_flat = lazecode_core::gitref::flatten_ref_tree(&local_tree, &expanded_dirs);
            let mut remote_tree = lazecode_core::gitref::build_ref_tree(&remote);
            sort_ref_entries(&mut remote_tree, &|entry| match entry {
                lazecode_core::gitref::RefTreeEntry::Ref(branch) => {
                    if model.is_favorite_branch(&favorite_root, &branch.name) {
                        0
                    } else {
                        2
                    }
                }
                lazecode_core::gitref::RefTreeEntry::Dir(_) => 1,
                _ => 2,
            });
            let remote_flat = lazecode_core::gitref::flatten_ref_tree(&remote_tree, &expanded_dirs);
            (local, remote, tags, local_flat, remote_flat)
        }
    };
    let local_open = expanded_dirs.contains(&local_key);
    let remote_open = expanded_dirs.contains(&remote_key);
    let tags_open = expanded_dirs.contains(&tags_key);

    let rows_rect = Rect::from_min_max(
        Pos2::new(rect.left(), search_rect.top() + search_h),
        Pos2::new(rect.right(), rect.bottom()),
    );
    let mut toggle_dir: Option<String> = None;
    let mut toggle_section: Option<String> = None;
    let mut open_menu: Option<(String, bool, Rect)> = None; // branch name + remote flag + anchor
    let mut open_tag: Option<(String, Rect)> = None;

    let mut total_h = ROW_H; // HEAD (Current Branch)
    if local_open {
        total_h += ROW_H + local_flat.len() as f32 * ROW_H;
    }
    if remote_open && !remote.is_empty() {
        total_h += ROW_H + remote_flat.len() as f32 * ROW_H;
    }
    if tags_open && !tags.is_empty() {
        total_h += ROW_H + tags.len() as f32 * ROW_H;
    }
    total_h += ROW_MARGIN;

    crate::app_ui::region(ui, rows_rect, "branch-tree-region", |ui| {
        egui::ScrollArea::vertical()
            .id_salt("branch-tree-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let (container_rect, _) = ui
                    .allocate_exact_size(Vec2::new(ui.available_width(), total_h), Sense::hover());
                let mut y = container_rect.top();

                let mut nav_items: Vec<BranchNavItem> = Vec::new();
                nav_items.push(BranchNavItem::Section(local_key.clone()));
                if local_open {
                    for row_ref in local_flat.iter() {
                        if row_ref.dir {
                            nav_items.push(BranchNavItem::Dir {
                                key: branch_dir_key(&row_ref.path),
                            });
                        } else if !row_ref.is_tag {
                            if let Some(branch) = row_ref.branch.as_ref() {
                                nav_items.push(BranchNavItem::Branch {
                                    name: branch.name.clone(),
                                    remote: false,
                                    parent_dir: branch
                                        .name
                                        .rsplit_once('/')
                                        .map(|(p, _)| branch_dir_key(p)),
                                });
                            }
                        }
                    }
                }
                if !remote.is_empty() {
                    nav_items.push(BranchNavItem::Section(remote_key.clone()));
                    if remote_open {
                        for row_ref in remote_flat.iter() {
                            if row_ref.dir {
                                nav_items.push(BranchNavItem::Dir {
                                    key: branch_dir_key(&row_ref.path),
                                });
                            } else if let Some(branch) = row_ref.branch.as_ref() {
                                nav_items.push(BranchNavItem::Branch {
                                    name: branch.name.clone(),
                                    remote: true,
                                    parent_dir: branch
                                        .name
                                        .rsplit_once('/')
                                        .map(|(p, _)| branch_dir_key(p)),
                                });
                            }
                        }
                    }
                }
                if !tags.is_empty() {
                    nav_items.push(BranchNavItem::Section(tags_key.clone()));
                    if tags_open {
                        for tag in tags.iter() {
                            nav_items.push(BranchNavItem::Tag(tag.clone()));
                        }
                    }
                }

                let local_names: Vec<String> = local_flat
                    .iter()
                    .filter(|r| !r.dir && !r.is_tag)
                    .filter_map(|r| r.branch.as_ref().map(|b| b.name.clone()))
                    .collect();
                let remote_names: Vec<String> = remote_flat
                    .iter()
                    .filter(|r| !r.dir)
                    .filter_map(|r| r.branch.as_ref().map(|b| b.name.clone()))
                    .collect();

                let branch_cursor = rt.branch_tree_cursor.clone();
                let tree_x = container_rect.left() + TREE_X;
                let draw_header = |ui: &mut Ui, label: &str, key: &str, y: &mut f32| {
                    let row = Rect::from_min_size(
                        Pos2::new(container_rect.left() + ROW_MARGIN, *y),
                        Vec2::new(container_rect.width() - 2.0 * ROW_MARGIN, ROW_H),
                    );
                    let response = ui.interact(
                        row,
                        ui.scope_id().with(("refsection", key.to_string())),
                        Sense::click(),
                    );
                    let cursor_here =
                        branches_focused && branch_cursor.as_deref() == Some(key);
                    if cursor_here {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), selected_bg);
                    } else if response.hovered() {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                    }
                    let open = expanded_dirs.contains(key);
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(container_rect.left() + 15.0, row.center().y),
                            Vec2::splat(12.0),
                        ),
                        if open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        p.text3,
                    );
                    ui.painter().text(
                        Pos2::new(container_rect.left() + HEADER_TEXT_X, row.center().y),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(12.0),
                        p.text3,
                    );
                    *y += ROW_H;
                    response.clicked()
                };
                let draw_dir_row = |ui: &mut Ui,
                                    label: &str,
                                    path: &str,
                                    depth: usize,
                                    expanded: bool,
                                    y: &mut f32|
                 -> bool {
                    let row = Rect::from_min_size(
                        Pos2::new(container_rect.left() + ROW_MARGIN, *y),
                        Vec2::new(container_rect.width() - 2.0 * ROW_MARGIN, ROW_H),
                    );
                    let dir_key = branch_dir_key(path);
                    let response = ui.interact(
                        row,
                        ui.scope_id().with(("refdir", dir_key.clone())),
                        Sense::click(),
                    );
                    let cursor_here =
                        branches_focused && branch_cursor.as_deref() == Some(dir_key.as_str());
                    if cursor_here {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), selected_bg);
                    } else if response.hovered() {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                    }
                    let shift = depth as f32 * INDENT_STEP;
                    let cy = row.center().y;
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(tree_x + CHEVRON_COL + shift, cy),
                            Vec2::splat(12.0),
                        ),
                        if expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        p.text3,
                    );
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(tree_x + ICON_COL + shift, cy),
                            Vec2::splat(13.0),
                        ),
                        Icon::Folder,
                        p.text3,
                    );
                    ui.painter().text(
                        Pos2::new(tree_x + TEXT_COL + shift, cy),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(12.0),
                        p.text2,
                    );
                    *y += ROW_H;
                    response.clicked()
                };

                // HEAD (Current Branch)：20px，点击选中当前分支并聚焦分支树。
                let head_row = Rect::from_min_size(
                    Pos2::new(container_rect.left() + ROW_MARGIN, y),
                    Vec2::new(container_rect.width() - 2.0 * ROW_MARGIN, ROW_H),
                );
                let head_resp = ui.interact(
                    head_row,
                    ui.scope_id().with("ref-head-current"),
                    Sense::click(),
                );
                if head_resp.hovered() {
                    ui.painter()
                        .rect_filled(head_row, egui::CornerRadius::same(4), p.hover);
                }
                ui.painter().text(
                    Pos2::new(container_rect.left() + HEADER_TEXT_X, head_row.center().y),
                    Align2::LEFT_CENTER,
                    "HEAD (Current Branch)",
                    FontId::proportional(12.0),
                    p.text2,
                );
                if head_resp.clicked() && !current.is_empty() {
                    rt.editor_focus = None;
                    rt.terminal_focus = None;
                    rt.focus_list_region(
                        model,
                        crate::runtime::ActiveListRegion::GitBranchesTree,
                    );
                    model.projects[index].ref_selection = vec![current.to_string()];
                    rt.branch_tree_cursor = Some(format!("branch:{current}"));
                }
                y += ROW_H;
                if draw_header(ui, crate::tr!(model, "Local", "本地"), &local_key, &mut y) {
                    rt.focus_list_region(
                        model,
                        crate::runtime::ActiveListRegion::GitBranchesTree,
                    );
                    rt.branch_tree_cursor = Some(local_key.clone());
                    toggle_section = Some(local_key.clone());
                }
                if local_open {
                    for row_ref in local_flat.iter() {
                        if row_ref.dir {
                            if draw_dir_row(
                                ui,
                                &row_ref.label,
                                &row_ref.path,
                                row_ref.depth,
                                branch_dir_expanded(&expanded_dirs, &row_ref.path),
                                &mut y,
                            ) {
                                let key = branch_dir_key(&row_ref.path);
                                rt.focus_list_region(
                                    model,
                                    crate::runtime::ActiveListRegion::GitBranchesTree,
                                );
                                rt.branch_tree_cursor = Some(key.clone());
                                toggle_dir = Some(key);
                            }
                        } else if row_ref.is_tag {
                            // Tags live in their own section below.
                        } else if let Some(branch) = row_ref.branch.as_ref() {
                            let row = Rect::from_min_size(
                                Pos2::new(container_rect.left() + ROW_MARGIN, y),
                                Vec2::new(container_rect.width() - 2.0 * ROW_MARGIN, ROW_H),
                            );
                            let is_current = branch.name == current;
                            let shift = ref_shift(row_ref.depth, is_current);
                            let response = ui.interact(
                                row,
                                ui.scope_id().with(("refrow", branch.name.clone())),
                                Sense::click(),
                            );
                            let is_selected =
                                model.projects[index].ref_selection.contains(&branch.name);
                            // b-item：margin 1px 4px、radius 4；选中 #26415f。
                            let row = row.shrink2(Vec2::new(2.0, 1.0));
                            if is_selected {
                                ui.painter().rect_filled(
                                    row,
                                    egui::CornerRadius::same(4),
                                    selected_bg,
                                );
                            } else if response.hovered() {
                                ui.painter()
                                    .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                            }
                            // PyCharm: favourite → amber star, current → amber tag,
                            // every other branch → muted fork glyph.
                            let is_fav = model.is_favorite_branch(&favorite_root, &branch.name);
                            let amber = p.amber;
                            let (icon, tint) = if is_fav && !is_current {
                                (Icon::Star, amber)
                            } else if is_current {
                                (Icon::Tag, amber)
                            } else {
                                (Icon::Branch, p.text3)
                            };
                            paint_icon(
                                ui.painter(),
                                Rect::from_center_size(
                                    Pos2::new(tree_x + ICON_COL + shift, row.center().y),
                                    Vec2::splat(12.0),
                                ),
                                icon,
                                tint,
                            );
                            let name_label = row_ref.label.clone();
                            // b-up-arrow：↑n ↓n 绿色 10px，margin-left auto。
                            let mut badge = String::new();
                            if branch.ahead > 0 {
                                badge.push_str(&format!("↑{}", branch.ahead));
                            }
                            if branch.behind > 0 {
                                badge.push_str(&format!(" ↓{}", branch.behind));
                            }
                            let text_right =
                                row.right() - if badge.is_empty() { 6.0 } else { 42.0 };
                            let cy = row.center().y;
                            text_clipped(
                                ui.painter(),
                                Rect::from_min_max(
                                    Pos2::new(tree_x + TEXT_COL + shift, cy - 8.0),
                                    Pos2::new(text_right, cy + 8.0),
                                ),
                                &name_label,
                                FontId::proportional(12.0),
                                p.text2,
                                Align2::LEFT_CENTER,
                            );
                            let response = response.on_hover_text(&branch.name);
                            if !badge.is_empty() {
                                ui.painter().text(
                                    Pos2::new(row.right() - 6.0, cy),
                                    Align2::RIGHT_CENTER,
                                    badge,
                                    FontId::proportional(10.0),
                                    p.text3,
                                );
                            }
                            if response.secondary_clicked() {
                                rt.focus_list_region(
                                    model,
                                    crate::runtime::ActiveListRegion::GitBranchesTree,
                                );
                                rt.branch_tree_cursor = Some(format!("branch:{}", branch.name));
                                if !model.projects[index].ref_selection.contains(&branch.name) {
                                    model.projects[index].ref_selection.clear();
                                    model.projects[index]
                                        .ref_selection
                                        .push(branch.name.clone());
                                }
                                let anchor = ui
                                    .input(|i| i.pointer.hover_pos())
                                    .map(|p| Rect::from_min_size(p, Vec2::splat(1.0)))
                                    .unwrap_or(row);
                                open_menu = Some((branch.name.clone(), branch.remote, anchor));
                            }
                            if response.clicked() {
                                // 分支树成为键盘焦点：编辑器/控制台让位，Cmd+C
                                // 复制选中分支全名。
                                rt.editor_focus = None;
                                rt.terminal_focus = None;
                                rt.focus_list_region(
                                    model,
                                    crate::runtime::ActiveListRegion::GitBranchesTree,
                                );
                                rt.branch_tree_cursor = Some(format!("branch:{}", branch.name));
                                let cmd = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
                                let shift_mod = ui.input(|i| i.modifiers.shift);
                                update_ref_selection_click(
                                    &mut model.projects[index].ref_selection,
                                    &local_names,
                                    &branch.name,
                                    cmd,
                                    shift_mod,
                                );
                            }
                            if response.double_clicked() {
                                model.queue(Command::CheckoutBranch(branch.name.clone()));
                            }
                            y += ROW_H;
                        }
                    }
                }

                // Remote section.
                if !remote.is_empty()
                    && draw_header(ui, crate::tr!(model, "Remote", "远程"), &remote_key, &mut y)
                {
                    rt.focus_list_region(
                        model,
                        crate::runtime::ActiveListRegion::GitBranchesTree,
                    );
                    rt.branch_tree_cursor = Some(remote_key.clone());
                    toggle_section = Some(remote_key.clone());
                }
                if remote_open && !remote.is_empty() {
                    for row_ref in remote_flat.iter() {
                        if row_ref.dir {
                            if draw_dir_row(
                                ui,
                                &row_ref.label,
                                &row_ref.path,
                                row_ref.depth,
                                branch_dir_expanded(&expanded_dirs, &row_ref.path),
                                &mut y,
                            ) {
                                let key = branch_dir_key(&row_ref.path);
                                rt.focus_list_region(
                                    model,
                                    crate::runtime::ActiveListRegion::GitBranchesTree,
                                );
                                rt.branch_tree_cursor = Some(key.clone());
                                toggle_dir = Some(key);
                            }
                        } else if let Some(branch) = row_ref.branch.as_ref() {
                            let row = Rect::from_min_size(
                                Pos2::new(container_rect.left() + ROW_MARGIN, y),
                                Vec2::new(container_rect.width() - 2.0 * ROW_MARGIN, ROW_H),
                            );
                            let is_current = branch.name == current;
                            let shift = ref_shift(row_ref.depth, is_current);
                            let response = ui.interact(
                                row,
                                ui.scope_id().with(("refrow", branch.name.clone())),
                                Sense::click(),
                            );
                            let is_selected =
                                model.projects[index].ref_selection.contains(&branch.name);
                            let row = row.shrink2(Vec2::new(2.0, 1.0));
                            if is_selected {
                                ui.painter().rect_filled(
                                    row,
                                    egui::CornerRadius::same(4),
                                    selected_bg,
                                );
                            } else if response.hovered() {
                                ui.painter()
                                    .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                            }
                            let is_fav = model.is_favorite_branch(&favorite_root, &branch.name);
                            let is_current = branch.name == current;
                            let amber = p.amber;
                            let (icon, tint) = if is_fav && !is_current {
                                (Icon::Star, amber)
                            } else if is_current {
                                (Icon::Tag, amber)
                            } else {
                                (Icon::Branch, p.text3)
                            };
                            paint_icon(
                                ui.painter(),
                                Rect::from_center_size(
                                    Pos2::new(tree_x + ICON_COL + shift, row.center().y),
                                    Vec2::splat(12.0),
                                ),
                                icon,
                                tint,
                            );
                            let cy = row.center().y;
                            text_clipped(
                                ui.painter(),
                                Rect::from_min_max(
                                    Pos2::new(tree_x + TEXT_COL + shift, cy - 8.0),
                                    Pos2::new(row.right() - 6.0, cy + 8.0),
                                ),
                                &row_ref.label,
                                FontId::proportional(12.0),
                                p.text2,
                                Align2::LEFT_CENTER,
                            );
                            let response = response.on_hover_text(&branch.name);
                            if response.secondary_clicked() {
                                rt.focus_list_region(
                                    model,
                                    crate::runtime::ActiveListRegion::GitBranchesTree,
                                );
                                rt.branch_tree_cursor = Some(format!("branch:{}", branch.name));
                                if !model.projects[index].ref_selection.contains(&branch.name) {
                                    model.projects[index].ref_selection.clear();
                                    model.projects[index]
                                        .ref_selection
                                        .push(branch.name.clone());
                                }
                                let anchor = ui
                                    .input(|i| i.pointer.hover_pos())
                                    .map(|p| Rect::from_min_size(p, Vec2::splat(1.0)))
                                    .unwrap_or(row);
                                open_menu = Some((branch.name.clone(), true, anchor));
                            }
                            if response.clicked() {
                                rt.editor_focus = None;
                                rt.terminal_focus = None;
                                rt.focus_list_region(
                                    model,
                                    crate::runtime::ActiveListRegion::GitBranchesTree,
                                );
                                rt.branch_tree_cursor = Some(format!("branch:{}", branch.name));
                                let cmd = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
                                let shift_mod = ui.input(|i| i.modifiers.shift);
                                update_ref_selection_click(
                                    &mut model.projects[index].ref_selection,
                                    &remote_names,
                                    &branch.name,
                                    cmd,
                                    shift_mod,
                                );
                            }
                            if response.double_clicked() {
                                model.queue(Command::CheckoutBranch(branch.name.clone()));
                            }
                            y += ROW_H;
                        }
                    }
                }

                // Tags section：PyCharm 同样是可折叠 group row + 黄 tag 图标。
                if !tags.is_empty()
                    && draw_header(ui, crate::tr!(model, "Tags", "标签"), &tags_key, &mut y)
                {
                    rt.focus_list_region(
                        model,
                        crate::runtime::ActiveListRegion::GitBranchesTree,
                    );
                    rt.branch_tree_cursor = Some(tags_key.clone());
                    toggle_section = Some(tags_key.clone());
                }
                if tags_open && !tags.is_empty() {
                    for tag in tags.iter() {
                        let row = Rect::from_min_size(
                            Pos2::new(container_rect.left() + ROW_MARGIN, y),
                            Vec2::new(container_rect.width() - 2.0 * ROW_MARGIN, ROW_H),
                        );
                        let response = ui.interact(
                            row,
                            ui.scope_id().with(("tagrow", tag.clone())),
                            Sense::click(),
                        );
                        let is_selected = model.projects[index].ref_selection.contains(tag);
                        let row = row.shrink2(Vec2::new(2.0, 1.0));
                        if is_selected {
                            ui.painter()
                                .rect_filled(row, egui::CornerRadius::same(4), selected_bg);
                        } else if response.hovered() {
                            ui.painter()
                                .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                        }
                        // Tag rows share the folder/current-branch icon column.
                        let shift = 0.0;
                        let tag_fav = model.is_favorite_branch(
                            &favorite_root,
                            &lazecode_core::gitref::tag_favorite_key(tag),
                        );
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(tree_x + ICON_COL + shift, row.center().y),
                                Vec2::splat(12.0),
                            ),
                            if tag_fav { Icon::Star } else { Icon::Tag },
                            p.amber,
                        );
                        ui.painter().text(
                            Pos2::new(tree_x + TEXT_COL + shift, row.center().y),
                            Align2::LEFT_CENTER,
                            tag,
                            FontId::proportional(12.0),
                            p.text2,
                        );
                        if response.clicked() {
                            rt.editor_focus = None;
                            rt.terminal_focus = None;
                            rt.focus_list_region(
                                model,
                                crate::runtime::ActiveListRegion::GitBranchesTree,
                            );
                            rt.branch_tree_cursor = Some(format!("tag:{tag}"));
                            let cmd = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
                            let shift_mod = ui.input(|i| i.modifiers.shift);
                            update_ref_selection_click(
                                &mut model.projects[index].ref_selection,
                                &tags,
                                tag,
                                cmd,
                                shift_mod,
                            );
                        }
                        if response.double_clicked() {
                            model.queue(Command::CheckoutRevision(tag.clone()));
                        }
                        if response.secondary_clicked() {
                            rt.focus_list_region(
                                model,
                                crate::runtime::ActiveListRegion::GitBranchesTree,
                            );
                            rt.branch_tree_cursor = Some(format!("tag:{tag}"));
                            if !model.projects[index].ref_selection.contains(tag) {
                                model.projects[index].ref_selection = vec![tag.clone()];
                            }
                            let anchor = ui
                                .input(|i| i.pointer.hover_pos())
                                .map(|p| Rect::from_min_size(p, Vec2::splat(1.0)))
                                .unwrap_or(row);
                            open_tag = Some((tag.clone(), anchor));
                        }
                        y += ROW_H;
                    }
                }

                // Keyboard navigation (↑/↓/Home/End/←/→/Enter/F2) for branch tree.
                if !nav_items.is_empty() && crate::list_nav::keys_free(ui, model, rt) {
                    let cur_idx = rt
                        .branch_tree_cursor
                        .as_deref()
                        .and_then(|key| nav_items.iter().position(|n| n.cursor_key() == key))
                        .or_else(|| {
                            model.projects[index].ref_selection.first().and_then(|sel| {
                                nav_items.iter().position(|n| match n {
                                    BranchNavItem::Branch { name, .. } => name == sel,
                                    BranchNavItem::Tag(t) => t == sel,
                                    _ => false,
                                })
                            })
                        });
                    if let Some(mv) =
                        crate::list_nav::focused_or_hovered_move(ui, rows_rect, branches_focused)
                    {
                        if let Some(next) = crate::list_nav::stepped(cur_idx, nav_items.len(), mv)
                        {
                            rt.focus_list_region(
                                model,
                                crate::runtime::ActiveListRegion::GitBranchesTree,
                            );
                            let item = &nav_items[next];
                            rt.branch_tree_cursor = Some(item.cursor_key());
                            match item {
                                BranchNavItem::Branch { name, .. } => {
                                    model.projects[index].ref_selection = vec![name.clone()];
                                }
                                BranchNavItem::Tag(tag) => {
                                    model.projects[index].ref_selection = vec![tag.clone()];
                                }
                                BranchNavItem::Section(_) | BranchNavItem::Dir { .. } => {}
                            }
                        }
                    } else if branches_focused {
                        let left = ui.input(|i| i.key_pressed(egui::Key::ArrowLeft));
                        let right = ui.input(|i| i.key_pressed(egui::Key::ArrowRight));
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let f2 = ui.input(|i| i.key_pressed(egui::Key::F2));
                        if let Some(idx) = cur_idx {
                            match &nav_items[idx] {
                                BranchNavItem::Section(key) | BranchNavItem::Dir { key } => {
                                    let is_open = expanded_dirs.contains(key);
                                    if (left && is_open) || (right && !is_open) || enter {
                                        if matches!(&nav_items[idx], BranchNavItem::Section(_)) {
                                            toggle_section = Some(key.clone());
                                        } else {
                                            toggle_dir = Some(key.clone());
                                        }
                                    } else if right && is_open && idx + 1 < nav_items.len() {
                                        let next = &nav_items[idx + 1];
                                        rt.branch_tree_cursor = Some(next.cursor_key());
                                        if let BranchNavItem::Branch { name, .. } = next {
                                            model.projects[index].ref_selection =
                                                vec![name.clone()];
                                        } else if let BranchNavItem::Tag(t) = next {
                                            model.projects[index].ref_selection = vec![t.clone()];
                                        }
                                    }
                                }
                                BranchNavItem::Branch {
                                    name,
                                    remote,
                                    parent_dir,
                                } => {
                                    if left {
                                        if let Some(dir_key) = parent_dir {
                                            rt.branch_tree_cursor = Some(dir_key.clone());
                                        }
                                    } else if enter {
                                        model.queue(Command::CheckoutBranch(name.clone()));
                                    } else if f2 && !*remote {
                                        rt.dialog = crate::runtime::DialogState::RenameBranch {
                                            from: name.clone(),
                                            value: name.clone(),
                                            error: None,
                                        };
                                    }
                                }
                                BranchNavItem::Tag(tag) => {
                                    if enter {
                                        model.queue(Command::CheckoutRevision(tag.clone()));
                                    }
                                }
                            }
                        }
                    }
                }
            });
    });
    // Cmd+C / Ctrl+C：复制选中分支的全名（保留 a/b 路径；多选按行拼接）。
    // 文本面（编辑器/终端）持有焦点时让位给它们自己的复制。
    let copy_event = ui.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Copy))
    });
    if copy_event {
        copy_selected_refs(
            ui,
            &model.projects[index].ref_selection,
            rt.editor_focus,
            rt.terminal_focus,
        );
    }
    rt.ref_list_cache = Some(crate::runtime::RefListCache {
        key: cache_key,
        local,
        remote,
        tags,
        local_flat,
        remote_flat,
    });
    // Apply deferred actions.
    if let Some(dir) = toggle_dir {
        if expanded_dirs.contains(&dir) {
            model.projects[index].ref_dirs_expanded.remove(&dir);
        } else {
            model.projects[index].ref_dirs_expanded.insert(dir);
        }
    }
    if let Some(section) = toggle_section {
        if expanded_dirs.contains(&section) {
            model.projects[index].ref_dirs_expanded.remove(&section);
        } else {
            model.projects[index].ref_dirs_expanded.insert(section);
        }
    }
    if let Some((tag, anchor)) = open_tag {
        rt.open_menu(
            crate::runtime::MenuKind::TagContext { project: index },
            anchor,
            Some(tag),
        );
    } else if let Some((name, remote, anchor)) = open_menu {
        rt.open_menu(
            crate::runtime::MenuKind::BranchContext { project: index },
            anchor,
            Some(format!(
                "{name}\u{1}{}",
                if remote { "remote" } else { "local" }
            )),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_refs_share_column_with_folders() {
        assert_eq!(ref_shift(0, true), 0.0);
        assert_eq!(ref_shift(0, false), 0.0);
        assert_eq!(ref_shift(1, false), INDENT_STEP);
        assert_eq!(ref_shift(4, false), 4.0 * INDENT_STEP);
    }
}
