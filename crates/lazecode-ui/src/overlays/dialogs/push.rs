//! PyCharm-style Push Commits modal dialog.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use egui::{
    Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
use lazecode_core::{AppModel, Command, PushTagsMode, ToastKind};

use crate::icons::{paint as paint_icon, Icon};
use crate::runtime::{DialogState, PushAsyncEvent, PushDialogUi, PushFocusPane};
use crate::theme::Theme;
use crate::widgets::{checkbox, secondary_button, text_clipped, text_width};

use super::frame;

const HEADER_H: f32 = 34.0;
const FOOTER_H: f32 = 48.0;
const TOOLBAR_H: f32 = 28.0;
const ROW_H: f32 = 22.0;

#[derive(Default)]
struct CompressedDirNode {
    dirs: BTreeMap<String, CompressedDirNode>,
    files: Vec<(String, lazecode_git::CompareFile)>,
}

struct PushFileRow {
    key: String,
    label: String,
    depth: usize,
    is_dir: bool,
    count: usize,
    file: Option<lazecode_git::CompareFile>,
}

fn insert_path(
    node: &mut CompressedDirNode,
    parts: &[&str],
    full_path: &str,
    file: lazecode_git::CompareFile,
) {
    if parts.len() == 1 {
        node.files.push((full_path.to_string(), file));
        return;
    }
    let child = node.dirs.entry(parts[0].to_string()).or_default();
    insert_path(child, &parts[1..], full_path, file);
}

fn count_dir_files(node: &CompressedDirNode) -> usize {
    node.files.len() + node.dirs.values().map(count_dir_files).sum::<usize>()
}

fn flatten_compressed(
    node: &CompressedDirNode,
    prefix: &str,
    depth: usize,
    collapsed: &HashSet<String>,
    out: &mut Vec<PushFileRow>,
) {
    for (name, mut child) in &node.dirs {
        let mut key = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let mut label = name.clone();
        while child.files.is_empty() && child.dirs.len() == 1 {
            let (sub_name, sub_node) = child.dirs.iter().next().expect("checked len == 1");
            key.push('/');
            key.push_str(sub_name);
            label.push('/');
            label.push_str(sub_name);
            child = sub_node;
        }
        let count = count_dir_files(child);
        out.push(PushFileRow {
            key: key.clone(),
            label,
            depth,
            is_dir: true,
            count,
            file: None,
        });
        if !collapsed.contains(&key) {
            flatten_compressed(child, &key, depth + 1, collapsed, out);
        }
    }
    for (path, file) in &node.files {
        let label = path.rsplit('/').next().unwrap_or(path).to_string();
        out.push(PushFileRow {
            key: path.clone(),
            label,
            depth,
            is_dir: false,
            count: 0,
            file: Some(file.clone()),
        });
    }
}

fn build_compressed_tree(
    files: &[lazecode_git::CompareFile],
    collapsed: &HashSet<String>,
) -> Vec<PushFileRow> {
    let mut root = CompressedDirNode::default();
    for file in files {
        let parts: Vec<&str> = file.path.split('/').collect();
        insert_path(&mut root, &parts, &file.path, file.clone());
    }
    let mut out = Vec::new();
    flatten_compressed(&root, "", 0, collapsed, &mut out);
    out
}

fn all_compressed_dir_keys(files: &[lazecode_git::CompareFile]) -> Vec<String> {
    build_compressed_tree(files, &HashSet::new())
        .into_iter()
        .filter(|row| row.is_dir)
        .map(|row| row.key)
        .collect()
}

fn format_push_date(seconds: i64, zh: bool) -> String {
    unsafe {
        let t = seconds as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return format!("{seconds}");
        }
        let y = tm.tm_year + 1900;
        let m = tm.tm_mon + 1;
        let d = tm.tm_mday;
        let hh = tm.tm_hour;
        let mm = tm.tm_min;
        if zh {
            format!("{y}/{m}/{d} {hh:02}:{mm:02}")
        } else {
            format!("{y}/{m}/{d} at {hh:02}:{mm:02}")
        }
    }
}

fn ensure_channel(push_ui: &mut PushDialogUi) {
    if push_ui.tx.is_none() || push_ui.rx.is_none() {
        let (tx, rx) = std::sync::mpsc::channel();
        push_ui.tx = Some(tx);
        push_ui.rx = Some(rx);
    }
}

fn poll_async_events(push_ui: &mut PushDialogUi) {
    let mut events = Vec::new();
    if let Some(rx) = &push_ui.rx {
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
    }
    for ev in events {
        match ev {
            PushAsyncEvent::Files { key, result } => {
                push_ui.in_flight.remove(&format!("files:{key}"));
                match result {
                    Ok(files) => {
                        push_ui.files_error = None;
                        push_ui.files_cache.insert(key, files);
                    }
                    Err(err) => {
                        push_ui.files_error = Some(err);
                    }
                }
            }
            PushAsyncEvent::Preview { key, path, result } => {
                push_ui.in_flight.remove(&format!("preview:{key}:{path}"));
                match result {
                    Ok(diff) => {
                        push_ui.preview_error = None;
                        push_ui.preview_cache.insert((key, path), diff);
                    }
                    Err(err) => {
                        push_ui.preview_error = Some(err);
                    }
                }
            }
        }
    }
}

fn spawn_files_load(
    ctx: &egui::Context,
    push_ui: &mut PushDialogUi,
    root: PathBuf,
    key: String,
    commits: Vec<String>,
) {
    let flight_key = format!("files:{key}");
    if push_ui.in_flight.contains(&flight_key) || !root.exists() {
        return;
    }
    ensure_channel(push_ui);
    let Some(tx) = push_ui.tx.clone() else {
        return;
    };
    push_ui.in_flight.insert(flight_key);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let result = lazecode_git::commits_files(&root, &commits).map_err(|err| err.to_string());
        let _ = tx.send(PushAsyncEvent::Files { key, result });
        ctx.request_repaint();
    });
}

fn spawn_preview_load(
    ctx: &egui::Context,
    push_ui: &mut PushDialogUi,
    root: PathBuf,
    key: String,
    commits: Vec<String>,
    path: String,
) {
    let flight_key = format!("preview:{key}:{path}");
    if push_ui.in_flight.contains(&flight_key) || commits.is_empty() || !root.exists() {
        return;
    }
    ensure_channel(push_ui);
    let Some(tx) = push_ui.tx.clone() else {
        return;
    };
    push_ui.in_flight.insert(flight_key);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let result = if commits.len() == 1 {
            lazecode_git::commit_file_diff(&root, &commits[0], &path).map_err(|err| err.to_string())
        } else {
            let tip = commits[0].clone();
            let oldest = commits.last().cloned().unwrap_or_else(|| tip.clone());
            let base = lazecode_git::commit_base_spec(&root, &oldest);
            lazecode_git::diff_commits(&root, &base, &tip, &path).map_err(|err| err.to_string())
        };
        let _ = tx.send(PushAsyncEvent::Preview { key, path, result });
        ctx.request_repaint();
    });
}

fn reload_pending_for_target(
    model: &AppModel,
    remote: &str,
    branch: &str,
    target_branch: &str,
    set_upstream: &mut bool,
    pending: &mut Vec<lazecode_git::CommitInfo>,
    push_ui: &mut PushDialogUi,
) {
    if let Some(project) = model.active_project() {
        *pending = lazecode_git::pending_commits_for_target(
            project.active_root(),
            remote,
            branch,
            target_branch,
            200,
        )
        .unwrap_or_default();
        let tracking = project
            .branches
            .iter()
            .find(|b| b.name == branch)
            .and_then(|b| b.tracking.as_deref());
        *set_upstream = tracking != Some(format!("{remote}/{target_branch}").as_str());
    }
    push_ui.header_selected = true;
    push_ui.selected_commits.clear();
    push_ui.anchor_commit = None;
    push_ui.selected_file = None;
    push_ui.files_cache.clear();
    push_ui.files_error = None;
    push_ui.preview_cache.clear();
    push_ui.preview_error = None;
    push_ui.in_flight.clear();
}

fn draw_chevron(painter: &egui::Painter, center: Pos2, open: bool, color: Color32) {
    let r = 3.2;
    if open {
        painter.line_segment(
            [
                Pos2::new(center.x - r, center.y - r * 0.6),
                Pos2::new(center.x, center.y + r * 0.6),
            ],
            Stroke::new(1.2, color),
        );
        painter.line_segment(
            [
                Pos2::new(center.x, center.y + r * 0.6),
                Pos2::new(center.x + r, center.y - r * 0.6),
            ],
            Stroke::new(1.2, color),
        );
    } else {
        painter.line_segment(
            [
                Pos2::new(center.x - r * 0.6, center.y - r),
                Pos2::new(center.x + r * 0.6, center.y),
            ],
            Stroke::new(1.2, color),
        );
        painter.line_segment(
            [
                Pos2::new(center.x + r * 0.6, center.y),
                Pos2::new(center.x - r * 0.6, center.y + r),
            ],
            Stroke::new(1.2, color),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn toolbar_icon_btn(
    ui: &mut Ui,
    theme: &Theme,
    rect: Rect,
    id_salt: &str,
    icon: Icon,
    active: bool,
    enabled: bool,
    tooltip: &str,
) -> bool {
    let p = theme.palette;
    let resp = ui.interact(rect, ui.scope_id().with(id_salt), Sense::click());
    if active {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(4), p.hover);
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(4),
            Stroke::new(1.0, p.border_soft),
            StrokeKind::Inside,
        );
    } else if enabled && resp.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(4), p.hover);
    }
    let tint = if active {
        p.text_bright
    } else if enabled {
        p.text2
    } else {
        p.text3.gamma_multiply(0.38)
    };
    paint_icon(ui.painter(), rect.shrink(3.5), icon, tint);
    if !tooltip.is_empty() {
        resp.clone().on_hover_text(tooltip);
    }
    resp.clicked() && enabled
}

fn open_diff_for_selection(
    model: &mut AppModel,
    active_commits: &[String],
    file_path: String,
    close: &mut bool,
) {
    if active_commits.is_empty() {
        return;
    }
    if active_commits.len() == 1 {
        model.queue(Command::OpenCommitDiff {
            commit: active_commits[0].clone(),
            path: file_path,
        });
    } else {
        let tip = active_commits[0].clone();
        let oldest = active_commits
            .last()
            .cloned()
            .unwrap_or_else(|| tip.clone());
        let base = model
            .active_project()
            .map(|proj| lazecode_git::commit_base_spec(proj.active_root(), &oldest))
            .unwrap_or_else(|| format!("{oldest}~1"));
        model.queue(Command::OpenCompareCommitsDiff {
            from: base,
            to: tip,
            path: file_path,
        });
    }
    *close = true;
}

/// Draw the full PyCharm-style Push Commits modal dialog.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_push_dialog(
    ui: &mut Ui,
    model: &mut AppModel,
    theme: &Theme,
    screen: Rect,
    dialog: &mut DialogState,
    close: &mut bool,
    confirm: &mut bool,
) {
    let p = theme.palette;
    let zh = model.settings.language.is_zh();
    let project_name = model
        .active_project()
        .map(|pr| pr.name.clone())
        .unwrap_or_else(|| "Repository".to_string());
    let project_root = model
        .active_project()
        .map(|pr| pr.active_root().to_path_buf());

    let DialogState::Push {
        remote,
        branch,
        set_upstream,
        force,
        push_tags,
        remotes,
        pending,
        status,
        ui: push_ui,
    } = dialog
    else {
        return;
    };

    if push_ui.target_branch.is_empty() {
        push_ui.target_branch = branch.clone();
    }
    poll_async_events(push_ui);

    // Handle Escape cleanly: dismiss active edit or open popover before closing modal.
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        if push_ui.editing_target {
            push_ui.editing_target = false;
        } else if push_ui.remote_menu_open
            || push_ui.tags_menu_open
            || push_ui.push_menu_open
            || push_ui.help_open
        {
            push_ui.remote_menu_open = false;
            push_ui.tags_menu_open = false;
            push_ui.push_menu_open = false;
            push_ui.help_open = false;
        } else {
            *close = true;
            return;
        }
    }

    crate::overlays::dialog_scrim(ui.painter(), screen, theme);
    let width = (screen.width() - 60.0).clamp(580.0, 900.0);
    let height = (screen.height() - 60.0).clamp(400.0, 600.0);
    let rect = Rect::from_center_size(screen.center(), Vec2::new(width, height));
    frame(ui, rect, theme);

    // ---- Title bar ----
    let header = Rect::from_min_size(rect.min, Vec2::new(rect.width(), HEADER_H));
    ui.painter()
        .rect_filled(header, egui::CornerRadius::ZERO, p.sidebar);
    ui.painter().hline(
        header.x_range(),
        header.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let title = if zh {
        format!("推送提交到 {project_name}")
    } else {
        format!("Push Commits to {project_name}")
    };
    text_clipped(
        ui.painter(),
        header.shrink2(Vec2::new(16.0, 0.0)),
        &title,
        FontId::proportional(12.5),
        p.text_bright,
        Align2::CENTER_CENTER,
    );

    // ---- Body & Splitter ----
    let body = Rect::from_min_max(
        Pos2::new(rect.left(), header.bottom()),
        Pos2::new(rect.right(), rect.bottom() - FOOTER_H),
    );
    let splitter_w = 5.0;
    let left_w = ((body.width() - splitter_w) * push_ui.split_ratio)
        .clamp(210.0, (body.width() - 250.0).max(210.0));
    let left_rect = Rect::from_min_size(body.min, Vec2::new(left_w, body.height()));
    let splitter_rect = Rect::from_min_size(
        Pos2::new(left_rect.right(), body.top()),
        Vec2::new(splitter_w, body.height()),
    );
    let right_rect = Rect::from_min_max(Pos2::new(splitter_rect.right(), body.top()), body.max);

    let split_drag = ui.interact(
        splitter_rect,
        ui.scope_id().with("push-split-v"),
        Sense::drag(),
    );
    if split_drag.hovered() || split_drag.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if split_drag.dragged() {
        let avail = (body.width() - splitter_w).max(1.0);
        push_ui.split_ratio =
            (push_ui.split_ratio + split_drag.drag_delta().x / avail).clamp(0.28, 0.72);
    }

    // Active commit selection resolution (newest-first matching `pending`).
    let active_commits: Vec<String> =
        if push_ui.header_selected || push_ui.selected_commits.is_empty() {
            pending.iter().map(|c| c.id.clone()).collect()
        } else {
            pending
                .iter()
                .filter(|c| push_ui.selected_commits.contains(&c.id))
                .map(|c| c.id.clone())
                .collect()
        };
    let selection_key = active_commits.join(",");
    if !active_commits.is_empty() && !push_ui.files_cache.contains_key(&selection_key) {
        if let Some(root) = project_root.clone() {
            spawn_files_load(
                ui.ctx(),
                push_ui,
                root,
                selection_key.clone(),
                active_commits.clone(),
            );
        }
    }
    let current_files: Vec<lazecode_git::CompareFile> = push_ui
        .files_cache
        .get(&selection_key)
        .cloned()
        .unwrap_or_default();
    let files_loading =
        !active_commits.is_empty() && !push_ui.files_cache.contains_key(&selection_key);

    if push_ui.show_preview {
        if let Some(path) = push_ui.selected_file.clone() {
            let pkey = (selection_key.clone(), path.clone());
            if !push_ui.preview_cache.contains_key(&pkey) {
                if let Some(root) = project_root.clone() {
                    spawn_preview_load(
                        ui.ctx(),
                        push_ui,
                        root,
                        selection_key.clone(),
                        active_commits.clone(),
                        path,
                    );
                }
            }
        }
    }

    // ---- Left Pane: Target Row + Pending Commits ----
    ui.painter().rect_filled(left_rect, 0.0, p.bg);
    let mut remote_link_rect = Rect::NOTHING;
    let mut open_remotes_dialog = false;
    let mut target_changed_to: Option<String> = None;
    let mut open_diff_commit: Option<String> = None;

    // Keyboard navigation in left pane
    if push_ui.focus_pane == PushFocusPane::Commits
        && !push_ui.editing_target
        && !push_ui.remote_menu_open
        && !push_ui.tags_menu_open
        && !push_ui.push_menu_open
    {
        let (cmd, cmd_a, up, down) = ui.input(|i| {
            (
                i.modifiers.command || i.modifiers.ctrl,
                i.key_pressed(Key::A),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
            )
        });
        if cmd && cmd_a && !pending.is_empty() {
            push_ui.header_selected = false;
            push_ui.selected_commits = pending.iter().map(|c| c.id.clone()).collect();
            push_ui.selected_file = None;
        }
        if up || down {
            if pending.is_empty() {
                push_ui.header_selected = true;
            } else if push_ui.header_selected {
                if down {
                    push_ui.header_selected = false;
                    let id = pending[0].id.clone();
                    push_ui.selected_commits = vec![id.clone()];
                    push_ui.anchor_commit = Some(id);
                    push_ui.selected_file = None;
                }
            } else {
                let current_idx = push_ui
                    .selected_commits
                    .first()
                    .and_then(|id| pending.iter().position(|c| &c.id == id))
                    .unwrap_or(0);
                if up && current_idx == 0 {
                    push_ui.header_selected = true;
                    push_ui.selected_commits.clear();
                    push_ui.selected_file = None;
                } else {
                    let next = if up {
                        current_idx.saturating_sub(1)
                    } else {
                        (current_idx + 1).min(pending.len() - 1)
                    };
                    let id = pending[next].id.clone();
                    push_ui.selected_commits = vec![id.clone()];
                    push_ui.anchor_commit = Some(id);
                    push_ui.selected_file = None;
                }
            }
        }
    }

    crate::app_ui::region(ui, left_rect, "push-left-pane", |ui| {
        let mut content_w = left_rect.width();
        let target_label_preview = format!(
            "{} -> {} : {}",
            branch,
            remote,
            if push_ui.editing_target {
                push_ui.target_draft.as_str()
            } else {
                push_ui.target_branch.as_str()
            }
        );
        content_w = content_w.max(
            text_width(
                ui.painter(),
                &target_label_preview,
                FontId::proportional(12.5),
            ) + 48.0,
        );
        for commit in pending.iter() {
            let w = text_width(ui.painter(), &commit.message, FontId::proportional(12.0)) + 42.0;
            content_w = content_w.max(w);
        }

        egui::ScrollArea::both()
            .id_salt("push-left-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(content_w);

                // Row 0: `<branch> -> <remote> : <target_branch>`
                let (head_row, head_resp) =
                    ui.allocate_exact_size(Vec2::new(content_w, 24.0), Sense::click());
                let head_focused_fill =
                    push_ui.header_selected && push_ui.focus_pane == PushFocusPane::Commits;
                if push_ui.header_selected {
                    let bg = if head_focused_fill {
                        p.jb_accent
                    } else {
                        p.active.gamma_multiply(0.55)
                    };
                    ui.painter()
                        .rect_filled(head_row, egui::CornerRadius::ZERO, bg);
                } else if head_resp.hovered() {
                    ui.painter()
                        .rect_filled(head_row, egui::CornerRadius::ZERO, p.hover);
                }

                let text_fg = if head_focused_fill {
                    p.accent_on_fill
                } else {
                    p.text_bright
                };
                let link_fg = if head_focused_fill {
                    p.accent_on_fill
                } else {
                    p.blue
                };
                let mut x = head_row.left() + 12.0;
                let cy = head_row.center().y;
                let font = FontId::proportional(12.5);

                let branch_w = text_width(ui.painter(), branch.as_str(), font.clone());
                ui.painter().text(
                    Pos2::new(x, cy),
                    Align2::LEFT_CENTER,
                    branch.as_str(),
                    font.clone(),
                    text_fg,
                );
                x += branch_w;

                let arrow = " \u{2192} ";
                let arrow_w = text_width(ui.painter(), arrow, font.clone());
                ui.painter().text(
                    Pos2::new(x, cy),
                    Align2::LEFT_CENTER,
                    arrow,
                    font.clone(),
                    text_fg,
                );
                x += arrow_w;

                let mut clicked_link = false;
                if remotes.is_empty() {
                    let def_lbl = if zh { "配置远程" } else { "Define remote" };
                    let def_w = text_width(ui.painter(), def_lbl, font.clone());
                    let def_rect = Rect::from_min_size(
                        Pos2::new(x, head_row.top()),
                        Vec2::new(def_w + 4.0, 24.0),
                    );
                    let def_resp = ui.interact(
                        def_rect,
                        ui.scope_id().with("push-define-remote"),
                        Sense::click(),
                    );
                    if def_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    ui.painter().text(
                        Pos2::new(x, cy),
                        Align2::LEFT_CENTER,
                        def_lbl,
                        font.clone(),
                        link_fg,
                    );
                    ui.painter()
                        .hline(x..=(x + def_w), cy + 7.0, Stroke::new(1.0, link_fg));
                    if def_resp.clicked() {
                        clicked_link = true;
                        open_remotes_dialog = true;
                    }
                } else {
                    let rem_w = text_width(ui.painter(), remote.as_str(), font.clone());
                    remote_link_rect = Rect::from_min_size(
                        Pos2::new(x - 2.0, head_row.top()),
                        Vec2::new(rem_w + 4.0, 24.0),
                    );
                    let rem_resp = ui.interact(
                        remote_link_rect,
                        ui.scope_id().with("push-remote-link"),
                        Sense::click(),
                    );
                    if rem_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    ui.painter().text(
                        Pos2::new(x, cy),
                        Align2::LEFT_CENTER,
                        remote.as_str(),
                        font.clone(),
                        link_fg,
                    );
                    ui.painter()
                        .hline(x..=(x + rem_w), cy + 7.0, Stroke::new(1.0, link_fg));
                    if rem_resp.clicked() {
                        clicked_link = true;
                        push_ui.remote_menu_open = !push_ui.remote_menu_open;
                        push_ui.tags_menu_open = false;
                        push_ui.push_menu_open = false;
                        push_ui.help_open = false;
                    }
                    x += rem_w;

                    let colon = " : ";
                    let colon_w = text_width(ui.painter(), colon, font.clone());
                    ui.painter().text(
                        Pos2::new(x, cy),
                        Align2::LEFT_CENTER,
                        colon,
                        font.clone(),
                        text_fg,
                    );
                    x += colon_w;

                    if push_ui.editing_target {
                        let edit_w = (head_row.right() - x - 10.0).clamp(90.0, 220.0);
                        let edit_rect = Rect::from_min_size(
                            Pos2::new(x - 2.0, head_row.top() + 2.0),
                            Vec2::new(edit_w, 20.0),
                        );
                        crate::widgets::input_frame(ui.painter(), edit_rect, true, theme);
                        let te_resp = ui.put(
                            edit_rect.shrink2(Vec2::new(4.0, 1.0)),
                            TextEdit::singleline(&mut push_ui.target_draft)
                                .id(ui.make_persistent_id("push-target-edit"))
                                .frame(egui::Frame::NONE)
                                .font(FontId::proportional(12.0)),
                        );
                        if !te_resp.has_focus() {
                            te_resp.request_focus();
                        }
                        if ui.input(|i| i.key_pressed(Key::Enter)) || te_resp.clicked_elsewhere() {
                            let next = push_ui.target_draft.trim().to_string();
                            push_ui.editing_target = false;
                            if !next.is_empty() && next != push_ui.target_branch {
                                target_changed_to = Some(next);
                            }
                        }
                        clicked_link = true;
                    } else {
                        let tgt_w = text_width(ui.painter(), &push_ui.target_branch, font.clone());
                        let tgt_rect = Rect::from_min_size(
                            Pos2::new(x - 2.0, head_row.top()),
                            Vec2::new(tgt_w + 4.0, 24.0),
                        );
                        let tgt_resp = ui.interact(
                            tgt_rect,
                            ui.scope_id().with("push-target-link"),
                            Sense::click(),
                        );
                        if tgt_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        ui.painter().text(
                            Pos2::new(x, cy),
                            Align2::LEFT_CENTER,
                            &push_ui.target_branch,
                            font.clone(),
                            link_fg,
                        );
                        ui.painter()
                            .hline(x..=(x + tgt_w), cy + 7.0, Stroke::new(1.0, link_fg));
                        if tgt_resp.clicked() {
                            clicked_link = true;
                            push_ui.editing_target = true;
                            push_ui.target_draft = push_ui.target_branch.clone();
                            push_ui.remote_menu_open = false;
                        }
                    }
                }

                if head_resp.clicked() && !clicked_link {
                    push_ui.focus_pane = PushFocusPane::Commits;
                    push_ui.header_selected = true;
                    push_ui.selected_commits.clear();
                    push_ui.selected_file = None;
                }

                // Commit rows
                if pending.is_empty() {
                    let (empty_row, _) =
                        ui.allocate_exact_size(Vec2::new(content_w, 26.0), Sense::hover());
                    ui.painter().text(
                        Pos2::new(empty_row.left() + 26.0, empty_row.center().y),
                        Align2::LEFT_CENTER,
                        crate::tr!(model, "No commits to push", "没有待推送的提交"),
                        FontId::proportional(11.5),
                        p.text3,
                    );
                } else {
                    for commit in pending.iter() {
                        let (row, resp) =
                            ui.allocate_exact_size(Vec2::new(content_w, ROW_H), Sense::click());
                        let is_sel = !push_ui.header_selected
                            && push_ui.selected_commits.contains(&commit.id);
                        let sel_focused = is_sel && push_ui.focus_pane == PushFocusPane::Commits;
                        if is_sel {
                            let bg = if sel_focused {
                                p.jb_accent
                            } else {
                                p.active.gamma_multiply(0.55)
                            };
                            ui.painter().rect_filled(row, egui::CornerRadius::ZERO, bg);
                        } else if resp.hovered() {
                            ui.painter()
                                .rect_filled(row, egui::CornerRadius::ZERO, p.hover);
                        }
                        let fg = if sel_focused {
                            p.accent_on_fill
                        } else {
                            p.text
                        };
                        ui.painter().text(
                            Pos2::new(row.left() + 26.0, row.center().y),
                            Align2::LEFT_CENTER,
                            &commit.message,
                            FontId::proportional(12.0),
                            fg,
                        );
                        if resp.clicked() {
                            push_ui.focus_pane = PushFocusPane::Commits;
                            push_ui.header_selected = false;
                            push_ui.selected_file = None;
                            let cmd_ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
                            let shift = ui.input(|i| i.modifiers.shift);
                            if cmd_ctrl {
                                if let Some(pos) = push_ui
                                    .selected_commits
                                    .iter()
                                    .position(|id| id == &commit.id)
                                {
                                    if push_ui.selected_commits.len() > 1 {
                                        push_ui.selected_commits.remove(pos);
                                    }
                                } else {
                                    push_ui.selected_commits.push(commit.id.clone());
                                    push_ui.anchor_commit = Some(commit.id.clone());
                                }
                            } else if shift {
                                let anchor = push_ui
                                    .anchor_commit
                                    .as_deref()
                                    .and_then(|id| pending.iter().position(|c| c.id == id))
                                    .unwrap_or(0);
                                let cur = pending
                                    .iter()
                                    .position(|c| c.id == commit.id)
                                    .unwrap_or(anchor);
                                let (lo, hi) = if anchor <= cur {
                                    (anchor, cur)
                                } else {
                                    (cur, anchor)
                                };
                                push_ui.selected_commits =
                                    pending[lo..=hi].iter().map(|c| c.id.clone()).collect();
                            } else {
                                push_ui.selected_commits = vec![commit.id.clone()];
                                push_ui.anchor_commit = Some(commit.id.clone());
                            }
                        }
                        if resp.double_clicked() {
                            open_diff_commit = Some(commit.id.clone());
                        }
                    }
                }
            });
    });

    if let Some(next_target) = target_changed_to {
        push_ui.target_branch = next_target.clone();
        reload_pending_for_target(
            model,
            remote,
            branch,
            &next_target,
            set_upstream,
            pending,
            push_ui,
        );
    }
    if let Some(commit_id) = open_diff_commit {
        model.queue(Command::OpenCommitDiff {
            commit: commit_id,
            path: String::new(),
        });
        *close = true;
    }

    // ---- Splitter hairline ----
    ui.painter().rect_filled(splitter_rect, 0.0, p.bg);
    ui.painter().vline(
        splitter_rect.center().x,
        splitter_rect.y_range(),
        Stroke::new(
            if split_drag.hovered() || split_drag.dragged() {
                2.0
            } else {
                1.0
            },
            if split_drag.hovered() || split_drag.dragged() {
                p.accent
            } else {
                p.border_soft
            },
        ),
    );

    // ---- Right Pane: Toolbar + File Tree + Preview + Commit Details ----
    ui.painter().rect_filled(right_rect, 0.0, p.bg);
    let toolbar = Rect::from_min_size(right_rect.min, Vec2::new(right_rect.width(), TOOLBAR_H));
    ui.painter()
        .rect_filled(toolbar, egui::CornerRadius::ZERO, p.sidebar);
    ui.painter().hline(
        toolbar.x_range(),
        toolbar.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );

    let file_rows = build_compressed_tree(&current_files, &push_ui.collapsed_dirs);
    let selected_file_entry = push_ui
        .selected_file
        .as_deref()
        .and_then(|sel| current_files.iter().find(|f| f.path == sel))
        .cloned();
    let has_any_files = !current_files.is_empty();
    let can_jump_source = selected_file_entry
        .as_ref()
        .is_some_and(|f| !f.status.eq_ignore_ascii_case(&'D'));
    let has_dirs = current_files.iter().any(|f| f.path.contains('/'));

    let mut trigger_show_diff = false;
    let mut trigger_jump_source = false;

    // Toolbar left buttons: Diff | Eye | Pencil | Details
    let mut tx = toolbar.left() + 8.0;
    let ty = toolbar.center().y - 10.0;
    let diff_btn = Rect::from_min_size(Pos2::new(tx, ty), Vec2::splat(20.0));
    if toolbar_icon_btn(
        ui,
        theme,
        diff_btn,
        "push-tb-diff",
        Icon::Diff,
        false,
        has_any_files,
        crate::tr!(model, "Show Diff (⌘D)", "显示差异 (⌘D)"),
    ) {
        trigger_show_diff = true;
    }
    tx += 26.0;

    // Vertical divider between Compare and View/Edit/Details
    ui.painter().vline(
        tx - 3.0,
        (toolbar.top() + 6.0)..=(toolbar.bottom() - 6.0),
        Stroke::new(1.0, p.border_soft),
    );

    let eye_btn = Rect::from_min_size(Pos2::new(tx, ty), Vec2::splat(20.0));
    if toolbar_icon_btn(
        ui,
        theme,
        eye_btn,
        "push-tb-eye",
        Icon::Eye,
        push_ui.show_preview,
        has_any_files,
        crate::tr!(model, "Show Diff Preview", "显示差异预览"),
    ) {
        push_ui.show_preview = !push_ui.show_preview;
    }
    tx += 24.0;

    let edit_btn = Rect::from_min_size(Pos2::new(tx, ty), Vec2::splat(20.0));
    if toolbar_icon_btn(
        ui,
        theme,
        edit_btn,
        "push-tb-pencil",
        Icon::Pencil,
        false,
        can_jump_source,
        crate::tr!(model, "Jump to Source (F4)", "跳转到源码 (F4)"),
    ) {
        trigger_jump_source = true;
    }
    tx += 24.0;

    let details_btn = Rect::from_min_size(Pos2::new(tx, ty), Vec2::splat(20.0));
    if toolbar_icon_btn(
        ui,
        theme,
        details_btn,
        "push-tb-details",
        Icon::DockBottom,
        push_ui.show_details,
        true,
        crate::tr!(model, "Show Commit Details", "显示提交详情"),
    ) {
        push_ui.show_details = !push_ui.show_details;
    }

    // Toolbar right buttons: Expand All | Collapse All
    let collapse_btn =
        Rect::from_min_size(Pos2::new(toolbar.right() - 26.0, ty), Vec2::splat(20.0));
    let expand_btn = Rect::from_min_size(Pos2::new(toolbar.right() - 48.0, ty), Vec2::splat(20.0));
    if toolbar_icon_btn(
        ui,
        theme,
        expand_btn,
        "push-tb-expand",
        Icon::ExpandAll,
        false,
        has_dirs,
        crate::tr!(model, "Expand All", "全部展开"),
    ) {
        push_ui.collapsed_dirs.clear();
    }
    if toolbar_icon_btn(
        ui,
        theme,
        collapse_btn,
        "push-tb-collapse",
        Icon::CollapseAll,
        false,
        has_dirs,
        crate::tr!(model, "Collapse All", "全部折叠"),
    ) {
        push_ui.collapsed_dirs = all_compressed_dir_keys(&current_files)
            .into_iter()
            .collect();
    }

    // Keyboard shortcuts in right pane / dialog: Cmd+D & F4
    if !push_ui.editing_target {
        let (cmd_d, f4) = ui.input(|i| {
            (
                (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(Key::D),
                i.key_pressed(Key::F4),
            )
        });
        if cmd_d && has_any_files {
            trigger_show_diff = true;
        }
        if f4 && can_jump_source {
            trigger_jump_source = true;
        }
    }

    // Right pane body splitting: File tree | optional Diff Preview | optional Commit Details
    let right_content = Rect::from_min_max(
        Pos2::new(right_rect.left(), toolbar.bottom()),
        right_rect.max,
    );
    let selected_commit_infos: Vec<&lazecode_git::CommitInfo> = if push_ui.header_selected {
        Vec::new()
    } else {
        pending
            .iter()
            .filter(|c| push_ui.selected_commits.contains(&c.id))
            .collect()
    };
    let show_details_pane = push_ui.show_details && !selected_commit_infos.is_empty();
    let show_preview_pane = push_ui.show_preview && push_ui.selected_file.is_some();

    let details_h = if show_details_pane {
        (right_content.height() * push_ui.details_ratio).clamp(96.0, right_content.height() * 0.45)
    } else {
        0.0
    };
    let preview_h = if show_preview_pane {
        ((right_content.height() - details_h) * 0.44).clamp(90.0, 210.0)
    } else {
        0.0
    };
    let tree_rect = Rect::from_min_max(
        right_content.min,
        Pos2::new(
            right_content.right(),
            (right_content.bottom() - details_h - preview_h).max(right_content.top() + 40.0),
        ),
    );
    let preview_rect = if show_preview_pane {
        Rect::from_min_max(
            Pos2::new(right_content.left(), tree_rect.bottom()),
            Pos2::new(right_content.right(), right_content.bottom() - details_h),
        )
    } else {
        Rect::NOTHING
    };
    let details_rect = if show_details_pane {
        Rect::from_min_max(
            Pos2::new(right_content.left(), right_content.bottom() - details_h),
            right_content.max,
        )
    } else {
        Rect::NOTHING
    };

    // Keyboard nav on file tree
    if push_ui.focus_pane == PushFocusPane::Files
        && !file_rows.is_empty()
        && !push_ui.editing_target
    {
        let (up, down, left, right, enter) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Enter),
            )
        });
        if up || down {
            let cur = push_ui
                .selected_file
                .as_deref()
                .and_then(|sel| file_rows.iter().position(|r| r.key == sel));
            let next = match cur {
                Some(idx) if up => idx.saturating_sub(1),
                Some(idx) if down => (idx + 1).min(file_rows.len() - 1),
                _ => 0,
            };
            push_ui.selected_file = Some(file_rows[next].key.clone());
        } else if let Some(sel) = push_ui.selected_file.as_deref() {
            if let Some(row) = file_rows.iter().find(|r| r.key == sel) {
                if row.is_dir {
                    let open = !push_ui.collapsed_dirs.contains(&row.key);
                    if (left && open) || enter {
                        push_ui.collapsed_dirs.insert(row.key.clone());
                    } else if right && !open {
                        push_ui.collapsed_dirs.remove(&row.key);
                    }
                } else if enter {
                    trigger_show_diff = true;
                }
            }
        }
    }

    // File tree region
    crate::app_ui::region(ui, tree_rect, "push-file-tree", |ui| {
        if files_loading {
            ui.painter().text(
                Pos2::new(tree_rect.left() + 14.0, tree_rect.top() + 18.0),
                Align2::LEFT_CENTER,
                crate::tr!(model, "Loading changed files…", "正在加载变更文件…"),
                FontId::proportional(11.5),
                p.text3,
            );
        } else if let Some(err) = &push_ui.files_error {
            ui.painter().text(
                Pos2::new(tree_rect.left() + 14.0, tree_rect.top() + 18.0),
                Align2::LEFT_CENTER,
                err,
                FontId::proportional(11.5),
                p.rose,
            );
        } else if file_rows.is_empty() {
            ui.painter().text(
                Pos2::new(tree_rect.left() + 14.0, tree_rect.top() + 18.0),
                Align2::LEFT_CENTER,
                crate::tr!(model, "No changed files", "没有变更文件"),
                FontId::proportional(11.5),
                p.text3,
            );
        } else {
            let mut toggle_dir: Option<String> = None;
            let mut double_clicked_file: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("push-files-scroll")
                .auto_shrink([false, false])
                .show_rows(ui, ROW_H, file_rows.len(), |ui, range| {
                    for row_item in &file_rows[range] {
                        let (row, resp) = ui.allocate_exact_size(
                            Vec2::new(tree_rect.width(), ROW_H),
                            Sense::click(),
                        );
                        let is_sel =
                            push_ui.selected_file.as_deref() == Some(row_item.key.as_str());
                        let sel_focused = is_sel && push_ui.focus_pane == PushFocusPane::Files;
                        if is_sel {
                            let bg = if sel_focused {
                                p.jb_accent
                            } else {
                                p.active.gamma_multiply(0.55)
                            };
                            ui.painter().rect_filled(row, egui::CornerRadius::ZERO, bg);
                        } else if resp.hovered() {
                            ui.painter()
                                .rect_filled(row, egui::CornerRadius::ZERO, p.hover);
                        }

                        let indent = 8.0 + row_item.depth as f32 * 14.0;
                        if row_item.is_dir {
                            let open = !push_ui.collapsed_dirs.contains(&row_item.key);
                            draw_chevron(
                                ui.painter(),
                                Pos2::new(row.left() + indent + 4.0, row.center().y),
                                open,
                                if sel_focused {
                                    p.accent_on_fill
                                } else {
                                    p.text3
                                },
                            );
                            paint_icon(
                                ui.painter(),
                                Rect::from_center_size(
                                    Pos2::new(row.left() + indent + 17.0, row.center().y),
                                    Vec2::splat(13.0),
                                ),
                                Icon::Folder,
                                if sel_focused {
                                    p.accent_on_fill
                                } else {
                                    p.text3
                                },
                            );
                            let label_x = row.left() + indent + 28.0;
                            let font = FontId::proportional(12.5);
                            let name_w = text_width(ui.painter(), &row_item.label, font.clone());
                            ui.painter().text(
                                Pos2::new(label_x, row.center().y),
                                Align2::LEFT_CENTER,
                                &row_item.label,
                                font,
                                if sel_focused {
                                    p.accent_on_fill
                                } else {
                                    p.text
                                },
                            );
                            let count = if zh {
                                format!("{} 个文件", row_item.count)
                            } else if row_item.count == 1 {
                                "1 file".to_string()
                            } else {
                                format!("{} files", row_item.count)
                            };
                            ui.painter().text(
                                Pos2::new(label_x + name_w + 8.0, row.center().y),
                                Align2::LEFT_CENTER,
                                count,
                                FontId::proportional(11.5),
                                if sel_focused {
                                    p.accent_on_fill.gamma_multiply(0.8)
                                } else {
                                    p.text3
                                },
                            );
                            if resp.clicked() {
                                push_ui.focus_pane = PushFocusPane::Files;
                                push_ui.selected_file = Some(row_item.key.clone());
                                toggle_dir = Some(row_item.key.clone());
                            }
                        } else if let Some(file) = &row_item.file {
                            let status = file.status.to_ascii_uppercase();
                            let name_color = if sel_focused {
                                p.accent_on_fill
                            } else if status == 'A' || status == '?' || status == 'R' {
                                p.green
                            } else if status == 'D' {
                                p.rose
                            } else {
                                p.blue
                            };
                            paint_icon(
                                ui.painter(),
                                Rect::from_center_size(
                                    Pos2::new(row.left() + indent + 16.0, row.center().y),
                                    Vec2::splat(13.0),
                                ),
                                Icon::File,
                                if sel_focused {
                                    p.accent_on_fill
                                } else {
                                    p.text3
                                },
                            );
                            text_clipped(
                                ui.painter(),
                                Rect::from_min_max(
                                    Pos2::new(row.left() + indent + 27.0, row.top()),
                                    Pos2::new(row.right() - 8.0, row.bottom()),
                                ),
                                &row_item.label,
                                FontId::proportional(12.5),
                                name_color,
                                Align2::LEFT_CENTER,
                            );
                            if resp.clicked() {
                                push_ui.focus_pane = PushFocusPane::Files;
                                push_ui.selected_file = Some(row_item.key.clone());
                            }
                            if resp.double_clicked() {
                                double_clicked_file = Some(row_item.key.clone());
                            }
                        }
                    }
                });
            if let Some(dir) = toggle_dir {
                if !push_ui.collapsed_dirs.remove(&dir) {
                    push_ui.collapsed_dirs.insert(dir);
                }
            }
            if let Some(path) = double_clicked_file {
                push_ui.selected_file = Some(path);
                trigger_show_diff = true;
            }
        }
    });

    // Optional Inline Diff Preview Pane (Eye button)
    if show_preview_pane {
        ui.painter().hline(
            preview_rect.x_range(),
            preview_rect.top() + 0.5,
            Stroke::new(1.0, p.border_soft),
        );
        let path = push_ui.selected_file.as_deref().unwrap_or("");
        let pkey = (selection_key.clone(), path.to_string());
        crate::app_ui::region(ui, preview_rect.shrink(4.0), "push-diff-preview", |ui| {
            if let Some(file_diff) = push_ui.preview_cache.get(&pkey) {
                egui::ScrollArea::both()
                    .id_salt("push-preview-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if file_diff.diff.hunks.is_empty() {
                            ui.label(
                                egui::RichText::new(crate::tr!(
                                    model,
                                    "Binary or empty diff",
                                    "二进制文件或无文本差异"
                                ))
                                .color(p.text3)
                                .size(11.0),
                            );
                            return;
                        }
                        for hunk in &file_diff.diff.hunks {
                            ui.label(
                                egui::RichText::new(&hunk.header)
                                    .font(FontId::monospace(10.5))
                                    .color(p.accent),
                            );
                            for line in &hunk.lines {
                                let (prefix, color) = match line.kind {
                                    lazecode_text::DiffLineKind::Add => ('+', p.green),
                                    lazecode_text::DiffLineKind::Delete => ('-', p.rose),
                                    lazecode_text::DiffLineKind::Context => (' ', p.text2),
                                };
                                ui.label(
                                    egui::RichText::new(format!("{prefix}{}", line.text))
                                        .font(FontId::monospace(10.5))
                                        .color(color),
                                );
                            }
                        }
                    });
            } else if let Some(err) = &push_ui.preview_error {
                ui.label(egui::RichText::new(err).color(p.rose).size(11.0));
            } else {
                ui.label(
                    egui::RichText::new(crate::tr!(
                        model,
                        "Loading diff preview…",
                        "正在加载差异预览…"
                    ))
                    .color(p.text3)
                    .size(11.0),
                );
            }
        });
    }

    // Bottom Commit Details Pane (matching Screenshot 2)
    if show_details_pane {
        ui.painter()
            .rect_filled(details_rect, egui::CornerRadius::ZERO, p.bg);
        ui.painter().hline(
            details_rect.x_range(),
            details_rect.top() + 0.5,
            Stroke::new(1.0, p.border_soft),
        );
        crate::app_ui::region(
            ui,
            details_rect.shrink2(Vec2::new(12.0, 10.0)),
            "push-commit-details",
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("push-details-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if selected_commit_infos.len() == 1 {
                            let c = selected_commit_infos[0];
                            let full_msg = if c.body.trim().is_empty() {
                                c.message.clone()
                            } else {
                                format!("{}\n\n{}", c.message, c.body.trim())
                            };
                            ui.label(
                                egui::RichText::new(full_msg)
                                    .font(FontId::monospace(12.0))
                                    .color(p.text_bright)
                                    .strong(),
                            );
                            ui.add_space(12.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(
                                    egui::RichText::new(format!("{} {}", c.short, c.author))
                                        .font(FontId::proportional(11.5))
                                        .color(p.text2),
                                );
                                if !c.email.is_empty() {
                                    let email_text = format!("<{}>", c.email);
                                    let email_resp = ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&email_text)
                                                .font(FontId::proportional(11.5))
                                                .color(p.blue),
                                        )
                                        .sense(Sense::click()),
                                    );
                                    if email_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if email_resp.clicked() {
                                        ui.ctx().copy_text(c.email.clone());
                                        model.toast(
                                            crate::tr!(model, "Copied email", "已复制邮箱"),
                                            ToastKind::Info,
                                        );
                                    }
                                }
                            });
                            let date_text = if zh {
                                format!("于 {}", format_push_date(c.time, true))
                            } else {
                                format!("on {}", format_push_date(c.time, false))
                            };
                            ui.label(
                                egui::RichText::new(date_text)
                                    .font(FontId::proportional(11.5))
                                    .color(p.text2),
                            );
                        } else {
                            let summary = if zh {
                                format!("已选择 {} 个提交", selected_commit_infos.len())
                            } else {
                                format!("{} commits selected", selected_commit_infos.len())
                            };
                            ui.label(
                                egui::RichText::new(summary)
                                    .font(FontId::proportional(12.0))
                                    .color(p.text_bright)
                                    .strong(),
                            );
                            ui.add_space(6.0);
                            for c in &selected_commit_infos {
                                ui.label(
                                    egui::RichText::new(format!("{}  {}", c.short, c.message))
                                        .font(FontId::monospace(11.0))
                                        .color(p.text2),
                                );
                            }
                        }
                    });
            },
        );
    }

    if trigger_show_diff {
        let file = selected_file_entry
            .as_ref()
            .map(|f| f.path.clone())
            .unwrap_or_default();
        open_diff_for_selection(model, &active_commits, file, close);
    }
    if trigger_jump_source {
        if let (Some(root), Some(file)) = (project_root.as_ref(), selected_file_entry.as_ref()) {
            model.queue(Command::OpenFileAt {
                path: root.join(&file.path),
                line: 0,
                character: 0,
            });
            *close = true;
        }
    }

    // ---- Footer Bar ----
    let footer = Rect::from_min_max(Pos2::new(rect.left(), body.bottom()), rect.max);
    ui.painter()
        .rect_filled(footer, egui::CornerRadius::ZERO, p.sidebar);
    ui.painter().hline(
        footer.x_range(),
        footer.top() + 0.5,
        Stroke::new(1.0, p.border_soft),
    );

    // Help `?` button
    let help_btn = Rect::from_center_size(
        Pos2::new(footer.left() + 26.0, footer.center().y),
        Vec2::splat(22.0),
    );
    let help_resp = ui.interact(
        help_btn,
        ui.scope_id().with("push-help-btn"),
        Sense::click(),
    );
    ui.painter().circle_stroke(
        help_btn.center(),
        10.0,
        Stroke::new(
            1.0,
            if push_ui.help_open || help_resp.hovered() {
                p.text2
            } else {
                p.border
            },
        ),
    );
    ui.painter().text(
        help_btn.center(),
        Align2::CENTER_CENTER,
        "?",
        FontId::proportional(11.5),
        p.text2,
    );
    if help_resp.clicked() {
        push_ui.help_open = !push_ui.help_open;
        push_ui.remote_menu_open = false;
        push_ui.tags_menu_open = false;
        push_ui.push_menu_open = false;
    }

    // `[ ] Push tags: [ All v ]`
    let tags_cb_rect = Rect::from_center_size(
        Pos2::new(help_btn.right() + 24.0, footer.center().y),
        Vec2::splat(16.0),
    );
    let tags_cb = checkbox(ui, tags_cb_rect, *push_tags, theme);
    let tags_lbl = crate::tr!(model, "Push tags:", "推送标签:");
    let tags_lbl_font = FontId::proportional(12.0);
    let tags_lbl_w = text_width(ui.painter(), tags_lbl, tags_lbl_font.clone());
    let tags_lbl_rect = Rect::from_min_size(
        Pos2::new(tags_cb_rect.right() + 6.0, footer.center().y - 11.0),
        Vec2::new(tags_lbl_w + 4.0, 22.0),
    );
    let tags_lbl_resp = ui.interact(
        tags_lbl_rect,
        ui.scope_id().with("push-tags-lbl"),
        Sense::click(),
    );
    if tags_cb.clicked() || tags_lbl_resp.clicked() {
        *push_tags = !*push_tags;
        if !*push_tags {
            push_ui.tags_menu_open = false;
        }
    }
    ui.painter().text(
        Pos2::new(tags_lbl_rect.left(), footer.center().y),
        Align2::LEFT_CENTER,
        tags_lbl,
        tags_lbl_font,
        p.text2,
    );

    let tags_combo_rect = Rect::from_min_size(
        Pos2::new(tags_lbl_rect.right() + 8.0, footer.center().y - 12.0),
        Vec2::new(136.0, 24.0),
    );
    let tags_combo_resp = ui.interact(
        tags_combo_rect,
        ui.scope_id().with("push-tags-combo"),
        Sense::click(),
    );
    let combo_bg = if *push_tags { p.bg } else { p.sidebar };
    let combo_border = if *push_tags {
        if push_ui.tags_menu_open {
            p.accent
        } else {
            p.border
        }
    } else {
        p.border_soft
    };
    ui.painter()
        .rect_filled(tags_combo_rect, egui::CornerRadius::same(4), combo_bg);
    ui.painter().rect_stroke(
        tags_combo_rect,
        egui::CornerRadius::same(4),
        Stroke::new(1.0, combo_border),
        StrokeKind::Inside,
    );
    let tags_mode_label = match push_ui.tags_mode {
        PushTagsMode::All => crate::tr!(model, "All", "全部"),
        PushTagsMode::CurrentBranch => crate::tr!(model, "Current Branch", "当前分支"),
    };
    let combo_fg = if *push_tags { p.text } else { p.text3 };
    ui.painter().text(
        Pos2::new(tags_combo_rect.left() + 8.0, tags_combo_rect.center().y),
        Align2::LEFT_CENTER,
        tags_mode_label,
        FontId::proportional(11.5),
        combo_fg,
    );
    paint_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(tags_combo_rect.right() - 12.0, tags_combo_rect.center().y),
            Vec2::splat(11.0),
        ),
        Icon::ChevronDown,
        combo_fg,
    );
    if *push_tags && tags_combo_resp.clicked() {
        push_ui.tags_menu_open = !push_ui.tags_menu_open;
        push_ui.remote_menu_open = false;
        push_ui.push_menu_open = false;
        push_ui.help_open = false;
    }

    // Cancel + Split Push button
    let push_split_rect = Rect::from_min_size(
        Pos2::new(footer.right() - 118.0, footer.center().y - 13.0),
        Vec2::new(102.0, 26.0),
    );
    let cancel_rect = Rect::from_min_size(
        Pos2::new(push_split_rect.left() - 90.0, footer.center().y - 13.0),
        Vec2::new(82.0, 26.0),
    );

    if let Some(status_msg) = status.as_deref() {
        let status_rect = Rect::from_min_max(
            Pos2::new(tags_combo_rect.right() + 12.0, footer.top() + 4.0),
            Pos2::new(cancel_rect.left() - 10.0, footer.bottom() - 4.0),
        );
        if status_rect.width() > 30.0 {
            text_clipped(
                ui.painter(),
                status_rect,
                status_msg,
                FontId::proportional(10.5),
                p.rose,
                Align2::LEFT_CENTER,
            );
        }
    }

    if secondary_button(
        ui,
        cancel_rect,
        crate::tr!(model, "Cancel", "取消"),
        None,
        theme,
    )
    .clicked()
    {
        *close = true;
    }

    // Split primary button: main area (Push / Force Push) + dropdown chevron
    let split_chev_w = 24.0;
    let push_main_rect = Rect::from_min_max(
        push_split_rect.min,
        Pos2::new(
            push_split_rect.right() - split_chev_w,
            push_split_rect.bottom(),
        ),
    );
    let push_chev_rect = Rect::from_min_max(
        Pos2::new(push_main_rect.right(), push_split_rect.top()),
        push_split_rect.max,
    );
    let push_label = if *force {
        crate::tr!(model, "Force Push", "强制推送")
    } else {
        crate::tr!(model, "Push", "推送")
    };
    let main_resp = ui.interact(
        push_main_rect,
        ui.scope_id().with("push-split-main"),
        Sense::click(),
    );
    let chev_resp = ui.interact(
        push_chev_rect,
        ui.scope_id().with("push-split-chev"),
        Sense::click(),
    );
    let fill = if main_resp.hovered() || chev_resp.hovered() {
        p.accent_hover
    } else {
        p.accent
    };
    ui.painter()
        .rect_filled(push_split_rect, egui::CornerRadius::same(5), fill);
    ui.painter().text(
        push_main_rect.center(),
        Align2::CENTER_CENTER,
        push_label,
        FontId::proportional(12.0),
        p.accent_on_fill,
    );
    ui.painter().vline(
        push_main_rect.right(),
        (push_split_rect.top() + 4.0)..=(push_split_rect.bottom() - 4.0),
        Stroke::new(1.0, p.accent_on_fill.gamma_multiply(0.32)),
    );
    paint_icon(
        ui.painter(),
        Rect::from_center_size(push_chev_rect.center(), Vec2::splat(11.0)),
        Icon::ChevronDown,
        p.accent_on_fill,
    );
    if main_resp.clicked() {
        *confirm = true;
    }
    if chev_resp.clicked() {
        push_ui.push_menu_open = !push_ui.push_menu_open;
        push_ui.remote_menu_open = false;
        push_ui.tags_menu_open = false;
        push_ui.help_open = false;
    }

    // Confirm shortcut: Cmd+Enter (always) or Enter when not editing/navigating files
    if !push_ui.editing_target
        && !push_ui.remote_menu_open
        && !push_ui.tags_menu_open
        && !push_ui.push_menu_open
    {
        let (cmd_enter, plain_enter) = ui.input(|i| {
            (
                (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(Key::Enter),
                i.key_pressed(Key::Enter),
            )
        });
        if cmd_enter || (plain_enter && push_ui.focus_pane == PushFocusPane::Commits) {
            *confirm = true;
        }
    }

    // ---- Popovers rendered on top inside foreground overlay ----
    if push_ui.remote_menu_open && !remotes.is_empty() {
        let menu_w = 210.0;
        let row_h = 24.0;
        let menu_h = (remotes.len() + 1) as f32 * row_h + 12.0;
        let anchor_pos = Pos2::new(
            remote_link_rect.left().min(rect.right() - menu_w - 10.0),
            remote_link_rect.bottom() + 4.0,
        );
        let menu_rect = Rect::from_min_size(anchor_pos, Vec2::new(menu_w, menu_h));
        let mut chosen_remote: Option<String> = None;
        let mut manage_remotes = false;
        egui::Area::new(ui.make_persistent_id("push-remote-menu-area"))
            .order(egui::Order::Tooltip)
            .fixed_pos(menu_rect.min)
            .show(ui.ctx(), |ui| {
                ui.set_min_size(menu_rect.size());
                let (bg_rect, _) = ui.allocate_exact_size(menu_rect.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg_rect, egui::CornerRadius::same(6), p.menu_bg);
                ui.painter().rect_stroke(
                    bg_rect,
                    egui::CornerRadius::same(6),
                    Stroke::new(1.0, p.border),
                    StrokeKind::Inside,
                );
                let mut ry = bg_rect.top() + 5.0;
                for cand in remotes.iter() {
                    let row = Rect::from_min_size(
                        Pos2::new(bg_rect.left() + 4.0, ry),
                        Vec2::new(menu_w - 8.0, row_h),
                    );
                    let resp = ui.interact(
                        row,
                        ui.scope_id().with(("push-rem-item", &cand.name)),
                        Sense::click(),
                    );
                    if resp.hovered() {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                    }
                    if *remote == cand.name {
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.left() + 12.0, row.center().y),
                                Vec2::splat(11.0),
                            ),
                            Icon::Check,
                            p.accent,
                        );
                    }
                    ui.painter().text(
                        Pos2::new(row.left() + 24.0, row.center().y),
                        Align2::LEFT_CENTER,
                        &cand.name,
                        FontId::proportional(11.5),
                        p.text,
                    );
                    if resp.clicked() {
                        chosen_remote = Some(cand.name.clone());
                    }
                    ry += row_h;
                }
                ui.painter().hline(
                    (bg_rect.left() + 8.0)..=(bg_rect.right() - 8.0),
                    ry + 1.0,
                    Stroke::new(1.0, p.border_soft),
                );
                let mgr_row = Rect::from_min_size(
                    Pos2::new(bg_rect.left() + 4.0, ry + 3.0),
                    Vec2::new(menu_w - 8.0, row_h),
                );
                let mgr_resp = ui.interact(
                    mgr_row,
                    ui.scope_id().with("push-rem-manage"),
                    Sense::click(),
                );
                if mgr_resp.hovered() {
                    ui.painter()
                        .rect_filled(mgr_row, egui::CornerRadius::same(4), p.hover);
                }
                ui.painter().text(
                    Pos2::new(mgr_row.left() + 24.0, mgr_row.center().y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Manage Remotes…", "管理远程…"),
                    FontId::proportional(11.5),
                    p.text2,
                );
                if mgr_resp.clicked() {
                    manage_remotes = true;
                }
            });
        if let Some(next_remote) = chosen_remote {
            push_ui.remote_menu_open = false;
            if *remote != next_remote {
                *remote = next_remote;
                let target_b = push_ui.target_branch.clone();
                reload_pending_for_target(
                    model,
                    remote,
                    branch,
                    &target_b,
                    set_upstream,
                    pending,
                    push_ui,
                );
            }
        } else if manage_remotes {
            open_remotes_dialog = true;
        } else if ui.input(|i| i.pointer.any_pressed())
            && ui.input(|i| {
                i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !menu_rect.contains(pos) && !remote_link_rect.contains(pos))
            })
        {
            push_ui.remote_menu_open = false;
        }
    }

    if push_ui.tags_menu_open {
        let menu_w = tags_combo_rect.width();
        let row_h = 24.0;
        let menu_h = 2.0 * row_h + 10.0;
        let menu_rect = Rect::from_min_size(
            Pos2::new(tags_combo_rect.left(), tags_combo_rect.top() - menu_h - 4.0),
            Vec2::new(menu_w, menu_h),
        );
        let mut pick_mode: Option<PushTagsMode> = None;
        egui::Area::new(ui.make_persistent_id("push-tags-menu-area"))
            .order(egui::Order::Tooltip)
            .fixed_pos(menu_rect.min)
            .show(ui.ctx(), |ui| {
                let (bg_rect, _) = ui.allocate_exact_size(menu_rect.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg_rect, egui::CornerRadius::same(6), p.menu_bg);
                ui.painter().rect_stroke(
                    bg_rect,
                    egui::CornerRadius::same(6),
                    Stroke::new(1.0, p.border),
                    StrokeKind::Inside,
                );
                let items = [
                    (PushTagsMode::All, crate::tr!(model, "All", "全部")),
                    (
                        PushTagsMode::CurrentBranch,
                        crate::tr!(model, "Current Branch", "当前分支"),
                    ),
                ];
                let mut ry = bg_rect.top() + 5.0;
                for (mode, label) in items {
                    let row = Rect::from_min_size(
                        Pos2::new(bg_rect.left() + 4.0, ry),
                        Vec2::new(menu_w - 8.0, row_h),
                    );
                    let resp = ui.interact(
                        row,
                        ui.scope_id().with(("push-tag-mode", label)),
                        Sense::click(),
                    );
                    if resp.hovered() {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                    }
                    if push_ui.tags_mode == mode {
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.left() + 12.0, row.center().y),
                                Vec2::splat(11.0),
                            ),
                            Icon::Check,
                            p.accent,
                        );
                    }
                    ui.painter().text(
                        Pos2::new(row.left() + 24.0, row.center().y),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(11.5),
                        p.text,
                    );
                    if resp.clicked() {
                        pick_mode = Some(mode);
                    }
                    ry += row_h;
                }
            });
        if let Some(mode) = pick_mode {
            push_ui.tags_mode = mode;
            push_ui.tags_menu_open = false;
        } else if ui.input(|i| i.pointer.any_pressed())
            && ui.input(|i| {
                i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !menu_rect.contains(pos) && !tags_combo_rect.contains(pos))
            })
        {
            push_ui.tags_menu_open = false;
        }
    }

    if push_ui.push_menu_open {
        let menu_w = 216.0;
        let row_h = 24.0;
        let menu_h = 3.0 * row_h + 14.0;
        let menu_rect = Rect::from_min_size(
            Pos2::new(
                push_split_rect.right() - menu_w,
                push_split_rect.top() - menu_h - 4.0,
            ),
            Vec2::new(menu_w, menu_h),
        );
        let mut do_push_normal = false;
        let mut do_push_force = false;
        let mut toggle_upstream = false;
        egui::Area::new(ui.make_persistent_id("push-split-menu-area"))
            .order(egui::Order::Tooltip)
            .fixed_pos(menu_rect.min)
            .show(ui.ctx(), |ui| {
                let (bg_rect, _) = ui.allocate_exact_size(menu_rect.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg_rect, egui::CornerRadius::same(6), p.menu_bg);
                ui.painter().rect_stroke(
                    bg_rect,
                    egui::CornerRadius::same(6),
                    Stroke::new(1.0, p.border),
                    StrokeKind::Inside,
                );
                let r1 = Rect::from_min_size(
                    Pos2::new(bg_rect.left() + 4.0, bg_rect.top() + 5.0),
                    Vec2::new(menu_w - 8.0, row_h),
                );
                let r1_resp = ui.interact(r1, ui.scope_id().with("pm-push"), Sense::click());
                if r1_resp.hovered() {
                    ui.painter()
                        .rect_filled(r1, egui::CornerRadius::same(4), p.hover);
                }
                ui.painter().text(
                    Pos2::new(r1.left() + 10.0, r1.center().y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Push", "推送"),
                    FontId::proportional(11.5),
                    p.text,
                );
                ui.painter().text(
                    Pos2::new(r1.right() - 10.0, r1.center().y),
                    Align2::RIGHT_CENTER,
                    "\u{2318}\u{21b5}",
                    FontId::proportional(10.5),
                    p.text3,
                );
                if r1_resp.clicked() {
                    do_push_normal = true;
                }

                let r2 = Rect::from_min_size(
                    Pos2::new(bg_rect.left() + 4.0, r1.bottom()),
                    Vec2::new(menu_w - 8.0, row_h),
                );
                let r2_resp = ui.interact(r2, ui.scope_id().with("pm-force"), Sense::click());
                if r2_resp.hovered() {
                    ui.painter()
                        .rect_filled(r2, egui::CornerRadius::same(4), p.hover);
                }
                ui.painter().text(
                    Pos2::new(r2.left() + 10.0, r2.center().y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Force Push (with lease)", "强制推送 (with lease)"),
                    FontId::proportional(11.5),
                    p.amber,
                );
                if r2_resp.clicked() {
                    do_push_force = true;
                }

                ui.painter().hline(
                    (bg_rect.left() + 8.0)..=(bg_rect.right() - 8.0),
                    r2.bottom() + 2.0,
                    Stroke::new(1.0, p.border_soft),
                );

                let r3 = Rect::from_min_size(
                    Pos2::new(bg_rect.left() + 4.0, r2.bottom() + 5.0),
                    Vec2::new(menu_w - 8.0, row_h),
                );
                let r3_resp = ui.interact(r3, ui.scope_id().with("pm-upstream"), Sense::click());
                if r3_resp.hovered() {
                    ui.painter()
                        .rect_filled(r3, egui::CornerRadius::same(4), p.hover);
                }
                if *set_upstream {
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(
                            Pos2::new(r3.left() + 14.0, r3.center().y),
                            Vec2::splat(11.0),
                        ),
                        Icon::Check,
                        p.accent,
                    );
                }
                ui.painter().text(
                    Pos2::new(r3.left() + 26.0, r3.center().y),
                    Align2::LEFT_CENTER,
                    crate::tr!(model, "Set upstream", "建立 upstream"),
                    FontId::proportional(11.5),
                    p.text2,
                );
                if r3_resp.clicked() {
                    toggle_upstream = true;
                }
            });
        if do_push_normal {
            *force = false;
            push_ui.push_menu_open = false;
            *confirm = true;
        } else if do_push_force {
            *force = true;
            push_ui.push_menu_open = false;
            *confirm = true;
        } else if toggle_upstream {
            *set_upstream = !*set_upstream;
        } else if ui.input(|i| i.pointer.any_pressed())
            && ui.input(|i| {
                i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !menu_rect.contains(pos) && !push_chev_rect.contains(pos))
            })
        {
            push_ui.push_menu_open = false;
        }
    }

    if push_ui.help_open {
        let pop_w = 340.0;
        let pop_h = 136.0;
        let pop_rect = Rect::from_min_size(
            Pos2::new(help_btn.left(), help_btn.top() - pop_h - 8.0),
            Vec2::new(pop_w, pop_h),
        );
        egui::Area::new(ui.make_persistent_id("push-help-area"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pop_rect.min)
            .show(ui.ctx(), |ui| {
                let (bg_rect, _) = ui.allocate_exact_size(pop_rect.size(), Sense::click());
                ui.painter()
                    .rect_filled(bg_rect, egui::CornerRadius::same(6), p.menu_bg);
                ui.painter().rect_stroke(
                    bg_rect,
                    egui::CornerRadius::same(6),
                    Stroke::new(1.0, p.border),
                    StrokeKind::Inside,
                );
                let text = crate::tr!(
                    model,
                    "Click remote or target branch link to edit push destination.\nClick a commit to inspect its files & commit details.\nShortcuts: ⌘D Show Diff · F4 Jump to Source · ⌘↵ Push\nUse the Push dropdown arrow for Force Push (with lease) and Set upstream.",
                    "点击远程名或目标分支链接可切换远程或修改目标分支。\n点击提交行可查看该提交的变更文件与详细信息。\n快捷键：⌘D 显示差异 · F4 跳转到源码 · ⌘↵ 推送\n点击 Push 右侧下拉箭头可选择 Force Push 与建立 upstream。"
                );
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = pop_w - 20.0;
                job.append(
                    text,
                    0.0,
                    egui::TextFormat {
                        font_id: FontId::proportional(11.0),
                        color: p.text2,
                        ..Default::default()
                    },
                );
                let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
                ui.painter()
                    .galley(bg_rect.min + Vec2::new(10.0, 10.0), galley, p.text2);
            });
        if ui.input(|i| i.pointer.any_pressed())
            && ui.input(|i| {
                i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !pop_rect.contains(pos) && !help_btn.contains(pos))
            })
        {
            push_ui.help_open = false;
        }
    }

    if open_remotes_dialog {
        *dialog = DialogState::Remotes {
            remotes: remotes.clone(),
            new_name: String::new(),
            new_url: String::new(),
            editing: None,
            error: None,
        };
        *close = false;
        *confirm = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cf(path: &str) -> lazecode_git::CompareFile {
        lazecode_git::CompareFile {
            path: path.to_string(),
            status: 'M',
            additions: 1,
            deletions: 0,
        }
    }

    #[test]
    fn compressed_tree_collapses_single_child_folders_and_counts_files() {
        let files = vec![
            cf("crates/lazecode-app/src/jobs/apply.rs"),
            cf("crates/lazecode-app/src/jobs.rs"),
            cf("crates/lazecode-ui/src/editor/diff.rs"),
        ];
        let rows = build_compressed_tree(&files, &HashSet::new());
        let summary: Vec<(&str, bool, usize, usize)> = rows
            .iter()
            .map(|r| (r.label.as_str(), r.is_dir, r.depth, r.count))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("crates", true, 0, 3),
                ("lazecode-app/src", true, 1, 2),
                ("jobs", true, 2, 1),
                ("apply.rs", false, 3, 0),
                ("jobs.rs", false, 2, 0),
                ("lazecode-ui/src/editor", true, 1, 1),
                ("diff.rs", false, 2, 0),
            ]
        );
    }

    #[test]
    fn push_dialog_renders_and_dispatches_target_and_tag_mode() {
        let mut model = AppModel {
            settings: lazecode_core::Settings::default(),
            projects: Vec::new(),
            active_project: None,
            ui: lazecode_core::UiState::default(),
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
        let mut push_ui = PushDialogUi::with_target("custom-target".to_string());
        push_ui.tags_mode = PushTagsMode::CurrentBranch;
        push_ui.files_cache.insert(
            "abc1234".to_string(),
            vec![cf("crates/lazecode-ui/src/editor/diff.rs")],
        );

        let mut rt = crate::runtime::UiRuntime::default();
        rt.dialog = DialogState::Push {
            remote: "origin".to_string(),
            branch: "main".to_string(),
            set_upstream: true,
            force: false,
            push_tags: true,
            remotes: vec![lazecode_git::RemoteInfo {
                name: "origin".to_string(),
                url: "https://example.com/repo.git".to_string(),
            }],
            pending: vec![lazecode_git::CommitInfo {
                id: "abc1234".to_string(),
                short: "abc1234".to_string(),
                message: "feat: push ui".to_string(),
                body: String::new(),
                author: "Tester".to_string(),
                email: "tester@example.com".to_string(),
                time: 1_763_000_000,
                parents: Vec::new(),
                in_head: Some(true),
                refs: Vec::new(),
                lane: 0,
                lane_count: 1,
                edges: Vec::new(),
            }],
            status: None,
            ui: Box::new(push_ui),
        };

        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![
                    egui::Event::Key {
                        key: Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::COMMAND,
                    },
                    egui::Event::Key {
                        key: Key::Enter,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers: egui::Modifiers::COMMAND,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                crate::app_ui::draw(ui, &mut model, &mut rt);
            },
        );
        output.textures_delta.clear();
        assert!(matches!(rt.dialog, DialogState::None));
        assert!(matches!(
            model.commands.as_slice(),
            [Command::Push {
                remote,
                branch,
                target_branch,
                set_upstream: true,
                force: false,
                push_tags: true,
                tags_mode: PushTagsMode::CurrentBranch,
            }] if remote == "origin" && branch == "main" && target_branch == "custom-target"
        ));
    }
}
