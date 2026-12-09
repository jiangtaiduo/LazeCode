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
    let dir = std::env::temp_dir().join(format!(
        "lazecode-git-menu-reg-{}-{name}",
        std::process::id()
    ));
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
    let sub = step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::PointerMoved(git_pos)],
    );
    let add_pos = sub
        .iter()
        .rev()
        .find(|(s, _)| s == "Add")
        .unwrap()
        .1
        .center();
    click_pos(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        add_pos,
        PointerButton::Primary,
    );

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
    click_pos(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        cmp_pos,
        PointerButton::Primary,
    );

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
    click_pos(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        del_pos,
        PointerButton::Primary,
    );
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
    click_pos(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        del_pos2,
        PointerButton::Primary,
    );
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
    if let Some(pos) = bm
        .iter()
        .rev()
        .find(|(s, _)| s == "main")
        .map(|(_, r)| r.center())
    {
        let sub = step_frame(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            vec![Event::PointerMoved(pos)],
        );
        assert!(!sub
            .iter()
            .any(|(s, _)| s.contains(" onto ") || s.contains(" into ")));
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
    click_pos(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        alpha_pos,
        PointerButton::Primary,
    );
    assert_eq!(rt.shelf_selected.as_deref(), Some("alpha"));
    assert_eq!(rt.shelf_file_sel, vec!["README.md".to_string()]);

    let texts2 = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let beta_pos = texts2
        .iter()
        .find(|(s, _)| s == "other.txt")
        .expect("beta file row rendered")
        .1
        .center();
    click_pos(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        beta_pos,
        PointerButton::Secondary,
    );

    let payload = rt
        .menu
        .as_ref()
        .and_then(|m| m.payload.as_deref())
        .expect("ShelfContext menu opened");
    assert!(
        payload.starts_with("beta\u{1}0\u{1}other.txt"),
        "got '{payload}'"
    );
    assert!(
        !payload.contains("README.md"),
        "right-clicking beta file must never include alpha selection: '{payload}'"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn find_label(texts: &[(String, Rect)], label: &str) -> Rect {
    texts
        .iter()
        .rev()
        .find(|(s, _)| s == label)
        .map(|(_, r)| *r)
        .unwrap_or_else(|| {
            panic!(
                "missing label '{label}' in {:?}",
                texts.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>()
            )
        })
}

fn run_ui_frame_output(
    ctx: &egui::Context,
    model: &mut lazecode_core::AppModel,
    rt: &mut UiRuntime,
    step: &mut u64,
    events: Vec<Event>,
) -> egui::FullOutput {
    *step += 1;
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 820.0));
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo {
            native_pixels_per_point: Some(1.0),
            inner_rect: Some(rect),
            outer_rect: Some(rect),
            focused: Some(true),
            ..Default::default()
        },
    );
    let next_time = 1.0 + *step as f64 * 0.016;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(rect),
            viewports,
            time: Some(next_time),
            events,
            ..Default::default()
        },
        |ui| lazecode_ui::app_ui::draw(ui, model, rt),
    );
    output.textures_delta.clear();
    output
}

fn click_output_pos(
    ctx: &egui::Context,
    model: &mut lazecode_core::AppModel,
    rt: &mut UiRuntime,
    step: &mut u64,
    pos: Pos2,
) -> egui::FullOutput {
    let _ = run_ui_frame_output(ctx, model, rt, step, vec![Event::PointerMoved(pos)]);
    let _ = run_ui_frame_output(
        ctx,
        model,
        rt,
        step,
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    run_ui_frame_output(
        ctx,
        model,
        rt,
        step,
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    )
}

#[test]
fn worktree_popup_lists_all_registered_worktrees_switches_and_removes() {
    use lazecode_core::Command;
    use lazecode_ui::runtime::DialogState;

    let dir = init_fixture("worktree-popup-4");
    git_ok(&dir, &["branch", "conflict-b"]);
    git_ok(&dir, &["branch", "new-branch-test"]);
    git_ok(&dir, &["branch", "temp-worktree"]);
    git_ok(&dir, &["checkout", "-q", "-b", "pick-test"]);
    for name in ["conflict-b", "new-branch-test", "temp-worktree"] {
        let wt_dir = dir.join(".worktrees").join(name);
        git_ok(&dir, &["worktree", "add", wt_dir.to_str().unwrap(), name]);
    }

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    assert_eq!(project.worktrees.len(), 1);
    assert_eq!(project.git_worktrees.len(), 4);
    model.projects.push(project);
    model.active_project = Some(0);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let mut step = 0;
    let anchor = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(4.0));

    for lang in [Language::English, Language::Chinese] {
        model.settings.language = lang;
        model.commands.clear();
        rt.dialog = DialogState::None;

        rt.open_menu(MenuKind::Worktree, anchor, None);
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());

        let expected_title = if lang.is_zh() {
            "工作树"
        } else {
            "Worktrees"
        };
        let expected_attached = if lang.is_zh() {
            "4 个工作树"
        } else {
            "4 attached"
        };
        let expected_new = if lang.is_zh() {
            "新建工作树…"
        } else {
            "New worktree…"
        };
        assert!(texts.iter().any(|(s, _)| s == expected_title));
        assert!(texts.iter().any(|(s, _)| s == expected_attached));
        assert!(texts.iter().any(|(s, _)| s == expected_new));
        for branch in [
            "pick-test",
            "conflict-b",
            "new-branch-test",
            "temp-worktree",
        ] {
            assert!(
                texts.iter().any(|(s, _)| s == branch),
                "missing worktree branch '{branch}'"
            );
        }

        // Clicking an unattached linked worktree switches to its checkout by name.
        let target = find_label(&texts, "conflict-b");
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            target.center(),
            PointerButton::Primary,
        );
        assert!(
            model.commands.iter().any(|cmd| matches!(
                cmd,
                Command::SwitchWorktree(name) if name == "conflict-b"
            )),
            "expected SwitchWorktree command, got {:?}",
            model.commands
        );

        // Re-open menu and click the remove icon on an unattached linked worktree row.
        rt.open_menu(MenuKind::Worktree, anchor, None);
        let texts2 = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let remove_row = find_label(&texts2, "new-branch-test");
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            Pos2::new(410.0, remove_row.top() - 4.0),
            PointerButton::Primary,
        );
        assert!(
            matches!(
                &rt.dialog,
                DialogState::RemoveWorktree { name, worktree_path, .. }
                    if name == "new-branch-test"
                        && worktree_path.ends_with(".worktrees/new-branch-test")
            ),
            "expected RemoveWorktree dialog"
        );
        rt.dialog = DialogState::None;
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn branch_popup_actions_and_submenus_work_in_en_and_zh() {
    use lazecode_core::Command;
    use lazecode_git::{BranchInfo, PullMode, RemoteInfo};
    use lazecode_ui::runtime::DialogState;

    let dir = init_fixture("branch-popup-submenus");
    git_ok(&dir, &["checkout", "-q", "-b", "pick-test"]);
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    project.branches = vec![
        BranchInfo {
            name: "pick-test".into(),
            full_name: "refs/heads/pick-test".into(),
            remote: false,
            current: true,
            target: "1111111".into(),
            tracking: None,
            ahead: 0,
            behind: 0,
        },
        BranchInfo {
            name: "conflict-b".into(),
            full_name: "refs/heads/conflict-b".into(),
            remote: false,
            current: false,
            target: "2222222".into(),
            tracking: Some("origin/conflict-b".into()),
            ahead: 0,
            behind: 1,
        },
        BranchInfo {
            name: "origin/docs-only".into(),
            full_name: "refs/remotes/origin/docs-only".into(),
            remote: true,
            current: false,
            target: "3333333".into(),
            tracking: None,
            ahead: 0,
            behind: 0,
        },
    ];
    project.tags = vec!["v0.1.1".into()];
    project.remotes = vec![RemoteInfo {
        name: "origin".into(),
        url: "https://example.com/repo.git".into(),
    }];
    model.projects.push(project);
    model.active_project = Some(0);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let mut step = 0;
    let anchor = Rect::from_min_size(Pos2::new(180.0, 28.0), Vec2::new(140.0, 24.0));

    for lang in [Language::English, Language::Chinese] {
        model.settings.language = lang;

        // Top actions: Update Project... -> Pull dialog, Push... -> Push dialog, New Branch... -> NewBranch
        for (en, zh, check) in [
            ("Update Project...", "更新项目...", "pull"),
            ("Push...", "推送...", "push"),
            ("New Branch...", "新建分支...", "new_branch"),
        ] {
            rt.dialog = DialogState::None;
            rt.open_menu(MenuKind::Branch, anchor, None);
            let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
            let label = if lang.is_zh() { zh } else { en };
            let r = find_label(&texts, label);
            click_pos(
                &ctx,
                &mut model,
                &mut rt,
                &mut step,
                r.center(),
                PointerButton::Primary,
            );
            match check {
                "pull" => assert!(matches!(rt.dialog, DialogState::Pull { .. })),
                "push" => assert!(matches!(rt.dialog, DialogState::Push { .. })),
                "new_branch" => assert!(matches!(rt.dialog, DialogState::NewBranch { .. })),
                _ => unreachable!(),
            }
        }
        rt.dialog = DialogState::None;

        // Commit... switches to Commit drawer
        rt.commit_tab = CommitTab::Shelf;
        model.ui.sidebar_visible = false;
        rt.open_menu(MenuKind::Branch, anchor, None);
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let commit_lbl = if lang.is_zh() {
            "提交..."
        } else {
            "Commit..."
        };
        let r = find_label(&texts, commit_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            r.center(),
            PointerButton::Primary,
        );
        assert!(model.ui.sidebar_visible);
        assert_eq!(rt.commit_tab, CommitTab::Commit);

        // Remote branch submenu: `origin/docs-only` (expand `origin` dir if collapsed).
        rt.open_menu(MenuKind::Branch, anchor, None);
        let mut bm = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        if !bm.iter().any(|(s, _)| s == "docs-only") {
            let origin_r = find_label(&bm, "origin");
            bm = {
                click_pos(
                    &ctx,
                    &mut model,
                    &mut rt,
                    &mut step,
                    origin_r.center(),
                    PointerButton::Primary,
                );
                step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new())
            };
        }
        rt.menu = None;

        for (en, zh, expect_mode) in [
            (
                "Pull into 'pick-test' Using Rebase",
                "使用变基将 'origin/docs-only' 拉取到 'pick-test'",
                PullMode::Rebase,
            ),
            (
                "Pull into 'pick-test' Using Merge",
                "使用合并将 'origin/docs-only' 拉取到 'pick-test'",
                PullMode::Merge,
            ),
        ] {
            model.commands.clear();
            rt.open_menu(MenuKind::Branch, anchor, None);
            let bm = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
            let row = find_label(&bm, "docs-only");
            click_pos(
                &ctx,
                &mut model,
                &mut rt,
                &mut step,
                row.center(),
                PointerButton::Primary,
            );
            let sub = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
            let item_lbl = if lang.is_zh() { zh } else { en };
            let item = find_label(&sub, item_lbl);
            click_pos(
                &ctx,
                &mut model,
                &mut rt,
                &mut step,
                item.center(),
                PointerButton::Primary,
            );
            assert!(
                model.commands.iter().any(|cmd| matches!(
                    cmd,
                    Command::PullBranch { remote_branch, mode }
                        if remote_branch == "origin/docs-only" && *mode == expect_mode
                )),
                "missing PullBranch for '{item_lbl}', got {:?}",
                model.commands
            );
        }

        // Remote submenu Checkout and Rebase
        rt.open_menu(MenuKind::Branch, anchor, None);
        let bm = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let row = find_label(&bm, "docs-only");
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            row.center(),
            PointerButton::Primary,
        );
        let sub = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let cr_lbl = if lang.is_zh() {
            "检出并变基到 'pick-test'..."
        } else {
            "Checkout and Rebase onto 'pick-test'..."
        };
        let cr = find_label(&sub, cr_lbl);
        model.commands.clear();
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            cr.center(),
            PointerButton::Primary,
        );
        assert!(model.commands.iter().any(|cmd| matches!(
            cmd,
            Command::CheckoutAndRebase { branch, onto }
                if branch == "origin/docs-only" && onto == "pick-test"
        )));

        // Non-current local branch `conflict-b`: Update -> Command::UpdateBranches(["conflict-b"])
        model.commands.clear();
        rt.open_menu(MenuKind::Branch, anchor, None);
        let bm = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let row = find_label(&bm, "conflict-b");
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            row.center(),
            PointerButton::Primary,
        );
        let sub = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let upd_lbl = if lang.is_zh() { "更新" } else { "Update" };
        let upd = find_label(&sub, upd_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            upd.center(),
            PointerButton::Primary,
        );
        assert!(
            model.commands.iter().any(|cmd| matches!(
                cmd,
                Command::UpdateBranches(branches) if branches == &vec!["conflict-b".to_string()]
            )),
            "expected UpdateBranches(['conflict-b']), got {:?}",
            model.commands
        );

        // Tag submenu `v0.1.1`: Checkout, Merge, Push to origin, Delete
        for (en, zh, check) in [
            ("Checkout", "检出", "checkout"),
            (
                "Merge 'v0.1.1' into 'pick-test'",
                "将 'v0.1.1' 合并到 'pick-test'",
                "merge",
            ),
            ("Push to origin", "推送到 origin", "push_tag"),
            ("Delete", "删除", "delete_tag"),
        ] {
            model.commands.clear();
            rt.open_menu(MenuKind::Branch, anchor, None);
            let bm = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
            let row = find_label(&bm, "v0.1.1");
            click_pos(
                &ctx,
                &mut model,
                &mut rt,
                &mut step,
                row.center(),
                PointerButton::Primary,
            );
            let sub = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
            let lbl = if lang.is_zh() { zh } else { en };
            let r = find_label(&sub, lbl);
            click_pos(
                &ctx,
                &mut model,
                &mut rt,
                &mut step,
                r.center(),
                PointerButton::Primary,
            );
            match check {
                "checkout" => assert!(model.commands.iter().any(|cmd| matches!(
                    cmd,
                    Command::CheckoutRevision(t) if t == "v0.1.1"
                ))),
                "merge" => assert!(model.commands.iter().any(|cmd| matches!(
                    cmd,
                    Command::Merge { ref_name } if ref_name == "v0.1.1"
                ))),
                "push_tag" => assert!(model.commands.iter().any(|cmd| matches!(
                    cmd,
                    Command::PushTag { remote, tag } if remote == "origin" && tag == "v0.1.1"
                ))),
                "delete_tag" => assert!(model.commands.iter().any(|cmd| matches!(
                    cmd,
                    Command::DeleteTag(t) if t == "v0.1.1"
                ))),
                _ => unreachable!(),
            }
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn branch_context_single_and_multi_select_consistency_and_confirmation() {
    use lazecode_core::{Command, TabKind};
    use lazecode_git::BranchInfo;
    use lazecode_ui::runtime::DialogState;

    let dir = init_fixture("branch-context-menus");
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    project.branches = vec![
        BranchInfo {
            name: "main".into(),
            full_name: "refs/heads/main".into(),
            remote: false,
            current: true,
            target: "111".into(),
            tracking: None,
            ahead: 0,
            behind: 0,
        },
        BranchInfo {
            name: "b1".into(),
            full_name: "refs/heads/b1".into(),
            remote: false,
            current: false,
            target: "222".into(),
            tracking: Some("origin/b1".into()),
            ahead: 0,
            behind: 1,
        },
        BranchInfo {
            name: "b2".into(),
            full_name: "refs/heads/b2".into(),
            remote: false,
            current: false,
            target: "333".into(),
            tracking: None,
            ahead: 0,
            behind: 0,
        },
    ];
    model.projects.push(project);
    model.active_project = Some(0);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let mut step = 0;
    let _ = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let anchor = Rect::from_min_size(Pos2::new(260.0, 220.0), Vec2::splat(4.0));

    for lang in [Language::English, Language::Chinese] {
        model.settings.language = lang;

        // Single select on `b1`
        model.projects[0].ref_selection = vec!["b1".into()];
        let fav_en = if lang.is_zh() {
            "取消收藏"
        } else {
            "Mark favorite"
        };
        let fav_zh = if lang.is_zh() {
            "取消收藏"
        } else {
            "Mark favorite"
        };
        for (en, zh, kind) in [
            ("Checkout branch", "检出分支", "checkout"),
            (
                "Show Diff with Working Tree",
                "与工作区比较差异",
                "diff_local",
            ),
            ("Merge into current", "合并到当前分支", "merge"),
            ("Rebase current onto", "变基当前分支到此处", "rebase"),
            ("Set log filter", "设为日志过滤", "filter"),
            (fav_en, fav_zh, "fav"),
        ] {
            model.commands.clear();
            rt.open_menu(
                MenuKind::BranchContext { project: 0 },
                anchor,
                Some("b1\u{1}local".into()),
            );
            let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
            let r = find_label(&texts, if lang.is_zh() { zh } else { en });
            click_pos(
                &ctx,
                &mut model,
                &mut rt,
                &mut step,
                r.center(),
                PointerButton::Primary,
            );
            match kind {
                "checkout" => assert!(
                    model
                        .commands
                        .iter()
                        .any(|c| matches!(c, Command::CheckoutBranch(b) if b == "b1")),
                    "got commands: {:?}",
                    model.commands
                ),
                "diff_local" => assert!(
                    model.commands.iter().any(
                        |c| matches!(c, Command::OpenCompareWithLocal { commit } if commit == "b1")
                    ),
                    "got commands: {:?}",
                    model.commands
                ),
                "merge" => assert!(
                    model
                        .commands
                        .iter()
                        .any(|c| matches!(c, Command::Merge { ref_name } if ref_name == "b1")),
                    "got commands: {:?}",
                    model.commands
                ),
                "rebase" => assert!(
                    model
                        .commands
                        .iter()
                        .any(|c| matches!(c, Command::Rebase { onto } if onto == "b1")),
                    "got commands: {:?}",
                    model.commands
                ),
                "filter" => {
                    assert_eq!(model.projects[0].log_query.branch, "b1");
                    assert!(
                        model
                            .commands
                            .iter()
                            .any(|c| matches!(c, Command::LogFilterChanged)),
                        "got commands: {:?}",
                        model.commands
                    );
                }
                "fav" => {
                    if lang.is_zh() {
                        assert!(!model.is_favorite_branch(&model.projects[0].root, "b1"));
                    } else {
                        assert!(model.is_favorite_branch(&model.projects[0].root, "b1"));
                    }
                }
                _ => unreachable!(),
            }
        }

        // Multi-select `["b1", "b2"]`: Compare branches... & Show files diff... share consistent [0]/[1]
        model.projects[0].ref_selection = vec!["b1".into(), "b2".into()];
        rt.open_menu(
            MenuKind::BranchContext { project: 0 },
            anchor,
            Some("b1\u{1}local".into()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let cmp_lbl = if lang.is_zh() {
            "比较所选两个分支…"
        } else {
            "Compare branches…"
        };
        let cmp_r = find_label(&texts, cmp_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            cmp_r.center(),
            PointerButton::Primary,
        );
        assert!(model.projects[0].tabs.iter().any(
            |t| matches!(&t.kind, TabKind::Compare(cmp) if cmp.left == "b1" && cmp.right == "b2")
        ));

        model.commands.clear();
        rt.open_menu(
            MenuKind::BranchContext { project: 0 },
            anchor,
            Some("b1\u{1}local".into()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let files_diff_lbl = if lang.is_zh() {
            "显示文件差异…"
        } else {
            "Show files diff…"
        };
        let fd_r = find_label(&texts, files_diff_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            fd_r.center(),
            PointerButton::Primary,
        );
        assert!(
            model.commands.iter().any(|c| matches!(
                c,
                Command::CompareOpen { from, to } if from == "b1" && to == "b2"
            )),
            "got commands: {:?}",
            model.commands
        );

        // Update selected
        model.commands.clear();
        rt.open_menu(
            MenuKind::BranchContext { project: 0 },
            anchor,
            Some("b1\u{1}local".into()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let upd_lbl = if lang.is_zh() {
            "更新选中项"
        } else {
            "Update selected"
        };
        let u_r = find_label(&texts, upd_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            u_r.center(),
            PointerButton::Primary,
        );
        assert!(
            model.commands.iter().any(|c| matches!(
                c,
                Command::UpdateBranches(v) if v == &vec!["b1".to_string(), "b2".to_string()]
            )),
            "got commands: {:?}",
            model.commands
        );

        // Delete selected branches opens confirmation dialog FIRST, then confirming emits DeleteBranches
        model.commands.clear();
        rt.dialog = DialogState::None;
        rt.open_menu(
            MenuKind::BranchContext { project: 0 },
            anchor,
            Some("b1\u{1}local".into()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let del_lbl = if lang.is_zh() {
            "删除选中的分支"
        } else {
            "Delete selected branches"
        };
        let d_r = find_label(&texts, del_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            d_r.center(),
            PointerButton::Primary,
        );
        assert!(
            !model
                .commands
                .iter()
                .any(|c| matches!(c, Command::DeleteBranches { .. })),
            "deleting selected branches must require confirmation first"
        );
        assert!(matches!(
            &rt.dialog,
            DialogState::ConfirmDeleteBranches { names, force: false }
                if names == &vec!["b1".to_string(), "b2".to_string()]
        ));

        let dlg_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let confirm_lbl = if lang.is_zh() { "删除" } else { "Delete" };
        let ok_r = find_label(&dlg_texts, confirm_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            ok_r.center(),
            PointerButton::Primary,
        );
        assert!(
            model.commands.iter().any(|c| matches!(
                c,
                Command::DeleteBranches { names, force: false }
                    if names == &vec!["b1".to_string(), "b2".to_string()]
            )),
            "got commands: {:?}",
            model.commands
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn change_file_context_menu_all_items_and_focus_guard_en_and_zh() {
    use lazecode_core::Command;
    use lazecode_ui::runtime::DialogState;

    let dir = init_fixture("change-file-ctx");
    std::fs::write(dir.join("README.md"), "second commit\n").unwrap();
    git_ok(&dir, &["add", "README.md"]);
    git_ok(&dir, &["commit", "-q", "-m", "second"]);
    let parent_sha = git_ok(&dir, &["rev-parse", "HEAD^"]);
    std::fs::write(dir.join("README.md"), "modified local\n").unwrap();

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    if let Some(worktree) = project.worktrees.first_mut() {
        worktree.git = Some(lazecode_git::snapshot(&dir).unwrap());
    }
    project.log = lazecode_git::log(
        &dir,
        lazecode_git::LogOptions {
            limit: 10,
            ..Default::default()
        },
    )
    .unwrap();
    model.projects.push(project);
    model.active_project = Some(0);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;
    let mut step = 0;
    let anchor = Rect::from_min_size(Pos2::new(140.0, 180.0), Vec2::new(140.0, 20.0));

    for lang in [Language::English, Language::Chinese] {
        model.settings.language = lang;

        // Verify duplicate "Drop Selected Changes" is removed in both EN & ZH
        rt.open_menu(
            MenuKind::ChangeFileContext { project: 0 },
            anchor,
            Some("README.md".into()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        assert!(!texts
            .iter()
            .any(|(s, _)| s == "Drop Selected Changes" || s == "丢弃选中更改"));
        rt.menu = None;

        for (en, zh, expect) in [
            ("Commit File...", "提交文件…", "commit_dlg"),
            ("Show Diff", "查看差异", "open_diff"),
            (
                "Show Diff in a New Tab",
                "在新标签页查看差异",
                "open_diff_tab",
            ),
            ("Compare with Local", "与本地比较", "index_diff"),
            (
                "Compare Before with Local",
                "与本地的前一版本比较",
                "before_local",
            ),
            ("Jump to Source", "跳转到源代码", "jump"),
            ("Open Repository Version", "打开仓库版本", "repo_ver"),
            ("Revert Selected Changes", "还原选中更改", "revert_dlg"),
            ("Cherry-Pick Selected Changes", "拣选选中更改", "cp_dlg"),
            (
                "Extract Selected Changes to Separate Commit…",
                "提取选中更改到独立提交…",
                "extract_dlg",
            ),
            (
                "Create Patch from Local Changes...",
                "从本地更改创建补丁…",
                "patch",
            ),
            ("Get from Revision…", "从版本获取…", "get_rev_dlg"),
            ("History Up to Here", "到此为止的历史", "history_dlg"),
            ("Show Changes to Parents", "显示与父提交的差异", "parents"),
            ("Shelve Changes...", "架藏更改…", "shelve_dlg"),
            ("Refresh VCS Changes", "刷新 VCS 更改", "reload"),
            ("New Changelist…", "新建变更列表…", "new_cl_dlg"),
        ] {
            model.commands.clear();
            rt.dialog = DialogState::None;
            rt.open_menu(
                MenuKind::ChangeFileContext { project: 0 },
                anchor,
                Some("README.md".into()),
            );
            let menu_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
            let lbl = if lang.is_zh() { zh } else { en };
            let r = find_label(&menu_texts, lbl);
            click_pos(
                &ctx,
                &mut model,
                &mut rt,
                &mut step,
                r.center(),
                PointerButton::Primary,
            );

            match expect {
                "commit_dlg" => assert!(matches!(rt.dialog, DialogState::CommitFiles { .. })),
                "open_diff" => assert!(matches!(
                    model.commands.as_slice(),
                    [Command::OpenDiff(p)] if p == "README.md"
                )),
                "open_diff_tab" => assert!(matches!(
                    model.commands.as_slice(),
                    [Command::OpenDiffNewTab(p)] if p == "README.md"
                )),
                "index_diff" => assert!(matches!(
                    model.commands.as_slice(),
                    [Command::OpenIndexDiff(p)] if p == "README.md"
                )),
                "before_local" => assert!(matches!(
                    model.commands.as_slice(),
                    [Command::OpenCompareWithLocalDiff { commit, path }]
                        if commit == "HEAD" && path == "README.md"
                )),
                "jump" => assert!(!model.projects[0].tabs.is_empty()),
                "repo_ver" => assert!(matches!(
                    model.commands.as_slice(),
                    [Command::OpenRepositoryVersion { path }] if path == "README.md"
                )),
                "revert_dlg" => assert!(matches!(rt.dialog, DialogState::ConfirmDiscard { .. })),
                "cp_dlg" => assert!(matches!(rt.dialog, DialogState::CherryPickChanges { .. })),
                "extract_dlg" => assert!(matches!(rt.dialog, DialogState::ExtractChanges { .. })),
                "patch" => assert!(matches!(
                    model.commands.as_slice(),
                    [Command::SavePatch(ps)] if ps == &vec!["README.md".to_string()]
                )),
                "get_rev_dlg" => assert!(matches!(
                    &rt.dialog,
                    DialogState::GetFileFromRevision { path, .. } if path == "README.md"
                )),
                "history_dlg" => assert!(matches!(
                    &rt.dialog,
                    DialogState::FileHistory { path, .. } if path == "README.md"
                )),
                "parents" => assert!(
                    model.commands.iter().any(|c| matches!(
                        c,
                        Command::OpenCompareWithLocalDiff { commit, path }
                            if commit == &parent_sha && path == "README.md"
                    )),
                    "got commands: {:?}",
                    model.commands
                ),
                "shelve_dlg" => assert!(matches!(rt.dialog, DialogState::NewShelf { .. })),
                "reload" => assert!(matches!(model.commands.as_slice(), [Command::ReloadGit])),
                "new_cl_dlg" => assert!(matches!(rt.dialog, DialogState::NewChangelist { .. })),
                _ => unreachable!(),
            }
        }

        // Copy as Patch to Clipboard emits CopyText output
        model.toasts.clear();
        rt.open_menu(
            MenuKind::ChangeFileContext { project: 0 },
            anchor,
            Some("README.md".into()),
        );
        let menu_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let copy_lbl = if lang.is_zh() {
            "复制补丁到剪贴板"
        } else {
            "Copy as Patch to Clipboard"
        };
        let copy_r = find_label(&menu_texts, copy_lbl);
        let out = click_output_pos(&ctx, &mut model, &mut rt, &mut step, copy_r.center());
        assert!(
            out.platform_output.commands.iter().any(|cmd| matches!(
                cmd,
                egui::OutputCommand::CopyText(patch)
                    if patch.contains("README.md") && patch.contains("modified local")
            )),
            "expected CopyText patch output"
        );
    }

    // Focus guard in ExtractChanges: once focus moves away via Tab, next frame must not steal it back.
    rt.dialog = DialogState::ExtractChanges {
        paths: vec!["README.md".into()],
        value: "split commit".into(),
        error: None,
    };
    let _ = run_ui_frame_output(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let initial_focus = ctx.memory(|m| m.focused());
    assert!(initial_focus.is_some());
    let _ = run_ui_frame_output(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let after_tab_focus = ctx.memory(|m| m.focused());
    assert_ne!(
        after_tab_focus, initial_focus,
        "Tab should move focus out of TextEdit"
    );
    let _ = run_ui_frame_output(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert_eq!(
        ctx.memory(|m| m.focused()),
        after_tab_focus,
        "dialogs/files must not steal focus back on next frame"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn log_commit_menu_single_and_multi_select_en_and_zh() {
    use lazecode_core::Command;
    use lazecode_git::CommitInfo;
    use lazecode_ui::runtime::DialogState;

    let dir = init_fixture("log-commit-menus");
    std::fs::write(dir.join("a.txt"), "c2\n").unwrap();
    git_ok(&dir, &["add", "a.txt"]);
    git_ok(&dir, &["commit", "-q", "-m", "c2"]);
    let c2 = git_ok(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(dir.join("a.txt"), "c3\n").unwrap();
    git_ok(&dir, &["add", "a.txt"]);
    git_ok(&dir, &["commit", "-q", "-m", "c3"]);
    let c3 = git_ok(&dir, &["rev-parse", "HEAD"]);
    let c1 = git_ok(&dir, &["rev-parse", "HEAD~2"]);

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    project.log = vec![
        CommitInfo {
            id: c3.clone(),
            short: c3[..7].to_string(),
            message: "c3".into(),
            body: String::new(),
            author: "T".into(),
            email: "t@e".into(),
            time: 3,
            parents: vec![c2.clone()],
            in_head: Some(true),
            refs: Vec::new(),
            lane: 0,
            lane_count: 1,
            edges: Vec::new(),
        },
        CommitInfo {
            id: c2.clone(),
            short: c2[..7].to_string(),
            message: "c2".into(),
            body: String::new(),
            author: "T".into(),
            email: "t@e".into(),
            time: 2,
            parents: vec![c1.clone()],
            in_head: Some(true),
            refs: Vec::new(),
            lane: 0,
            lane_count: 1,
            edges: Vec::new(),
        },
        CommitInfo {
            id: c1.clone(),
            short: c1[..7].to_string(),
            message: "c1".into(),
            body: String::new(),
            author: "T".into(),
            email: "t@e".into(),
            time: 1,
            parents: Vec::new(),
            in_head: Some(false),
            refs: Vec::new(),
            lane: 0,
            lane_count: 1,
            edges: Vec::new(),
        },
    ];
    model.projects.push(project);
    model.active_project = Some(0);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    let mut step = 0;
    let anchor = Rect::from_min_size(Pos2::new(320.0, 220.0), Vec2::splat(4.0));

    for lang in [Language::English, Language::Chinese] {
        model.settings.language = lang;

        // Multi-select `[c2, c3]` (click order oldest->newest normalized to newest-first)
        model.projects[0].selected_commits = vec![c2.clone(), c3.clone()];
        model.projects[0].selected_commit = Some(c2.clone());
        for (en, zh, kind) in [
            ("Copy revision numbers", "复制选中的提交哈希", "copy_ids"),
            ("Compare versions", "比较所选两个版本", "cmp"),
            ("Squash commits…", "压缩选中的提交…", "squash"),
            ("Cherry-pick selected", "Cherry-pick 选中项", "cp_many"),
            ("Revert selected", "Revert 选中项", "rv_many"),
            ("Drop selected", "Drop 选中项", "drop_many"),
        ] {
            model.commands.clear();
            rt.dialog = DialogState::None;
            rt.open_menu(
                MenuKind::LogCommitMenu { project: 0 },
                anchor,
                Some(c3.clone()),
            );
            let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
            let r = find_label(&texts, if lang.is_zh() { zh } else { en });
            if kind == "copy_ids" {
                let out = click_output_pos(&ctx, &mut model, &mut rt, &mut step, r.center());
                assert!(out.platform_output.commands.iter().any(|cmd| matches!(
                    cmd,
                    egui::OutputCommand::CopyText(s) if s.contains(&c2) && s.contains(&c3)
                )));
            } else {
                click_pos(
                    &ctx,
                    &mut model,
                    &mut rt,
                    &mut step,
                    r.center(),
                    PointerButton::Primary,
                );
                match kind {
                    "cmp" => assert!(matches!(
                        model.commands.as_slice(),
                        [Command::CompareOpen { from, to }] if from == &c2 && to == &c3
                    )),
                    "squash" => assert!(matches!(
                        &rt.dialog,
                        DialogState::Squash { commits, .. } if commits.len() == 2
                    )),
                    "cp_many" => assert!(matches!(
                        model.commands.as_slice(),
                        [Command::CherryPickMany(hashes)]
                            if hashes == &vec![c2.clone(), c3.clone()]
                    )),
                    "rv_many" => assert!(matches!(
                        model.commands.as_slice(),
                        [Command::RevertMany(hashes)]
                            if hashes == &vec![c3.clone(), c2.clone()]
                    )),
                    "drop_many" => assert!(matches!(
                        model.commands.as_slice(),
                        [Command::DropCommits { hashes, force: false }]
                            if hashes == &vec![c3.clone(), c2.clone()]
                    )),
                    _ => unreachable!(),
                }
            }
        }

        // Single-select on off-HEAD commit (`in_head == Some(false)`) shows toast on Interactive Rebase
        model.projects[0].selected_commits = vec![c1.clone()];
        model.projects[0].selected_commit = Some(c1.clone());
        model.toasts.clear();
        rt.dialog = DialogState::None;
        rt.open_menu(
            MenuKind::LogCommitMenu { project: 0 },
            anchor,
            Some(c1.clone()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let rebase_lbl = if lang.is_zh() {
            "从此提交开始变基…"
        } else {
            "Interactive rebase from here…"
        };
        let rr = find_label(&texts, rebase_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            rr.center(),
            PointerButton::Primary,
        );
        assert!(matches!(rt.dialog, DialogState::None));
        let expected_warn = if lang.is_zh() {
            "只能从当前分支历史中的提交开始交互式变基"
        } else {
            "Only commits in the current branch history can be rebased from here"
        };
        assert!(
            model.toasts.iter().any(|t| t.message == expected_warn),
            "expected warning '{expected_warn}', got {:?}",
            model
                .toasts
                .iter()
                .map(|t| t.message.as_str())
                .collect::<Vec<_>>()
        );

        // Single-select on HEAD commit (`c3`): opens InteractiveRebase with empty-todos explanation
        model.projects[0].selected_commits = vec![c3.clone()];
        model.projects[0].selected_commit = Some(c3.clone());
        rt.open_menu(
            MenuKind::LogCommitMenu { project: 0 },
            anchor,
            Some(c3.clone()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let rr = find_label(&texts, rebase_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            rr.center(),
            PointerButton::Primary,
        );
        assert!(matches!(
            &rt.dialog,
            DialogState::InteractiveRebase { onto, todos } if onto == &c3 && todos.is_empty()
        ));
        let dlg_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let empty_hint = if lang.is_zh() {
            "该提交后没有可重排的提交（可能已是 HEAD）。"
        } else {
            "No subsequent commits to rebase after this commit."
        };
        assert!(
            dlg_texts.iter().any(|(s, _)| s == empty_hint),
            "missing empty interactive-rebase hint '{empty_hint}'"
        );
        rt.dialog = DialogState::None;

        // Single-select on `c2`: Go to parent, Go to child, Reset, Drop, Copy commit patch
        model.projects[0].selected_commits = vec![c2.clone()];
        model.projects[0].selected_commit = Some(c2.clone());
        model.commands.clear();
        rt.open_menu(
            MenuKind::LogCommitMenu { project: 0 },
            anchor,
            Some(c2.clone()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let parent_lbl = if lang.is_zh() {
            "跳转到父提交"
        } else {
            "Go to parent commit"
        };
        let pr = find_label(&texts, parent_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            pr.center(),
            PointerButton::Primary,
        );
        assert_eq!(
            model.projects[0].selected_commit.as_deref(),
            Some(c1.as_str())
        );

        model.projects[0].selected_commits = vec![c2.clone()];
        model.projects[0].selected_commit = Some(c2.clone());
        rt.open_menu(
            MenuKind::LogCommitMenu { project: 0 },
            anchor,
            Some(c2.clone()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let child_lbl = if lang.is_zh() {
            "跳转到子提交"
        } else {
            "Go to child commit"
        };
        let cr = find_label(&texts, child_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            cr.center(),
            PointerButton::Primary,
        );
        assert_eq!(
            model.projects[0].selected_commit.as_deref(),
            Some(c3.as_str())
        );

        model.projects[0].selected_commits = vec![c2.clone()];
        model.projects[0].selected_commit = Some(c2.clone());
        rt.open_menu(
            MenuKind::LogCommitMenu { project: 0 },
            anchor,
            Some(c2.clone()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let reset_lbl = if lang.is_zh() {
            "重置分支到此处…"
        } else {
            "Reset current branch to here…"
        };
        let rsr = find_label(&texts, reset_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            rsr.center(),
            PointerButton::Primary,
        );
        assert!(matches!(&rt.dialog, DialogState::Reset { hash, .. } if hash == &c2));
        rt.dialog = DialogState::None;

        model.commands.clear();
        rt.open_menu(
            MenuKind::LogCommitMenu { project: 0 },
            anchor,
            Some(c2.clone()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let drop_lbl = if lang.is_zh() {
            "Drop 该提交"
        } else {
            "Drop commit"
        };
        let dr = find_label(&texts, drop_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            dr.center(),
            PointerButton::Primary,
        );
        assert!(matches!(
            model.commands.as_slice(),
            [Command::DropCommit { hash, force: false }] if hash == &c2
        ));

        rt.open_menu(
            MenuKind::LogCommitMenu { project: 0 },
            anchor,
            Some(c2.clone()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let patch_lbl = if lang.is_zh() {
            "复制提交补丁"
        } else {
            "Copy commit patch"
        };
        let ptr = find_label(&texts, patch_lbl);
        let out = click_output_pos(&ctx, &mut model, &mut rt, &mut step, ptr.center());
        assert!(out.platform_output.commands.iter().any(|cmd| matches!(
            cmd,
            egui::OutputCommand::CopyText(patch) if patch.contains("c2")
        )));
    }

    let _ = std::fs::remove_dir_all(&dir);
}

fn collect_small_shapes_in(shape: &egui::Shape, region: Rect, out: &mut Vec<Rect>) {
    match shape {
        egui::Shape::Vec(items) => {
            for child in items {
                collect_small_shapes_in(child, region, out);
            }
        }
        other => {
            let b = other.visual_bounding_rect();
            if b.is_positive() && b.width() <= 22.0 && b.height() <= 22.0 && region.intersects(b) {
                out.push(b);
            }
        }
    }
}

#[test]
fn commit_row_rollback_icon_stays_visible_without_flickering_under_hover() {
    use lazecode_ui::runtime::DialogState;

    let dir = init_fixture("rollback-hover-flicker");
    std::fs::write(dir.join("README.md"), "modified for hover\n").unwrap();
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    if let Some(worktree) = project.worktrees.first_mut() {
        worktree.git = Some(lazecode_git::snapshot(&dir).unwrap());
    }
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.sidebar_visible = true;
    model.ui.sidebar_view = SidebarView::Git;

    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut step = 0u64;

    // Warm up and locate README.md row in the Commit drawer.
    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let readme_r = find_label(&texts, "README.md");

    // Hover the file row label first so the right-side rollback icon appears and we get its exact rect.
    let out_row = run_ui_frame_output(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::PointerMoved(readme_r.center())],
    );
    let band = Rect::from_min_max(
        Pos2::new(readme_r.right() + 30.0, readme_r.top() - 5.0),
        Pos2::new(400.0, readme_r.bottom() + 5.0),
    );
    let mut undo_rects = Vec::new();
    for cs in &out_row.shapes {
        collect_small_shapes_in(&cs.shape, band, &mut undo_rects);
    }
    assert!(
        !undo_rects.is_empty(),
        "hovering a modified row must show the right-side rollback icon"
    );
    let mut undo_bounds = undo_rects[0];
    for r in &undo_rects[1..] {
        undo_bounds = undo_bounds.union(*r);
    }
    let undo_pos = undo_bounds.center();
    let check_zone = Rect::from_center_size(undo_pos, Vec2::splat(18.0));

    // Move pointer directly onto the rollback icon and hold still for 6 frames.
    // Every single frame must keep painting the rollback icon (no alternate-frame flicker).
    let _ = run_ui_frame_output(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::PointerMoved(undo_pos)],
    );
    for frame_idx in 0..6 {
        let out = run_ui_frame_output(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let mut frame_icons = Vec::new();
        for cs in &out.shapes {
            collect_small_shapes_in(&cs.shape, check_zone, &mut frame_icons);
        }
        assert!(
            !frame_icons.is_empty(),
            "rollback icon disappeared (flickered) on stationary hover frame {frame_idx}"
        );
    }

    // Clicking the steady rollback icon opens ConfirmDiscard for README.md.
    click_pos(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        undo_pos,
        PointerButton::Primary,
    );
    assert!(
        matches!(
            &rt.dialog,
            DialogState::ConfirmDiscard { paths } if paths == &vec!["README.md".to_string()]
        ),
        "clicking hovered rollback icon must open ConfirmDiscard"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn added_file_unstage_menu_moves_back_to_unversioned_without_deleting_file() {
    use lazecode_core::Command;
    use lazecode_ui::runtime::DialogState;

    let dir = init_fixture("unstage-added-file");
    std::fs::write(dir.join("testee.txt"), "keep local file\n").unwrap();
    lazecode_git::stage(&dir, &["testee.txt".to_string()]).unwrap();
    std::fs::write(dir.join("README.md"), "modified unstaged\n").unwrap();

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = make_model(&settings);
    let mut project = ProjectState::open(dir.clone(), &settings, None).unwrap();
    if let Some(worktree) = project.worktrees.first_mut() {
        worktree.git = Some(lazecode_git::snapshot(&dir).unwrap());
    }
    model.projects.push(project);
    model.active_project = Some(0);

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;
    let mut step = 0u64;
    let anchor = Rect::from_min_size(Pos2::new(140.0, 180.0), Vec2::new(140.0, 20.0));

    for lang in [Language::English, Language::Chinese] {
        model.settings.language = lang;

        // 1. ChangeFileContext on staged-new `testee.txt` exposes Remove from VCS (Unstage).
        model.commands.clear();
        rt.open_menu(
            MenuKind::ChangeFileContext { project: 0 },
            anchor,
            Some("testee.txt".into()),
        );
        let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let remove_lbl = if lang.is_zh() {
            "移出暂存区（恢复为未跟踪）"
        } else {
            "Remove from VCS (Unstage)"
        };
        let r = find_label(&texts, remove_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            r.center(),
            PointerButton::Primary,
        );
        assert!(
            model.commands.iter().any(|c| matches!(
                c,
                Command::Unstage(paths) if paths == &vec!["testee.txt".to_string()]
            )),
            "expected Command::Unstage(['testee.txt']), got {:?}",
            model.commands
        );

        // 2. Unstaged `README.md` must NOT show an Unstage action.
        rt.open_menu(
            MenuKind::ChangeFileContext { project: 0 },
            anchor,
            Some("README.md".into()),
        );
        let texts_mod = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        assert!(!texts_mod
            .iter()
            .any(|(s, _)| s == remove_lbl || s == "Unstage" || s == "取消暂存"));
        rt.menu = None;

        // 3. TreeContext -> Git on `testee.txt` also exposes Remove from VCS (Unstage).
        model.commands.clear();
        rt.open_menu(
            MenuKind::TreeContext {
                project: 0,
                is_dir: false,
            },
            anchor,
            Some("testee.txt".into()),
        );
        let tree_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let git_r = find_label(&tree_texts, "Git");
        let sub = step_frame(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            vec![Event::PointerMoved(git_r.center())],
        );
        let sub_r = find_label(&sub, remove_lbl);
        click_pos(
            &ctx,
            &mut model,
            &mut rt,
            &mut step,
            sub_r.center(),
            PointerButton::Primary,
        );
        assert!(
            model.commands.iter().any(|c| matches!(
                c,
                Command::Unstage(paths) if paths == &vec!["testee.txt".to_string()]
            )),
            "TreeContext -> Git should queue Command::Unstage(['testee.txt'])"
        );

        // 4. ConfirmDiscard on a newly added file clearly warns about disk deletion.
        rt.dialog = DialogState::ConfirmDiscard {
            paths: vec!["testee.txt".into()],
        };
        let dlg = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
        let expect_warn = if lang.is_zh() {
            "尚未提交的新增文件回滚后将从磁盘删除"
        } else {
            "Added files with no committed version will be deleted from disk"
        };
        assert!(
            dlg.iter().any(|(s, _)| s.contains(expect_warn)),
            "expected added-file deletion warning in ConfirmDiscard"
        );
        rt.dialog = DialogState::None;
    }

    let _ = std::fs::remove_dir_all(&dir);
}
