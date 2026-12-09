//! Three-way conflict editor (ours | editable result | theirs) shown in the
//! dedicated conflict dialog.

use egui::{Align2, Color32, FontId, Key, Pos2, Rect, ScrollArea, Stroke, TextEdit, Ui, Vec2};
use lazecode_core::{AppModel, Command, ToastKind};

use crate::theme::Theme;
use crate::widgets::{primary_button, secondary_button};

struct ConflictBlock {
    start_byte: usize,
    end_byte: usize,
    start_line: usize,
    ours: String,
    theirs: String,
}

fn parse_conflicts(text: &str) -> Vec<ConflictBlock> {
    let mut blocks = Vec::new();
    let mut offset = 0usize;

    enum State {
        Outside,
        InOurs {
            start_byte: usize,
            start_line: usize,
            ours: String,
        },
        InBase {
            start_byte: usize,
            start_line: usize,
            ours: String,
        },
        InTheirs {
            start_byte: usize,
            start_line: usize,
            ours: String,
            theirs: String,
        },
    }

    let mut state = State::Outside;
    for (line_no, segment) in text.split_inclusive('\n').enumerate() {
        let len = segment.len();
        let trimmed = segment.trim_end_matches(['\r', '\n']);
        state = match state {
            State::Outside => {
                if trimmed.starts_with("<<<<<<<") {
                    State::InOurs {
                        start_byte: offset,
                        start_line: line_no,
                        ours: String::new(),
                    }
                } else {
                    State::Outside
                }
            }
            State::InOurs {
                start_byte,
                start_line,
                mut ours,
            } => {
                if trimmed.starts_with("|||||||") {
                    State::InBase {
                        start_byte,
                        start_line,
                        ours,
                    }
                } else if trimmed.starts_with("=======") {
                    State::InTheirs {
                        start_byte,
                        start_line,
                        ours,
                        theirs: String::new(),
                    }
                } else {
                    ours.push_str(segment);
                    State::InOurs {
                        start_byte,
                        start_line,
                        ours,
                    }
                }
            }
            State::InBase {
                start_byte,
                start_line,
                ours,
            } => {
                if trimmed.starts_with("=======") {
                    State::InTheirs {
                        start_byte,
                        start_line,
                        ours,
                        theirs: String::new(),
                    }
                } else {
                    State::InBase {
                        start_byte,
                        start_line,
                        ours,
                    }
                }
            }
            State::InTheirs {
                start_byte,
                start_line,
                ours,
                mut theirs,
            } => {
                if trimmed.starts_with(">>>>>>>") {
                    blocks.push(ConflictBlock {
                        start_byte,
                        end_byte: offset + len,
                        start_line,
                        ours,
                        theirs,
                    });
                    State::Outside
                } else {
                    theirs.push_str(segment);
                    State::InTheirs {
                        start_byte,
                        start_line,
                        ours,
                        theirs,
                    }
                }
            }
        };
        offset += len;
    }
    blocks
}

/// Find the 0-based line range in `side_text` matching `snippet` (used to highlight
/// the active conflict chunk inside Ours / Theirs).
fn find_snippet_lines(side_text: &str, snippet: &str) -> Option<(usize, usize)> {
    let needle = snippet.trim_end_matches(['\r', '\n']);
    if needle.is_empty() {
        return None;
    }
    let pos = side_text.find(needle)?;
    let start_line = side_text[..pos].bytes().filter(|&b| b == b'\n').count();
    let span_lines = needle.bytes().filter(|&b| b == b'\n').count() + 1;
    Some((start_line, start_line + span_lines))
}

#[allow(clippy::too_many_arguments)]
fn draw_side_pane(
    ui: &mut Ui,
    theme: &Theme,
    rect: Rect,
    title: &str,
    title_color: Color32,
    text: &str,
    highlight_lines: Option<(usize, usize)>,
    tint: Color32,
    font: &FontId,
    scroll_salt: &'static str,
    target_scroll_frac: Option<f32>,
) -> f32 {
    let p = theme.palette;
    let head = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 26.0));
    ui.painter().rect_filled(head, 0.0, p.panel2);
    ui.painter().text(
        Pos2::new(head.left() + 12.0, head.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(10.5),
        title_color,
    );
    let body = Rect::from_min_max(Pos2::new(rect.left(), head.bottom()), rect.max);
    let lines: Vec<&str> = if text.is_empty() {
        vec![""]
    } else {
        text.lines().collect()
    };
    let row_h = 16.0f32;
    let mut out_frac = 0.0f32;
    crate::app_ui::region(ui, body, scroll_salt, |ui| {
        let mut area = ScrollArea::vertical()
            .id_salt((scroll_salt, "area"))
            .auto_shrink([false, false]);
        if let Some(frac) = target_scroll_frac {
            let max_y = (lines.len() as f32 * row_h - body.height()).max(0.0);
            area = area.vertical_scroll_offset(frac.clamp(0.0, 1.0) * max_y);
        }
        let scroll = area.show_rows(ui, row_h, lines.len(), |ui, range| {
            let gutter_w = 36.0;
            for i in range {
                let (row, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width().max(body.width()), row_h),
                    egui::Sense::hover(),
                );
                let highlighted = highlight_lines.is_some_and(|(a, b)| i >= a && i < b);
                if highlighted {
                    ui.painter().rect_filled(row, 0.0, tint);
                }
                ui.painter().text(
                    Pos2::new(row.left() + gutter_w - 6.0, row.center().y),
                    Align2::RIGHT_CENTER,
                    format!("{}", i + 1),
                    FontId::monospace(9.5),
                    if highlighted { title_color } else { p.text3 },
                );
                crate::widgets::text_clipped(
                    ui.painter(),
                    Rect::from_min_max(
                        Pos2::new(row.left() + gutter_w + 4.0, row.top()),
                        Pos2::new(row.right() - 6.0, row.bottom()),
                    ),
                    lines[i],
                    font.clone(),
                    if highlighted { p.text_bright } else { p.text2 },
                    Align2::LEFT_CENTER,
                );
            }
        });
        let max_y = (scroll.content_size.y - scroll.inner_rect.height()).max(0.0);
        out_frac = if max_y > 1.0 {
            (scroll.state.clamped_offset().y / max_y).clamp(0.0, 1.0)
        } else {
            0.0
        };
    });
    out_frac
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_conflict_tool(
    ui: &mut Ui,
    model: &mut AppModel,
    theme: &Theme,
    rect: Rect,
    path: &mut str,
    ours: &mut str,
    theirs: &mut str,
    worktree: &mut String,
    close: &mut bool,
) {
    let p = theme.palette;
    let zh = model.settings.language.is_zh();
    let font = FontId::monospace(10.5);

    let blocks = parse_conflicts(worktree);
    let total_conflicts = blocks.len();
    let count_conflicts = if total_conflicts > 0 {
        total_conflicts
    } else {
        worktree.matches("<<<<<<<").count()
    };

    let active_key = ui.scope_id().with("active-conflict-idx");
    let mut active_idx = ui
        .data(|d| d.get_temp::<usize>(active_key))
        .unwrap_or(0)
        .min(total_conflicts.saturating_sub(1));

    // Top action bar
    let header_rect = crate::overlays::dialog_header(ui.painter(), rect, theme);

    crate::icons::paint(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(header_rect.left() + 18.0, header_rect.center().y),
            Vec2::splat(14.0),
        ),
        crate::icons::Icon::Bolt,
        p.amber,
    );
    ui.painter().text(
        Pos2::new(header_rect.left() + 30.0, header_rect.center().y),
        Align2::LEFT_CENTER,
        format!(
            "{} — {}",
            if zh {
                "三方冲突解决"
            } else {
                "3-Way Merge Tool"
            },
            path
        ),
        FontId::proportional(12.0),
        p.text,
    );

    let mut btn_x = header_rect.right() - 16.0;

    // Close / Cancel
    btn_x -= 64.0;
    let cancel_rect = Rect::from_min_size(
        Pos2::new(btn_x, header_rect.center().y - 11.0),
        Vec2::new(60.0, 22.0),
    );
    if secondary_button(
        ui,
        cancel_rect,
        if zh { "取消" } else { "Cancel" },
        None,
        theme,
    )
    .clicked()
    {
        *close = true;
    }
    btn_x -= 8.0;

    // Mark as resolved button
    btn_x -= 144.0;
    let save_rect = Rect::from_min_size(
        Pos2::new(btn_x, header_rect.center().y - 11.0),
        Vec2::new(140.0, 22.0),
    );
    let save_label = if count_conflicts == 0 {
        if zh {
            "✓ 保存并标记解决".to_string()
        } else {
            "✓ Save & Mark Resolved".to_string()
        }
    } else if zh {
        format!("标记解决 (剩余 {count_conflicts})")
    } else {
        format!("Resolve ({count_conflicts} left)")
    };
    if primary_button(
        ui,
        save_rect,
        &save_label,
        None,
        count_conflicts == 0,
        theme,
    )
    .clicked()
        && count_conflicts == 0
    {
        if let Some(active) = model.active_project {
            let root = model.projects[active].active_root().to_path_buf();
            let store = model.local_history_for(&root);
            let abs = root.join(&*path);
            let (_, before_bytes) = lazecode_core::LocalHistoryStore::capture_disk_path(&abs);
            let rel = store.rel_path(&abs);
            match lazecode_git::mark_conflict_resolved(&root, path, Some(worktree)) {
                Ok(()) => {
                    let after_bytes = Some(worktree.as_bytes().to_vec());
                    let _ = store.record(
                        lazecode_core::HistoryActionKind::ConflictResolved,
                        rel.clone(),
                        vec![
                            lazecode_core::local_history::PendingHistoryChange::for_bytes(
                                rel,
                                None,
                                before_bytes,
                                after_bytes,
                            ),
                        ],
                    );
                    model.queue(Command::ReloadGit);
                    model.queue(Command::RefreshLog);
                    model.toast(
                        if zh {
                            format!("已解决 {path}")
                        } else {
                            format!("Resolved {path}")
                        },
                        ToastKind::Info,
                    );
                    *close = true;
                }
                Err(error) => {
                    model.toast(
                        if zh {
                            format!("无法标记解决: {error}")
                        } else {
                            format!("Could not mark resolved: {error}")
                        },
                        ToastKind::Error,
                    );
                }
            }
        }
    }
    btn_x -= 8.0;

    btn_x -= 114.0;
    let theirs_rect = Rect::from_min_size(
        Pos2::new(btn_x, header_rect.center().y - 11.0),
        Vec2::new(110.0, 22.0),
    );
    if secondary_button(
        ui,
        theirs_rect,
        if zh {
            "全部采用对方 ▶"
        } else {
            "Accept Theirs ▶"
        },
        None,
        theme,
    )
    .clicked()
    {
        *worktree = theirs.to_owned();
    }
    btn_x -= 8.0;

    btn_x -= 114.0;
    let ours_rect = Rect::from_min_size(
        Pos2::new(btn_x, header_rect.center().y - 11.0),
        Vec2::new(110.0, 22.0),
    );
    if secondary_button(
        ui,
        ours_rect,
        if zh {
            "◀ 全部采用我方"
        } else {
            "◀ Accept Ours"
        },
        None,
        theme,
    )
    .clicked()
    {
        *worktree = ours.to_owned();
    }

    // Conflict navigation & per-chunk action bar (28px)
    let nav_bar = Rect::from_min_size(
        Pos2::new(rect.left(), header_rect.bottom()),
        Vec2::new(rect.width(), 28.0),
    );
    ui.painter().rect_filled(nav_bar, 0.0, p.panel);
    ui.painter().hline(
        nav_bar.x_range(),
        nav_bar.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );

    let mut nx = nav_bar.left() + 12.0;
    let prev_rect = Rect::from_min_size(
        Pos2::new(nx, nav_bar.center().y - 10.0),
        Vec2::new(72.0, 20.0),
    );
    let can_nav = total_conflicts > 1;
    let f7_prev = ui.input(|i| i.modifiers.shift && i.key_pressed(Key::F7));
    let f7_next = !f7_prev && ui.input(|i| i.key_pressed(Key::F7));
    let mut jump_frac: Option<f32> = None;

    if (secondary_button(
        ui,
        prev_rect,
        if zh { "◀ 上一处" } else { "◀ Prev" },
        None,
        theme,
    )
    .clicked()
        || f7_prev)
        && total_conflicts > 0
    {
        active_idx = if active_idx == 0 {
            total_conflicts - 1
        } else {
            active_idx - 1
        };
        jump_frac =
            Some(blocks[active_idx].start_line as f32 / worktree.lines().count().max(1) as f32);
    }
    let _ = can_nav;
    nx += 78.0;

    let next_rect = Rect::from_min_size(
        Pos2::new(nx, nav_bar.center().y - 10.0),
        Vec2::new(72.0, 20.0),
    );
    if (secondary_button(
        ui,
        next_rect,
        if zh { "下一处 ▶" } else { "Next ▶" },
        None,
        theme,
    )
    .clicked()
        || f7_next)
        && total_conflicts > 0
    {
        active_idx = (active_idx + 1) % total_conflicts;
        jump_frac =
            Some(blocks[active_idx].start_line as f32 / worktree.lines().count().max(1) as f32);
    }
    nx += 82.0;

    let badge_text = if total_conflicts == 0 {
        if zh {
            "✓ 无冲突块".to_string()
        } else {
            "✓ No conflict blocks".to_string()
        }
    } else if zh {
        format!("冲突 {} / {}", active_idx + 1, total_conflicts)
    } else {
        format!("Conflict {} / {}", active_idx + 1, total_conflicts)
    };
    ui.painter().text(
        Pos2::new(nx, nav_bar.center().y),
        Align2::LEFT_CENTER,
        &badge_text,
        FontId::proportional(10.5),
        if total_conflicts == 0 {
            p.green
        } else {
            p.amber
        },
    );

    if let Some(block) = blocks.get(active_idx) {
        let mut ax = nav_bar.right() - 16.0;
        let apply_replacement = |worktree: &mut String, replacement: String| {
            worktree.replace_range(block.start_byte..block.end_byte, &replacement);
        };
        ax -= 106.0;
        let both_rect = Rect::from_min_size(
            Pos2::new(ax, nav_bar.center().y - 10.0),
            Vec2::new(102.0, 20.0),
        );
        if secondary_button(
            ui,
            both_rect,
            if zh { "此块用双方" } else { "Accept Both" },
            None,
            theme,
        )
        .clicked()
        {
            let mut combined = block.ours.clone();
            combined.push_str(&block.theirs);
            apply_replacement(worktree, combined);
        }
        ax -= 8.0;

        ax -= 106.0;
        let c_theirs_rect = Rect::from_min_size(
            Pos2::new(ax, nav_bar.center().y - 10.0),
            Vec2::new(102.0, 20.0),
        );
        if secondary_button(
            ui,
            c_theirs_rect,
            if zh { "此块用对方" } else { "Use Theirs" },
            None,
            theme,
        )
        .clicked()
        {
            apply_replacement(worktree, block.theirs.clone());
        }
        ax -= 8.0;

        ax -= 106.0;
        let c_ours_rect = Rect::from_min_size(
            Pos2::new(ax, nav_bar.center().y - 10.0),
            Vec2::new(102.0, 20.0),
        );
        if secondary_button(
            ui,
            c_ours_rect,
            if zh { "此块用我方" } else { "Use Ours" },
            None,
            theme,
        )
        .clicked()
        {
            apply_replacement(worktree, block.ours.clone());
        }
    }
    ui.data_mut(|d| d.insert_temp(active_key, active_idx));

    // Synchronized scroll tracking across the 3 panes.
    let sync_key = ui.scope_id().with("conflict-scroll-frac");
    let prev_frac = ui.data(|d| d.get_temp::<f32>(sync_key)).unwrap_or(0.0);
    let sync_target_key = ui.scope_id().with("conflict-scroll-target");
    let pending_sync = ui.data_mut(|d| d.remove_temp::<(f32, u8)>(sync_target_key));
    let l_target = jump_frac.or_else(|| pending_sync.filter(|(_, src)| *src != 0).map(|(f, _)| f));
    let m_target = jump_frac.or_else(|| pending_sync.filter(|(_, src)| *src != 1).map(|(f, _)| f));
    let r_target = jump_frac.or_else(|| pending_sync.filter(|(_, src)| *src != 2).map(|(f, _)| f));

    // Body: 3 panels
    let body_rect = Rect::from_min_max(Pos2::new(rect.left(), nav_bar.bottom()), rect.max);
    let col_w = ((body_rect.width() - 4.0) / 3.0).floor();

    let left_rect = Rect::from_min_size(body_rect.min, Vec2::new(col_w, body_rect.height()));
    let mid_rect = Rect::from_min_size(
        Pos2::new(body_rect.min.x + col_w + 2.0, body_rect.min.y),
        Vec2::new(col_w, body_rect.height()),
    );
    let right_rect = Rect::from_min_size(
        Pos2::new(body_rect.min.x + (col_w * 2.0) + 4.0, body_rect.min.y),
        Vec2::new(col_w, body_rect.height()),
    );

    // Vertical dividers
    ui.painter().vline(
        left_rect.right() + 1.0,
        body_rect.y_range(),
        Stroke::new(1.0, p.border_soft),
    );
    ui.painter().vline(
        mid_rect.right() + 1.0,
        body_rect.y_range(),
        Stroke::new(1.0, p.border_soft),
    );

    let active_ours_hl = blocks
        .get(active_idx)
        .and_then(|b| find_snippet_lines(ours, &b.ours));
    let active_theirs_hl = blocks
        .get(active_idx)
        .and_then(|b| find_snippet_lines(theirs, &b.theirs));

    let l_frac = draw_side_pane(
        ui,
        theme,
        left_rect,
        if zh {
            "我方 (Ours / 当前)"
        } else {
            "Ours (Current)"
        },
        p.accent,
        ours,
        active_ours_hl,
        p.accent.gamma_multiply(0.14),
        &font,
        "ours-scroll",
        l_target,
    );

    // Center: Result
    let m_head = Rect::from_min_size(mid_rect.min, Vec2::new(mid_rect.width(), 26.0));
    ui.painter().rect_filled(m_head, 0.0, p.panel2);
    if count_conflicts == 0 {
        ui.painter().text(
            Pos2::new(m_head.left() + 12.0, m_head.center().y),
            Align2::LEFT_CENTER,
            if zh {
                "✓ 合并结果 (冲突已全解)"
            } else {
                "✓ Result (No conflicts remaining)"
            },
            FontId::proportional(10.5),
            p.green,
        );
    } else {
        ui.painter().text(
            Pos2::new(m_head.left() + 12.0, m_head.center().y),
            Align2::LEFT_CENTER,
            if zh {
                format!("合并结果 (剩余 {count_conflicts} 处冲突)")
            } else {
                format!("Result ({count_conflicts} remaining)")
            },
            FontId::proportional(10.5),
            p.amber,
        );
    }
    let m_body = Rect::from_min_max(Pos2::new(mid_rect.left(), m_head.bottom()), mid_rect.max);
    let mut m_frac = 0.0f32;
    crate::app_ui::region(ui, m_body, "result-scroll", |ui| {
        let mut area = ScrollArea::vertical()
            .id_salt("result-scroll-area")
            .auto_shrink([false, false]);
        if let Some(frac) = m_target {
            let approx_h = worktree.lines().count().max(1) as f32 * 14.0;
            area = area.vertical_scroll_offset(
                frac.clamp(0.0, 1.0) * (approx_h - m_body.height()).max(0.0),
            );
        }
        let scroll = area.show(ui, |ui| {
            ui.add(
                TextEdit::multiline(worktree)
                    .font(font.clone())
                    .frame(egui::Frame::NONE)
                    .desired_width(mid_rect.width() - 16.0),
            );
        });
        let max_y = (scroll.content_size.y - scroll.inner_rect.height()).max(0.0);
        m_frac = if max_y > 1.0 {
            (scroll.state.clamped_offset().y / max_y).clamp(0.0, 1.0)
        } else {
            0.0
        };
    });

    let r_frac = draw_side_pane(
        ui,
        theme,
        right_rect,
        if zh {
            "对方 (Theirs / 传入)"
        } else {
            "Theirs (Incoming)"
        },
        p.rose,
        theirs,
        active_theirs_hl,
        p.diff_add.gamma_multiply(0.8),
        &font,
        "theirs-scroll",
        r_target,
    );

    if jump_frac.is_none() {
        let driver = if (l_frac - prev_frac).abs() > 0.005 {
            Some((l_frac, 0u8))
        } else if (m_frac - prev_frac).abs() > 0.005 {
            Some((m_frac, 1u8))
        } else if (r_frac - prev_frac).abs() > 0.005 {
            Some((r_frac, 2u8))
        } else {
            None
        };
        if let Some((new_frac, src)) = driver {
            ui.data_mut(|d| {
                d.insert_temp(sync_key, new_frac);
                d.insert_temp(sync_target_key, (new_frac, src));
            });
            ui.ctx().request_repaint();
        }
    } else if let Some(f) = jump_frac {
        ui.data_mut(|d| d.insert_temp(sync_key, f));
    }
}
