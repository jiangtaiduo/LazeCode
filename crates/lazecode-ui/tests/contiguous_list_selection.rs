//! Regression tests verifying PyCharm-style contiguous multi-row selection:
//! zero vertical gaps between adjacent selected rows and merged outer corners
//! across Changes (flat, header, directory tree), Files tree, and Shelf.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use egui::{
    Color32, CornerRadius, Event, Key, Modifiers, Pos2, RawInput, Rect, Vec2, ViewportId,
    ViewportInfo,
};
use lazecode_core::{AppModel, ProjectState, Settings, SidebarView, UiState};
use lazecode_git::{Change, ChangeKind, RepoSnapshot};
use lazecode_ui::runtime::{ActiveListRegion, CommitTab};
use lazecode_ui::{app_ui, install_fonts, theme::Theme, UiRuntime};

const W: f32 = 1440.0;
const H: f32 = 900.0;
const SCALE: f32 = 2.0;

fn temp_dir(tag: &str) -> PathBuf {
    static CONFIG: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let path =
            std::env::temp_dir().join(format!("lazecode-contig-sel-config-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&path);
        std::env::set_var("LAZECODE_CONFIG_DIR", &path);
        path
    });
    let _ = &*CONFIG;
    let dir = std::env::temp_dir().join(format!(
        "lazecode-contig-sel-{tag}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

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

fn git_ok(dir: &Path, args: &[&str]) {
    let out = StdCommand::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?} failed");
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

fn selection_rects(
    output: &egui::FullOutput,
    bounds: Rect,
    fill: Color32,
) -> Vec<(Rect, CornerRadius)> {
    fn walk(shape: &egui::Shape, bounds: Rect, fill: Color32, out: &mut Vec<(Rect, CornerRadius)>) {
        match shape {
            egui::Shape::Rect(r) => {
                if bounds.contains(r.rect.center()) && r.fill == fill && r.rect.width() > 120.0 {
                    out.push((r.rect, r.corner_radius));
                }
            }
            egui::Shape::Vec(list) => {
                for s in list {
                    walk(s, bounds, fill, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &output.shapes {
        walk(&clipped.shape, bounds, fill, &mut out);
    }
    out.sort_by(|a, b| a.0.top().total_cmp(&b.0.top()));
    out
}

fn assert_contiguous_block(rects: &[(Rect, CornerRadius)], expected_len: usize, expected_r: u8) {
    assert_eq!(rects.len(), expected_len, "rects={rects:?}");
    for i in 0..rects.len() {
        let (rect, cr) = rects[i];
        let is_first = i == 0;
        let is_last = i + 1 == rects.len();
        if i > 0 {
            let prev_bottom = rects[i - 1].0.bottom();
            assert!(
                (rect.top() - prev_bottom).abs() < 0.05,
                "gap between row {} (bottom={prev_bottom}) and row {i} (top={})",
                i - 1,
                rect.top()
            );
            assert!(
                (rect.left() - rects[i - 1].0.left()).abs() < 0.05
                    && (rect.right() - rects[i - 1].0.right()).abs() < 0.05,
                "horizontal mismatch at row {i}: prev={:?}, curr={rect:?}",
                rects[i - 1].0
            );
        }
        let expected_top = if is_first { expected_r } else { 0 };
        let expected_bot = if is_last { expected_r } else { 0 };
        assert_eq!(
            (cr.nw, cr.ne, cr.sw, cr.se),
            (expected_top, expected_top, expected_bot, expected_bot),
            "row {i} expected corners ({expected_top},{expected_top},{expected_bot},{expected_bot}), got {cr:?}"
        );
    }
}

fn change(path: &str, untracked: bool) -> Change {
    Change {
        path: path.to_string(),
        staged: if untracked {
            None
        } else {
            Some(ChangeKind::Modified)
        },
        unstaged: None,
        untracked,
        conflicted: false,
        additions: 1,
        deletions: 0,
        binary: false,
    }
}

#[test]
fn changes_header_and_files_form_contiguous_selection_without_gaps() {
    let dir = temp_dir("changes-flat");
    std::fs::write(dir.join("a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(dir.join("b.rs"), "fn b() {}\n").unwrap();
    std::fs::write(dir.join("c.rs"), "fn c() {}\n").unwrap();
    std::fs::write(dir.join("u1.ts"), "export {};\n").unwrap();
    std::fs::write(dir.join("u2.ts"), "export {};\n").unwrap();

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = base_model(&settings);
    let project = ProjectState::open(dir.clone(), &settings, None).expect("open");
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Git;
    model.projects[0].active_worktree_mut().git = Some(RepoSnapshot {
        root: dir.clone(),
        branch: Some("main".to_string()),
        detached: false,
        unborn: false,
        ahead: 0,
        behind: 0,
        changes: vec![
            change("a.rs", false),
            change("b.rs", false),
            change("c.rs", false),
            change("u1.ts", true),
            change("u2.ts", true),
        ],
        ignored_files: Vec::new(),
        ignored_dirs: Vec::new(),
        head: None,
    });
    // Select all tracked files in Default -> Default header + a.rs + b.rs + c.rs are all selected.
    for path in ["a.rs", "b.rs", "c.rs"] {
        model.projects[0].change_selection.insert(path.to_string());
    }
    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;
    rt.focus_list_region(&mut model, ActiveListRegion::ChangesList);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5);
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6);

    let theme = Theme::for_settings(&settings);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let sidebar = layout.sidebar.expect("sidebar");
    let rects = selection_rects(&out, sidebar, theme.palette.selected_row);
    assert_contiguous_block(&rects, 4, 3);

    // Non-contiguous subset in Unversioned Files (u1 selected, u2 unselected, OR header+u1+u2 selected)
    model.projects[0].change_selection.clear();
    model.projects[0]
        .change_selection
        .insert("u1.ts".to_string());
    model.projects[0]
        .change_selection
        .insert("u2.ts".to_string());
    let out2 = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.7);
    let rects2 = selection_rects(&out2, sidebar, theme.palette.selected_row);
    // Unversioned Files header + u1.ts + u2.ts -> 3 contiguous rows.
    assert_contiguous_block(&rects2, 3, 3);

    // Isolated selection (a.rs and c.rs selected, b.rs unselected) keeps rounded outer corners on each.
    model.projects[0].change_selection.clear();
    model.projects[0]
        .change_selection
        .insert("a.rs".to_string());
    model.projects[0]
        .change_selection
        .insert("c.rs".to_string());
    let out3 = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.8);
    let rects3 = selection_rects(&out3, sidebar, theme.palette.selected_row);
    assert_eq!(rects3.len(), 2);
    assert_eq!(rects3[0].1, CornerRadius::same(3));
    assert_eq!(rects3[1].1, CornerRadius::same(3));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn changes_tree_view_merges_header_directory_and_child_files() {
    let dir = temp_dir("changes-tree");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/one.rs"), "fn one() {}\n").unwrap();
    std::fs::write(dir.join("src/two.rs"), "fn two() {}\n").unwrap();

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = base_model(&settings);
    let project = ProjectState::open(dir.clone(), &settings, None).expect("open");
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Git;
    model.projects[0].active_worktree_mut().git = Some(RepoSnapshot {
        root: dir.clone(),
        branch: Some("main".to_string()),
        detached: false,
        unborn: false,
        ahead: 0,
        behind: 0,
        changes: vec![change("src/one.rs", false), change("src/two.rs", false)],
        ignored_files: Vec::new(),
        ignored_dirs: Vec::new(),
        head: None,
    });
    model.projects[0]
        .change_selection
        .insert("src/one.rs".to_string());
    model.projects[0]
        .change_selection
        .insert("src/two.rs".to_string());

    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;
    rt.focus_list_region(&mut model, ActiveListRegion::ChangesList);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5);
    // Toggle Group by Directory (^P) just like the user shortcut.
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::Key {
            key: Key::P,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }],
        0.55,
    );
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6);

    let theme = Theme::for_settings(&settings);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let sidebar = layout.sidebar.expect("sidebar");
    // Default header + `src` directory + `one.rs` + `two.rs` -> 4 contiguous rows.
    let rects = selection_rects(&out, sidebar, theme.palette.selected_row);
    assert_contiguous_block(&rects, 4, 3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn files_tree_multi_selection_merges_corners_without_notches() {
    let dir = temp_dir("files-tree");
    std::fs::write(dir.join("a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(dir.join("b.rs"), "fn b() {}\n").unwrap();
    std::fs::write(dir.join("c.rs"), "fn c() {}\n").unwrap();

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = base_model(&settings);
    let project = ProjectState::open(dir.clone(), &settings, None).expect("open");
    model.projects.push(project);
    model.active_project = Some(0);
    model.projects[0].root_expanded = true;
    model.projects[0].reload_tree(&settings);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Files;
    model.ui.tree_selection.insert(PathBuf::from("a.rs"));
    model.ui.tree_selection.insert(PathBuf::from("b.rs"));
    model.ui.tree_selection.insert(PathBuf::from("c.rs"));

    let mut rt = UiRuntime::default();
    rt.focus_list_region(&mut model, ActiveListRegion::FilesTree);
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5);
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6);

    let theme = Theme::for_settings(&settings);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let sidebar = layout.sidebar.expect("sidebar");
    let rects = selection_rects(&out, sidebar, theme.palette.active);
    assert_contiguous_block(&rects, 3, 4);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shelf_multi_selection_has_no_gaps_and_merges_corners() {
    let dir = temp_dir("shelf-list");
    git_ok(&dir, &["init", "-q", "-b", "main"]);
    git_ok(&dir, &["config", "user.name", "Test"]);
    git_ok(&dir, &["config", "user.email", "t@e"]);
    std::fs::write(dir.join("a.txt"), "1\n").unwrap();
    std::fs::write(dir.join("b.txt"), "2\n").unwrap();
    std::fs::write(dir.join("c.txt"), "3\n").unwrap();
    git_ok(&dir, &["add", "."]);
    git_ok(&dir, &["commit", "-q", "-m", "init"]);
    std::fs::write(dir.join("a.txt"), "1b\n").unwrap();
    std::fs::write(dir.join("b.txt"), "2b\n").unwrap();
    std::fs::write(dir.join("c.txt"), "3b\n").unwrap();
    lazecode_git::shelf_save_paths(
        &dir,
        "batch",
        &["a.txt".into(), "b.txt".into(), "c.txt".into()],
    )
    .unwrap();

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = base_model(&settings);
    let project = ProjectState::open(dir.clone(), &settings, None).expect("open");
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Git;

    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Shelf;
    rt.focus_list_region(&mut model, ActiveListRegion::ShelfList);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    // Initial frame discovers shelves; second renders rows.
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5);
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6);

    rt.shelf_selected = Some("batch".to_string());
    rt.shelf_file_sel = vec![
        "a.txt".to_string(),
        "b.txt".to_string(),
        "c.txt".to_string(),
    ];
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.7);

    let theme = Theme::for_settings(&settings);
    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let sidebar = layout.sidebar.expect("sidebar");
    let rects = selection_rects(&out, sidebar, theme.palette.selected_row);
    assert_contiguous_block(&rects, 3, 4);

    let _ = std::fs::remove_dir_all(&dir);
}
