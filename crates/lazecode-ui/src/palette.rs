use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use egui::{Align2, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2};
use lazecode_core::{AppModel, Command, TabKind, ToastKind};

use crate::icons::{paint as paint_icon, Icon};
use crate::keybindings;
use crate::runtime::{PaletteAction, PaletteBuildCache, PaletteFileIndex, PaletteItem, UiRuntime};
use crate::theme::Theme;
use crate::widgets::{kbd, text_clipped};

const WIDTH: f32 = 640.0;
const ROW_H: f32 = 38.0;
const PALETTE_SLIDE_MAX_ROWS: usize = 8;

fn palette_slide_needs_snap(
    prev: Option<(u64, usize)>,
    opened_frame: u64,
    selected: usize,
) -> bool {
    match prev {
        None => true,
        Some((opened, prev_selected)) => {
            opened != opened_frame || prev_selected.abs_diff(selected) > PALETTE_SLIDE_MAX_ROWS
        }
    }
}

pub fn draw(ui: &mut Ui, model: &mut AppModel, rt: &mut UiRuntime, theme: &Theme) {
    let p = theme.palette;
    let screen = ui.max_rect();
    let open_t = crate::overlays::modal_open_t(ui, "palette-modal");
    crate::overlays::dialog_scrim_t(ui.painter(), screen, theme, open_t);
    let panel = Rect::from_min_size(
        Pos2::new(
            screen.center().x - WIDTH * 0.5,
            screen.top() + screen.height() * 0.13 + crate::motion::lerp(-10.0, 0.0, open_t),
        ),
        Vec2::new(WIDTH, 460.0),
    );
    let r = theme.style.modal_radius;
    let backdrop = if open_t < 0.999 {
        crate::motion::scale_rect_around(panel, panel.center(), crate::motion::lerp(0.97, 1.0, open_t))
    } else {
        panel
    };
    crate::overlays::dialog_shadow(
        ui.painter(),
        backdrop,
        theme,
        r as f32,
        10.0,
        28.0,
        (68.0 * open_t).round() as u8,
    );
    ui.painter()
        .rect_filled(backdrop, egui::CornerRadius::same(r), p.elev);
    ui.painter().rect_stroke(
        backdrop,
        egui::CornerRadius::same(r),
        Stroke::new(1.0, p.border_strong),
        StrokeKind::Inside,
    );
    if backdrop.width() > r as f32 * 2.0 {
        ui.painter().hline(
            (backdrop.left() + r as f32)..=(backdrop.right() - r as f32),
            backdrop.top() + 0.8,
            Stroke::new(1.0, p.rim_highlight),
        );
    }
    let input_rect = Rect::from_min_size(
        Pos2::new(panel.left() + 10.0, panel.top() + 10.0),
        Vec2::new(panel.width() - 20.0, 38.0),
    );
    ui.painter().rect_filled(
        input_rect,
        egui::CornerRadius::same(theme.style.control_radius),
        p.surface_sunken,
    );
    paint_icon(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(input_rect.left() + 16.0, input_rect.center().y),
            Vec2::splat(14.0),
        ),
        Icon::Search,
        p.text3,
    );
    let field = Rect::from_min_max(
        Pos2::new(input_rect.left() + 30.0, input_rect.top() + 4.0),
        Pos2::new(input_rect.right() - 70.0, input_rect.bottom() - 4.0),
    );
    let query_bar_rect = Rect::from_min_max(
        input_rect.min,
        Pos2::new(input_rect.right() - 40.0, input_rect.bottom()),
    );
    let query_bar = ui.interact(
        query_bar_rect,
        ui.scope_id().with("palette-query-bar"),
        Sense::click(),
    );
    if query_bar.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    let response = ui.put(
        field,
        TextEdit::singleline(&mut rt.palette.query)
            .frame(egui::Frame::NONE)
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(crate::tr!(
                model,
                "Search files, projects, commands",
                "搜索文件、项目与命令"
            ))
            .font(FontId::proportional(14.0)),
    );
    if query_bar.clicked() {
        response.request_focus();
    }
    if rt.palette.focus_requested {
        response.request_focus();
        rt.palette.focus_requested = false;
    }
    kbd(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(input_rect.right() - 22.0, input_rect.center().y),
            Vec2::new(30.0, 18.0),
        ),
        "esc",
        theme,
    );

    if rt.palette.last_query != rt.palette.query {
        rt.palette.last_query.clone_from(&rt.palette.query);
        rt.palette.selected = 0;
    }
    ensure_file_index(model, rt);
    let cache_key = palette_cache_key(model, &rt.palette.query, rt.palette.file_index.as_ref());
    if rt
        .palette
        .cache
        .as_ref()
        .is_none_or(|cache| cache.key != cache_key)
    {
        let index = rt
            .palette
            .file_index
            .as_ref()
            .and_then(|index| index.paths.as_ref())
            .map(|paths| paths.as_slice())
            .filter(|paths| !paths.is_empty());
        let items = Rc::new(build_items_with_index(model, &rt.palette.query, index));
        rt.palette.cache = Some(PaletteBuildCache {
            key: cache_key,
            items,
        });
    }
    let items = Rc::clone(
        &rt.palette
            .cache
            .as_ref()
            .expect("palette cache just populated")
            .items,
    );
    if items.is_empty() {
        ui.painter().text(
            Pos2::new(panel.center().x, panel.top() + 96.0),
            Align2::CENTER_CENTER,
            crate::tr!(
                model,
                "No matching commands or files",
                "没有匹配的命令或文件"
            ),
            FontId::proportional(12.5),
            p.text3,
        );
        if ui.input(|input| input.key_pressed(Key::Escape)) {
            model.ui.command_palette_open = false;
        }
        return;
    }
    rt.palette.selected = rt.palette.selected.min(items.len().saturating_sub(1));
    if ui.input(|input| input.key_pressed(Key::ArrowDown)) {
        rt.palette.selected = (rt.palette.selected + 1) % items.len();
    }
    if ui.input(|input| input.key_pressed(Key::ArrowUp)) {
        rt.palette.selected = (rt.palette.selected + items.len() - 1) % items.len();
    }
    let keyboard_navigation =
        ui.input(|input| input.key_pressed(Key::ArrowDown) || input.key_pressed(Key::ArrowUp));
    // Hover may only claim the selection when the pointer actually moved.
    // A stationary pointer must not undo an ArrowUp/ArrowDown choice.
    let pointer_id = egui::Id::NULL.with(egui::IdSalt::new("lazecode-palette-pointer"));
    let pointer_now = ui.input(|input| input.pointer.interact_pos());
    let pointer_before = ui
        .data(|data| data.get_temp::<Option<Pos2>>(pointer_id))
        .flatten();
    let pointer_moved = match (pointer_before, pointer_now) {
        (Some(before), Some(now)) => before.distance(now) > 0.5,
        (Some(_), None) | (None, Some(_)) => true,
        (None, None) => false,
    };
    ui.data_mut(|data| data.insert_temp(pointer_id, pointer_now));
    let mut activate = false;
    let list_rect = Rect::from_min_size(
        Pos2::new(panel.left() + 6.0, input_rect.bottom() + 6.0),
        Vec2::new(panel.width() - 12.0, (panel.height() - 84.0).max(ROW_H)),
    );
    let selected = rt.palette.selected;
    let slide_track_key = ui.scope_id().with("palette-sel-track");
    let slide_epoch_key = ui.scope_id().with("palette-sel-epoch");
    let slide_epoch = ui.data_mut(|data| {
        let prev = data.get_temp::<(u64, usize)>(slide_track_key);
        let mut epoch = data.get_temp::<u64>(slide_epoch_key).unwrap_or(0);
        if palette_slide_needs_snap(prev, rt.palette.opened_frame, selected) {
            epoch = epoch.wrapping_add(1);
            data.insert_temp(slide_epoch_key, epoch);
        }
        data.insert_temp(slide_track_key, (rt.palette.opened_frame, selected));
        epoch
    });
    let sel_slide = crate::motion::anim_value(
        ui.ctx(),
        ui.scope_id().with(("palette-sel-slide", slide_epoch)),
        selected as f32,
        crate::motion::INDICATOR_SECS,
    );
    let smooth_slide =
        (sel_slide - selected as f32).abs() <= PALETTE_SLIDE_MAX_ROWS as f32;
    ui.scope_builder(egui::UiBuilder::new().max_rect(list_rect), |ui| {
        egui::ScrollArea::vertical()
            .id_salt("palette-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if smooth_slide && !items.is_empty() {
                    let row_top = ui.cursor().min;
                    let pill_rect = Rect::from_min_size(
                        Pos2::new(row_top.x, row_top.y + sel_slide * ROW_H),
                        Vec2::new(list_rect.width(), ROW_H - 2.0),
                    );
                    ui.painter()
                        .rect_filled(pill_rect, egui::CornerRadius::same(5), p.active);
                }
                for (index, item) in items.iter().enumerate() {
                    let (row, response) = ui.allocate_exact_size(
                        Vec2::new(list_rect.width(), ROW_H - 2.0),
                        Sense::click(),
                    );
                    if response.hovered() && pointer_moved && !keyboard_navigation {
                        rt.palette.selected = index;
                    }
                    let selected = rt.palette.selected == index;
                    if selected {
                        if !smooth_slide {
                            ui.painter()
                                .rect_filled(row, egui::CornerRadius::same(5), p.active);
                        }
                        if keyboard_navigation {
                            response.scroll_to_me(Some(egui::Align::Center));
                        }
                    } else {
                        let ht = crate::widgets::hover_t(
                            ui,
                            ui.scope_id().with(("palette-row-hov", index)),
                            response.hovered(),
                        );
                        if ht > 0.01 {
                            ui.painter().rect_filled(
                                row,
                                egui::CornerRadius::same(5),
                                p.hover.gamma_multiply(ht),
                            );
                        }
                    }
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(row.left() + 18.0, row.center().y),
                        Vec2::splat(15.0),
                    );
                    if let PaletteAction::OpenFile(path) | PaletteAction::OpenFileAt { path, .. } =
                        &item.action
                    {
                        crate::icons::paint_file(
                            ui.painter(),
                            icon_rect,
                            path.to_str().unwrap_or_default(),
                            theme,
                            false,
                        );
                    } else {
                        paint_icon(
                            ui.painter(),
                            icon_rect,
                            item.icon,
                            if selected { p.accent } else { p.text3 },
                        );
                    }
                    text_clipped(
                        ui.painter(),
                        Rect::from_min_max(
                            Pos2::new(row.left() + 34.0, row.top() + 4.0),
                            Pos2::new(row.right() - 90.0, row.top() + 21.0),
                        ),
                        &item.title,
                        FontId::proportional(13.0),
                        if selected { p.text } else { p.text2 },
                        Align2::LEFT_CENTER,
                    );
                    if !item.subtitle.is_empty() {
                        text_clipped(
                            ui.painter(),
                            Rect::from_min_max(
                                Pos2::new(row.left() + 34.0, row.top() + 19.0),
                                Pos2::new(row.right() - 90.0, row.bottom() - 1.0),
                            ),
                            &item.subtitle,
                            FontId::proportional(11.0),
                            p.text3,
                            Align2::LEFT_CENTER,
                        );
                    }
                    if let Some(shortcut) = &item.shortcut {
                        kbd(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(row.right() - 34.0, row.center().y),
                                Vec2::new(46.0, 17.0),
                            ),
                            shortcut,
                            theme,
                        );
                    }
                    if response.clicked() {
                        rt.palette.selected = index;
                        activate = true;
                    }
                }
            });
    });
    let enter = ui.input(|input| input.key_pressed(Key::Enter));
    if enter {
        activate = true;
    }
    if activate {
        if let Some(item) = items.get(rt.palette.selected) {
            let action = item.action.clone();
            execute(action, ui.ctx(), model, rt);
        }
    }
    let is_escape = ui.input(|input| input.key_pressed(Key::Escape));
    let outside_click = rt.palette.opened_frame != rt.frame_count
        && ui.input(|input| {
            input.pointer.any_click()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|pos| !panel.contains(pos))
        });
    if is_escape || outside_click {
        model.ui.command_palette_open = false;
    }
    ui.painter().hline(
        (panel.left() + 8.0)..=(panel.right() - 8.0),
        panel.bottom() - 26.0,
        Stroke::new(1.0, p.hairline),
    );
    ui.painter().text(
        Pos2::new(panel.left() + 14.0, panel.bottom() - 13.0),
        Align2::LEFT_CENTER,
        if model.settings.language.is_zh() {
            format!("{} 个结果", items.len())
        } else {
            format!("{} results", items.len())
        },
        FontId::proportional(crate::theme::MICRO),
        p.text3,
    );
    ui.painter().text(
        Pos2::new(panel.right() - 14.0, panel.bottom() - 13.0),
        Align2::RIGHT_CENTER,
        crate::tr!(model, "↑↓ navigate · ↵ open", "↑↓ 选择 · ↵ 打开"),
        FontId::proportional(crate::theme::MICRO),
        p.text3,
    );
}

/// Hint shown on palette rows. Derived from the resolved binding so a user
/// override in `settings.toml` is reflected instead of a stale hard-coded key.
pub fn shortcut_hint(model: &AppModel, action: keybindings::Action) -> Option<String> {
    let text = keybindings::binding_display(keybindings::resolved(model, action));
    (!text.is_empty()).then_some(text)
}

/// The row the palette will activate, exposed for regression checks of the
/// keyboard/hover arbitration.
pub fn selected_index(rt: &UiRuntime) -> usize {
    rt.palette.selected
}

/// Keep a background flat file list for truncated projects. The explorer tree
/// stops at 20k entries, so fuzzy palette search would otherwise miss files.
fn ensure_file_index(model: &AppModel, rt: &mut UiRuntime) {
    let Some(project) = model.active_project() else {
        rt.palette.file_index = None;
        return;
    };
    let root = project.active_root().to_path_buf();
    let truncated = project.active_tree().truncated;
    if !truncated {
        rt.palette.file_index = None;
        return;
    }
    let now = std::time::Instant::now();
    let needs_spawn = rt.palette.file_index.as_ref().is_none_or(|index| {
        index.root != root
            || (index.rx.is_none()
                && now.duration_since(index.refresh_at) > Duration::from_secs(30))
    });
    if needs_spawn {
        let patterns = model.settings.ignored_patterns.clone();
        let spawn_root = root.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("lazecode-palette-index".to_string())
            .spawn(move || {
                let paths =
                    lazecode_fs::list_files_with_limit(&spawn_root, Some(&patterns), 200_000);
                let _ = tx.send(paths);
            })
            .is_ok();
        if rt
            .palette
            .file_index
            .as_ref()
            .is_none_or(|index| index.root != root)
        {
            rt.palette.file_index = Some(PaletteFileIndex {
                root: root.clone(),
                generation: 0,
                paths: None,
                rx: None,
                refresh_at: now,
            });
        }
        let index = rt
            .palette
            .file_index
            .as_mut()
            .expect("file index just installed");
        index.refresh_at = now;
        index.rx = spawned.then_some(rx);
    }
    if let Some(index) = &mut rt.palette.file_index {
        let received = match index.rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(paths)) => Some(Ok(paths)),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => Some(Err(())),
            _ => None,
        };
        match received {
            Some(Ok(paths)) => {
                index.paths = Some(Rc::new(paths));
                index.rx = None;
                index.generation = index.generation.wrapping_add(1);
                index.refresh_at = std::time::Instant::now();
            }
            Some(Err(())) => index.rx = None,
            None => {}
        }
    }
}

/// Fingerprint of every cheap model input that can change palette rows. The
/// expensive project-tree walk is then paid once per query/state change, not
/// once per repaint.
fn palette_cache_key(
    model: &AppModel,
    query: &str,
    file_index: Option<&PaletteFileIndex>,
) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    query.hash(&mut hasher);
    file_index.map(|index| index.generation).hash(&mut hasher);
    file_index
        .and_then(|index| index.paths.as_ref().map(|paths| paths.len()))
        .hash(&mut hasher);
    model.settings.language.is_zh().hash(&mut hasher);
    model.settings.ui_scheme.id().hash(&mut hasher);
    model.settings.keybindings.hash(&mut hasher);
    model.active_project.hash(&mut hasher);
    model.recent_files.hash(&mut hasher);
    model.ui.sidebar_visible.hash(&mut hasher);
    model.ui.panel_visible.hash(&mut hasher);
    model.ui.terminal_visible.hash(&mut hasher);
    model.ui.zen_mode.hash(&mut hasher);
    model.projects.len().hash(&mut hasher);
    for project in &model.projects {
        project.name.hash(&mut hasher);
        project.root.hash(&mut hasher);
        project.active_worktree.hash(&mut hasher);
        project.active_tab.hash(&mut hasher);
        project.tabs.len().hash(&mut hasher);
        project.active_tree().file_count.hash(&mut hasher);
        project.active_tree().truncated.hash(&mut hasher);
        project
            .active_git()
            .map(|git| git.changes.len())
            .hash(&mut hasher);
        project.worktrees.len().hash(&mut hasher);
        for worktree in &project.worktrees {
            worktree.name.hash(&mut hasher);
            worktree.path.hash(&mut hasher);
        }
        for tab in &project.tabs {
            tab.id.hash(&mut hasher);
            tab.worktree.hash(&mut hasher);
            tab.title().hash(&mut hasher);
        }
    }
    format!("{:016x}", hasher.finish())
}

/// A `path:line[:col]` suffix parsed from the palette query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JumpSpec {
    line: usize,
    col: Option<usize>,
}

impl JumpSpec {
    fn suffix(self) -> String {
        match self.col {
            Some(col) => format!("{}:{}", self.line, col),
            None => self.line.to_string(),
        }
    }
}

/// Split PyCharm's `path:line[:col]` syntax (and a bare `:line` for the
/// active editor) from the text used to match files.
fn parse_jump_suffix(query: &str) -> (&str, Option<JumpSpec>) {
    if let Some(rest) = query.strip_prefix(':') {
        if let Some(spec) = parse_line_col(rest) {
            return ("", Some(spec));
        }
    }
    if let Some((head, last)) = query.rsplit_once(':') {
        let Some(last) = parse_position(last) else {
            return (query, None);
        };
        if let Some((path, middle)) = head.rsplit_once(':') {
            if let Some(middle) = parse_position(middle) {
                if !path.is_empty() {
                    return (
                        path,
                        Some(JumpSpec {
                            line: middle,
                            col: Some(last),
                        }),
                    );
                }
            }
        }
        if !head.is_empty() {
            return (
                head,
                Some(JumpSpec {
                    line: last,
                    col: None,
                }),
            );
        }
    }
    (query, None)
}

fn parse_line_col(text: &str) -> Option<JumpSpec> {
    match text.split_once(':') {
        Some((line, col)) => Some(JumpSpec {
            line: parse_position(line)?,
            col: Some(parse_position(col)?),
        }),
        None => Some(JumpSpec {
            line: parse_position(text)?,
            col: None,
        }),
    }
}

fn parse_position(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: usize = text.parse().ok()?;
    (value > 0).then_some(value)
}

/// Case-insensitive, PyCharm-like file ranking: exact path, path suffix,
/// exact name, name substring, path substring, then fuzzy subsequences.
#[cfg(test)]
fn file_match_score(path: &str, query: &str) -> Option<i32> {
    file_match_score_normalized(path, &normalize_query(query))
}

fn file_match_score_normalized(path: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let path = path.replace('\\', "/").to_lowercase();
    let name = path.rsplit('/').next().unwrap_or(&path);
    if path == query {
        return Some(1000);
    }
    let mut best = 0;
    if let Some(prefix) = path.strip_suffix(&query) {
        best = best.max(if prefix.is_empty() || prefix.ends_with('/') {
            900
        } else {
            860
        });
    }
    if name == query {
        best = best.max(830);
    }
    if name.contains(query) {
        best = best.max(760 - (name.len().min(100) as i32) / 10);
    }
    if path.contains(query) {
        best = best.max(640);
    }
    if query.chars().count() >= 2 {
        if let Some(quality) = subsequence_quality(name, query) {
            best = best.max(300 + quality);
        }
        if let Some(quality) = subsequence_quality(&path, query) {
            best = best.max(200 + quality);
        }
    }
    (best > 0).then_some(best)
}

fn normalize_query(query: &str) -> String {
    let mut text = query.trim().replace('\\', "/").to_lowercase();
    while let Some(rest) = text.strip_prefix("./") {
        text = rest.to_string();
    }
    while text.len() > 1 && text.ends_with('/') {
        text.pop();
    }
    text
}

fn subsequence_quality(target: &str, needle: &str) -> Option<i32> {
    let mut cursor = 0usize;
    let mut skipped = 0usize;
    for wanted in needle.chars() {
        let mut found = None;
        for (offset, ch) in target[cursor..].char_indices() {
            if ch == wanted {
                found = Some(cursor + offset + ch.len_utf8());
                break;
            }
            skipped += 1;
        }
        cursor = found?;
    }
    Some(100 - skipped.min(100) as i32)
}

fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .ok()
        .filter(|rel| !rel.as_os_str().is_empty())
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

/// Resolve a project-relative path that exists on disk but may be missing
/// from a truncated/lazy tree. Absolute paths and `..` traversal are refused.
fn relative_existing_file(root: &Path, text: &str) -> Option<PathBuf> {
    if text.is_empty() {
        return None;
    }
    let rel = Path::new(text);
    if rel.is_absolute()
        || rel
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return None;
    }
    let path = root.join(rel);
    path.is_file().then_some(path)
}

fn active_file_path(model: &AppModel) -> Option<PathBuf> {
    let project = model.active_project()?;
    let tab = project.tab_by_id(project.active_tab?)?;
    match &tab.kind {
        TabKind::File(file) => Some(file.doc.path.clone()),
        _ => None,
    }
}

/// A file result: score, absolute path, display path, file name.
type FileMatch = (i32, PathBuf, String, String);

/// Open tabs, recent files, then the project tree. Matches are ranked before
/// truncation so a good match is never lost to walk order (the old
/// implementation stopped after the first 30 hits).
fn collect_file_items(
    model: &AppModel,
    query: &str,
    file_index: Option<&[PathBuf]>,
) -> Vec<FileMatch> {
    let Some(project) = model.active_project() else {
        return Vec::new();
    };
    let root = project.active_root();
    let query = normalize_query(query);
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out: Vec<FileMatch> = Vec::new();
    for tab in project.active_worktree_tabs() {
        if let TabKind::File(file) = &tab.kind {
            let path = file.doc.path.clone();
            let display = display_path(root, &path);
            if let Some(score) = file_match_score_normalized(&display, &query) {
                if seen.insert(path.clone()) {
                    out.push((score + 5, path, display, file.doc.title()));
                }
            }
        }
    }
    for path in &model.recent_files {
        let display = display_path(root, path);
        if let Some(score) = file_match_score_normalized(&display, &query) {
            if seen.insert(path.clone()) {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                out.push((score, path.clone(), display, name));
            }
        }
    }
    if let Some(index) = file_index {
        for relative in index {
            let display = relative.to_string_lossy();
            if let Some(score) = file_match_score_normalized(&display, &query) {
                let path = root.join(relative);
                if seen.insert(path.clone()) {
                    let name = relative
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    out.push((score, path, display.into_owned(), name));
                }
            }
        }
    } else if !query.is_empty() {
        collect_tree_matches(
            &project.active_tree().nodes,
            root,
            &query,
            &mut seen,
            &mut out,
        );
    }
    sort_file_matches(&mut out);
    out
}

fn sort_file_matches(out: &mut Vec<FileMatch>) {
    out.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.2.len().cmp(&b.2.len()))
            .then_with(|| a.2.cmp(&b.2))
    });
    out.truncate(100);
}

fn collect_tree_matches(
    nodes: &[lazecode_fs::tree::TreeNode],
    root: &Path,
    query: &str,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<FileMatch>,
) {
    for node in nodes {
        match node.kind {
            lazecode_fs::tree::NodeKind::File => {
                let display = node.path.to_string_lossy();
                if let Some(score) = file_match_score_normalized(&display, query) {
                    let path = root.join(&node.path);
                    if seen.insert(path.clone()) {
                        out.push((score, path, display.into_owned(), node.name.clone()));
                    }
                }
            }
            lazecode_fs::tree::NodeKind::Folder => {
                collect_tree_matches(&node.children, root, query, seen, out);
            }
        }
    }
}

fn canonical_match_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// An explicit path typed by the user always wins over fuzzy tree matches,
/// even when the path is outside the bounded/lazy project tree.
fn direct_file_match(model: &AppModel, text: &str) -> Option<FileMatch> {
    let project = model.active_project()?;
    let path = relative_existing_file(project.active_root(), text)?;
    let display = display_path(project.active_root(), &path);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some((1200, path, display, name))
}

#[cfg(test)]
fn build_items(model: &AppModel, query: &str) -> Vec<PaletteItem> {
    build_items_with_index(model, query, None)
}

fn build_items_with_index(
    model: &AppModel,
    query: &str,
    file_index: Option<&[PathBuf]>,
) -> Vec<PaletteItem> {
    let raw = query.trim();
    let (mut search, mut jump) = parse_jump_suffix(raw);
    if let Some(spec) = jump {
        if search.is_empty() {
            // A bare `:line` targets the active editor. PyCharm shows only the
            // line tab here; listing every command would bury the jump.
            let mut items = Vec::new();
            if let Some(path) = active_file_path(model) {
                let root = model
                    .active_project()
                    .map(|project| project.active_root())
                    .unwrap_or_else(|| Path::new(""));
                items.push(PaletteItem {
                    icon: Icon::Search,
                    title: format!(
                        "{} {}",
                        crate::tr!(model, "Go to line", "跳转到行"),
                        spec.suffix()
                    ),
                    subtitle: display_path(root, &path),
                    shortcut: None,
                    action: PaletteAction::OpenFileAt {
                        path,
                        line: spec.line,
                        col: spec.col,
                    },
                });
            }
            return items;
        }
    }
    // PyCharm uses `?` to restrict Search Everywhere to actions.
    let actions_only = search.starts_with('?');
    if actions_only {
        search = search[1..].trim_start();
    }
    let mut query = normalize_query(search);
    let single_mode = model
        .active_project()
        .is_some_and(|project| project.is_single_file);
    let mut items: Vec<PaletteItem> = Vec::new();
    let mut action =
        |icon, title: &str, subtitle: &str, shortcut: Option<&str>, action: PaletteAction| {
            // Descriptions are display-only. Matching them made unrelated
            // commands ("Settings" for "terminal", "Stashes…" for "apply")
            // outrank the file results the user was actually typing.
            let matches = query.is_empty() || title.to_lowercase().contains(&query);
            if matches {
                items.push(PaletteItem {
                    icon,
                    title: title.to_string(),
                    subtitle: subtitle.to_string(),
                    shortcut: shortcut.map(|value| value.to_string()),
                    action,
                });
            }
        };

    action(
        Icon::FolderOpen,
        crate::tr!(model, "Open…", "打开…"),
        crate::tr!(model, "Choose a folder", "选择文件夹"),
        None,
        PaletteAction::OpenProject,
    );
    action(
        Icon::Sidebar,
        crate::tr!(model, "Toggle explorer", "切换资源管理器"),
        crate::tr!(model, "Show or hide the sidebar", "显示或隐藏侧栏"),
        shortcut_hint(model, keybindings::Action::Files).as_deref(),
        PaletteAction::ToggleSidebar,
    );
    action(
        Icon::Panel,
        crate::tr!(model, "Toggle consoles", "切换控制台"),
        crate::tr!(
            model,
            "Show or hide consoles drawer",
            "显示或隐藏控制台侧栏"
        ),
        shortcut_hint(model, keybindings::Action::Consoles).as_deref(),
        PaletteAction::ToggleConsole,
    );
    action(
        Icon::Panel,
        crate::tr!(model, "Toggle bottom panel", "切换底部面板"),
        crate::tr!(model, "Show or hide the bottom panel", "显示或隐藏底部面板"),
        shortcut_hint(model, keybindings::Action::TogglePanel).as_deref(),
        PaletteAction::ToggleBottomPanel,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Open Git log", "打开 Git 日志"),
        crate::tr!(model, "Commit graph and details", "提交图与详情"),
        shortcut_hint(model, keybindings::Action::GitLog).as_deref(),
        PaletteAction::OpenGitLog,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Push branch…", "推送分支…"),
        crate::tr!(
            model,
            "Publish current branch to a remote",
            "将当前分支推送到远程"
        ),
        None,
        PaletteAction::OpenPush,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Pull…", "拉取…"),
        crate::tr!(
            model,
            "Merge/rebase/ff-only upstream integration",
            "合并/变基/仅快进集成上游"
        ),
        None,
        PaletteAction::OpenPull,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Fetch all remotes", "拉取所有远程"),
        crate::tr!(model, "git fetch --all --prune", "git fetch --all --prune"),
        None,
        PaletteAction::FetchAll,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Manage remotes…", "管理远程…"),
        crate::tr!(
            model,
            "Add, rename, re-point, delete",
            "添加、重命名、修改、删除"
        ),
        None,
        PaletteAction::OpenRemotes,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Stash changes…", "贮藏更改…"),
        crate::tr!(
            model,
            "Set tracked changes aside; restore them later",
            "暂存已跟踪更改，稍后可恢复"
        ),
        None,
        PaletteAction::StashChanges,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Stashes…", "贮藏管理…"),
        crate::tr!(
            model,
            "List, apply, pop or drop stashes",
            "查看、应用或删除贮藏"
        ),
        None,
        PaletteAction::StashManager,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Shelves…", "架藏管理…"),
        crate::tr!(
            model,
            "List, restore or delete shelves",
            "查看、恢复或删除架藏"
        ),
        None,
        PaletteAction::ShelfManager,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Git tools…", "Git 工具…"),
        crate::tr!(
            model,
            "Submodules and Git LFS status",
            "子模块与 Git LFS 状态"
        ),
        None,
        PaletteAction::GitTools,
    );
    action(
        Icon::GitLog,
        crate::tr!(model, "Compare branches…", "比较分支…"),
        crate::tr!(
            model,
            "Two-way commit and diff comparison",
            "分支双向提交与文件差异比较"
        ),
        None,
        PaletteAction::CompareBranches,
    );
    action(
        Icon::FolderOpen,
        crate::tr!(model, "Clone repository…", "克隆仓库…"),
        crate::tr!(
            model,
            "Clone a Git repository from URL",
            "从 URL 克隆 Git 仓库"
        ),
        None,
        PaletteAction::CloneRepo,
    );
    action(
        Icon::Search,
        crate::tr!(model, "Go to line…", "跳转到行…"),
        crate::tr!(
            model,
            "Jump to line in active file",
            "跳转到当前文件的指定行"
        ),
        shortcut_hint(model, keybindings::Action::GotoLine).as_deref(),
        PaletteAction::GoToLine,
    );
    action(
        Icon::Save,
        crate::tr!(model, "Format document", "格式化文档"),
        crate::tr!(
            model,
            "Format the active file through the language server",
            "通过语言服务器格式化当前文件"
        ),
        Some("⌥⌘L"),
        PaletteAction::FormatDocument,
    );
    action(
        Icon::Save,
        crate::tr!(model, "Format JSON", "格式化 JSON"),
        crate::tr!(
            model,
            "Reformat JSON with the built-in formatter (no LSP)",
            "使用内置格式化器重新排版 JSON（不依赖 LSP）"
        ),
        shortcut_hint(model, keybindings::Action::FormatJson).as_deref(),
        PaletteAction::FormatJson,
    );
    action(
        Icon::Save,
        crate::tr!(model, "Minify JSON", "压缩 JSON"),
        crate::tr!(
            model,
            "Compress JSON to a single line",
            "将 JSON 压缩为单行"
        ),
        shortcut_hint(model, keybindings::Action::MinifyJson).as_deref(),
        PaletteAction::MinifyJson,
    );
    action(
        Icon::Search,
        crate::tr!(model, "Go to symbol…", "转到符号…"),
        crate::tr!(
            model,
            "List symbols in the active file",
            "列出当前文件中的符号"
        ),
        Some("⌥⌘O"),
        PaletteAction::GoToSymbol,
    );
    action(
        Icon::Search,
        crate::tr!(model, "Rename symbol…", "重命名符号…"),
        crate::tr!(
            model,
            "Rename a symbol and its references",
            "重命名符号及其引用"
        ),
        Some("F2"),
        PaletteAction::RenameSymbol,
    );
    action(
        Icon::Search,
        crate::tr!(model, "Go to definition", "跳转到定义"),
        crate::tr!(
            model,
            "Jump to the symbol under the caret",
            "跳转到光标下的符号定义"
        ),
        Some("F12"),
        PaletteAction::GoToDefinition,
    );
    action(
        Icon::Search,
        crate::tr!(model, "Find in files", "在文件中查找"),
        crate::tr!(model, "Search file contents", "搜索文件内容"),
        shortcut_hint(model, keybindings::Action::Search).as_deref(),
        PaletteAction::OpenSearch,
    );
    action(
        Icon::History,
        crate::tr!(model, "Local History…", "本地历史…"),
        crate::tr!(
            model,
            "Inspect file snapshots and restore earlier edits",
            "查看文件或工作区历史快照并回退恢复"
        ),
        shortcut_hint(model, keybindings::Action::LocalHistory).as_deref(),
        PaletteAction::LocalHistory,
    );
    action(
        Icon::Clock,
        crate::tr!(model, "Operation Stack & History…", "操作栈与记录…"),
        crate::tr!(
            model,
            "Inspect undoable workspace file operations and timeline",
            "查看可撤销的工作区文件操作与时间线"
        ),
        shortcut_hint(model, keybindings::Action::OperationHistory).as_deref(),
        PaletteAction::OperationHistory,
    );
    action(
        Icon::Undo,
        crate::tr!(model, "Undo Workspace Operation…", "撤销工作区操作…"),
        crate::tr!(
            model,
            "Undo file create, rename, move, copy, delete or replace",
            "撤销新建、重命名、移动、复制、删除或批量替换"
        ),
        None,
        PaletteAction::WorkspaceUndo,
    );
    action(
        Icon::Redo,
        crate::tr!(model, "Redo Workspace Operation…", "重做工作区操作…"),
        crate::tr!(
            model,
            "Redo the last undone workspace file operation",
            "重做最近一次撤销的工作区文件操作"
        ),
        None,
        PaletteAction::WorkspaceRedo,
    );
    action(
        Icon::File,
        crate::tr!(model, "Reopen Closed Tab", "重新打开已关闭标签页"),
        crate::tr!(
            model,
            "Reopen the most recently closed editor tab",
            "重新打开最近关闭的编辑器标签页"
        ),
        shortcut_hint(model, keybindings::Action::ReopenClosedTab).as_deref(),
        PaletteAction::ReopenClosedTab,
    );
    action(
        Icon::Settings,
        crate::tr!(model, "Settings", "设置"),
        crate::tr!(model, "Theme, editor and terminal", "主题、编辑器与终端"),
        shortcut_hint(model, keybindings::Action::OpenSettings).as_deref(),
        PaletteAction::OpenSettings,
    );
    action(
        Icon::UpdateArrow,
        crate::tr!(model, "Check for updates…", "检查更新…"),
        crate::tr!(
            model,
            "Fetch the signed release manifest",
            "获取签名发布清单"
        ),
        None,
        PaletteAction::CheckUpdates,
    );
    action(
        Icon::Sun,
        crate::tr!(model, "Toggle theme", "切换主题"),
        crate::tr!(
            model,
            "Switch between dark and light",
            "在深色与浅色之间切换"
        ),
        None,
        PaletteAction::ToggleTheme,
    );
    action(
        Icon::Zen,
        crate::tr!(model, "Toggle Zen focus mode", "切换专注模式"),
        crate::tr!(
            model,
            "Hide chrome and focus on the active editor",
            "隐藏边栏与杂项，专注于当前编辑器"
        ),
        None,
        PaletteAction::ToggleZenMode,
    );
    for scheme in lazecode_core::UiScheme::ALL {
        let zh = model.settings.language.is_zh();
        let label = if zh {
            format!("界面风格：{}", crate::skins::scheme_name(scheme, true))
        } else {
            format!("UI Style: {}", crate::skins::scheme_name(scheme, false))
        };
        let sub = crate::skins::scheme_subtitle(scheme, zh);
        action(
            Icon::Palette,
            &label,
            sub,
            None,
            PaletteAction::SetScheme(scheme),
        );
    }
    action(
        Icon::Plus,
        crate::tr!(model, "New console", "新建控制台"),
        crate::tr!(model, "Start a shell in the project", "在项目中启动 shell"),
        shortcut_hint(model, keybindings::Action::NewTerminal).as_deref(),
        PaletteAction::NewTerminal,
    );
    action(
        Icon::Save,
        crate::tr!(model, "Save file", "保存文件"),
        crate::tr!(
            model,
            "Write the active editor buffer",
            "写入当前编辑器缓冲区"
        ),
        shortcut_hint(model, keybindings::Action::Save).as_deref(),
        PaletteAction::SaveFile,
    );
    action(
        Icon::X,
        crate::tr!(model, "Close tab", "关闭标签页"),
        crate::tr!(model, "Close the active tab", "关闭当前标签页"),
        None,
        PaletteAction::CloseTab,
    );
    action(
        Icon::Refresh,
        crate::tr!(model, "Refresh Git status", "刷新 Git 状态"),
        crate::tr!(model, "Re-read the repository", "重新读取仓库"),
        None,
        PaletteAction::RefreshGit,
    );
    action(
        Icon::Info,
        crate::tr!(model, "About LazeCode", "关于 LazeCode"),
        crate::tr!(model, "Version and architecture", "版本与架构"),
        None,
        PaletteAction::About,
    );
    if !actions_only {
        for (index, project) in model.projects.iter().enumerate() {
            let matches = query.is_empty()
                || project.name.to_lowercase().contains(&query)
                || project
                    .root
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&query);
            if matches {
                items.push(PaletteItem {
                    icon: Icon::Worktree,
                    title: if model.settings.language.is_zh() {
                        format!("切换到 {}", project.name)
                    } else {
                        format!("Switch to {}", project.name)
                    },
                    subtitle: project.root.display().to_string(),
                    // 不再显示 ⌘1..⌘5 假提示：⌘1-4 现在是顶栏工具的真实键位，
                    // 面板内切项目没有全局快捷键。
                    shortcut: None,
                    action: PaletteAction::SwitchProject(index),
                });
            }
        }

        // Worktrees of the active project (skip the already-open main entry).
        if let Some((project_index, project)) = model
            .active_project
            .and_then(|index| model.projects.get(index).map(|project| (index, project)))
        {
            for worktree in &project.worktrees {
                if worktree.is_main {
                    continue;
                }
                let title_label = if model.settings.language.is_zh() {
                    format!("切换工作树 {}", worktree.name)
                } else {
                    format!("Switch worktree {}", worktree.name)
                };
                let matches = query.is_empty()
                    || worktree.name.to_lowercase().contains(&query)
                    || worktree
                        .path
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&query);
                if matches {
                    items.push(PaletteItem {
                        icon: Icon::Worktree,
                        title: title_label,
                        subtitle: worktree.path.display().to_string(),
                        shortcut: None,
                        action: PaletteAction::SwitchWorktree {
                            project: project_index,
                            name: worktree.name.clone(),
                        },
                    });
                }
            }
        }
    }

    // If stripping the `:line` suffix leaves nothing that matches a file, the
    // colon may belong to a real file name; retry the literal query.
    let direct = if actions_only {
        None
    } else {
        direct_file_match(model, search)
    };
    let mut files = if actions_only {
        Vec::new()
    } else {
        collect_file_items(model, &query, file_index)
    };
    if let Some(direct) = direct {
        // Remove the tree/recent duplicate before putting the explicit path
        // first; score 1200 beats every fuzzy/uprank score.
        let direct_key = canonical_match_path(&direct.1);
        files.retain(|(_, path, _, _)| canonical_match_path(path) != direct_key);
        files.push(direct);
    }
    if !actions_only && jump.is_some() && files.is_empty() {
        search = raw;
        jump = None;
        query = normalize_query(search);
        files = collect_file_items(model, &query, file_index);
        if let Some(direct) = direct_file_match(model, search) {
            files.push(direct);
        }
    }
    sort_file_matches(&mut files);
    for (_, path, display, name) in files {
        let action = match jump {
            Some(spec) => PaletteAction::OpenFileAt {
                path,
                line: spec.line,
                col: spec.col,
            },
            None => PaletteAction::OpenFile(path),
        };
        let subtitle = match jump {
            Some(spec) => format!("{}:{}", display, spec.suffix()),
            None => display,
        };
        items.push(PaletteItem {
            icon: Icon::File,
            title: name,
            subtitle,
            shortcut: None,
            action,
        });
    }
    if jump.is_some() {
        // A location query must open the file on Enter; a command whose name
        // happens to contain the same text must not win the first row.
        items.sort_by_key(|item| !matches!(&item.action, PaletteAction::OpenFileAt { .. }));
    } else if raw.is_empty() {
        // PyCharm opens with recent files above the command catalog.
        items.sort_by_key(|item| !matches!(&item.action, PaletteAction::OpenFile(_)));
    }
    if single_mode {
        items.retain(|item| {
            !matches!(
                &item.action,
                PaletteAction::OpenGitLog
                    | PaletteAction::OpenPush
                    | PaletteAction::OpenPull
                    | PaletteAction::FetchAll
                    | PaletteAction::OpenRemotes
                    | PaletteAction::StashChanges
                    | PaletteAction::StashManager
                    | PaletteAction::ShelfManager
                    | PaletteAction::GitTools
                    | PaletteAction::CompareBranches
                    | PaletteAction::RefreshGit
                    | PaletteAction::OpenSearch
            )
        });
    }

    items
}

fn execute(action: PaletteAction, ctx: &egui::Context, model: &mut AppModel, rt: &mut UiRuntime) {
    model.ui.command_palette_open = false;
    match action {
        PaletteAction::OpenFile(path) => {
            if let Some(index) = model.active_project {
                model.projects[index].focus_worktree_for_path(&path);
                match model.open_file_in(index, path) {
                    Ok(id) => rt.set_editor_focus(id),
                    Err(err) => model.toast(err, ToastKind::Error),
                }
            }
        }
        PaletteAction::OpenFileAt { path, line, col } => {
            let Some(index) = model.active_project else {
                return;
            };
            model.projects[index].focus_worktree_for_path(&path);
            match model.open_file_in(index, path) {
                Ok(id) => {
                    if let Some(tab) = model.projects[index].tab_mut_by_id(id) {
                        if let TabKind::File(file) = &mut tab.kind {
                            file.doc.set_cursor(
                                lazecode_text::Cursor {
                                    line: line.saturating_sub(1),
                                    col: col.unwrap_or(1).saturating_sub(1),
                                },
                                false,
                            );
                            file.doc.scroll_line = line.saturating_sub(6) as f32;
                        }
                    }
                    rt.set_editor_focus(id);
                }
                Err(err) => model.toast(err, ToastKind::Error),
            }
        }
        PaletteAction::ToggleSidebar => model.ui.sidebar_visible = !model.ui.sidebar_visible,
        PaletteAction::ToggleConsole => {
            keybindings::run_tool(Some(ctx), model, rt, keybindings::Action::Consoles);
        }
        PaletteAction::ToggleBottomPanel => model.ui.panel_visible = !model.ui.panel_visible,
        PaletteAction::OpenSettings => {
            rt.settings_open = true;
            model.ui.settings_section = 0;
        }
        PaletteAction::ToggleTheme => {
            model.toggle_theme();
            rt.applied_theme = None;
        }
        PaletteAction::ToggleZenMode => {
            model.ui.zen_mode = !model.ui.zen_mode;
        }
        PaletteAction::SetScheme(scheme) => {
            model.settings.ui_scheme = scheme;
            rt.applied_theme = None;
            model.save_settings();
        }
        PaletteAction::OpenProject => model.queue(Command::OpenProjectDialog),
        PaletteAction::NewTerminal => model.queue(Command::NewTerminal),
        PaletteAction::SaveFile => {
            if let Some(project) = model.active_project() {
                if let Some(id) = project.active_tab {
                    model.queue(Command::SaveTab(id));
                } else {
                    model.queue(Command::SaveAll);
                }
            }
        }
        PaletteAction::CloseTab => {
            if let Some(index) = model.active_project {
                if let Some(id) = model.projects[index].active_tab {
                    let dirty = model.projects[index]
                        .tab_by_id(id)
                        .is_some_and(|tab| tab.is_dirty());
                    if dirty {
                        rt.dialog = crate::runtime::DialogState::CloseDirtyTab {
                            tab_id: id,
                            name: model.projects[index]
                                .tab_by_id(id)
                                .map(|tab| tab.title())
                                .unwrap_or_default(),
                        };
                    } else {
                        model.close_tab(index, id);
                    }
                }
            }
        }
        PaletteAction::OpenGitLog => {
            model.ui.panel_visible = true;
            model.ui.panel_tab = lazecode_core::PanelTab::Git;
            model.queue(Command::RefreshLog);
        }
        PaletteAction::RefreshGit => {
            model.queue(Command::ReloadGit);
            model.queue(Command::RefreshLog);
        }
        PaletteAction::OpenSearch => {
            rt.search.open = true;
            rt.search.focus_requested = true;
        }
        PaletteAction::OpenPush => {
            let Some(project) = model.active_project() else {
                return;
            };
            let branch = project.branch();
            let remote = project
                .remotes
                .first()
                .map(|info| info.name.clone())
                .unwrap_or_else(|| "origin".to_string());
            rt.dialog = crate::overlays::push_dialog_state(project, remote, branch);
        }
        PaletteAction::OpenPull => {
            rt.dialog = crate::runtime::DialogState::Pull {
                mode: lazecode_git::PullMode::Merge,
                status: None,
            };
        }
        PaletteAction::OpenRemotes => {
            let Some(project) = model.active_project() else {
                return;
            };
            let remotes = project.remotes.clone();
            rt.dialog = crate::runtime::DialogState::Remotes {
                remotes,
                new_name: String::new(),
                new_url: String::new(),
                editing: None,
                error: None,
            };
        }
        PaletteAction::FetchAll => model.queue(Command::FetchAll),
        PaletteAction::StashChanges => {
            model.queue(Command::StashPush {
                message: None,
                include_untracked: true,
            });
        }
        PaletteAction::ShelvedChanges | PaletteAction::ShelfManager => {
            rt.dialog = crate::runtime::DialogState::ShelfManager {
                shelves: Vec::new(),
                selected: 0,
                error: None,
                loaded: false,
            };
        }
        PaletteAction::StashManager => {
            rt.dialog = crate::runtime::DialogState::StashManager {
                stashes: Vec::new(),
                selected: 0,
                error: None,
                loaded: false,
            };
        }
        PaletteAction::CloneRepo => {
            rt.dialog = crate::runtime::DialogState::CloneRepo {
                url: String::new(),
                dest: String::new(),
                error: None,
            };
        }
        PaletteAction::GitTools => {
            rt.dialog = crate::runtime::DialogState::GitTools {
                tab: crate::runtime::GitToolsTab::Submodules,
                submodules: Vec::new(),
                lfs_status: None,
                loaded: (false, false),
            };
        }
        PaletteAction::CompareBranches => {
            let (left, right) = if let Some(project) = model.active_project() {
                let current = project.branch();
                let other = project
                    .branches
                    .iter()
                    .find(|b| b.name != current)
                    .map(|b| b.name.clone())
                    .unwrap_or_else(|| "main".into());
                (current, other)
            } else {
                ("HEAD".into(), "main".into())
            };
            crate::editor::open_compare_page(model, left, right);
        }
        PaletteAction::GoToLine => {
            rt.dialog = crate::runtime::DialogState::GoToLine {
                value: String::new(),
                error: None,
            };
        }
        PaletteAction::FormatDocument => {
            if let Some(tab_id) = model
                .active_project()
                .and_then(|project| project.active_tab)
            {
                rt.lsp.format_request = Some(tab_id);
            }
        }
        action @ (PaletteAction::FormatJson | PaletteAction::MinifyJson) => {
            let Some(project_index) = model.active_project else {
                return;
            };
            let Some(tab_id) = model.projects[project_index].active_tab else {
                return;
            };
            let compact = matches!(&action, PaletteAction::MinifyJson);
            crate::editor::format_json_tab(model, project_index, tab_id, compact);
        }
        PaletteAction::GoToSymbol => {
            if let Some(tab_id) = model
                .active_project()
                .and_then(|project| project.active_tab)
            {
                rt.lsp.symbols_request = Some(tab_id);
            }
        }
        PaletteAction::RenameSymbol => {
            let info = model.active_project().and_then(|project| {
                let tab_id = project.active_tab?;
                let tab = project.tab_by_id(tab_id)?;
                match &tab.kind {
                    TabKind::File(file) => Some((
                        tab_id,
                        file.doc.path.to_string_lossy().to_string(),
                        file.doc.cursor.line,
                        file.doc.cursor.col,
                        crate::editor::word_at(&file.doc, file.doc.cursor),
                    )),
                    _ => None,
                }
            });
            if let Some((tab_id, path, line, col, value)) = info {
                rt.dialog = crate::runtime::DialogState::RenameSymbol {
                    tab_id,
                    path,
                    line,
                    col,
                    value,
                    error: None,
                };
            }
        }
        PaletteAction::GoToDefinition => {
            let info = model.active_project().and_then(|project| {
                let tab_id = project.active_tab?;
                let tab = project.tab_by_id(tab_id)?;
                match &tab.kind {
                    TabKind::File(file) => Some((tab_id, file.doc.cursor)),
                    _ => None,
                }
            });
            if let Some((tab_id, cursor)) = info {
                rt.lsp.goto_request = Some((tab_id, cursor));
            }
        }
        PaletteAction::CheckUpdates => {
            rt.update_open = true;
            rt.settings_open = false;
            rt.about_open = false;
            let version = model.version;
            if rt.update.begin_check(&mut model.settings, version, false) {
                model.save_settings();
            }
        }
        PaletteAction::About => {
            rt.settings_open = true;
            model.ui.settings_section = 3;
        }
        PaletteAction::SwitchProject(index) => {
            rt.switch_project(model, index);
        }
        PaletteAction::SwitchWorktree { project, name } => {
            if model.active_project != Some(project) {
                rt.switch_project(model, project);
            }
            model.queue(Command::SwitchWorktree(name));
            rt.clear_terminal_cache();
        }
        PaletteAction::LocalHistory => {
            rt.open_active_local_history(model, crate::runtime::HistoryDialogTab::Timeline);
        }
        PaletteAction::OperationHistory => {
            rt.open_active_local_history(model, crate::runtime::HistoryDialogTab::OperationStack);
        }
        PaletteAction::WorkspaceUndo => {
            rt.trigger_workspace_undo_or_toast(model, false);
        }
        PaletteAction::WorkspaceRedo => {
            rt.trigger_workspace_undo_or_toast(model, true);
        }
        PaletteAction::ReopenClosedTab => {
            model.queue(Command::ReopenClosedTab);
        }
        PaletteAction::Quit => {
            // The busy probe runs off-thread; poll_quit_probe shows the Quit
            // dialog or sets should_quit on a later frame.
            rt.request_quit_probe(model);
            model.ui.command_palette_open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use lazecode_core::{AppModel, LspManager, ProjectState, Settings, UiState};

    use super::{
        build_items, file_match_score, palette_slide_needs_snap, parse_jump_suffix,
        relative_existing_file, JumpSpec, PaletteAction,
    };

    #[test]
    fn jumps_parse_line_and_column_suffixes() {
        assert_eq!(
            parse_jump_suffix("web/src/api/expert.ts:24"),
            (
                "web/src/api/expert.ts",
                Some(JumpSpec {
                    line: 24,
                    col: None
                })
            )
        );
        assert_eq!(
            parse_jump_suffix("web/src/api/expert.ts:24:7"),
            (
                "web/src/api/expert.ts",
                Some(JumpSpec {
                    line: 24,
                    col: Some(7)
                })
            )
        );
        assert_eq!(
            parse_jump_suffix(":24"),
            (
                "",
                Some(JumpSpec {
                    line: 24,
                    col: None
                })
            )
        );
    }

    #[test]
    fn non_numeric_colons_stay_in_the_path() {
        assert_eq!(parse_jump_suffix("expert.ts"), ("expert.ts", None));
        assert_eq!(parse_jump_suffix("file:name"), ("file:name", None));
        assert_eq!(parse_jump_suffix("file:0"), ("file:0", None));
    }

    #[test]
    fn exact_path_and_suffix_outrank_loose_matches() {
        let exact = file_match_score("web/src/api/expert.ts", "web/src/api/expert.ts").unwrap();
        let suffix =
            file_match_score("apps/web/src/api/expert.ts", "web/src/api/expert.ts").unwrap();
        let loose = file_match_score("web/src/api/expert.ts.bak", "expert").unwrap();
        assert!(exact > suffix, "{exact} must outrank {suffix}");
        assert!(suffix > loose, "{suffix} must outrank {loose}");
    }

    #[test]
    fn direct_path_lookup_rejects_traversal() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(relative_existing_file(root, "Cargo.toml").is_some());
        assert!(relative_existing_file(root, "does-not-exist.txt").is_none());
        assert!(relative_existing_file(root, "../lazecode-fs/Cargo.toml").is_none());
        assert!(relative_existing_file(root, "/etc/passwd").is_none());
    }

    #[test]
    fn file_results_outrank_descriptions_and_jumps_resolve() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "lazecode-palette-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("web/src/api")).unwrap();
        std::fs::write(root.join("web/src/api/expert.ts"), "one\ntwo\n").unwrap();
        std::fs::write(root.join("web/src/api/expert.ts.bak"), "backup\n").unwrap();
        std::fs::create_dir_all(root.join("vendor")).unwrap();
        std::fs::write(root.join("vendor/expert.ts"), "copy\n").unwrap();
        std::fs::write(root.join("terminal.rs"), "fn main() {}\n").unwrap();
        std::fs::write(root.join("apply.rs"), "fn apply() {}\n").unwrap();

        let settings = Settings::default();
        let project = ProjectState::open(root.clone(), &settings, None).expect("open project");
        let mut model = AppModel {
            settings,
            projects: vec![project],
            active_project: Some(0),
            ui: UiState::default(),
            toasts: Vec::new(),
            recent: Vec::new(),
            recent_files: Vec::new(),
            commands: Vec::new(),
            notifier: None,
            lsp: LspManager::new(false, None),
            should_quit: false,
            version: "test",
            favorite_branches: Default::default(),
            git_cmd_log: Vec::new(),
        };

        let items = build_items(&model, "web/src/api/expert.ts:24");
        match &items.first().expect("location result").action {
            PaletteAction::OpenFileAt { path, line, col } => {
                assert_eq!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some("expert.ts")
                );
                assert_eq!((*line, *col), (24, None));
            }
            other => panic!("expected OpenFileAt, got {other:?}"),
        }

        // An explicit path must still resolve when the bounded/lazy tree has
        // not loaded the file (simulate truncation by clearing the tree).
        model.projects[0].active_worktree_mut().tree.nodes.clear();
        let items = build_items(&model, "web/src/api/expert.ts:24");
        assert!(
            matches!(
                &items.first().expect("direct location result").action,
                PaletteAction::OpenFileAt { path, line: 24, col: None }
                    if path.ends_with("web/src/api/expert.ts")
            ),
            "exact path outside the loaded tree must win"
        );
        let settings = model.settings.clone();
        model.projects[0].reload_tree(&settings);

        // `terminal` and `apply` appear only in command descriptions; those
        // must not push the matching files off the first row.
        for query in ["terminal", "apply"] {
            let items = build_items(&model, query);
            assert!(
                matches!(
                    &items.first().expect("file result").action,
                    PaletteAction::OpenFile(_)
                ),
                "{query} must rank a file first"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fuzzy_matching_accepts_camel_and_subsequences() {
        assert!(file_match_score("web/src/api/expert.ts", "expert").is_some());
        assert!(file_match_score("web/src/api/expert.ts", "wsaet").is_some());
        assert!(file_match_score("web/src/api/expert.ts", "expert.py").is_none());
    }

    #[test]
    fn palette_slide_snaps_on_reopen_and_large_jumps() {
        assert!(palette_slide_needs_snap(None, 5, 0));
        assert!(!palette_slide_needs_snap(Some((5, 3)), 5, 4));
        assert!(!palette_slide_needs_snap(Some((5, 3)), 5, 11));
        assert!(palette_slide_needs_snap(Some((5, 3)), 5, 12));
        assert!(palette_slide_needs_snap(Some((5, 0)), 6, 0));
    }
}
