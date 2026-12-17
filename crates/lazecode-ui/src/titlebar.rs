use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
    ViewportCommand,
};
use lazecode_core::{AppModel, Command, PanelTab, SidebarView, UiScheme};

use crate::icons::{paint as paint_icon, paint_themed, Icon};
use crate::keybindings::Action;
use crate::runtime::{MenuKind, UiRuntime};
use crate::theme::Theme;
use crate::widgets::{hover_t, icon_button, kbd, text_clipped};

struct ToolStates {
    has_project: bool,
    single_active: bool,
    single_empty: bool,
    changes: usize,
    project_active: bool,
    commit_active: bool,
    compare_active: bool,
    console_active: bool,
    log_active: bool,
    terminal_active: bool,
    has_compare: bool,
}

impl ToolStates {
    fn from_model(model: &AppModel) -> Self {
        let active = model.active_project();
        let has_project = active.is_some();
        let single_active = active.is_some_and(|p| p.is_single_file);
        let single_empty = single_active && active.is_some_and(|p| p.tabs.is_empty());
        let changes = active.map(|p| p.changes().len()).unwrap_or(0);
        let has_compare = !single_active && active.is_some_and(|p| p.compare_session.is_some());
        Self {
            has_project,
            single_active,
            single_empty,
            changes,
            project_active: !single_active
                && model.ui.sidebar_visible
                && model.ui.sidebar_view == SidebarView::Files,
            commit_active: !single_active
                && model.ui.sidebar_visible
                && model.ui.sidebar_view == SidebarView::Git,
            compare_active: !single_active
                && model.ui.sidebar_visible
                && model.ui.sidebar_view == SidebarView::Compare,
            console_active: model.ui.sidebar_visible
                && model.ui.sidebar_view == SidebarView::Consoles,
            log_active: !single_active
                && model.ui.panel_visible
                && model.ui.panel_tab == PanelTab::Git,
            terminal_active: model.ui.terminal_visible,
            has_compare,
        }
    }
}

pub fn draw(ui: &mut Ui, model: &mut AppModel, rt: &mut UiRuntime, theme: &Theme, rect: Rect) {
    let p = theme.palette;
    let scheme = theme.scheme;
    let painter = ui.painter().clone();
    let cy = rect.center().y;

    // Traffic lights live in the leading 78pt of a decorated macOS window.
    // Fullscreen hides them, so the custom titlebar starts at the window edge
    // instead of leaving a dead strip.
    let fullscreen = ui.input(|input| {
        let viewport = input.viewport();
        viewport.fullscreen.unwrap_or(false)
    });
    let leading = if fullscreen { 10.0 } else { 78.0 };

    // Empty titlebar surface drags the window; outside fullscreen the traffic
    // lights occupy the leading strip.
    let drag_rect = Rect::from_min_max(Pos2::new(rect.left() + leading, rect.top()), rect.max);
    let drag = ui.interact(
        drag_rect,
        ui.scope_id().with("title-drag"),
        Sense::click_and_drag(),
    );
    let mut titlebar_control_hovered = false;
    let mut control_rects: Vec<Rect> = Vec::new();

    if !matches!(scheme, UiScheme::FloatingBento) {
        painter.hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0, p.hairline),
        );
    }

    let mut x = rect.left() + leading;

    // App mark → Command Palette (omitted in Cupertino centered Omni-bar mode
    // where the central Spotlight capsule fulfills the command trigger cleanly).
    if scheme != UiScheme::CupertinoCraft {
        let logo_size = if scheme == UiScheme::InkSanctuary {
            26.0
        } else {
            28.0
        };
        let logo_rect = Rect::from_center_size(Pos2::new(x + 14.0, cy), Vec2::splat(logo_size));
        let logo_response =
            ui.interact(logo_rect, ui.scope_id().with("title-logo"), Sense::click());
        let icon_texture = rt.app_icon_texture(ui.ctx());
        painter.image(
            icon_texture,
            logo_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        titlebar_control_hovered |= logo_response.hovered();
        control_rects.push(logo_response.rect);
        if logo_response.hovered() {
            painter.rect_stroke(
                logo_rect.expand(1.5),
                CornerRadius::same(theme.style.control_radius + 2),
                Stroke::new(1.0, p.accent_line),
                StrokeKind::Outside,
            );
        }
        if logo_response.clicked() {
            rt.open_palette();
            model.ui.command_palette_open = true;
        }
        logo_response.on_hover_text(tool_tooltip(
            model,
            "Command palette",
            "命令面板",
            Action::OpenPalette,
        ));
        x = logo_rect.right() + 12.0;
    }

    let states = ToolStates::from_model(model);
    let group_end_x = draw_tool_group(
        ui,
        model,
        rt,
        theme,
        &states,
        x,
        cy,
        &mut titlebar_control_hovered,
        &mut control_rects,
    );
    x = group_end_x + 14.0;

    // Right cluster: Settings, Search, Zen toggle, Update pill.
    let right_limit = draw_right_cluster(
        ui,
        model,
        rt,
        theme,
        rect,
        &mut titlebar_control_hovered,
        &mut control_rects,
    );

    if scheme == UiScheme::CupertinoCraft {
        draw_cupertino_omni(
            ui,
            model,
            rt,
            theme,
            rect,
            x,
            right_limit,
            &mut titlebar_control_hovered,
            &mut control_rects,
        );
    } else {
        draw_context_chips(
            ui,
            model,
            rt,
            theme,
            rect,
            x,
            right_limit,
            &states,
            &mut titlebar_control_hovered,
            &mut control_rects,
        );
    }

    if !titlebar_control_hovered && drag.dragged() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }

    rt.titlebar_controls.clear();
    rt.titlebar_controls.extend(control_rects);
}

#[allow(clippy::too_many_arguments)]
fn draw_tool_group(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    states: &ToolStates,
    start_x: f32,
    cy: f32,
    hovered_acc: &mut bool,
    control_rects: &mut Vec<Rect>,
) -> f32 {
    let p = theme.palette;
    let scheme = theme.scheme;
    let step = 32.0;
    let pill_pad = 4.0;
    let btn_count = 6;
    let pill_w = btn_count as f32 * step + pill_pad * 2.0;
    let pill_h = 30.0;
    let pill_rect = Rect::from_min_size(
        Pos2::new(start_x, cy - pill_h * 0.5),
        Vec2::new(pill_w, pill_h),
    );

    match scheme {
        UiScheme::PrecisionCockpit => {
            ui.painter().rect_filled(
                pill_rect,
                CornerRadius::same(theme.style.pill_radius),
                p.pill_bg,
            );
            ui.painter().rect_stroke(
                pill_rect,
                CornerRadius::same(theme.style.pill_radius),
                Stroke::new(1.0, p.border_soft),
                StrokeKind::Inside,
            );
        }
        UiScheme::CupertinoCraft => {
            ui.painter().rect_filled(
                pill_rect,
                CornerRadius::same(theme.style.pill_radius),
                p.pill_bg.gamma_multiply(0.75),
            );
            ui.painter().rect_stroke(
                pill_rect,
                CornerRadius::same(theme.style.pill_radius),
                Stroke::new(1.0, p.rim_highlight),
                StrokeKind::Inside,
            );
        }
        UiScheme::FloatingBento => {
            ui.painter().rect_filled(
                pill_rect,
                CornerRadius::same(theme.style.pill_radius),
                p.surface_card,
            );
            ui.painter().rect_stroke(
                pill_rect,
                CornerRadius::same(theme.style.pill_radius),
                Stroke::new(1.0, p.border_soft),
                StrokeKind::Inside,
            );
            ui.painter().hline(
                (pill_rect.left() + 8.0)..=(pill_rect.right() - 8.0),
                pill_rect.top() + 1.0,
                Stroke::new(1.0, p.rim_highlight),
            );
        }
        UiScheme::InkSanctuary => {}
    }

    let items = [
        (
            "title-project",
            Icon::Files,
            states.project_active,
            states.has_project && !states.single_active,
            None,
            tool_tooltip(model, "Files", "文件", Action::Files),
            Action::Files,
        ),
        (
            "title-commit",
            Icon::Changes,
            states.commit_active,
            states.has_project && !states.single_active,
            (states.changes > 0).then_some(p.amber),
            tool_tooltip(model, "Changes", "变更清单", Action::Changes),
            Action::Changes,
        ),
        (
            "title-gitlog",
            Icon::GitLog,
            states.log_active,
            states.has_project && !states.single_active,
            None,
            tool_tooltip(model, "Git Log", "Git 日志", Action::GitLog),
            Action::GitLog,
        ),
        (
            "title-terminal",
            Icon::Terminal,
            states.terminal_active,
            true,
            None,
            tool_tooltip(model, "Terminal", "终端", Action::Terminal),
            Action::Terminal,
        ),
        (
            "title-consoles",
            Icon::Consoles,
            states.console_active,
            true,
            None,
            tool_tooltip(model, "Consoles", "控制台", Action::Consoles),
            Action::Consoles,
        ),
        (
            "title-compare",
            Icon::Compare,
            states.compare_active,
            states.has_compare,
            None,
            if states.has_compare {
                tool_tooltip(model, "Compare", "比较", Action::Compare)
            } else {
                crate::tr!(
                    model,
                    "Compare · open a branch compare first",
                    "比较 · 请先打开分支比较"
                )
                .to_string()
            },
            Action::Compare,
        ),
    ];

    let mut tool_x = pill_rect.left() + pill_pad + step * 0.5;
    for (id, icon, active, enabled, dot, tooltip, action) in items {
        let resp = toolbar_button_sized(
            ui,
            theme,
            Pos2::new(tool_x, cy),
            id,
            28.0,
            16.5,
            icon,
            active,
            enabled,
            dot,
            tooltip,
        );
        *hovered_acc |= resp.hovered();
        control_rects.push(resp.rect);
        if resp.clicked() && enabled {
            crate::keybindings::run_tool(Some(ui.ctx()), model, rt, action);
        }
        tool_x += step;
    }

    pill_rect.right()
}

#[allow(clippy::too_many_arguments)]
fn draw_context_chips(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    mut x: f32,
    right_limit: f32,
    states: &ToolStates,
    hovered_acc: &mut bool,
    control_rects: &mut Vec<Rect>,
) {
    let p = theme.palette;
    let painter = ui.painter().clone();
    let cy = rect.center().y;
    let project = model.active_project();
    let project_name = if states.single_active {
        crate::tr!(model, "Open", "打开").to_string()
    } else {
        project
            .map(|p| p.name.clone())
            .unwrap_or_else(|| crate::tr!(model, "Open", "打开").to_string())
    };
    let project_path = if states.single_active {
        if states.single_empty {
            String::new()
        } else {
            crate::tr!(model, "Single files", "单文件").to_string()
        }
    } else {
        project
            .map(|p| lazecode_fs::display_path(&p.root))
            .unwrap_or_default()
    };
    let initials = project.map(|p| p.initials.clone()).unwrap_or_default();
    let tone = project
        .map(|p| Color32::from_rgb(p.tone.0, p.tone.1, p.tone.2))
        .unwrap_or(p.accent);

    let project_width: f32 = if rect.width() < 960.0 { 164.0 } else { 224.0 };
    if x + 120.0 > right_limit {
        return;
    }
    let project_width = project_width.min((right_limit - x).max(110.0));
    let project_rect = Rect::from_min_size(Pos2::new(x, cy - 14.0), Vec2::new(project_width, 28.0));
    let proj_id = ui.scope_id().with("project-id");
    let response = ui.interact(project_rect, proj_id, Sense::click());
    *hovered_acc |= response.hovered();
    control_rects.push(response.rect);

    let ht = hover_t(ui, proj_id.with("hov"), response.hovered());
    if theme.scheme == UiScheme::FloatingBento {
        painter.rect_filled(
            project_rect,
            CornerRadius::same(theme.style.pill_radius),
            if response.hovered() {
                p.elev
            } else {
                p.surface_card
            },
        );
        painter.rect_stroke(
            project_rect,
            CornerRadius::same(theme.style.pill_radius),
            Stroke::new(1.0, p.border_soft),
            StrokeKind::Inside,
        );
    } else if ht > 0.01 {
        painter.rect_filled(
            project_rect,
            CornerRadius::same(theme.style.control_radius),
            p.hover.gamma_multiply(ht),
        );
    }

    let (badge_bg, badge_fg) = crate::widgets::project_badge_colors(tone, theme);
    let badge = Rect::from_center_size(
        Pos2::new(x + 15.0, project_rect.center().y),
        Vec2::splat(22.0),
    );
    painter.rect_filled(
        badge,
        CornerRadius::same(theme.style.control_radius),
        badge_bg,
    );
    if states.single_active && !states.single_empty {
        paint_icon(ui.painter(), badge.shrink(5.0), Icon::File, badge_fg);
    } else if states.has_project && !states.single_empty {
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            &initials,
            FontId::proportional(10.5),
            badge_fg,
        );
    } else {
        paint_icon(ui.painter(), badge.shrink(5.0), Icon::FolderOpen, p.text3);
    }
    if states.has_project && !states.single_empty {
        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(x + 32.0, cy - 12.0),
                Pos2::new(project_rect.right() - 28.0, cy + 1.0),
            ),
            &project_name,
            FontId::proportional(13.0),
            p.text,
            Align2::LEFT_CENTER,
        );
        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(x + 32.0, cy + 1.0),
                Pos2::new(project_rect.right() - 28.0, cy + 13.0),
            ),
            &project_path,
            FontId::proportional(10.5),
            p.text3,
            Align2::LEFT_CENTER,
        );
    } else {
        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(x + 32.0, project_rect.top()),
                Pos2::new(project_rect.right() - 28.0, project_rect.bottom()),
            ),
            &project_name,
            FontId::proportional(13.0),
            p.text,
            Align2::LEFT_CENTER,
        );
    }
    paint_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(project_rect.right() - 13.0, project_rect.center().y),
            Vec2::splat(11.0),
        ),
        Icon::ChevronDown,
        p.text3,
    );
    if response.clicked() {
        rt.toggle_menu(MenuKind::Project, project_rect, None);
    }
    if states.has_project && !states.single_empty {
        response.on_hover_text(format!("{project_name} · {project_path}"));
    }

    x = project_rect.right() + 10.0;
    if project.is_some_and(|p| !p.is_single_file) && x + 120.0 < right_limit {
        if theme.scheme != UiScheme::FloatingBento {
            painter.vline(
                x - 4.0,
                (cy - 9.0)..=(cy + 9.0),
                Stroke::new(1.0, p.border_soft),
            );
        }
        x += 4.0;
        draw_worktree_branch_chips(
            ui,
            model,
            rt,
            theme,
            x,
            cy,
            right_limit,
            hovered_acc,
            control_rects,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cupertino_omni(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    left_min_x: f32,
    right_limit: f32,
    hovered_acc: &mut bool,
    control_rects: &mut Vec<Rect>,
) {
    let p = theme.palette;
    let painter = ui.painter().clone();
    let cy = rect.center().y;
    let avail = (right_limit - left_min_x - 12.0).max(0.0);
    if avail < 140.0 {
        return;
    }

    let (is_single, is_git, op_active, initials, tone, proj_name_opt, branch, ahead, behind) = {
        let project = model.active_project();
        (
            project.is_some_and(|p| p.is_single_file),
            project.is_some_and(|p| p.active_git().is_some()),
            project.is_some_and(|p| p.sequencer.is_some() || !p.conflicts.is_empty()),
            project.map(|p| p.initials.clone()).unwrap_or_default(),
            project
                .map(|p| Color32::from_rgb(p.tone.0, p.tone.1, p.tone.2))
                .unwrap_or(p.accent),
            project
                .filter(|p| !p.is_single_file)
                .map(|p| p.name.clone()),
            project.map(|p| p.branch()).unwrap_or_default(),
            project
                .and_then(|p| p.active_git())
                .map(|g| g.ahead)
                .unwrap_or(0),
            project
                .and_then(|p| p.active_git())
                .map(|g| g.behind)
                .unwrap_or(0),
        )
    };

    let omni_w = avail.min(if op_active { 380.0 } else { 420.0 });
    let ideal_left = rect.center().x - omni_w * 0.5;
    let omni_left = ideal_left.clamp(left_min_x, (right_limit - omni_w - 8.0).max(left_min_x));
    let omni_rect = Rect::from_min_size(Pos2::new(omni_left, cy - 15.0), Vec2::new(omni_w, 30.0));

    let omni_id = ui.scope_id().with("cupertino-omni");
    let omni_hover = ui.rect_contains_pointer(omni_rect);
    let ht = hover_t(ui, omni_id.with("hov"), omni_hover);
    let rest_fill = if theme.dark {
        p.surface_card.gamma_multiply(0.90)
    } else {
        crate::widgets::mix_color(p.surface_card, Color32::WHITE, 0.56)
    };
    let hov_fill = if theme.dark {
        p.elev.gamma_multiply(0.95)
    } else {
        crate::widgets::mix_color(p.elev, Color32::WHITE, 0.72)
    };
    let fill = crate::widgets::mix_color(rest_fill, hov_fill, ht);
    painter.rect_filled(omni_rect, CornerRadius::same(theme.style.pill_radius), fill);
    painter.rect_stroke(
        omni_rect,
        CornerRadius::same(theme.style.pill_radius),
        Stroke::new(
            1.0,
            crate::widgets::mix_color(
                if theme.dark { p.border_soft } else { p.border },
                p.border_strong,
                ht,
            ),
        ),
        StrokeKind::Inside,
    );
    painter.hline(
        (omni_rect.left() + 8.0)..=(omni_rect.right() - 8.0),
        omni_rect.top() + 1.0,
        Stroke::new(1.0, p.rim_highlight),
    );

    // Left clickable zone: Project switcher
    let proj_w = (omni_w * 0.40).clamp(96.0, 165.0);
    let proj_rect = Rect::from_min_size(omni_rect.min, Vec2::new(proj_w, omni_rect.height()));
    let proj_resp = ui.interact(proj_rect, ui.scope_id().with("project-id"), Sense::click());
    *hovered_acc |= proj_resp.hovered();
    control_rects.push(proj_resp.rect);
    if proj_resp.hovered() {
        painter.rect_filled(
            proj_rect.shrink(2.0),
            CornerRadius::same(theme.style.control_radius),
            p.hover,
        );
    }

    let (badge_bg, badge_fg) = crate::widgets::project_badge_colors(tone, theme);
    let badge = Rect::from_center_size(Pos2::new(proj_rect.left() + 14.0, cy), Vec2::splat(18.0));
    painter.rect_filled(badge, CornerRadius::same(5), badge_bg);
    if let Some(proj_name) = &proj_name_opt {
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            &initials,
            FontId::proportional(10.5),
            badge_fg,
        );
        text_clipped(
            &painter,
            Rect::from_min_max(
                Pos2::new(badge.right() + 6.0, proj_rect.top()),
                Pos2::new(proj_rect.right() - 16.0, proj_rect.bottom()),
            ),
            proj_name,
            FontId::proportional(12.5),
            p.text,
            Align2::LEFT_CENTER,
        );
    } else {
        paint_icon(&painter, badge.shrink(3.5), Icon::FolderOpen, p.text3);
        text_clipped(
            &painter,
            Rect::from_min_max(
                Pos2::new(badge.right() + 6.0, proj_rect.top()),
                Pos2::new(proj_rect.right() - 16.0, proj_rect.bottom()),
            ),
            crate::tr!(model, "Open Project…", "打开项目…"),
            FontId::proportional(12.5),
            p.text2,
            Align2::LEFT_CENTER,
        );
    }
    paint_icon(
        &painter,
        Rect::from_center_size(Pos2::new(proj_rect.right() - 9.0, cy), Vec2::splat(10.0)),
        Icon::ChevronDown,
        p.text3,
    );
    if proj_resp.clicked() {
        rt.toggle_menu(MenuKind::Project, proj_rect, None);
    }

    // Divider
    painter.vline(
        proj_rect.right(),
        (cy - 8.0)..=(cy + 8.0),
        Stroke::new(1.0, p.border_soft),
    );

    // Center-right zone: Branch dropdown (if Git project) + Command shortcut hint
    let shortcut_hint = crate::keybindings::resolved(model, Action::OpenPalette)
        .map(|b| crate::keybindings::binding_display(Some(b)))
        .unwrap_or_else(|| "⌘⇧A".to_string());
    let kbd_w =
        crate::widgets::text_width(&painter, &shortcut_hint, FontId::monospace(10.5)) + 12.0;
    let kbd_rect = Rect::from_center_size(
        Pos2::new(omni_rect.right() - 8.0 - kbd_w * 0.5, cy),
        Vec2::new(kbd_w, 18.0),
    );
    let palette_hit = kbd_rect.expand2(Vec2::new(6.0, 4.0));
    let palette_resp = ui.interact(palette_hit, ui.scope_id().with("omni-cmd"), Sense::click());
    *hovered_acc |= palette_resp.hovered();
    control_rects.push(palette_resp.rect);
    kbd(&painter, kbd_rect, &shortcut_hint, theme);
    if palette_resp.clicked() {
        rt.open_palette();
        model.ui.command_palette_open = true;
    }
    palette_resp.on_hover_text(tool_tooltip(
        model,
        "Command palette",
        "命令面板",
        Action::OpenPalette,
    ));

    let mid_rect = Rect::from_min_max(
        Pos2::new(proj_rect.right() + 2.0, omni_rect.top()),
        Pos2::new(kbd_rect.left() - 4.0, omni_rect.bottom()),
    );
    if is_git && !is_single && mid_rect.width() > 48.0 {
        let branch_resp = ui.interact(mid_rect, ui.scope_id().with("branch-chip"), Sense::click());
        *hovered_acc |= branch_resp.hovered();
        control_rects.push(branch_resp.rect);
        if branch_resp.hovered() {
            painter.rect_filled(
                mid_rect.shrink(2.0),
                CornerRadius::same(theme.style.control_radius),
                p.hover,
            );
        }
        paint_icon(
            &painter,
            Rect::from_center_size(Pos2::new(mid_rect.left() + 12.0, cy), Vec2::splat(13.0)),
            if op_active { Icon::Alert } else { Icon::Git },
            if op_active { p.amber } else { p.accent },
        );
        let mut status_w = 0.0;
        if ahead > 0 {
            status_w += 22.0;
        }
        if behind > 0 {
            status_w += 22.0;
        }
        text_clipped(
            &painter,
            Rect::from_min_max(
                Pos2::new(mid_rect.left() + 22.0, mid_rect.top()),
                Pos2::new(
                    (mid_rect.right() - 14.0 - status_w).max(mid_rect.left() + 28.0),
                    mid_rect.bottom(),
                ),
            ),
            &branch,
            FontId::proportional(12.5),
            if op_active { p.amber } else { p.text2 },
            Align2::LEFT_CENTER,
        );
        let mut sx = mid_rect.right() - 14.0 - status_w;
        if ahead > 0 {
            painter.text(
                Pos2::new(sx, cy),
                Align2::LEFT_CENTER,
                format!("↑{ahead}"),
                FontId::monospace(11.0),
                p.green,
            );
            sx += 22.0;
        }
        if behind > 0 {
            painter.text(
                Pos2::new(sx, cy),
                Align2::LEFT_CENTER,
                format!("↓{behind}"),
                FontId::monospace(11.0),
                p.orange,
            );
        }
        paint_icon(
            &painter,
            Rect::from_center_size(Pos2::new(mid_rect.right() - 8.0, cy), Vec2::splat(10.0)),
            Icon::ChevronDown,
            p.text3,
        );
        if branch_resp.clicked() {
            rt.toggle_menu(MenuKind::Branch, mid_rect, None);
        }
    } else if mid_rect.width() > 36.0 {
        let search_resp = ui.interact(
            mid_rect,
            ui.scope_id().with("omni-search-fill"),
            Sense::click(),
        );
        *hovered_acc |= search_resp.hovered();
        control_rects.push(search_resp.rect);
        text_clipped(
            &painter,
            mid_rect.shrink2(Vec2::new(8.0, 0.0)),
            crate::tr!(model, "Search or run command…", "搜索文件或运行命令…"),
            FontId::proportional(12.0),
            p.text3,
            Align2::LEFT_CENTER,
        );
        if search_resp.clicked() {
            rt.open_palette();
            model.ui.command_palette_open = true;
        }
    }

    // If sequencer active, draw Continue/Abort right outside Omni-Pill
    if op_active && omni_rect.right() + 62.0 < right_limit {
        draw_sequencer_buttons(
            ui,
            model,
            theme,
            omni_rect.right() + 6.0,
            cy,
            hovered_acc,
            control_rects,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_worktree_branch_chips(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    x: f32,
    cy: f32,
    right_limit: f32,
    hovered_acc: &mut bool,
    control_rects: &mut Vec<Rect>,
) {
    let p = theme.palette;
    let painter = ui.painter().clone();
    let Some(project) = model.active_project() else {
        return;
    };
    let is_git = project.active_git().is_some();
    let worktree_name = if is_git {
        project.active_worktree().name.clone()
    } else {
        crate::tr!(model, "no worktree", "无工作树").to_string()
    };
    let worktree_enabled = is_git && !project.is_single_file;
    let conflicts = project.conflicts.clone();
    let sequencer = project.sequencer.clone();
    let op_conflicts = !conflicts.is_empty();
    let op_active = sequencer.is_some() || op_conflicts;
    let branch = if !is_git {
        crate::tr!(model, "no branch", "无分支").to_string()
    } else {
        project.branch()
    };
    let ahead = project.active_git().map(|g| g.ahead).unwrap_or(0);
    let behind = project.active_git().map(|g| g.behind).unwrap_or(0);

    let op_label = if op_active {
        match &sequencer {
            Some(lazecode_git::SequencerState::Merge { .. }) => {
                if model.settings.language.is_zh() {
                    format!("正在合并到 {branch}")
                } else {
                    format!("Merging in {branch}")
                }
            }
            Some(lazecode_git::SequencerState::Rebase) => {
                if model.settings.language.is_zh() {
                    format!("正在变基 {branch}")
                } else {
                    format!("Rebasing {branch}")
                }
            }
            Some(lazecode_git::SequencerState::CherryPick { .. }) => {
                if model.settings.language.is_zh() {
                    format!("正在拣选到 {branch}")
                } else {
                    format!("Cherry-picking in {branch}")
                }
            }
            Some(lazecode_git::SequencerState::Revert { .. }) => {
                if model.settings.language.is_zh() {
                    format!("正在回滚 {branch}")
                } else {
                    format!("Reverting in {branch}")
                }
            }
            _ if op_conflicts => {
                if model.settings.language.is_zh() {
                    format!("存在 {} 处冲突", conflicts.len())
                } else {
                    format!("{} conflicts", conflicts.len())
                }
            }
            _ => branch.clone(),
        }
    } else {
        branch.clone()
    };

    let display_name = if op_active { &op_label } else { &branch };
    let wt_text_width = painter
        .layout_no_wrap(worktree_name.clone(), FontId::proportional(13.0), p.text2)
        .size()
        .x;
    let chevron_w = if worktree_enabled { 16.0 } else { 0.0 };
    let mut wt_width = (wt_text_width + 38.0 + chevron_w).clamp(76.0, 184.0);
    let branch_text_width = painter
        .layout_no_wrap(display_name.clone(), FontId::proportional(13.0), p.text2)
        .size()
        .x;
    let mut branch_width = (28.0
        + branch_text_width
        + 36.0
        + usize::from(!op_active && ahead > 0) as f32 * 24.0
        + usize::from(!op_active && behind > 0) as f32 * 24.0)
        .clamp(90.0, 320.0);

    let chips_limit = right_limit - 8.0 - if op_active { 62.0 } else { 0.0 };
    let overflow = x + wt_width + 10.0 + branch_width - chips_limit;
    if overflow > 0.0 {
        let wt_shrink = (wt_width - 76.0).min(overflow);
        wt_width -= wt_shrink;
        branch_width = (branch_width - (overflow - wt_shrink)).max(70.0);
    }

    let worktree_rect = Rect::from_min_size(Pos2::new(x, cy - 14.0), Vec2::new(wt_width, 28.0));
    let wt_id = ui.scope_id().with("worktree-chip");
    let worktree_response = ui.interact(worktree_rect, wt_id, Sense::click());
    *hovered_acc |= worktree_response.hovered();
    control_rects.push(worktree_response.rect);
    let wt_ht = hover_t(
        ui,
        wt_id.with("hov"),
        worktree_enabled && worktree_response.hovered(),
    );
    if theme.scheme == UiScheme::FloatingBento {
        painter.rect_filled(
            worktree_rect,
            CornerRadius::same(theme.style.pill_radius),
            if worktree_enabled && worktree_response.hovered() {
                p.elev
            } else {
                p.surface_card
            },
        );
        painter.rect_stroke(
            worktree_rect,
            CornerRadius::same(theme.style.pill_radius),
            Stroke::new(1.0, p.border_soft),
            StrokeKind::Inside,
        );
    } else if wt_ht > 0.01 {
        painter.rect_filled(
            worktree_rect,
            CornerRadius::same(theme.style.control_radius),
            p.hover.gamma_multiply(wt_ht),
        );
    }
    paint_icon(
        &painter,
        Rect::from_center_size(
            Pos2::new(worktree_rect.left() + 14.0, cy),
            Vec2::splat(14.5),
        ),
        Icon::Worktree,
        if is_git { p.accent } else { p.text3 },
    );
    let wt_text_right = worktree_rect.right() - if worktree_enabled { 22.0 } else { 8.0 };
    text_clipped(
        &painter,
        Rect::from_min_max(
            Pos2::new(worktree_rect.left() + 27.0, worktree_rect.top()),
            Pos2::new(wt_text_right, worktree_rect.bottom()),
        ),
        &worktree_name,
        FontId::proportional(13.0),
        p.text2,
        Align2::LEFT_CENTER,
    );
    if worktree_enabled {
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(worktree_rect.right() - 10.0, cy),
                Vec2::splat(11.0),
            ),
            Icon::ChevronDown,
            p.text3,
        );
    }
    if worktree_response.clicked() && worktree_enabled {
        rt.toggle_menu(MenuKind::Worktree, worktree_rect, None);
    }
    if worktree_enabled {
        worktree_response.on_hover_text(crate::tr!(
            model,
            "Switch worktree · create linked checkouts with independent consoles",
            "切换工作树 · 可创建独立控制台的关联检出"
        ));
    }

    let branch_rect = Rect::from_min_size(
        Pos2::new(worktree_rect.right() + 8.0, cy - 14.0),
        Vec2::new(branch_width, 28.0),
    );
    let br_id = ui.scope_id().with("branch-chip");
    let response = ui.interact(branch_rect, br_id, Sense::click());
    *hovered_acc |= response.hovered();
    control_rects.push(response.rect);
    let br_ht = hover_t(ui, br_id.with("hov"), is_git && response.hovered());
    if op_active {
        painter.rect_filled(
            branch_rect,
            CornerRadius::same(theme.style.control_radius),
            p.amber.gamma_multiply(0.16),
        );
    } else if theme.scheme == UiScheme::FloatingBento {
        painter.rect_filled(
            branch_rect,
            CornerRadius::same(theme.style.pill_radius),
            if is_git && response.hovered() {
                p.elev
            } else {
                p.surface_card
            },
        );
        painter.rect_stroke(
            branch_rect,
            CornerRadius::same(theme.style.pill_radius),
            Stroke::new(1.0, p.border_soft),
            StrokeKind::Inside,
        );
    } else if br_ht > 0.01 {
        painter.rect_filled(
            branch_rect,
            CornerRadius::same(theme.style.control_radius),
            p.hover.gamma_multiply(br_ht),
        );
    }
    paint_icon(
        ui.painter(),
        Rect::from_center_size(Pos2::new(branch_rect.left() + 14.0, cy), Vec2::splat(15.0)),
        if op_active { Icon::Alert } else { Icon::Git },
        if op_active {
            p.amber
        } else if is_git {
            p.accent
        } else {
            p.text3
        },
    );
    let mut bx = branch_rect.left() + 27.0;
    let status_reserve = if op_active {
        20.0
    } else if is_git {
        22.0 + usize::from(ahead > 0) as f32 * 22.0 + usize::from(behind > 0) as f32 * 22.0
    } else {
        12.0
    };
    text_clipped(
        ui.painter(),
        Rect::from_min_max(
            Pos2::new(bx, branch_rect.top()),
            Pos2::new(
                (branch_rect.right() - status_reserve).max(bx + 12.0),
                branch_rect.bottom(),
            ),
        ),
        display_name,
        FontId::proportional(13.0),
        if op_active { p.amber } else { p.text2 },
        Align2::LEFT_CENTER,
    );
    if !op_active {
        bx = branch_rect.right() - status_reserve + 2.0;
        if ahead > 0 {
            painter.text(
                Pos2::new(bx, cy),
                Align2::LEFT_CENTER,
                format!("↑{ahead}"),
                FontId::monospace(11.5),
                p.green,
            );
            bx += 22.0;
        }
        if behind > 0 {
            painter.text(
                Pos2::new(bx, cy),
                Align2::LEFT_CENTER,
                format!("↓{behind}"),
                FontId::monospace(11.5),
                p.orange,
            );
        }
    }
    if is_git {
        paint_icon(
            ui.painter(),
            Rect::from_center_size(Pos2::new(branch_rect.right() - 10.0, cy), Vec2::splat(11.0)),
            Icon::ChevronDown,
            if op_active { p.amber } else { p.text3 },
        );
    }
    if response.clicked() && is_git {
        rt.toggle_menu(MenuKind::Branch, branch_rect, None);
    }

    if op_active {
        draw_sequencer_buttons(
            ui,
            model,
            theme,
            branch_rect.right() + 5.0,
            cy,
            hovered_acc,
            control_rects,
        );
    }
}

fn draw_sequencer_buttons(
    ui: &mut Ui,
    model: &mut AppModel,
    theme: &Theme,
    x: f32,
    cy: f32,
    hovered_acc: &mut bool,
    control_rects: &mut Vec<Rect>,
) {
    let p = theme.palette;
    let painter = ui.painter().clone();
    let Some(project) = model.active_project() else {
        return;
    };
    let conflicts = project.conflicts.clone();
    let sequencer = project.sequencer.clone();
    let op_conflicts = !conflicts.is_empty();

    let continue_rect = Rect::from_center_size(Pos2::new(x + 13.0, cy), Vec2::splat(26.0));
    let continue_resp = ui.interact(
        continue_rect,
        ui.scope_id().with("sequencer-continue"),
        Sense::click(),
    );
    *hovered_acc |= continue_resp.hovered();
    control_rects.push(continue_resp.rect);
    painter.rect_filled(
        continue_rect,
        CornerRadius::same(theme.style.control_radius),
        if continue_resp.hovered() {
            p.green.gamma_multiply(0.95)
        } else {
            p.green.gamma_multiply(0.82)
        },
    );
    paint_icon(
        ui.painter(),
        continue_rect.shrink(5.5),
        Icon::DoubleChevronRight,
        p.accent_on_fill,
    );
    let continue_tooltip = if op_conflicts {
        crate::tr!(
            model,
            "Resolve conflicts · 3-way merge",
            "解决冲突 · 逐文件三方合并"
        )
    } else {
        crate::tr!(model, "Continue operation", "继续当前操作")
    };
    let continue_resp = continue_resp.on_hover_text(continue_tooltip);
    if continue_resp.clicked() {
        if op_conflicts {
            if let Some(first) = conflicts.first() {
                model.queue(Command::LoadConflictContent {
                    path: first.path.clone(),
                });
            }
        } else {
            match &sequencer {
                Some(lazecode_git::SequencerState::Merge { .. }) => {
                    model.queue(Command::MergeContinue);
                }
                Some(lazecode_git::SequencerState::Rebase) => {
                    model.queue(Command::RebaseContinue);
                }
                Some(lazecode_git::SequencerState::CherryPick { .. }) => {
                    model.queue(Command::ContinueCherryPick);
                }
                Some(lazecode_git::SequencerState::Revert { .. }) => {
                    model.queue(Command::RevertContinue);
                }
                _ => {}
            }
        }
    }

    let abort_rect = Rect::from_center_size(Pos2::new(x + 43.0, cy), Vec2::splat(26.0));
    let abort_resp = ui.interact(
        abort_rect,
        ui.scope_id().with("sequencer-abort"),
        Sense::click(),
    );
    *hovered_acc |= abort_resp.hovered();
    control_rects.push(abort_resp.rect);
    painter.rect_filled(
        abort_rect,
        CornerRadius::same(theme.style.control_radius),
        if abort_resp.hovered() {
            p.rose.gamma_multiply(0.95)
        } else {
            p.rose.gamma_multiply(0.82)
        },
    );
    paint_icon(
        ui.painter(),
        abort_rect.shrink(6.0),
        Icon::X,
        p.accent_on_fill,
    );
    let abort_resp = abort_resp.on_hover_text(crate::tr!(
        model,
        "Abort operation and restore worktree",
        "中止当前操作并恢复工作树"
    ));
    if abort_resp.clicked() {
        match &sequencer {
            Some(lazecode_git::SequencerState::Merge { .. }) => {
                model.queue(Command::MergeAbort);
            }
            Some(lazecode_git::SequencerState::Rebase) => {
                model.queue(Command::RebaseAbort);
            }
            Some(lazecode_git::SequencerState::CherryPick { .. }) => {
                model.queue(Command::AbortCherryPick);
            }
            Some(lazecode_git::SequencerState::Revert { .. }) => {
                model.queue(Command::RevertAbort);
            }
            _ => {}
        }
    }
}

fn draw_right_cluster(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    hovered_acc: &mut bool,
    control_rects: &mut Vec<Rect>,
) -> f32 {
    let p = theme.palette;
    let cy = rect.center().y;
    let mut rx = rect.right() - 10.0;

    let settings_resp = toolbar_button_sized(
        ui,
        theme,
        Pos2::new(rx - 14.0, cy),
        "title-settings",
        28.0,
        15.0,
        Icon::Settings,
        rt.settings_open,
        true,
        None,
        crate::tr!(model, "Settings · ⌘,", "设置 · ⌘,").to_string(),
    );
    *hovered_acc |= settings_resp.hovered();
    control_rects.push(settings_resp.rect);
    if settings_resp.clicked() {
        rt.settings_open = !rt.settings_open;
        rt.about_open = false;
    }
    rx -= 32.0;

    let search_rect = Rect::from_center_size(Pos2::new(rx - 14.0, cy), Vec2::splat(28.0));
    let search_resp = icon_button(ui, search_rect, Icon::Search, false, theme).on_hover_text(
        tool_tooltip(model, "Command palette", "命令面板", Action::OpenPalette),
    );
    *hovered_acc |= search_resp.hovered();
    control_rects.push(search_resp.rect);
    if search_resp.clicked() {
        rt.open_palette();
        model.ui.command_palette_open = true;
    }
    rx -= 32.0;

    // Zen focus toggle (prominent pill in InkSanctuary or when active, subtle icon elsewhere)
    let show_zen_pill = model.ui.zen_mode || theme.scheme == UiScheme::InkSanctuary;
    let zen_w = if show_zen_pill {
        if model.ui.zen_mode {
            84.0
        } else {
            62.0
        }
    } else {
        28.0
    };
    let zen_rect = Rect::from_center_size(Pos2::new(rx - zen_w * 0.5, cy), Vec2::new(zen_w, 26.0));
    let zen_resp = ui.interact(zen_rect, ui.scope_id().with("title-zen"), Sense::click());
    *hovered_acc |= zen_resp.hovered();
    control_rects.push(zen_resp.rect);
    if show_zen_pill {
        let zen_ht = hover_t(ui, ui.scope_id().with("title-zen-hov"), zen_resp.hovered());
        let base_pill = if theme.dark {
            p.pill_bg.gamma_multiply(0.7)
        } else {
            crate::widgets::mix_color(p.pill_bg, Color32::WHITE, 0.48)
        };
        let fill = if model.ui.zen_mode {
            p.accent_soft
        } else {
            crate::widgets::mix_color(base_pill, p.hover, zen_ht)
        };
        ui.painter()
            .rect_filled(zen_rect, CornerRadius::same(theme.style.pill_radius), fill);
        ui.painter().rect_stroke(
            zen_rect,
            CornerRadius::same(theme.style.pill_radius),
            Stroke::new(
                1.0,
                if model.ui.zen_mode {
                    p.accent_line
                } else {
                    crate::widgets::mix_color(p.border_soft, p.border_strong, zen_ht)
                },
            ),
            StrokeKind::Inside,
        );
        let zen_fg = if model.ui.zen_mode {
            p.accent
        } else {
            crate::widgets::mix_color(p.text2, p.text, zen_ht)
        };
        paint_icon(
            ui.painter(),
            Rect::from_center_size(Pos2::new(zen_rect.left() + 13.0, cy), Vec2::splat(13.0)),
            Icon::Zen,
            zen_fg,
        );
        let label = if model.ui.zen_mode {
            crate::tr!(model, "Exit Zen", "退出专注")
        } else {
            crate::tr!(model, "Zen", "专注")
        };
        ui.painter().text(
            Pos2::new(zen_rect.left() + 24.0, cy),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(11.5),
            zen_fg,
        );
    } else {
        let zen_ht = hover_t(ui, ui.scope_id().with("title-zen-hov"), zen_resp.hovered());
        if zen_ht > 0.01 {
            ui.painter().rect_filled(
                zen_rect,
                CornerRadius::same(theme.style.control_radius),
                p.hover.gamma_multiply(zen_ht),
            );
        }
        paint_icon(
            ui.painter(),
            Rect::from_center_size(zen_rect.center(), Vec2::splat(14.5)),
            Icon::Zen,
            crate::widgets::mix_color(p.text3, p.text, zen_ht),
        );
    }
    let zen_clicked = zen_resp.clicked();
    zen_resp.on_hover_text(crate::tr!(model, "Toggle Zen focus mode", "切换专注模式"));
    if zen_clicked {
        model.ui.zen_mode = !model.ui.zen_mode;
    }
    rx -= zen_w + 6.0;

    if let Some(badge) = rt.update.badge(&model.settings) {
        let galley =
            ui.painter()
                .layout_no_wrap(badge.text.clone(), FontId::proportional(11.0), p.green);
        let width = (galley.size().x + 34.0).clamp(88.0, 170.0);
        let badge_rect =
            Rect::from_center_size(Pos2::new(rx - width * 0.5, cy), Vec2::new(width, 24.0));
        if badge_rect.left() > rect.left() + 360.0 {
            let response = ui.interact(
                badge_rect,
                ui.scope_id().with("title-update"),
                Sense::click(),
            );
            *hovered_acc |= response.hovered();
            control_rects.push(response.rect);
            let fill = if response.hovered() {
                p.green.gamma_multiply(0.22)
            } else {
                p.green.gamma_multiply(0.12)
            };
            let border = p
                .green
                .gamma_multiply(if response.hovered() { 0.85 } else { 0.55 });
            ui.painter()
                .rect_filled(badge_rect, CornerRadius::same(12), fill);
            ui.painter().rect_stroke(
                badge_rect,
                CornerRadius::same(12),
                Stroke::new(1.0, border),
                StrokeKind::Inside,
            );
            paint_icon(
                ui.painter(),
                Rect::from_center_size(Pos2::new(badge_rect.left() + 13.0, cy), Vec2::splat(12.0)),
                Icon::UpdateArrow,
                p.green,
            );
            text_clipped(
                ui.painter(),
                Rect::from_min_max(
                    Pos2::new(badge_rect.left() + 24.0, badge_rect.top()),
                    Pos2::new(badge_rect.right() - 7.0, badge_rect.bottom()),
                ),
                &badge.text,
                FontId::proportional(11.0),
                p.green,
                Align2::LEFT_CENTER,
            );
            let response = response.on_hover_text(badge.tooltip);
            if response.clicked() {
                rt.update_open = true;
                rt.settings_open = false;
                rt.about_open = false;
                model.ui.command_palette_open = false;
            }
            rx = badge_rect.left() - 8.0;
        }
    }

    rx
}

fn tool_tooltip(model: &AppModel, en: &str, zh: &str, action: Action) -> String {
    let base = crate::tr!(model, en, zh).to_string();
    match crate::keybindings::resolved(model, action) {
        Some(binding) => format!(
            "{base} · {}",
            crate::keybindings::binding_display(Some(binding))
        ),
        None => base,
    }
}

#[allow(clippy::too_many_arguments)]
fn toolbar_button_sized(
    ui: &mut Ui,
    theme: &Theme,
    center: Pos2,
    id: &'static str,
    size: f32,
    icon_size: f32,
    icon: Icon,
    active: bool,
    enabled: bool,
    dot: Option<Color32>,
    tooltip: String,
) -> egui::Response {
    let p = theme.palette;
    let rect = Rect::from_center_size(center, Vec2::splat(size));
    let scope_id = ui.scope_id().with(id);
    let response = ui.interact(
        rect,
        scope_id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let ht = hover_t(ui, scope_id.with("hov"), enabled && response.hovered());
    let r = theme.style.control_radius;
    if enabled && active {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(r),
            if theme.style.duotone_icons {
                p.accent_soft
            } else {
                p.active
            },
        );
    } else if enabled && ht > 0.01 {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(r), p.hover.gamma_multiply(ht));
    }
    let color = if !enabled {
        p.text3.gamma_multiply(if theme.dark { 0.45 } else { 0.62 })
    } else if active {
        if theme.style.duotone_icons {
            p.accent
        } else {
            p.text
        }
    } else if response.hovered() {
        p.text
    } else {
        p.text2
    };
    paint_themed(
        ui.painter(),
        Rect::from_center_size(center, Vec2::splat(icon_size)),
        icon,
        color,
        enabled && active,
        theme,
    );
    if enabled {
        if let Some(color) = dot {
            let c = Pos2::new(rect.right() - 4.0, rect.top() + 4.0);
            ui.painter().circle_filled(c, 3.0, p.titlebar);
            ui.painter().circle_filled(c, 2.1, color);
        }
    }
    response.on_hover_text(tooltip)
}
