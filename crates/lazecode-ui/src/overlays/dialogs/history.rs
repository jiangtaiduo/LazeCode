//! Local History & Workspace Operation Stack modal dialog (PyCharm-style).

use egui::{
    Align2, Color32, FontId, Pos2, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
use lazecode_core::{
    AppModel, Command, FileChangeRecord, HistoryActionKind, SnapshotState, ToastKind,
};
use lazecode_text::diff::{diff_text, DiffLineKind};

use crate::runtime::{DiffCache, HistoryDialogTab, LocalHistoryDialogState, UiRuntime};
use crate::theme::Theme;
use crate::widgets::{primary_button, secondary_button, text_clipped};

use super::frame;

pub(super) fn draw_local_history_dialog(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    state: &mut LocalHistoryDialogState,
    close: &mut bool,
) {
    let p = theme.palette;
    let zh = model.settings.language.is_zh();
    crate::overlays::dialog_scrim(ui.painter(), screen, theme);
    let width = (screen.width() - 60.0).clamp(740.0, 1080.0);
    let height = (screen.height() - 60.0).clamp(480.0, 700.0);
    let rect = Rect::from_center_size(screen.center(), Vec2::new(width, height));
    frame(ui, rect, theme);

    let store = model.local_history_for(&state.root);
    if !state.loaded {
        state.loaded = true;
        state.entries = if state.scope_rel.is_empty() {
            store.list_entries_for_path("", true)
        } else {
            store.list_entries_for_path(&state.scope_rel, state.include_children)
        };
        if state.selected >= state.entries.len() {
            state.selected = 0;
        }
    }

    let header = crate::overlays::dialog_header(ui.painter(), rect, theme);
    let scope_title = if state.scope_rel.is_empty() {
        model
            .projects
            .iter()
            .find(|proj| proj.active_root() == state.root)
            .map(|proj| proj.name.clone())
            .unwrap_or_else(|| "Workspace".to_string())
    } else {
        state.scope_rel.clone()
    };
    ui.painter().text(
        Pos2::new(header.left() + 16.0, header.center().y),
        Align2::LEFT_CENTER,
        format!(
            "{} — {}",
            if zh {
                "本地历史与操作记录"
            } else {
                "Local History & Operations"
            },
            scope_title
        ),
        FontId::proportional(13.0),
        p.text,
    );

    // Header mode tabs: Timeline | Operation Stack
    let tabs = [
        (
            HistoryDialogTab::Timeline,
            if zh { "历史时间线" } else { "Timeline" },
        ),
        (
            HistoryDialogTab::OperationStack,
            if zh { "撤销/重做栈" } else { "Undo Stack" },
        ),
    ];
    let mut tx = header.right() - 280.0;
    for (tab_kind, label) in tabs {
        let tab_rect = Rect::from_min_size(
            Pos2::new(tx, header.top() + 4.0),
            Vec2::new(96.0, header.height() - 8.0),
        );
        let active = state.tab == tab_kind;
        let resp = ui.interact(
            tab_rect,
            ui.scope_id().with(("lh-tab", label)),
            Sense::click(),
        );
        if resp.hovered() && !active {
            ui.painter()
                .rect_filled(tab_rect, egui::CornerRadius::same(4), p.hover);
        }
        ui.painter().text(
            tab_rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.5),
            if active { p.text } else { p.text2 },
        );
        if active {
            ui.painter().hline(
                (tab_rect.left() + 8.0)..=(tab_rect.right() - 8.0),
                tab_rect.bottom(),
                Stroke::new(2.0, p.accent),
            );
        }
        if resp.clicked() {
            state.tab = tab_kind;
        }
        tx += 100.0;
    }

    if secondary_button(
        ui,
        Rect::from_min_size(
            Pos2::new(header.right() - 72.0, header.center().y - 11.0),
            Vec2::new(58.0, 22.0),
        ),
        if zh { "关闭" } else { "Close" },
        None,
        theme,
    )
    .clicked()
    {
        *close = true;
    }

    let body = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, header.bottom() + 8.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 48.0),
    );
    let split_x = body.left() + (body.width() * 0.40).round();
    let left_rect = Rect::from_min_max(body.min, Pos2::new(split_x - 6.0, body.bottom()));
    let right_rect = Rect::from_min_max(Pos2::new(split_x + 6.0, body.top()), body.max);

    ui.painter()
        .vline(split_x, body.y_range(), Stroke::new(1.0, p.border_soft));

    match state.tab {
        HistoryDialogTab::Timeline => {
            draw_timeline_body(
                ui, model, theme, &store, state, left_rect, right_rect, rect, close,
            );
        }
        HistoryDialogTab::OperationStack => {
            draw_op_stack_body(ui, model, rt, theme, state, left_rect, right_rect);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_timeline_body(
    ui: &mut Ui,
    model: &mut AppModel,
    theme: &Theme,
    store: &lazecode_core::LocalHistoryStore,
    state: &mut LocalHistoryDialogState,
    left_rect: Rect,
    right_rect: Rect,
    dialog_rect: Rect,
    close: &mut bool,
) {
    let p = theme.palette;
    let zh = model.settings.language.is_zh();

    let filter_rect = Rect::from_min_size(left_rect.min, Vec2::new(left_rect.width(), 26.0));
    crate::widgets::input_frame(ui.painter(), filter_rect, false, theme);
    ui.put(
        filter_rect.shrink2(Vec2::new(8.0, 3.0)),
        TextEdit::singleline(&mut state.filter)
            .frame(egui::Frame::NONE)
            .hint_text(if zh {
                "过滤文件名或操作类型…"
            } else {
                "Filter path or action…"
            })
            .font(FontId::proportional(11.5)),
    );

    let q = state.filter.trim().to_lowercase();
    let filtered_indices: Vec<usize> = state
        .entries
        .iter()
        .enumerate()
        .filter(|(_, (entry, change))| {
            if q.is_empty() {
                return true;
            }
            let action_lbl = entry.kind.display_label(zh).to_lowercase();
            let action_en = entry.kind.display_label(false).to_lowercase();
            change.rel_path.to_lowercase().contains(&q)
                || entry.label.to_lowercase().contains(&q)
                || action_lbl.contains(&q)
                || action_en.contains(&q)
        })
        .map(|(i, _)| i)
        .collect();

    // The right pane must follow the *visible* list: after a filter empties the
    // list, the previously selected row is no longer reachable in the left pane
    // but its diff and restore buttons would stay live.
    if !filtered_indices.contains(&state.selected) {
        if let Some(&first) = filtered_indices.first() {
            state.selected = first;
        }
    }
    let visible_selection = filtered_indices
        .contains(&state.selected)
        .then_some(state.selected);

    if let Some(mv) = crate::list_nav::modal_move(ui) {
        let cur_pos = filtered_indices
            .iter()
            .position(|&idx| idx == state.selected);
        if let Some(next_pos) = crate::list_nav::stepped(cur_pos, filtered_indices.len(), mv) {
            state.selected = filtered_indices[next_pos];
        }
    }

    let list_rect = Rect::from_min_max(
        Pos2::new(left_rect.left(), filter_rect.bottom() + 8.0),
        left_rect.max,
    );
    crate::app_ui::region(ui, list_rect, "lh-timeline-list", |ui| {
        ScrollArea::vertical()
            .id_salt("lh-timeline-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if filtered_indices.is_empty() {
                    ui.label(
                        egui::RichText::new(if zh {
                            "暂无匹配的本地历史记录"
                        } else {
                            "No Local History entries yet"
                        })
                        .color(p.text3),
                    );
                    return;
                }
                let row_w = ui.available_width();
                for &idx in &filtered_indices {
                    let (entry, change) = &state.entries[idx];
                    let is_sel = state.selected == idx;
                    let (row, resp) =
                        ui.allocate_exact_size(Vec2::new(row_w, 42.0), Sense::click());
                    if is_sel {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), p.accent_soft);
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(row, egui::CornerRadius::same(4), p.hover);
                    }
                    let kind_label = entry.kind.display_label(zh);
                    let badge_color = action_color(entry.kind, theme);
                    ui.painter().text(
                        Pos2::new(row.left() + 8.0, row.top() + 12.0),
                        Align2::LEFT_CENTER,
                        kind_label,
                        FontId::proportional(11.5),
                        badge_color,
                    );
                    let time_text = format_timestamp(entry.timestamp_ms);
                    ui.painter().text(
                        Pos2::new(row.right() - 8.0, row.top() + 12.0),
                        Align2::RIGHT_CENTER,
                        time_text,
                        FontId::monospace(10.0),
                        p.text3,
                    );
                    let subtitle = if let Some(old_rel) = &change.old_rel_path {
                        format!("{old_rel} → {}", change.rel_path)
                    } else if !entry.label.is_empty() && state.scope_rel.is_empty() {
                        format!("{} · {}", change.rel_path, entry.label)
                    } else {
                        change.rel_path.clone()
                    };
                    text_clipped(
                        ui.painter(),
                        Rect::from_min_max(
                            Pos2::new(row.left() + 8.0, row.top() + 20.0),
                            Pos2::new(row.right() - 8.0, row.bottom() - 2.0),
                        ),
                        &subtitle,
                        FontId::monospace(10.5),
                        if is_sel { p.text } else { p.text2 },
                        Align2::LEFT_CENTER,
                    );
                    if resp.clicked() {
                        state.selected = idx;
                    }
                }
            });
    });

    // Right pane: toggle comparison mode + line diff preview.
    let top_bar = Rect::from_min_size(right_rect.min, Vec2::new(right_rect.width(), 26.0));
    let toggle_label = if state.compare_with_current {
        if zh {
            "对比：操作前 ↔ 当前磁盘"
        } else {
            "Mode: Before ↔ Current File"
        }
    } else if zh {
        "对比：操作前 ↔ 操作后"
    } else {
        "Mode: Before ↔ After"
    };
    if secondary_button(
        ui,
        Rect::from_min_size(top_bar.min, Vec2::new(210.0, 24.0)),
        toggle_label,
        None,
        theme,
    )
    .clicked()
    {
        state.compare_with_current = !state.compare_with_current;
    }

    let diff_area = Rect::from_min_max(
        Pos2::new(right_rect.left(), top_bar.bottom() + 8.0),
        right_rect.max,
    );
    ui.painter()
        .rect_filled(diff_area, egui::CornerRadius::same(4), p.surface_sunken);

    if let Some((entry, change)) = visible_selection.and_then(|idx| state.entries.get(idx)) {
        let key = (
            entry.id,
            change.rel_path.clone(),
            state.compare_with_current,
        );
        if state
            .diff_cache
            .as_ref()
            .is_none_or(|cache| cache.key != key)
        {
            let (left, right, note) =
                resolve_diff_texts(store, &state.root, change, state.compare_with_current, zh);
            state.diff_cache = Some(DiffCache {
                key,
                left,
                right,
                note,
            });
        }
        let cache = state
            .diff_cache
            .as_ref()
            .expect("diff cache populated for the selected row");
        draw_diff_preview(
            ui,
            theme,
            diff_area,
            &cache.left,
            &cache.right,
            cache.note.as_deref(),
        );

        let bottom_y = dialog_rect.bottom() - 38.0;
        let can_restore_before = !matches!(change.before, SnapshotState::TooLarge { .. });
        if primary_button(
            ui,
            Rect::from_min_size(
                Pos2::new(right_rect.left(), bottom_y),
                Vec2::new(146.0, 26.0),
            ),
            if change.old_rel_path.is_some() {
                // Rename/move entries revert by moving the path, not by removing it.
                if zh {
                    "移回原路径"
                } else {
                    "Move Back"
                }
            } else if matches!(change.before, SnapshotState::Missing) {
                if zh {
                    "恢复前态（删除）"
                } else {
                    "Revert (Delete)"
                }
            } else if zh {
                "恢复到此操作前"
            } else {
                "Revert to Before"
            },
            None,
            can_restore_before,
            theme,
        )
        .clicked()
            && can_restore_before
        {
            model.queue(Command::RestoreLocalHistory {
                root: state.root.clone(),
                entry_id: entry.id,
                rel_path: change.rel_path.clone(),
                before_side: true,
            });
            *close = true;
        }

        let has_after = change.old_rel_path.is_some()
            || !matches!(
                change.after,
                SnapshotState::Missing | SnapshotState::TooLarge { .. }
            );
        if has_after
            && secondary_button(
                ui,
                Rect::from_min_size(
                    Pos2::new(right_rect.left() + 156.0, bottom_y),
                    Vec2::new(146.0, 26.0),
                ),
                if zh {
                    "恢复到此操作后"
                } else {
                    "Restore After"
                },
                None,
                theme,
            )
            .clicked()
        {
            model.queue(Command::RestoreLocalHistory {
                root: state.root.clone(),
                entry_id: entry.id,
                rel_path: change.rel_path.clone(),
                before_side: false,
            });
            *close = true;
        }
    } else {
        ui.painter().text(
            diff_area.center(),
            Align2::CENTER_CENTER,
            if zh {
                "选择左侧历史条目查看差异与恢复"
            } else {
                "Select a snapshot to inspect diff and revert"
            },
            FontId::proportional(12.0),
            p.text3,
        );
    }
}

fn draw_op_stack_body(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    state: &mut LocalHistoryDialogState,
    left_rect: Rect,
    right_rect: Rect,
) {
    let p = theme.palette;
    let zh = model.settings.language.is_zh();
    // Only the rendered text is needed here: cloning the entries each frame would
    // deep-copy inline snapshot bytes (up to 2 MiB per deleted file).
    let project_ops = model
        .projects
        .iter()
        .find(|proj| proj.active_root() == state.root)
        .map(|proj| {
            let rows = |stack: &[lazecode_core::WorkspaceOperationEntry]| {
                stack
                    .iter()
                    .rev()
                    .map(|entry| (entry.summary(zh), entry.timestamp_ms))
                    .collect::<Vec<_>>()
            };
            (rows(&proj.op_history.undo), rows(&proj.op_history.redo))
        });
    let (undo_rows, redo_rows) = project_ops.unwrap_or_default();
    let top_undo_summary = undo_rows.first().map(|(summary, _)| summary.as_str());
    let top_redo_summary = redo_rows.first().map(|(summary, _)| summary.as_str());

    let btn_row = Rect::from_min_size(left_rect.min, Vec2::new(left_rect.width(), 28.0));
    if primary_button(
        ui,
        Rect::from_min_size(btn_row.min, Vec2::new(112.0, 26.0)),
        if zh { "撤销最近一步" } else { "Undo Top" },
        None,
        top_undo_summary.is_some(),
        theme,
    )
    .clicked()
        && top_undo_summary.is_some()
    {
        match model.undo_workspace_operation() {
            Ok(msg) => {
                model.toast(msg, ToastKind::Success);
                state.diff_cache = None;
                state.loaded = false;
            }
            Err(err) => model.toast(err, ToastKind::Warning),
        }
    }
    let redo_rect = Rect::from_min_size(
        Pos2::new(btn_row.left() + 120.0, btn_row.top()),
        Vec2::new(112.0, 26.0),
    );
    let redo_clicked = ui
        .add_enabled_ui(top_redo_summary.is_some(), |ui| {
            secondary_button(
                ui,
                redo_rect,
                if zh { "重做最近一步" } else { "Redo Top" },
                None,
                theme,
            )
        })
        .inner
        .clicked();
    if redo_clicked && top_redo_summary.is_some() {
        match model.redo_workspace_operation() {
            Ok(msg) => {
                model.toast(msg, ToastKind::Success);
                state.diff_cache = None;
                state.loaded = false;
            }
            Err(err) => model.toast(err, ToastKind::Warning),
        }
    }

    let list_rect = Rect::from_min_max(
        Pos2::new(left_rect.left(), btn_row.bottom() + 8.0),
        left_rect.max,
    );
    crate::app_ui::region(ui, list_rect, "lh-opstack-list", |ui| {
        ScrollArea::vertical()
            .id_salt("lh-opstack-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let w = ui.available_width();
                ui.label(
                    egui::RichText::new(if zh {
                        format!("可撤销栈（{}）", undo_rows.len())
                    } else {
                        format!("Undo Stack ({})", undo_rows.len())
                    })
                    .size(11.0)
                    .color(p.text3),
                );
                if undo_rows.is_empty() {
                    ui.label(
                        egui::RichText::new(if zh {
                            "  当前没有可撤销的工作区操作"
                        } else {
                            "  Empty"
                        })
                        .size(11.0)
                        .color(p.text3),
                    );
                } else {
                    for (summary, timestamp_ms) in &undo_rows {
                        let (row, _) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::hover());
                        ui.painter().text(
                            Pos2::new(row.left() + 8.0, row.center().y),
                            Align2::LEFT_CENTER,
                            summary,
                            FontId::proportional(12.0),
                            p.text,
                        );
                        ui.painter().text(
                            Pos2::new(row.right() - 8.0, row.center().y),
                            Align2::RIGHT_CENTER,
                            format_timestamp(*timestamp_ms),
                            FontId::monospace(10.0),
                            p.text3,
                        );
                    }
                }
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(if zh {
                        format!("可重做栈（{}）", redo_rows.len())
                    } else {
                        format!("Redo Stack ({})", redo_rows.len())
                    })
                    .size(11.0)
                    .color(p.text3),
                );
                if redo_rows.is_empty() {
                    ui.label(
                        egui::RichText::new(if zh { "  空" } else { "  Empty" })
                            .size(11.0)
                            .color(p.text3),
                    );
                } else {
                    for (summary, timestamp_ms) in &redo_rows {
                        let (row, _) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::hover());
                        ui.painter().text(
                            Pos2::new(row.left() + 8.0, row.center().y),
                            Align2::LEFT_CENTER,
                            summary,
                            FontId::proportional(12.0),
                            p.text2,
                        );
                        ui.painter().text(
                            Pos2::new(row.right() - 8.0, row.center().y),
                            Align2::RIGHT_CENTER,
                            format_timestamp(*timestamp_ms),
                            FontId::monospace(10.0),
                            p.text3,
                        );
                    }
                }
            });
    });

    ui.painter()
        .rect_filled(right_rect, egui::CornerRadius::same(4), p.surface_sunken);
    let guide = if zh {
        "工作区操作栈记录当前会话内的新建、重命名、移动、复制、废纸篓删除，以及全局替换和 LSP 跨文件符号重命名。\n\n• 切换到「历史时间线」可跨重启查看保存、放弃更改前（Before Discard）、冲突解决前后与外部改动的完整历史并逐文件恢复。\n• 在文件树聚焦时直接按 ⌘Z / ⌘⇧Z 也可触发最近一步工作区撤销 / 重做。"
    } else {
        "The Workspace Operation Stack tracks creates, renames, moves, copies, Trash deletions, Replace in Files, and multi-file LSP renames in the current session.\n\n• Switch to Timeline to browse persistent file snapshots across restarts (Saves, Before Discard, Conflict Resolve, External Changes) and revert any file.\n• Pressing ⌘Z / ⌘⇧Z while focused in the File Tree triggers Workspace Undo / Redo directly."
    };
    super::paint_wrapped_text(
        ui,
        right_rect.shrink(14.0),
        guide,
        FontId::proportional(12.0),
        p.text2,
    );
    let _ = rt;
}

fn resolve_diff_texts(
    store: &lazecode_core::LocalHistoryStore,
    root: &Path,
    change: &FileChangeRecord,
    compare_with_current: bool,
    zh: bool,
) -> (String, String, Option<String>) {
    let state_desc = |state: &SnapshotState| -> (String, Option<String>) {
        match state {
            // For a rename/move the "missing" side is simply the other name, so
            // name it instead of implying the content was deleted.
            SnapshotState::Missing => (
                String::new(),
                Some(match (&change.old_rel_path, zh) {
                    (Some(old), true) => format!("（当时位于 {old}）"),
                    (Some(old), false) => format!("(was at {old})"),
                    (None, true) => "（文件不存在）".to_string(),
                    (None, false) => "(missing)".to_string(),
                }),
            ),
            SnapshotState::Dir => (
                String::new(),
                Some(if zh { "（目录）" } else { "(directory)" }.to_string()),
            ),
            SnapshotState::TooLarge { size } => (
                String::new(),
                Some(if zh {
                    format!("文件超过快照大小限制（{size} 字节）")
                } else {
                    format!("File exceeds snapshot limit ({size} bytes)")
                }),
            ),
            SnapshotState::Blob {
                is_binary: true,
                size,
                ..
            } => (
                String::new(),
                Some(if zh {
                    format!("二进制文件（{size} 字节）")
                } else {
                    format!("Binary file ({size} bytes)")
                }),
            ),
            SnapshotState::Blob { .. } => (store.read_blob_text(state).unwrap_or_default(), None),
        }
    };

    let (before_text, before_note) = state_desc(&change.before);
    if compare_with_current {
        let abs = root.join(&change.rel_path);
        let after_text = if abs.is_file() {
            std::fs::read(&abs)
                .ok()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let note = if !abs.exists() {
            Some(
                if zh {
                    "当前工作区中该路径不存在"
                } else {
                    "Path does not currently exist on disk"
                }
                .to_string(),
            )
        } else {
            before_note
        };
        (before_text, after_text, note)
    } else {
        let (after_text, after_note) = state_desc(&change.after);
        (before_text, after_text, before_note.or(after_note))
    }
}

fn draw_diff_preview(
    ui: &mut Ui,
    theme: &Theme,
    rect: Rect,
    old_text: &str,
    new_text: &str,
    note: Option<&str>,
) {
    let p = theme.palette;
    let diff = diff_text(old_text, new_text);
    crate::app_ui::region(ui, rect.shrink(6.0), "lh-diff-view", |ui| {
        ScrollArea::both()
            .id_salt("lh-diff-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(note) = note {
                    if diff.hunks.is_empty() {
                        ui.label(egui::RichText::new(note).color(p.text3).size(11.5));
                        return;
                    }
                }
                if diff.hunks.is_empty() {
                    let preview_lines: Vec<&str> = new_text.lines().take(200).collect();
                    if preview_lines.is_empty() {
                        ui.label(
                            egui::RichText::new("(no text diff)")
                                .color(p.text3)
                                .size(11.5),
                        );
                    } else {
                        for (i, line) in preview_lines.iter().enumerate() {
                            paint_diff_row(
                                ui,
                                theme,
                                None,
                                Some((i + 1) as u32),
                                DiffLineKind::Context,
                                line,
                            );
                        }
                    }
                    return;
                }
                for hunk in &diff.hunks {
                    ui.label(
                        egui::RichText::new(&hunk.header)
                            .font(FontId::monospace(10.5))
                            .color(p.accent),
                    );
                    for line in &hunk.lines {
                        paint_diff_row(
                            ui,
                            theme,
                            line.old_lineno,
                            line.new_lineno,
                            line.kind,
                            &line.text,
                        );
                    }
                }
            });
    });
}

fn paint_diff_row(
    ui: &mut Ui,
    theme: &Theme,
    old_no: Option<u32>,
    new_no: Option<u32>,
    kind: DiffLineKind,
    text: &str,
) {
    let p = theme.palette;
    let w = ui.available_width().max(400.0);
    let (row, _) = ui.allocate_exact_size(Vec2::new(w, 17.0), Sense::hover());
    let bg = match kind {
        DiffLineKind::Add => Some(p.diff_add),
        DiffLineKind::Delete => Some(p.diff_del),
        DiffLineKind::Context => None,
    };
    if let Some(bg) = bg {
        ui.painter().rect_filled(row, egui::CornerRadius::ZERO, bg);
    }
    let prefix = match kind {
        DiffLineKind::Add => "+",
        DiffLineKind::Delete => "-",
        DiffLineKind::Context => " ",
    };
    let old_s = old_no.map_or_else(|| "   ".to_string(), |n| format!("{n:>3}"));
    let new_s = new_no.map_or_else(|| "   ".to_string(), |n| format!("{n:>3}"));
    let clean_text = text.trim_end_matches(['\r', '\n']);
    let col = match kind {
        DiffLineKind::Add => p.green,
        DiffLineKind::Delete => p.rose,
        DiffLineKind::Context => p.text2,
    };
    ui.painter().text(
        Pos2::new(row.left() + 4.0, row.center().y),
        Align2::LEFT_CENTER,
        format!("{old_s} {new_s} {prefix} {clean_text}"),
        FontId::monospace(11.0),
        col,
    );
    let _ = StrokeKind::Inside;
}

fn action_color(kind: HistoryActionKind, theme: &Theme) -> Color32 {
    let p = theme.palette;
    match kind {
        HistoryActionKind::Delete
        | HistoryActionKind::BeforeDiscard
        | HistoryActionKind::BeforeRollback => p.rose,
        HistoryActionKind::CreateFile | HistoryActionKind::CreateDir | HistoryActionKind::Copy => {
            p.green
        }
        HistoryActionKind::Save | HistoryActionKind::RevertHistory => p.accent,
        _ => p.amber,
    }
}

fn format_timestamp(ts_ms: u64) -> String {
    let secs = (ts_ms / 1000) as i64;
    let mut local = libc::tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null_mut(),
    };
    let t = secs as libc::time_t;
    #[cfg(unix)]
    unsafe {
        if !libc::localtime_r(&t, &mut local).is_null() {
            return format!(
                "{:02}-{:02} {:02}:{:02}:{:02}",
                local.tm_mon + 1,
                local.tm_mday,
                local.tm_hour,
                local.tm_min,
                local.tm_sec
            );
        }
    }
    let tod = secs.rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        tod / 3_600,
        (tod % 3_600) / 60,
        tod % 60
    )
}

use std::path::Path;
