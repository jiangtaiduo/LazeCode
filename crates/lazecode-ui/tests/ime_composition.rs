//! Regression: Simplified Chinese IME composition must not leak candidate
//! keys or raw-composition syllable spaces into the editor buffer. A leaked
//! Space after each candidate used to append undeletable trailing spaces.

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Event, ImeEvent, Key, Modifiers, Pos2, RawInput, Rect, Vec2, ViewportId, ViewportInfo};
use lazecode_core::{AppModel, ProjectState, Settings, TabKind, UiState};
use lazecode_ui::UiRuntime;

const W: f32 = 1440.0;
const H: f32 = 900.0;
const SCALE: f32 = 2.0;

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
) {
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
    let raw = RawInput {
        screen_rect: Some(rect),
        viewports,
        time: Some(t),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(raw, |ui| {
        lazecode_ui::app_ui::draw(ui, model, rt);
    });
    output.textures_delta.clear();
    // Mirrors LazeApp::render: the next frame's IME filter knows whether a
    // surface asked egui for IME input.
    rt.ime_focus_seen = output.platform_output.ime.is_some();
}

fn preedit(text: &str) -> Event {
    Event::Ime(ImeEvent::Preedit {
        text: text.to_string(),
        active_range_chars: None,
    })
}

fn key(key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn fixture(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lazecode-ui-ime-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir.canonicalize().unwrap_or(dir)
}

#[test]
fn chinese_ime_composition_never_inserts_leaked_spaces_or_keys() {
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let dir = fixture("pinyin");
    let path = dir.join("note.txt");
    std::fs::write(&path, "").unwrap();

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
    let mut t = 1.0;
    frame(&ctx, &mut model, &mut rt, Vec::new(), t);
    assert!(rt.ime_focus_seen, "focused editor must keep the IME on");

    // While composing, candidate digits, Space, Backspace and Text belong to
    // the IME and must not touch the buffer.
    t += 0.05;
    frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            preedit("ni hao"),
            key(Key::Num1, true),
            Event::Text("1".into()),
            key(Key::Space, true),
            Event::Text(" ".into()),
            key(Key::Backspace, true),
        ],
        t,
    );

    // Candidate confirmed with Space: macOS can forward that same Space as a
    // leaked KeyboardInput right after the Commit.
    t += 0.05;
    frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            preedit(""),
            Event::Ime(ImeEvent::Commit("你好".into())),
            key(Key::Space, true),
            Event::Text(" ".into()),
            key(Key::Space, false),
        ],
        t,
    );

    // Next word: a leaked Backspace/Text while composing must not delete the
    // committed text or insert stray letters.
    t += 0.05;
    frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            preedit("shi jie"),
            key(Key::Backspace, true),
            Event::Text("x".into()),
            key(Key::Space, true),
            Event::Text(" ".into()),
        ],
        t,
    );
    t += 0.05;
    frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            preedit(""),
            Event::Ime(ImeEvent::Commit("世界".into())),
            key(Key::Space, true),
            Event::Text(" ".into()),
        ],
        t,
    );

    // Raw pinyin commit (input-source switch / Enter): rendered syllable
    // separators must not reach the buffer.
    t += 0.05;
    frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            preedit("ce shi"),
            preedit(""),
            Event::Ime(ImeEvent::Commit("ce shi".into())),
        ],
        t,
    );

    let TabKind::File(file) = &model.projects[0].tab_by_id(tab_id).unwrap().kind else {
        panic!("expected a file tab");
    };
    assert_eq!(file.doc.text(), "你好世界ceshi");

    let _ = std::fs::remove_dir_all(&dir);
}
