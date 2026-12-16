//! Regression: the editor's caret, selection blocks and click mapping must
//! follow the glyph advances the font actually renders. CJK glyphs are
//! narrower than two monospace cells on macOS (PingFang/Hiragino fallbacks),
//! so grid-based cursor x positions left a growing "phantom spaces" gap
//! between the end of Chinese text and the caret.

use std::collections::HashSet;

use egui::{
    Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, ViewportId, ViewportInfo,
};
use lazecode_core::{AppModel, ProjectState, Settings, TabKind, UiState};
use lazecode_ui::UiRuntime;

const W: f32 = 1440.0;
const H: f32 = 900.0;
const SCALE: f32 = 2.0;
const TEXT: &str = "商品资料：双肩包，黑色";

fn model(settings: &Settings) -> AppModel {
    AppModel {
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
    }
}

fn frame(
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
        |ui| lazecode_ui::app_ui::draw(ui, model, rt),
    );
    output.textures_delta.clear();
    rt.ime_focus_seen = output.platform_output.ime.is_some();
    output
}

fn walk_shapes(shape: &egui::Shape, visit: &mut impl FnMut(&egui::Shape)) {
    visit(shape);
    if let egui::Shape::Vec(list) = shape {
        for child in list {
            walk_shapes(child, visit);
        }
    }
}

#[test]
fn cjk_caret_sits_at_rendered_text_end_without_phantom_spaces() {
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let dir = std::env::temp_dir().join(format!(
        "lazecode-ui-cjk-caret-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("note.txt");
    std::fs::write(&path, TEXT).unwrap();

    let mut model = model(&settings);
    let project = ProjectState::open(dir.clone(), &settings, None).expect("open project");
    model.projects.push(project);
    model.active_project = Some(0);
    let tab_id = model.projects[0]
        .open_file(path.clone(), &settings)
        .expect("open file");
    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);

    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);
    let mut t = 0.1;
    frame(&ctx, &mut model, &mut rt, Vec::new(), t);

    // Put the caret at the end of the line through the real key path.
    t += 0.05;
    let output = frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::Key {
            key: Key::End,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        t,
    );

    let TabKind::File(file) = &model.projects[0].tab_by_id(tab_id).unwrap().kind else {
        panic!("expected a file tab");
    };
    assert_eq!(file.doc.cursor.col, TEXT.chars().count());

    let mut text_end: Option<(f32, Rect)> = None;
    let mut caret: Option<Rect> = None;
    for clipped in &output.shapes {
        walk_shapes(&clipped.shape, &mut |shape| match shape {
            egui::Shape::Text(tshape) if tshape.galley.text() == TEXT => {
                let rect = tshape.visual_bounding_rect();
                text_end = Some((tshape.pos.x + tshape.galley.size().x, rect));
            }
            egui::Shape::Rect(r)
                if r.rect.width() <= 2.5
                    && r.rect.height() >= 14.0
                    && text_end.is_some_and(|(_, line)| {
                        r.rect.top() <= line.center().y && r.rect.bottom() >= line.center().y
                    }) =>
            {
                caret = Some(r.rect);
            }
            _ => {}
        });
    }
    let (text_right, text_rect) = text_end.expect("editor text shape for the CJK line");
    let caret = caret.expect("visible editor caret");

    let gap = caret.left() - text_right;
    assert!(
        gap.abs() <= 1.5,
        "caret must sit at the rendered end of the CJK line, not {gap:+.1}px after it (text right {text_right}, caret {})",
        caret.left()
    );

    // Hit-testing uses the same measured boundaries: clicking in the right
    // half of the first CJK glyph places the caret after it, and clicking at
    // the rendered end of the line places it at the end (the old grid hit
    // test stopped two characters short).
    let text_left = text_rect.left();
    let line_y = text_rect.center().y;
    let click = |x: f32| {
        let pos = Pos2::new(x, line_y);
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    t += 0.05;
    frame(&ctx, &mut model, &mut rt, click(text_left + 10.0), t);
    let TabKind::File(file) = &model.projects[0].tab_by_id(tab_id).unwrap().kind else {
        panic!("expected a file tab");
    };
    assert_eq!(file.doc.cursor.col, 1, "right half of the first glyph");

    t += 0.05;
    frame(&ctx, &mut model, &mut rt, click(text_right - 1.0), t);
    let TabKind::File(file) = &model.projects[0].tab_by_id(tab_id).unwrap().kind else {
        panic!("expected a file tab");
    };
    assert_eq!(
        file.doc.cursor.col,
        TEXT.chars().count(),
        "clicking the rendered line end places the caret at the end"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
