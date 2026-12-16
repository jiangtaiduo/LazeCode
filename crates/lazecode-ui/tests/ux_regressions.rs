//! Regressions for tab bar wheel/drag, Compare Branches context menus,
//! cross-region focus clearing (Option 5A), and cursor blink scheduling.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use egui::{
    vec2, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput,
    Rect, TouchPhase, Vec2, ViewportId, ViewportInfo,
};
use lazecode_core::{
    AppModel, Command, CompareBranchesState, CompareDetail, GitSubtab, PaneSplit, PanelTab,
    ProjectState, Settings, SidebarView, UiState,
};
use lazecode_git::{
    BranchInfo, Change, ChangeKind, CommitInfo, CompareBranches, CompareFile, RepoSnapshot,
};
use lazecode_terminal::{CursorShape, CursorView, SessionKind, Snapshot};
use lazecode_ui::runtime::{ActiveListRegion, CommitTab, MenuKind};
use lazecode_ui::{app_ui, install_fonts, UiRuntime};

const W: f32 = 1440.0;
const H: f32 = 900.0;
const SCALE: f32 = 2.0;

fn base_model(settings: &Settings) -> AppModel {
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

fn temp_repo(tag: &str, files: &[(&str, &str)]) -> (Settings, PathBuf, AppModel) {
    // `AppModel` persists `workspace.toml` under `Settings::config_dir()`; keep it
    // out of the developer's real config so running tests cannot clobber it.
    static CONFIG: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let path =
            std::env::temp_dir().join(format!("lazecode-ux-reg-config-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&path);
        std::env::set_var("LAZECODE_CONFIG_DIR", &path);
        path
    });
    let _ = &*CONFIG;
    let dir = std::env::temp_dir().join(format!(
        "lazecode-ux-reg-{tag}-{}",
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
    let mut model = base_model(&settings);
    let project = ProjectState::open(dir.clone(), &settings, None).expect("open project");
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
    focused: bool,
) -> (egui::Id, egui::FullOutput) {
    draw_frame_with_fullscreen(ctx, model, rt, events, t, focused, false)
}

fn draw_frame_with_fullscreen(
    ctx: &egui::Context,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    events: Vec<Event>,
    t: f64,
    focused: bool,
    fullscreen: bool,
) -> (egui::Id, egui::FullOutput) {
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H));
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(
        ViewportId::ROOT,
        ViewportInfo {
            native_pixels_per_point: Some(SCALE),
            inner_rect: Some(rect),
            outer_rect: Some(rect),
            focused: Some(focused),
            fullscreen: Some(fullscreen),
            ..Default::default()
        },
    );
    let mut root_scope = egui::Id::NULL;
    let mut output = ctx.run_ui(
        RawInput {
            screen_rect: Some(rect),
            viewports,
            time: Some(t),
            events,
            ..Default::default()
        },
        |ui| {
            root_scope = ui.scope_id();
            app_ui::draw(ui, model, rt);
        },
    );
    output.textures_delta.clear();
    (root_scope, output)
}

fn text_positions(output: &egui::FullOutput) -> Vec<(String, Pos2, Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Pos2, Rect)>) {
        match shape {
            egui::Shape::Text(text) => {
                let rect = text.visual_bounding_rect();
                out.push((text.galley.text().to_string(), text.pos, rect));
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

fn find_text_center(output: &egui::FullOutput, needle: &str) -> Option<Pos2> {
    text_positions(output)
        .into_iter()
        .find(|(text, _, _)| text == needle)
        .map(|(_, pos, rect)| {
            if rect.width() > 0.0 && rect.height() > 0.0 {
                rect.center()
            } else {
                pos + vec2(12.0, 6.0)
            }
        })
}

fn find_text_in_rect(
    output: &egui::FullOutput,
    bounds: Rect,
    needle: &str,
) -> Option<(Pos2, Rect)> {
    text_positions(output)
        .into_iter()
        .find(|(text, pos, rect)| {
            let center = if rect.width() > 0.0 && rect.height() > 0.0 {
                rect.center()
            } else {
                *pos + vec2(12.0, 6.0)
            };
            bounds.contains(center) && text.contains(needle)
        })
        .map(|(_, pos, rect)| {
            let center = if rect.width() > 0.0 && rect.height() > 0.0 {
                rect.center()
            } else {
                pos + vec2(12.0, 6.0)
            };
            (center, rect)
        })
}

fn find_text_containing(output: &egui::FullOutput, needle: &str) -> Option<(Pos2, Rect)> {
    text_positions(output)
        .into_iter()
        .find(|(text, _, _)| text.contains(needle))
        .map(|(_, pos, rect)| {
            let center = if rect.width() > 0.0 && rect.height() > 0.0 {
                rect.center()
            } else {
                pos + vec2(12.0, 6.0)
            };
            (center, rect)
        })
}

fn region_scroll_id(root_scope: egui::Id, region: &'static str, area: egui::IdSalt) -> egui::Id {
    root_scope.with(egui::IdSalt::new(region)).with(area)
}

fn scroll_offset_x(ctx: &egui::Context, id: egui::Id) -> f32 {
    egui::scroll_area::State::load(ctx, id)
        .expect("horizontal scroll state")
        .clamped_offset()
        .x
}

fn click_at(pos: Pos2, button: PointerButton) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos,
            button,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn wheel_at(pos: Pos2, delta: Vec2) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta,
            phase: TouchPhase::Move,
            source: MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn editor_tabbar_scrolls_without_shift_and_does_not_snap_back() {
    let files: Vec<(String, String)> = (0..18)
        .map(|i| {
            (
                format!("module_file_{i:02}.rs"),
                format!("pub fn f{i}() {{}}\n"),
            )
        })
        .collect();
    let file_refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();
    let (settings, dir, mut model) = temp_repo("editor-tab-wheel", &file_refs);
    for (rel, _) in &files {
        model.projects[0]
            .open_file(dir.join(rel), &settings)
            .expect("open file tab");
    }
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();

    let (root_scope, _) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    for step in 1..=10 {
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            Vec::new(),
            0.5 + step as f64 * 0.05,
            true,
        );
    }
    let scroll_id = region_scroll_id(
        root_scope,
        "editor-tabbar-scroll-region",
        egui::IdSalt::new(("editor-tabs-scroll", 0usize)),
    );
    let initial_x = scroll_offset_x(&ctx, scroll_id);
    assert!(
        initial_x > 100.0,
        "active rightmost tab must start scrolled right; got x={initial_x}"
    );

    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let bar_hover = Pos2::new(layout.editor.center().x, layout.editor.top() + 14.0);
    for step in 0..8 {
        let t = 1.1 + step as f64 * 0.05;
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            wheel_at(bar_hover, vec2(0.0, 3.0)),
            t,
            true,
        );
    }
    let scrolled_x = scroll_offset_x(&ctx, scroll_id);
    assert!(
        scrolled_x < initial_x - 20.0,
        "plain mouse wheel must scroll editor tab bar horizontally without Shift ({initial_x} -> {scrolled_x})"
    );

    // Subsequent idle frames let smooth wheel deceleration settle and must NOT
    // snap the scroll offset back toward the active rightmost tab.
    for step in 0..8 {
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            Vec::new(),
            1.6 + step as f64 * 0.05,
            true,
        );
    }
    let settled_x = scroll_offset_x(&ctx, scroll_id);
    assert!(
        settled_x <= scrolled_x + 1.0 && settled_x < initial_x - 20.0,
        "editor tab bar snapped back toward right ({initial_x} -> {scrolled_x} -> {settled_x})"
    );
    for step in 0..5 {
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            Vec::new(),
            2.1 + step as f64 * 0.05,
            true,
        );
    }
    let steady_x = scroll_offset_x(&ctx, scroll_id);
    assert!(
        (steady_x - settled_x).abs() < 1.0,
        "editor tab bar shifted unexpectedly after settling ({settled_x} -> {steady_x})"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn terminal_tabbar_scrolls_without_shift_and_does_not_snap_back() {
    let (settings, dir, mut model) = temp_repo("term-tab-wheel", &[("a.rs", "fn main() {}\n")]);
    model.ui.terminal_visible = true;
    for i in 0..11 {
        model.projects[0]
            .open_terminal(
                None,
                Some(format!("TermLongTitleForScrollTest-{i:02}")),
                SessionKind::Shell,
                &settings,
                None,
            )
            .expect("open terminal tab");
    }
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();

    let (root_scope, _) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    for step in 1..=10 {
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            Vec::new(),
            0.5 + step as f64 * 0.05,
            true,
        );
    }
    let scroll_id = region_scroll_id(
        root_scope,
        "term-tabbar-scroll-region",
        egui::IdSalt::new(("term-tabs-scroll", 0usize)),
    );
    let initial_x = scroll_offset_x(&ctx, scroll_id);
    assert!(
        initial_x > 100.0,
        "overflowing terminal tabs must start scrolled right to active tab; got x={initial_x}"
    );

    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let dock = layout.terminal_dock.expect("terminal dock");
    let header_hover = Pos2::new(dock.left() + dock.width() * 0.35, dock.top() + 14.0);
    for step in 0..8 {
        let t = 1.1 + step as f64 * 0.05;
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            wheel_at(header_hover, vec2(0.0, 3.0)),
            t,
            true,
        );
    }
    let scrolled_x = scroll_offset_x(&ctx, scroll_id);
    assert!(
        scrolled_x < initial_x - 20.0,
        "plain wheel must scroll terminal tabs horizontally without Shift ({initial_x} -> {scrolled_x})"
    );

    for step in 0..8 {
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            Vec::new(),
            1.6 + step as f64 * 0.05,
            true,
        );
    }
    let settled_x = scroll_offset_x(&ctx, scroll_id);
    assert!(
        settled_x <= scrolled_x + 1.0 && settled_x < initial_x - 20.0,
        "terminal tab bar snapped back toward right ({initial_x} -> {scrolled_x} -> {settled_x})"
    );
    for step in 0..5 {
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            Vec::new(),
            2.1 + step as f64 * 0.05,
            true,
        );
    }
    let steady_x = scroll_offset_x(&ctx, scroll_id);
    assert!(
        (steady_x - settled_x).abs() < 1.0,
        "terminal tab bar shifted unexpectedly after settling ({settled_x} -> {steady_x})"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn drag_to_reorder_editor_and_terminal_tabs() {
    let (settings, dir, mut model) =
        temp_repo("tab-drag", &[("a.rs", "a"), ("b.rs", "b"), ("c.rs", "c")]);
    for rel in ["a.rs", "b.rs", "c.rs"] {
        model.projects[0]
            .open_file(dir.join(rel), &settings)
            .expect("open editor tab");
    }
    model.ui.terminal_visible = true;
    for label in ["t1", "t2", "t3"] {
        model.projects[0]
            .open_terminal(
                None,
                Some(label.to_string()),
                SessionKind::Shell,
                &settings,
                None,
            )
            .expect("open terminal tab");
    }

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let (_, out0) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let editor_tabbar =
        Rect::from_min_size(layout.editor.min, Vec2::new(layout.editor.width(), 44.0));
    let dock = layout.terminal_dock.expect("terminal dock");
    let term_tabbar = Rect::from_min_size(dock.min, Vec2::new(dock.width(), 32.0));

    // Drag editor tab "a.rs" past "c.rs".
    let (a_pos, _) = find_text_in_rect(&out0, editor_tabbar, "a.rs").expect("a.rs tab label");
    let (c_pos, _) = find_text_in_rect(&out0, editor_tabbar, "c.rs").expect("c.rs tab label");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(a_pos),
            Event::PointerButton {
                pos: a_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        0.53,
        true,
    );
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(Pos2::new(a_pos.x + 12.0, a_pos.y))],
        0.56,
        true,
    );
    let drag_end = Pos2::new(c_pos.x + 60.0, a_pos.y);
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(drag_end)],
        0.59,
        true,
    );
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerButton {
            pos: drag_end,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        0.62,
        true,
    );
    let editor_order: Vec<String> = model.projects[0]
        .active_worktree_tabs()
        .map(|t| t.title().to_string())
        .collect();
    assert_eq!(editor_order, vec!["b.rs", "c.rs", "a.rs"]);

    // Drag terminal tab "t1" past "t3".
    let (_, out1) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.65, true);
    let (t1_pos, _) = find_text_in_rect(&out1, term_tabbar, "t1").expect("t1 label");
    let (t3_pos, _) = find_text_in_rect(&out1, term_tabbar, "t3").expect("t3 label");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::PointerMoved(t1_pos),
            Event::PointerButton {
                pos: t1_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
        0.68,
        true,
    );
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(Pos2::new(t1_pos.x + 12.0, t1_pos.y))],
        0.71,
        true,
    );
    let t_end = Pos2::new(t3_pos.x + 60.0, t1_pos.y);
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(t_end)],
        0.74,
        true,
    );
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerButton {
            pos: t_end,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        0.77,
        true,
    );
    let term_order: Vec<String> = model.projects[0]
        .active_worktree()
        .terminals
        .iter()
        .map(|t| t.title().to_string())
        .collect();
    assert_eq!(
        &term_order[term_order.len().saturating_sub(3)..],
        ["t2", "t3", "t1"]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compare_branches_context_menus_support_commit_actions_show_in_log_and_single_commit_get_revision(
) {
    let (settings, dir, mut model) = temp_repo("cb-ctx", &[("src/lib.rs", "pub fn x() {}\n")]);
    model.ui.sidebar_visible = false;
    model.ui.panel_visible = false;

    let c1_id = "1111111111111111111111111111111111111111".to_string();
    let c2_id = "2222222222222222222222222222222222222222".to_string();
    let c1 = CommitInfo {
        id: c1_id.clone(),
        short: "1111111".to_string(),
        message: "feat: first compare commit".to_string(),
        body: String::new(),
        author: "Alice".to_string(),
        email: "alice@example.com".to_string(),
        time: 1_700_000_100,
        parents: vec![c2_id.clone()],
        in_head: Some(true),
        refs: Vec::new(),
        lane: 0,
        lane_count: 1,
        edges: Vec::new(),
    };
    let c2 = CommitInfo {
        id: c2_id.clone(),
        short: "2222222".to_string(),
        message: "fix: second compare commit".to_string(),
        body: String::new(),
        author: "Bob".to_string(),
        email: "bob@example.com".to_string(),
        time: 1_700_000_000,
        parents: vec![],
        in_head: Some(true),
        refs: Vec::new(),
        lane: 0,
        lane_count: 1,
        edges: Vec::new(),
    };
    model.projects[0].log = vec![c1.clone(), c2.clone()];

    let compare_tab = model.projects[0].open_compare_branches(
        "feat".to_string(),
        "main".to_string(),
        "Compare: feat and main".to_string(),
    );
    model.ui.compare_branches = CompareBranchesState {
        root: model.projects[0].active_root().to_path_buf(),
        left_ref: "feat".to_string(),
        right_ref: "main".to_string(),
        sides: Some(CompareBranches {
            left: lazecode_git::CompareSide {
                commits: vec![c1.clone(), c2.clone()],
                truncated: false,
                files: vec![CompareFile {
                    path: "src/lib.rs".to_string(),
                    status: 'M',
                    additions: 3,
                    deletions: 1,
                }],
            },
            right: Default::default(),
            merge_base: Some(c2_id.clone()),
        }),
        ..Default::default()
    };
    model.ui.compare_branches.left_view.selected = vec![c1_id.clone()];
    model.ui.compare_branches.left_view.anchor = Some(c1_id.clone());
    model.ui.compare_branches.left_view.detail = Some(CompareDetail {
        key: format!("c:{c1_id}"),
        loading: false,
        error: None,
        files: vec![CompareFile {
            path: "src/lib.rs".to_string(),
            status: 'M',
            additions: 3,
            deletions: 1,
        }],
    });

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let (_, out0) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);

    // 1. Right-click a single commit row and trigger "Show in Git Log".
    let (commit_pos, _) =
        find_text_containing(&out0, "feat: first compare commit").expect("left commit row");
    let (_, out1) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(commit_pos, PointerButton::Secondary),
        0.55,
        true,
    );
    assert!(matches!(
        rt.menu.as_ref().map(|m| m.kind),
        Some(MenuKind::CompareBranchCommitMenu { side: 0, .. })
    ));
    let show_in_log_pos = find_text_center(&out1, "Show in Git Log")
        .or_else(|| find_text_center(&out1, "在 Git 日志中显示"))
        .expect("Show in Git Log menu row");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(show_in_log_pos, PointerButton::Primary),
        0.60,
        true,
    );
    assert!(model.ui.panel_visible);
    assert_eq!(model.ui.panel_tab, PanelTab::Git);
    assert_eq!(model.ui.git_subtab, GitSubtab::Log);
    assert_eq!(
        model.projects[0].selected_commit.as_deref(),
        Some(c1_id.as_str())
    );
    assert_eq!(rt.active_list_region, Some(ActiveListRegion::GitLogCommits));

    // Re-focus Compare Branches tab to test details file tree menu.
    model.projects[0].active_tab = Some(compare_tab);
    model.ui.panel_visible = false;
    model.commands.clear();
    let (_, out2) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.65, true);

    // 2. Single-commit selection: "Get from Revision" is enabled and queues GetFileFromRevision.
    let (file_pos, _) = find_text_containing(&out2, "lib.rs").expect("detail file row");
    let (_, out3) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(file_pos, PointerButton::Secondary),
        0.70,
        true,
    );
    assert!(matches!(
        rt.menu.as_ref().map(|m| m.kind),
        Some(MenuKind::CompareBranchFileMenu { side: 0, .. })
    ));
    let get_rev_pos = find_text_center(&out3, "Get from Revision")
        .or_else(|| find_text_center(&out3, "获取此版本"))
        .expect("Get from Revision row");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(get_rev_pos, PointerButton::Primary),
        0.75,
        true,
    );
    assert!(
        model.commands.iter().any(|cmd| matches!(
            cmd,
            Command::GetFileFromRevision { path, revision } if path == "src/lib.rs" && revision == &c1_id
        )),
        "single-commit Get from Revision must queue GetFileFromRevision; got {:?}",
        model.commands
    );

    // 3. Multi-commit selection: "Get from Revision" is disabled (no command queued), "Show Diff" queues range diff.
    model.commands.clear();
    model.ui.compare_branches.left_view.selected = vec![c1_id.clone(), c2_id.clone()];
    model.ui.compare_branches.left_view.detail = Some(CompareDetail {
        key: format!("r:4b825dc642cb6eb9a060e54bf8d69288fbee4904..{c1_id}"),
        loading: false,
        error: None,
        files: vec![CompareFile {
            path: "src/lib.rs".to_string(),
            status: 'M',
            additions: 3,
            deletions: 1,
        }],
    });
    let (_, out4) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.80, true);
    let (file_pos2, _) = find_text_containing(&out4, "lib.rs").expect("detail file row range");
    let (_, out5) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(file_pos2, PointerButton::Secondary),
        0.85,
        true,
    );
    let get_rev_pos2 = find_text_center(&out5, "Get from Revision")
        .or_else(|| find_text_center(&out5, "获取此版本"))
        .expect("disabled Get from Revision row");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(get_rev_pos2, PointerButton::Primary),
        0.90,
        true,
    );
    assert!(
        !model
            .commands
            .iter()
            .any(|cmd| matches!(cmd, Command::GetFileFromRevision { .. })),
        "multi-commit Get from Revision must stay disabled"
    );

    // Re-open right-click and click "Show Diff" -> must queue OpenCompareCommitsDiff.
    let (_, out6) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(file_pos2, PointerButton::Secondary),
        0.95,
        true,
    );
    let show_diff_pos = find_text_center(&out6, "Show Diff")
        .or_else(|| find_text_center(&out6, "查看差异"))
        .expect("Show Diff row");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(show_diff_pos, PointerButton::Primary),
        1.00,
        true,
    );
    assert!(model.commands.iter().any(|cmd| matches!(
        cmd,
        Command::OpenCompareCommitsDiff { path, .. } if path == "src/lib.rs"
    )));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cross_region_focus_clears_pure_selections_and_dims_context_lists() {
    let (settings, dir, mut model) = temp_repo(
        "cross-focus",
        &[("alpha.rs", "fn a() {}\n"), ("beta.rs", "fn b() {}\n")],
    );
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Files;
    model.ui.panel_visible = true;
    model.ui.panel_tab = PanelTab::Git;
    model.ui.git_subtab = GitSubtab::Log;
    model.projects[0].active_worktree_mut().git = Some(RepoSnapshot {
        root: dir.clone(),
        branch: Some("main".to_string()),
        detached: false,
        unborn: false,
        ahead: 0,
        behind: 0,
        changes: vec![Change {
            path: "alpha.rs".to_string(),
            staged: Some(ChangeKind::Modified),
            unstaged: None,
            untracked: false,
            conflicted: false,
            additions: 1,
            deletions: 0,
            binary: false,
        }],
        ignored_files: Vec::new(),
        ignored_dirs: Vec::new(),
        head: None,
    });
    model.projects[0].branches = vec![BranchInfo {
        name: "main".to_string(),
        full_name: "refs/heads/main".to_string(),
        remote: false,
        current: true,
        target: "111".to_string(),
        tracking: None,
        ahead: 0,
        behind: 0,
    }];
    model.projects[0].log = vec![CommitInfo {
        id: "1111111111111111111111111111111111111111".to_string(),
        short: "1111111".to_string(),
        message: "ctx commit".to_string(),
        body: String::new(),
        author: "Dev".to_string(),
        email: "dev@example.com".to_string(),
        time: 1_700_000_000,
        parents: vec![],
        in_head: Some(true),
        refs: Vec::new(),
        lane: 0,
        lane_count: 1,
        edges: Vec::new(),
    }];
    model.projects[0]
        .open_file(dir.join("beta.rs"), &settings)
        .expect("open editor");

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();

    // 1. Click alpha.rs in FilesTree.
    let (_, out0) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    let (alpha_pos, _) = find_text_containing(&out0, "alpha.rs").expect("alpha.rs in tree");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(alpha_pos, PointerButton::Primary),
        0.55,
        true,
    );
    assert_eq!(
        model.ui.tree_selected.as_deref(),
        Some(Path::new("alpha.rs"))
    );
    assert_eq!(rt.active_list_region, Some(ActiveListRegion::FilesTree));

    // 2. Switch to Changes sidebar and click alpha.rs there -> FilesTree selection must clear.
    model.ui.sidebar_view = SidebarView::Git;
    model.ui.git_subtab = GitSubtab::Log;
    rt.commit_tab = CommitTab::Commit;
    let (_, out1) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.60, true);
    let (chg_pos, _) = find_text_containing(&out1, "alpha.rs").expect("alpha.rs in changes");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(chg_pos, PointerButton::Primary),
        0.65,
        true,
    );
    assert!(model.ui.tree_selection.is_empty());
    assert_eq!(model.ui.tree_selected, None);
    assert!(model.projects[0].change_selection.contains("alpha.rs"));
    assert_eq!(rt.active_list_region, Some(ActiveListRegion::ChangesList));

    // 3. Click commit row in Git Log -> ChangesList selection clears; GitLogCommits holds selected commit.
    let (commit_pos, _) = find_text_containing(&out1, "ctx commit").expect("git log commit row");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(commit_pos, PointerButton::Primary),
        0.70,
        true,
    );
    assert!(model.projects[0].change_selection.is_empty());
    assert_eq!(
        model.projects[0].selected_commit.as_deref(),
        Some("1111111111111111111111111111111111111111")
    );
    assert!(rt.list_region_focused(ActiveListRegion::GitLogCommits, true));

    // 4. Click inside Editor -> GitLogCommits stays populated for details pane, but visually unfocuses.
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let editor_click = Pos2::new(layout.editor.center().x, layout.editor.center().y);
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(editor_click, PointerButton::Primary),
        0.75,
        true,
    );
    assert_eq!(
        model.projects[0].selected_commit.as_deref(),
        Some("1111111111111111111111111111111111111111"),
        "context-driving commit list must keep selected_commit for details column"
    );
    assert!(!rt.list_region_focused(ActiveListRegion::GitLogCommits, true));
    assert!(rt.list_region_focused(ActiveListRegion::Editor, true));

    // 5. Window unfocused -> even Editor reports list_region_focused == false.
    assert!(!rt.list_region_focused(ActiveListRegion::Editor, false));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cursor_blink_schedules_precise_edges_and_stops_polling_when_window_unfocused() {
    let (settings, dir, mut model) = temp_repo("blink", &[("main.rs", "let x = 1;\n")]);
    let tab_id = model.projects[0]
        .open_file(dir.join("main.rs"), &settings)
        .expect("open file");
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.9, true);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    // Clicking inside the focused editor sets caret timestamp at t=1.0 -> next blink edge at ~1.532s.
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(layout.editor.center(), PointerButton::Primary),
        1.0,
        true,
    );
    // Move pointer out of editor content so lsp_ui's hover tooltip timer clears.
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(Pos2::new(5.0, 5.0))],
        1.02,
        true,
    );
    // Advance past egui's brief post-click animation (83ms) so only the cursor
    // blink transition edge drives repaint_delay (at t=1.532s => ~282ms remaining).
    for step in 1..=5 {
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            Vec::new(),
            1.02 + step as f64 * 0.04,
            true,
        );
    }
    let (_, out_focused) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 1.25, true);
    let delay_focused = out_focused
        .viewport_output
        .get(&ViewportId::ROOT)
        .expect("root viewport output")
        .repaint_delay;
    assert!(
        delay_focused >= Duration::from_millis(265) && delay_focused <= Duration::from_millis(300),
        "expected precise ~282ms remaining blink edge delay, got {delay_focused:?}"
    );

    // Unfocused window: once blur animation/events settle, editor stops scheduling periodic blink wakeups.
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::WindowFocused(false)],
        1.6,
        false,
    );
    for step in 1..=4 {
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            Vec::new(),
            1.6 + step as f64 * 0.04,
            false,
        );
    }
    let (_, out_unfocused) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 1.80, false);
    let delay_unfocused = out_unfocused
        .viewport_output
        .get(&ViewportId::ROOT)
        .expect("root viewport output")
        .repaint_delay;
    assert!(
        delay_unfocused >= Duration::from_secs(4),
        "unfocused editor must not schedule blink repaints, got {delay_unfocused:?}"
    );

    // Unfocused terminal still paints the steady hollow cursor outline when snapshot has a cursor.
    let session = lazecode_terminal::spawn(lazecode_terminal::SpawnOptions {
        cols: 40,
        rows: 10,
        cwd: dir.clone(),
        ..Default::default()
    })
    .expect("spawn terminal");
    let mut snapshot = Snapshot {
        rows: 10,
        cols: 40,
        cursor: Some(CursorView {
            row: 2,
            col: 4,
            shape: CursorShape::Block,
            blinking: true,
        }),
        ..Default::default()
    };
    let mut selection = None;
    let mut search = lazecode_ui::runtime::TermSearchState::default();
    let mut resize = lazecode_ui::runtime::TermResizeGate::default();
    let mut preedit = String::new();
    let mut wheel = 0.0;
    let mut graphics = lazecode_ui::terminal::GraphicsCache::default();
    let theme = lazecode_ui::theme::Theme::for_settings(&settings);
    let term_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 220.0));
    let raw = RawInput {
        screen_rect: Some(term_rect),
        viewports: std::iter::once((
            ViewportId::ROOT,
            ViewportInfo {
                native_pixels_per_point: Some(SCALE),
                inner_rect: Some(term_rect),
                outer_rect: Some(term_rect),
                focused: Some(false),
                ..Default::default()
            },
        ))
        .collect(),
        time: Some(2.0),
        events: vec![Event::WindowFocused(false)],
        ..Default::default()
    };
    let mut out_term = ctx.run_ui(raw, |ui| {
        lazecode_ui::terminal::draw(
            ui,
            &session,
            &mut snapshot,
            &mut selection,
            &mut search,
            &mut resize,
            true,
            &mut preedit,
            &mut wheel,
            &mut graphics,
            false,
            &theme,
            term_rect,
            1,
            13.0,
            false,
        );
    });
    out_term.textures_delta.clear();
    let has_hollow_outline = out_term.shapes.iter().any(|c| match &c.shape {
        egui::Shape::Rect(r) => r.stroke.width > 0.0 && r.fill == egui::Color32::TRANSPARENT,
        egui::Shape::Vec(v) => v.iter().any(|s| matches!(s, egui::Shape::Rect(r) if r.stroke.width > 0.0 && r.fill == egui::Color32::TRANSPARENT)),
        _ => false,
    });
    assert!(
        has_hollow_outline,
        "unfocused terminal must draw a steady hollow outline cursor"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn two_project_fixture(tag: &str) -> (Settings, PathBuf, PathBuf, AppModel) {
    let (settings, dir_a, mut model) = temp_repo(&format!("{tag}-a"), &[("a.rs", "fn a() {}\n")]);
    let (_, dir_b, mut model_b) = temp_repo(&format!("{tag}-b"), &[("b.rs", "fn b() {}\n")]);
    let mut proj_b = model_b.projects.remove(0);
    model.projects[0].name = "Alpha".into();
    model.projects[0].initials = "AL".into();
    proj_b.name = "Beta".into();
    proj_b.initials = "BE".into();
    model.projects.push(proj_b);
    model.active_project = Some(0);
    (settings, dir_a, dir_b, model)
}

#[test]
fn output_stream_color_avoids_emerald_running_collision() {
    for mode in [
        lazecode_core::ThemeMode::Dark,
        lazecode_core::ThemeMode::Light,
    ] {
        for scheme in lazecode_core::UiScheme::ALL {
            let tundra_s = Settings {
                theme: mode,
                theme_skin: Some(lazecode_core::ThemeSkin::Tundra),
                ui_scheme: scheme,
                ..Settings::default()
            };
            let tundra = lazecode_ui::theme::Theme::for_settings(&tundra_s);
            assert_eq!(
                lazecode_ui::widgets::output_stream_color(&tundra.palette),
                tundra.palette.amber,
                "Tundra accent collides with green running hue in {mode:?}/{scheme:?}"
            );

            let graphite_s = Settings {
                theme: mode,
                theme_skin: Some(lazecode_core::ThemeSkin::Graphite),
                ui_scheme: scheme,
                ..Settings::default()
            };
            let graphite = lazecode_ui::theme::Theme::for_settings(&graphite_s);
            assert_eq!(
                lazecode_ui::widgets::output_stream_color(&graphite.palette),
                graphite.palette.accent,
                "Graphite accent stays distinct from green in {mode:?}/{scheme:?}"
            );
        }
    }
}

#[test]
fn project_rail_multi_console_badge_and_direct_jump() {
    let (settings, dir_a, dir_b, mut model) = two_project_fixture("rail-badge");
    let pane_steady = model.projects[1]
        .open_terminal(None, None, SessionKind::Shell, &settings, None)
        .expect("open steady terminal");
    let pane_stream = model.projects[1]
        .open_terminal(None, None, SessionKind::Shell, &settings, None)
        .expect("open streaming terminal");
    model.ui.terminal_visible = false;

    let mut rt = UiRuntime::default();
    rt.terminal_busy.insert(
        pane_steady,
        lazecode_ui::runtime::TerminalBusyState {
            busy: true,
            outputting: false,
            commands: vec!["sleep".to_string()],
            last_output_ms: Some(4_000),
        },
    );
    rt.terminal_busy.insert(
        pane_stream,
        lazecode_ui::runtime::TerminalBusyState {
            busy: true,
            outputting: true,
            commands: vec!["cargo build".to_string()],
            last_output_ms: Some(120),
        },
    );

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);

    let strip_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(72.0, H));
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    let (_, out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6, true);
    let (badge_pos, _) = find_text_in_rect(&out, strip_rect, "2")
        .expect("expected multi-console count badge '2' on project rail");

    // Clicking the count badge focuses the project AND jumps directly to the outputting console.
    let (_, _) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(badge_pos, PointerButton::Primary),
        0.7,
        true,
    );
    assert_eq!(model.active_project, Some(1));
    assert!(model.ui.terminal_visible);
    assert_eq!(rt.terminal_focus, Some(pane_stream));

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[test]
fn project_rail_context_menu_lists_and_focuses_active_consoles() {
    let (settings, dir_a, dir_b, mut model) = two_project_fixture("rail-ctx");
    let pane_id = model.projects[1]
        .open_terminal(None, None, SessionKind::Shell, &settings, None)
        .expect("open background terminal");
    let initials_b = model.projects[1].initials.clone();
    model.ui.terminal_visible = false;

    let mut rt = UiRuntime::default();
    rt.terminal_busy.insert(
        pane_id,
        lazecode_ui::runtime::TerminalBusyState {
            busy: true,
            outputting: true,
            commands: vec!["cargo test".to_string()],
            last_output_ms: Some(80),
        },
    );

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);

    let strip_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(72.0, H));
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    let (_, out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6, true);
    let (tile_b_pos, _) = find_text_in_rect(&out, strip_rect, &initials_b)
        .expect("find project B tile in project strip");

    let (_, menu_out) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(tile_b_pos, PointerButton::Secondary),
        0.7,
        true,
    );
    let (cmd_row_pos, _) = find_text_containing(&menu_out, "cargo test")
        .expect("context menu must list active console command");

    let (_, _) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(cmd_row_pos, PointerButton::Primary),
        0.8,
        true,
    );
    assert_eq!(model.active_project, Some(1));
    assert!(model.ui.terminal_visible);
    assert_eq!(rt.terminal_focus, Some(pane_id));
    assert!(rt.menu.is_none());

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[test]
fn background_project_attention_cleared_on_project_switch() {
    let (settings, dir_a, dir_b, mut model) = two_project_fixture("rail-attn");
    let root_b = model.projects[1].root.clone();
    let initials_b = model.projects[1].initials.clone();

    let mut rt = UiRuntime::default();
    rt.note_background_terminal_exit(&root_b, Some(101), true);
    assert_eq!(
        rt.project_activity(&model.projects[1]).attention,
        Some(lazecode_ui::runtime::ProjectAttention::Failed)
    );

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let strip_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(72.0, H));
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    let (_, out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6, true);
    let (tile_b_pos, _) = find_text_in_rect(&out, strip_rect, &initials_b)
        .expect("find project B tile in project strip");

    let (_, _) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click_at(tile_b_pos, PointerButton::Primary),
        0.7,
        true,
    );
    assert_eq!(model.active_project, Some(1));
    assert_eq!(rt.project_attention.get(&root_b), None);

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

fn press_and_release(
    ctx: &egui::Context,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    pos: Pos2,
    t: &mut f64,
) -> egui::FullOutput {
    let mut click = |pressed| {
        *t += 0.05;
        draw_frame(
            ctx,
            model,
            rt,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
            *t,
            true,
        )
        .1
    };
    let _ = click(true);
    click(false)
}

fn dirty_git_fixture(tag: &str) -> (Settings, PathBuf, AppModel) {
    let (settings, dir, mut model) = temp_repo(tag, &[("a.rs", "fn main() {}\n")]);
    model.projects[0].active_worktree_mut().git = Some(RepoSnapshot {
        root: dir.clone(),
        branch: Some("main".to_string()),
        detached: false,
        unborn: false,
        ahead: 0,
        behind: 0,
        changes: vec![Change {
            path: "a.rs".to_string(),
            staged: None,
            unstaged: Some(ChangeKind::Modified),
            untracked: false,
            conflicted: false,
            additions: 1,
            deletions: 0,
            binary: false,
        }],
        ignored_files: Vec::new(),
        ignored_dirs: Vec::new(),
        head: None,
    });
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Git;
    model.ui.terminal_visible = false;
    (settings, dir, model)
}

#[test]
fn titlebar_terminal_button_focuses_terminal_and_surrenders_other_focus() {
    let (settings, dir, mut model) = dirty_git_fixture("title-term-focus");
    let tab_id = model.projects[0]
        .open_file(dir.join("a.rs"), &settings)
        .expect("open file tab");
    let pane_id = model.projects[0]
        .active_worktree()
        .active_tab()
        .expect("initial shell tab")
        .active_pane;

    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);
    rt.focus_list_region(&mut model, ActiveListRegion::Editor);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut t = 0.5;
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    t += 0.05;
    let (_, init_out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    assert!(
        rt.titlebar_controls.len() > 4,
        "titlebar tool group controls must be populated"
    );
    let term_btn = rt.titlebar_controls[4].center();

    // First give focus to a real TextEdit (the Commit Message box) AND set
    // editor focus so both focus holders are active before clicking Terminal.
    let (commit_box_pos, _) = find_text_containing(&init_out, "Commit Message")
        .expect("find Commit Message placeholder in Changes drawer");
    let _ = press_and_release(&ctx, &mut model, &mut rt, commit_box_pos, &mut t);
    assert!(
        ctx.text_edit_focused(),
        "Commit Message TextEdit must hold egui focus before opening terminal"
    );
    rt.set_editor_focus(tab_id);

    let release_out = press_and_release(&ctx, &mut model, &mut rt, term_btn, &mut t);
    assert!(model.ui.terminal_visible);
    assert!(!model.ui.panel_visible);
    assert_eq!(rt.terminal_focus, Some(pane_id));
    assert_eq!(rt.editor_focus, None);
    assert_eq!(rt.active_list_region, Some(ActiveListRegion::Terminal));
    assert!(
        !ctx.text_edit_focused(),
        "TextEdit focus must be surrendered when opening terminal from titlebar"
    );
    assert!(
        ctx.memory(|m| m.focused()).is_none(),
        "no egui chrome widget should retain focus after opening terminal"
    );
    assert!(rt.typing_surface_owns_keys(&model, &ctx));
    assert_eq!(
        release_out
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|v| v.repaint_delay),
        Some(Duration::ZERO),
        "opening terminal from titlebar must schedule an immediate repaint"
    );

    // On the repainted frame the terminal dock draws with live focus + IME.
    t += 0.05;
    let (_, dock_out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    assert_eq!(rt.terminal_focus, Some(pane_id));
    assert!(rt.typing_surface_owns_keys(&model, &ctx));
    assert!(
        dock_out.platform_output.ime.is_some(),
        "opened terminal pane must register IME output immediately without a second click"
    );

    // Clicking the titlebar button again hides the dock and drops focus.
    let _ = press_and_release(&ctx, &mut model, &mut rt, term_btn, &mut t);
    assert!(!model.ui.terminal_visible);
    assert_eq!(rt.terminal_focus, None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cmd3_shortcut_focuses_terminal_and_empty_worktree_queues_new_terminal() {
    let (settings, dir, mut model) = dirty_git_fixture("cmd3-term-focus");
    let pane_id = model.projects[0]
        .active_worktree()
        .active_tab()
        .expect("initial shell tab")
        .active_pane;

    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut t = 0.5;
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    t += 0.05;
    let (_, init_out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    let term_btn = rt.titlebar_controls[4].center();

    let (commit_box_pos, _) =
        find_text_containing(&init_out, "Commit Message").expect("find Commit Message placeholder");
    let _ = press_and_release(&ctx, &mut model, &mut rt, commit_box_pos, &mut t);
    assert!(ctx.text_edit_focused());

    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::Key {
            key: egui::Key::Num3,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
        t,
        true,
    );
    assert!(model.ui.terminal_visible);
    assert_eq!(rt.terminal_focus, Some(pane_id));
    assert_eq!(rt.active_list_region, Some(ActiveListRegion::Terminal));
    assert!(!ctx.text_edit_focused());
    assert!(rt.typing_surface_owns_keys(&model, &ctx));

    // When a worktree has no open terminals left, clicking the titlebar button
    // opens the dock, focuses the Terminal region, and queues NewTerminal.
    model.ui.terminal_visible = false;
    rt.terminal_focus = None;
    model.projects[0].active_worktree_mut().terminals.clear();
    model.projects[0].active_worktree_mut().active_terminal = None;
    model.commands.clear();
    let _ = press_and_release(&ctx, &mut model, &mut rt, term_btn, &mut t);
    assert!(model.ui.terminal_visible);
    assert_eq!(rt.active_list_region, Some(ActiveListRegion::Terminal));
    assert!(
        model
            .commands
            .iter()
            .any(|cmd| matches!(cmd, Command::NewTerminal)),
        "opening an empty terminal dock must queue Command::NewTerminal"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scrollbar_handles_tracks_shorter_than_the_thumb_minimum() {
    // Resizing the window can squeeze a scrollable surface (the editor left
    // above a tall terminal dock) below the 24 px thumb minimum. The old
    // `clamp(24.0, track.height())` panicked with `min > max` inside the
    // AppKit event callback, where unwinding is forbidden, and aborted the
    // process. The thumb must clamp to the track instead.
    let theme = lazecode_ui::theme::Theme::for_settings(&Settings::default());
    let ctx = egui::Context::default();
    for height in [0.0_f32, 6.0, 21.199_219, 23.9, 24.0, 120.0] {
        let mut offset = 0.0;
        let mut dragged = None;
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 200.0))),
                ..Default::default()
            },
            |ui| {
                let track = Rect::from_min_size(Pos2::new(190.0, 0.0), vec2(8.0, height));
                dragged = Some(lazecode_ui::widgets::scrollbar(
                    ui,
                    track,
                    500.0,
                    100.0,
                    &mut offset,
                    &theme,
                ));
            },
        );
        output.textures_delta.clear();
        assert_eq!(dragged, Some(false), "track {height}");
        assert_eq!(offset, 0.0, "track {height}");
    }
}

#[test]
fn editor_cursor_is_text_only_over_the_code_column() {
    let (settings, dir, mut model) = temp_repo(
        "cursor-editor",
        &[("main.rs", "fn main() {\n    let value = 1;\n}\n")],
    );
    model.projects[0]
        .open_file(dir.join("main.rs"), &settings)
        .expect("open file tab");
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let editor = layout.editor;

    let code = Pos2::new(editor.left() + 300.0, editor.top() + 200.0);
    let (_, out) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(code)],
        0.6,
        true,
    );
    assert_eq!(
        out.platform_output.cursor_icon,
        egui::CursorIcon::Text,
        "code column"
    );

    let gutter = Pos2::new(editor.left() + 10.0, editor.top() + 200.0);
    let (_, out) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(gutter)],
        0.7,
        true,
    );
    assert_eq!(
        out.platform_output.cursor_icon,
        egui::CursorIcon::Default,
        "gutter"
    );

    // Cmd+F opens the in-editor find bar.
    let (_, _) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::Key {
            key: Key::F,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
        0.8,
        true,
    );
    // Body starts below the tab bar + breadcrumbs; the bar's close button is
    // chrome, not a text field.
    let find_chrome = Pos2::new(editor.right() - 30.0, editor.top() + 84.0);
    let (_, out) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(find_chrome)],
        0.9,
        true,
    );
    assert_eq!(
        out.platform_output.cursor_icon,
        egui::CursorIcon::Default,
        "find-bar chrome"
    );

    let below_find = Pos2::new(editor.left() + 300.0, editor.top() + 300.0);
    let (_, out) = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(below_find)],
        1.0,
        true,
    );
    assert_eq!(
        out.platform_output.cursor_icon,
        egui::CursorIcon::Text,
        "code below the find bar"
    );
}

#[test]
fn renamed_terminal_title_syncs_to_the_console_drawer() {
    let (settings, _dir, mut model) = temp_repo("console-name-sync", &[]);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Consoles;
    let pane_id = model.projects[0]
        .open_terminal(
            Some("true".to_string()),
            Some("zsh".to_string()),
            SessionKind::Shell,
            &settings,
            None,
        )
        .expect("open terminal");
    model.projects[0].rename_terminal_tab(pane_id, "视频剪辑".to_string());
    let split_pane = model.projects[0]
        .split_terminal(pane_id, PaneSplit::Column, &settings, None)
        .expect("split terminal");
    let tab = model.projects[0]
        .active_worktree()
        .terminals
        .iter()
        .find(|tab| tab.panes.iter().any(|pane| pane.id == pane_id))
        .expect("terminal tab");
    assert_eq!(tab.title(), "视频剪辑", "tab rename must survive a split");
    assert_eq!(
        tab.pane(split_pane).expect("split pane").title,
        "视频剪辑",
        "the new pane must inherit the tab-level rename"
    );

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    let (_, out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6, true);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let sidebar = layout.sidebar.expect("consoles sidebar");
    assert!(
        text_positions(&out)
            .into_iter()
            .any(|(text, _, bounds)| text == "视频剪辑" && sidebar.intersects(bounds)),
        "console drawer must render the renamed terminal title"
    );
}

fn rect_shapes_with_clip(output: &egui::FullOutput) -> Vec<(Rect, egui::Color32, Rect)> {
    fn walk(shape: &egui::Shape, clip: Rect, out: &mut Vec<(Rect, egui::Color32, Rect)>) {
        match shape {
            egui::Shape::Rect(rect) => out.push((rect.rect, rect.fill, clip)),
            egui::Shape::Vec(list) => {
                for shape in list {
                    walk(shape, clip, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &output.shapes {
        walk(&clipped.shape, clipped.clip_rect, &mut out);
    }
    out
}

#[test]
fn terminal_active_tab_has_a_bottom_accent_bar() {
    let (settings, _dir, mut model) = temp_repo("term-tab-accent", &[]);
    model.ui.terminal_visible = true;
    model.ui.terminal_maximised = true;
    model.ui.panel_visible = false;
    model.projects[0]
        .open_terminal(
            Some("true".to_string()),
            Some("zsh".to_string()),
            SessionKind::Shell,
            &settings,
            None,
        )
        .expect("open terminal");
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    let (_, out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6, true);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let dock = layout.terminal_dock.expect("terminal dock");
    let theme = lazecode_ui::theme::Theme::for_settings(&settings);
    let accent = theme.palette.accent;
    let head_bottom = dock.top() + 30.0;
    let shapes = rect_shapes_with_clip(&out);
    assert!(
        shapes.iter().any(|(rect, fill, clip)| {
            *fill == accent
                && (1.0..=3.0).contains(&rect.height())
                && (rect.bottom() - head_bottom).abs() < 2.5
                && rect.top() > head_bottom - 4.0
                && clip.bottom() > rect.bottom() + 0.5
        }),
        "active terminal tab must draw an unclipped bottom accent at y={head_bottom}; \
         dock={dock:?}, accent={accent:?}, candidates={:?}",
        shapes
            .iter()
            .filter(|(rect, fill, _)| *fill == accent && rect.height() <= 3.0)
            .collect::<Vec<_>>()
    );
}

#[test]
fn fullscreen_titlebar_left_aligns_its_leading_content() {
    let (settings, _dir, mut model) = temp_repo("titlebar-fullscreen-inset", &[]);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let mut t = 0.3;
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    t += 0.05;
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    let normal_left = rt
        .titlebar_controls
        .first()
        .expect("titlebar controls")
        .left();
    assert!(
        normal_left >= 78.0,
        "decorated titlebar must reserve the traffic-light strip, got {normal_left}"
    );

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let mut t = 0.3;
    let _ = draw_frame_with_fullscreen(&ctx, &mut model, &mut rt, Vec::new(), t, true, true);
    t += 0.05;
    let _ = draw_frame_with_fullscreen(&ctx, &mut model, &mut rt, Vec::new(), t, true, true);
    let fullscreen_left = rt
        .titlebar_controls
        .first()
        .expect("titlebar controls")
        .left();
    assert!(
        fullscreen_left <= 12.0,
        "fullscreen titlebar must left-align at the window edge, got {fullscreen_left}"
    );
}

#[test]
fn status_version_chip_opens_the_updates_section() {
    let (settings, _dir, mut model) = temp_repo("status-version-chip", &[]);
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let mut t = 0.4;
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    t += 0.05;
    let (_, out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    let version_pos = find_text_center(&out, "vtest").expect("status version chip");
    let _ = press_and_release(&ctx, &mut model, &mut rt, version_pos, &mut t);
    assert!(rt.settings_open, "version chip must open Settings");
    assert_eq!(
        model.ui.settings_section, 6,
        "version chip must open the Updates section"
    );
}

#[test]
fn deleted_file_tab_shows_persistent_banner_badge_and_buffer() {
    let (settings, dir, mut model) = temp_repo("deleted-banner", &[("note.txt", "hello\n")]);
    let tab_id = model.projects[0]
        .open_file(dir.join("note.txt"), &settings)
        .expect("open file");
    if let Some(lazecode_core::TabKind::File(file)) = model.projects[0]
        .tab_mut_by_id(tab_id)
        .map(|tab| &mut tab.kind)
    {
        file.note_disk_missing();
    } else {
        panic!("expected a file tab");
    }

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);
    let (_, out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5, true);
    assert!(
        find_text_containing(&out, "was deleted or moved on disk").is_some(),
        "deleted file shows a persistent in-editor explanation"
    );
    assert!(
        find_text_containing(&out, "deleted").is_some(),
        "tab carries a deleted badge"
    );
    assert!(
        find_text_containing(&out, "hello").is_some(),
        "buffer content stays visible and editable"
    );
}

#[test]
fn dirty_editor_stops_polling_once_highlighted_when_unfocused() {
    let (settings, dir, mut model) = temp_repo("dirty-idle", &[("main.rs", "fn main() {}\n")]);
    let tab_id = model.projects[0]
        .open_file(dir.join("main.rs"), &settings)
        .expect("open file");
    if let Some(lazecode_core::TabKind::File(file)) = model.projects[0]
        .tab_mut_by_id(tab_id)
        .map(|tab| &mut tab.kind)
    {
        file.doc.insert_text("// dirty edit\n");
        assert!(file.doc.dirty);
    }
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);

    // Paint several settled frames focused then unfocused so animations settle.
    let mut t = 1.0;
    for _ in 0..5 {
        let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
        t += 0.05;
    }
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::WindowFocused(false)],
        t,
        false,
    );
    for _ in 0..5 {
        t += 0.05;
        let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, false);
    }
    t += 0.05;
    let (_, out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, false);
    let delay = out
        .viewport_output
        .get(&ViewportId::ROOT)
        .expect("root viewport output")
        .repaint_delay;
    assert!(
        delay >= Duration::from_secs(4),
        "idle unfocused dirty editor must not spin repaints every frame, got {delay:?}"
    );
}

#[test]
fn git_log_consecutive_shift_steps_and_clicks_preserve_anchor() {
    let (settings, _dir, mut model) = temp_repo("log-shift-anchor", &[]);
    let commits: Vec<CommitInfo> = (0..5)
        .map(|i| {
            let id = format!("{:040x}", i + 1);
            CommitInfo {
                id: id.clone(),
                short: id[..7].to_string(),
                message: format!("commit-{i}"),
                body: String::new(),
                author: "Tester".into(),
                email: "tester@example.com".into(),
                time: 100 - i as i64,
                parents: Vec::new(),
                in_head: Some(true),
                refs: Vec::new(),
                lane: 0,
                lane_count: 1,
                edges: Vec::new(),
            }
        })
        .collect();
    let ids: Vec<String> = commits.iter().map(|c| c.id.clone()).collect();
    model.projects[0].log = commits;
    model.projects[0].log_generation = 1;
    model.projects[0].selected_commit = Some(ids[0].clone());
    model.projects[0].selected_commits = vec![ids[0].clone()];
    model.ui.panel_visible = true;
    model.ui.panel_tab = PanelTab::Git;
    model.ui.git_subtab = GitSubtab::Log;

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let mut t = 0.2;
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);
    t += 0.05;
    let (_, out) = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);

    // Click row 0 (`commit-0`) to establish anchor & focus.
    let c0_pos = find_text_center(&out, "commit-0").expect("commit-0 row");
    let _ = press_and_release(&ctx, &mut model, &mut rt, c0_pos, &mut t);
    assert_eq!(model.projects[0].selected_commits, vec![ids[0].clone()]);

    let shift_mods = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };
    // Two consecutive Shift+Down steps must keep anchor at c0 -> [c0, c1] then [c0, c1, c2].
    for expected_len in [2usize, 3] {
        t += 0.05;
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            vec![
                Event::ModifiersChanged(shift_mods),
                Event::Key {
                    key: Key::ArrowDown,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: shift_mods,
                },
            ],
            t,
            true,
        );
        assert_eq!(
            model.projects[0].selected_commits,
            ids[..expected_len].to_vec(),
            "Shift+Down step should extend from initial anchor c0"
        );
    }

    // Shift+Up reverses cleanly back to [c0, c1] while still anchored at c0.
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![
            Event::ModifiersChanged(shift_mods),
            Event::Key {
                key: Key::ArrowUp,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: shift_mods,
            },
        ],
        t,
        true,
    );
    assert_eq!(model.projects[0].selected_commits, ids[..2].to_vec());

    // Consecutive Shift+Clicks on commit-3 then commit-4 keep anchor at c0 -> [c0..=c3] then [c0..=c4].
    for (idx, label) in [(3usize, "commit-3"), (4usize, "commit-4")] {
        let pos = find_text_center(&out, label).expect(label);
        t += 0.05;
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            vec![
                Event::ModifiersChanged(shift_mods),
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: shift_mods,
                },
            ],
            t,
            true,
        );
        t += 0.05;
        let _ = draw_frame(
            &ctx,
            &mut model,
            &mut rt,
            vec![
                Event::ModifiersChanged(shift_mods),
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: shift_mods,
                },
            ],
            t,
            true,
        );
        assert_eq!(
            model.projects[0].selected_commits,
            ids[..=idx].to_vec(),
            "consecutive Shift+Click on {label} must stay anchored at c0"
        );
    }
}

#[test]
fn tab_at_line_end_inserts_at_caret_while_selection_indents_lines() {
    use lazecode_core::TabKind;

    let (settings, dir, mut model) = temp_repo("tab-insert", &[("note.txt", "hello world\n")]);
    let tab_id = model.projects[0]
        .open_file(dir.join("note.txt"), &settings)
        .expect("open file");
    let mut rt = UiRuntime::default();
    rt.set_editor_focus(tab_id);
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let key = |key: egui::Key, modifiers: Modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let mut t = 1.0;
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), t, true);

    // Collapsed caret at the end of the line: Tab inserts a tab stop there,
    // it must not move the already-written text right by indenting line start.
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![key(egui::Key::End, Modifiers::NONE)],
        t,
        true,
    );
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![key(egui::Key::Tab, Modifiers::NONE)],
        t,
        true,
    );
    let TabKind::File(file) = &model.projects[0].tab_by_id(tab_id).unwrap().kind else {
        panic!("expected a file tab");
    };
    assert_eq!(file.doc.line_content(0), "hello world ");
    assert_eq!(file.doc.cursor.col, 12);
    assert_eq!(file.doc.text(), "hello world \n");

    // With an active selection Tab still indents the selected line(s).
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![key(egui::Key::A, Modifiers::COMMAND)],
        t,
        true,
    );
    t += 0.05;
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![key(egui::Key::Tab, Modifiers::NONE)],
        t,
        true,
    );
    let TabKind::File(file) = &model.projects[0].tab_by_id(tab_id).unwrap().kind else {
        panic!("expected a file tab");
    };
    assert_eq!(file.doc.line_content(0), "    hello world ");

    let _ = std::fs::remove_dir_all(&dir);
}
