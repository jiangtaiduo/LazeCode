//! Welcome tab: scheme-tailored hero, live shortcut badges, recent items, and Bento dashboard.

use super::*;
use crate::keybindings::{self, Action};
use crate::widgets::hover_t;
use egui::CornerRadius;

fn welcome_action_button(
    ui: &mut Ui,
    rect: Rect,
    id: &'static str,
    label: &str,
    icon: Icon,
    primary: bool,
    theme: &Theme,
) -> egui::Response {
    let p = theme.palette;
    let scope_id = ui.scope_id().with(("welcome-action", id));
    let response = ui.interact(rect, scope_id, Sense::click());
    let hovered = response.hovered();
    let ht = hover_t(ui, scope_id.with("hov"), hovered);
    let r = theme.style.control_radius;
    let (fill, text_color) = if primary {
        (
            if hovered { p.accent_hover } else { p.accent },
            p.accent_on_fill,
        )
    } else {
        (
            if ht > 0.01 {
                p.hover.gamma_multiply(ht)
            } else if theme.scheme == lazecode_core::UiScheme::FloatingBento {
                p.surface_card
            } else {
                Color32::TRANSPARENT
            },
            if hovered { p.text } else { p.text2 },
        )
    };
    ui.painter().rect_filled(rect, CornerRadius::same(r), fill);
    if !primary {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(r),
            Stroke::new(1.0, if hovered { p.border_strong } else { p.border }),
            StrokeKind::Inside,
        );
    } else {
        ui.painter().hline(
            (rect.left() + 6.0)..=(rect.right() - 6.0),
            rect.top() + 0.8,
            Stroke::new(1.0, p.rim_highlight),
        );
    }
    paint_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(rect.left() + 15.0, rect.center().y),
            Vec2::splat(13.5),
        ),
        icon,
        if primary { text_color } else { p.text2 },
    );
    text_clipped(
        ui.painter(),
        Rect::from_min_max(
            Pos2::new(rect.left() + 30.0, rect.top()),
            Pos2::new(rect.right() - 8.0, rect.bottom()),
        ),
        label,
        FontId::proportional(12.5),
        text_color,
        Align2::LEFT_CENTER,
    );
    response
}

fn welcome_kbd(painter: &egui::Painter, rect: Rect, label: &str, theme: &Theme) {
    let p = theme.palette;
    let r = theme.style.control_radius.min(5);
    painter.rect_filled(rect, CornerRadius::same(r), p.surface_sunken);
    painter.rect_stroke(
        rect,
        CornerRadius::same(r),
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );
    text_clipped(
        painter,
        rect.shrink2(Vec2::new(4.0, 0.0)),
        label,
        FontId::monospace(11.5),
        p.text2,
        Align2::CENTER_CENTER,
    );
}

fn paint_card_surface(painter: &egui::Painter, rect: Rect, theme: &Theme) {
    let p = theme.palette;
    let r = theme.style.modal_radius.min(12);
    let fill = match theme.scheme {
        lazecode_core::UiScheme::FloatingBento => p.surface_card,
        lazecode_core::UiScheme::CupertinoCraft => p.surface_card.gamma_multiply(0.92),
        lazecode_core::UiScheme::InkSanctuary => p.panel.gamma_multiply(0.85),
        lazecode_core::UiScheme::PrecisionCockpit => p.panel,
    };
    painter.rect_filled(rect, CornerRadius::same(r), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(r),
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );
    if matches!(
        theme.scheme,
        lazecode_core::UiScheme::FloatingBento | lazecode_core::UiScheme::CupertinoCraft
    ) {
        painter.hline(
            (rect.left() + r as f32)..=(rect.right() - r as f32),
            rect.top() + 1.0,
            Stroke::new(1.0, p.rim_highlight),
        );
    }
}

fn welcome_recent_card(
    ui: &mut Ui,
    theme: &Theme,
    rect: Rect,
    title: &str,
    empty: &str,
    items: &[(PathBuf, bool)],
) -> Option<(PathBuf, bool)> {
    let p = theme.palette;
    paint_card_surface(ui.painter(), rect, theme);
    ui.painter().text(
        Pos2::new(rect.left() + 14.0, rect.top() + 18.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.0),
        p.text,
    );
    if items.is_empty() {
        ui.painter().text(
            Pos2::new(rect.left() + 14.0, rect.top() + 44.0),
            Align2::LEFT_CENTER,
            empty,
            FontId::proportional(12.5),
            p.text3,
        );
        return None;
    }
    let mut clicked = None;
    let max_rows = ((rect.height() - 36.0) / 27.0).floor().max(1.0) as usize;
    for (index, (path, is_project)) in items.iter().take(max_rows.min(5)).enumerate() {
        let row_y = rect.top() + 32.0 + index as f32 * 27.0;
        let row = Rect::from_min_size(
            Pos2::new(rect.left() + 8.0, row_y),
            Vec2::new(rect.width() - 16.0, 24.0),
        );
        let scope_id = ui
            .scope_id()
            .with(("welcome-recent", path.clone(), *is_project));
        let response = ui.interact(row, scope_id, Sense::click());
        let ht = hover_t(ui, scope_id.with("hov"), response.hovered());
        if ht > 0.01 {
            ui.painter().rect_filled(
                row,
                CornerRadius::same(theme.style.control_radius.min(6)),
                p.hover.gamma_multiply(ht),
            );
        }
        let icon_rect = Rect::from_center_size(
            Pos2::new(row.left() + 11.0, row.center().y),
            Vec2::splat(13.0),
        );
        if *is_project {
            paint_icon(ui.painter(), icon_rect, Icon::Folder, p.accent);
        } else {
            crate::icons::paint_file(
                ui.painter(),
                icon_rect,
                path.to_str().unwrap_or_default(),
                theme,
                false,
            );
        }
        let name = {
            let raw = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            if raw == "." {
                path.canonicalize()
                    .ok()
                    .and_then(|canon| {
                        canon
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| path.display().to_string())
            } else {
                raw
            }
        };
        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(row.left() + 24.0, row.top()),
                Pos2::new(row.right() - 8.0, row.bottom()),
            ),
            &name,
            FontId::proportional(12.5),
            p.text,
            Align2::LEFT_CENTER,
        );
        let response = response.on_hover_text(path.display().to_string());
        if response.clicked() {
            clicked = Some((path.clone(), *is_project));
        }
    }
    clicked
}

fn resolved_shortcut(model: &AppModel, action: Action) -> String {
    keybindings::resolved(model, action)
        .map(|b| keybindings::binding_display(Some(b)))
        .unwrap_or_else(|| "—".to_string())
}

fn draw_shortcuts_card(ui: &mut Ui, model: &AppModel, theme: &Theme, rect: Rect) {
    let p = theme.palette;
    paint_card_surface(ui.painter(), rect, theme);
    ui.painter().text(
        Pos2::new(rect.left() + 14.0, rect.top() + 18.0),
        Align2::LEFT_CENTER,
        crate::tr!(model, "Keyboard", "快捷键"),
        FontId::proportional(13.0),
        p.text,
    );
    let entries = [
        (
            crate::tr!(model, "Command palette", "命令面板"),
            resolved_shortcut(model, Action::OpenPalette),
        ),
        (
            crate::tr!(model, "Changes & Commit", "变更与提交"),
            resolved_shortcut(model, Action::Changes),
        ),
        (
            crate::tr!(model, "Open Git log", "打开 Git 日志"),
            resolved_shortcut(model, Action::GitLog),
        ),
        (
            crate::tr!(model, "Toggle terminal", "切换终端"),
            resolved_shortcut(model, Action::Terminal),
        ),
        (
            crate::tr!(model, "Find in files", "在文件中查找"),
            resolved_shortcut(model, Action::Search),
        ),
    ];
    let key_font = FontId::monospace(11.5);
    let max_rows = ((rect.height() - 36.0) / 27.0).floor().max(1.0) as usize;
    let mut row_y = rect.top() + 42.0;
    for (label, key) in entries.iter().take(max_rows) {
        let key_width = text_width(ui.painter(), key, key_font.clone()) + 14.0;
        let kbd_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 14.0 - key_width * 0.5, row_y),
            Vec2::new(key_width, 20.0),
        );
        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(rect.left() + 14.0, row_y - 10.0),
                Pos2::new(kbd_rect.left() - 8.0, row_y + 10.0),
            ),
            label,
            FontId::proportional(12.5),
            p.text2,
            Align2::LEFT_CENTER,
        );
        welcome_kbd(ui.painter(), kbd_rect, key, theme);
        row_y += 27.0;
    }
}

pub(super) fn draw_welcome(
    ui: &mut Ui,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    theme: &Theme,
    rect: Rect,
    index: Option<usize>,
) {
    let p = theme.palette;
    if theme.style.island_radius == 0 {
        ui.painter().rect_filled(rect, 0.0, p.editor);
    }
    if rect.height() < 180.0 || rect.width() < 260.0 {
        return;
    }

    let compact = rect.height() < 430.0;
    let bento = theme.scheme == lazecode_core::UiScheme::FloatingBento && !compact;
    let card_w = if bento {
        760.0_f32.min(rect.width() - 48.0)
    } else {
        720.0_f32.min(rect.width() - 48.0)
    };
    let card_h = if compact {
        (rect.height() - 28.0).max(160.0)
    } else {
        460.0_f32.min(rect.height() - 48.0)
    };
    let card = Rect::from_center_size(rect.center(), Vec2::new(card_w, card_h));

    let pad_x = 28.0;
    let left = card.left() + pad_x;
    let mut y = card.top() + if compact { 20.0 } else { 30.0 };

    // Top Bento Hero card or clean Hero header
    let hero_h = if compact { 112.0 } else { 194.0 };
    if bento {
        let hero_w = (card.width() - pad_x * 2.0) * 0.62 - 8.0;
        let hero_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(hero_w, hero_h));
        paint_card_surface(ui.painter(), hero_rect, theme);

        let stats_rect = Rect::from_min_size(
            Pos2::new(hero_rect.right() + 14.0, y),
            Vec2::new(card.right() - pad_x - (hero_rect.right() + 14.0), hero_h),
        );
        paint_card_surface(ui.painter(), stats_rect, theme);
        draw_bento_stats_card(ui, model, rt, theme, stats_rect);
    }

    let hero_left = if bento { left + 18.0 } else { left };
    let hero_top = if bento { y + 16.0 } else { y };
    let icon_sz = if compact {
        44.0
    } else if bento {
        56.0
    } else {
        72.0
    };
    let mark = Rect::from_min_size(Pos2::new(hero_left, hero_top), Vec2::splat(icon_sz));
    let icon_texture = rt.app_icon_texture(ui.ctx());
    ui.painter().image(
        icon_texture,
        mark,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );

    let name = index
        .and_then(|idx| model.projects.get(idx))
        .map(|project| project.name.clone())
        .unwrap_or_else(|| "LazeCode".to_string());
    let subtitle = if index.is_some() {
        if model.settings.language.is_zh() {
            format!("{} 个项目已打开 · 所有进程一目了然", model.projects.len())
        } else {
            format!(
                "{} projects open · every process in view",
                model.projects.len()
            )
        }
    } else if theme.scheme == lazecode_core::UiScheme::InkSanctuary {
        crate::tr!(
            model,
            "A serene sanctuary for code, git, and consoles.",
            "静水流深，致心于代码、版本与终端。"
        )
        .to_string()
    } else {
        crate::tr!(
            model,
            "A quiet place for many projects. Open a folder or files to begin.",
            "一个安静的工作空间。打开目录或文件即可开始。"
        )
        .to_string()
    };

    if compact || bento {
        ui.painter().text(
            Pos2::new(mark.right() + 14.0, mark.center().y - 11.0),
            Align2::LEFT_CENTER,
            &name,
            FontId::proportional(if compact { 20.0 } else { 22.0 }),
            p.text,
        );
        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(mark.right() + 14.0, mark.center().y + 3.0),
                Pos2::new(
                    if bento {
                        left + (card.width() - pad_x * 2.0) * 0.62 - 22.0
                    } else {
                        card.right() - pad_x
                    },
                    mark.center().y + 22.0,
                ),
            ),
            &subtitle,
            FontId::proportional(12.5),
            p.text2,
            Align2::LEFT_CENTER,
        );
        y = mark.bottom() + if compact { 18.0 } else { 26.0 };
    } else {
        y += icon_sz + 14.0;
        ui.painter().text(
            Pos2::new(hero_left, y),
            Align2::LEFT_CENTER,
            &name,
            FontId::proportional(24.0),
            p.text,
        );
        y += 26.0;
        ui.painter().text(
            Pos2::new(hero_left, y),
            Align2::LEFT_CENTER,
            subtitle,
            FontId::proportional(13.0),
            p.text2,
        );
        y += 26.0;
    }

    let actions = [
        (
            crate::tr!(model, "Open", "打开"),
            Icon::FolderOpen,
            "open-project",
        ),
        (
            crate::tr!(model, "Clone repo", "克隆仓库"),
            Icon::Worktree,
            "clone-repo",
        ),
        (
            crate::tr!(model, "New file", "新建文件"),
            Icon::Plus,
            "new-file",
        ),
        (
            crate::tr!(model, "New console", "新建控制台"),
            Icon::Terminal,
            "new-console",
        ),
        (
            crate::tr!(model, "Find in files", "在文件中查找"),
            Icon::Search,
            "search",
        ),
    ];

    if bento {
        let hero_inner_w = (card.width() - pad_x * 2.0) * 0.62 - 44.0;
        let btn_w = ((hero_inner_w - 16.0) / 3.0).clamp(90.0, 130.0);
        let mut bx = hero_left;
        let mut by = y;
        for (i, (label, icon, id)) in actions.iter().enumerate() {
            if i == 3 {
                bx = hero_left;
                by += 36.0;
            }
            let button = Rect::from_min_size(Pos2::new(bx, by), Vec2::new(btn_w, 28.0));
            let primary = *id == "open-project";
            if welcome_action_button(ui, button, id, label, *icon, primary, theme).clicked() {
                trigger_welcome_action(model, rt, id);
            }
            bx += btn_w + 8.0;
        }
        y = card.top() + 30.0 + hero_h + 16.0;
    } else {
        let mut ax = left;
        let action_width = ((card.width() - pad_x * 2.0 - 32.0) / 5.0).clamp(88.0, 126.0);
        for (label, icon, id) in actions {
            let button = Rect::from_min_size(Pos2::new(ax, y), Vec2::new(action_width, 30.0));
            let primary = id == "open-project";
            if welcome_action_button(ui, button, id, label, icon, primary, theme).clicked() {
                trigger_welcome_action(model, rt, id);
            }
            ax += action_width + 8.0;
        }
        y += 48.0;
    }

    if compact || y + 90.0 > card.bottom() {
        return;
    }

    let bottom_h = (card.bottom() - y - 16.0).clamp(110.0, 174.0);
    let column_w = (card.width() - pad_x * 2.0 - 16.0) * 0.54;
    let recent_rect = Rect::from_min_size(Pos2::new(left, y), Vec2::new(column_w, bottom_h));
    let home_groups = index.is_none();
    let left_title = if home_groups {
        crate::tr!(model, "Recent projects", "最近项目")
    } else {
        crate::tr!(model, "Open files", "打开的文件")
    };
    let left_empty = if home_groups {
        crate::tr!(model, "No recent projects", "暂无最近项目")
    } else {
        crate::tr!(
            model,
            "Click a file in the explorer",
            "在资源管理器中点击文件"
        )
    };
    let left_items: Vec<(PathBuf, bool)> = if let Some(index) = index {
        model.projects[index]
            .active_worktree_tabs()
            .filter_map(|tab| match &tab.kind {
                TabKind::File(file) => Some((file.doc.path.clone(), false)),
                TabKind::Image(img) => Some((img.path.clone(), false)),
                _ => None,
            })
            .take(5)
            .collect()
    } else {
        model
            .recent
            .iter()
            .take(5)
            .cloned()
            .map(|path| (path, true))
            .collect()
    };
    if let Some((path, is_project)) =
        welcome_recent_card(ui, theme, recent_rect, left_title, left_empty, &left_items)
    {
        if is_project {
            model.queue(Command::OpenProject(path));
        } else if let Some(active) = model.active_project {
            let _ = model.open_file_in(active, path);
        } else if let Err(err) = model.open_files(vec![path]) {
            model.toast(err, lazecode_core::ToastKind::Error);
        }
    }

    let right_rect = Rect::from_min_size(
        Pos2::new(recent_rect.right() + 16.0, y),
        Vec2::new(
            card.right() - pad_x - (recent_rect.right() + 16.0),
            bottom_h,
        ),
    );
    if home_groups {
        let recent_files: Vec<(PathBuf, bool)> = model
            .recent_files
            .iter()
            .take(5)
            .cloned()
            .map(|path| (path, false))
            .collect();
        if let Some((path, _)) = welcome_recent_card(
            ui,
            theme,
            right_rect,
            crate::tr!(model, "Recent files", "最近文件"),
            crate::tr!(model, "No recent files", "暂无最近文件"),
            &recent_files,
        ) {
            if let Err(err) = model.open_files(vec![path]) {
                model.toast(err, lazecode_core::ToastKind::Error);
            }
        }
    } else {
        draw_shortcuts_card(ui, model, theme, right_rect);
    }
}

fn draw_bento_stats_card(ui: &mut Ui, model: &AppModel, rt: &UiRuntime, theme: &Theme, rect: Rect) {
    let p = theme.palette;
    ui.painter().text(
        Pos2::new(rect.left() + 16.0, rect.top() + 20.0),
        Align2::LEFT_CENTER,
        crate::tr!(model, "Workspace Pulse", "工作区脉搏"),
        FontId::proportional(13.0),
        p.text,
    );
    let busy = rt.busy_count();
    let changes = model
        .active_project()
        .map(|proj| proj.changes().len())
        .unwrap_or(0);
    let metrics = [
        (
            crate::tr!(model, "Open projects", "已打开项目"),
            model.projects.len().to_string(),
            p.accent,
        ),
        (
            crate::tr!(model, "Running consoles", "活跃控制台"),
            busy.to_string(),
            if busy > 0 { p.running } else { p.text3 },
        ),
        (
            crate::tr!(model, "Uncommitted files", "未提交变更"),
            changes.to_string(),
            if changes > 0 { p.amber } else { p.text3 },
        ),
    ];
    let mut y = rect.top() + 48.0;
    for (label, value, color) in metrics {
        ui.painter().text(
            Pos2::new(rect.left() + 16.0, y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.0),
            p.text2,
        );
        let pill = Rect::from_center_size(Pos2::new(rect.right() - 28.0, y), Vec2::new(32.0, 20.0));
        ui.painter()
            .rect_filled(pill, CornerRadius::same(6), color.gamma_multiply(0.16));
        ui.painter().text(
            pill.center(),
            Align2::CENTER_CENTER,
            &value,
            FontId::monospace(11.5),
            color,
        );
        y += 32.0;
    }
    let palette_hint = resolved_shortcut(model, Action::OpenPalette);
    ui.painter().text(
        Pos2::new(rect.left() + 16.0, rect.bottom() - 20.0),
        Align2::LEFT_CENTER,
        crate::tr!(model, "Quick launch", "快速唤醒"),
        FontId::proportional(11.5),
        p.text3,
    );
    let k_w = text_width(ui.painter(), &palette_hint, FontId::monospace(11.0)) + 12.0;
    welcome_kbd(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(rect.right() - 16.0 - k_w * 0.5, rect.bottom() - 20.0),
            Vec2::new(k_w, 19.0),
        ),
        &palette_hint,
        theme,
    );
}

fn trigger_welcome_action(model: &mut AppModel, rt: &mut UiRuntime, id: &str) {
    match id {
        "open-project" => model.queue(Command::OpenProjectDialog),
        "clone-repo" => {
            rt.dialog = crate::runtime::DialogState::CloneRepo {
                url: String::new(),
                dest: String::new(),
                error: None,
            };
        }
        "new-file" => {
            let dir = model
                .active_project()
                .map(|p| p.active_root().to_path_buf())
                .unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")));
            rt.dialog = crate::runtime::DialogState::NewFile {
                dir,
                value: String::new(),
                error: None,
            };
        }
        "new-console" => model.queue(Command::NewTerminal),
        _ => {
            rt.search.open = true;
            rt.search.focus_requested = true;
        }
    }
}
