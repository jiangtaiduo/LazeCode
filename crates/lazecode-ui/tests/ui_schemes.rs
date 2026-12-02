//! Multi-scheme UI integration checks: verifies all four UI schemes render
//! full frames cleanly across light/dark modes, welcome/editor/git/zen states,
//! and can be switched interactively in Settings → Appearance.

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Event, Key, Modifiers, Pos2, RawInput, Rect, Vec2, ViewportId, ViewportInfo};
use lazecode_core::{
    AppModel, Language, PanelTab, ProjectState, Settings, SidebarView, ThemeMode, UiScheme, UiState,
};
use lazecode_ui::UiRuntime;

const W: f32 = 1440.0;
const H: f32 = 900.0;
const SCALE: f32 = 2.0;

fn ensure_temp_config_dir() {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let path = std::env::temp_dir().join(format!("lazecode-ui-schemes-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&path);
        std::env::set_var("LAZECODE_CONFIG_DIR", &path);
        path
    });
    let _ = dir;
}

fn empty_model(settings: &Settings) -> AppModel {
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

fn draw_frame(
    ctx: &egui::Context,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    events: Vec<Event>,
    t: f64,
) -> usize {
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
    let shapes = output.shapes.len();
    output.textures_delta.clear();
    shapes
}

fn click(pos: Pos2) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn all_four_schemes_render_full_workspace_and_welcome_cleanly() {
    let repo_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for scheme in UiScheme::ALL {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let settings = Settings {
                lsp_enabled: false,
                theme: mode,
                ui_scheme: scheme,
                language: Language::Chinese,
                ..Settings::default()
            };

            // 1. Welcome state
            let mut welcome_model = empty_model(&settings);
            let mut rt = UiRuntime::default();
            let ctx = egui::Context::default();
            lazecode_ui::install_fonts(&ctx, &settings);
            let welcome_shapes = draw_frame(&ctx, &mut welcome_model, &mut rt, Vec::new(), 0.1);
            assert!(
                welcome_shapes > 30,
                "{} {:?} welcome drew too few shapes: {welcome_shapes}",
                scheme.id(),
                mode
            );

            // 2. Full open project with editor tab + sidebar + git panel + Zen toggle
            let mut app = empty_model(&settings);
            let mut project =
                ProjectState::open(repo_dir.clone(), &settings, None).expect("open crate dir");
            let _ = project.open_file(repo_dir.join("Cargo.toml"), &settings);
            app.projects.push(project);
            app.active_project = Some(0);
            app.ui.sidebar_visible = true;
            app.ui.sidebar_view = SidebarView::Files;
            app.ui.panel_visible = true;
            app.ui.panel_tab = PanelTab::Git;
            let mut rt = UiRuntime::default();
            let ctx = egui::Context::default();
            lazecode_ui::install_fonts(&ctx, &settings);

            let workspace_shapes = draw_frame(&ctx, &mut app, &mut rt, Vec::new(), 0.2);
            assert!(
                workspace_shapes > 80,
                "{} {:?} workspace drew too few shapes: {workspace_shapes}",
                scheme.id(),
                mode
            );

            app.ui.zen_mode = true;
            let zen_shapes = draw_frame(&ctx, &mut app, &mut rt, Vec::new(), 0.3);
            assert!(
                zen_shapes > 40,
                "{} {:?} zen mode drew too few shapes: {zen_shapes}",
                scheme.id(),
                mode
            );
        }
    }
}

#[test]
fn settings_appearance_allows_clicking_all_four_ui_schemes() {
    ensure_temp_config_dir();
    assert_eq!(Settings::default().ui_scheme, UiScheme::InkSanctuary);
    assert_eq!(UiScheme::ALL[0], UiScheme::InkSanctuary);

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut app = empty_model(&settings);
    let mut rt = UiRuntime::default();
    rt.settings_open = true;
    app.ui.settings_section = 0;

    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);
    draw_frame(&ctx, &mut app, &mut rt, Vec::new(), 0.1);

    // Settings panel is 800x560 centered on 1440x900:
    // panel.left = 320, panel.top = 170; content.left = 320+214 = 534, content.top = 200;
    // scroll body top = 252; scheme grid top = 274, card_w ~ 248, card_h = 88, gap = 10.
    // Top-left card (InkSanctuary) center ~ (650, 318)
    // Top-right card (PrecisionCockpit) center ~ (880, 318)
    // Bottom-left card (CupertinoCraft) center ~ (650, 416)
    // Bottom-right card (FloatingBento) center ~ (880, 416)
    let ink_pos = Pos2::new(650.0, 318.0);
    let cockpit_pos = Pos2::new(880.0, 318.0);
    let cupertino_pos = Pos2::new(650.0, 416.0);
    let bento_pos = Pos2::new(880.0, 416.0);

    draw_frame(&ctx, &mut app, &mut rt, click(cockpit_pos), 0.2);
    assert_eq!(app.settings.ui_scheme, UiScheme::PrecisionCockpit);

    draw_frame(&ctx, &mut app, &mut rt, click(cupertino_pos), 0.3);
    assert_eq!(app.settings.ui_scheme, UiScheme::CupertinoCraft);

    draw_frame(&ctx, &mut app, &mut rt, click(bento_pos), 0.4);
    assert_eq!(app.settings.ui_scheme, UiScheme::FloatingBento);

    draw_frame(&ctx, &mut app, &mut rt, click(ink_pos), 0.5);
    assert_eq!(app.settings.ui_scheme, UiScheme::InkSanctuary);
}

#[test]
fn command_palette_can_switch_ui_schemes() {
    ensure_temp_config_dir();
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut app = empty_model(&settings);
    let mut rt = UiRuntime::default();
    rt.open_palette();
    app.ui.command_palette_open = true;

    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);
    draw_frame(&ctx, &mut app, &mut rt, Vec::new(), 0.1);
    draw_frame(
        &ctx,
        &mut app,
        &mut rt,
        vec![Event::Text("Floating Bento".to_string())],
        0.2,
    );
    draw_frame(
        &ctx,
        &mut app,
        &mut rt,
        vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        0.3,
    );
    assert_eq!(app.settings.ui_scheme, UiScheme::FloatingBento);
    assert!(!app.ui.command_palette_open);
}
