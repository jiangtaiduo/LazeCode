use egui::{pos2, vec2, CornerRadius, Rect, Stroke, StrokeKind, Ui};

use lazecode_core::{AppModel, PanelTab, SidebarView};

use crate::runtime::UiRuntime;
use crate::theme::Theme;
use crate::widgets::paint_island_frame;

/// Legacy baseline constants kept public for external callers/tests.
pub const STRIP_W: f32 = 50.0;
pub const TITLEBAR_H: f32 = 40.0;
pub const STATUS_H: f32 = 26.0;
pub const TABBAR_H: f32 = 30.0;
pub const PANEL_HEAD_H: f32 = 34.0;
pub const SPLITTER: f32 = 4.0;

pub struct Layout {
    pub full: Rect,
    pub titlebar: Rect,
    pub workspace: Rect,
    pub strip: Rect,
    pub sidebar: Option<Rect>,
    pub stage: Rect,
    pub editor: Rect,
    pub terminal_dock: Option<Rect>,
    pub panel: Option<Rect>,
    pub status: Rect,
}

/// Drawer width for the active view: the Commit drawer persists its own
/// width (stable `ide_commit_drawer_width`), the file tree keeps the
/// classic sidebar width.
fn drawer_width(model: &AppModel) -> f32 {
    match model.ui.sidebar_view {
        SidebarView::Git => model.ui.commit_width,
        SidebarView::Compare => model.ui.compare_width,
        SidebarView::Files | SidebarView::Consoles => model.ui.sidebar_width,
    }
}

pub fn compute_layout(full: Rect, model: &AppModel) -> Layout {
    let theme = Theme::for_settings(&model.settings);
    compute_layout_for(full, model, &theme)
}

pub fn compute_layout_for(full: Rect, model: &AppModel, theme: &Theme) -> Layout {
    let s = theme.style;
    let gap = s.island_gap;
    let titlebar = Rect::from_min_max(full.min, pos2(full.right(), full.top() + s.titlebar_h));

    if model.ui.zen_mode {
        let status = Rect::from_min_max(pos2(full.left(), full.bottom()), full.max);
        let pad_x = (gap * 2.0).max(if s.editor_content_pad > 0.0 {
            16.0
        } else {
            0.0
        });
        let pad_b = pad_x.min(12.0);
        let workspace = Rect::from_min_max(
            pos2(full.left() + pad_x, titlebar.bottom() + pad_b * 0.5),
            pos2(full.right() - pad_x, full.bottom() - pad_b),
        );
        let strip = Rect::from_min_max(workspace.min, pos2(workspace.left(), workspace.bottom()));
        return Layout {
            full,
            titlebar,
            workspace,
            strip,
            sidebar: None,
            stage: workspace,
            editor: workspace,
            terminal_dock: None,
            panel: None,
            status,
        };
    }

    // The status bar spans the full window width; the project rail ends
    // above it so the bottom-left status text aligns with the window edge.
    let status = Rect::from_min_max(pos2(full.left(), full.bottom() - s.status_h), full.max);
    let v_pad = if gap > 0.0 { (gap * 0.35).round() } else { 0.0 };
    let workspace = Rect::from_min_max(
        pos2(full.left() + gap, titlebar.bottom() + v_pad),
        pos2(full.right() - gap, status.top() - v_pad),
    );
    let strip = Rect::from_min_max(
        workspace.min,
        pos2(workspace.left() + s.strip_w, workspace.bottom()),
    );
    let mut stage_left = strip.right() + gap;
    let has_project = !model.projects.is_empty();
    let active_single = model
        .active_project()
        .is_some_and(|project| project.is_single_file);
    // Single files has no project tree or Git drawer. The console drawer is
    // still allowed because ad-hoc files often need a shell.
    let sidebar_allowed =
        !active_single || model.ui.sidebar_view == lazecode_core::SidebarView::Consoles;
    let sidebar = if model.ui.sidebar_visible && has_project && sidebar_allowed {
        let max_width = (workspace.width() - s.strip_w - gap * 2.0 - 360.0).max(180.0);
        let width = drawer_width(model).clamp(180.0, max_width);
        let rect = Rect::from_min_max(
            pos2(stage_left, workspace.top()),
            pos2(stage_left + width, workspace.bottom()),
        );
        stage_left = rect.right() + gap;
        Some(rect)
    } else {
        None
    };
    let stage = Rect::from_min_max(pos2(stage_left, workspace.top()), workspace.max);
    let dock_gap = gap.max(SPLITTER);
    let is_right = model.ui.terminal_placement == lazecode_core::TerminalPlacement::Right;
    let (show_panel, show_terminal_bottom) = if is_right {
        (model.ui.panel_visible, false)
    } else if model.ui.terminal_visible {
        (false, true)
    } else {
        (model.ui.panel_visible, false)
    };

    let panel_height = if show_panel {
        if model.ui.panel_maximised {
            stage.height()
        } else {
            let max_height = drag_limit_gap(stage.height(), dock_gap);
            model.ui.panel_height.clamp(120.0, max_height)
        }
    } else {
        0.0
    };
    let panel = if show_panel && has_project && !active_single {
        Some(Rect::from_min_max(
            pos2(stage.left(), stage.bottom() - panel_height),
            pos2(stage.right(), stage.bottom()),
        ))
    } else {
        None
    };

    let terminal_dock = if has_project {
        if is_right && model.ui.terminal_visible {
            if model.ui.terminal_maximised {
                Some(Rect::from_min_max(stage.min, stage.max))
            } else {
                let max_width = drag_limit_gap(stage.width(), dock_gap);
                let dock_width = model.ui.terminal_width.clamp(240.0, max_width);
                let upper_limit = panel
                    .as_ref()
                    .map(|p| p.top() - dock_gap)
                    .unwrap_or_else(|| stage.bottom());
                Some(Rect::from_min_max(
                    pos2(stage.right() - dock_width, stage.top()),
                    pos2(stage.right(), upper_limit),
                ))
            }
        } else if show_terminal_bottom {
            let dock_height = if model.ui.terminal_maximised {
                stage.height()
            } else {
                let max_height = drag_limit_gap(stage.height(), dock_gap);
                model.ui.terminal_height.clamp(120.0, max_height)
            };
            Some(Rect::from_min_max(
                pos2(stage.left(), stage.bottom() - dock_height),
                pos2(stage.right(), stage.bottom()),
            ))
        } else {
            None
        }
    } else {
        None
    };
    let editor = if (show_panel && model.ui.panel_maximised)
        || (model.ui.terminal_visible && model.ui.terminal_maximised)
    {
        Rect::from_min_max(stage.min, stage.min)
    } else if is_right {
        let right_bound = terminal_dock
            .as_ref()
            .map(|dock| dock.left() - dock_gap)
            .unwrap_or_else(|| stage.right());
        if let Some(panel) = &panel {
            Rect::from_min_max(stage.min, pos2(right_bound, panel.top() - dock_gap))
        } else {
            Rect::from_min_max(stage.min, pos2(right_bound, stage.bottom()))
        }
    } else if let Some(dock) = &terminal_dock {
        Rect::from_min_max(stage.min, pos2(stage.right(), dock.top() - dock_gap))
    } else if let Some(panel) = &panel {
        Rect::from_min_max(stage.min, pos2(stage.right(), panel.top() - dock_gap))
    } else {
        Rect::from_min_max(stage.min, pos2(stage.right(), stage.bottom()))
    };
    Layout {
        full,
        titlebar,
        workspace,
        strip,
        sidebar,
        stage,
        editor,
        terminal_dock,
        panel,
        status,
    }
}

fn drag_limit_gap(stage_size: f32, gap: f32) -> f32 {
    (stage_size - gap).max(120.0)
}

pub fn draw(ui: &mut Ui, model: &mut AppModel, rt: &mut UiRuntime) {
    rt.frame_count = rt.frame_count.wrapping_add(1);
    rt.filter_ime_enter(ui);
    rt.dismiss_diff_mode_if_clicked_outside(ui.ctx(), model);
    // A focused console/editor owns the keyboard, but egui still runs Tab
    // focus navigation over clickable widgets and treats Enter/Space on the
    // focused widget as a click (FAKE_PRIMARY_CLICKED). Tab completion or
    // indentation followed by Enter therefore activated whichever widget got
    // focus — a project-rail tile switched projects mid-command. Keep egui
    // focus off while a text surface owns input; it receives Tab/Enter itself.
    if rt.typing_surface_owns_keys(model, ui.ctx()) {
        crate::runtime::UiRuntime::clear_egui_focus(ui.ctx());
    }
    egui_extras::install_image_loaders(ui.ctx());
    model.sync_worktree_view();
    // The core can drop panes without going through the UI close paths
    // (`settle_single_files_workspace`), so reconcile per-pane caches here.
    rt.prune_terminal_caches(model);
    // A drag that ends while the tree is not drawn (view/tool switch mid-drag,
    // release outside the window) would otherwise keep `tree_drag_paths` and
    // move those files on the next unrelated tree click. While the tree *is*
    // drawn it owns the drop and clears the field itself.
    let tree_drawn = model.ui.sidebar_visible
        && model.active_project.is_some()
        && model.ui.sidebar_view == lazecode_core::SidebarView::Files;
    if !tree_drawn && rt.tree_drag_paths.is_some() && ui.input(|i| i.pointer.any_released()) {
        rt.tree_drag_paths = None;
    }
    model.sync_lsp();
    crate::lsp_ui::poll(ui.ctx(), model, rt);
    let mode = model.settings.theme;
    let skin = model.settings.skin();
    let scheme = model.settings.ui_scheme;
    let translucency = model.settings.window_translucency;
    let theme = Theme::with_scheme(mode, skin, scheme, translucency);
    if rt.applied_theme != Some((mode, skin, scheme, translucency)) {
        theme.apply(ui.ctx());
        rt.applied_theme = Some((mode, skin, scheme, translucency));
    }
    let layout = compute_layout_for(ui.max_rect(), model, &theme);

    // 「Commit & Push」提交成功后的一-shot：打开 Push 对话框（对齐稳定
    // 版 Commit and Push...）。标志由 JobResult 消费点置位。
    if model.ui.open_push_dialog {
        model.ui.open_push_dialog = false;
        if let Some(project) = model.active_project() {
            let branch = project.branch();
            let remote = project
                .remotes
                .first()
                .map(|info| info.name.clone())
                .unwrap_or_else(|| "origin".to_string());
            rt.dialog = crate::overlays::push_dialog_state(project, remote, branch);
        }
    }

    // Focus follows the pointer: clicking outside the editor or terminal
    // releases that surface's keyboard focus before the click is handled.
    if ui.ctx().input(|input| input.pointer.any_pressed()) {
        if let Some(pos) = ui.ctx().pointer_interact_pos() {
            let blocked = rt.blocks_input(model)
                || rt.menu.is_some()
                || rt.menu_hit_rects.iter().any(|r| r.contains(pos));
            if !blocked {
                let on_compare_branches = model
                    .active_project()
                    .and_then(|project| project.active_tab.and_then(|id| project.tab_by_id(id)))
                    .is_some_and(|tab| matches!(tab.kind, lazecode_core::TabKind::Compare(_)));
                if layout.terminal_dock.is_some_and(|dock| dock.contains(pos)) {
                    rt.focus_list_region(model, crate::runtime::ActiveListRegion::Terminal);
                } else if layout.editor.contains(pos) && !on_compare_branches {
                    rt.focus_list_region(model, crate::runtime::ActiveListRegion::Editor);
                }
            }
            if !layout.editor.contains(pos) {
                rt.editor_focus = None;
                if let Some(state) = rt.lsp.completion.take() {
                    if let Some(id) = state.request {
                        model.lsp.cancel(id);
                    }
                }
                if let Some(state) = rt.lsp.symbols.take() {
                    if let Some(id) = state.request {
                        model.lsp.cancel(id);
                    }
                }
                if let Some(state) = rt.lsp.hover.take() {
                    if let Some(id) = state.request {
                        model.lsp.cancel(id);
                    }
                }
            }
            if !layout.terminal_dock.is_some_and(|dock| dock.contains(pos)) {
                rt.terminal_focus = None;
            }
        }
    }

    let p = theme.palette;
    let s = theme.style;
    let painter = ui.painter().clone();
    let island_mode = s.island_radius > 0;
    let dock_gap = s.island_gap.max(SPLITTER);
    let editor_focused = rt.editor_focus.is_some();
    let terminal_focused = rt.terminal_focus.is_some();

    painter.rect_filled(layout.full, 0.0, p.shell_bg);
    painter.rect_filled(layout.titlebar, 0.0, theme.chrome_titlebar());
    if !model.ui.zen_mode {
        if island_mode {
            paint_island_frame(&painter, layout.strip, p.rail, false, &theme);
        } else {
            painter.rect_filled(layout.strip, 0.0, theme.chrome_rail());
            painter.vline(
                layout.strip.right() - 0.5,
                layout.strip.y_range(),
                Stroke::new(1.0, p.hairline),
            );
        }
        if let Some(sidebar) = layout.sidebar {
            if island_mode {
                let sb_focus =
                    !editor_focused && !terminal_focused && ui.rect_contains_pointer(sidebar);
                paint_island_frame(&painter, sidebar, p.sidebar, sb_focus, &theme);
            } else {
                painter.rect_filled(sidebar, 0.0, theme.chrome_sidebar());
                painter.vline(
                    sidebar.right() - 0.5,
                    sidebar.y_range(),
                    Stroke::new(1.0, p.border),
                );
            }
        }
    }
    if island_mode {
        paint_island_frame(&painter, layout.editor, p.editor, editor_focused, &theme);
    } else {
        painter.rect_filled(layout.stage, 0.0, p.editor);
    }
    if !model.ui.zen_mode {
        painter.rect_filled(layout.status, 0.0, theme.chrome_statusbar());
        if !island_mode {
            painter.hline(
                layout.status.x_range(),
                layout.status.top() + 0.5,
                Stroke::new(1.0, p.border_soft),
            );
        }
    }
    if let Some(panel) = layout.panel {
        if island_mode {
            let p_focus = !editor_focused && !terminal_focused && ui.rect_contains_pointer(panel);
            paint_island_frame(&painter, panel, p.panel, p_focus, &theme);
        } else {
            painter.rect_filled(panel, 0.0, p.panel);
            painter.hline(
                panel.x_range(),
                panel.top() + 0.5,
                Stroke::new(1.0, p.border),
            );
        }
    }

    // egui hands the wheel to every scroll surface containing the pointer
    // (first consumer wins; no z-order test), and panels draw before
    // overlays. While an overlay owns the pointer — modals anywhere, popover
    // menus inside their rect — stash the delta away from the panels here and
    // hand it back just before the overlay pass below.
    let menu_rects = rt.take_menu_hit_rects();
    let overlay_wheel = ui.input_mut(|input| {
        if rt.blocks_wheel(model, input.pointer.interact_pos(), &menu_rects) {
            core::mem::take(&mut input.smooth_scroll_delta)
        } else {
            egui::Vec2::ZERO
        }
    });
    if !model.ui.zen_mode {
        crate::strip::draw(ui, model, rt, &theme, layout.strip);
    }
    crate::titlebar::draw(ui, model, rt, &theme, layout.titlebar);
    if let Some(sidebar) = layout.sidebar {
        crate::sidebar::draw(ui, model, rt, &theme, sidebar);
        if island_mode {
            let sb_focus =
                !editor_focused && !terminal_focused && ui.rect_contains_pointer(sidebar);
            paint_island_border_overlay(&painter, sidebar, sb_focus, &theme);
        }
        splitter_vertical(
            ui,
            model,
            rt,
            &theme,
            sidebar.y_range(),
            sidebar.right() + s.island_gap * 0.5,
        );
    }
    if layout.editor.height() >= 35.0 && layout.editor.width() >= 10.0 {
        crate::editor::draw(ui, model, rt, &theme, layout.editor);
        if island_mode {
            paint_island_border_overlay(&painter, layout.editor, editor_focused, &theme);
        }
    }
    if let Some(dock) = layout.terminal_dock {
        if island_mode {
            paint_island_frame(&painter, dock, p.panel, terminal_focused, &theme);
        } else {
            painter.rect_filled(dock, 0.0, p.panel);
        }
        let is_right = model.ui.terminal_placement == lazecode_core::TerminalPlacement::Right;
        if is_right {
            if !island_mode {
                painter.vline(
                    dock.left() - 0.5,
                    dock.y_range(),
                    Stroke::new(1.0, p.border),
                );
            }
            if !model.ui.terminal_maximised {
                splitter_terminal_vertical(
                    ui,
                    model,
                    rt,
                    &theme,
                    dock.y_range(),
                    dock.left() - dock_gap * 0.5,
                    layout.stage,
                );
            }
        } else {
            if !island_mode {
                painter.hline(dock.x_range(), dock.top() + 0.5, Stroke::new(1.0, p.border));
            }
            if !model.ui.terminal_maximised {
                splitter_terminal(
                    ui,
                    model,
                    rt,
                    &theme,
                    dock.x_range(),
                    dock.top() - dock_gap * 0.5,
                    layout.stage,
                );
            }
        }
        crate::panel::draw_terminal_dock(ui, model, rt, &theme, dock);
        if island_mode {
            paint_island_border_overlay(&painter, dock, terminal_focused, &theme);
        }
    }
    if let Some(panel) = layout.panel {
        if !model.ui.panel_maximised {
            splitter_horizontal(
                ui,
                model,
                rt,
                &theme,
                panel.x_range(),
                panel.top() - dock_gap * 0.5,
                layout.stage,
            );
        }
        crate::panel::draw(ui, model, rt, &theme, panel);
        if island_mode {
            let p_focus = !editor_focused && !terminal_focused && ui.rect_contains_pointer(panel);
            paint_island_border_overlay(&painter, panel, p_focus, &theme);
        }
    }
    if !model.ui.zen_mode {
        crate::statusbar::draw(ui, model, rt, &theme, layout.status);
    }
    // Overlay phase: settings, dialogs and popover menus scroll with the
    // wheel the panels were denied above.
    if overlay_wheel != egui::Vec2::ZERO {
        ui.input_mut(|input| input.smooth_scroll_delta = overlay_wheel);
    }
    crate::lsp_ui::draw_popups(ui, model, rt, &theme);

    // Full-screen hit-test blocker: above the shell chrome, below every
    // overlay drawn after it.
    if rt.blocks_input(model) {
        ui.interact(
            layout.full,
            ui.scope_id().with("lazecode-modal-input-blocker"),
            egui::Sense::click_and_drag(),
        );
    }

    if rt.settings_open {
        crate::settings::draw(ui, model, rt, &theme);
    }
    if rt.search.open {
        crate::search::draw(ui, model, rt, &theme);
    }
    if model.ui.command_palette_open {
        crate::palette::draw(ui, model, rt, &theme);
    }
    crate::overlays::draw(ui, model, rt, &theme);
    crate::toast::draw(
        ui,
        model,
        rt,
        &theme,
        layout.full,
        layout.titlebar.bottom() + 10.0,
    );
    crate::shortcuts::handle(ui, model, rt);
    rt.prune_media_caches(ui.ctx(), model);
    rt.last_frame = std::time::Instant::now();
}

fn splitter_vertical(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    y_range: egui::Rangef,
    x: f32,
) {
    // Stable `.drawer-resizer-v`: 12px hit area with a 2px hairline that
    // turns accent on hover.
    let rect = Rect::from_min_max(pos2(x - 6.0, y_range.min), pos2(x + 6.0, y_range.max));
    let response = ui.interact(
        rect,
        ui.scope_id().with("sidebar-splitter"),
        egui::Sense::drag(),
    );
    let active = response.hovered() || response.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        ui.painter().rect_filled(
            Rect::from_min_max(pos2(x - 1.0, y_range.min), pos2(x + 1.0, y_range.max)),
            egui::CornerRadius::same(1),
            theme.palette.accent,
        );
    }
    if response.dragged() {
        let width = drawer_width(model) + response.drag_delta().x;
        match model.ui.sidebar_view {
            SidebarView::Git => model.ui.commit_width = width.clamp(240.0, 640.0),
            SidebarView::Compare => model.ui.compare_width = width.clamp(240.0, 640.0),
            SidebarView::Files | SidebarView::Consoles => {
                model.ui.sidebar_width = width.clamp(180.0, 520.0)
            }
        }
        rt.sidebar_drag = true;
    } else if rt.sidebar_drag {
        rt.sidebar_drag = false;
        model.settings.sidebar_width = model.ui.sidebar_width;
        model.settings.commit_drawer_width = model.ui.commit_width;
        model.settings.compare_drawer_width = model.ui.compare_width;
        model.save_settings();
    }
}

fn splitter_terminal(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    x_range: egui::Rangef,
    y: f32,
    stage: Rect,
) {
    let rect = Rect::from_min_max(
        pos2(x_range.min, y - 6.0),
        pos2(x_range.max, y + SPLITTER + 6.0),
    );
    let response = ui.interact(
        rect,
        ui.scope_id().with("terminal-splitter"),
        egui::Sense::drag(),
    );
    let active = response.hovered() || response.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        ui.painter().rect_filled(
            Rect::from_min_max(pos2(x_range.min, y + 1.0), pos2(x_range.max, y + 3.0)),
            egui::CornerRadius::same(1),
            theme.palette.accent,
        );
    }
    if response.dragged() {
        model.ui.terminal_height = dock_drag_target(
            model.ui.terminal_height,
            response.drag_delta().y,
            120.0,
            drag_limit(stage.height()),
        );
        rt.panel_drag = true;
    } else if rt.panel_drag {
        // 与面板共用拖拽标志；面板自身不在拖拽时才落盘终端高度。
        rt.panel_drag = false;
        model.save_settings();
    }
}

fn splitter_terminal_vertical(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    y_range: egui::Rangef,
    x: f32,
    stage: Rect,
) {
    let rect = Rect::from_min_max(
        pos2(x - 6.0, y_range.min),
        pos2(x + SPLITTER + 6.0, y_range.max),
    );
    let response = ui.interact(
        rect,
        ui.scope_id().with("terminal-splitter-vert"),
        egui::Sense::drag(),
    );
    let active = response.hovered() || response.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        ui.painter().rect_filled(
            Rect::from_min_max(pos2(x + 1.0, y_range.min), pos2(x + 3.0, y_range.max)),
            egui::CornerRadius::same(1),
            theme.palette.accent,
        );
    }
    if response.dragged() {
        model.ui.terminal_width = dock_drag_target(
            model.ui.terminal_width,
            response.drag_delta().x,
            240.0,
            drag_limit(stage.width()),
        );
        rt.terminal_drag = true;
    } else if rt.terminal_drag {
        rt.terminal_drag = false;
        model.save_workspace();
    }
}

/// Largest dock size reachable by dragging: leaves the splitter just inside
/// the stage. Button-maximised docks bypass this and use the whole stage.
fn drag_limit(stage_size: f32) -> f32 {
    (stage_size - SPLITTER).max(120.0)
}

/// A drag only changes the size. It never enters the maximise state, so the
/// splitter stays available to drag the dock back down.
fn dock_drag_target(current: f32, drag: f32, min: f32, max: f32) -> f32 {
    (current - drag).clamp(min, max)
}

fn panel_drag_target(current: f32, drag_y: f32, stage: Rect) -> f32 {
    dock_drag_target(current, drag_y, 120.0, drag_limit(stage.height()))
}

fn splitter_horizontal(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    x_range: egui::Rangef,
    y: f32,
    stage: Rect,
) {
    let rect = Rect::from_min_max(
        pos2(x_range.min, y - 6.0),
        pos2(x_range.max, y + SPLITTER + 6.0),
    );
    let response = ui.interact(
        rect,
        ui.scope_id().with("panel-splitter"),
        egui::Sense::drag(),
    );
    let active = response.hovered() || response.dragged();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        ui.painter().rect_filled(
            Rect::from_min_max(pos2(x_range.min, y + 1.0), pos2(x_range.max, y + 3.0)),
            egui::CornerRadius::same(1),
            theme.palette.accent,
        );
    }
    if response.dragged() {
        model.ui.panel_height =
            panel_drag_target(model.ui.panel_height, response.drag_delta().y, stage);
        rt.panel_drag = true;
    } else if rt.panel_drag {
        rt.panel_drag = false;
        model.settings.panel_height = model.ui.panel_height;
        model.save_settings();
    }
}

/// Scope helper: create a clipped child UI covering exactly `rect`.
pub fn region<R>(ui: &mut Ui, rect: Rect, id: &'static str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .id_salt(id)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    add(&mut child)
}

/// Overlay crisp rounded island border & optional active focus ring after child
/// panels paint, ensuring clean outer corners regardless of child fills.
fn paint_island_border_overlay(painter: &egui::Painter, rect: Rect, focused: bool, theme: &Theme) {
    let r = theme.style.island_radius;
    if r == 0 {
        return;
    }
    let p = theme.palette;
    let border = if focused && theme.style.focus_halo {
        p.focus_ring
    } else {
        p.border_soft
    };
    painter.rect_stroke(
        rect,
        CornerRadius::same(r),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
}

/// `true` when the active project changed this frame.
pub fn panel_tab(model: &AppModel) -> PanelTab {
    model.ui.panel_tab
}

pub fn sidebar_view(model: &AppModel) -> SidebarView {
    model.ui.sidebar_view
}

pub fn placeholder_size() -> egui::Vec2 {
    vec2(0.0, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_reaches_full_size_and_can_return() {
        let stage = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 900.0));
        let full = drag_limit(stage.height());
        assert!(full >= 880.0);
        assert_eq!(panel_drag_target(300.0, -1000.0, stage), full);
        assert_eq!(panel_drag_target(full, 1000.0, stage), 120.0);

        let full_width = drag_limit(stage.width());
        assert_eq!(
            dock_drag_target(400.0, -1000.0, 240.0, full_width),
            full_width
        );
        assert_eq!(
            dock_drag_target(full_width, 1000.0, 240.0, full_width),
            240.0
        );
    }
}
