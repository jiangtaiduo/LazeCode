//! Regression tests for Git context menus, dialogs, shelf isolation,
//! commit ordering, and EN/ZH localization verified during the full Git audit.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command as StdCommand;

use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use lazecode_core::{AppModel, Command, Language, ProjectState, Settings, SidebarView, UiState};
use lazecode_ui::runtime::{CommitTab, DialogState, MenuKind};
use lazecode_ui::{app_ui::draw, install_fonts, UiRuntime};

const W: f32 = 1440.0;
const H: f32 = 900.0;

fn make_model(settings: &Settings) -> AppModel {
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

fn git_ok(dir: &std::path::Path, args: &[&str]) -> String {
    let out = StdCommand::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_fixture(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lazecode-git-menu-reg-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("notes")).unwrap();
    git_ok(&dir, &["init", "-q", "-b", "main"]);
    git_ok(&dir, &["config", "user.name", "Test"]);
    git_ok(&dir, &["config", "user.email", "t@e"]);
    std::fs::write(dir.join("README.md"), "base\n").unwrap();
    git_ok(&dir, &["add", "."]);
    git_ok(&dir, &["commit", "-q", "-m", "c1"]);
    std::fs::write(dir.join("README.md"), "base\nsecond\n").unwrap();
    git_ok(&dir, &["add", "."]);
    git_ok(&dir, &["commit", "-q", "-m", "c2"]);
    dir.canonicalize().unwrap_or(dir)
}

fn step_frame(
    ctx: &egui::Context,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    step: &mut u64,
    events: Vec<Event>,
) -> Vec<(String, Rect)> {
    *step += 1;
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H));
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo {
            native_pixels_per_point: Some(2.0),
            inner_rect: Some(rect),
            outer_rect: Some(rect),
            focused: Some(true),
            ..Default::default()
        },
    );
    let raw = RawInput {
        screen_rect: Some(rect),
        viewports,
        time: Some(1.0 + *step as f64 * 0.016),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(raw, |ui| {
        draw(ui, model, rt);
    });
    output.textures_delta.clear();
    let mut out = Vec::new();
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
        match shape {
            egui::Shape::Text(t) => {
                let r = t.visual_bounding_rect();
                if r.min.is_finite() && r.max.is_finite() && r.width() > 0.0 && r.height() > 0.0 {
                    out.push((t.galley.text().to_string(), r));
                }
            }
            egui::Shape::Vec(v) => {
                for s in v {
                    walk(s, out);
                }
            }
            _ => {}
        }
    }
    for c in &output.shapes {
        walk(&c.shape, &mut out);
    }
    out
}

fn click_pos(
    ctx: &egui::Context,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    step: &mut u64,
    pos: Pos2,
    btn: PointerButton,
) -> Vec<(String, Rect)> {
    step_frame(ctx, model, rt, step, vec![Event::PointerMoved(pos)]);
    step_frame(
        ctx,
        model,
        rt,
        step,
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: btn,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    step_frame(
        ctx,
        model,
        rt,
        step,
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: btn,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    )
}

#[test]
fn tree_git_add_expands_directory_to_pending_files() {
    let dir = init_fixture("tree-dir-add");
    std::fs::write(dir.join("notes/a.txt"), "one\n").unwrap();
    std::fs::write(dir.join("notes/b.txt"), "two\n").unwrap();
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    project.git = Some(lazecode_git::snapshot(&dir).unwrap());
    model.projects.push(project);
    model.active_project = Some(0);
    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut step = 0;

    let anchor = Rect::from_min_size(Pos2::new(60.0, 200.0), Vec2::new(140.0, 20.0));
    rt.open_menu(
        MenuKind::TreeContext {
            project: 0,
            is_dir: true,
        },
        anchor,
        Some("notes".into()),
    );
    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let git_pos = texts
        .iter()
        .rev()
        .find(|(s, _)| s == "Git")
        .unwrap()
        .1
        .center();
    let sub = step_frame(&ctx, &mut model, &mut rt, &mut step, vec![Event::PointerMoved(git_pos)]);
    let add_pos = sub
        .iter()
        .rev()
        .find(|(s, _)| s == "Add")
        .unwrap()
        .1
        .center();
    click_pos(&ctx, &mut model, &mut rt, &mut step, add_pos, PointerButton::Primary);

    let staged_paths = model.commands.iter().find_map(|c| match c {
        Command::Stage(paths) => Some(paths.clone()),
        _ => None,
    });
    let mut paths = staged_paths.expect("Command::Stage queued");
    paths.sort();
    assert_eq!(paths, vec!["notes/a.txt", "notes/b.txt"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn log_commit_menu_compare_versions_respects_log_order_not_click_order() {
    let dir = init_fixture("log-order");
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    let commits = lazecode_git::log(&dir, lazecode_git::LogOptions::default()).unwrap();
    assert!(commits.len() >= 2);
    let newer = commits[0].id.clone();
    let older = commits[1].id.clone();
    project.log = commits;
    // Simulate user clicking older first, then newer second.
    project.selected_commits = vec![older.clone(), newer.clone()];
    model.projects.push(project);
    model.active_project = Some(0);
    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut step = 0;

    let anchor = Rect::from_min_size(Pos2::new(400.0, 500.0), Vec2::new(140.0, 22.0));
    rt.open_menu(
        MenuKind::LogCommitMenu { project: 0 },
        anchor,
        Some(newer.clone()),
    );
    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let cmp_pos = texts
        .iter()
        .rev()
        .find(|(s, _)| s == "Compare versions")
        .unwrap()
        .1
        .center();
    click_pos(&ctx, &mut model, &mut rt, &mut step, cmp_pos, PointerButton::Primary);

    let opened = model.commands.iter().find_map(|c| match c {
        Command::CompareOpen { from, to } => Some((from.clone(), to.clone())),
        _ => None,
    });
    assert_eq!(opened, Some((older, newer)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn confirm_delete_shelf_copy_and_return_path_follow_purge_and_origin() {
    let dir = init_fixture("shelf-del");
    std::fs::write(dir.join("README.md"), "shelf one\n").unwrap();
    lazecode_git::shelf_save_paths(&dir, "s1", &["README.md".into()]).unwrap();
    std::fs::write(dir.join("README.md"), "shelf two\n").unwrap();
    lazecode_git::shelf_save_paths(&dir, "s2", &["README.md".into()]).unwrap();

    let settings = Settings {
        language: Language::Chinese,
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    model.projects.push(project);
    model.active_project = Some(0);
    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut step = 0;

    // 1) Deleted from sidebar (`from_manager: false`): copy says Recently Deleted, confirm closes dialog.
    rt.dialog = DialogState::ConfirmDeleteShelf {
        name: "s1".into(),
        purge: false,
        from_manager: false,
    };
    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert!(
        texts.iter().any(|(s, _)| s.contains("最近删除")),
        "soft delete copy must mention Recently Deleted"
    );
    assert!(
        !texts.iter().any(|(s, _)| s.contains("永久移除")),
        "soft delete must not claim permanent removal"
    );
    let del_pos = texts
        .iter()
        .rev()
        .find(|(s, _)| s == "删除")
        .unwrap()
        .1
        .center();
    click_pos(&ctx, &mut model, &mut rt, &mut step, del_pos, PointerButton::Primary);
    assert!(
        matches!(rt.dialog, DialogState::None),
        "sidebar delete must not open ShelfManager"
    );

    // 2) Deleted from ShelfManager (`from_manager: true`): confirm returns to ShelfManager.
    rt.dialog = DialogState::ConfirmDeleteShelf {
        name: "s2".into(),
        purge: false,
        from_manager: true,
    };
    let texts2 = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let del_pos2 = texts2
        .iter()
        .rev()
        .find(|(s, _)| s == "删除")
        .unwrap()
        .1
        .center();
    click_pos(&ctx, &mut model, &mut rt, &mut step, del_pos2, PointerButton::Primary);
    assert!(
        matches!(rt.dialog, DialogState::ShelfManager { .. }),
        "manager delete must return to ShelfManager"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zh_git_menus_and_dialogs_have_no_mixed_english_leaks() {
    let dir = init_fixture("zh-i18n");
    std::fs::write(dir.join("README.md"), "shelf file\n").unwrap();
    lazecode_git::shelf_save_paths(&dir, "zh-shelf", &["README.md".into()]).unwrap();
    lazecode_git::shelf_delete(&dir, "zh-shelf").unwrap();

    let settings = Settings {
        language: Language::Chinese,
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    project.git = Some(lazecode_git::snapshot(&dir).unwrap());
    project.branches = lazecode_git::branches(&dir).unwrap_or_default();
    project.branch_query = "main".into();
    project.compare_session = Some(lazecode_core::model::CompareSession {
        from: "HEAD~1".into(),
        to: "HEAD".into(),
        local: false,
        minimized: false,
        loading: false,
        files: vec![lazecode_git::CompareFile {
            path: "README.md".into(),
            status: 'M',
            additions: 1,
            deletions: 0,
        }],
        nav_order: vec!["README.md".into()],
        group_by_dir: true,
        selected: None,
        root_expanded: true,
        collapsed: HashSet::new(),
    });
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Compare;

    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut step = 0;

    // CompareDrawer shows localized count ("1 个文件", not "1 file")
    let cmp_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert!(cmp_texts.iter().any(|(s, _)| s == "1 个文件"));
    assert!(!cmp_texts.iter().any(|(s, _)| s == "1 file"));

    // InteractiveRebase title is pure Chinese without "onto"
    rt.dialog = DialogState::InteractiveRebase {
        onto: "abc1234".into(),
        todos: vec![],
    };
    let ir_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert!(ir_texts.iter().any(|(s, _)| s == "交互式变基到 abc1234"));
    assert!(!ir_texts.iter().any(|(s, _)| s.contains(" onto ")));
    rt.dialog = DialogState::None;

    // Shelf deleted EN singular count check ("1 file, ...") + ZH count ("1 个文件，...")
    model.ui.sidebar_view = SidebarView::Git;
    rt.commit_tab = CommitTab::Shelf;
    let sh_zh = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert!(sh_zh.iter().any(|(s, _)| s.starts_with("1 个文件")));
    model.settings.language = Language::English;
    let sh_en = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert!(sh_en.iter().any(|(s, _)| s.starts_with("1 file,")));
    assert!(!sh_en.iter().any(|(s, _)| s.starts_with("1 files")));

    // Branch submenu in ZH does not mix "onto" or "into"
    model.settings.language = Language::Chinese;
    let anchor = Rect::from_min_size(Pos2::new(240.0, 32.0), Vec2::new(140.0, 24.0));
    rt.open_menu(MenuKind::Branch, anchor, None);
    let bm = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    if let Some(pos) = bm.iter().rev().find(|(s, _)| s == "main").map(|(_, r)| r.center()) {
        let sub = step_frame(&ctx, &mut model, &mut rt, &mut step, vec![Event::PointerMoved(pos)]);
        assert!(!sub.iter().any(|(s, _)| s.contains(" onto ") || s.contains(" into ")));
    }
    rt.menu = None;

    // ChangeFileContext "Shelve Changes..." says "架藏更改…", not "贮藏更改…"
    rt.commit_tab = CommitTab::Commit;
    rt.open_menu(
        MenuKind::ChangeFileContext { project: 0 },
        Rect::from_min_size(Pos2::new(140.0, 180.0), Vec2::new(140.0, 20.0)),
        Some("README.md".into()),
    );
    let cfc = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert!(cfc.iter().any(|(s, _)| s == "架藏更改…"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shelf_sidebar_right_click_isolates_cross_shelf_selection() {
    let dir = init_fixture("shelf-right-click");
    std::fs::write(dir.join("README.md"), "shelf alpha\n").unwrap();
    lazecode_git::shelf_save_paths(&dir, "alpha", &["README.md".into()]).unwrap();
    std::fs::write(dir.join("other.txt"), "shelf beta\n").unwrap();
    git_ok(&dir, &["add", "other.txt"]);
    git_ok(&dir, &["commit", "-q", "-m", "add other"]);
    std::fs::write(dir.join("other.txt"), "shelf beta edited\n").unwrap();
    lazecode_git::shelf_save_paths(&dir, "beta", &["other.txt".into()]).unwrap();

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Git;

    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Shelf;
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut step = 0;

    // Frame 1 loads shelves; frame 2 renders both expanded shelves (`alpha` and `beta`).
    step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());

    let alpha_pos = texts
        .iter()
        .find(|(s, _)| s == "README.md")
        .expect("alpha file row rendered")
        .1
        .center();
    click_pos(&ctx, &mut model, &mut rt, &mut step, alpha_pos, PointerButton::Primary);
    assert_eq!(rt.shelf_selected.as_deref(), Some("alpha"));
    assert_eq!(rt.shelf_file_sel, vec!["README.md".to_string()]);

    let texts2 = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let beta_pos = texts2
        .iter()
        .find(|(s, _)| s == "other.txt")
        .expect("beta file row rendered")
        .1
        .center();
    click_pos(&ctx, &mut model, &mut rt, &mut step, beta_pos, PointerButton::Secondary);

    let payload = rt
        .menu
        .as_ref()
        .and_then(|m| m.payload.as_deref())
        .expect("ShelfContext menu opened");
    assert!(payload.starts_with("beta\u{1}0\u{1}other.txt"), "got '{payload}'");
    assert!(
        !payload.contains("README.md"),
        "right-clicking beta file must never include alpha selection: '{payload}'"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
