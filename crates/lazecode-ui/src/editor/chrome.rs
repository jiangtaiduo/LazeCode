//! Editor chrome: tab bar, breadcrumbs, markdown toolbar, file icons.

use super::*;

pub(super) fn draw_tabbar(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    index: usize,
) {
    let p = theme.palette;
    let r = theme.style.island_radius;
    let inner_bounds = if r > 0 {
        Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
            Pos2::new(rect.right() - 1.0, rect.bottom()),
        )
    } else {
        rect
    };
    let r_in = r.saturating_sub(1);
    if r > 0 {
        ui.painter().rect_filled(
            inner_bounds,
            egui::CornerRadius {
                nw: r_in,
                ne: r_in,
                sw: 0,
                se: 0,
            },
            p.tabstrip,
        );
    } else {
        ui.painter().rect_filled(rect, 0.0, p.tabstrip);
    }
    ui.painter().hline(
        inner_bounds.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let project = &model.projects[index];
    let zh = model.settings.language.is_zh();
    /// (tab id, title, path, dirty, badge label, badge is a warning)
    type TabBadge = (u64, String, Option<String>, bool, Option<String>, bool);
    let tabs: Vec<TabBadge> = project
        .active_worktree_tabs()
        .map(|tab| {
            let path = tab.path().map(|path| path.to_string());
            let deleted = matches!(
                &tab.kind,
                TabKind::File(file) if file.deleted_on_disk()
            );
            let badge = if deleted {
                Some(if zh { "已删除" } else { "deleted" }.to_string())
            } else {
                match &tab.kind {
                    TabKind::File(file) if file.external => Some("diff".to_string()),
                    TabKind::Diff(_) => Some("diff".to_string()),
                    TabKind::Compare(_) => Some("cmp".to_string()),
                    TabKind::Image(_) => None,
                    TabKind::File(_) => None,
                }
            };
            (
                tab.id,
                crate::widgets::tab_label(&tab.title()),
                path,
                tab.is_dirty(),
                badge,
                deleted,
            )
        })
        .collect();
    let active = project.active_tab;
    let reveal_changed = active != rt.last_revealed_tab;
    let mut pending: Option<Command> = None;
    let mut close: Option<u64> = None;
    let mut tab_rects: Vec<(u64, Rect)> = Vec::with_capacity(tabs.len());
    let mut drag_reorder: Option<(u64, usize)> = None;
    let scroll_bounds = if r > 0 {
        Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
            Pos2::new(rect.right() - 1.0, rect.bottom() - 1.0),
        )
    } else {
        rect
    };
    crate::app_ui::region(ui, scroll_bounds, "editor-tabbar-scroll-region", |ui| {
        ui.style_mut().always_scroll_the_only_direction = true;
        egui::ScrollArea::horizontal()
            .id_salt(("editor-tabs-scroll", index))
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                let tab_width = |title: &str, extra: f32| {
                    (unicode_width::UnicodeWidthStr::width(title) as f32 * 7.0 + 62.0 + extra)
                        .clamp(96.0, 280.0)
                };
                let badge_width = |badge: &str| {
                    (unicode_width::UnicodeWidthStr::width(badge) as f32 * 6.0 + 14.0).max(30.0)
                };
                let total_width: f32 = tabs
                    .iter()
                    .map(|(_, title, _, _, badge, _)| {
                        let extra = badge
                            .as_deref()
                            .map(|badge| badge_width(badge) + 6.0)
                            .unwrap_or(0.0);
                        tab_width(title, extra) + 1.0
                    })
                    .sum();
                let bar_width = total_width.max(scroll_bounds.width());
                let (canvas_rect, _) = ui.allocate_exact_size(
                    Vec2::new(bar_width, scroll_bounds.height()),
                    Sense::hover(),
                );
                let mut x = canvas_rect.left();
                for (id, title, path, dirty, badge, deleted) in &tabs {
                    let badge_w = badge.as_deref().map(badge_width).unwrap_or(0.0);
                    let extra = if badge.is_some() { badge_w + 6.0 } else { 0.0 };
                    let width = tab_width(title, extra);
                    let tab_rect = Rect::from_min_size(
                        Pos2::new(x, rect.top()),
                        Vec2::new(width, rect.height()),
                    );
                    tab_rects.push((*id, tab_rect));
                    // Only reveal the newly switched/opened active tab once so
                    // manual horizontal wheel scrolling is not snapped back.
                    if active == Some(*id)
                        && reveal_changed
                        && !ui.clip_rect().contains_rect(tab_rect)
                    {
                        ui.scroll_to_rect(tab_rect, None);
                    }
                    let is_active = active == Some(*id);
                    let body = Rect::from_min_max(
                        tab_rect.min,
                        Pos2::new(tab_rect.right() - 24.0, tab_rect.bottom()),
                    );
                    let close_rect = Rect::from_min_max(
                        Pos2::new(tab_rect.right() - 24.0, tab_rect.top()),
                        tab_rect.max,
                    );
                    let response = ui.interact(
                        body,
                        ui.scope_id().with(("tab", *id)),
                        Sense::click_and_drag(),
                    );
                    let close_response = ui.interact(
                        close_rect,
                        ui.scope_id().with(("tab-close", *id)),
                        Sense::click(),
                    );
                    if response.drag_started_by(egui::PointerButton::Primary)
                        && !close_response.hovered()
                        && rt.editor_tab_drag.is_none()
                    {
                        rt.editor_tab_drag = Some(crate::runtime::TabDragState {
                            tab_id: *id,
                            start_pos: response
                                .interact_pointer_pos()
                                .unwrap_or_else(|| body.center()),
                            active: false,
                        });
                    }
                    if theme.style.pill_tabs {
                        let pill = tab_rect.shrink2(Vec2::new(2.0, 4.0));
                        let cr = egui::CornerRadius::same(theme.style.control_radius);
                        if is_active {
                            ui.painter().rect_filled(pill, cr, p.editor);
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
                            let ht = crate::widgets::hover_t(
                                ui,
                                ui.scope_id().with(("tab-hov", *id)),
                                response.hovered() || close_response.hovered(),
                            );
                            if ht > 0.01 {
                                ui.painter()
                                    .rect_filled(pill, cr, p.hover.gamma_multiply(ht));
                            }
                        }
                    } else if is_active {
                        crate::widgets::paint_island_top_clipped_rect(
                            ui.painter(),
                            tab_rect,
                            scroll_bounds,
                            r_in,
                            p.editor,
                        );
                        // Active tab accent underline
                        let bar_inset = if theme.scheme == lazecode_core::UiScheme::InkSanctuary {
                            10.0
                        } else {
                            0.0
                        };
                        ui.painter().rect_filled(
                            Rect::from_min_max(
                                Pos2::new(tab_rect.left() + bar_inset, rect.bottom() - 2.0),
                                Pos2::new(tab_rect.right() - bar_inset, rect.bottom()),
                            ),
                            egui::CornerRadius::ZERO,
                            p.accent,
                        );
                    } else {
                        let ht = crate::widgets::hover_t(
                            ui,
                            ui.scope_id().with(("tab-hov", *id)),
                            response.hovered() || close_response.hovered(),
                        );
                        if ht > 0.01 {
                            crate::widgets::paint_island_top_clipped_rect(
                                ui.painter(),
                                tab_rect,
                                scroll_bounds,
                                r_in,
                                p.hover.gamma_multiply(ht),
                            );
                        }
                        if !theme.dark {
                            ui.painter().vline(
                                tab_rect.right(),
                                (tab_rect.top() + 7.0)..=(tab_rect.bottom() - 7.0),
                                Stroke::new(1.0, p.hairline),
                            );
                        }
                    }
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(tab_rect.left() + 14.0, tab_rect.center().y),
                        Vec2::splat(13.0),
                    );
                    if let Some(path) = path.as_deref() {
                        crate::icons::paint_file(ui.painter(), icon_rect, path, theme, false);
                    } else {
                        paint_icon(
                            ui.painter(),
                            icon_rect,
                            Icon::File,
                            if is_active { p.accent } else { p.text3 },
                        );
                    }
                    let badge_left = close_rect.left() - 5.0 - badge_w;
                    let text_right = if badge.is_some() {
                        badge_left - 3.0
                    } else if *dirty {
                        close_rect.left() - 18.0
                    } else {
                        close_rect.left() - 4.0
                    };
                    let text_rect = Rect::from_min_max(
                        Pos2::new(tab_rect.left() + 24.0, tab_rect.top()),
                        Pos2::new(text_right, tab_rect.bottom()),
                    );
                    text_clipped(
                        ui.painter(),
                        text_rect,
                        title,
                        FontId::proportional(13.0),
                        if is_active { p.text } else { p.text2 },
                        Align2::LEFT_CENTER,
                    );
                    if let Some(badge) = badge {
                        let badge_rect = Rect::from_center_size(
                            Pos2::new(badge_left + badge_w * 0.5, tab_rect.center().y),
                            Vec2::new(badge_w, 14.0),
                        );
                        let (badge_bg, badge_fg) = if *deleted {
                            (p.amber.gamma_multiply(0.20), p.amber)
                        } else {
                            (p.accent_soft, p.accent)
                        };
                        ui.painter()
                            .rect_filled(badge_rect, egui::CornerRadius::same(3), badge_bg);
                        ui.painter().text(
                            badge_rect.center(),
                            Align2::CENTER_CENTER,
                            badge,
                            if *deleted {
                                FontId::proportional(10.5)
                            } else {
                                FontId::monospace(10.0)
                            },
                            badge_fg,
                        );
                    } else if *dirty {
                        ui.painter().circle_filled(
                            Pos2::new(close_rect.left() - 10.0, tab_rect.center().y),
                            2.6,
                            p.accent,
                        );
                    }
                    if close_response.hovered() || (is_active && !dirty) {
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(close_rect.center(), Vec2::splat(12.0)),
                            Icon::X,
                            if close_response.hovered() {
                                p.text
                            } else {
                                p.text3
                            },
                        );
                    }
                    let dragging_now = rt.editor_tab_drag.is_some_and(|d| d.active);
                    if close_response.clicked() || response.middle_clicked() {
                        close = Some(*id);
                    } else if response.clicked() && !dragging_now {
                        rt.focus_list_region(model, crate::runtime::ActiveListRegion::Editor);
                        model.projects[index].activate_tab(*id);
                        rt.set_editor_focus(*id);
                        if model.ui.auto_locate {
                            model.locate_active_file(true);
                        }
                    } else if response.secondary_clicked() {
                        rt.focus_list_region(model, crate::runtime::ActiveListRegion::Editor);
                        rt.open_menu(
                            crate::runtime::MenuKind::EditorTabContext {
                                project: index,
                                tab_id: *id,
                            },
                            tab_rect,
                            path.clone(),
                        );
                    }
                    x = tab_rect.right() + 1.0;
                }
                let (completed, is_dragging) = crate::widgets::finish_or_paint_tab_drag(
                    ui,
                    &mut rt.editor_tab_drag,
                    &tab_rects,
                    canvas_rect.top()..=canvas_rect.bottom(),
                    p.accent,
                );
                drag_reorder = completed;
                // Keep the rest of the bar draggable / empty.
                let rest = Rect::from_min_max(Pos2::new(x, canvas_rect.top()), canvas_rect.max);
                if rest.width() > 4.0 && !is_dragging {
                    let drag = ui.interact(
                        rest,
                        ui.scope_id().with("tabbar-drag"),
                        Sense::click_and_drag(),
                    );
                    if drag.dragged() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                }
            });
    });
    if !tabs.is_empty() {
        rt.last_revealed_tab = active;
    }
    if let Some((tab_id, target_slot)) = drag_reorder {
        model.projects[index].move_active_worktree_tab(tab_id, target_slot);
    }
    if let Some(id) = close {
        if let Some(tab) = model.projects[index].tab_by_id(id) {
            if tab.is_dirty() {
                rt.dialog = crate::runtime::DialogState::CloseDirtyTab {
                    tab_id: id,
                    name: tab.title(),
                };
            } else {
                let was_compare = matches!(tab.kind, lazecode_core::TabKind::Compare(_));
                if Some(id) == active {
                    rt.last_revealed_tab = None;
                }
                model.close_tab(index, id);
                if was_compare {
                    // 关闭比较页即结束会话（稳定版关闭标签页同理）。
                    model.ui.compare_branches = lazecode_core::CompareBranchesState::default();
                }
                if rt.editor_focus == Some(id) {
                    rt.editor_focus = None;
                }
            }
        }
    }
    if let Some(command) = pending.take() {
        model.queue(command);
    }
}

pub(super) fn draw_crumbs(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    index: usize,
    tab_id: u64,
) {
    let p = theme.palette;
    if theme.style.island_radius == 0 {
        ui.painter().rect_filled(rect, 0.0, p.editor);
    }
    let line_x = if theme.style.island_radius > 0 {
        (rect.left() + 1.0)..=(rect.right() - 1.0)
    } else {
        rect.left()..=rect.right()
    };
    ui.painter().hline(
        line_x,
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let (is_annotated, _cur_mode, path) = {
        let Some(tab) = model.projects[index].tab_by_id(tab_id) else {
            return;
        };
        let p_str = tab.path().unwrap_or_default().to_string();
        let (ann, mode) = match &tab.kind {
            TabKind::File(f) => (f.annotate, f.md_mode),
            TabKind::Image(_) => (false, lazecode_core::MarkdownViewMode::Code),
            _ => (false, lazecode_core::MarkdownViewMode::Code),
        };
        (ann, mode, p_str)
    };
    let root = model.projects[index].active_root().to_path_buf();
    let relative = std::path::Path::new(&path)
        .strip_prefix(&root)
        .map(|rel| rel.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.clone());
    let parts: Vec<&str> = relative
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let mut x = rect.left() + 12.0;
    let mut dir_acc = PathBuf::new();
    let mut reveal_dir: Option<PathBuf> = None;
    let mut open_symbols = false;
    for (part_index, part) in parts.iter().enumerate() {
        let last = part_index + 1 == parts.len();
        dir_acc.push(part);
        let width = text_width(ui.painter(), part, FontId::proportional(12.0)) + 8.0;
        if x + width > rect.right() - 120.0 {
            break;
        }
        let seg_rect = Rect::from_min_size(
            Pos2::new(x, rect.top() + 3.0),
            Vec2::new(width, rect.height() - 6.0),
        );
        let seg_resp = ui.interact(
            seg_rect,
            ui.scope_id().with(("crumb", tab_id, part_index)),
            Sense::click(),
        );
        let seg_ht = crate::widgets::hover_t(
            ui,
            ui.scope_id().with(("crumb-hov", tab_id, part_index)),
            seg_resp.hovered(),
        );
        if seg_ht > 0.01 {
            ui.painter().rect_filled(
                seg_rect,
                egui::CornerRadius::same(4),
                p.hover.gamma_multiply(seg_ht),
            );
        }
        let base_fg = if last { p.text2 } else { p.text3 };
        ui.painter().text(
            seg_rect.center(),
            Align2::CENTER_CENTER,
            *part,
            FontId::proportional(12.0),
            crate::widgets::mix_color(base_fg, p.text, seg_ht),
        );
        if seg_resp.clicked() {
            if last {
                open_symbols = true;
            } else {
                reveal_dir = Some(dir_acc.clone());
            }
        }
        x += width + 2.0;
        if !last {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(Pos2::new(x + 4.0, rect.center().y), Vec2::splat(9.0)),
                Icon::ChevronRight,
                p.text3,
            );
            x += 10.0;
        }
    }
    if let Some(dir) = reveal_dir {
        model.ui.sidebar_visible = true;
        model.ui.sidebar_view = lazecode_core::SidebarView::Files;
        model.projects[index].root_expanded = true;
        model.projects[index].expanded.insert(dir.clone());
        model.ui.tree_selected = Some(dir.clone());
        model.ui.tree_reveal = Some((dir, false));
    }
    if open_symbols {
        rt.lsp.symbols_request = Some(tab_id);
    }
    let mut btn_x = rect.right() - 36.0;

    // Blame toggle button (clean SVG icon, no emoji)
    btn_x -= 76.0;
    let blame_rect = Rect::from_min_size(
        Pos2::new(btn_x, rect.center().y - 10.0),
        Vec2::new(72.0, 20.0),
    );
    let b_icon = if is_annotated {
        Icon::Check
    } else {
        Icon::Blame
    };
    let mut toggle_blame = false;
    if secondary_button(
        ui,
        blame_rect,
        crate::tr!(model, "Blame", "追溯"),
        Some(b_icon),
        theme,
    )
    .clicked()
    {
        toggle_blame = true;
    }

    if toggle_blame {
        toggle_tab_blame(model, index, tab_id);
    }

    let toggle_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 18.0, rect.center().y),
        Vec2::splat(20.0),
    );
    let response = ui.interact(
        toggle_rect,
        ui.scope_id().with("minimap-toggle"),
        Sense::click(),
    );
    if response.hovered() {
        ui.painter()
            .rect_filled(toggle_rect, egui::CornerRadius::same(4), p.hover);
    }
    paint_icon(
        ui.painter(),
        toggle_rect.shrink(5.0),
        Icon::Layers,
        if model.ui.show_minimap {
            p.text2
        } else {
            p.text3
        },
    );
    if response.clicked() {
        model.ui.show_minimap = !model.ui.show_minimap;
        model.settings.editor.show_minimap = model.ui.show_minimap;
        model.save_settings();
    }
    response.on_hover_text("Toggle minimap");
}

pub(super) fn token_color(kind: TokenKind, theme: &Theme) -> Color32 {
    let p = theme.palette;
    match kind {
        TokenKind::Text => p.text,
        TokenKind::Keyword => p.tok_kw,
        TokenKind::Type => p.tok_type,
        TokenKind::String => p.tok_str,
        TokenKind::Number => p.tok_num,
        TokenKind::Function => p.tok_fn,
        TokenKind::Comment => p.tok_com,
        TokenKind::Punctuation => p.tok_punc,
        TokenKind::Literal => p.tok_lit,
        TokenKind::Variable => p.tok_var,
        TokenKind::Property => p.tok_prop,
        TokenKind::Attribute => p.tok_attr,
    }
}
pub(super) fn draw_markdown_toolbar(
    ui: &mut Ui,
    model: &mut AppModel,
    theme: &Theme,
    rect: Rect,
    index: usize,
    tab_id: u64,
) {
    let p = theme.palette;
    let r = theme.style.island_radius;
    let bar_rect = if r > 0 {
        Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top()),
            Pos2::new(rect.right() - 1.0, rect.bottom()),
        )
    } else {
        rect
    };
    ui.painter().rect_filled(bar_rect, 0.0, p.panel);
    ui.painter().hline(
        bar_rect.x_range(),
        bar_rect.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );

    // Left title: "Markdown"
    ui.painter().text(
        Pos2::new(rect.left() + 14.0, rect.center().y),
        Align2::LEFT_CENTER,
        crate::tr!(model, "Markdown", "Markdown"),
        FontId::proportional(12.0),
        p.text2,
    );

    let cur_mode = model.projects[index]
        .tab_by_id(tab_id)
        .and_then(|tab| match &tab.kind {
            TabKind::File(file) => Some(file.md_mode),
            _ => None,
        })
        .unwrap_or(lazecode_core::MarkdownViewMode::Preview);

    let modes = [
        (
            lazecode_core::MarkdownViewMode::Code,
            crate::tr!(model, "Source", "源码"),
        ),
        (
            lazecode_core::MarkdownViewMode::Preview,
            crate::tr!(model, "Preview", "预览"),
        ),
        (
            lazecode_core::MarkdownViewMode::Split,
            crate::tr!(model, "Split", "分栏"),
        ),
    ];

    let pill_w = 186.0;
    let pill_h = 24.0;
    let pill_rect = Rect::from_min_size(
        Pos2::new(rect.right() - pill_w - 12.0, rect.center().y - pill_h * 0.5),
        Vec2::new(pill_w, pill_h),
    );
    let r = theme.style.control_radius.min(6);
    ui.painter()
        .rect_filled(pill_rect, egui::CornerRadius::same(r), p.panel);
    ui.painter().rect_stroke(
        pill_rect,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );

    let btn_w = (pill_w - 4.0) / 3.0;
    let active_idx = modes
        .iter()
        .position(|(m, _)| *m == cur_mode)
        .unwrap_or(0) as f32;
    let slide_idx = crate::motion::anim_value(
        ui.ctx(),
        ui.scope_id().with(("md-mode-slide", tab_id)),
        active_idx,
        crate::motion::INDICATOR_SECS,
    );
    let active_pill = Rect::from_min_size(
        Pos2::new(
            pill_rect.left() + 2.0 + slide_idx * btn_w,
            pill_rect.top() + 2.0,
        ),
        Vec2::new(btn_w, pill_h - 4.0),
    );
    ui.painter().rect_filled(
        active_pill,
        egui::CornerRadius::same(r.saturating_sub(1).max(3)),
        p.active,
    );

    let mut change_mode = None;
    for (i, (m, label)) in modes.into_iter().enumerate() {
        let btn_rect = Rect::from_min_size(
            Pos2::new(
                pill_rect.left() + 2.0 + i as f32 * btn_w,
                pill_rect.top() + 2.0,
            ),
            Vec2::new(btn_w, pill_h - 4.0),
        );
        let is_active = cur_mode == m;
        let id = ui.scope_id().with(("md-mode", i));
        let resp = ui.interact(btn_rect, id, Sense::click());
        let ht = crate::widgets::hover_t(ui, id.with("hov"), !is_active && resp.hovered());
        if ht > 0.01 {
            ui.painter().rect_filled(
                btn_rect,
                egui::CornerRadius::same(r.saturating_sub(1).max(3)),
                p.hover.gamma_multiply(ht),
            );
        }
        let active_blend = (1.0 - (slide_idx - i as f32).abs()).clamp(0.0, 1.0);
        ui.painter().text(
            btn_rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.5),
            crate::widgets::mix_color(p.text2, p.text_bright, active_blend),
        );
        if resp.clicked() {
            change_mode = Some(m);
        }
    }

    if let Some(m) = change_mode {
        if let Some(tab) = model.projects[index].tab_mut_by_id(tab_id) {
            if let TabKind::File(file) = &mut tab.kind {
                file.md_mode = m;
            }
        }
    }
}

pub(crate) fn toggle_tab_blame(model: &mut AppModel, index: usize, tab_id: u64) {
    let zh = model.settings.language.is_zh();
    let Some(project_root) = model
        .projects
        .get(index)
        .map(|p| p.active_root().to_path_buf())
    else {
        return;
    };
    let mut notice = None;
    if let Some(tab) = model.projects[index].tab_mut_by_id(tab_id) {
        if let TabKind::File(file) = &mut tab.kind {
            file.annotate = !file.annotate;
            if file.annotate && file.blame.is_none() {
                let rel = file
                    .doc
                    .path
                    .strip_prefix(&project_root)
                    .unwrap_or(&file.doc.path)
                    .to_string_lossy()
                    .to_string();
                match lazecode_git::blame(&project_root, &rel) {
                    Ok(lines) if lines.is_empty() => {
                        notice = Some(if zh {
                            "该文件没有可用的 Blame 数据".to_string()
                        } else {
                            "No blame data for this file".to_string()
                        });
                    }
                    Ok(lines) => file.blame = Some(lines),
                    Err(err) => {
                        notice = Some(format!(
                            "{}: {err}",
                            if zh { "Blame 失败" } else { "Blame failed" }
                        ));
                    }
                }
            }
        }
    }
    if let Some(message) = notice {
        model.toast(message, lazecode_core::ToastKind::Warning);
    }
}
