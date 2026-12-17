//! Bottom panel: terminal dock and the Git panel (log, branches, commit
//! details), split into modules.

mod branches;
mod commit;
mod git_log;
mod prelude;

pub use branches::{
    branch_dir_expanded, branch_dir_key, branch_section_expanded, branch_section_key,
    copy_selected_refs, ref_list_cache_key,
};
pub use commit::commit_file_cache_key;
pub use git_log::{
    delete_branch_dialog, log_date_since, log_date_since_at, log_shift_range, take_author_pick,
};

pub(crate) use commit::format_commit_datetime;
pub(crate) use git_log::draw_dag_cell;

use git_log::*;
use prelude::*;
/// Lay out wrapped text into `rect`, capped at `max_rows`, and clip it.
/// Returns the painted galley height so the next block can flow below it.
pub(super) fn paint_wrapped_text(
    ui: &Ui,
    rect: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    max_rows: usize,
) -> f32 {
    if text.is_empty() || rect.width() <= 1.0 || rect.height() <= 1.0 || max_rows == 0 {
        return 0.0;
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = max_rows;
    job.break_on_newline = true;
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
    let height = galley.size().y.min(rect.height());
    ui.painter()
        .with_clip_rect(rect)
        .galley(rect.left_top(), galley, color);
    height
}

const HEAD_H: f32 = 28.0;

pub fn draw(ui: &mut Ui, model: &mut AppModel, rt: &mut UiRuntime, theme: &Theme, rect: Rect) {
    let p = theme.palette;
    let r = theme.style.island_radius;
    if r == 0 {
        ui.painter().rect_filled(rect, 0.0, p.panel);
    }
    let head = Rect::from_min_size(rect.min, Vec2::new(rect.width(), HEAD_H));
    let inner_x = if r > 0 {
        (rect.left() + 1.0)..=(rect.right() - 1.0)
    } else {
        head.left()..=head.right()
    };
    if r > 0 {
        let head_inner = Rect::from_min_max(
            Pos2::new(head.left() + 1.0, head.top() + 1.0),
            Pos2::new(head.right() - 1.0, head.bottom()),
        );
        let r_in = r.saturating_sub(1);
        ui.painter().rect_filled(
            head_inner,
            egui::CornerRadius {
                nw: r_in,
                ne: r_in,
                sw: 0,
                se: 0,
            },
            p.surface_card,
        );
    } else {
        ui.painter().rect_filled(head, 0.0, p.panel);
    }
    ui.painter().hline(
        inner_x,
        head.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let body = Rect::from_min_max(Pos2::new(rect.left(), head.bottom()), rect.max);
    draw_git_panel(ui, model, rt, theme, head, body);
}

pub fn draw_terminal_dock(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
) {
    let p = theme.palette;
    let r = theme.style.island_radius;
    // 稳定版 `.terminal-header-bar`（30px，双击最大化）。
    let head = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 30.0));
    let r_in = r.saturating_sub(1);
    let inner_x = if r > 0 {
        (head.left() + 1.0)..=(head.right() - 1.0)
    } else {
        head.left()..=head.right()
    };
    if r > 0 {
        let head_inner = Rect::from_min_max(
            Pos2::new(head.left() + 1.0, head.top() + 1.0),
            Pos2::new(head.right() - 1.0, head.bottom()),
        );
        ui.painter().rect_filled(
            head_inner,
            egui::CornerRadius {
                nw: r_in,
                ne: r_in,
                sw: 0,
                se: 0,
            },
            p.tabstrip,
        );
    } else {
        ui.painter().rect_filled(head, 0.0, p.titlebar);
    }
    ui.painter().hline(
        inner_x,
        head.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let Some(index) = model.active_project else {
        draw_empty(ui, theme, rect, "No project open");
        return;
    };
    // 一页一个标签：标题取活动分屏（未重命名且运行前台命令时显示命令名），激活态 = 拥有活动分屏的标签。
    let active_tab_id = model.projects[index].active_worktree().active_tab_id();
    let zh = model.settings.language.is_zh();
    let stream_col = crate::widgets::output_stream_color(&p);
    let tabs: Vec<TerminalTabView> = {
        let worktree = model.projects[index].active_worktree();
        worktree
            .terminals
            .iter()
            .map(|tab| {
                build_terminal_tab_view(tab, &rt.terminal_busy, Some(tab.id) == active_tab_id)
            })
            .collect()
    };

    // Reserve right-side action buttons (`Agent`, `Dock`, `Max`, `Close`).
    let actions_left = head.right() - 106.0;
    let tab_widths: Vec<f32> = tabs
        .iter()
        .map(|tab| {
            // Leave room for the full 15-character label (CJK glyphs are
            // roughly twice an ASCII column).
            (unicode_width::UnicodeWidthStr::width(tab.title.as_str()) as f32 * 6.6 + 54.0)
                .clamp(96.0, 280.0)
        })
        .collect();
    let total_tabs_w: f32 = tab_widths.iter().sum::<f32>() + (tabs.len() as f32 * 2.0);
    let avail_w = (actions_left - (head.left() + 6.0)).max(24.0);
    let overflow = total_tabs_w + 28.0 > avail_w;
    let tabs_viewport = Rect::from_min_max(
        Pos2::new(head.left() + 4.0, head.top()),
        Pos2::new(
            (actions_left - if overflow { 28.0 } else { 0.0 }).max(head.left() + 28.0),
            head.bottom(),
        ),
    );

    // 页签：底对齐 26px；支持无 Shift 滚轮横滑、仅切换时揭示以及拖拽重排。
    let reveal_changed = active_tab_id != rt.last_revealed_terminal_tab;
    let mut close_tab = None;
    let mut tab_rects: Vec<(u64, Rect)> = Vec::with_capacity(tabs.len());
    let mut drag_reorder: Option<(u64, usize)> = None;
    let mut plus_drawn_inline = false;
    let mut active_tab_rect: Option<Rect> = None;
    crate::app_ui::region(ui, tabs_viewport, "term-tabbar-scroll-region", |ui| {
        ui.style_mut().always_scroll_the_only_direction = true;
        egui::ScrollArea::horizontal()
            .id_salt(("term-tabs-scroll", index))
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                let inline_plus_w = if overflow { 0.0 } else { 28.0 };
                let content_w = (total_tabs_w + inline_plus_w + 4.0).max(tabs_viewport.width());
                let (canvas, _) = ui.allocate_exact_size(
                    Vec2::new(content_w, tabs_viewport.height()),
                    Sense::hover(),
                );
                let mut x = canvas.left() + 2.0;
                for (info, width) in tabs.iter().zip(tab_widths.iter()) {
                    let id = info.id;
                    let is_active = info.is_active;
                    let active_pane = info.active_pane;
                    let tab = Rect::from_min_size(
                        Pos2::new(x, canvas.bottom() - 26.0),
                        Vec2::new(*width, 26.0),
                    );
                    tab_rects.push((id, tab));
                    if is_active && reveal_changed && !ui.clip_rect().contains_rect(tab) {
                        ui.scroll_to_rect(tab, None);
                    }
                    let close_rect_inner = Rect::from_center_size(
                        Pos2::new(tab.right() - 12.0, tab.center().y),
                        Vec2::splat(14.0),
                    );
                    let body =
                        Rect::from_min_max(tab.min, Pos2::new(close_rect_inner.left(), tab.max.y));
                    let response = ui.interact(
                        body,
                        ui.scope_id().with(("ctab", id)),
                        Sense::click_and_drag(),
                    );
                    let close_response = ui.interact(
                        close_rect_inner,
                        ui.scope_id().with(("ctab-close", id)),
                        Sense::click(),
                    );
                    if response.drag_started_by(egui::PointerButton::Primary)
                        && !close_response.hovered()
                        && rt.terminal_tab_drag.is_none()
                    {
                        rt.terminal_tab_drag = Some(crate::runtime::TabDragState {
                            tab_id: id,
                            start_pos: response
                                .interact_pointer_pos()
                                .unwrap_or_else(|| body.center()),
                            active: false,
                        });
                    }
                    if is_active {
                        active_tab_rect = Some(tab);
                        if theme.style.pill_tabs {
                            let pill = tab.shrink2(Vec2::new(2.0, 2.0));
                            let cr = egui::CornerRadius::same(theme.style.control_radius);
                            ui.painter().rect_filled(pill, cr, p.terminal_bg);
                            ui.painter().rect_stroke(
                                pill,
                                cr,
                                Stroke::new(1.0, p.border_soft),
                                StrokeKind::Inside,
                            );
                            ui.painter().hline(
                                (pill.left() + 6.0)..=(pill.right() - 6.0),
                                pill.top() + 0.8,
                                Stroke::new(1.0, p.rim_highlight),
                            );
                        } else {
                            if r > 0 {
                                let head_inner = Rect::from_min_max(
                                    Pos2::new(head.left() + 1.0, head.top() + 1.0),
                                    Pos2::new(head.right() - 1.0, head.bottom()),
                                );
                                crate::widgets::paint_island_top_clipped_rect(
                                    ui.painter(),
                                    tab,
                                    head_inner,
                                    r_in,
                                    p.terminal_bg,
                                );
                            } else {
                                ui.painter().rect_filled(
                                    tab,
                                    egui::CornerRadius {
                                        nw: 4,
                                        ne: 4,
                                        se: 0,
                                        sw: 0,
                                    },
                                    p.terminal_bg,
                                );
                            }
                        }
                    } else {
                        let hov_t = crate::widgets::hover_t(
                            ui,
                            ui.scope_id().with(("ctab-hov", id)),
                            response.hovered() || close_response.hovered(),
                        );
                        if hov_t > 0.01 {
                            ui.painter().rect_filled(
                                if theme.style.pill_tabs {
                                    tab.shrink2(Vec2::new(2.0, 2.0))
                                } else {
                                    tab
                                },
                                egui::CornerRadius::same(theme.style.control_radius.min(6)),
                                p.hover.gamma_multiply(hov_t),
                            );
                        }
                    }
                    paint_terminal_tab_glyph(
                        ui,
                        Pos2::new(tab.left() + 14.0, tab.center().y),
                        info.status,
                        is_active,
                        &p,
                        stream_col,
                    );
                    text_clipped(
                        ui.painter(),
                        Rect::from_min_max(
                            Pos2::new(tab.left() + 26.0, tab.top()),
                            Pos2::new(tab.right() - 21.0, tab.bottom()),
                        ),
                        &info.title,
                        FontId::proportional(11.0),
                        terminal_tab_title_color(info.status, is_active, &p),
                        Align2::LEFT_CENTER,
                    );
                    if close_response.hovered() {
                        ui.painter()
                            .circle_filled(close_rect_inner.center(), 7.0, p.hover);
                    }
                    if close_response.hovered() || is_active {
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(close_rect_inner.center(), Vec2::splat(10.0)),
                            Icon::X,
                            if close_response.hovered() {
                                p.text_bright
                            } else {
                                p.text3
                            },
                        );
                    }
                    let dragging_now = rt.terminal_tab_drag.is_some_and(|d| d.active);
                    if close_response.clicked() || response.middle_clicked() {
                        close_tab = Some(id);
                    } else if response.clicked() && !dragging_now {
                        rt.focus_list_region(model, crate::runtime::ActiveListRegion::Terminal);
                        model.projects[index].active_worktree_mut().active_terminal =
                            Some(active_pane);
                        rt.set_terminal_focus(active_pane);
                        model.ui.terminal_visible = true;
                    } else if response.secondary_clicked() {
                        rt.focus_list_region(model, crate::runtime::ActiveListRegion::Terminal);
                        rt.open_menu(
                            crate::runtime::MenuKind::TerminalTabContext {
                                project: index,
                                tab_id: id,
                                terminal_id: active_pane,
                            },
                            response.rect,
                            Some(info.full_title.clone()),
                        );
                    }
                    if response.hovered() {
                        response.on_hover_text(terminal_tab_tooltip(info, zh));
                    }
                    x += *width + 2.0;
                }
                let (completed, is_dragging) = crate::widgets::finish_or_paint_tab_drag(
                    ui,
                    &mut rt.terminal_tab_drag,
                    &tab_rects,
                    (canvas.bottom() - 26.0)..=canvas.bottom(),
                    p.accent,
                );
                drag_reorder = completed;
                let mut empty_left = x;
                if !overflow {
                    let plus = Rect::from_center_size(
                        Pos2::new(x + 12.0, canvas.bottom() - 15.0),
                        Vec2::splat(22.0),
                    );
                    let response =
                        ui.interact(plus, ui.scope_id().with("new-console"), Sense::click());
                    if response.hovered() {
                        ui.painter()
                            .rect_filled(plus, egui::CornerRadius::same(6), p.hover);
                    }
                    paint_icon(ui.painter(), plus.shrink(4.5), Icon::Plus, p.text2);
                    if response.clicked() {
                        model.queue(Command::NewTerminal);
                    }
                    plus_drawn_inline = true;
                    empty_left = plus.right() + 4.0;
                }
                if !is_dragging && empty_left < canvas.right() - 4.0 {
                    let empty_bar =
                        Rect::from_min_max(Pos2::new(empty_left, canvas.top()), canvas.max);
                    if ui
                        .interact(
                            empty_bar,
                            ui.scope_id().with("term-head-bar"),
                            Sense::click(),
                        )
                        .double_clicked()
                    {
                        model.ui.terminal_maximised = !model.ui.terminal_maximised;
                        model.save_workspace();
                    }
                }
            });
    });
    // The horizontal ScrollArea clips to its viewport, so an active-tab bar
    // drawn inside it loses its last pixel at the header edge. Draw the bar on
    // the header painter instead for rectangular-tab schemes (`InkSanctuary` and
    // `PrecisionCockpit`); pill-tab schemes use elevated pill chrome instead.
    if !theme.style.pill_tabs {
        if let Some(tab) = active_tab_rect {
            let bar_inset = if theme.scheme == lazecode_core::UiScheme::InkSanctuary {
                10.0
            } else {
                0.0
            };
            let clip = Rect::from_min_max(
                Pos2::new(tabs_viewport.left(), tabs_viewport.top()),
                Pos2::new(tabs_viewport.right(), head.bottom() + 1.0),
            );
            ui.painter().with_clip_rect(clip).rect_filled(
                Rect::from_min_max(
                    Pos2::new(tab.left() + bar_inset, head.bottom() - 2.0),
                    Pos2::new(tab.right() - bar_inset, head.bottom()),
                ),
                egui::CornerRadius::ZERO,
                p.accent,
            );
        }
    }
    if !tabs.is_empty() {
        rt.last_revealed_terminal_tab = active_tab_id;
    }
    if let Some((tab_id, target_slot)) = drag_reorder {
        model.projects[index].move_terminal_tab(tab_id, target_slot);
    }
    if overflow && !plus_drawn_inline {
        let plus = Rect::from_center_size(
            Pos2::new(actions_left - 13.0, head.bottom() - 15.0),
            Vec2::splat(22.0),
        );
        let response = ui.interact(
            plus,
            ui.scope_id().with("new-console-pinned"),
            Sense::click(),
        );
        if response.hovered() {
            ui.painter()
                .rect_filled(plus, egui::CornerRadius::same(6), p.hover);
        }
        paint_icon(ui.painter(), plus.shrink(4.5), Icon::Plus, p.text2);
        if response.clicked() {
            model.queue(Command::NewTerminal);
        }
    }
    // 右侧动作：停靠切换（占位）/ 最大化 / 关闭。
    let mut rx = head.right() - 6.0;
    let close_rect =
        Rect::from_center_size(Pos2::new(rx - 10.0, head.center().y), Vec2::splat(20.0));
    let close_tooltip = crate::tr!(model, "Close", "关闭");
    if icon_button(ui, close_rect, Icon::X, false, theme)
        .on_hover_text(close_tooltip)
        .clicked()
    {
        rt.hide_terminal_dock(model);
    }
    rx -= 24.0;
    let max_icon = if model.ui.terminal_maximised {
        Icon::Minimize
    } else {
        Icon::Maximize
    };
    let max_tooltip = if model.ui.terminal_maximised {
        crate::tr!(model, "Restore height", "还原高度")
    } else {
        crate::tr!(model, "Maximize height", "最大化")
    };
    let max_rect = Rect::from_center_size(Pos2::new(rx - 10.0, head.center().y), Vec2::splat(20.0));
    if icon_button(ui, max_rect, max_icon, false, theme)
        .on_hover_text(max_tooltip)
        .clicked()
    {
        model.ui.terminal_maximised = !model.ui.terminal_maximised;
        model.save_workspace();
    }
    rx -= 24.0;
    // 停靠右侧/底部切换：右侧时显示 DockBottom，底部时显示 DockRight
    let is_right = model.ui.terminal_placement == lazecode_core::TerminalPlacement::Right;
    let dock_rect =
        Rect::from_center_size(Pos2::new(rx - 10.0, head.center().y), Vec2::splat(20.0));
    let dock_icon = if is_right {
        Icon::DockBottom
    } else {
        Icon::DockRight
    };
    let dock_tooltip = if is_right {
        crate::tr!(model, "Move to bottom", "停靠到底部")
    } else {
        crate::tr!(model, "Dock to right", "停靠到右侧")
    };
    let dock_resp = icon_button(ui, dock_rect, dock_icon, false, theme).on_hover_text(dock_tooltip);
    if dock_resp.clicked() {
        model.ui.terminal_placement = if is_right {
            lazecode_core::TerminalPlacement::Bottom
        } else {
            lazecode_core::TerminalPlacement::Right
        };
        model.save_workspace();
    }
    rx -= 24.0;
    let agent_rect =
        Rect::from_center_size(Pos2::new(rx - 10.0, head.center().y), Vec2::splat(20.0));
    if icon_button(ui, agent_rect, Icon::Spark, rt.agent_menu.is_some(), theme)
        .on_hover_text(crate::tr!(model, "Coding Agent", "编码智能体"))
        .clicked()
    {
        rt.toggle_agent_menu(agent_rect);
    }
    if let Some(tab_id) = close_tab {
        rt.request_terminal_close(model, crate::runtime::TerminalCloseAction::Tab(tab_id));
    }

    // 终端画布：稳定版 `.terminal-canvas-host`（12px 14px 内边距，--term-bg）。
    let body = Rect::from_min_max(Pos2::new(rect.left(), head.bottom()), rect.max);
    if r > 0 {
        let body_inner = Rect::from_min_max(
            Pos2::new(body.left() + 1.0, body.top()),
            Pos2::new(body.right() - 1.0, body.bottom() - 1.0),
        );
        ui.painter().rect_filled(
            body_inner,
            egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: r_in,
                se: r_in,
            },
            p.terminal_bg,
        );
    } else {
        ui.painter().rect_filled(body, 0.0, p.terminal_bg);
    }
    let content = Rect::from_min_max(
        Pos2::new(body.left() + 14.0, body.top() + 12.0),
        Pos2::new(body.right() - 14.0, body.bottom() - 12.0),
    );
    // Overlays own the keyboard; don't feed their keystrokes to the shell.
    let overlays_open = rt.blocks_input(model);
    let cursor_blocked = overlays_open || rt.tree_submenu.is_some() || rt.branch_submenu.is_some();
    let font_size = model.settings.terminal.font_size;
    let project = &mut model.projects[index];
    let Some(tab_id) = project.active_worktree().active_tab_id() else {
        draw_empty(ui, theme, body, "No consoles open");
        return;
    };
    let Some((pane_ids, split, active_pane)) =
        project.active_worktree().tab_by_id(tab_id).map(|tab| {
            (
                tab.panes.iter().map(|pane| pane.id).collect::<Vec<_>>(),
                tab.split,
                tab.active_pane,
            )
        })
    else {
        draw_empty(ui, theme, body, "No consoles open");
        return;
    };
    if pane_ids.is_empty() {
        draw_empty(ui, theme, body, "No consoles open");
        return;
    }
    if rt.terminal_focus == Some(active_pane) && rt.editor_focus.is_some() {
        rt.editor_focus = None;
    }
    // 1 个分屏铺满；row = 左右均分，column = 上下均分（稳定版 flex 布局）。
    let pane_rects = split_pane_rects(content, pane_ids.len(), split);
    for area in pane_rects.iter().skip(1) {
        match split {
            lazecode_core::PaneSplit::Column => {
                ui.painter().hline(
                    content.x_range(),
                    area.top() - 0.5,
                    Stroke::new(1.0, p.border_soft),
                );
            }
            _ => {
                ui.painter().vline(
                    area.left() - 0.5,
                    content.y_range(),
                    Stroke::new(1.0, p.border_soft),
                );
            }
        }
    }
    let multi = pane_ids.len() > 1;
    let mut activate: Option<u64> = None;
    let mut close_pane: Option<u64> = None;
    for (slot, pane_id) in pane_ids.iter().enumerate() {
        let area = pane_rects[slot];
        let is_active = *pane_id == active_pane;
        let focus = is_active && rt.terminal_focus == Some(*pane_id) && !overlays_open;
        let Some(terminal) = project.term_by_id(*pane_id) else {
            continue;
        };
        let session = &terminal.session;
        let rt_ref = &mut *rt;
        let snapshot = rt_ref.terminal_snapshots.entry(*pane_id).or_default();
        let selection = rt_ref.terminal_selections.entry(*pane_id).or_insert(None);
        let search = rt_ref.terminal_search.entry(*pane_id).or_default();
        let resize = rt_ref.terminal_resize.entry(*pane_id).or_default();
        let preedit = rt_ref.terminal_preedit.entry(*pane_id).or_default();
        let wheel_accum = rt_ref.terminal_wheel.entry(*pane_id).or_insert(0.0);
        let graphics = rt_ref.terminal_graphics.entry(*pane_id).or_default();
        let wake_counter = session.wake_counter();
        let last_wake = rt_ref.terminal_wake.entry(*pane_id).or_insert(u64::MAX);
        let refresh = *last_wake != wake_counter;
        let output = crate::terminal::draw(
            ui,
            session,
            snapshot,
            selection,
            search,
            resize,
            focus,
            preedit,
            wheel_accum,
            graphics,
            refresh,
            theme,
            area,
            *pane_id,
            font_size,
            cursor_blocked,
        );
        // A synchronized update or resize settle holds the last complete
        // frame; leave the wake unconsumed so the retry takes a snapshot.
        if refresh && !output.refresh_pending {
            *last_wake = wake_counter;
        }
        if output.focus_requested {
            activate = Some(*pane_id);
        }
        if multi {
            // 活动分屏焦点提示：只在分屏时出现（稳定版 `.terminal-pane.active::after`）。
            if is_active {
                ui.painter().rect_stroke(
                    area,
                    egui::CornerRadius::ZERO,
                    Stroke::new(1.0, p.accent.gamma_multiply(0.55)),
                    StrokeKind::Inside,
                );
            }
            // 分屏关闭按钮：悬停分屏时出现，避免常驻遮挡终端内容。
            let close_rect = Rect::from_min_size(
                Pos2::new(area.right() - 22.0, area.top() + 4.0),
                Vec2::splat(16.0),
            );
            let close_response = ui.interact(
                close_rect,
                ui.scope_id().with(("pane-close", *pane_id)),
                Sense::click(),
            );
            if ui.rect_contains_pointer(area) || close_response.hovered() {
                ui.painter()
                    .rect_filled(close_rect, egui::CornerRadius::same(3), p.titlebar);
                ui.painter().rect_stroke(
                    close_rect,
                    egui::CornerRadius::same(3),
                    Stroke::new(
                        1.0,
                        if close_response.hovered() {
                            p.accent
                        } else {
                            p.border
                        },
                    ),
                    StrokeKind::Inside,
                );
                paint_icon(
                    ui.painter(),
                    Rect::from_center_size(close_rect.center(), Vec2::splat(10.0)),
                    Icon::X,
                    if close_response.hovered() {
                        p.text_bright
                    } else {
                        p.text3
                    },
                );
            }
            if close_response.clicked() {
                close_pane = Some(*pane_id);
            }
        }
    }
    if let Some(pane_id) = close_pane {
        rt.request_terminal_close(model, crate::runtime::TerminalCloseAction::Pane(pane_id));
    } else if let Some(pane_id) = activate {
        let worktree = project.active_worktree_mut();
        if let Some(tab) = worktree
            .terminals
            .iter_mut()
            .find(|tab| tab.pane(pane_id).is_some())
        {
            tab.active_pane = pane_id;
        }
        worktree.active_terminal = Some(pane_id);
        rt.set_terminal_focus(pane_id);
        UiRuntime::clear_egui_focus(ui.ctx());
        rt.focus_list_region(model, crate::runtime::ActiveListRegion::Terminal);
    }
    // OSC titles are not mapped onto tab names: a shell alias must not rename
    // the user-visible console tab.
}

/// Equal-size pane areas with a 1px gutter between neighbours.
fn split_pane_rects(content: Rect, count: usize, split: lazecode_core::PaneSplit) -> Vec<Rect> {
    if count <= 1 {
        return vec![content];
    }
    const GAP: f32 = 1.0;
    let n = count as f32;
    let mut rects = Vec::with_capacity(count);
    match split {
        lazecode_core::PaneSplit::Column => {
            let height = ((content.height() - GAP * (n - 1.0)) / n).max(1.0);
            for index in 0..count {
                let top = content.top() + index as f32 * (height + GAP);
                rects.push(Rect::from_min_max(
                    Pos2::new(content.left(), top),
                    Pos2::new(content.right(), top + height),
                ));
            }
        }
        lazecode_core::PaneSplit::Row | lazecode_core::PaneSplit::None => {
            let width = ((content.width() - GAP * (n - 1.0)) / n).max(1.0);
            for index in 0..count {
                let left = content.left() + index as f32 * (width + GAP);
                rects.push(Rect::from_min_max(
                    Pos2::new(left, content.top()),
                    Pos2::new(left + width, content.bottom()),
                ));
            }
        }
    }
    rects
}

fn draw_empty(ui: &mut Ui, theme: &Theme, rect: Rect, text: &str) {
    let p = theme.palette;
    let center = rect.center();
    paint_icon(
        ui.painter(),
        Rect::from_center_size(Pos2::new(center.x, center.y - 18.0), Vec2::splat(22.0)),
        Icon::Terminal,
        p.text3.gamma_multiply(0.7),
    );
    ui.painter().text(
        Pos2::new(center.x, center.y + 10.0),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(11.5),
        p.text3,
    );
}

fn draw_git_panel(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    head: Rect,
    body: Rect,
) {
    let p = theme.palette;
    // Dock title & Subtabs: Log | Console
    ui.painter().text(
        Pos2::new(head.left() + 14.0, head.center().y),
        Align2::LEFT_CENTER,
        "Git",
        FontId::proportional(13.0),
        p.text,
    );

    let tab_x = head.left() + 48.0;
    let is_log = model.ui.git_subtab == lazecode_core::GitSubtab::Log;

    // 1. Log subtab
    let is_console = model.ui.git_subtab == lazecode_core::GitSubtab::Console;
    let subtab_id_base = ui.scope_id().with("git-subtab");
    let log_rect_init =
        Rect::from_min_size(Pos2::new(tab_x, head.top() + 5.0), Vec2::new(44.0, 22.0));
    let console_rect = Rect::from_min_size(
        Pos2::new(tab_x + 48.0, head.top() + 5.0),
        Vec2::new(66.0, 22.0),
    );
    let slide_t = crate::motion::ease_out_cubic(crate::motion::anim_bool(
        ui.ctx(),
        subtab_id_base.with("slide"),
        is_console,
        crate::motion::INDICATOR_SECS,
    ));
    let active_pill = Rect::from_min_size(
        Pos2::new(
            crate::motion::lerp(log_rect_init.left(), console_rect.left(), slide_t),
            log_rect_init.top(),
        ),
        Vec2::new(
            crate::motion::lerp(log_rect_init.width(), console_rect.width(), slide_t),
            22.0,
        ),
    );
    ui.painter()
        .rect_filled(active_pill, egui::CornerRadius::same(6), p.hover);
    ui.painter().rect_stroke(
        active_pill,
        egui::CornerRadius::same(6),
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );

    let log_resp = ui.interact(
        log_rect_init,
        subtab_id_base.with("log"),
        Sense::click(),
    );
    let log_hov = crate::widgets::hover_t(
        ui,
        subtab_id_base.with("log-hov"),
        !is_log && log_resp.hovered(),
    );
    if log_hov > 0.01 {
        ui.painter().rect_filled(
            log_rect_init,
            egui::CornerRadius::same(6),
            p.hover.gamma_multiply(0.5 * log_hov),
        );
    }
    ui.painter().text(
        log_rect_init.center(),
        Align2::CENTER_CENTER,
        crate::tr!(model, "Log", "日志"),
        FontId::proportional(12.0),
        crate::widgets::mix_color(p.text3, p.text, (1.0 - slide_t).max(log_hov * 0.5)),
    );
    if log_resp.clicked() {
        model.ui.git_subtab = lazecode_core::GitSubtab::Log;
    }

    // 2. Console subtab (Git commands log)
    let console_resp = ui.interact(
        console_rect,
        subtab_id_base.with("console"),
        Sense::click(),
    );
    let console_hov = crate::widgets::hover_t(
        ui,
        subtab_id_base.with("console-hov"),
        !is_console && console_resp.hovered(),
    );
    if console_hov > 0.01 {
        ui.painter().rect_filled(
            console_rect,
            egui::CornerRadius::same(6),
            p.hover.gamma_multiply(0.5 * console_hov),
        );
    }
    ui.painter().text(
        console_rect.center(),
        Align2::CENTER_CENTER,
        "Console",
        FontId::proportional(12.0),
        crate::widgets::mix_color(p.text3, p.text, slide_t.max(console_hov * 0.5)),
    );
    if console_resp.clicked() {
        model.ui.git_subtab = lazecode_core::GitSubtab::Console;
    }
    let mut rx = head.right() - 6.0;
    let close_rect = Rect::from_min_size(Pos2::new(rx - 24.0, head.top() + 4.0), Vec2::splat(24.0));
    if icon_button(ui, close_rect, Icon::X, false, theme).clicked() {
        model.ui.panel_visible = false;
    }
    rx -= 26.0;
    let max_icon = if model.ui.panel_maximised {
        Icon::Minimize
    } else {
        Icon::Maximize
    };
    let max_rect = Rect::from_min_size(Pos2::new(rx - 24.0, head.top() + 4.0), Vec2::splat(24.0));
    if icon_button(ui, max_rect, max_icon, false, theme).clicked() {
        model.ui.panel_maximised = !model.ui.panel_maximised;
    }
    rx -= 26.0;
    let refresh_rect =
        Rect::from_min_size(Pos2::new(rx - 24.0, head.top() + 4.0), Vec2::splat(24.0));
    if icon_button(ui, refresh_rect, Icon::Refresh, false, theme).clicked() {
        model.queue(Command::RefreshLog);
    }

    let Some(index) = model.active_project else {
        draw_empty(ui, theme, body, "No project open");
        return;
    };
    if is_console {
        draw_git_console(ui, model, theme, body);
    } else {
        draw_git_log(ui, model, rt, theme, body, index);
    }
}

fn draw_git_console(ui: &mut Ui, model: &AppModel, theme: &Theme, body: Rect) {
    let p = theme.palette;
    if theme.style.island_radius == 0 {
        ui.painter().rect_filled(body, 0.0, p.terminal_bg);
    } else {
        let r_in = theme.style.island_radius.saturating_sub(1);
        let body_inner = Rect::from_min_max(
            Pos2::new(body.left() + 1.0, body.top()),
            Pos2::new(body.right() - 1.0, body.bottom() - 1.0),
        );
        ui.painter().rect_filled(
            body_inner,
            egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: r_in,
                se: r_in,
            },
            p.terminal_bg,
        );
    }
    super::app_ui::region(ui, body.shrink(10.0), "git-console-region", |ui| {
        egui::ScrollArea::vertical()
            .id_salt("git-console-scroll")
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if model.git_cmd_log.is_empty() {
                    let (row, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
                    ui.painter().text(
                        row.left_top(),
                        Align2::LEFT_TOP,
                        crate::tr!(
                            model,
                            "No Git commands recorded in this session yet.",
                            "暂无 Git 调用记录"
                        ),
                        FontId::monospace(11.5),
                        p.text3,
                    );
                } else {
                    for line in &model.git_cmd_log {
                        let (row, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 18.0),
                            Sense::hover(),
                        );
                        ui.painter().text(
                            row.left_top(),
                            Align2::LEFT_TOP,
                            line,
                            FontId::monospace(11.0),
                            p.text,
                        );
                    }
                }
            });
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TerminalTabStatus {
    Outputting,
    Running,
    Idle,
    Ended,
    Failed(i32),
}

struct TerminalTabView {
    id: u64,
    title: String,
    full_title: String,
    active_pane: u64,
    is_active: bool,
    status: TerminalTabStatus,
    commands: Vec<String>,
    pane_count: usize,
    running_panes: usize,
}

fn classify_terminal_tab(
    tab: &lazecode_core::TerminalTab,
    terminal_busy: &std::collections::HashMap<u64, crate::runtime::TerminalBusyState>,
) -> (TerminalTabStatus, Vec<String>, usize) {
    let mut any_outputting = false;
    let mut any_running = false;
    let mut running_panes = 0usize;
    let mut commands: Vec<String> = Vec::new();

    for pane in &tab.panes {
        if !pane.session.is_running() {
            continue;
        }
        running_panes += 1;
        let busy_state = terminal_busy.get(&pane.id);
        if busy_state.is_some_and(|state| state.busy && state.outputting) {
            any_outputting = true;
        } else if busy_state.is_some_and(|state| state.busy)
            || (busy_state.is_none() && pane.spawn_command.is_some())
        {
            any_running = true;
        }
        if let Some(state) = busy_state.filter(|state| state.busy) {
            for cmd in &state.commands {
                if !commands.iter().any(|existing| existing == cmd) {
                    commands.push(cmd.clone());
                }
            }
        }
    }

    let status = if any_outputting {
        TerminalTabStatus::Outputting
    } else if any_running {
        TerminalTabStatus::Running
    } else if running_panes > 0 {
        TerminalTabStatus::Idle
    } else {
        let failed_code = tab
            .pane(tab.active_pane)
            .and_then(|pane| pane.session.exit_code())
            .filter(|code| *code != 0)
            .or_else(|| {
                tab.panes
                    .iter()
                    .filter_map(|pane| pane.session.exit_code())
                    .find(|code| *code != 0)
            });
        match failed_code {
            Some(code) => TerminalTabStatus::Failed(code),
            None => TerminalTabStatus::Ended,
        }
    };
    (status, commands, running_panes)
}

fn build_terminal_tab_view(
    tab: &lazecode_core::TerminalTab,
    terminal_busy: &std::collections::HashMap<u64, crate::runtime::TerminalBusyState>,
    is_active: bool,
) -> TerminalTabView {
    let (status, commands, running_panes) = classify_terminal_tab(tab, terminal_busy);
    let active_pane_ref = tab.pane(tab.active_pane).or_else(|| tab.panes.first());
    let full_title = if tab.title_override.is_none() {
        if let Some(pane) = active_pane_ref.filter(|pane| pane.session.is_running()) {
            let active_cmds = terminal_busy
                .get(&pane.id)
                .filter(|state| state.busy && !state.commands.is_empty())
                .map(|state| state.commands.as_slice())
                .unwrap_or(&[]);
            crate::widgets::console_display_label(
                &pane.title,
                &pane.session.command_label,
                active_cmds,
            )
        } else {
            tab.title().to_string()
        }
    } else {
        tab.title().to_string()
    };
    TerminalTabView {
        id: tab.id,
        title: crate::widgets::tab_label(&full_title),
        full_title,
        active_pane: tab.active_pane,
        is_active,
        status,
        commands,
        pane_count: tab.panes.len(),
        running_panes,
    }
}

fn paint_terminal_tab_glyph(
    ui: &Ui,
    center: Pos2,
    status: TerminalTabStatus,
    is_active: bool,
    p: &crate::theme::Palette,
    stream_col: Color32,
) {
    match status {
        TerminalTabStatus::Outputting => {
            crate::widgets::paint_output_spinner(ui, center, 4.6, stream_col);
        }
        TerminalTabStatus::Running => {
            crate::widgets::live_dot(ui.painter(), center, true, p.running);
        }
        TerminalTabStatus::Idle => {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(center, Vec2::splat(12.0)),
                Icon::Terminal,
                if is_active { p.accent } else { p.text3 },
            );
        }
        TerminalTabStatus::Ended => {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(center, Vec2::splat(12.0)),
                Icon::Stop,
                p.text3,
            );
        }
        TerminalTabStatus::Failed(_) => {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(center, Vec2::splat(12.0)),
                Icon::Error,
                p.rose,
            );
        }
    }
}

fn terminal_tab_title_color(
    status: TerminalTabStatus,
    is_active: bool,
    p: &crate::theme::Palette,
) -> Color32 {
    match status {
        TerminalTabStatus::Outputting | TerminalTabStatus::Running => {
            if is_active {
                p.text_bright
            } else {
                p.text
            }
        }
        TerminalTabStatus::Idle => {
            if is_active {
                p.text_bright
            } else {
                p.text2
            }
        }
        TerminalTabStatus::Ended | TerminalTabStatus::Failed(_) => {
            if is_active {
                p.text2
            } else {
                p.text3
            }
        }
    }
}

fn terminal_tab_tooltip(info: &TerminalTabView, zh: bool) -> String {
    let status_line = match info.status {
        TerminalTabStatus::Outputting => {
            if zh {
                "状态：运行中（持续输出）".to_string()
            } else {
                "Status: Running (live output)".to_string()
            }
        }
        TerminalTabStatus::Running => {
            if zh {
                "状态：运行中".to_string()
            } else {
                "Status: Running".to_string()
            }
        }
        TerminalTabStatus::Idle => {
            if zh {
                "状态：空闲（Shell 运行中）".to_string()
            } else {
                "Status: Idle (shell alive)".to_string()
            }
        }
        TerminalTabStatus::Ended => {
            if zh {
                "状态：已结束".to_string()
            } else {
                "Status: Ended".to_string()
            }
        }
        TerminalTabStatus::Failed(code) => {
            if zh {
                format!("状态：已结束（退出码 {code}）")
            } else {
                format!("Status: Ended (exit code {code})")
            }
        }
    };
    let mut lines = vec![info.full_title.clone(), status_line];
    if !info.commands.is_empty() {
        let joined = info.commands.join(", ");
        lines.push(if zh {
            format!("命令：{joined}")
        } else {
            format!("Command: {joined}")
        });
    }
    if info.pane_count > 1 {
        lines.push(if zh {
            format!("分屏：{}/{} 个运行中", info.running_panes, info.pane_count)
        } else {
            format!("Panes: {}/{} running", info.running_panes, info.pane_count)
        });
    }
    lines.join("\n")
}
