use std::time::Duration;

use egui::{Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use lazecode_core::AppModel;

use crate::runtime::{DialogState, UiRuntime};
use crate::theme::Theme;

mod conflict_tool;
mod dialogs;
mod menus;

use dialogs::draw_dialog;
use menus::draw_menu;

pub use menus::shelf_rename_enabled;

/// Shared constructor for the Push dialog so every entry point sees the
/// project's remotes and pending commits.
pub fn push_dialog_state(
    project: &lazecode_core::ProjectState,
    remote: String,
    branch: String,
) -> DialogState {
    let tracking = project
        .branches
        .iter()
        .find(|candidate| candidate.name == branch)
        .and_then(|candidate| candidate.tracking.clone());
    let target_branch = tracking
        .as_deref()
        .and_then(|track| track.strip_prefix(&format!("{remote}/")))
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| branch.clone());
    let pending = lazecode_git::pending_commits_for_target(
        project.active_root(),
        &remote,
        &branch,
        &target_branch,
        200,
    )
    .unwrap_or_default();
    DialogState::Push {
        remote,
        branch,
        set_upstream: tracking.is_none(),
        force: false,
        push_tags: false,
        remotes: project.remotes.clone(),
        pending,
        status: None,
        ui: Box::new(crate::runtime::PushDialogUi::with_target(target_branch)),
    }
}

pub fn draw(ui: &mut Ui, model: &mut AppModel, rt: &mut UiRuntime, theme: &Theme) {
    let screen = ui.max_rect();
    // Popovers and context menus drawn outside `draw_menu` default to a
    // settled frame; `draw_menu` overwrites this for the active menu.
    ui.ctx().data_mut(|d| {
        d.insert_temp(crate::motion::id("lazecode-menu-open-t"), 1.0_f32);
    });

    // Keep the updater worker polled even while its window is closed so an
    // automatic check can surface as the title-bar badge/toast.
    let update_changed = rt.update.tick(model);
    if rt.update.job.is_some() {
        ui.ctx().request_repaint_after(Duration::from_millis(150));
    } else if let Some(delay) = rt.update.next_wakeup() {
        ui.ctx()
            .request_repaint_after(delay.max(Duration::from_millis(16)));
    } else if update_changed {
        ui.ctx().request_repaint();
    }
    draw_menu(ui, model, rt, theme, screen);

    if !matches!(rt.dialog, DialogState::None) {
        draw_dialog(ui, model, rt, theme, screen);
    }
    if rt.update_open {
        crate::update_ui::draw(ui, model, rt, theme, screen);
    }
}

fn popover_rect(rt: &mut UiRuntime, screen: Rect, anchor: Rect, width: f32, height: f32) -> Rect {
    let is_point = anchor.width() <= 4.0 && anchor.height() <= 4.0;
    let x = if is_point {
        anchor
            .left()
            .min(screen.right() - width - 8.0)
            .max(screen.left() + 8.0)
    } else {
        (anchor.left() - 4.0)
            .min(screen.right() - width - 8.0)
            .max(screen.left() + 8.0)
    };
    let below = if is_point {
        anchor.top()
    } else {
        anchor.bottom() + 4.0
    };
    let y = if below + height < screen.bottom() - 8.0 {
        below
    } else {
        (anchor.top() - height - if is_point { 0.0 } else { 4.0 }).max(screen.top() + 8.0)
    };
    let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, height));
    // Register the surface for the shell's wheel interception (next frame).
    rt.menu_hit_rects.push(rect);
    rect
}

#[derive(Clone, Copy)]
struct ModalOpenTrack {
    born_time: f64,
    last_frame: u64,
}

/// True while rendering the app's initial frame timestamp (across any internal
/// egui sizing discard passes), so one-shot tests and snapshots stay settled.
pub(crate) fn is_initial_frame(ctx: &egui::Context) -> bool {
    let now = ctx.input(|i| i.time);
    ctx.data(|d| d.get_temp::<f64>(crate::motion::id("lazecode-first-frame-time")))
        .is_none_or(|first| (now - first).abs() < 1e-6)
}

/// Modal open transition `[0.0, 1.0]` using `ease_out_cubic`. Initial frame
/// renders stay settled at `1.0`; interactive opens animate smoothly.
pub(crate) fn modal_open_t(ui: &Ui, key: impl std::hash::Hash + std::fmt::Debug) -> f32 {
    modal_open_t_ctx(ui.ctx(), key)
}

pub(crate) fn modal_open_t_ctx(
    ctx: &egui::Context,
    key: impl std::hash::Hash + std::fmt::Debug,
) -> f32 {
    let frame_count = ctx
        .data(|d| d.get_temp::<u64>(crate::motion::id("lazecode-frame-count")))
        .unwrap_or(1);
    let now = ctx.input(|i| i.time);
    let initial = is_initial_frame(ctx);
    let id = crate::motion::id(("lazecode-modal-open", key));
    let born = ctx.data_mut(|d| {
        let entry = d.get_temp_mut_or(
            id,
            ModalOpenTrack {
                born_time: now,
                last_frame: frame_count,
            },
        );
        if initial {
            // Seed a settled state so a modal open on the first frame stays
            // settled on subsequent frames instead of replaying its entrance.
            entry.born_time = now - crate::motion::MODAL_SECS as f64;
        } else if entry.last_frame + 1 < frame_count {
            entry.born_time = now;
        }
        entry.last_frame = frame_count;
        entry.born_time
    });
    if initial {
        return 1.0;
    }
    let frac = ((now - born) as f32 / crate::motion::MODAL_SECS).clamp(0.0, 1.0);
    if frac < 1.0 {
        ctx.request_repaint();
    }
    crate::motion::ease_out_cubic(frac)
}

/// Stable `.py-dialog-window` material: opaque dialog surface, radius 12,
/// hairline border, heavy drop shadow.
pub(crate) fn frame_t(ui: &Ui, rect: Rect, theme: &Theme, open_t: f32) {
    let open_t = open_t.clamp(0.0, 1.0);
    let p = theme.palette;
    let r = theme.style.modal_radius;
    let scale_rect = if open_t < 0.999 {
        crate::motion::scale_rect_around(rect, rect.center(), crate::motion::lerp(0.96, 1.0, open_t))
    } else {
        rect
    };
    dialog_shadow(
        ui.painter(),
        scale_rect,
        theme,
        r as f32,
        10.0,
        32.0,
        (72.0 * open_t).round() as u8,
    );
    ui.painter()
        .rect_filled(scale_rect, egui::CornerRadius::same(r), p.dialog);
    ui.painter().rect_stroke(
        scale_rect,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, p.menu_border),
        StrokeKind::Inside,
    );
    if scale_rect.width() > r as f32 * 2.0 {
        let inset = r as f32;
        ui.painter().hline(
            (scale_rect.left() + inset)..=(scale_rect.right() - inset),
            scale_rect.top() + 0.8,
            Stroke::new(1.0, p.rim_highlight),
        );
    }
}

pub(crate) fn frame(ui: &Ui, rect: Rect, theme: &Theme) {
    let open_t = modal_open_t(ui, "lazecode-dialog-sheet");
    frame_t(ui, rect, theme, open_t);
}

/// Stable `.branch-ctx-menu` material: `--menu-bg` glass at 0.96, radius 8,
/// menu shadow with subtle animated pop entrance when opened interactively.
pub(crate) fn menu_frame(ui: &Ui, rect: Rect, theme: &Theme) {
    let p = theme.palette;
    let r = theme.style.pill_radius.max(8);
    let open_t = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(crate::motion::id("lazecode-menu-open-t")))
        .unwrap_or(1.0);
    let frame_rect = if open_t < 0.999 {
        let origin = Pos2::new(rect.center().x, rect.top() + 6.0);
        crate::motion::scale_rect_around(rect, origin, crate::motion::lerp(0.95, 1.0, open_t))
    } else {
        rect
    };
    dialog_shadow(
        ui.painter(),
        frame_rect,
        theme,
        r as f32,
        6.0,
        20.0,
        (56.0 * open_t).round() as u8,
    );
    ui.painter().rect_filled(
        frame_rect,
        egui::CornerRadius::same(r),
        p.menu_bg.gamma_multiply(crate::motion::lerp(0.85, 1.0, open_t)),
    );
    ui.painter().rect_stroke(
        frame_rect,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, p.border_strong.gamma_multiply(open_t)),
        StrokeKind::Inside,
    );
    if frame_rect.width() > r as f32 * 2.0 {
        let inset = r as f32;
        ui.painter().hline(
            (frame_rect.left() + inset)..=(frame_rect.right() - inset),
            frame_rect.top() + 0.8,
            Stroke::new(1.0, p.rim_highlight.gamma_multiply(open_t)),
        );
    }
}

/// Consistent translucent backdrop scrim behind modal sheets.
pub(crate) fn dialog_scrim_t(painter: &egui::Painter, screen: Rect, theme: &Theme, open_t: f32) {
    let base = if theme.dark { 138 } else { 88 };
    let alpha = (base as f32 * open_t.clamp(0.0, 1.0)).round() as u8;
    painter.rect_filled(screen, 0.0, Color32::from_black_alpha(alpha));
}

/// Consistent translucent backdrop scrim behind modal sheets.
pub(crate) fn dialog_scrim(painter: &egui::Painter, screen: Rect, theme: &Theme) {
    let open_t = modal_open_t_ctx(painter.ctx(), "lazecode-dialog-sheet");
    dialog_scrim_t(painter, screen, theme, open_t);
}

/// Draw a full-width dialog title header matching `modal_radius` top corners.
pub(crate) fn dialog_header(painter: &egui::Painter, rect: Rect, theme: &Theme) -> Rect {
    let header = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 44.0));
    let r = theme.style.modal_radius;
    painter.rect_filled(
        header,
        egui::CornerRadius {
            nw: r,
            ne: r,
            sw: 0,
            se: 0,
        },
        theme.palette.tabstrip,
    );
    painter.hline(
        header.x_range(),
        header.bottom() - 0.5,
        Stroke::new(1.0, theme.palette.border_soft),
    );
    header
}

/// Soft drop shadow built from a few concentric rounded rects. epaint's
/// `blur_width` feathers only the outer edge, so a single large blurred rect
/// leaves a solid dark ring; stacking low-alpha layers gives a real falloff
/// instead. Light mode uses roughly half the alpha.
pub(crate) fn dialog_shadow(
    painter: &egui::Painter,
    rect: Rect,
    theme: &Theme,
    radius: f32,
    dy: f32,
    spread: f32,
    alpha: u8,
) {
    let base = if theme.dark {
        alpha
    } else {
        (alpha as f32 * 0.65).round() as u8
    };
    if base == 0 {
        return;
    }
    // (expand, downward offset, share of base alpha); innermost first.
    let layers = [
        (0.00, 0.00, 0.32),
        (0.15, 0.18, 0.24),
        (0.32, 0.38, 0.20),
        (0.52, 0.60, 0.15),
        (0.75, 0.85, 0.09),
    ];
    for (expand_frac, offset_frac, alpha_frac) in layers {
        let expand = spread * expand_frac;
        let offset = dy * offset_frac;
        let layer_alpha = (base as f32 * alpha_frac).round() as u8;
        if layer_alpha == 0 {
            continue;
        }
        let shape = egui::epaint::RectShape {
            rect: rect.translate(egui::vec2(0.0, offset)).expand(expand),
            corner_radius: egui::CornerRadius::same((radius + expand).round() as u8),
            fill: Color32::from_black_alpha(layer_alpha),
            stroke: Stroke::NONE,
            stroke_kind: egui::StrokeKind::Inside,
            round_to_pixels: None,
            blur_width: 2.0,
            brush: None,
            angle: 0.0,
        };
        painter.add(egui::Shape::Rect(shape));
    }
}

/// Stable context-menu row height (12px text + 2×5px padding).
pub(crate) const MENU_ROW_H: f32 = 24.0;
/// Width that fits every label at the menu row font, including the left text
/// inset and the right check/submenu gutter. Callers keep their own minimum.
pub(crate) fn menu_width(
    ui: &Ui,
    labels: impl IntoIterator<Item = impl AsRef<str>>,
    min: f32,
) -> f32 {
    let font = FontId::proportional(12.0);
    labels
        .into_iter()
        .fold(min, |width, label| {
            let measured = ui
                .painter()
                .layout_no_wrap(label.as_ref().to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x;
            width.max(measured + 34.0)
        })
        .min(420.0)
}

/// One stable CtxMenuShell row: 12px text, radius 6, macOS hover = solid
/// accent fill + white text; danger rows use `--git-del`. Returns clicked.
pub(crate) fn menu_row(
    ui: &mut Ui,
    theme: &Theme,
    row: Rect,
    id_salt: egui::Id,
    label: &str,
    danger: bool,
    enabled: bool,
) -> bool {
    let p = theme.palette;
    let response = ui.interact(
        row,
        id_salt,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = response.hovered() && enabled;
    let ht = crate::widgets::hover_t(ui, id_salt.with("hov"), hovered);
    let r = theme.style.control_radius.min(6);
    if ht > 0.01 {
        ui.painter().rect_filled(
            row,
            egui::CornerRadius::same(r),
            p.menu_item_hover.gamma_multiply(ht),
        );
    }
    let base_color = if !enabled {
        p.text3
    } else if danger {
        p.rose
    } else {
        p.text
    };
    let color = if !enabled {
        base_color
    } else {
        crate::widgets::mix_color(base_color, p.menu_item_text, ht)
    };
    crate::widgets::text_clipped(
        ui.painter(),
        Rect::from_min_max(
            Pos2::new(row.left() + 10.0, row.top()),
            Pos2::new(row.right() - 8.0, row.bottom()),
        ),
        label,
        FontId::proportional(12.0),
        color,
        Align2::LEFT_CENTER,
    );
    response.clicked() && enabled
}

fn should_dismiss(ui: &Ui, rect: Rect, opened_frame: u64, current_frame: u64) -> bool {
    if ui.input(|input| input.key_pressed(Key::Escape)) {
        return true;
    }
    if opened_frame == current_frame {
        return false;
    }
    ui.input(|input| {
        input.pointer.any_click()
            && input
                .pointer
                .interact_pos()
                .is_some_and(|pos| !rect.contains(pos))
    })
}

/// Branches currently checked out in any worktree of `project`, mapped to the
/// worktree name. Includes registrations that are not attached to a pane yet.
fn used_worktree_branches(
    project: &lazecode_core::ProjectState,
) -> std::collections::HashMap<String, String> {
    let worktrees = lazecode_git::list_worktrees(&project.root).unwrap_or_default();
    used_worktree_branches_with(project, &worktrees)
}

fn used_worktree_branches_with(
    project: &lazecode_core::ProjectState,
    worktrees: &[lazecode_git::WorktreeInfo],
) -> std::collections::HashMap<String, String> {
    let mut used = std::collections::HashMap::new();
    let main_branch = project.branch();
    if !main_branch.is_empty() && main_branch != "no branch" {
        used.insert(main_branch, "main".to_string());
    }
    for worktree in &project.worktrees {
        let branch = worktree.branch();
        if !branch.is_empty() && branch != "no branch" && !branch.contains("(detached)") {
            used.insert(branch, worktree.name.clone());
        }
    }
    for worktree in worktrees {
        if let Some(branch) = &worktree.branch {
            used.insert(branch.clone(), worktree.name.clone());
        }
    }
    used
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_at<R>(ctx: &egui::Context, time: f64, frame: u64, mut f: impl FnMut() -> R) -> R {
        let mut res = None;
        let input = egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |_| {
            ctx.data_mut(|d| {
                d.get_temp_mut_or(crate::motion::id("lazecode-first-frame-time"), time);
                d.insert_temp(crate::motion::id("lazecode-frame-count"), frame);
            });
            res = Some(f());
        });
        out.textures_delta.clear();
        res.expect("ui callback executed")
    }

    #[test]
    fn modal_open_settles_on_initial_frame_and_animates_reopens() {
        let ctx = egui::Context::default();
        // Frame 1 (initial render): settles at 1.0 immediately.
        assert_eq!(
            run_at(&ctx, 1.0, 1, || modal_open_t_ctx(&ctx, "sheet")),
            1.0
        );
        // Frame 2 while the modal remains open: must stay settled (seeded state).
        assert_eq!(
            run_at(&ctx, 1.05, 2, || modal_open_t_ctx(&ctx, "sheet")),
            1.0
        );
        // Frame 3 is skipped (modal closed); reopening at frame 4 starts at 0.0.
        let t0 = run_at(&ctx, 1.5, 4, || modal_open_t_ctx(&ctx, "sheet"));
        assert!((t0 - 0.0).abs() < 1e-5);
        let t_mid = run_at(&ctx, 1.5 + crate::motion::MODAL_SECS as f64 * 0.5, 5, || {
            modal_open_t_ctx(&ctx, "sheet")
        });
        assert!(t_mid > 0.75 && t_mid < 1.0, "unexpected midpoint {t_mid}");
        let t_done = run_at(&ctx, 1.5 + crate::motion::MODAL_SECS as f64 + 0.05, 6, || {
            modal_open_t_ctx(&ctx, "sheet")
        });
        assert_eq!(t_done, 1.0);

        // Skipping a frame (closed at frame 7) and reopening at frame 8 resets entrance.
        let _closed = run_at(&ctx, 2.5, 7, || ());
        let reopened = run_at(&ctx, 2.6, 8, || modal_open_t_ctx(&ctx, "sheet"));
        assert!((reopened - 0.0).abs() < 1e-5);
    }
}
