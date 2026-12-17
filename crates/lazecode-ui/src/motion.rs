//! Shared motion timing, easing curves, and UI transition helpers.

use egui::{Color32, Context, Id, Pos2, Rect, Vec2};

/// Snappy hover, press, checkbox, and scrollbar transitions.
pub const MICRO_SECS: f32 = 0.12;
/// Context menus, popovers, and cascading submenus.
pub const MENU_SECS: f32 = 0.10;
/// Sidebar, bottom panel, terminal dock, and Zen mode transitions.
pub const DRAWER_SECS: f32 = 0.18;
/// Modal sheets (settings, dialogs, command palette, project search, updater).
pub const MODAL_SECS: f32 = 0.16;
/// Active tab / navigation pill and list selection bar glides.
pub const INDICATOR_SECS: f32 = 0.14;
/// Toast entrance glide duration.
pub const TOAST_IN_SECS: f32 = 0.18;

/// Decelerating cubic curve (`1 - (1 - t)^3`) — crisp native entrance/glide feel.
#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv
}

/// Sharper decelerating quartic curve (`1 - (1 - t)^4`) for menus and popovers.
#[inline]
pub fn ease_out_quart(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv * inv
}

/// Smooth S-curve (`3t^2 - 2t^3` / cubic in-out) for symmetric transitions.
#[inline]
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let p = -2.0 * t + 2.0;
        1.0 - p * p * p / 2.0
    }
}

/// Linearly interpolate between `a` and `b`.
#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// Globally scoped deterministic animation identifier from any hashable key.
#[inline]
pub fn id(key: impl std::hash::Hash + std::fmt::Debug) -> Id {
    Id::NULL.with(key)
}

/// Smooth boolean transition in `[0.0, 1.0]`. First-seen state settles immediately.
#[inline]
pub fn anim_bool(ctx: &Context, id: Id, target: bool, duration_secs: f32) -> f32 {
    ctx.animate_bool_with_time(id, target, duration_secs)
}

/// Smooth scalar transition toward `target`. First-seen value settles immediately.
#[inline]
pub fn anim_value(ctx: &Context, id: Id, target: f32, duration_secs: f32) -> f32 {
    ctx.animate_value_with_time(id, target, duration_secs)
}

/// Scale `color`'s alpha by `factor` in `[0.0, 1.0]`.
#[inline]
pub fn with_alpha(color: Color32, factor: f32) -> Color32 {
    color.gamma_multiply(factor.clamp(0.0, 1.0))
}

/// Scale `rect` uniformly around `origin` (for subtle modal/popover entrance settle).
#[inline]
pub fn scale_rect_around(rect: Rect, origin: Pos2, scale: f32) -> Rect {
    let min = origin + (rect.min - origin) * scale;
    let max = origin + (rect.max - origin) * scale;
    Rect::from_min_max(min, max)
}

/// Translate `rect` by `delta`.
#[inline]
pub fn slide_rect(rect: Rect, delta: Vec2) -> Rect {
    rect.translate(delta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_curves_preserve_endpoints_and_monotonicity() {
        for curve in [ease_out_cubic, ease_out_quart, ease_in_out_cubic] {
            assert_eq!(curve(-0.5), 0.0);
            assert_eq!(curve(0.0), 0.0);
            assert_eq!(curve(1.0), 1.0);
            assert_eq!(curve(1.5), 1.0);
            let mut prev = 0.0;
            for step in 1..=20 {
                let v = curve(step as f32 / 20.0);
                assert!(v >= prev && v <= 1.0, "non-monotonic value {v} < {prev}");
                prev = v;
            }
        }
        assert!(ease_out_quart(0.25) > ease_out_cubic(0.25));
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn rect_transforms_preserve_anchor_and_size_relationships() {
        let rect = Rect::from_min_size(Pos2::new(100.0, 200.0), Vec2::new(300.0, 160.0));
        let scaled = scale_rect_around(rect, rect.center(), 0.95);
        assert!((scaled.center().x - rect.center().x).abs() < 1e-4);
        assert!((scaled.center().y - rect.center().y).abs() < 1e-4);
        assert!((scaled.width() - 285.0).abs() < 1e-4);

        let moved = slide_rect(rect, Vec2::new(12.0, -8.0));
        assert_eq!(moved.min, Pos2::new(112.0, 192.0));
        assert_eq!(moved.size(), rect.size());
    }
}
