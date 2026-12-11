//! In-terminal search bar.

use super::prelude::*;
use lazecode_terminal::TerminalMatch;

/// Search hits address stable absolute row ids. A hit collected while output
/// was still arriving may no longer be in the viewport (or may have scrolled
/// into history), so every use rebases it against the current snapshot and
/// rejects rows that are no longer addressable. Negative `line` values are
/// legacy viewport-relative coordinates and pass through.
pub fn presentable_search_hit(
    hit: Option<TerminalMatch>,
    snapshot: &Snapshot,
) -> Option<TerminalMatch> {
    let mut hit = hit?;
    if snapshot.modes.alt_screen {
        return None;
    }
    let line = snapshot.line_for_id(hit.line as i64);
    let oldest = -i64::try_from(snapshot.history_size).unwrap_or(i64::MAX);
    let newest = i64::try_from(snapshot.rows)
        .unwrap_or(i64::MAX)
        .saturating_sub(1);
    if line < oldest || line > newest {
        return None;
    }
    hit.line = line.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    Some(hit)
}

/// Geometry of the in-terminal search bar. Shared by drawing and the pane's
/// cursor arbitration so the bar's buttons do not inherit the grid I-beam.
pub(super) fn search_panel_rect(rect: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(rect.right() - 322.0, rect.top() + 6.0),
        Vec2::new(310.0, 36.0),
    )
}

pub(super) fn draw_search(
    ui: &mut Ui,
    theme: &Theme,
    rect: Rect,
    session: &Session,
    snapshot: &Snapshot,
    state: &mut TermSearchState,
) {
    let p = theme.palette;
    let panel = search_panel_rect(rect);
    // The grid below set the I-beam for its text area before the search bar
    // was drawn; the bar's chrome (prev/next/close) is a normal arrow target.
    // The TextEdit below restores Text over the input field.
    if ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|pos| panel.contains(pos))
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
    }
    // Block pointer clicks/drags on empty search bar padding from falling through
    // to the terminal grid underneath.
    ui.interact(
        panel,
        ui.scope_id().with("term-search-panel-bg"),
        Sense::CLICK | Sense::DRAG,
    );
    let r = theme.style.pill_radius.max(6);
    crate::overlays::dialog_shadow(ui.painter(), panel, theme, r as f32, 4.0, 16.0, 48);
    ui.painter()
        .rect_filled(panel, egui::CornerRadius::same(r), p.elev);
    ui.painter().rect_stroke(
        panel,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, p.border_strong),
        StrokeKind::Inside,
    );
    let input_rect = Rect::from_min_size(
        Pos2::new(panel.left() + 5.0, panel.top() + 5.0),
        Vec2::new(panel.width() - 96.0, 26.0),
    );
    crate::widgets::input_frame(ui.painter(), input_rect, false, theme);
    paint_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(input_rect.left() + 12.0, input_rect.center().y),
            Vec2::splat(12.0),
        ),
        Icon::Search,
        p.text3,
    );
    let field = Rect::from_min_max(
        Pos2::new(input_rect.left() + 24.0, input_rect.top() + 2.0),
        Pos2::new(input_rect.right() - 6.0, input_rect.bottom() - 2.0),
    );
    let response = ui.put(
        field,
        TextEdit::singleline(&mut state.query)
            .frame(egui::Frame::NONE)
            .align(egui::Align2::LEFT_CENTER)
            .hint_text("Find in terminal")
            .font(FontId::proportional(11.0)),
    );
    if state.focus_requested {
        response.request_focus();
        state.focus_requested = false;
    }
    if response.changed() {
        state.query_changed();
    }
    if state.pump_search(session, ui.ctx()) {
        if let Some(hit) = presentable_search_hit(state.matches.first().copied(), snapshot) {
            session.scroll_to_line(hit.line);
        }
    }
    if ui.input(|input| input.key_pressed(Key::Escape)) {
        state.close_bar();
        return;
    }
    if ui.input(|input| input.key_pressed(Key::Enter)) && !state.matches.is_empty() {
        state.index = (state.index + 1) % state.matches.len();
        if let Some(hit) = presentable_search_hit(state.matches.get(state.index).copied(), snapshot)
        {
            session.scroll_to_line(hit.line);
        }
    }
    // ↑ ↓ 匹配导航（稳定版 find 按钮）。
    let nav = |ui: &mut Ui, rect: Rect, id: &'static str, icon: Icon| -> bool {
        let response = ui.interact(rect, ui.scope_id().with(id), Sense::click());
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(4), p.hover);
        }
        paint_icon(ui.painter(), rect.shrink(4.0), icon, p.text2);
        response.clicked()
    };
    let prev_rect = Rect::from_center_size(
        Pos2::new(panel.right() - 62.0, panel.center().y),
        Vec2::splat(20.0),
    );
    let next_rect = Rect::from_center_size(
        Pos2::new(panel.right() - 40.0, panel.center().y),
        Vec2::splat(20.0),
    );
    let mut jump: i64 = 0;
    if nav(ui, prev_rect, "term-find-prev", Icon::ChevronUp) && !state.matches.is_empty() {
        jump = -1;
    }
    if nav(ui, next_rect, "term-find-next", Icon::ChevronDown) && !state.matches.is_empty() {
        jump = 1;
    }
    if jump != 0 {
        let total = state.matches.len() as i64;
        state.index = ((state.index as i64 + jump).rem_euclid(total)) as usize;
        if let Some(hit) = presentable_search_hit(state.matches.get(state.index).copied(), snapshot)
        {
            session.scroll_to_line(hit.line);
        }
    }
    ui.painter().text(
        Pos2::new(panel.right() - 90.0, panel.center().y),
        Align2::LEFT_CENTER,
        if state.matches.is_empty() {
            if state.query.is_empty() {
                String::new()
            } else {
                "none".to_string()
            }
        } else {
            format!("{} / {}", state.index + 1, state.matches.len())
        },
        FontId::monospace(9.0),
        p.text3,
    );
    let close = Rect::from_center_size(
        Pos2::new(panel.right() - 14.0, panel.center().y),
        Vec2::splat(18.0),
    );
    let close_response = ui.interact(
        close,
        ui.scope_id().with("term-search-close"),
        Sense::click(),
    );
    paint_icon(ui.painter(), close.shrink(3.0), Icon::X, p.text3);
    if close_response.clicked() {
        state.open = false;
        state.matches.clear();
    }
}
