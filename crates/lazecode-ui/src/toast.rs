use egui::{Align2, FontId, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};
use lazecode_core::{AppModel, ToastKind};

use crate::icons::{paint as paint_icon, Icon};
use crate::runtime::UiRuntime;
use crate::theme::Theme;
use crate::widgets::text_clipped;

const TOAST_H: f32 = 38.0;
const TOAST_GAP: f32 = 8.0;
const TOAST_MAX_W: f32 = 560.0;
const PAD_L: f32 = 12.0;
const PAD_R: f32 = 14.0;
const ICON_BOX: f32 = 24.0;
const ICON_GAP: f32 = 10.0;

#[derive(Clone, Copy)]
struct ToastBirth {
    born: f64,
    expires: std::time::Instant,
}

/// Global transient notifications, anchored above the bottom-right status bar
/// edge (below Zen bottom margin) and stacked upward cleanly without occluding
/// the editor tab bar.
pub fn draw(
    ui: &mut Ui,
    model: &AppModel,
    _rt: &mut UiRuntime,
    theme: &Theme,
    screen: Rect,
    bottom_anchor: f32,
) {
    let births_id = ui.scope_id().with("toast-births");
    if model.toasts.is_empty() {
        ui.ctx().data_mut(|d| {
            let _ = d.remove_temp::<std::collections::HashMap<egui::Id, ToastBirth>>(births_id);
        });
        return;
    }
    let now_time = ui.input(|i| i.time);
    let now_inst = std::time::Instant::now();
    let initial_frame = crate::overlays::is_initial_frame(ui.ctx());
    let mut births = ui.ctx().data_mut(|d| {
        d.remove_temp::<std::collections::HashMap<egui::Id, ToastBirth>>(births_id)
            .unwrap_or_default()
    });
    let mut live_births = std::collections::HashMap::with_capacity(model.toasts.len());
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(80));
    let p = theme.palette;
    let font = FontId::proportional(12.5);
    let max_w = (screen.width() - 32.0).clamp(240.0, TOAST_MAX_W);
    let mut bottom_y = bottom_anchor;
    for toast in model.toasts.iter().rev() {
        // Stable identity (kind + message): `AppModel::toast` refreshes
        // duplicate live messages by extending `expires` in place, which must
        // not replay the entrance animation.
        let born_id = ui
            .scope_id()
            .with(("toast-born", toast.kind as u8, toast.message.as_str()));
        let (in_t, birth) = if initial_frame {
            // Seed the birth record so the next frame stays settled too.
            let entry = ToastBirth {
                born: now_time - f64::from(crate::motion::TOAST_IN_SECS),
                expires: toast.expires,
            };
            (1.0, entry)
        } else {
            let entry = match births.remove(&born_id) {
                Some(prev)
                    if prev.expires == toast.expires || prev.expires > now_inst =>
                {
                    ToastBirth {
                        born: prev.born,
                        expires: toast.expires,
                    }
                }
                _ => ToastBirth {
                    born: now_time,
                    expires: toast.expires,
                },
            };
            let frac =
                ((now_time - entry.born) as f32 / crate::motion::TOAST_IN_SECS).clamp(0.0, 1.0);
            if frac < 1.0 {
                ui.ctx().request_repaint();
            }
            (crate::motion::ease_out_cubic(frac), entry)
        };
        live_births.insert(born_id, birth);
        let remaining = toast
            .expires
            .saturating_duration_since(now_inst)
            .as_secs_f32();
        let alpha = (remaining / 0.6).min(1.0) * crate::motion::lerp(0.0, 1.0, in_t);
        let slide_y = crate::motion::lerp(10.0, 0.0, in_t);
        let (color, icon) = match toast.kind {
            ToastKind::Info => (p.blue, Icon::Info),
            ToastKind::Success => (p.green, Icon::Check),
            ToastKind::Warning => (p.amber, Icon::Alert),
            ToastKind::Error => (p.rose, Icon::Error),
        };
        let galley = ui
            .painter()
            .layout_no_wrap(toast.message.clone(), font.clone(), p.text);
        let width = (galley.size().x + PAD_L + ICON_BOX + ICON_GAP + PAD_R).clamp(220.0, max_w);
        let rect = Rect::from_min_size(
            Pos2::new(screen.right() - width - 16.0, bottom_y - TOAST_H + slide_y),
            Vec2::new(width, TOAST_H),
        );

        let r = theme.style.modal_radius.min(10);
        crate::overlays::dialog_shadow(
            ui.painter(),
            rect,
            theme,
            r as f32,
            5.0,
            18.0,
            (52.0 * alpha) as u8,
        );
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(r),
            p.dialog.gamma_multiply(alpha),
        );
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(r),
            Stroke::new(1.0, color.gamma_multiply(0.5 * alpha)),
            StrokeKind::Inside,
        );

        // Subtle auto-dismiss timer hairline along the bottom inside edge
        let life_frac =
            (remaining / lazecode_core::TOAST_LIFETIME.as_secs_f32()).clamp(0.0, 1.0);
        if life_frac > 0.01 {
            let bar_clip = Rect::from_min_max(
                Pos2::new(rect.left() + r as f32 * 0.5, rect.bottom() - 2.0),
                Pos2::new(rect.right() - r as f32 * 0.5, rect.bottom()),
            );
            let bar = Rect::from_min_size(
                bar_clip.min,
                Vec2::new(bar_clip.width() * life_frac, 1.5),
            );
            ui.painter().rect_filled(
                bar,
                egui::CornerRadius::same(1),
                color.gamma_multiply(0.55 * alpha),
            );
        }

        let icon_box = Rect::from_center_size(
            Pos2::new(rect.left() + PAD_L + ICON_BOX * 0.5, rect.center().y),
            Vec2::splat(ICON_BOX),
        );
        ui.painter().rect_filled(
            icon_box,
            egui::CornerRadius::same(6),
            color.gamma_multiply(0.14 * alpha),
        );
        paint_icon(
            ui.painter(),
            Rect::from_center_size(icon_box.center(), Vec2::splat(14.0)),
            icon,
            color.gamma_multiply(alpha),
        );
        text_clipped(
            ui.painter(),
            Rect::from_min_max(
                Pos2::new(icon_box.right() + ICON_GAP, rect.top()),
                Pos2::new(rect.right() - PAD_R, rect.bottom()),
            ),
            &toast.message,
            font.clone(),
            p.text.gamma_multiply(alpha),
            Align2::LEFT_CENTER,
        );
        bottom_y -= TOAST_H + TOAST_GAP;
    }
    ui.ctx().data_mut(|d| d.insert_temp(births_id, live_births));
}
