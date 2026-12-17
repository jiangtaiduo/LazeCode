use egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::icons::{paint as paint_icon, Icon};
use crate::theme::Theme;

/// Draw text clipped to `rect`, adding an ellipsis when it doesn't fit.
pub fn text_clipped(
    painter: &Painter,
    rect: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    align: Align2,
) {
    if text.is_empty() || rect.width() <= 1.0 {
        return;
    }
    let galley = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
    if galley.size().x <= rect.width() {
        painter.galley(
            align.align_size_within_rect(galley.size(), rect).min,
            galley,
            color,
        );
        return;
    }
    let ellipsis = painter.layout_no_wrap("…".to_owned(), font.clone(), color);
    let available = (rect.width() - ellipsis.size().x).max(1.0);
    let mut fitted = String::new();
    let mut width = 0.0;
    for ch in text.chars() {
        let next = painter.layout_no_wrap(ch.to_string(), font.clone(), color);
        if width + next.size().x > available {
            break;
        }
        width += next.size().x;
        fitted.push(ch);
    }
    fitted.push('…');
    let galley = painter.layout_no_wrap(fitted, font, color);
    painter.galley(
        align.align_size_within_rect(galley.size(), rect).min,
        galley,
        color,
    );
}

/// Maximum characters shown in a tab label; longer labels end with an ellipsis.
pub const TAB_LABEL_MAX_CHARS: usize = 15;

/// Fit a tab title into the shared label budget (15 characters), appending `…`.
pub fn tab_label(text: &str) -> String {
    if text.chars().count() <= TAB_LABEL_MAX_CHARS {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(TAB_LABEL_MAX_CHARS).collect();
    out.push('…');
    out
}

pub fn label(painter: &Painter, pos: Pos2, text: &str, size: f32, color: Color32) {
    painter.text(
        pos,
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(size),
        color,
    );
}

pub fn mono(painter: &Painter, pos: Pos2, text: &str, size: f32, color: Color32) {
    painter.text(
        pos,
        Align2::LEFT_CENTER,
        text,
        FontId::monospace(size),
        color,
    );
}

pub fn text_width(painter: &Painter, text: &str, font: FontId) -> f32 {
    painter
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
        .size()
        .x
}

pub fn mono_char_width(ctx: &egui::Context, size: f32) -> f32 {
    char_width(ctx, FontId::monospace(size))
}

/// Advance width of one cell for an arbitrary measured font.
pub fn char_width(ctx: &egui::Context, font: FontId) -> f32 {
    ctx.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap("M".to_owned(), font, Color32::WHITE)
            .size()
            .x
    })
}

/// Thin keyboard hint, matching the design's `.kbd`.
pub fn kbd(painter: &Painter, rect: Rect, label: &str, theme: &Theme) {
    let p = theme.palette;
    let r = theme.style.control_radius.min(5);
    painter.rect_filled(rect, egui::CornerRadius::same(r), p.surface_sunken);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );
    text_clipped(
        painter,
        rect.shrink2(Vec2::new(3.0, 0.0)),
        label,
        FontId::monospace(11.0),
        p.text2,
        Align2::CENTER_CENTER,
    );
}

/// Draw a floating card / island container backdrop with scheme-appropriate corner
/// radius and optional outer focus halo. Borders & rim highlights are completed in
/// `paint_island_border_overlay` after child panels paint so corner AA never doubles.
pub fn paint_island_frame(
    painter: &Painter,
    rect: Rect,
    fill: Color32,
    focused: bool,
    theme: &Theme,
) {
    let p = theme.palette;
    let r = theme.style.island_radius;
    if r == 0 {
        painter.rect_filled(rect, 0.0, fill);
        return;
    }
    if focused && theme.style.focus_halo {
        painter.rect_stroke(
            rect.expand(1.5),
            egui::CornerRadius::same(r.saturating_add(2)),
            Stroke::new(3.0, p.focus_glow),
            StrokeKind::Inside,
        );
    }
    // Inset fill slightly under the 1px inside border so outer fill AA never
    // bleeds outside the crisp corner stroke.
    let inner_r = (r as f32 - 0.5).max(0.0).round() as u8;
    painter.rect_filled(
        rect.shrink(0.5),
        egui::CornerRadius::same(inner_r),
        fill,
    );
}

/// Fill a rectangular slice (`fill`) inside an island top header (`bounds`) with
/// top corners clipped to `top_radius`, preventing edge tabs or scrolled partial
/// tabs from protruding out of rounded left/right island corners.
pub fn paint_island_top_clipped_rect(
    painter: &Painter,
    fill: Rect,
    bounds: Rect,
    top_radius: u8,
    color: Color32,
) {
    let clipped = fill.intersect(bounds);
    if !clipped.is_positive() {
        return;
    }
    let rad = top_radius as f32;
    if rad <= 0.5
        || (clipped.left() >= bounds.left() + rad - 0.05
            && clipped.right() <= bounds.right() - rad + 0.05)
    {
        painter.rect_filled(clipped, egui::CornerRadius::ZERO, color);
        return;
    }
    let top_y_at = |x: f32| -> f32 {
        let mut y = bounds.top();
        if x < bounds.left() + rad {
            let dx = (bounds.left() + rad) - x;
            let dy = (rad * rad - dx * dx).max(0.0).sqrt();
            y = y.max(bounds.top() + rad - dy);
        }
        if x > bounds.right() - rad {
            let dx = x - (bounds.right() - rad);
            let dy = (rad * rad - dx * dx).max(0.0).sqrt();
            y = y.max(bounds.top() + rad - dy);
        }
        y.clamp(clipped.top(), clipped.bottom())
    };
    const ARC_STEPS: usize = 7;
    let mut xs = Vec::with_capacity(ARC_STEPS * 2 + 2);
    xs.push(clipped.left());
    if clipped.left() < bounds.left() + rad {
        let x0 = clipped.left();
        let x1 = clipped.right().min(bounds.left() + rad);
        for i in 1..=ARC_STEPS {
            xs.push(x0 + (x1 - x0) * (i as f32 / ARC_STEPS as f32));
        }
    }
    if clipped.right() > bounds.right() - rad {
        let x0 = clipped.left().max(bounds.right() - rad);
        let x1 = clipped.right();
        if x0 > *xs.last().unwrap_or(&clipped.left()) + 0.05 {
            xs.push(x0);
        }
        for i in 1..=ARC_STEPS {
            xs.push(x0 + (x1 - x0) * (i as f32 / ARC_STEPS as f32));
        }
    } else if (clipped.right() - *xs.last().unwrap_or(&clipped.left())).abs() > 0.05 {
        xs.push(clipped.right());
    }
    let mut pts = Vec::with_capacity(xs.len() + 2);
    for x in xs {
        let y = top_y_at(x);
        if pts
            .last()
            .is_none_or(|p: &Pos2| (p.x - x).abs() > 0.01 || (p.y - y).abs() > 0.01)
        {
            pts.push(Pos2::new(x, y));
        }
    }
    pts.push(Pos2::new(clipped.right(), clipped.bottom()));
    pts.push(Pos2::new(clipped.left(), clipped.bottom()));
    if pts.len() >= 3 {
        painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    }
}

/// Smoothly animate a boolean state for subtle UI micro-transitions (hover/active)
/// without breaking idle zero-repaint discipline.
pub fn hover_t(ui: &Ui, id: egui::Id, active: bool) -> f32 {
    crate::motion::anim_bool(ui.ctx(), id, active, crate::motion::MICRO_SECS)
}

/// A small dot whose glow conveys "process running".
pub fn live_dot(painter: &Painter, center: Pos2, on: bool, color: Color32) {
    if on {
        painter.circle_filled(center, 4.5, color.gamma_multiply(0.16));
        painter.circle_filled(center, 2.6, color);
    } else {
        painter.circle_filled(center, 2.4, color);
    }
}

/// Outer corner radius for a selected row inside a vertically stacked list or
/// tree (PyCharm style): adjacent selected rows share flat seams so each
/// contiguous run forms one continuous rounded block.
pub fn contiguous_row_radius(selected: &[bool], index: usize, radius: u8) -> egui::CornerRadius {
    let prev = index > 0 && selected.get(index - 1).copied().unwrap_or(false);
    let next = selected.get(index + 1).copied().unwrap_or(false);
    match (prev, next) {
        (true, true) => egui::CornerRadius::ZERO,
        (false, true) => egui::CornerRadius {
            nw: radius,
            ne: radius,
            sw: 0,
            se: 0,
        },
        (true, false) => egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: radius,
            se: radius,
        },
        (false, false) => egui::CornerRadius::same(radius),
    }
}

pub fn hover_rect(ui: &Ui, rect: Rect, theme: &Theme) -> Response {
    let response = ui.interact(
        rect,
        ui.scope_id()
            .with(("hover", rect.min.x as i32, rect.min.y as i32)),
        Sense::hover(),
    );
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(5), theme.palette.hover);
    }
    response
}

pub fn row_response(
    ui: &mut Ui,
    rect: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    selected: bool,
    theme: &Theme,
) -> Response {
    let scope_id = ui.scope_id().with(id);
    let response = ui.interact(rect, scope_id, Sense::click());
    let p = theme.palette;
    let r = theme.style.control_radius.min(6);
    if selected {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(r), p.active);
    } else {
        let t = hover_t(ui, scope_id.with("hov"), response.hovered());
        if t > 0.01 {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(r), p.hover.gamma_multiply(t));
        }
    }
    response
}

/// Custom checkbox used by the commit dock and settings.
pub fn checkbox(ui: &mut Ui, rect: Rect, checked: bool, theme: &Theme) -> Response {
    let id = ui
        .scope_id()
        .with(("chk", rect.min.x as i32, rect.min.y as i32));
    let response = ui.interact(rect, id, Sense::click());
    let p = theme.palette;
    let check_t = crate::motion::ease_out_cubic(crate::motion::anim_bool(
        ui.ctx(),
        id.with("on"),
        checked,
        crate::motion::MICRO_SECS,
    ));
    let hov_t = hover_t(ui, id.with("hov"), response.hovered());
    let box_rect = Rect::from_center_size(rect.center(), Vec2::splat(14.0));
    let fill = mix_color(p.panel2, p.accent, check_t);
    let border = mix_color(mix_color(p.border, p.border_strong, hov_t), p.accent, check_t);
    ui.painter()
        .rect_filled(box_rect, egui::CornerRadius::same(4), fill);
    if check_t < 0.99 {
        ui.painter().rect_stroke(
            box_rect,
            egui::CornerRadius::same(4),
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
    }
    if check_t > 0.02 {
        let icon_rect = crate::motion::scale_rect_around(
            box_rect.shrink(2.0),
            box_rect.center(),
            crate::motion::lerp(0.75, 1.0, check_t),
        );
        paint_icon(
            ui.painter(),
            icon_rect,
            Icon::Check,
            crate::motion::with_alpha(p.accent_on_fill, check_t),
        );
    }
    response
}

/// 组头三态勾选框状态：全勾 / 全不勾 / 半选（组内勾选不一致）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriState {
    Checked,
    Unchecked,
    Partial,
}

/// Tri-state checkbox for changelist group headers. 半选态画一条短横线
/// （JetBrains 惯例），点击行为由调用方决定（有未勾项→全勾，否则全不勾）。
pub fn checkbox_tri(ui: &mut Ui, rect: Rect, state: TriState, theme: &Theme) -> Response {
    let id = ui
        .scope_id()
        .with(("chktri", rect.min.x as i32, rect.min.y as i32));
    let response = ui.interact(rect, id, Sense::click());
    let p = theme.palette;
    let active = state != TriState::Unchecked;
    let fill_t = crate::motion::ease_out_cubic(crate::motion::anim_bool(
        ui.ctx(),
        id.with("on"),
        active,
        crate::motion::MICRO_SECS,
    ));
    let hov_t = hover_t(ui, id.with("hov"), response.hovered());
    let box_rect = Rect::from_center_size(rect.center(), Vec2::splat(14.0));
    let fill = mix_color(p.panel2, p.accent, fill_t);
    let border = mix_color(mix_color(p.border, p.border_strong, hov_t), p.accent, fill_t);
    ui.painter()
        .rect_filled(box_rect, egui::CornerRadius::same(4), fill);
    if fill_t < 0.99 {
        ui.painter().rect_stroke(
            box_rect,
            egui::CornerRadius::same(4),
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
    }
    if fill_t > 0.02 {
        let fg = crate::motion::with_alpha(p.accent_on_fill, fill_t);
        match state {
            TriState::Checked => {
                let icon_rect = crate::motion::scale_rect_around(
                    box_rect.shrink(2.0),
                    box_rect.center(),
                    crate::motion::lerp(0.75, 1.0, fill_t),
                );
                paint_icon(ui.painter(), icon_rect, Icon::Check, fg);
            }
            TriState::Partial | TriState::Unchecked => {
                let half_w = crate::motion::lerp(1.5, box_rect.width() * 0.5 - 3.5, fill_t);
                let bar = Rect::from_center_size(box_rect.center(), Vec2::new(half_w * 2.0, 2.0));
                ui.painter().rect_filled(bar, egui::CornerRadius::same(1), fg);
            }
        }
    }
    response
}

/// A filled primary button (Commit, Open project).
pub fn primary_button(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    icon: Option<Icon>,
    enabled: bool,
    theme: &Theme,
) -> Response {
    let p = theme.palette;
    let r = theme.style.control_radius;
    let id = ui
        .scope_id()
        .with(("primary", rect.min.x as i32, rect.min.y as i32, label));
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hov_t = hover_t(ui, id.with("hov"), enabled && response.hovered());
    let pressed = enabled && response.is_pointer_button_down_on();
    let fill = if !enabled {
        p.surface_card
    } else if pressed {
        p.accent_press
    } else {
        mix_color(p.accent, p.accent_hover, hov_t)
    };
    let text_color = if enabled { p.accent_on_fill } else { p.text3 };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(r), fill);
    if !enabled {
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(r),
            Stroke::new(1.0, p.border),
            StrokeKind::Inside,
        );
    } else {
        ui.painter().hline(
            (rect.left() + r as f32 * 0.5)..=(rect.right() - r as f32 * 0.5),
            rect.top() + 0.8,
            Stroke::new(1.0, p.rim_highlight),
        );
    }
    let mut text_rect = rect;
    if let Some(icon) = icon {
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 14.0, rect.center().y),
            Vec2::splat(14.0),
        );
        paint_icon(ui.painter(), icon_rect, icon, text_color);
        text_rect.min.x += 24.0;
    }
    text_clipped(
        ui.painter(),
        text_rect,
        label,
        FontId::proportional(13.0),
        text_color,
        Align2::CENTER_CENTER,
    );
    response
}

/// A translucent secondary button.
pub fn secondary_button(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    icon: Option<Icon>,
    theme: &Theme,
) -> Response {
    let p = theme.palette;
    let r = theme.style.control_radius;
    let id = ui
        .scope_id()
        .with(("secondary", rect.min.x as i32, rect.min.y as i32, label));
    let response = ui.interact(rect, id, Sense::click());
    let t = hover_t(ui, id.with("hov"), response.hovered());
    let base_fill = if theme.dark {
        Color32::TRANSPARENT
    } else {
        p.surface_card
    };
    let hover_fill = if theme.dark { p.hover } else { p.elev };
    let fill = mix_color(base_fill, hover_fill, t);
    let border = mix_color(p.border, p.border_strong, t);
    let fg = mix_color(p.text2, p.text, t);
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(r), fill);
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    if !theme.dark && rect.width() > r as f32 * 2.0 {
        ui.painter().hline(
            (rect.left() + r as f32 * 0.5)..=(rect.right() - r as f32 * 0.5),
            rect.top() + 0.8,
            Stroke::new(1.0, p.rim_highlight),
        );
    }
    let mut text_rect = rect;
    if let Some(icon) = icon {
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 14.0, rect.center().y),
            Vec2::splat(13.0),
        );
        paint_icon(ui.painter(), icon_rect, icon, fg);
        text_rect.min.x += 22.0;
    }
    text_clipped(
        ui.painter(),
        text_rect,
        label,
        FontId::proportional(12.5),
        fg,
        Align2::CENTER_CENTER,
    );
    response
}

/// `secondary_button` 的可禁用版本（Shelve 等需要空态禁用的按钮）。
pub fn secondary_button_enabled(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    icon: Option<Icon>,
    enabled: bool,
    theme: &Theme,
) -> Response {
    let p = theme.palette;
    let r = theme.style.control_radius;
    let id = ui
        .scope_id()
        .with(("secondarye", rect.min.x as i32, rect.min.y as i32, label));
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let t = hover_t(ui, id.with("hov"), enabled && response.hovered());
    let base_fill = if enabled && !theme.dark {
        p.surface_card
    } else {
        Color32::TRANSPARENT
    };
    let hover_fill = if theme.dark { p.hover } else { p.elev };
    let fill = mix_color(base_fill, hover_fill, t);
    let border = if enabled {
        mix_color(p.border, p.border_strong, t)
    } else {
        p.border_soft
    };
    let fg = if enabled {
        mix_color(p.text2, p.text, t)
    } else {
        p.text3
    };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(r), fill);
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let mut text_rect = rect;
    if let Some(icon) = icon {
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 14.0, rect.center().y),
            Vec2::splat(13.0),
        );
        paint_icon(ui.painter(), icon_rect, icon, fg);
        text_rect.min.x += 22.0;
    }
    text_clipped(
        ui.painter(),
        text_rect,
        label,
        FontId::proportional(12.5),
        fg,
        Align2::CENTER_CENTER,
    );
    response
}

/// Icon-only chrome button.
pub fn icon_button(ui: &mut Ui, rect: Rect, icon: Icon, active: bool, theme: &Theme) -> Response {
    icon_button_enabled(ui, rect, icon, active, true, theme)
}

/// Icon-only chrome button with explicit enabled/disabled state.
pub fn icon_button_enabled(
    ui: &mut Ui,
    rect: Rect,
    icon: Icon,
    active: bool,
    enabled: bool,
    theme: &Theme,
) -> Response {
    let p = theme.palette;
    let r = theme.style.control_radius;
    let id = ui
        .scope_id()
        .with(("icon", rect.min.x as i32, rect.min.y as i32, icon as u8));
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let t = hover_t(ui, id.with("hov"), enabled && response.hovered());
    let active_t = hover_t(ui, id.with("act"), enabled && active);
    let active_fill = if theme.style.duotone_icons {
        p.accent_soft
    } else {
        p.active
    };
    if enabled && active_t > 0.01 {
        let fill = mix_color(p.hover.gamma_multiply(t), active_fill, active_t);
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(r), fill);
        if theme.style.focus_halo && active_t > 0.2 {
            ui.painter().rect_stroke(
                rect,
                egui::CornerRadius::same(r),
                Stroke::new(1.0, p.accent_line.gamma_multiply(0.45 * active_t)),
                StrokeKind::Inside,
            );
        }
    } else if enabled && t > 0.01 {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(r), p.hover.gamma_multiply(t));
    }
    let color = if !enabled {
        p.text3.gamma_multiply(0.45)
    } else {
        let active_fg = if theme.style.duotone_icons {
            p.accent
        } else {
            p.text
        };
        let rest_or_hov = mix_color(p.text2, p.text, t);
        mix_color(rest_or_hov, active_fg, active_t)
    };
    let icon_rect =
        Rect::from_center_size(rect.center(), Vec2::splat(14.0_f32.min(rect.width() - 4.0)));
    paint_icon(ui.painter(), icon_rect, icon, color);
    response
}

/// True while the pointer hovers a row or any child control embedded inside
/// `rect` on the same layer, preventing nested controls from stealing row hover
/// and flickering hover-only row actions.
pub fn row_hovered(ui: &Ui, rect: Rect, response: &Response) -> bool {
    response.hovered() || (ui.rect_contains_pointer(rect) && ui.ctx().dragged_id().is_none())
}

/// Draw a vertical scrollbar for custom scrolling surfaces and handle dragging.
pub fn scrollbar(
    ui: &mut Ui,
    track: Rect,
    content_height: f32,
    viewport_height: f32,
    offset: &mut f32,
    theme: &Theme,
) -> bool {
    let p = theme.palette;
    if content_height <= viewport_height + 0.5 {
        return false;
    }
    let max_offset = (content_height - viewport_height).max(1.0);
    // A surface can be squeezed below the minimum thumb height while the
    // window is resized (the terminal dock can leave the editor a sliver).
    // `clamp(24.0, track.height())` then panics with min > max — inside the
    // AppKit event callback that panic cannot unwind and aborts the app.
    let track_h = track.height().max(0.0);
    let thumb_height =
        (viewport_height / content_height * track_h).clamp(24.0_f32.min(track_h), track_h);
    let travel = (track_h - thumb_height).max(0.0);
    let t = ((*offset) / max_offset).clamp(0.0, 1.0);
    let thumb = Rect::from_min_size(
        Pos2::new(track.min.x + 2.0, track.min.y + travel * t),
        Vec2::new((track.width() - 4.0).max(4.0), thumb_height),
    );
    let scroll_id = ui
        .scope_id()
        .with(("scrollbar", track.min.x as i32, track.min.y as i32));
    let response = ui.interact(thumb, scroll_id, Sense::drag());
    let dragging = response.dragged_by(egui::PointerButton::Primary);
    let hov_t = hover_t(ui, scroll_id.with("hov"), response.hovered() || dragging);
    let color = mix_color(p.scrollbar, p.scrollbar_hover, hov_t);
    let inset = crate::motion::lerp(1.5, 0.25, hov_t);
    let draw_thumb = Rect::from_min_max(
        Pos2::new((thumb.left() + inset).min(thumb.right() - 3.5), thumb.top()),
        thumb.max,
    );
    ui.painter()
        .rect_filled(draw_thumb, egui::CornerRadius::same(4), color);
    if dragging && travel > 0.0 {
        let delta = response.drag_delta().y;
        *offset = (*offset + delta / travel * max_offset).clamp(0.0, max_offset);
        delta.abs() > 0.0
    } else {
        false
    }
}

/// A section heading inside popovers and dialogs.
pub fn section_label(painter: &Painter, pos: Pos2, text: &str, theme: &Theme) {
    painter.text(
        pos,
        Align2::LEFT_CENTER,
        text.to_uppercase(),
        FontId::proportional(crate::theme::MICRO),
        theme.palette.text3,
    );
}

/// Draw an input field backdrop with scheme corner radius, sunken surface, and
/// animated focus border interpolation (`focus_t` in `[0.0, 1.0]`).
pub fn input_frame_t(painter: &Painter, rect: Rect, focus_t: f32, theme: &Theme) {
    let p = theme.palette;
    let r = theme.style.control_radius.min(6);
    let focus_t = focus_t.clamp(0.0, 1.0);
    if focus_t > 0.02 {
        painter.rect_stroke(
            rect.expand(1.5),
            egui::CornerRadius::same(r + 2),
            Stroke::new(2.0, p.focus_glow.gamma_multiply(focus_t)),
            StrokeKind::Inside,
        );
    }
    painter.rect_filled(rect, egui::CornerRadius::same(r), p.surface_sunken);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, mix_color(p.border, p.accent_line, focus_t)),
        StrokeKind::Inside,
    );
}

/// Draw an input field backdrop with scheme corner radius, sunken surface, and
/// optional active focus border.
pub fn input_frame(painter: &Painter, rect: Rect, focused: bool, theme: &Theme) {
    input_frame_t(painter, rect, if focused { 1.0 } else { 0.0 }, theme);
}

/// Derive a legible `(badge_fill, badge_ink)` pair from a project's pastel
/// identity tone so initials and icons stay crisp on both dark and light chrome.
pub fn project_badge_colors(tone: Color32, theme: &Theme) -> (Color32, Color32) {
    if theme.dark {
        (tone.gamma_multiply(0.18), tone)
    } else {
        let fg = Color32::from_rgb(
            (tone.r() as f32 * 0.50).round() as u8,
            (tone.g() as f32 * 0.50).round() as u8,
            (tone.b() as f32 * 0.52).round() as u8,
        );
        (tone.gamma_multiply(0.22), fg)
    }
}

/// Linearly interpolate two colors in gamma space (`t` clamped to `[0, 1]`).
/// `Color32` stores premultiplied channels, so interpolate the stored values
/// directly; passing them through `from_rgba_unmultiplied` would multiply the
/// alpha in a second time and darken translucent colors.
pub fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

fn rgb_hue_chroma(color: Color32) -> (f32, u8) {
    let r = color.r();
    let g = color.g();
    let b = color.b();
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let chroma = max.saturating_sub(min);
    if chroma == 0 {
        return (0.0, 0);
    }
    let d = chroma as f32;
    let hue = if max == r {
        60.0 * (((g as f32 - b as f32) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b as f32 - r as f32) / d + 2.0)
    } else {
        60.0 * ((r as f32 - g as f32) / d + 4.0)
    };
    (hue, chroma)
}

/// Accent color for active PTY streaming indicators across the rail and console
/// sidebar. Falls back to `p.amber` when the active theme's `p.accent` sits in
/// the same green hue band as `p.running`, preserving visual separation between
/// "live output" and "steady foreground process".
pub fn output_stream_color(p: &crate::theme::Palette) -> Color32 {
    let (h_a, c_a) = rgb_hue_chroma(p.accent);
    let (h_r, c_r) = rgb_hue_chroma(p.running);
    if c_a >= 20 && c_r >= 20 {
        let diff = (h_a - h_r).abs();
        let angular = diff.min(360.0 - diff);
        if angular < 48.0 {
            return p.amber;
        }
    }
    p.accent
}

/// Rotating arc indicating active terminal output; repaints at 30 fps.
pub fn paint_output_spinner(ui: &Ui, center: Pos2, radius: f32, color: Color32) {
    let time = ui.ctx().input(|input| input.time) as f32;
    let start = (time * 1.8).rem_euclid(std::f32::consts::TAU);
    let sweep = std::f32::consts::TAU * 0.72;
    let steps = 20;
    let points: Vec<Pos2> = (0..=steps)
        .map(|step| {
            let angle = start + sweep * step as f32 / steps as f32;
            center + Vec2::new(angle.cos() * radius, angle.sin() * radius)
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(1.8, color)));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
}

/// Terminal/console label: custom or explicitly named sessions keep their
/// title while running; un-renamed shells display the foreground command.
pub fn console_display_label(title: &str, command_label: &str, commands: &[String]) -> String {
    if title != command_label || commands.is_empty() {
        return title.to_owned();
    }
    commands.join(" ")
}

/// Compact elapsed duration label shared by the console sidebar, project tooltips
/// and rail context menu.
pub fn format_elapsed(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {:02}m", seconds / 3600, (seconds % 3600) / 60)
    }
}

/// Pick white or dark ink with crisp legibility over an arbitrary saturated fill.
pub fn contrast_ink_on(fill: Color32) -> Color32 {
    let luma = 0.2126 * fill.r() as f32 + 0.7152 * fill.g() as f32 + 0.0722 * fill.b() as f32;
    if luma > 156.0 {
        Color32::from_rgb(0x11, 0x14, 0x1a)
    } else {
        Color32::WHITE
    }
}

pub(crate) const CURSOR_BLINK_HALF_PERIOD_SECS: f64 = 0.53;

/// True when the active root viewport holds OS focus (`ViewportInfo` + `InputState`).
pub(crate) fn window_focused(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().focused.unwrap_or(true) && i.focused)
}

/// Compute `(visible, delay_until_next_edge)` for a cursor that stays solid
/// during `0..0.53s` after activity and then alternates cleanly every `0.53s`
/// without phase drift or beating.
pub(crate) fn cursor_blink_state(age_secs: f64) -> (bool, std::time::Duration) {
    let age = age_secs.max(0.0);
    let step = (age / CURSOR_BLINK_HALF_PERIOD_SECS).floor() as u64;
    let visible = step.is_multiple_of(2);
    let next_edge = (step + 1) as f64 * CURSOR_BLINK_HALF_PERIOD_SECS;
    let remaining = (next_edge - age).max(0.004);
    let delay = std::time::Duration::from_secs_f64(remaining) + std::time::Duration::from_millis(2);
    (visible, delay)
}

/// Update horizontal tab-strip drag reordering and draw the insertion indicator.
/// Returns `(completed_reorder: Option<(tab_id, target_slot)>, is_actively_dragging)`.
pub(crate) fn finish_or_paint_tab_drag(
    ui: &mut Ui,
    drag: &mut Option<crate::runtime::TabDragState>,
    tab_rects: &[(u64, Rect)],
    clip_y: std::ops::RangeInclusive<f32>,
    accent: Color32,
) -> (Option<(u64, usize)>, bool) {
    let Some(mut state) = *drag else {
        return (None, false);
    };
    let Some((from_idx, &(_, dragged_rect))) = tab_rects
        .iter()
        .enumerate()
        .find(|(_, (id, _))| *id == state.tab_id)
    else {
        *drag = None;
        return (None, false);
    };
    let pointer_pos = ui
        .input(|i| i.pointer.latest_pos())
        .unwrap_or(state.start_pos);
    let primary_down = ui.input(|i| i.pointer.primary_down());
    if !state.active && (pointer_pos.x - state.start_pos.x).abs() >= 5.0 {
        state.active = true;
    }
    if !primary_down {
        let was_active = state.active;
        let result = if was_active {
            let (slot, _) = tab_drop_slot(tab_rects, pointer_pos.x);
            Some((state.tab_id, slot))
        } else {
            None
        };
        *drag = None;
        return (result, was_active);
    }
    *drag = Some(state);
    if !state.active {
        return (None, false);
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    let (slot, line_x) = tab_drop_slot(tab_rects, pointer_pos.x);
    ui.painter().rect_stroke(
        dragged_rect.shrink(1.0),
        egui::CornerRadius::same(4),
        Stroke::new(1.0, accent.gamma_multiply(0.55)),
        StrokeKind::Inside,
    );
    if slot != from_idx && slot != from_idx + 1 {
        ui.painter().vline(line_x, clip_y, Stroke::new(2.0, accent));
    }
    (None, true)
}

fn tab_drop_slot(tab_rects: &[(u64, Rect)], pointer_x: f32) -> (usize, f32) {
    for (idx, (_, rect)) in tab_rects.iter().enumerate() {
        if pointer_x < rect.center().x {
            return (idx, rect.left());
        }
    }
    let end_x = tab_rects.last().map_or(pointer_x, |(_, r)| r.right());
    (tab_rects.len(), end_x)
}

#[cfg(test)]
mod widget_tests {
    use super::*;

    #[test]
    fn tab_labels_stop_at_fifteen_chars() {
        assert_eq!(tab_label("short"), "short");
        let fifteen = "一二三四五六七八九十一二三四五";
        assert_eq!(tab_label(fifteen), fifteen);
        assert_eq!(
            tab_label("一二三四五六七八九十一二三四五六"),
            "一二三四五六七八九十一二三四五…"
        );
        assert_eq!(tab_label("abcdefghijklmnop"), "abcdefghijklmno…");
    }

    #[test]
    fn cursor_blink_state_alternates_cleanly_at_half_period() {
        let (vis0, delay0) = cursor_blink_state(0.0);
        assert!(vis0);
        assert_eq!(delay0.as_millis(), 532);

        let (vis_mid, _) = cursor_blink_state(0.25);
        assert!(vis_mid);

        let (vis_off, delay_off) = cursor_blink_state(0.535);
        assert!(!vis_off);
        assert!(delay_off.as_millis() >= 525 && delay_off.as_millis() <= 532);

        let (vis_on2, _) = cursor_blink_state(1.065);
        assert!(vis_on2);
    }

    #[test]
    fn mix_color_preserves_premultiplied_alpha_channels() {
        // `white @ 20` is stored premultiplied as [20, 20, 20, 20].
        let white20 = Color32::from_rgba_unmultiplied(255, 255, 255, 20);
        assert_eq!(mix_color(Color32::TRANSPARENT, white20, 1.0), white20);
        assert_eq!(mix_color(white20, white20, 0.0), white20);

        // Translucent midpoints must keep their alpha-composited brightness
        // instead of being dark-premultiplied a second time.
        let surface = Color32::from_rgb(240, 240, 240);
        let black15 = Color32::from_rgba_unmultiplied(0, 0, 0, 15);
        let mid = mix_color(surface, black15, 0.5);
        assert_eq!(mid.a(), 135);
        assert!(mid.r() >= 110, "translucent midpoint too dark: {mid:?}");
    }

    #[test]
    fn island_top_clipped_rect_respects_left_and_right_corner_arcs() {
        let ctx = egui::Context::default();
        let bounds = Rect::from_min_max(Pos2::new(100.0, 40.0), Pos2::new(400.0, 72.0));
        let top_radius: u8 = 7;
        let rad = f32::from(top_radius);
        let marker = Color32::from_rgb(0x42, 0x87, 0xf5);

        let collect_points = |fill: Rect| -> Vec<Pos2> {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 200.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                paint_island_top_clipped_rect(ui.painter(), fill, bounds, top_radius, marker);
            });
            out.textures_delta.clear();
            for clipped in out.shapes {
                match clipped.shape {
                    egui::Shape::Path(path) if path.fill == marker => return path.points,
                    egui::Shape::Rect(rect) if rect.fill == marker => {
                        return vec![
                            rect.rect.left_top(),
                            rect.rect.right_top(),
                            rect.rect.right_bottom(),
                            rect.rect.left_bottom(),
                        ];
                    }
                    _ => {}
                }
            }
            panic!("expected shape painted for fill {fill:?}");
        };

        let assert_inside_top_arcs = |pts: &[Pos2], label: &str| {
            let tl_c = Pos2::new(bounds.left() + rad, bounds.top() + rad);
            let tr_c = Pos2::new(bounds.right() - rad, bounds.top() + rad);
            for p in pts {
                if p.x < tl_c.x && p.y < tl_c.y {
                    let dist = p.distance(tl_c);
                    assert!(
                        dist <= rad + 0.02,
                        "{label}: point {p:?} spilled outside TL radius {rad} (dist={dist})"
                    );
                }
                if p.x > tr_c.x && p.y < tr_c.y {
                    let dist = p.distance(tr_c);
                    assert!(
                        dist <= rad + 0.02,
                        "{label}: point {p:?} spilled outside TR radius {rad} (dist={dist})"
                    );
                }
            }
        };

        // 1. Leftmost tab intersecting the TL island arc (e.g., scrolled/Tab 0 flush left).
        let left_tab = Rect::from_min_max(Pos2::new(92.0, 40.0), Pos2::new(210.0, 72.0));
        let left_pts = collect_points(left_tab);
        assert!(left_pts.len() > 4, "left tab should curve around TL corner");
        assert_inside_top_arcs(&left_pts, "left_tab");
        assert!(
            left_pts.iter().all(|p| p.x >= bounds.left() - 0.01),
            "left tab must clamp to bounds.left()"
        );

        // 2. Scrolled rightmost tab intersecting the TR island arc.
        let right_tab = Rect::from_min_max(Pos2::new(300.0, 40.0), Pos2::new(430.0, 72.0));
        let right_pts = collect_points(right_tab);
        assert!(right_pts.len() > 4, "right tab should curve around TR corner");
        assert_inside_top_arcs(&right_pts, "right_tab");
        assert!(
            right_pts.iter().all(|p| p.x <= bounds.right() + 0.01),
            "right tab must clamp to bounds.right()"
        );

        // 3. Single wide tab touching BOTH TL and TR island arcs.
        let wide_tab = Rect::from_min_max(Pos2::new(100.0, 40.0), Pos2::new(400.0, 72.0));
        let wide_pts = collect_points(wide_tab);
        assert_inside_top_arcs(&wide_pts, "wide_tab");

        // 4. Middle tab strictly between both corner zones stays an exact 4-corner rect.
        let mid_tab = Rect::from_min_max(Pos2::new(150.0, 40.0), Pos2::new(260.0, 72.0));
        let mid_pts = collect_points(mid_tab);
        assert_eq!(mid_pts.len(), 4);
    }
}
