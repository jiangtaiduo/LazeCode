//! Regressions for the audit fixes owned by the palette / overlay / sidebar
//! slice. Each test drives the real UI frame (or the exact helper the frame
//! delegates to), so a regression is visible as wrong state, not as a text
//! change in the source.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use egui::{Event, Key, Modifiers, Pos2, RawInput, Rect, Vec2, ViewportId, ViewportInfo};
use lazecode_core::{AppModel, Command, Settings, SidebarView, UiState, WorktreeState};
use lazecode_git::{Change, ChangeKind, RepoSnapshot};
use lazecode_ui::runtime::{CommitTab, DialogState, MenuKind, MenuState};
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
) -> egui::Id {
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
    root_scope.expect("root scope")
}

fn pointer(pos: Pos2) -> Vec<Event> {
    vec![Event::PointerMoved(pos)]
}

fn click(pos: Pos2, modifiers: Modifiers) -> Vec<Event> {
    let mut events = Vec::new();
    if modifiers != Modifiers::NONE {
        events.push(Event::ModifiersChanged(modifiers));
    }
    events.extend([
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers,
        },
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        },
    ]);
    events
}

fn key(key: Key) -> Vec<Event> {
    let modifiers = Modifiers::NONE;
    vec![
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        },
        Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        },
    ]
}

fn fixture(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lazecode-ui-audit-overlays-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture dirs");
    for (rel, body) in files {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create fixture parent");
        }
        std::fs::write(path, body).expect("write fixture file");
    }
    dir
}

fn open_project(model: &mut AppModel, settings: &Settings, root: &Path) -> usize {
    let project = lazecode_core::ProjectState::open(root.to_path_buf(), settings, None)
        .expect("open fixture project");
    let index = model.projects.len();
    model.projects.push(project);
    index
}

fn git_change(path: &str) -> Change {
    Change {
        path: path.to_string(),
        staged: Some(ChangeKind::Modified),
        unstaged: None,
        untracked: false,
        conflicted: false,
        additions: 1,
        deletions: 0,
        binary: false,
    }
}

fn conflict_change(path: &str) -> Change {
    Change {
        path: path.to_string(),
        staged: None,
        unstaged: Some(ChangeKind::Modified),
        untracked: false,
        conflicted: true,
        additions: 1,
        deletions: 1,
        binary: false,
    }
}

fn git_project(
    name: &str,
    files: &[(&str, &str)],
    changes: Vec<Change>,
    ignored: Vec<String>,
) -> (Settings, AppModel, PathBuf) {
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut app = model(&settings);
    let root = fixture(name, files);
    let index = open_project(&mut app, &settings, &root);
    app.active_project = Some(index);
    app.ui.sidebar_visible = true;
    app.ui.sidebar_view = SidebarView::Git;
    app.projects[index].active_worktree_mut().git = Some(RepoSnapshot {
        root: root.clone(),
        branch: Some("main".to_string()),
        detached: false,
        unborn: false,
        ahead: 0,
        behind: 0,
        changes,
        ignored_files: ignored,
        ignored_dirs: Vec::new(),
        head: None,
    });
    (settings, app, root)
}

fn sidebar_rect(app: &AppModel) -> Rect {
    let layout =
        lazecode_ui::app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), app);
    layout.sidebar.expect("visible sidebar")
}

fn tree_project(name: &str, files: &[(&str, &str)]) -> (Settings, AppModel) {
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut app = model(&settings);
    let root = fixture(name, files);
    let index = open_project(&mut app, &settings, &root);
    app.active_project = Some(index);
    app.ui.sidebar_visible = true;
    app.ui.sidebar_view = SidebarView::Files;
    (settings, app)
}

fn scroll_offset(ctx: &egui::Context, root_scope: egui::Id) -> f32 {
    let id = root_scope
        .with(egui::IdSalt::new("tree-scroll"))
        .with(egui::IdSalt::new("tree"));
    egui::scroll_area::State::load(ctx, id)
        .expect("tree scroll area present")
        .clamped_offset()
        .y
}

// --- #22: palette hints come from resolved bindings -------------------------

#[test]
fn palette_hints_follow_resolved_bindings_and_unbinding() {
    let defaults = model(&Settings::default());
    assert_eq!(
        lazecode_ui::palette::shortcut_hint(&defaults, lazecode_ui::keybindings::Action::GitLog)
            .as_deref(),
        Some("⌘2"),
        "the palette must not advertise the old ⌘9"
    );

    let mut settings = Settings::default();
    settings
        .keybindings
        .insert("git_log".to_string(), "Cmd+9".to_string());
    settings
        .keybindings
        .insert("changes".to_string(), String::new());
    let custom = model(&settings);
    assert_eq!(
        lazecode_ui::palette::shortcut_hint(&custom, lazecode_ui::keybindings::Action::GitLog)
            .as_deref(),
        Some("⌘9")
    );
    assert_eq!(
        lazecode_ui::palette::shortcut_hint(&custom, lazecode_ui::keybindings::Action::Changes),
        None,
        "an explicitly unbound action must not show a phantom hint"
    );
}

// --- #23: keyboard selection wins over a stationary hover -------------------

#[test]
fn palette_keyboard_selection_survives_a_stationary_hover() {
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut app = model(&settings);
    app.ui.command_palette_open = true;
    app.ui.sidebar_visible = true;
    let mut rt = UiRuntime::default();
    rt.open_palette();
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);

    // Row 0 ("Open…") sits at list_rect.top() = 171, centre y ≈ 190.
    let hovered_row = Pos2::new(700.0, 190.0);
    frame(&ctx, &mut app, &mut rt, pointer(hovered_row), 0.9);
    // ArrowDown selects row 1; a stationary pointer parked on row 0 must not
    // reclaim the selection on the following frame.
    frame(&ctx, &mut app, &mut rt, key(Key::ArrowDown), 1.0);
    frame(&ctx, &mut app, &mut rt, Vec::new(), 1.1);
    assert_eq!(
        lazecode_ui::palette::selected_index(&rt),
        1,
        "hover must not override ArrowDown while the pointer stays put"
    );
}

// --- #25: group header selects every file in the changelist ----------------

#[test]
fn changelist_header_selects_all_group_paths_and_sets_anchor() {
    let (settings, mut app, _root) = git_project(
        "group-header",
        &[("a.rs", "a\n"), ("b.rs", "b\n")],
        vec![git_change("a.rs"), git_change("b.rs")],
        Vec::new(),
    );
    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);

    let sidebar = sidebar_rect(&app);
    let header = Pos2::new(sidebar.left() + 100.0, sidebar.top() + 76.0);
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.8);
    frame(&ctx, &mut app, &mut rt, click(header, Modifiers::NONE), 0.9);
    let project = &app.projects[0];
    assert_eq!(
        project.change_selection.len(),
        2,
        "{:?}",
        project.change_selection
    );
    assert!(project.change_selection.contains("a.rs"));
    assert!(project.change_selection.contains("b.rs"));
    assert!(
        project.change_anchor.is_some(),
        "group selection must establish an anchor for Shift ranges"
    );
}

// --- #29: ignored rows expose no rollback action ----------------------------

#[test]
fn ignored_file_has_no_rollback_action() {
    let (settings, mut app, _root) = git_project(
        "ignored-rollback",
        &[("ignored.log", "noise\n")],
        Vec::new(),
        vec!["ignored.log".to_string()],
    );
    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);
    // "Show Ignored Files" is runtime-private; reach it through its menu.
    rt.menu = Some(MenuState {
        kind: MenuKind::CommitViewOptions,
        anchor: Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(4.0)),
        payload: None,
        opened_frame: 0,
    });
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.8);
    // View-options rows start at y=122; "Show Ignored Files" is y 170..194.
    frame(
        &ctx,
        &mut app,
        &mut rt,
        click(Pos2::new(150.0, 182.0), Modifiers::NONE),
        0.9,
    );

    let sidebar = sidebar_rect(&app);
    // The ignored group header occupies the first row (21px); its file is the
    // second row. The rollback glyph used to live 18px from the row's right.
    let glyph = Pos2::new(sidebar.right() - 18.0, sidebar.top() + 145.0);
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.95);
    frame(&ctx, &mut app, &mut rt, click(glyph, Modifiers::NONE), 1.0);

    assert!(
        matches!(rt.dialog, DialogState::None),
        "clicking an ignored row's right edge must not open a discard dialog"
    );
}

// --- #30/#69: Resolve queues the job and leaves the group unfolded ----------

#[test]
fn resolve_queues_the_first_conflict_as_a_background_job() {
    let (_settings, app, _root) = git_project(
        "resolve-click",
        &[("conflict.txt", "x\n")],
        vec![conflict_change("conflict.txt")],
        Vec::new(),
    );
    let changes = &app.projects[0]
        .active_worktree()
        .git
        .as_ref()
        .expect("fixture has a git snapshot")
        .changes;
    let command = lazecode_ui::sidebar::conflict_resolve_command(Some(0), changes)
        .expect("the conflict group has a first row");
    assert!(
        matches!(command, Command::LoadConflictContent { ref path } if path == "conflict.txt"),
        "{command:?}"
    );
    assert!(lazecode_ui::sidebar::conflict_resolve_command(None, changes).is_none());
}

// --- #47: anchorless Shift click starts over --------------------------------

#[test]
fn anchorless_shift_click_starts_a_fresh_selection() {
    let mut selection = HashSet::from(["a.rs".to_string(), "b.rs".to_string()]);
    let mut anchor = None;
    lazecode_ui::sidebar::start_fresh_selection(&mut selection, &mut anchor, "c.rs");
    assert_eq!(
        selection,
        HashSet::from(["c.rs".to_string()]),
        "without an anchor there is no range to extend: stale entries must go"
    );
    assert_eq!(anchor.as_deref(), Some("c.rs"));
}

// --- #66: plain Commit clears a stale push intent ----------------------------

#[test]
fn plain_commit_clears_stale_push_intent() {
    let (settings, mut app, _root) = git_project(
        "commit-intent",
        &[("a.rs", "a\n")],
        vec![git_change("a.rs")],
        Vec::new(),
    );
    app.projects[0].commit_message = "fix".to_string();
    app.projects[0].checked_paths.insert("a.rs".to_string());
    app.projects[0].open_push_after_commit = true;
    let mut rt = UiRuntime::default();
    rt.commit_tab = CommitTab::Commit;
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);

    // Dock is 168px tall; the Commit button starts 10px in, 120px below its
    // top, and is 96x28.
    let sidebar = sidebar_rect(&app);
    let commit_button = Pos2::new(sidebar.left() + 58.0, sidebar.bottom() - 34.0);
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.8);
    frame(&ctx, &mut app, &mut rt, pointer(commit_button), 0.85);
    frame(
        &ctx,
        &mut app,
        &mut rt,
        click(commit_button, Modifiers::NONE),
        0.9,
    );

    assert!(
        !app.projects[0].open_push_after_commit,
        "a plain Commit must not inherit the intent of a failed Commit and Push"
    );
    assert!(app.commands.iter().any(|c| matches!(c, Command::Commit)));
}

// --- #28: filtered rows survive a collapsed root; Collapse All folds it -----

#[test]
fn filtered_tree_finds_matches_under_a_collapsed_root() {
    let (settings, mut app) = tree_project(
        "filter-collapsed",
        &[("src/top.rs", "fn top() {}\n"), ("other.rs", "x\n")],
    );
    app.projects[0].root_expanded = false;
    app.ui.tree_filter = "top".to_string();
    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.9);

    // With a filter field the list starts at sidebar.top()+34; the root row is
    // 25px tall and the first match follows it.
    let sidebar = sidebar_rect(&app);
    let match_row = Pos2::new(sidebar.left() + 100.0, sidebar.top() + 34.0 + 50.0 + 12.0);
    frame(&ctx, &mut app, &mut rt, pointer(match_row), 0.95);
    frame(
        &ctx,
        &mut app,
        &mut rt,
        click(match_row, Modifiers::NONE),
        1.0,
    );

    assert_eq!(
        app.ui.tree_selected.as_deref(),
        Some(Path::new("src/top.rs")),
        "filtering must collect matches even when the root row is collapsed"
    );
}

#[test]
fn collapse_all_also_collapses_the_project_root() {
    let (settings, mut app) = tree_project("collapse-root", &[("src/top.rs", "fn top() {}\n")]);
    app.projects[0].root_expanded = true;
    app.projects[0].expanded.insert(PathBuf::from("src"));
    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.9);

    let sidebar = sidebar_rect(&app);
    // side_head lays actions out right-to-left in 25px slots; Collapse All
    // is the third from the right.
    let collapse_all = Pos2::new(sidebar.right() - 44.0, sidebar.top() + 18.0);
    frame(
        &ctx,
        &mut app,
        &mut rt,
        click(collapse_all, Modifiers::NONE),
        1.0,
    );

    assert!(!app.projects[0].root_expanded);
    assert!(app.projects[0].expanded.is_empty());
}

// --- #43: quiet reveal must not hijack the scroll offset --------------------

fn many_files_project(name: &str) -> (Settings, AppModel) {
    let files: Vec<(String, String)> = (0..60)
        .map(|i| (format!("f{i:02}.txt"), format!("line {i}\n")))
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, body)| (path.as_str(), body.as_str()))
        .collect();
    tree_project(name, &refs)
}

#[test]
fn quiet_reveal_does_not_center_the_tree() {
    let (settings, mut app) = many_files_project("quiet-reveal");
    app.ui.tree_reveal = Some((PathBuf::from("f50.txt"), true));
    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.9);
    let root_scope = frame(&ctx, &mut app, &mut rt, Vec::new(), 1.0);
    assert_eq!(
        scroll_offset(&ctx, root_scope),
        0.0,
        "a quiet locate must leave the user's scroll position alone"
    );

    // The same reveal marked loud still scrolls the target into view.
    let (settings, mut app) = many_files_project("loud-reveal");
    app.ui.tree_reveal = Some((PathBuf::from("f50.txt"), false));
    let mut rt = UiRuntime::default();
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.9);
    let root_scope = frame(&ctx, &mut app, &mut rt, Vec::new(), 1.0);
    assert!(
        scroll_offset(&ctx, root_scope) > 0.0,
        "an explicit locate must still center the revealed row"
    );
}

// --- #45: tree flyout closes once the pointer leaves ------------------------

#[test]
fn tree_submenu_clears_when_pointer_leaves_the_menu() {
    let (settings, mut app) = tree_project("submenu-leave", &[("a.rs", "a\n")]);
    let mut rt = UiRuntime::default();
    rt.menu = Some(MenuState {
        kind: MenuKind::TreeContext {
            project: 0,
            is_dir: true,
        },
        anchor: Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(4.0)),
        payload: Some("src".to_string()),
        opened_frame: 0,
    });
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);

    // First item is the "New" submenu row at y 106..130. Its flyout lands to
    // the right of the parent menu, with "File…" at roughly (350, 123).
    frame(
        &ctx,
        &mut app,
        &mut rt,
        pointer(Pos2::new(150.0, 118.0)),
        0.9,
    );
    frame(
        &ctx,
        &mut app,
        &mut rt,
        pointer(Pos2::new(900.0, 700.0)),
        1.0,
    );
    frame(
        &ctx,
        &mut app,
        &mut rt,
        click(Pos2::new(350.0, 123.0), Modifiers::NONE),
        1.1,
    );
    assert!(
        matches!(rt.dialog, DialogState::None),
        "a flyout left behind after moving away must not still accept clicks"
    );
}

// --- #4: Checkout and Rebase is one atomic command --------------------------

#[test]
fn checkout_and_rebase_queues_one_atomic_command() {
    let (settings, mut app, _root) = git_project(
        "atomic-checkout-rebase",
        &[("a.rs", "a\n")],
        Vec::new(),
        Vec::new(),
    );
    app.projects[0].branches = vec![
        lazecode_git::BranchInfo {
            name: "main".to_string(),
            full_name: "refs/heads/main".to_string(),
            remote: false,
            current: true,
            target: "0000".to_string(),
            tracking: None,
            ahead: 0,
            behind: 0,
        },
        lazecode_git::BranchInfo {
            name: "feature".to_string(),
            full_name: "refs/heads/feature".to_string(),
            remote: false,
            current: false,
            target: "1111".to_string(),
            tracking: None,
            ahead: 0,
            behind: 0,
        },
    ];
    let mut rt = UiRuntime::default();
    rt.menu = Some(MenuState {
        kind: MenuKind::Branch,
        anchor: Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(4.0)),
        payload: None,
        opened_frame: 0,
    });
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);

    // Recent section: header at y 246..266, main at 266..292, feature at
    // 292..318. Clicking feature opens its cascade submenu at x=434, y=292.
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.7);
    frame(
        &ctx,
        &mut app,
        &mut rt,
        pointer(Pos2::new(150.0, 305.0)),
        0.75,
    );
    frame(
        &ctx,
        &mut app,
        &mut rt,
        click(Pos2::new(150.0, 305.0), Modifiers::NONE),
        0.8,
    );
    // Row 2 of that submenu is "Checkout and Rebase onto" (y 346..370).
    frame(
        &ctx,
        &mut app,
        &mut rt,
        pointer(Pos2::new(500.0, 358.0)),
        0.85,
    );
    frame(
        &ctx,
        &mut app,
        &mut rt,
        click(Pos2::new(500.0, 358.0), Modifiers::NONE),
        0.9,
    );

    assert_eq!(
        app.commands.len(),
        1,
        "two queued commands can race a dirty guard"
    );
    assert!(
        matches!(
            &app.commands[0],
            Command::CheckoutAndRebase { branch, onto }
                if branch == "feature" && onto == "main"
        ),
        "{:?}",
        app.commands
    );
}

// --- #26: Go to Line menu opens the dialog, not dead palette state ----------

#[test]
fn go_to_line_menu_opens_the_dialog() {
    let (settings, mut app, root) =
        git_project("goto-line-menu", &[("a.rs", "a\n")], Vec::new(), Vec::new());
    let _ = app.open_file_in(0, root.join("a.rs"));
    let mut rt = UiRuntime::default();
    rt.menu = Some(MenuState {
        kind: MenuKind::EditorContext { project: 0 },
        anchor: Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(4.0)),
        payload: Some("a.rs".to_string()),
        opened_frame: 0,
    });
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);

    // Editor context rows start at y=104 and are 24px tall; item 4 is the
    // Go to Line… row (y 200..224).
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.8);
    frame(
        &ctx,
        &mut app,
        &mut rt,
        pointer(Pos2::new(150.0, 212.0)),
        0.85,
    );
    frame(
        &ctx,
        &mut app,
        &mut rt,
        click(Pos2::new(150.0, 212.0), Modifiers::NONE),
        0.9,
    );

    assert!(
        matches!(rt.dialog, DialogState::GoToLine { .. }),
        "the menu action must open the dialog instead of writing palette_query"
    );
}

// --- #27: worktree remove button must not also switch worktrees ------------

#[test]
fn worktree_remove_button_does_not_switch_worktree() {
    let (settings, mut app, root) = git_project(
        "worktree-remove",
        &[("a.rs", "a\n")],
        Vec::new(),
        Vec::new(),
    );
    app.projects[0].worktrees.push(WorktreeState {
        name: "feature".to_string(),
        path: root.join(".worktree/feature"),
        is_main: false,
        tree: lazecode_fs::tree::FileTree::default(),
        git: None,
        git_error: None,
        terminals: Vec::new(),
        active_terminal: None,
        active_editor_tab: None,
        watcher: None,
        git_loading: false,
        log_branch: None,
    });
    let mut rt = UiRuntime::default();
    rt.menu = Some(MenuState {
        kind: MenuKind::Worktree,
        anchor: Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(4.0)),
        payload: None,
        opened_frame: 0,
    });
    let ctx = egui::Context::default();
    lazecode_ui::install_fonts(&ctx, &settings);

    // Menu rect is 100,100 → 424,332. Two 34px rows start at y=132; the
    // linked worktree's trash icon is centred 14px from the right edge.
    frame(&ctx, &mut app, &mut rt, Vec::new(), 0.8);
    frame(
        &ctx,
        &mut app,
        &mut rt,
        pointer(Pos2::new(410.0, 183.0)),
        0.85,
    );
    frame(
        &ctx,
        &mut app,
        &mut rt,
        click(Pos2::new(410.0, 183.0), Modifiers::NONE),
        0.9,
    );

    assert!(
        matches!(rt.dialog, DialogState::RemoveWorktree { .. }),
        "the trash button must open the removal confirmation"
    );
    assert!(
        !app.commands
            .iter()
            .any(|c| matches!(c, Command::SwitchWorktree(_))),
        "clicking the trash button must not also activate the row"
    );
}

// --- #44: shelf Rename is enabled for a shelf that has files ----------------

#[test]
fn shelf_rename_is_enabled_when_the_shelf_has_files() {
    assert!(lazecode_ui::overlays::shelf_rename_enabled(&[
        "a.rs".to_string()
    ]));
    assert!(!lazecode_ui::overlays::shelf_rename_enabled(&[]));
}
