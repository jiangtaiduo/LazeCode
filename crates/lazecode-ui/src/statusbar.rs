use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use lazecode_core::{AppModel, SidebarView};

use crate::icons::{paint as paint_icon, Icon};
use crate::runtime::{DialogState, UiRuntime};
use crate::theme::Theme;
use crate::widgets::{live_dot, text_clipped, text_width};

enum StatusAction {
    OpenChanges,
    OpenSymbols,
    GotoLine,
    ToggleEol,
    OpenUpdates,
}

struct StatusItem {
    label: String,
    font: FontId,
    color: egui::Color32,
    icon: Option<Icon>,
    action: Option<StatusAction>,
    tooltip: Option<String>,
}

pub fn draw(ui: &mut Ui, model: &mut AppModel, rt: &mut UiRuntime, theme: &Theme, rect: Rect) {
    let p = theme.palette;
    let painter = ui.painter();
    let font = FontId::proportional(11.5);
    let y = rect.center().y;
    let mut x = rect.left() + 10.0;
    let zh = model.settings.language.is_zh();

    let (
        project_name,
        branch,
        ahead,
        behind,
        changes,
        active_tab_id,
        active_file_info,
        diagnostic_counts,
    ) = {
        let project = model.active_project();
        let active_tab_id = project.and_then(|p| p.active_tab);
        let active_file_info = project.and_then(|project| {
            let id = project.active_tab?;
            let tab = project.tab_by_id(id)?;
            match &tab.kind {
                lazecode_core::TabKind::File(file) => Some((
                    file.doc
                        .highlighter
                        .language_name()
                        .unwrap_or("Plain Text")
                        .to_string(),
                    file.doc.eol.as_str().to_string(),
                    file.doc.encoding_label(),
                    file.doc.cursor.line + 1,
                    file.doc.cursor.col + 1,
                )),
                _ => None,
            }
        });
        let diagnostic_counts = project.and_then(|project| {
            let id = project.active_tab?;
            let tab = project.tab_by_id(id)?;
            match &tab.kind {
                lazecode_core::TabKind::File(file) => {
                    Some(model.lsp.diagnostic_counts(&file.doc.path))
                }
                _ => None,
            }
        });
        (
            project
                .map(|project| {
                    if project.is_single_file {
                        crate::tr!(model, "Single files", "单文件").to_string()
                    } else {
                        project.name.clone()
                    }
                })
                .unwrap_or_default(),
            project.map(|project| project.branch()).unwrap_or_default(),
            project
                .and_then(|project| project.active_git())
                .map(|git| git.ahead)
                .unwrap_or(0),
            project
                .and_then(|project| project.active_git())
                .map(|git| git.behind)
                .unwrap_or(0),
            project.map(|project| project.changes().len()).unwrap_or(0),
            active_tab_id,
            active_file_info,
            diagnostic_counts,
        )
    };
    let running = rt.busy_count();
    let has_project = model.active_project().is_some();
    let is_single = model
        .active_project()
        .is_some_and(|project| project.is_single_file);

    if !has_project {
        ui.painter().text(
            Pos2::new(rect.left() + 12.0, y),
            Align2::LEFT_CENTER,
            crate::tr!(model, "No project open", "未打开项目"),
            font.clone(),
            p.text3,
        );
        let scheme_chip = format!(
            "{} · {}",
            crate::skins::scheme_name(model.settings.ui_scheme, zh),
            model.version
        );
        let chip_w = text_width(ui.painter(), &scheme_chip, FontId::proportional(11.0)) + 16.0;
        let chip_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 10.0 - chip_w * 0.5, y),
            Vec2::new(chip_w, rect.height() - 6.0),
        );
        let chip_resp = ui.interact(
            chip_rect,
            ui.scope_id().with("status-scheme-empty"),
            Sense::click(),
        );
        if chip_resp.hovered() {
            ui.painter()
                .rect_filled(chip_rect, CornerRadius::same(4), p.hover);
        }
        ui.painter().text(
            chip_rect.center(),
            Align2::CENTER_CENTER,
            scheme_chip,
            FontId::proportional(11.0),
            if chip_resp.hovered() {
                p.text2
            } else {
                p.text3
            },
        );
        if chip_resp.clicked() {
            rt.settings_open = true;
            model.ui.settings_section = 0;
        }
        return;
    }

    // Worktree / project.
    paint_icon(
        painter,
        Rect::from_center_size(Pos2::new(x + 7.0, y), Vec2::splat(12.5)),
        if is_single {
            Icon::File
        } else {
            Icon::Worktree
        },
        p.text3,
    );
    x += 18.0;
    let name_width = text_width(painter, &project_name, font.clone()).clamp(36.0, 120.0);
    text_clipped(
        painter,
        Rect::from_min_max(
            Pos2::new(x, rect.top()),
            Pos2::new(x + name_width, rect.bottom()),
        ),
        &project_name,
        font.clone(),
        p.text3,
        Align2::LEFT_CENTER,
    );
    x += name_width + 8.0;

    if !is_single {
        painter.vline(
            x,
            (rect.top() + 6.0)..=(rect.bottom() - 6.0),
            Stroke::new(1.0, p.border_soft),
        );
        x += 8.0;

        // Branch (click opens the branch menu), accurately measured.
        let branch_text_w = text_width(painter, &branch, font.clone()).min(180.0);
        let ahead_str = if ahead > 0 {
            format!("↑{ahead}")
        } else {
            String::new()
        };
        let behind_str = if behind > 0 {
            format!("↓{behind}")
        } else {
            String::new()
        };
        let ahead_w = if ahead > 0 {
            text_width(painter, &ahead_str, FontId::monospace(11.0)) + 6.0
        } else {
            0.0
        };
        let behind_w = if behind > 0 {
            text_width(painter, &behind_str, FontId::monospace(11.0)) + 6.0
        } else {
            0.0
        };
        let branch_w = 24.0 + branch_text_w + ahead_w + behind_w + 6.0;
        let branch_rect = Rect::from_min_max(
            Pos2::new(x - 3.0, rect.top() + 2.0),
            Pos2::new(x - 3.0 + branch_w, rect.bottom() - 2.0),
        );
        let branch_id = ui.scope_id().with("status-branch");
        let response = ui.interact(branch_rect, branch_id, Sense::click());
        let ht = crate::widgets::hover_t(ui, branch_id.with("hov"), response.hovered());
        if ht > 0.01 {
            painter.rect_filled(
                branch_rect,
                CornerRadius::same(theme.style.control_radius.min(5)),
                p.hover.gamma_multiply(ht),
            );
        }
        paint_icon(
            ui.painter(),
            Rect::from_center_size(Pos2::new(x + 6.0, y), Vec2::splat(12.0)),
            Icon::Git,
            crate::widgets::mix_color(p.text3, p.accent, ht),
        );
        let mut bx = x + 16.0;
        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(bx, rect.top()),
                Pos2::new(bx + branch_text_w + 2.0, rect.bottom()),
            ),
            &branch,
            font.clone(),
            crate::widgets::mix_color(p.text2, p.text, ht),
            Align2::LEFT_CENTER,
        );
        bx += branch_text_w + 6.0;
        if ahead > 0 {
            painter.text(
                Pos2::new(bx, y),
                Align2::LEFT_CENTER,
                &ahead_str,
                FontId::monospace(11.0),
                p.green,
            );
            bx += ahead_w;
        }
        if behind > 0 {
            painter.text(
                Pos2::new(bx, y),
                Align2::LEFT_CENTER,
                &behind_str,
                FontId::monospace(11.0),
                p.orange,
            );
        }
        if response.clicked() {
            rt.toggle_menu(crate::runtime::MenuKind::Branch, branch_rect, None);
        }

        x = branch_rect.right() + 8.0;
        painter.vline(
            x,
            (rect.top() + 6.0)..=(rect.bottom() - 6.0),
            Stroke::new(1.0, p.border_soft),
        );
        x += 8.0;
    }

    // Running processes.
    let running_label = if zh {
        format!("{running} 个运行中")
    } else {
        format!("{running} running")
    };
    let running_w = text_width(ui.painter(), &running_label, font.clone()) + 24.0;
    let running_rect = Rect::from_min_max(
        Pos2::new(x, rect.top() + 2.0),
        Pos2::new(x + running_w, rect.bottom() - 2.0),
    );
    let run_id = ui.scope_id().with("status-running");
    let response = ui.interact(running_rect, run_id, Sense::click());
    let run_ht = crate::widgets::hover_t(ui, run_id.with("hov"), response.hovered());
    if run_ht > 0.01 {
        ui.painter().rect_filled(
            running_rect,
            CornerRadius::same(theme.style.control_radius.min(5)),
            p.hover.gamma_multiply(run_ht),
        );
    }
    live_dot(
        ui.painter(),
        Pos2::new(x + 7.0, y),
        running > 0,
        if running > 0 { p.running } else { p.text3 },
    );
    ui.painter().text(
        Pos2::new(x + 16.0, y),
        Align2::LEFT_CENTER,
        &running_label,
        font.clone(),
        if running > 0 { p.text2 } else { p.text3 },
    );
    let run_clicked = response.clicked();
    response.on_hover_text(crate::tr!(
        model,
        "Show consoles & terminal",
        "显示控制台与终端"
    ));
    if run_clicked {
        model.ui.sidebar_view = SidebarView::Consoles;
        model.ui.sidebar_visible = true;
        model.ui.terminal_visible = true;
        model.ui.panel_visible = false;
        rt.focus_active_terminal(model, Some(ui.ctx()));
    }

    // Right side: interactive, accurately measured status items.
    let language = active_file_info
        .as_ref()
        .map(|info| info.0.clone())
        .unwrap_or_else(|| "—".to_string());
    let eol = active_file_info
        .as_ref()
        .map(|info| info.1.clone())
        .unwrap_or_else(|| "LF".to_string());
    let encoding = active_file_info
        .as_ref()
        .map(|info| info.2.clone())
        .unwrap_or_else(|| "UTF-8".to_string());

    let mut items: Vec<StatusItem> = Vec::new();
    if changes > 0 {
        items.push(StatusItem {
            label: if zh {
                format!("{changes} 个变更")
            } else {
                format!("{changes} changed")
            },
            font: font.clone(),
            color: p.amber,
            icon: Some(Icon::Changes),
            action: Some(StatusAction::OpenChanges),
            tooltip: Some(crate::tr!(model, "Open Changes drawer", "打开变更清单").to_string()),
        });
    }
    if let Some((errors, warnings)) = diagnostic_counts {
        if errors > 0 {
            items.push(StatusItem {
                label: errors.to_string(),
                font: FontId::monospace(11.0),
                color: p.rose,
                icon: Some(Icon::Error),
                action: Some(StatusAction::OpenSymbols),
                tooltip: Some(
                    crate::tr!(model, "Errors in active file", "当前文件错误").to_string(),
                ),
            });
        }
        if warnings > 0 {
            items.push(StatusItem {
                label: warnings.to_string(),
                font: FontId::monospace(11.0),
                color: p.amber,
                icon: Some(Icon::Alert),
                action: Some(StatusAction::OpenSymbols),
                tooltip: Some(
                    crate::tr!(model, "Warnings in active file", "当前文件警告").to_string(),
                ),
            });
        }
    }
    if let Some(info) = &active_file_info {
        items.push(StatusItem {
            label: if zh {
                format!("行 {}, 列 {}", info.3, info.4)
            } else {
                format!("Ln {}, Col {}", info.3, info.4)
            },
            font: FontId::monospace(11.0),
            color: p.text2,
            icon: None,
            action: Some(StatusAction::GotoLine),
            tooltip: Some(crate::tr!(model, "Go to Line", "跳转到行").to_string()),
        });
    }
    items.push(StatusItem {
        label: encoding,
        font: font.clone(),
        color: p.text3,
        icon: None,
        action: None,
        tooltip: None,
    });
    items.push(StatusItem {
        label: eol,
        font: FontId::monospace(11.0),
        color: p.text3,
        icon: None,
        action: active_file_info.as_ref().map(|_| StatusAction::ToggleEol),
        tooltip: active_file_info.as_ref().map(|_| {
            crate::tr!(model, "Click to toggle LF / CRLF", "点击切换 LF / CRLF").to_string()
        }),
    });
    items.push(StatusItem {
        label: language,
        font: font.clone(),
        color: p.text3,
        icon: None,
        action: Some(StatusAction::OpenSymbols),
        tooltip: Some(crate::tr!(model, "Document symbols", "文档符号大纲").to_string()),
    });
    items.push(StatusItem {
        label: format!("v{}", model.version),
        font: FontId::monospace(11.0),
        color: p.text3,
        icon: Some(Icon::UpdateArrow),
        action: Some(StatusAction::OpenUpdates),
        tooltip: Some(crate::tr!(model, "Check for updates", "检查更新").to_string()),
    });

    let min_x = running_rect.right() + 12.0;
    let mut rx = rect.right() - 8.0;
    let mut triggered: Option<StatusAction> = None;
    for (idx, item) in items.into_iter().enumerate().rev() {
        let label_w = text_width(ui.painter(), &item.label, item.font.clone());
        let icon_w = if item.icon.is_some() { 15.0 } else { 0.0 };
        let pill_w = label_w + icon_w + 10.0;
        let left = rx - pill_w;
        if left < min_x {
            break;
        }
        let pill = Rect::from_min_max(
            Pos2::new(left, rect.top() + 3.0),
            Pos2::new(rx, rect.bottom() - 3.0),
        );
        if let Some(action) = item.action {
            let pid = ui.scope_id().with(("status-item", idx));
            let resp = ui.interact(pill, pid, Sense::click());
            let ht = crate::widgets::hover_t(ui, pid.with("hov"), resp.hovered());
            if ht > 0.01 {
                ui.painter().rect_filled(
                    pill,
                    CornerRadius::same(theme.style.control_radius.min(5)),
                    p.hover.gamma_multiply(ht),
                );
            }
            if let Some(tip) = &item.tooltip {
                let clicked = resp.clicked();
                resp.on_hover_text(tip);
                if clicked {
                    triggered = Some(action);
                }
            } else if resp.clicked() {
                triggered = Some(action);
            }
        }
        let mut tx = pill.left() + 5.0;
        if let Some(icon) = item.icon {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(Pos2::new(tx + 5.5, y), Vec2::splat(11.5)),
                icon,
                item.color,
            );
            tx += icon_w;
        }
        ui.painter().text(
            Pos2::new(tx, y),
            Align2::LEFT_CENTER,
            &item.label,
            item.font,
            item.color,
        );
        rx = left - 6.0;
    }

    if let Some(action) = triggered {
        match action {
            StatusAction::OpenChanges => {
                model.ui.sidebar_visible = true;
                model.ui.sidebar_view = SidebarView::Git;
            }
            StatusAction::OpenSymbols => {
                if let Some(id) = active_tab_id {
                    rt.lsp.symbols_request = Some(id);
                }
            }
            StatusAction::GotoLine => {
                rt.dialog = DialogState::GoToLine {
                    value: String::new(),
                    error: None,
                };
            }
            StatusAction::ToggleEol => {
                let zh = model.settings.language.is_zh();
                let mut next_label = None;
                if let Some(project) = model.active_project_mut() {
                    if let Some(id) = project.active_tab {
                        if let Some(tab) = project.tab_mut_by_id(id) {
                            if let lazecode_core::TabKind::File(file) = &mut tab.kind {
                                if !file.doc.read_only {
                                    file.doc.eol = match file.doc.eol {
                                        lazecode_fs::Eol::Lf => lazecode_fs::Eol::CrLf,
                                        lazecode_fs::Eol::CrLf => lazecode_fs::Eol::Lf,
                                    };
                                    file.doc.dirty = true;
                                    next_label = Some(file.doc.eol.as_str().to_string());
                                }
                            }
                        }
                    }
                }
                if let Some(label) = next_label {
                    model.toast(
                        if zh {
                            format!("行尾换行符已切换为 {label}")
                        } else {
                            format!("Line separator set to {label}")
                        },
                        lazecode_core::ToastKind::Info,
                    );
                }
            }
            StatusAction::OpenUpdates => {
                rt.settings_open = true;
                model.ui.settings_section = 6;
            }
        }
    }
}
