//! Regression tests for mouse press-and-drag text selection and pointer
//! hit-blocking across the editor, terminal, overlays, and custom scroll chrome.

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, ViewportId, ViewportInfo};
use lazecode_core::{AppModel, Settings, TabKind, UiState};
use lazecode_text::Cursor;
use lazecode_ui::{app_ui, install_fonts, UiRuntime};

const W: f32 = 1440.0;
const H: f32 = 900.0;
const SCALE: f32 = 2.0;

fn temp_repo(tag: &str, files: &[(&str, &str)]) -> (Settings, PathBuf, AppModel) {
    static CONFIG: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let path =
            std::env::temp_dir().join(format!("lazecode-sel-drag-config-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&path);
        std::env::set_var("LAZECODE_CONFIG_DIR", &path);
        path
    });
    let _ = &*CONFIG;
    let dir = std::env::temp_dir().join(format!(
        "lazecode-sel-drag-{tag}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    for (rel, content) in files {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&path, content).expect("write test file");
    }
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = AppModel {
        settings: settings.clone(),
        projects: Vec::new(),
        active_project: None,
        ui: UiState::default(),
        toasts: Vec::new(),
        recent: Vec::new(),
        recent_files: Vec::new(),
        commands: Vec::new(),
        notifier: None,
        lsp: lazecode_core::LspManager::new(false, None),
        should_quit: false,
        version: "test",
        favorite_branches: HashSet::new(),
        git_cmd_log: Vec::new(),
    };
    let project = lazecode_core::ProjectState::open(dir.clone(), &settings, None).expect("open");
    model.projects.push(project);
    model.active_project = Some(0);
    (settings, dir, model)
}

fn draw_frame(
    ctx: &egui::Context,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    events: Vec<Event>,
    t: f64,
) -> egui::FullOutput {
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H));
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(
        ViewportId::ROOT,
        ViewportInfo {
            native_pixels_per_point: Some(SCALE),
            inner_rect: Some(rect),
            outer_rect: Some(rect),
            focused: Some(true),
            ..Default::default()
        },
    );
    let mut output = ctx.run_ui(
        RawInput {
            screen_rect: Some(rect),
            viewports,
            time: Some(t),
            events,
            ..Default::default()
        },
        |ui| {
            app_ui::draw(ui, model, rt);
        },
    );
    output.textures_delta.clear();
    output
}

fn text_positions(output: &egui::FullOutput) -> Vec<(String, Pos2, Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Pos2, Rect)>) {
        match shape {
            egui::Shape::Text(text) => {
                out.push((
                    text.galley.text().to_string(),
                    text.pos,
                    text.visual_bounding_rect(),
                ));
            }
            egui::Shape::Vec(list) => {
                for s in list {
                    walk(s, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &output.shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}

fn find_editor_line_rect(output: &egui::FullOutput, bounds: Rect, needle: &str) -> Rect {
    text_positions(output)
        .into_iter()
        .find(|(text, _, rect)| bounds.contains(rect.center()) && text.contains(needle))
        .map(|(_, _, rect)| rect)
        .unwrap_or_else(|| panic!("missing editor text containing {needle:?}"))
}

fn active_doc(model: &AppModel) -> &lazecode_text::Document {
    let tab_id = model.projects[0].active_tab.expect("active tab");
    match &model.projects[0].tab_by_id(tab_id).expect("tab").kind {
        TabKind::File(file) => &file.doc,
        _ => panic!("expected file tab"),
    }
}

fn drag_across(
    ctx: &egui::Context,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    start: Pos2,
    end: Pos2,
    t: &mut f64,
) {
    let _ = draw_frame(
        ctx,
        model,
        rt,
        vec![
            Event::PointerMoved(start),
            Event::PointerButton {
                pos: start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        *t,
    );
    *t += 0.05;
    let _ = draw_frame(ctx, model, rt, vec![Event::PointerMoved(end)], *t);
    *t += 0.05;
    let _ = draw_frame(
        ctx,
        model,
        rt,
        vec![Event::PointerButton {
            pos: end,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        *t,
    );
    *t += 0.05;
}

#[test]
fn editor_drag_selection_starts_at_press_position_not_previous_cursor() {
    let (settings, dir, mut model) = temp_repo(
        "editor-drag-origin",
        &[(
            "main.rs",
            "alpha beta gamma\nsecond line here\nthird line text\n",
        )],
    );
    let tab_id = model.projects[0]
        .open_file(dir.join("main.rs"), &settings)
        .expect("open file");
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);

    let mut t = 0.5;
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t);
    t += 0.05;
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);

    // Cursor sits on line 0 col 0; drag on line 1 from column 7 ("line") to column 16 (end of "here").
    assert_eq!(active_doc(&model).cursor, Cursor { line: 0, col: 0 });
    let line1_rect = find_editor_line_rect(&out, layout.editor, "second line here");
    let char_w = line1_rect.width() / "second line here".len() as f32;
    let start = Pos2::new(line1_rect.left() + 7.0 * char_w, line1_rect.center().y);
    let end = Pos2::new(line1_rect.left() + 16.0 * char_w, line1_rect.center().y);

    drag_across(&ctx, &mut model, &mut rt, start, end, &mut t);

    let doc = active_doc(&model);
    assert_eq!(
        doc.selected_text().as_deref(),
        Some("line here"),
        "selection must start at press origin (line 1 col 7), not previous cursor (line 0 col 0); selection={:?}",
        doc.selection
    );

    // A second drag starting on line 2 must replace the existing selection instead of extending it.
    let line2_rect = find_editor_line_rect(&out, layout.editor, "third line text");
    let start2 = Pos2::new(line2_rect.left() + 6.0 * char_w, line2_rect.center().y);
    let end2 = Pos2::new(line2_rect.left() + 15.0 * char_w, line2_rect.center().y);
    drag_across(&ctx, &mut model, &mut rt, start2, end2, &mut t);

    let doc = active_doc(&model);
    assert_eq!(
        doc.selected_text().as_deref(),
        Some("line text"),
        "new drag must clear prior selection and anchor at new press origin; selection={:?}",
        doc.selection
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editor_fast_swipe_secondary_drag_and_scrolled_gutter_click() {
    let long_line = "0123456789".repeat(25);
    let source = format!("{long_line}\nsecond line here\n");
    let (settings, dir, mut model) = temp_repo("editor-edge-cases", &[("main.rs", &source)]);
    let tab_id = model.projects[0]
        .open_file(dir.join("main.rs"), &settings)
        .expect("open file");
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);

    let mut t = 0.5;
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t);
    t += 0.05;
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let line1_rect = find_editor_line_rect(&out, layout.editor, "second line here");
    let char_w = line1_rect.width() / "second line here".len() as f32;

    // 1. Fast 2-frame swipe: press at col 7 in frame 1, move >6pt + release in frame 2.
    let p1 = Pos2::new(line1_rect.left() + 7.0 * char_w, line1_rect.center().y);
    let p2 = Pos2::new(line1_rect.left() + 11.0 * char_w, line1_rect.center().y);
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(p1),
            Event::PointerButton {
                pos: p1,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        t,
    );
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(p2),
            Event::PointerButton {
                pos: p2,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        t,
    );
    t += 0.05;
    assert_eq!(
        active_doc(&model).selected_text().as_deref(),
        Some("line"),
        "fast 2-frame swipe must keep selection from press origin to release pos"
    );

    // 2. Right-button drag (>6pt) must not alter cursor or selection.
    let other_a = Pos2::new(line1_rect.left() + 1.0 * char_w, line1_rect.center().y);
    let other_b = Pos2::new(line1_rect.left() + 5.0 * char_w, line1_rect.center().y);
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(other_a),
            Event::PointerButton {
                pos: other_a,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        t,
    );
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(other_b)],
        t,
    );
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerButton {
            pos: other_b,
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        t,
    );
    t += 0.05;
    assert_eq!(
        active_doc(&model).selected_text().as_deref(),
        Some("line"),
        "secondary drag must not modify editor selection"
    );

    // 3. Clicking the gutter while horizontally scrolled must land on column 0.
    if let TabKind::File(file) = &mut model.projects[0].tab_mut_by_id(tab_id).expect("tab").kind {
        file.doc.scroll_x = 200.0;
    }
    let gutter_pos = Pos2::new(layout.editor.left() + 14.0, line1_rect.center().y);
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(gutter_pos),
            Event::PointerButton {
                pos: gutter_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: gutter_pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        t,
    );
    assert_eq!(
        active_doc(&model).cursor,
        Cursor { line: 1, col: 0 },
        "gutter click while horizontally scrolled must place cursor at col 0"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editor_drag_surrenders_text_edit_focus_and_find_bar_blocks_click_through() {
    let (settings, dir, mut model) = temp_repo(
        "editor-find-focus",
        &[("main.rs", "alpha beta gamma\nsecond line here\n")],
    );
    let tab_id = model.projects[0]
        .open_file(dir.join("main.rs"), &settings)
        .expect("open file");
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);

    let mut t = 0.5;
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t);
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::Key {
            key: egui::Key::F,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
        t,
    );
    t += 0.05;
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t);
    t += 0.05;
    assert!(
        ctx.text_edit_focused(),
        "precondition: Find bar TextEdit must hold focus"
    );

    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let line1_rect = find_editor_line_rect(&out, layout.editor, "second line here");
    let char_w = line1_rect.width() / "second line here".len() as f32;

    // Clicking empty background padding on the Find bar (over the editor's code column,
    // to the right of the prev/next buttons) must NOT move the editor cursor.
    let find_empty_bg = Pos2::new(layout.editor.right() - 120.0, layout.editor.top() + 128.0);
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(find_empty_bg),
            Event::PointerButton {
                pos: find_empty_bg,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: find_empty_bg,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        t,
    );
    t += 0.05;
    assert_eq!(
        active_doc(&model).cursor,
        Cursor { line: 0, col: 0 },
        "clicking Find bar background must not fall through to editor"
    );

    // Drag-selecting in the editor while Find bar had focus must surrender TextEdit focus
    // so subsequent editor keyboard actions (Backspace/Delete) affect the selected text.
    let p1 = Pos2::new(line1_rect.left() + 7.0 * char_w, line1_rect.center().y);
    let p2 = Pos2::new(line1_rect.left() + 12.0 * char_w, line1_rect.center().y);
    drag_across(&ctx, &mut model, &mut rt, p1, p2, &mut t);
    assert!(
        !ctx.text_edit_focused(),
        "dragging in editor must surrender TextEdit focus from Find bar"
    );
    assert_eq!(active_doc(&model).selected_text().as_deref(), Some("line "));

    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::Key {
            key: egui::Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        t,
    );
    assert_eq!(
        active_doc(&model).line_content(1),
        "second here",
        "Backspace after drag-selecting in editor must edit the document, not the Find input"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn terminal_fast_swipe_cell_bounds_and_search_blocking() {
    let (settings, dir, _model) = temp_repo("term-drag-reg", &[]);
    let pane_id = 42u64;
    let session = lazecode_terminal::spawn(lazecode_terminal::SpawnOptions {
        cols: 40,
        rows: 8,
        cwd: dir.clone(),
        ..Default::default()
    })
    .expect("spawn terminal");

    let mut snap = lazecode_terminal::Snapshot {
        rows: 8,
        cols: 40,
        cells: vec![lazecode_terminal::CellData::default(); 8 * 40],
        ..Default::default()
    };
    for (col, ch) in "abcdefg".chars().enumerate() {
        snap.cells[col].ch = ch;
    }
    let mut selection: Option<lazecode_ui::runtime::TermSelection> = None;
    let mut search = lazecode_ui::runtime::TermSearchState::default();
    let mut resize = lazecode_ui::runtime::TermResizeGate::default();
    let mut preedit = String::new();
    let mut wheel = 0.0;
    let mut graphics = lazecode_ui::terminal::GraphicsCache::default();
    let theme = lazecode_ui::theme::Theme::for_settings(&settings);
    let term_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(480.0, 220.0));
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let line_h = (13.0f32 * 1.36).round().max(12.0);
    let inner_left = term_rect.left() + 8.0;
    let row0_y = term_rect.top() + 6.0 + line_h * 0.5;

    let mut run_term = |events: Vec<Event>,
                        t: f64,
                        selection: &mut Option<lazecode_ui::runtime::TermSelection>,
                        search: &mut lazecode_ui::runtime::TermSearchState| {
        let mut viewports = egui::ViewportIdMap::default();
        viewports.insert(
            ViewportId::ROOT,
            ViewportInfo {
                native_pixels_per_point: Some(SCALE),
                inner_rect: Some(term_rect),
                outer_rect: Some(term_rect),
                focused: Some(true),
                ..Default::default()
            },
        );
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(term_rect),
                viewports,
                time: Some(t),
                events,
                ..Default::default()
            },
            |ui| {
                lazecode_ui::terminal::draw(
                    ui,
                    &session,
                    &mut snap,
                    selection,
                    search,
                    &mut resize,
                    true,
                    &mut preedit,
                    &mut wheel,
                    &mut graphics,
                    false,
                    &theme,
                    term_rect,
                    pane_id,
                    13.0,
                    false,
                );
            },
        );
        output.textures_delta.clear();
    };

    run_term(Vec::new(), 0.5, &mut selection, &mut search);
    let char_w =
        lazecode_ui::widgets::char_width(&ctx, lazecode_ui::theme::terminal_font(13.0)).max(5.0);

    // 1. Fast 2-frame swipe from right half of cell 0 (`0.75 * char_w`) to middle of cell 4 (`4.4 * char_w`).
    let start = Pos2::new(inner_left + 0.75 * char_w, row0_y);
    let end = Pos2::new(inner_left + 4.4 * char_w, row0_y);
    run_term(
        vec![
            Event::PointerMoved(start),
            Event::PointerButton {
                pos: start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        0.55,
        &mut selection,
        &mut search,
    );
    run_term(
        vec![
            Event::PointerMoved(end),
            Event::PointerButton {
                pos: end,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        0.60,
        &mut selection,
        &mut search,
    );
    let sel = selection.expect("2-frame fast swipe must preserve terminal selection");
    let (s, e) = sel.normalised();
    assert_eq!(
        (s.1, e.1),
        (0, 4),
        "terminal cell selection must cover cells under pointer [0..=4]"
    );

    // 2. Clicking empty background of terminal search bar must NOT clear the terminal selection.
    search.open_bar();
    run_term(Vec::new(), 0.65, &mut selection, &mut search);
    // Search panel is at (rect.right() - 322, rect.top() + 6, 310x36); top-right border padding at x=rect.right()-120, y=top+8 is non-button panel background.
    let search_bg = Pos2::new(term_rect.right() - 102.0, term_rect.top() + 9.0);
    run_term(
        vec![
            Event::PointerMoved(search_bg),
            Event::PointerButton {
                pos: search_bg,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: search_bg,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        0.70,
        &mut selection,
        &mut search,
    );
    assert!(
        selection.is_some(),
        "clicking terminal search bar background must not clear terminal selection"
    );

    session.kill();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scrollbar_starts_dragging_immediately_and_ignores_secondary_button() {
    let ctx = egui::Context::default();
    let settings = Settings::default();
    let theme = lazecode_ui::theme::Theme::for_settings(&settings);
    let track = Rect::from_min_size(Pos2::new(190.0, 0.0), Vec2::new(8.0, 200.0));
    let mut offset = 0.0f32;

    let run_scroll = |events: Vec<Event>, t: f64, offset: &mut f32| -> bool {
        let mut changed = false;
        let mut out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 200.0))),
                time: Some(t),
                events,
                ..Default::default()
            },
            |ui| {
                changed = lazecode_ui::widgets::scrollbar(ui, track, 1000.0, 200.0, offset, &theme);
            },
        );
        out.textures_delta.clear();
        changed
    };

    run_scroll(Vec::new(), 0.1, &mut offset);
    let thumb_center = Pos2::new(track.center().x, 12.0);
    run_scroll(
        vec![
            Event::PointerMoved(thumb_center),
            Event::PointerButton {
                pos: thumb_center,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        0.15,
        &mut offset,
    );
    // Small 3pt drag (<6pt click threshold) must still scroll immediately with Sense::drag().
    let moved = Pos2::new(thumb_center.x, thumb_center.y + 3.0);
    let changed = run_scroll(vec![Event::PointerMoved(moved)], 0.20, &mut offset);
    assert!(
        changed && offset > 0.0,
        "scrollbar thumb must respond immediately to a 3pt primary drag; changed={changed}, offset={offset}"
    );
    let after_primary = offset;
    run_scroll(
        vec![Event::PointerButton {
            pos: moved,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        0.25,
        &mut offset,
    );

    // Secondary button drag must not move the scrollbar.
    let sec_start = Pos2::new(track.center().x, moved.y);
    let sec_end = Pos2::new(track.center().x, moved.y + 20.0);
    run_scroll(
        vec![
            Event::PointerMoved(sec_start),
            Event::PointerButton {
                pos: sec_start,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        0.30,
        &mut offset,
    );
    let sec_changed = run_scroll(vec![Event::PointerMoved(sec_end)], 0.35, &mut offset);
    assert!(
        !sec_changed && (offset - after_primary).abs() < 0.001,
        "secondary drag must not move scrollbar"
    );
}

#[test]
fn tree_secondary_drag_does_not_start_file_move() {
    let (settings, dir, mut model) = temp_repo("tree-sec-drag", &[("a.rs", "fn a() {}\n")]);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = lazecode_core::SidebarView::Files;
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();

    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let sidebar = layout.sidebar.expect("sidebar");
    let row_rect = find_editor_line_rect(&out, sidebar, "a.rs");
    let start = row_rect.center();
    let end = start + Vec2::new(0.0, 20.0);

    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(start),
            Event::PointerButton {
                pos: start,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        0.55,
    );
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(end)],
        0.60,
    );
    assert!(
        rt.tree_drag_paths.is_none(),
        "secondary-button drag on file tree must not start drag-and-drop move"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editor_shift_reverse_double_click_autoscroll_and_collapsed_drag() {
    let lines: String = (0..120)
        .map(|i| format!("word_{i:03} alpha beta gamma\n"))
        .collect();
    let (settings, dir, mut model) = temp_repo("editor-more-cases", &[("main.rs", &lines)]);
    let tab_id = model.projects[0]
        .open_file(dir.join("main.rs"), &settings)
        .expect("open file");
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);

    let mut t = 0.5;
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t);
    t += 0.05;
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let line0_rect = find_editor_line_rect(&out, layout.editor, "word_000 alpha beta gamma");
    let line2_rect = find_editor_line_rect(&out, layout.editor, "word_002 alpha beta gamma");
    let char_w = line0_rect.width() / "word_000 alpha beta gamma".len() as f32;

    // 1. Reverse drag (bottom-right to top-left): line 2 col 14 ("alpha" end) -> line 0 col 9 ("alpha" start).
    let rev_start = Pos2::new(line2_rect.left() + 14.0 * char_w, line2_rect.center().y);
    let rev_end = Pos2::new(line0_rect.left() + 9.0 * char_w, line0_rect.center().y);
    drag_across(&ctx, &mut model, &mut rt, rev_start, rev_end, &mut t);
    assert_eq!(
        active_doc(&model).selected_text().as_deref(),
        Some("alpha beta gamma\nword_001 alpha beta gamma\nword_002 alpha")
    );

    // 2. Click at (0, 9) then Shift+Drag from (0, 15) to (0, 19) extends from (0, 9).
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(rev_end),
            Event::PointerButton {
                pos: rev_end,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: rev_end,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
        t,
    );
    t += 0.05;
    let shift_start = Pos2::new(line0_rect.left() + 15.0 * char_w, line0_rect.center().y);
    let shift_end = Pos2::new(line0_rect.left() + 19.0 * char_w, line0_rect.center().y);
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::ModifiersChanged(Modifiers::SHIFT),
            Event::PointerMoved(shift_start),
            Event::PointerButton {
                pos: shift_start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::SHIFT,
            },
        ],
        t,
    );
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(shift_end)],
        t,
    );
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerButton {
                pos: shift_end,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::SHIFT,
            },
            Event::ModifiersChanged(Modifiers::NONE),
        ],
        t,
    );
    t += 0.05;
    assert_eq!(
        active_doc(&model).selected_text().as_deref(),
        Some("alpha beta")
    );

    // 3. Double-click selects word without being wiped by press/click.
    t += 0.6;
    let word_pos = Pos2::new(line0_rect.left() + 11.0 * char_w, line0_rect.center().y);
    for _ in 0..2 {
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            vec![
                Event::PointerMoved(word_pos),
                Event::PointerButton {
                    pos: word_pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: word_pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            t,
        );
        t += 0.05;
    }
    assert_eq!(
        active_doc(&model).selected_text().as_deref(),
        Some("alpha"),
        "double-click must select the clicked word"
    );

    // 4. Dragging out and back to the exact press origin cleans up collapsed Selection.
    let mid = Pos2::new(line0_rect.left() + 20.0 * char_w, line0_rect.center().y);
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(word_pos),
            Event::PointerButton {
                pos: word_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        t,
    );
    t += 0.05;
    let _ = draw_frame(&ctx, &mut model, &mut rt, vec![Event::PointerMoved(mid)], t);
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(word_pos)],
        t,
    );
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerButton {
            pos: word_pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        t,
    );
    t += 0.05;
    assert!(
        active_doc(&model).selection.is_none(),
        "drag returning to press origin must clear collapsed selection on release"
    );

    // 5. Dragging below the bottom of the editor viewport auto-scrolls down.
    let below = Pos2::new(
        line0_rect.left() + 5.0 * char_w,
        layout.editor.bottom() + 40.0,
    );
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(word_pos),
            Event::PointerButton {
                pos: word_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        t,
    );
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(below)],
        t,
    );
    t += 0.05;
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t);
    t += 0.05;
    assert!(
        active_doc(&model).scroll_line > 0.0,
        "dragging past bottom edge must auto-scroll editor downward"
    );
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerButton {
            pos: below,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        t,
    );

    let _ = std::fs::remove_dir_all(&dir);
}
