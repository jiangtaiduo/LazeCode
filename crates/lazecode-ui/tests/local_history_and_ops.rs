//! Integration tests covering PyCharm-style Local History, Workspace Operation
//! Stack (Undo/Redo for create/rename/move/copy/delete/replace), File Tree
//! Cut/Copy/Paste + drag-drop move, Closed-Tab Reopen (`⌥⌘T`), Editor clean-revision
//! dirty reset on Undo, and full EN/ZH modal rendering & controls.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::{Mutex, MutexGuard};

use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use lazecode_core::local_history::PendingHistoryChange;
use lazecode_core::{
    AppModel, Command, HistoryActionKind, Language, ProjectState, Settings, SidebarView, TabKind,
    UiState,
};
use lazecode_ui::runtime::{
    ActiveListRegion, DialogState, HistoryDialogTab, MenuKind, TreeClipboardMode,
};
use lazecode_ui::{app_ui::draw, install_fonts, UiRuntime};

const W: f32 = 1440.0;
const H: f32 = 900.0;

/// Serializes every model that writes `workspace.toml`: `Settings::config_dir()`
/// is process-global, so parallel tests would otherwise race on one file.
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

struct ConfigDirGuard {
    previous: Option<std::ffi::OsString>,
    _lock: MutexGuard<'static, ()>,
}

impl ConfigDirGuard {
    fn set(dir: &Path) -> Self {
        let lock = CONFIG_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var_os("LAZECODE_CONFIG_DIR");
        std::env::set_var("LAZECODE_CONFIG_DIR", dir);
        Self {
            previous,
            _lock: lock,
        }
    }
}

impl Drop for ConfigDirGuard {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var("LAZECODE_CONFIG_DIR", value),
            None => std::env::remove_var("LAZECODE_CONFIG_DIR"),
        }
    }
}

struct TempRepo {
    root: PathBuf,
    history: PathBuf,
    config: PathBuf,
    config_guard: Option<ConfigDirGuard>,
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        // Release the guard last: the caller's `AppModel` is declared after this
        // fixture and therefore already dropped, so no final `save_workspace`
        // can land in the developer's real config dir.
        self.config_guard.take();
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.history);
        let _ = std::fs::remove_dir_all(&self.config);
    }
}

fn git_ok(dir: &Path, args: &[&str]) -> String {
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

fn init_fixture(name: &str, language: Language) -> (TempRepo, AppModel, UiRuntime, egui::Context) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "lazecode-lh-ui-{name}-{}-{stamp}",
        std::process::id()
    ));
    let history = std::env::temp_dir().join(format!(
        "lazecode-lh-store-{name}-{}-{stamp}",
        std::process::id()
    ));
    let config = std::env::temp_dir().join(format!(
        "lazecode-lh-config-{name}-{}-{stamp}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&history);
    let _ = std::fs::remove_dir_all(&config);
    std::fs::create_dir_all(&config).unwrap();
    // `AppModel` writes `workspace.toml` under `Settings::config_dir()` on every
    // `retarget_path`; without this the tests rewrite the developer's real file.
    let config_guard = ConfigDirGuard::set(&config);
    std::fs::create_dir_all(root.join("src/sub")).unwrap();
    git_ok(&root, &["init", "-q", "-b", "main"]);
    git_ok(&root, &["config", "user.name", "Test"]);
    git_ok(&root, &["config", "user.email", "t@e"]);
    std::fs::write(root.join("README.md"), "hello world\n").unwrap();
    std::fs::write(root.join("src/alpha.rs"), "pub fn alpha() -> i32 { 1 }\n").unwrap();
    std::fs::write(root.join("src/sub/beta.rs"), "pub fn beta() -> i32 { 2 }\n").unwrap();
    git_ok(&root, &["add", "."]);
    git_ok(&root, &["commit", "-q", "-m", "initial"]);

    let canon = root.canonicalize().unwrap_or(root);
    let settings = Settings {
        lsp_enabled: false,
        language,
        ..Settings::default()
    };
    let mut project = ProjectState::open(canon.clone(), &settings, None).expect("open fixture");
    project.local_history_base = Some(history.clone());
    project.expanded.insert(PathBuf::from("src"));
    project.expanded.insert(PathBuf::from("src/sub"));

    let mut model = AppModel {
        settings: settings.clone(),
        projects: vec![project],
        active_project: Some(0),
        ui: UiState {
            sidebar_visible: true,
            sidebar_view: SidebarView::Files,
            ..UiState::default()
        },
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
    let rt = UiRuntime::default();
    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let mut step = 0u64;
    step_frame(
        &ctx,
        &mut model,
        &mut UiRuntime::default(),
        &mut step,
        Vec::new(),
    );

    (
        TempRepo {
            root: canon,
            history,
            config,
            config_guard: Some(config_guard),
        },
        model,
        rt,
        ctx,
    )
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
        ],
    );
    step_frame(ctx, model, rt, step, Vec::new())
}

fn key_event(key: Key, modifiers: Modifiers) -> Vec<Event> {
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

fn cmd_mod() -> Modifiers {
    Modifiers {
        command: true,
        mac_cmd: true,
        ..Modifiers::NONE
    }
}

fn cmd_shift_mod() -> Modifiers {
    Modifiers {
        command: true,
        mac_cmd: true,
        shift: true,
        ..Modifiers::NONE
    }
}

fn cmd_alt_mod() -> Modifiers {
    Modifiers {
        command: true,
        mac_cmd: true,
        alt: true,
        ..Modifiers::NONE
    }
}

fn find_text(texts: &[(String, Rect)], needle: &str) -> Rect {
    texts
        .iter()
        .find(|(text, _)| text == needle)
        .unwrap_or_else(|| {
            panic!(
                "missing painted text {needle:?}; saw: {:?}",
                texts.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>()
            )
        })
        .1
}

fn has_text(texts: &[(String, Rect)], needle: &str) -> bool {
    texts.iter().any(|(text, _)| text == needle)
}

#[test]
fn tree_clipboard_copy_cut_paste_and_workspace_undo_redo_shortcuts() {
    let (repo, mut model, mut rt, ctx) = init_fixture("tree-ops", Language::English);
    let mut step = 0u64;

    // Open src/alpha.rs in editor first so we verify open tabs track moved paths.
    let alpha_path = repo.root.join("src/alpha.rs");
    let alpha_tab = model.open_file_in(0, alpha_path.clone()).unwrap();
    model.ui.reveal_editor_area();

    // Render tree, click `alpha.rs` row so FilesTree has real pointer focus.
    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let alpha_rect = find_text(&texts, "alpha.rs");
    click_pos(&ctx, &mut model, &mut rt, &mut step, alpha_rect.center());
    assert_eq!(rt.active_list_region, Some(ActiveListRegion::FilesTree));
    assert_eq!(rt.editor_focus, None);

    // ⌘C Copy `src/alpha.rs`, then select `sub` folder and ⌘V Paste -> `src/sub/alpha.rs`.
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        key_event(Key::C, cmd_mod()),
    );
    assert_eq!(
        rt.tree_clipboard.as_ref().map(|c| c.mode),
        Some(TreeClipboardMode::Copy)
    );

    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let sub_rect = find_text(&texts, "sub");
    click_pos(&ctx, &mut model, &mut rt, &mut step, sub_rect.center());
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        key_event(Key::V, cmd_mod()),
    );
    let copied = repo.root.join("src/sub/alpha.rs");
    assert!(copied.exists(), "Cmd+V must copy alpha.rs into src/sub");
    assert_eq!(model.projects[0].op_history.undo.len(), 1);

    // Undo and redo Copy cleanly in sandbox without requiring macOS ~/.Trash access.
    model
        .undo_workspace_operation_with_trash(|path| {
            std::fs::remove_file(path).map_err(|e| e.to_string())
        })
        .unwrap();
    assert!(!copied.exists(), "undoing copy removes src/sub/alpha.rs");
    assert_eq!(model.projects[0].op_history.redo.len(), 1);
    model.redo_workspace_operation().unwrap();
    assert!(copied.exists(), "redoing copy recreates src/sub/alpha.rs");

    // Cut via macOS egui-winit `Event::Cut` and Paste via `Event::Paste`, verifying open tab moves.
    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let root_name = repo.root.file_name().unwrap().to_str().unwrap();
    let beta_top = find_text(&texts, "beta.rs").top();
    let alpha_row = texts
        .iter()
        .find(|(t, r)| t == "alpha.rs" && r.top() > beta_top)
        .expect("original src/alpha.rs row below src/sub/beta.rs")
        .1;
    click_pos(&ctx, &mut model, &mut rt, &mut step, alpha_row.center());
    step_frame(&ctx, &mut model, &mut rt, &mut step, vec![Event::Cut]);
    assert_eq!(
        rt.tree_clipboard.as_ref().map(|c| c.mode),
        Some(TreeClipboardMode::Cut)
    );
    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let root_rect = find_text(&texts, root_name);
    click_pos(&ctx, &mut model, &mut rt, &mut step, root_rect.center());
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::Paste(String::new())],
    );
    let moved_root = repo.root.join("alpha.rs");
    assert!(
        moved_root.exists(),
        "Cut + Paste moves alpha.rs to project root"
    );
    assert!(!alpha_path.exists());
    assert!(
        rt.tree_clipboard.is_none(),
        "Cut clipboard clears once moved"
    );
    let tab_path = model.projects[0]
        .tab_by_id(alpha_tab)
        .unwrap()
        .path()
        .unwrap()
        .to_string();
    assert_eq!(PathBuf::from(tab_path), moved_root);

    // ⌘Z while FilesTree focused opens ConfirmWorkspaceUndo modal; Enter executes Move undo cleanly.
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        key_event(Key::Z, cmd_mod()),
    );
    assert!(matches!(
        rt.dialog,
        DialogState::ConfirmWorkspaceUndo { is_redo: false, .. }
    ));
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        key_event(Key::Enter, Modifiers::NONE),
    );
    assert!(matches!(rt.dialog, DialogState::None));
    assert!(
        alpha_path.exists(),
        "confirming Undo dialog moves alpha.rs back to src/alpha.rs"
    );
    assert!(!moved_root.exists());
    let tab_path_after = model.projects[0]
        .tab_by_id(alpha_tab)
        .unwrap()
        .path()
        .unwrap()
        .to_string();
    assert_eq!(PathBuf::from(tab_path_after), alpha_path);

    // ⌘⇧Z opens Redo confirmation; Enter executes Move redo -> returns to project root.
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        key_event(Key::Z, cmd_shift_mod()),
    );
    assert!(matches!(
        rt.dialog,
        DialogState::ConfirmWorkspaceUndo { is_redo: true, .. }
    ));
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        key_event(Key::Enter, Modifiers::NONE),
    );
    assert!(matches!(rt.dialog, DialogState::None));
    assert!(
        moved_root.exists(),
        "confirming Redo dialog moves alpha.rs back to project root"
    );
}

#[test]
fn tree_drag_drop_move_and_context_menu_local_history_entry() {
    let (repo, mut model, mut rt, ctx) = init_fixture("drag-drop", Language::Chinese);
    let mut step = 0u64;

    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let alpha_rect = find_text(&texts, "alpha.rs");
    let sub_rect = find_text(&texts, "sub");

    // Simulate pointer drag from `alpha.rs` to `sub` folder.
    let start = alpha_rect.center();
    let mid = Pos2::new(start.x, start.y + 8.0);
    let dest = sub_rect.center();
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::PointerMoved(start)],
    );
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::PointerButton {
            pos: start,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::PointerMoved(mid)],
    );
    let drag_texts = step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::PointerMoved(dest)],
    );
    assert!(
        rt.tree_drag_paths.is_some(),
        "dragging a tree row populates tree_drag_paths"
    );
    assert!(
        has_text(&drag_texts, "移动 1 项"),
        "ZH drag pill must render while dragging over a valid folder; got {:?}",
        drag_texts
            .iter()
            .map(|(t, _)| t.as_str())
            .collect::<Vec<_>>()
    );
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![
            Event::PointerMoved(dest),
            Event::PointerButton {
                pos: dest,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    assert!(rt.tree_drag_paths.is_none());
    let moved = repo.root.join("src/sub/alpha.rs");
    assert!(
        moved.exists(),
        "dropping on folder must move alpha.rs inside"
    );

    // Open tree context menu on `src/sub/alpha.rs` in Chinese, verify `本地历史` opens modal.
    let texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let moved_rect = find_text(&texts, "alpha.rs");
    rt.open_menu(
        MenuKind::TreeContext {
            project: 0,
            is_dir: false,
        },
        Rect::from_min_size(moved_rect.center(), Vec2::splat(1.0)),
        Some("src/sub/alpha.rs".to_string()),
    );
    let menu_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let lh_row = find_text(&menu_texts, "本地历史");
    let sub_texts = step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::PointerMoved(lh_row.center())],
    );
    let show_hist = find_text(&sub_texts, "显示历史…");
    click_pos(&ctx, &mut model, &mut rt, &mut step, show_hist.center());
    assert!(matches!(rt.dialog, DialogState::LocalHistory(_)));
}

#[test]
fn editor_undo_resets_dirty_flag_and_reopen_closed_tab_shortcut_works() {
    let (repo, mut model, mut rt, ctx) = init_fixture("editor-undo-reopen", Language::English);
    let mut step = 0u64;

    let alpha_path = repo.root.join("src/alpha.rs");
    let beta_path = repo.root.join("src/sub/beta.rs");
    let beta_id = model.open_file_in(0, beta_path.clone()).unwrap();
    let alpha_id = model.open_file_in(0, alpha_path).unwrap();
    model.ui.reveal_editor_area();
    rt.set_editor_focus(alpha_id);

    // Edit alpha doc, confirm dirty == true, send ⌘Z -> undo resets dirty == false.
    if let Some(TabKind::File(file)) = model.projects[0]
        .tab_mut_by_id(alpha_id)
        .map(|t| &mut t.kind)
    {
        file.doc.insert_text("// edited\n");
        assert!(file.doc.dirty);
        assert!(file.doc.can_undo());
    }
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        key_event(Key::Z, cmd_mod()),
    );
    if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(alpha_id).map(|t| &t.kind) {
        assert!(
            !file.doc.dirty,
            "undoing back to clean baseline clears dirty flag"
        );
        assert!(!file.doc.can_undo());
    }

    // Close beta tab -> verify `ReopenClosedTab` context menu row enabled + ⌥⌘T queues Command.
    model.close_tab(0, beta_id);
    assert_eq!(model.projects[0].closed_tabs.len(), 1);
    rt.open_menu(
        MenuKind::EditorTabContext {
            project: 0,
            tab_id: alpha_id,
        },
        Rect::from_min_size(Pos2::new(400.0, 50.0), Vec2::splat(1.0)),
        Some(
            repo.root
                .join("src/alpha.rs")
                .to_string_lossy()
                .into_owned(),
        ),
    );
    let tab_menu_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert!(has_text(&tab_menu_texts, "Reopen closed tab"));
    assert!(has_text(&tab_menu_texts, "Local History…"));
    rt.menu = None;

    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        key_event(Key::T, cmd_alt_mod()),
    );
    assert!(
        model
            .commands
            .iter()
            .any(|c| matches!(c, Command::ReopenClosedTab)),
        "Cmd+Opt+T must queue Command::ReopenClosedTab"
    );
    let reopened = model.reopen_last_closed_tab().unwrap();
    assert_eq!(
        PathBuf::from(
            model.projects[0]
                .tab_by_id(reopened)
                .unwrap()
                .path()
                .unwrap()
        ),
        beta_path
    );
}

#[test]
fn local_history_and_op_stack_dialog_renders_en_zh_diff_and_actions() {
    let (repo, mut model, mut rt, ctx) = init_fixture("dialog-en-zh", Language::English);
    let mut step = 0u64;

    // Seed a workspace Rename operation and Local History records.
    let readme = repo.root.join("README.md");
    let renamed = repo.root.join("README_RENAMED.md");
    model.rename_path_recorded(&readme, &renamed).unwrap();
    let store = model.local_history_for(&repo.root);
    let _discard_entry = store
        .record(
            HistoryActionKind::BeforeDiscard,
            "README.md",
            vec![PendingHistoryChange::for_bytes(
                "README.md".to_string(),
                None,
                Some(b"precious unsaved draft\n".to_vec()),
                Some(b"hello world\n".to_vec()),
            )],
        )
        .unwrap();

    // Open Local History dialog via Command Palette (⇧⌘A + type query) in English.
    step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        key_event(Key::A, cmd_shift_mod()),
    );
    assert!(model.ui.command_palette_open);
    // Let palette render once so its search TextEdit acquires focus before typing.
    step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    let pal_texts = step_frame(
        &ctx,
        &mut model,
        &mut rt,
        &mut step,
        vec![Event::Text("Local History".into())],
    );
    let pal_row = find_text(&pal_texts, "Local History…");
    click_pos(&ctx, &mut model, &mut rt, &mut step, pal_row.center());
    assert!(matches!(rt.dialog, DialogState::LocalHistory(_)));

    let en_texts = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert!(has_text(&en_texts, "Timeline"));
    assert!(has_text(&en_texts, "Undo Stack"));
    assert!(has_text(&en_texts, "Mode: Before ↔ Current File"));
    assert!(has_text(&en_texts, "Revert to Before"));

    // Toggle diff mode -> Before ↔ After.
    let toggle = find_text(&en_texts, "Mode: Before ↔ Current File");
    let toggled_texts = click_pos(&ctx, &mut model, &mut rt, &mut step, toggle.center());
    assert!(has_text(&toggled_texts, "Mode: Before ↔ After"));

    // Switch to Undo Stack tab and Undo Top + Redo Top.
    let stack_tab = find_text(&toggled_texts, "Undo Stack");
    let stack_texts = click_pos(&ctx, &mut model, &mut rt, &mut step, stack_tab.center());
    assert!(has_text(&stack_texts, "Undo Top"));
    assert!(has_text(&stack_texts, "Redo Top"));
    let undo_btn = find_text(&stack_texts, "Undo Top");
    let after_undo_texts = click_pos(&ctx, &mut model, &mut rt, &mut step, undo_btn.center());
    assert!(
        readme.exists() && !renamed.exists(),
        "Undo Top inside dialog executes rename undo"
    );
    let redo_btn = find_text(&after_undo_texts, "Redo Top");
    click_pos(&ctx, &mut model, &mut rt, &mut step, redo_btn.center());
    assert!(
        renamed.exists() && !readme.exists(),
        "Redo Top inside dialog executes rename redo"
    );

    // Switch to Chinese & back to Timeline -> click 恢复到此操作前 -> queues RestoreLocalHistory.
    model.settings.language = Language::Chinese;
    let zh_stack = step_frame(&ctx, &mut model, &mut rt, &mut step, Vec::new());
    assert!(has_text(&zh_stack, "历史时间线"));
    assert!(has_text(&zh_stack, "撤销/重做栈"));
    let timeline_tab = find_text(&zh_stack, "历史时间线");
    let zh_timeline = click_pos(&ctx, &mut model, &mut rt, &mut step, timeline_tab.center());
    assert!(has_text(&zh_timeline, "对比：操作前 ↔ 操作后"));
    let readme_row = zh_timeline
        .iter()
        .find(|(t, _)| t == "README.md · README.md")
        .expect("README.md BeforeDiscard Local History row rendered")
        .1;
    let selected_texts = click_pos(&ctx, &mut model, &mut rt, &mut step, readme_row.center());
    assert!(has_text(&selected_texts, "恢复到此操作后"));
    let revert_btn = find_text(&selected_texts, "恢复到此操作前");
    click_pos(&ctx, &mut model, &mut rt, &mut step, revert_btn.center());
    assert!(
        model.commands.iter().any(|c| matches!(
            c,
            Command::RestoreLocalHistory {
                rel_path,
                before_side: true,
                ..
            } if rel_path == "README.md"
        )),
        "clicking Revert to Before must queue Command::RestoreLocalHistory"
    );
    let _ = HistoryDialogTab::Timeline;
}
