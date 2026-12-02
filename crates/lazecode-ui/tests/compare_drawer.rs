//! Regression tests for the Compare Changes drawer (`sidebar/compare.rs`).

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Event, Modifiers, Pos2, RawInput, Rect, Vec2, ViewportId, ViewportInfo};
use lazecode_core::{
    AppModel, Command, CompareSession, ProjectState, Settings, SidebarView, UiState,
};
use lazecode_git::CompareFile;
use lazecode_ui::UiRuntime;

const W: f32 = 1440.0;
const H: f32 = 900.0;
const SCALE: f32 = 2.0;

fn setup_compare_model(name: &str, files: Vec<CompareFile>) -> (Settings, AppModel) {
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let dir = std::env::temp_dir().join(format!(
        "lazecode-ui-compare-drawer-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture dir");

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

    let project = ProjectState::open(PathBuf::from(&dir), &settings, None).expect("open project");
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Compare;

    let nav_order = lazecode_core::model::compare_nav_order(&files);
    model.projects[0].compare_session = Some(CompareSession {
        from: "07b12f08e3fb75939cca7e675163636b6ab1fe60".into(),
        to: "e177e7b73f26678573d649eb6dcaf7ef38248f7c".into(),
        local: false,
        minimized: false,
        loading: false,
        files,
        nav_order,
        group_by_dir: true,
        selected: None,
        root_expanded: true,
        collapsed: HashSet::new(),
    });
    (settings, model)
}

fn frame(
    ctx: &egui::Context,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    events: Vec<Event>,
    t: f64,
) -> (egui::Id, Vec<egui::epaint::ClippedShape>) {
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
    let mut root_scope = None;
    let mut output = ctx.run_ui(
        RawInput {
            screen_rect: Some(rect),
            viewports,
            time: Some(t),
            events,
            ..Default::default()
        },
        |ui| {
            root_scope = Some(ui.scope_id());
            lazecode_ui::app_ui::draw(ui, model, rt);
        },
    );
    output.textures_delta.clear();
    (root_scope.expect("root scope"), output.shapes)
}

fn click_events(pos: Pos2) -> Vec<Event> {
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

fn compare_scroll_offset(ctx: &egui::Context, root_scope: egui::Id) -> f32 {
    let id = root_scope
        .with(egui::IdSalt::new("compare-drawer-scroll"))
        .with(egui::IdSalt::new("compare-drawer-tree"));
    egui::scroll_area::State::load(ctx, id)
        .expect("compare-drawer scroll area present")
        .clamped_offset()
        .y
}

fn has_duplicate_id_warning(shapes: &[egui::epaint::ClippedShape]) -> bool {
    fn check_shape(shape: &egui::epaint::Shape) -> bool {
        match shape {
            egui::epaint::Shape::Text(text) => text.galley.text().contains("use of widget ID"),
            egui::epaint::Shape::Vec(vec) => vec.iter().any(check_shape),
            _ => false,
        }
    }
    shapes.iter().any(|cs| check_shape(&cs.shape))
}

#[test]
fn compare_drawer_double_click_does_not_scroll_list_to_center() {
    // Enough files so row ~22 sits near the bottom of the viewport and well
    // below vertical center (centering would push scroll_offset well above 0).
    let files: Vec<CompareFile> = (0..60)
        .map(|i| CompareFile {
            path: format!("src/f{i:02}.rs"),
            status: 'M',
            additions: 3,
            deletions: 1,
        })
        .collect();
    let (settings, mut app) = setup_compare_model("dblclick-no-center", files);
    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);

    let sidebar =
        lazecode_ui::app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &app)
            .sidebar
            .expect("visible sidebar");

    // Initial layout pass (drawer header 34 + toolbar 28 + root 26 + dir 'src' 24,
    // plus item_spacing.y between rows in ScrollArea).
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.5);

    // Row around y = sidebar.bottom() - 160 sits well below vertical center
    // (~250px below midpoint) while still fully inside the viewport.
    let target_pos = Pos2::new(sidebar.left() + 80.0, sidebar.bottom() - 160.0);
    assert!(
        target_pos.y > sidebar.center().y + 150.0,
        "target row must sit well below vertical center to catch auto-centering"
    );

    // Simulate two quick clicks (double-click) at the visible row.
    frame(&ctx, &mut app, &mut rt, click_events(target_pos), 0.60);
    frame(&ctx, &mut app, &mut rt, click_events(target_pos), 0.70);

    let selected = app.projects[0]
        .compare_session
        .as_ref()
        .and_then(|s| s.selected.clone())
        .expect("double-click must select the clicked file");
    assert!(
        app.commands.iter().any(
            |cmd| matches!(cmd, Command::OpenCompareCommitsDiff { path, .. } if path == &selected)
        ),
        "double-click must queue OpenCompareCommitsDiff for {selected}"
    );

    // Subsequent idle frames must keep the scroll position unchanged instead of
    // auto-centering the newly opened file.
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.75);
    let (root_scope, _) = frame(&ctx, &mut app, &mut rt, Vec::new(), 0.80);
    assert_eq!(
        compare_scroll_offset(&ctx, root_scope),
        0.0,
        "double-clicking a changed file must not auto-scroll the list toward center"
    );

    // Scroll down partway and let egui's smooth wheel interpolation settle.
    frame(
        &ctx,
        &mut app,
        &mut rt,
        vec![
            Event::PointerMoved(sidebar.center()),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0.0, -320.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            },
        ],
        0.90,
    );
    for step in 1..=10 {
        frame(
            &ctx,
            &mut app,
            &mut rt,
            Vec::new(),
            0.90 + step as f64 * 0.05,
        );
    }
    let (root_scope, _) = frame(&ctx, &mut app, &mut rt, Vec::new(), 1.45);
    let scrolled = compare_scroll_offset(&ctx, root_scope);
    assert!(
        scrolled > 100.0,
        "expected list to scroll down, got {scrolled}"
    );

    let second_target = Pos2::new(sidebar.left() + 80.0, sidebar.top() + 34.0 + 28.0 + 48.0);
    frame(&ctx, &mut app, &mut rt, click_events(second_target), 1.55);
    frame(&ctx, &mut app, &mut rt, click_events(second_target), 1.65);
    frame(&ctx, &mut app, &mut rt, Vec::new(), 1.75);
    let (root_scope, _) = frame(&ctx, &mut app, &mut rt, Vec::new(), 1.85);
    assert_eq!(
        compare_scroll_offset(&ctx, root_scope),
        scrolled,
        "double-clicking after scrolling must not jump the row to vertical center"
    );
}

#[test]
fn compare_drawer_sibling_module_files_emit_no_duplicate_widget_ids() {
    let files = vec![
        CompareFile {
            path: "crates/lazecode-ui/src/overlays.rs".into(),
            status: 'M',
            additions: 7,
            deletions: 46,
        },
        CompareFile {
            path: "crates/lazecode-ui/src/overlays/conflict_tool.rs".into(),
            status: 'M',
            additions: 10,
            deletions: 12,
        },
        CompareFile {
            path: "crates/lazecode-ui/src/overlays/dialogs.rs".into(),
            status: 'M',
            additions: 4,
            deletions: 2,
        },
        CompareFile {
            path: "crates/lazecode-ui/src/overlays/dialogs/branch.rs".into(),
            status: 'M',
            additions: 25,
            deletions: 4,
        },
        CompareFile {
            path: "crates/lazecode-ui/src/overlays/menus.rs".into(),
            status: 'M',
            additions: 0,
            deletions: 3,
        },
        CompareFile {
            path: "crates/lazecode-ui/src/overlays/menus/log.rs".into(),
            status: 'M',
            additions: 23,
            deletions: 32,
        },
    ];
    let (settings, mut app) = setup_compare_model("no-dup-ids", files);
    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);

    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.5);
    let (_root_scope, shapes) = frame(&ctx, &mut app, &mut rt, Vec::new(), 0.6);
    assert!(
        !has_duplicate_id_warning(&shapes),
        "module files alongside sibling directories must not emit duplicate egui widget IDs"
    );
}
