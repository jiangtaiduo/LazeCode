//! Regression tests for PyCharm-aligned Unversioned Files collapsing (`browse`
//! summary row above `UNVERSIONED_INLINE_LIMIT`) and the modal browser.

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, ViewportId, ViewportInfo};
use lazecode_core::{AppModel, Command, ProjectState, Settings, SidebarView, UiState};
use lazecode_git::{Change, ChangeKind, RepoSnapshot};
use lazecode_ui::runtime::{CommitTab, DialogState};
use lazecode_ui::sidebar::UNVERSIONED_INLINE_LIMIT;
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

fn temp_project(tag: &str, changes: Vec<Change>) -> (Settings, PathBuf, AppModel) {
    let dir = std::env::temp_dir().join(format!(
        "lazecode-unversioned-browse-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(dir.join(".gitignore"), "logs/\n").expect("write .gitignore");
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = base_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).expect("open project");
    project.active_worktree_mut().git = Some(RepoSnapshot {
        root: dir.clone(),
        branch: Some("main".to_string()),
        detached: false,
        unborn: false,
        ahead: 0,
        behind: 0,
        changes,
        ignored_files: Vec::new(),
        ignored_dirs: Vec::new(),
        head: None,
    });
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Git;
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

fn click(pos: Pos2) -> Vec<Event> {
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
}

fn texts(output: &egui::FullOutput) -> Vec<(String, Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
        match shape {
            egui::Shape::Text(t) => {
                out.push((t.galley.text().to_string(), t.visual_bounding_rect()))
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

fn untracked(path: String) -> Change {
    Change {
        path,
        staged: None,
        unstaged: None,
        untracked: true,
        conflicted: false,
        additions: 0,
        deletions: 0,
        binary: false,
    }
}

#[test]
fn large_unversioned_collapses_into_summary_row_and_opens_browse_dialog() {
    let mut changes = vec![Change {
        path: ".gitignore".to_string(),
        staged: None,
        unstaged: Some(ChangeKind::Modified),
        untracked: false,
        conflicted: false,
        additions: 1,
        deletions: 0,
        binary: false,
    }];
    let nm_count = UNVERSIONED_INLINE_LIMIT;
    for i in 0..nm_count {
        changes.push(untracked(format!(
            "expert-agent/node_modules/pkg-{i:04}/index.js"
        )));
    }
    for i in 0..5 {
        changes.push(untracked(format!("expert-agent/packages/pkg-{i}/mod.ts")));
    }

    let (settings, dir, mut model) = temp_project("large", changes);
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;

    let out0 = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.1);
    let rendered0 = texts(&out0);
    assert!(rendered0.iter().any(|(t, _)| t == "Unversioned Files"));
    assert!(rendered0.iter().any(|(t, _)| t == "1,005 files"));
    let browse_rect = rendered0
        .iter()
        .find(|(t, _)| t == "browse")
        .map(|(_, r)| *r)
        .expect("browse link must render");
    assert!(
        !rendered0.iter().any(|(t, _)| t == "node_modules"),
        "large unversioned tree must stay collapsed behind browse"
    );

    // Click `browse` -> opens `DialogState::UnversionedFiles`.
    let out1 = draw_frame(&ctx, &mut model, &mut rt, click(browse_rect.center()), 0.2);
    assert!(matches!(rt.dialog, DialogState::UnversionedFiles { .. }));
    let rendered1 = texts(&out1);
    assert!(rendered1.iter().any(|(t, _)| t == "expert-agent"));
    assert!(rendered1.iter().any(|(t, _)| t == "node_modules"));
    assert!(rendered1.iter().any(|(t, _)| t == "1,000 files"));
    assert!(rendered1.iter().any(|(t, _)| t == "packages"));
    assert!(rendered1.iter().any(|(t, _)| t == "5 files"));
    assert!(
        !rendered1.iter().any(|(t, _)| t == "mod.ts"),
        "deep child folders start collapsed in modal"
    );

    // Select `packages` folder and click `+` (Add to VCS).
    let packages_rect = rendered1
        .iter()
        .find(|(t, _)| t == "packages")
        .map(|(_, r)| *r)
        .expect("packages row");
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click(packages_rect.center()),
        0.3,
    );
    // Let one frame settle so the toolbar `+` button transitions from Sense::hover() to Sense::click().
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.35);
    // Modal on 1440x900: width=620 (left=410), height=560 (top=170), header=44, toolbar=28 -> `+` at (428, 228).
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click(Pos2::new(428.0, 228.0)),
        0.4,
    );
    let added = model
        .commands
        .iter()
        .find_map(|cmd| match cmd {
            Command::AddToVcs(paths) => Some(paths.clone()),
            _ => None,
        })
        .expect("AddToVcs queued");
    assert_eq!(added.len(), 5);
    assert!(added
        .iter()
        .all(|p| p.starts_with("expert-agent/packages/")));

    // Expand All (right side of toolbar: right=1030, expand at 1030-42=988, y=228) reveals child items.
    let out2 = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click(Pos2::new(988.0, 228.0)),
        0.5,
    );
    let rendered2 = texts(&out2);
    assert!(
        rendered2.iter().any(|(t, _)| t == "index.js"),
        "Expand All must reveal node_modules child files in the visible window"
    );

    // Collapse All (right=1030, collapse at 1030-18=1012, y=228) collapses directories again.
    let out3 = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        click(Pos2::new(1012.0, 228.0)),
        0.6,
    );
    let rendered3 = texts(&out3);
    assert!(!rendered3.iter().any(|(t, _)| t == "index.js"));

    // Click Close button.
    let close_rect = rendered3
        .iter()
        .find(|(t, _)| t == "Close")
        .map(|(_, r)| *r)
        .expect("Close button");
    let _ = draw_frame(&ctx, &mut model, &mut rt, click(close_rect.center()), 0.7);
    assert!(matches!(rt.dialog, DialogState::None));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn small_unversioned_renders_inline_without_browse_summary() {
    let changes = vec![
        untracked("alpha.txt".to_string()),
        untracked("dir/beta.txt".to_string()),
    ];
    let (settings, dir, mut model) = temp_project("small", changes);
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;

    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.1);
    let rendered = texts(&out);
    assert!(rendered.iter().any(|(t, _)| t == "Unversioned Files"));
    assert!(rendered.iter().any(|(t, _)| t == "alpha.txt"));
    assert!(!rendered.iter().any(|(t, _)| t == "browse"));

    let _ = std::fs::remove_dir_all(&dir);
}
