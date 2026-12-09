//! Project rail: narrow project switcher under the titlebar with the open
//! button, context actions, and scheme-calibrated console activity indicators.

use egui::{pos2, vec2, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use lazecode_core::{AppModel, Command, UiScheme};

use crate::icons::{paint as paint_icon, Icon};
use crate::runtime::{MenuKind, UiRuntime};
use crate::theme::Theme;
use crate::widgets::hover_t;

const TILE: f32 = 34.0;
const GAP: f32 = 7.0;
const PAD: f32 = 8.0;
const PLUS: f32 = 32.0;

pub fn draw(ui: &mut Ui, model: &mut AppModel, rt: &mut UiRuntime, theme: &Theme, rect: Rect) {
    let p = theme.palette;
    let painter = ui.painter().with_clip_rect(rect);
    let cx = rect.center().x;
    let scheme = theme.scheme;
    let tile_radius: u8 = match scheme {
        UiScheme::PrecisionCockpit => 8,
        UiScheme::CupertinoCraft => 11,
        UiScheme::FloatingBento => 10,
        UiScheme::InkSanctuary => 6,
    };

    // Footer action stays fixed while the project list can scroll.
    let plus_center = Pos2::new(cx, rect.bottom() - PAD - PLUS * 0.5);
    let plus_rect = Rect::from_center_size(plus_center, Vec2::splat(PLUS));
    let viewport = Rect::from_min_max(
        pos2(rect.left() + 2.0, rect.top() + GAP),
        pos2(rect.right() - 2.0, plus_rect.top() - GAP),
    );

    let visible: Vec<usize> = model
        .projects
        .iter()
        .enumerate()
        .filter(|(_, project)| !(project.is_single_file && project.tabs.is_empty()))
        .map(|(index, _)| index)
        .collect();
    let count = visible.len();
    let content_height = if count == 0 {
        0.0
    } else {
        count as f32 * TILE + count.saturating_sub(1) as f32 * GAP
    };
    let max_scroll = (content_height - viewport.height()).max(0.0);

    if max_scroll > 0.0
        && ui
            .ctx()
            .pointer_hover_pos()
            .is_some_and(|pos| viewport.contains(pos))
    {
        let dy = ui.ctx().input(|input| input.smooth_scroll_delta.y);
        if dy != 0.0 {
            rt.project_rail_scroll -= dy;
        }
    }
    rt.project_rail_scroll = rt.project_rail_scroll.clamp(0.0, max_scroll);
    let scroll = rt.project_rail_scroll;

    for (slot, &index) in visible.iter().enumerate() {
        let y = viewport.top() + slot as f32 * (TILE + GAP) - scroll;
        let tile = Rect::from_min_size(Pos2::new(cx - TILE * 0.5, y), Vec2::splat(TILE));
        if !tile.intersects(viewport) {
            continue;
        }
        let (tone, active, activity, initials, name, branch) = {
            let project = &model.projects[index];
            (
                Color32::from_rgb(project.tone.0, project.tone.1, project.tone.2),
                model.active_project == Some(index),
                rt.project_activity(project),
                project.initials.clone(),
                project.name.clone(),
                project.branch(),
            )
        };
        let hit = tile.intersect(viewport);
        let tile_id = ui.scope_id().with(("rail-project", index));
        let response = ui.interact(hit, tile_id, Sense::click());
        let badge_hit = badge_hit_rect(tile, &activity, active).map(|r| r.intersect(viewport));
        let badge_resp = badge_hit
            .filter(|r| r.is_positive())
            .map(|rect| ui.interact(rect, tile_id.with("badge"), Sense::click()));
        let tile_hovered = response.hovered() || badge_resp.as_ref().is_some_and(|r| r.hovered());
        let ht = hover_t(ui, tile_id.with("hov"), tile_hovered);

        let (badge_fill, badge_fg) = crate::widgets::project_badge_colors(tone, theme);
        let active_fill = if theme.dark {
            let mix = if scheme == UiScheme::InkSanctuary {
                0.24
            } else {
                0.28
            };
            crate::widgets::mix_color(p.rail, tone, mix)
        } else {
            crate::widgets::mix_color(p.rail, tone, 0.24)
        };
        let active_ink = if theme.dark {
            crate::widgets::mix_color(badge_fg, Color32::WHITE, 0.42)
        } else {
            badge_fg
        };
        if active {
            if matches!(scheme, UiScheme::CupertinoCraft | UiScheme::FloatingBento) {
                painter.rect_filled(
                    tile.expand(2.0),
                    CornerRadius::same(tile_radius.saturating_add(2)),
                    tone.gamma_multiply(0.14),
                );
            }
            painter.rect_filled(tile, CornerRadius::same(tile_radius), active_fill);
            painter.rect_stroke(
                tile,
                CornerRadius::same(tile_radius),
                Stroke::new(
                    1.2,
                    badge_fg.gamma_multiply(if theme.dark { 0.56 } else { 0.45 }),
                ),
                StrokeKind::Inside,
            );
            if matches!(scheme, UiScheme::CupertinoCraft | UiScheme::FloatingBento) {
                painter.hline(
                    (tile.left() + 6.0)..=(tile.right() - 6.0),
                    tile.top() + 1.0,
                    Stroke::new(1.0, p.rim_highlight),
                );
            }
        } else {
            let base_alpha = if scheme == UiScheme::InkSanctuary {
                if theme.dark {
                    0.12
                } else {
                    0.18
                }
            } else {
                0.15
            };
            let fill_alpha = base_alpha + ht * 0.12;
            painter.rect_filled(
                tile,
                CornerRadius::same(tile_radius),
                if ht > 0.01 || theme.dark {
                    tone.gamma_multiply(fill_alpha)
                } else {
                    badge_fill
                },
            );
            painter.rect_stroke(
                tile,
                CornerRadius::same(tile_radius),
                Stroke::new(
                    1.0,
                    badge_fg.gamma_multiply(if tile_hovered { 0.45 } else { 0.24 }),
                ),
                StrokeKind::Inside,
            );
        }
        painter.text(
            tile.center(),
            egui::Align2::CENTER_CENTER,
            &initials,
            egui::FontId::proportional(12.0),
            if active { active_ink } else { badge_fg },
        );
        paint_project_activity(ui, &painter, tile, tile_radius, active, &activity, p);
        if active {
            let bar_h = match scheme {
                UiScheme::CupertinoCraft => 18.0,
                UiScheme::FloatingBento => 14.0,
                _ => 16.0,
            };
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(rect.left() + 2.0, tile.center().y - bar_h * 0.5),
                    Vec2::new(3.0, bar_h),
                ),
                CornerRadius {
                    nw: 0,
                    ne: 2,
                    se: 2,
                    sw: 0,
                },
                p.accent,
            );
        }

        let mut tooltip = format!("{name} · {branch}");
        if !activity.active_entries.is_empty() {
            tooltip.push('\n');
            tooltip.push_str(crate::tr!(
                model,
                "Active consoles (click badge to focus):",
                "活跃终端（点击角标跳转）："
            ));
            for entry in activity.active_entries.iter().take(4) {
                let state = if entry.outputting {
                    crate::tr!(model, "Outputting", "输出中")
                } else {
                    crate::tr!(model, "Running", "运行中")
                };
                let elapsed = crate::widgets::format_elapsed(entry.elapsed_secs);
                tooltip.push_str(&format!(
                    "\n· [{state}] {} ({}) · {elapsed}",
                    entry.label, entry.worktree_name
                ));
            }
            if activity.active_entries.len() > 4 {
                tooltip.push_str(&format!("\n+{}", activity.active_entries.len() - 4));
            }
        } else if let Some(att) = activity.attention {
            tooltip.push('\n');
            tooltip.push_str(match att {
                crate::runtime::ProjectAttention::Completed => {
                    crate::tr!(model, "Background command finished", "后台终端命令已完成")
                }
                crate::runtime::ProjectAttention::Failed => crate::tr!(
                    model,
                    "Background command failed (non-zero exit)",
                    "后台终端命令异常退出"
                ),
            });
        }
        let clicked = response.clicked();
        let badge_clicked = badge_resp.as_ref().is_some_and(|r| r.clicked());
        let right_clicked = response.secondary_clicked()
            || badge_resp.as_ref().is_some_and(|r| r.secondary_clicked());
        response.on_hover_text(tooltip.clone());
        if let Some(badge_resp) = badge_resp {
            badge_resp.on_hover_text(tooltip);
        }
        if right_clicked {
            rt.open_menu(
                MenuKind::ProjectRailContext { project: index },
                Rect::from_min_size(Pos2::new(tile.right() + 6.0, tile.top()), Vec2::splat(1.0)),
                None,
            );
        } else if badge_clicked {
            if let Some(entry) = activity.active_entries.first() {
                rt.activate_terminal_pane(model, index, entry.worktree_index, entry.pane_id);
            } else {
                let fallback_pane = model.projects.get(index).and_then(|proj| {
                    let wt_idx = proj.active_worktree;
                    proj.worktrees
                        .get(wt_idx)
                        .and_then(|wt| wt.active_terminal)
                        .map(|pane_id| (wt_idx, pane_id))
                });
                if let Some((wt_idx, pane_id)) = fallback_pane {
                    rt.activate_terminal_pane(model, index, wt_idx, pane_id);
                } else {
                    rt.switch_project(model, index);
                    model.ui.terminal_visible = true;
                }
            }
        } else if clicked {
            rt.switch_project(model, index);
        }
    }

    if max_scroll > 0.0 {
        let track = Rect::from_min_size(
            pos2(rect.right() - 4.0, viewport.top()),
            vec2(2.0, viewport.height()),
        );
        // Same short-track hazard as `widgets::scrollbar`: a squeeze must
        // never invert the clamp bounds.
        let track_h = track.height().max(0.0);
        let thumb_h = (viewport.height() / content_height * track_h)
            .clamp(20.0_f32.min(track_h), track_h);
        let t = (scroll / max_scroll).clamp(0.0, 1.0);
        let thumb = Rect::from_min_size(
            pos2(track.left(), track.top() + (track_h - thumb_h) * t),
            vec2(track.width(), thumb_h),
        );
        painter.rect_filled(track, 1.0, p.border_soft);
        painter.rect_filled(thumb, 1.0, p.text3);
    }

    let plus_id = ui.scope_id().with("rail-open-project");
    let plus = ui.interact(plus_rect, plus_id, Sense::click());
    let pt = hover_t(ui, plus_id.with("hov"), plus.hovered());
    if pt > 0.01 {
        painter.rect_filled(
            plus_rect,
            CornerRadius::same(tile_radius),
            p.hover.gamma_multiply(pt),
        );
    }
    paint_icon(
        &painter,
        plus_rect.shrink(8.0),
        Icon::Plus,
        if plus.hovered() { p.text } else { p.text3 },
    );
    if plus.clicked() {
        model.queue(Command::OpenProjectDialog);
    }
    plus.on_hover_text(crate::tr!(model, "Open another project", "打开其他项目"));
}

fn badge_hit_rect(
    rect: Rect,
    activity: &crate::runtime::ProjectActivity,
    active: bool,
) -> Option<Rect> {
    if activity.busy_count >= 2 {
        let center = Pos2::new(rect.right() - 5.0, rect.bottom() - 3.5);
        Some(Rect::from_center_size(center, Vec2::new(16.0, 14.0)))
    } else if activity.busy_count == 1 || (!active && activity.attention.is_some()) {
        let center = Pos2::new(rect.right() - 3.5, rect.bottom() - 3.5);
        Some(Rect::from_center_size(center, Vec2::splat(13.0)))
    } else {
        None
    }
}

fn paint_project_activity(
    ui: &Ui,
    painter: &egui::Painter,
    rect: Rect,
    radius: u8,
    active: bool,
    activity: &crate::runtime::ProjectActivity,
    p: crate::theme::Palette,
) {
    let stream_col = crate::widgets::output_stream_color(&p);
    let outputting = activity.outputting_count > 0;

    // 1. Live streaming outer orbital ring (no solid 2px border clutter when steady).
    if outputting {
        let path_rect = rect.expand(1.2);
        let path_radius =
            (radius as f32 + 1.2).clamp(0.5, path_rect.width().min(path_rect.height()) * 0.5);
        painter.rect_stroke(
            path_rect,
            CornerRadius::same(path_radius.round().clamp(0.0, 255.0) as u8),
            Stroke::new(1.1, stream_col.gamma_multiply(0.28)),
            StrokeKind::Middle,
        );
        // Cap animation cadence at 30 fps while console actively streams.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
        let time = ui.ctx().input(|input| input.time) as f32;
        let perimeter = rounded_rect_perimeter(path_rect, path_radius);
        if perimeter > 0.0 {
            let dash_len = perimeter * 0.16;
            let start = (time / 2.2).rem_euclid(1.0) * perimeter;
            let steps = ((dash_len * 3.0).ceil() as usize).clamp(10, 96);
            let points: Vec<Pos2> = (0..=steps)
                .map(|step| {
                    let d = start + dash_len * step as f32 / steps as f32;
                    rounded_rect_point(path_rect, path_radius, d)
                })
                .collect();
            let dash = Stroke::new(1.8, stream_col);
            painter.add(egui::Shape::line(points, dash));
            painter.circle_filled(
                rounded_rect_point(path_rect, path_radius, start),
                0.9,
                stream_col,
            );
            painter.circle_filled(
                rounded_rect_point(path_rect, path_radius, start + dash_len),
                0.9,
                stream_col,
            );
        }
    }

    // 2. Bottom-right status badge: multi-console count pill, single live dot,
    // or unread background completion/failure dot.
    if activity.busy_count >= 2 {
        let count_text = activity.busy_count.min(99).to_string();
        let pill_fill = if outputting { stream_col } else { p.running };
        let font = egui::FontId::proportional(9.0);
        let text_w = painter
            .layout_no_wrap(count_text.clone(), font.clone(), Color32::WHITE)
            .size()
            .x;
        let size = Vec2::new((text_w + 6.0).max(13.0), 13.0);
        let center = Pos2::new(rect.right() - 5.0, rect.bottom() - 3.5);
        let pill = Rect::from_center_size(center, size);
        painter.rect_filled(pill.expand(1.5), CornerRadius::same(8), p.rail);
        painter.rect_filled(pill, CornerRadius::same(7), pill_fill);
        painter.text(
            pill.center(),
            egui::Align2::CENTER_CENTER,
            count_text,
            font,
            crate::widgets::contrast_ink_on(pill_fill),
        );
    } else if activity.busy_count == 1 {
        let dot_center = Pos2::new(rect.right() - 3.5, rect.bottom() - 3.5);
        let dot_col = if outputting { stream_col } else { p.running };
        painter.circle_filled(dot_center, 4.3, p.rail);
        painter.circle_filled(dot_center, 2.8, dot_col);
    } else if !active {
        if let Some(att) = activity.attention {
            let dot_center = Pos2::new(rect.right() - 3.5, rect.bottom() - 3.5);
            let dot_col = match att {
                crate::runtime::ProjectAttention::Completed => p.amber,
                crate::runtime::ProjectAttention::Failed => p.rose,
            };
            painter.circle_filled(dot_center, 4.2, p.rail);
            painter.circle_filled(dot_center, 2.6, dot_col);
        }
    }
}

fn rounded_rect_perimeter(rect: Rect, radius: f32) -> f32 {
    let r = radius.clamp(0.0, rect.width().min(rect.height()) * 0.5);
    2.0 * (rect.width() - 2.0 * r).max(0.0)
        + 2.0 * (rect.height() - 2.0 * r).max(0.0)
        + std::f32::consts::TAU * r
}

/// Point at `distance` along a clockwise rounded-rectangle outline.
fn rounded_rect_point(rect: Rect, radius: f32, distance: f32) -> Pos2 {
    use std::f32::consts::{FRAC_PI_2, PI};
    let r = radius.clamp(0.0, rect.width().min(rect.height()) * 0.5);
    let left = rect.left();
    let top = rect.top();
    let right = rect.right();
    let bottom = rect.bottom();
    let straight_w = (rect.width() - 2.0 * r).max(0.0);
    let straight_h = (rect.height() - 2.0 * r).max(0.0);
    let arc = FRAC_PI_2 * r;
    let perimeter = rounded_rect_perimeter(rect, r);
    let mut d = distance.rem_euclid(perimeter);

    if d <= straight_w {
        return Pos2::new(left + r + d, top);
    }
    d -= straight_w;

    if d <= arc {
        let angle = -FRAC_PI_2 + if r > 0.0 { d / r } else { 0.0 };
        return Pos2::new(right - r + r * angle.cos(), top + r + r * angle.sin());
    }
    d -= arc;

    if d <= straight_h {
        return Pos2::new(right, top + r + d);
    }
    d -= straight_h;

    if d <= arc {
        let angle = if r > 0.0 { d / r } else { 0.0 };
        return Pos2::new(right - r + r * angle.cos(), bottom - r + r * angle.sin());
    }
    d -= arc;

    if d <= straight_w {
        return Pos2::new(right - r - d, bottom);
    }
    d -= straight_w;

    if d <= arc {
        let angle = FRAC_PI_2 + if r > 0.0 { d / r } else { 0.0 };
        return Pos2::new(left + r + r * angle.cos(), bottom - r + r * angle.sin());
    }
    d -= arc;

    if d <= straight_h {
        return Pos2::new(left, bottom - r - d);
    }
    d -= straight_h;

    let angle = PI + if r > 0.0 { d / r } else { 0.0 };
    Pos2::new(left + r + r * angle.cos(), top + r + r * angle.sin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_perimeter_matches_css_rect_path() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(34.0));
        let r = 6.875;
        let expected = 2.0 * (34.0 - 2.0 * r) * 2.0 + std::f32::consts::TAU * r;
        assert!((rounded_rect_perimeter(rect, r) - expected).abs() < 0.001);
    }

    #[test]
    fn rounded_point_traverses_corners_on_the_arc() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(34.0));
        let r = 6.875;
        let straight = 34.0 - 2.0 * r;
        let d = straight + std::f32::consts::FRAC_PI_2 * r * 0.5;
        let point = rounded_rect_point(rect, r, d);
        let center = Pos2::new(34.0 - r, r);
        let distance = (point - center).length();
        assert!((distance - r).abs() < 0.01);
        assert!(point.x > center.x);
        assert!(point.y < center.y);
    }

    #[test]
    fn sampled_perimeter_has_no_chord_jumps() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(34.0));
        let r = 6.875;
        let perimeter = rounded_rect_perimeter(rect, r);
        let step = 0.25;
        let mut prev = rounded_rect_point(rect, r, 0.0);
        let count = (perimeter / step).ceil() as usize;
        for i in 1..=count {
            let cur = rounded_rect_point(rect, r, i as f32 * step);
            let jump = (cur - prev).length();
            assert!(jump <= step * 1.5, "chord jump {jump} at step {i}");
            prev = cur;
        }
    }

    #[test]
    fn rounded_point_wraps_without_discontinuity() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(34.0));
        let r = 6.875;
        let perimeter = rounded_rect_perimeter(rect, r);
        let a = rounded_rect_point(rect, r, perimeter - 0.01);
        let b = rounded_rect_point(rect, r, 0.01);
        assert!((b - a).length() < 0.1);
    }
}
