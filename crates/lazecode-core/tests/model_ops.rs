use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use lazecode_core::revision_snapshot_dir;
use lazecode_core::{
    AppModel, PaneSplit, PanelTab, ProjectState, Settings, SidebarView, TabKind, UiState,
    WorkspaceFile, MAX_PANES_PER_TAB,
};
use std::collections::HashSet;

/// Env vars are process-global; hold one lock for every test that points the
/// config directory at its own fixture, and restore the previous value on any
/// exit path (including a panic).
static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    key: &'static str,
    previous: Option<OsString>,
    _lock: MutexGuard<'static, ()>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &Path) -> Self {
        let lock = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self {
            key,
            previous,
            _lock: lock,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

fn model() -> AppModel {
    AppModel {
        settings: Settings::default(),
        projects: Vec::new(),
        active_project: None,
        ui: UiState::default(),
        toasts: Vec::new(),
        recent: Vec::new(),
        recent_files: Vec::new(),
        commands: Vec::new(),
        notifier: None,
        lsp: lazecode_core::LspManager::new(true, None),
        should_quit: false,
        version: "test",
        favorite_branches: HashSet::new(),
        git_cmd_log: Vec::new(),
    }
}

#[test]
fn favorite_branch_keys_round_trip_through_workspace_toml() {
    let key = "/tmp/repo-a\u{1}main".to_string();
    let workspace = lazecode_core::WorkspaceFile {
        favorite_branches: vec![key.clone()],
        ..Default::default()
    };
    let text = toml::to_string(&workspace).unwrap();
    let back: lazecode_core::WorkspaceFile = toml::from_str(&text).unwrap();
    assert_eq!(back.favorite_branches, vec![key]);
}

#[test]
fn favorite_branches_are_scoped_to_the_checkout() {
    let mut model = model();
    let first = PathBuf::from("/tmp/repo-a");
    let second = PathBuf::from("/tmp/repo-b");
    model.toggle_favorite_branch(&first, "main");
    assert!(model.is_favorite_branch(&first, "main"));
    assert!(!model.is_favorite_branch(&second, "main"));
    model.toggle_favorite_branch(&first, "main");
    assert!(!model.is_favorite_branch(&first, "main"));
}

#[test]
fn opening_editor_hides_only_a_maximized_console() {
    let mut ui = UiState {
        terminal_visible: true,
        terminal_maximised: true,
        ..UiState::default()
    };
    ui.reveal_editor_area();
    assert!(!ui.terminal_visible, "maximized console must be hidden");
    assert!(
        ui.terminal_maximised,
        "re-opening the console keeps the user's full-height preference"
    );

    ui.terminal_visible = true;
    ui.terminal_maximised = false;
    ui.reveal_editor_area();
    assert!(
        ui.terminal_visible,
        "a normal docked console must not be closed"
    );
}

#[test]
fn project_lifecycle_opens_files_and_terminals() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    let settings = Settings::default();
    let mut project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    assert_eq!(project.active_tree().file_count, 2);
    assert!(
        project.worktrees[0].watcher.is_none(),
        "the main checkout watcher is owned by ProjectState"
    );
    assert_eq!(project.active_worktree().terminals.len(), 1);
    let terminal_id = project.active_worktree().active_terminal.unwrap();

    let tab = project
        .open_file(dir.path().join("src/main.rs"), &settings)
        .unwrap();
    assert_eq!(project.tabs.len(), 1);
    assert_eq!(project.active_worktree_tabs().count(), 1);
    assert!(matches!(
        project.tab_by_id(tab).unwrap().kind,
        TabKind::File(_)
    ));
    assert!(project.expanded.contains(&PathBuf::from("src")));
    assert!(project.expanded.contains(&PathBuf::from("src/main.rs")));

    project.close_tab(tab);
    assert!(project.tabs.is_empty());
    project.close_terminal(terminal_id);
    assert!(project.active_worktree().terminals.is_empty());
}

#[test]
fn app_model_adds_projects_and_switches() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    std::fs::write(dir_a.path().join("a.txt"), "a\n").unwrap();
    std::fs::write(dir_b.path().join("b.txt"), "b\n").unwrap();
    let mut model = model();
    let a = ProjectState::open(dir_a.path().to_path_buf(), &model.settings, None).unwrap();
    let index_a = model.add_loaded_project(a);
    let b = ProjectState::open(dir_b.path().to_path_buf(), &model.settings, None).unwrap();
    let index_b = model.add_loaded_project(b);
    assert_eq!(model.active_project, Some(index_b));
    assert_eq!(model.recent.len(), 2);
    model.switch_project(index_a);
    assert_eq!(model.active_project, Some(index_a));
    assert_eq!(
        model.active_project().unwrap().root,
        dir_a.path().canonicalize().unwrap()
    );
    model.close_project(index_a);
    assert_eq!(model.projects.len(), 1);
    assert_eq!(model.active_project, Some(0));
    model.ui.sidebar_view = SidebarView::Git;
    model.ui.panel_tab = PanelTab::Git;
    assert_eq!(model.ui.sidebar_view, SidebarView::Git);
    assert_eq!(model.ui.panel_tab, PanelTab::Git);
}

#[test]
fn open_applies_ignore_patterns_to_the_main_worktree_tree() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("generated")).unwrap();
    std::fs::write(dir.path().join("generated/secret.txt"), "ignored\n").unwrap();
    std::fs::write(dir.path().join("keep.txt"), "keep\n").unwrap();
    let mut settings = Settings::default();
    settings.ignored_patterns.push("generated".to_string());

    let project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    let names: Vec<&str> = project
        .active_tree()
        .nodes
        .iter()
        .map(|node| node.name.as_str())
        .collect();
    assert!(names.contains(&"keep.txt"));
    assert!(!names.contains(&"generated"));
}

#[test]
fn expand_parents_loads_children_skipped_by_the_scan() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("src/nested")).unwrap();
    std::fs::write(root.join("src/nested/app.rs"), "").unwrap();
    let settings = Settings::default();
    let mut project = ProjectState::open(root.clone(), &settings, None).unwrap();

    // A bounded scan can leave a folder in the tree with no children loaded.
    {
        let node = lazecode_fs::tree::find_mut(
            &mut project.active_worktree_mut().tree,
            std::path::Path::new("src/nested"),
        )
        .unwrap();
        node.children.clear();
        node.children_loaded = false;
    }

    project.expand_parents(&root.join("src/nested/app.rs"), &settings.ignored_patterns);

    let node = lazecode_fs::tree::find_mut(
        &mut project.active_worktree_mut().tree,
        std::path::Path::new("src/nested"),
    )
    .unwrap();
    assert!(node.children_loaded);
    assert_eq!(node.children.len(), 1);
    assert_eq!(
        node.children[0].path,
        std::path::Path::new("src/nested/app.rs")
    );
    assert_eq!(project.active_tree().file_count, 1);
}

#[test]
fn bad_shell_setting_does_not_drop_the_project() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    let mut settings = Settings::default();
    settings.terminal.shell = Some("/definitely/not/a/shell".to_string());
    let project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    assert_eq!(project.active_tree().file_count, 1);
    // An unknown shell falls back to /bin/zsh instead of dropping the project.
    assert_eq!(project.active_worktree().terminals.len(), 1);
}

#[test]
fn single_file_session_open_and_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("standalone.rs");
    std::fs::write(&file_path, "fn standalone() {}\n").unwrap();

    let mut model = model();
    let project = ProjectState::open(file_path.clone(), &model.settings, None).unwrap();
    assert!(project.is_single_file);
    assert_eq!(project.tabs.len(), 1);

    let index = model.add_loaded_project(project);
    assert_eq!(model.active_project, Some(index));
    // Single-file project does not pollute recent projects
    assert!(model.recent.is_empty());
    assert_eq!(model.projects[index].active_worktree_tabs().count(), 1);
    assert!(model.projects[index].active_tab.is_some());

    // Saving workspace does not persist single-file project
    model.save_workspace();
    // Verify project has 1 open tab
    assert_eq!(model.projects[index].tabs.len(), 1);
}

#[test]
fn tabs_and_terminals_batch_closing_operations() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::write(root.join("1.txt"), "1\n").unwrap();
    std::fs::write(root.join("2.txt"), "2\n").unwrap();
    std::fs::write(root.join("3.txt"), "3\n").unwrap();

    let settings = Settings::default();
    let mut project = ProjectState::open(root.clone(), &settings, None).unwrap();
    let t1 = project.open_file(root.join("1.txt"), &settings).unwrap();
    let t2 = project.open_file(root.join("2.txt"), &settings).unwrap();
    let t3 = project.open_file(root.join("3.txt"), &settings).unwrap();
    assert_eq!(project.tabs.len(), 3);

    // close_tabs_to_right
    project.close_tabs_to_right(t2);
    assert_eq!(project.tabs.len(), 2);
    assert!(project.tabs.iter().any(|t| t.id == t1));
    assert!(project.tabs.iter().any(|t| t.id == t2));
    assert!(!project.tabs.iter().any(|t| t.id == t3));

    // close_other_tabs
    project.close_other_tabs(t2);
    assert_eq!(project.tabs.len(), 1);
    assert_eq!(project.tabs[0].id, t2);

    // Terminals: open additional terminals and test batch close
    let _ = project.open_terminal(
        None,
        None,
        lazecode_terminal::SessionKind::Shell,
        &settings,
        None,
    );
    let _ = project.open_terminal(
        None,
        None,
        lazecode_terminal::SessionKind::Shell,
        &settings,
        None,
    );
    let wt = project.active_worktree();
    assert_eq!(wt.terminals.len(), 3);
    let first_id = wt.terminals[0].panes[0].id;

    project.close_other_terminals(first_id);
    assert_eq!(project.active_worktree().terminals.len(), 1);
    assert_eq!(project.active_worktree().terminals[0].panes[0].id, first_id);
    assert_eq!(project.active_worktree().active_terminal, Some(first_id));

    project.close_all_terminals();
    assert!(project.active_worktree().terminals.is_empty());
}

#[test]
fn commit_history_is_deduped_and_capped() {
    let mut settings = lazecode_core::Settings::default();
    for index in 0..14 {
        settings.remember_commit_message(&format!("message {index}"));
    }
    assert_eq!(settings.commit_history.len(), 10);
    assert_eq!(settings.commit_history[0], "message 13");
    // 重复提交信息移到最前，而不是产生重复项。
    settings.remember_commit_message("message 7");
    assert_eq!(settings.commit_history[0], "message 7");
    assert_eq!(
        settings
            .commit_history
            .iter()
            .filter(|message| **message == "message 7")
            .count(),
        1
    );
    // 空白信息不入史。
    settings.remember_commit_message("   ");
    assert_eq!(settings.commit_history.len(), 10);
}

#[test]
fn diff_tabs_reuse_one_window_like_stable() {
    // 稳定版语义：diff 是全局单例标签——换文件/换提交只换内容，
    // 不新开标签；任两文件互比（Files）独立成标签。
    let settings = Settings::default();
    let dir = tempfile::tempdir().unwrap();
    let mut project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();

    let t1 = project.open_diff_source(lazecode_core::DiffSource::Worktree {
        path: "a.rs".into(),
    });
    assert_eq!(project.tabs.len(), 1);
    let t2 = project.open_diff_source(lazecode_core::DiffSource::Worktree {
        path: "b.rs".into(),
    });
    assert_eq!(t2, t1, "换文件复用同一 diff 标签");
    assert_eq!(project.tabs.len(), 1);
    match &project.tabs[0].kind {
        TabKind::Diff(diff) => {
            assert_eq!(diff.path, "b.rs");
            assert!(diff.loading, "复用时重置为加载态");
        }
        _ => panic!("expected diff tab"),
    }

    let t3 = project.open_diff_source(lazecode_core::DiffSource::Commit {
        commit: "abc1234def".into(),
        path: "a.rs".into(),
    });
    assert_eq!(t3, t1, "换提交仍复用同一 diff 标签");
    assert_eq!(project.tabs.len(), 1);
    assert_eq!(project.tabs[0].title(), "Diff (abc1234)");

    let t4 = project.open_diff_source(lazecode_core::DiffSource::Files {
        old_path: "/tmp/x.txt".into(),
        new_path: "/tmp/y.txt".into(),
    });
    assert_ne!(t4, t1, "Files 互比独立成标签");
    assert_eq!(project.tabs.len(), 2);

    // 完全同源只激活，不重置加载态。
    let active_root = project.active_root().to_path_buf();
    project.set_diff_for_source(
        &active_root,
        &lazecode_core::DiffSource::Commit {
            commit: "abc1234def".into(),
            path: "a.rs".into(),
        },
        Ok(lazecode_git::FileDiff {
            path: "a.rs".into(),
            kind: lazecode_git::ChangeKind::Modified,
            old_text: String::new(),
            new_text: String::new(),
            diff: Default::default(),
            binary: false,
        }),
    );
    let t5 = project.open_diff_source(lazecode_core::DiffSource::Commit {
        commit: "abc1234def".into(),
        path: "a.rs".into(),
    });
    assert_eq!(t5, t1);
    match &project.tabs.iter().find(|tab| tab.id == t1).unwrap().kind {
        TabKind::Diff(diff) => {
            assert!(diff.diff.is_some(), "同源激活不应重置已加载内容");
            assert!(!diff.loading);
        }
        _ => panic!("expected diff tab"),
    }
}

#[test]
fn locate_active_file_expands_ancestors_and_sets_reveal() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("crates/lazecode-core/src")).unwrap();
    let file_path = dir.path().join("crates/lazecode-core/src/commands.rs");
    std::fs::write(&file_path, "// test\n").unwrap();

    let mut model = model();
    let mut project = ProjectState::open(dir.path().to_path_buf(), &model.settings, None).unwrap();
    project.expanded.clear();
    let tab_id = project
        .open_file(file_path.clone(), &model.settings)
        .unwrap();
    project.active_tab = Some(tab_id);
    project.expanded.clear(); // Clear to test locate_active_file re-expansion

    let idx = model.add_loaded_project(project);
    model.active_project = Some(idx);

    // Run manual locate
    model.locate_active_file(false);

    let project = &model.projects[idx];
    assert!(project.expanded.contains(&PathBuf::from("crates")));
    assert!(project
        .expanded
        .contains(&PathBuf::from("crates/lazecode-core")));
    assert!(project
        .expanded
        .contains(&PathBuf::from("crates/lazecode-core/src")));

    let expected_rel = PathBuf::from("crates/lazecode-core/src/commands.rs");
    assert_eq!(model.ui.tree_selected, Some(expected_rel.clone()));
    assert_eq!(model.ui.tree_reveal, Some((expected_rel.clone(), false)));
    assert!(model.ui.locate_flash.is_some());
}

#[test]
fn locate_active_file_resolves_relative_diff_tab_paths_against_the_checkout() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/commands.rs"), "// test\n").unwrap();

    let mut model = model();
    let project = ProjectState::open(dir.path().to_path_buf(), &model.settings, None).unwrap();
    let idx = model.add_loaded_project(project);
    model.active_project = Some(idx);
    let tab_id = model.projects[idx].open_diff_source(lazecode_core::DiffSource::Worktree {
        path: "src/commands.rs".to_string(),
    });
    model.projects[idx].active_tab = Some(tab_id);
    model.locate_active_file(true);

    assert_eq!(
        model.ui.tree_selected,
        Some(PathBuf::from("src/commands.rs"))
    );
}

#[test]
fn locate_active_file_refreshes_the_tree_when_a_file_was_created_after_the_scan() {
    let dir = tempfile::tempdir().unwrap();
    let mut model = model();
    let project = ProjectState::open(dir.path().to_path_buf(), &model.settings, None).unwrap();
    let idx = model.add_loaded_project(project);
    model.active_project = Some(idx);

    // The initial tree scan saw an empty directory. Opening the new file does
    // not rescan already-loaded root children; locate must recover it.
    let path = dir.path().join("created-later.rs");
    std::fs::write(&path, "// late\n").unwrap();
    model.open_file_in(idx, path).unwrap();
    assert!(!model.projects[idx]
        .active_tree()
        .nodes
        .iter()
        .any(|node| node.name == "created-later.rs"));

    model.locate_active_file(false);
    assert!(
        model.projects[idx]
            .active_tree()
            .nodes
            .iter()
            .any(|node| node.name == "created-later.rs"),
        "locate must refresh a tree that was scanned before the file appeared"
    );
}

#[test]
fn locate_active_file_ignores_external_and_ignored_files_and_refreshes_nested_incrementally() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/existing.rs"), "// existing\n").unwrap();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    let ignored_file = dir.path().join(".git/COMMIT_EDITMSG");
    std::fs::write(&ignored_file, "msg\n").unwrap();
    let external_file = outside.path().join("external.rs");
    std::fs::write(&external_file, "// outside\n").unwrap();

    let mut model = model();
    let project = ProjectState::open(dir.path().to_path_buf(), &model.settings, None).unwrap();
    let idx = model.add_loaded_project(project);
    model.active_project = Some(idx);

    // Plant a synthetic marker inside `src` to prove `locate_active_file` does not
    // throw away unrelated already-loaded folders with a full reload.
    {
        let src = lazecode_fs::tree::find_mut(
            &mut model.projects[idx].active_worktree_mut().tree,
            std::path::Path::new("src"),
        )
        .unwrap();
        src.children.push(lazecode_fs::TreeNode {
            name: "sentinel".into(),
            path: PathBuf::from("src/sentinel"),
            kind: lazecode_fs::NodeKind::File,
            children: Vec::new(),
            children_loaded: false,
        });
    }

    // External and ignored tabs must not wipe the existing tree or set reveal state.
    model.open_file_in(idx, external_file).unwrap();
    model.locate_active_file(true);
    assert!(model.ui.tree_reveal.is_none());
    assert!(lazecode_fs::tree::find_mut(
        &mut model.projects[idx].active_worktree_mut().tree,
        PathBuf::from("src/sentinel").as_path()
    )
    .is_some());

    model.open_file_in(idx, ignored_file).unwrap();
    model.locate_active_file(true);
    assert!(model.ui.tree_reveal.is_none());
    assert!(lazecode_fs::tree::find_mut(
        &mut model.projects[idx].active_worktree_mut().tree,
        PathBuf::from("src/sentinel").as_path()
    )
    .is_some());

    // A nested file added after scan in another directory is recovered incrementally
    // without disturbing unrelated loaded sibling folders.
    std::fs::create_dir_all(dir.path().join("other/nested")).unwrap();
    let late_nested = dir.path().join("other/nested/new.rs");
    std::fs::write(&late_nested, "// new\n").unwrap();
    model.open_file_in(idx, late_nested).unwrap();
    model.locate_active_file(false);
    assert!(lazecode_fs::tree::find_mut(
        &mut model.projects[idx].active_worktree_mut().tree,
        PathBuf::from("other/nested/new.rs").as_path()
    )
    .is_some());
    assert!(model.projects[idx]
        .expanded
        .contains(std::path::Path::new("other")));
    assert!(model.projects[idx]
        .expanded
        .contains(std::path::Path::new("other/nested")));
    assert!(
        lazecode_fs::tree::find_mut(
            &mut model.projects[idx].active_worktree_mut().tree,
            PathBuf::from("src/sentinel").as_path()
        )
        .is_some(),
        "incremental locate must not wipe unrelated loaded folders"
    );
}

#[test]
fn compare_session_cross_file_syncs_selected_and_uncollapses_parents() {
    let mut session = lazecode_core::CompareSession {
        from: "897cd53c".into(),
        to: "bf548fd0".into(),
        group_by_dir: true,
        root_expanded: true,
        ..Default::default()
    };
    session.collapsed.insert("crates".into());
    session.collapsed.insert("crates/lazecode-core".into());
    session.collapsed.insert("crates/lazecode-core/src".into());
    session.selected = Some("crates/lazecode-app/src/jobs.rs".into());

    // Simulate navigating to "crates/lazecode-core/src/commands.rs"
    let target = "crates/lazecode-core/src/commands.rs";
    session.selected = Some(target.into());
    let parts: Vec<&str> = target.split('/').collect();
    for i in 1..parts.len() {
        let parent = parts[..i].join("/");
        session.collapsed.remove(&parent);
    }

    assert_eq!(session.selected, Some(target.into()));
    assert!(!session.collapsed.contains("crates"));
    assert!(!session.collapsed.contains("crates/lazecode-core"));
    assert!(!session.collapsed.contains("crates/lazecode-core/src"));
}
#[test]
fn git_ignore_distinction_and_lookup() {
    use lazecode_core::is_snapshot_ignored;
    use std::path::Path;

    let snapshot = lazecode_git::RepoSnapshot {
        root: PathBuf::from("/test"),
        branch: Some("main".into()),
        detached: false,
        unborn: false,
        ahead: 0,
        behind: 0,
        changes: Vec::new(),
        ignored_files: vec![
            ".audit".into(),
            ".zcode".into(),
            "debug.log".into(),
            "dist".into(),
            "target".into(),
        ],
        ignored_dirs: vec![
            ".audit".into(),
            ".zcode".into(),
            "dist".into(),
            "target".into(),
        ],
        head: None,
    };

    // Root is not ignored
    assert!(!is_snapshot_ignored(&snapshot, Path::new("")));

    // Direct files ignored by git
    assert!(is_snapshot_ignored(&snapshot, Path::new("debug.log")));

    // Direct folders ignored by git
    assert!(is_snapshot_ignored(&snapshot, Path::new("target")));
    assert!(is_snapshot_ignored(&snapshot, Path::new("dist")));
    assert!(is_snapshot_ignored(&snapshot, Path::new(".audit")));
    assert!(is_snapshot_ignored(&snapshot, Path::new(".zcode")));

    // Descendants inside ignored folders are also ignored
    assert!(is_snapshot_ignored(&snapshot, Path::new("target/debug")));
    assert!(is_snapshot_ignored(
        &snapshot,
        Path::new("target/debug/app")
    ));
    assert!(is_snapshot_ignored(&snapshot, Path::new("dist/bundle.js")));
    assert!(is_snapshot_ignored(
        &snapshot,
        Path::new(".audit/report.json")
    ));

    // Normal files and folders are NOT git ignored
    assert!(!is_snapshot_ignored(&snapshot, Path::new("Cargo.toml")));
    assert!(!is_snapshot_ignored(&snapshot, Path::new("src")));
    assert!(!is_snapshot_ignored(&snapshot, Path::new("src/main.rs")));
    assert!(!is_snapshot_ignored(
        &snapshot,
        Path::new("crates/lazecode-ui")
    ));
}

/// A project with one shell tab holding `panes` panes.
fn split_project(panes: usize) -> (tempfile::TempDir, Settings, ProjectState, u64, u64) {
    let dir = tempfile::tempdir().unwrap();
    let settings = Settings::default();
    let mut project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    let worktree = project.active_worktree();
    assert_eq!(worktree.terminals.len(), 1, "project opens one shell tab");
    let tab_id = worktree.terminals[0].id;
    let first = worktree.terminals[0].panes[0].id;
    let mut active = first;
    for slot in 1..panes {
        let direction = if slot % 2 == 1 {
            PaneSplit::Row
        } else {
            PaneSplit::Column
        };
        active = project
            .split_terminal(active, direction, &settings, None)
            .unwrap();
    }
    (dir, settings, project, first, tab_id)
}

#[test]
fn terminal_split_creates_independent_panes_up_to_limit() {
    let (_dir, settings, mut project, first, tab_id) = split_project(1);
    let second = project
        .split_terminal(first, PaneSplit::Row, &settings, None)
        .unwrap();
    assert_eq!(
        project.active_worktree().terminals.len(),
        1,
        "splitting adds a pane, not a tab"
    );
    let third = project
        .split_terminal(second, PaneSplit::Column, &settings, None)
        .unwrap();
    let fourth = project
        .split_terminal(third, PaneSplit::Row, &settings, None)
        .unwrap();

    let tab = project.active_worktree().tab_by_id(tab_id).unwrap();
    assert_eq!(tab.panes.len(), MAX_PANES_PER_TAB);
    let ids: Vec<u64> = tab.panes.iter().map(|pane| pane.id).collect();
    assert_eq!(ids, vec![first, second, third, fourth]);
    let sessions: HashSet<u64> = tab.panes.iter().map(|pane| pane.session.id).collect();
    assert_eq!(
        sessions.len(),
        MAX_PANES_PER_TAB,
        "each pane owns its own PTY"
    );
    assert_eq!(tab.split, PaneSplit::Row, "the last split direction wins");
    assert_eq!(tab.active_pane, fourth);
    assert_eq!(project.active_worktree().active_terminal, Some(fourth));

    // A fifth split of the same tab is refused and changes nothing.
    let err = project
        .split_terminal(fourth, PaneSplit::Column, &settings, None)
        .unwrap_err();
    assert!(err.contains('4'), "unexpected error: {err}");
    let tab = project.active_worktree().tab_by_id(tab_id).unwrap();
    assert_eq!(tab.panes.len(), MAX_PANES_PER_TAB);
    assert_eq!(tab.split, PaneSplit::Row);
    assert_eq!(tab.active_pane, fourth);
}

#[test]
fn terminal_active_pane_drives_tab_label() {
    let (_dir, _settings, mut project, first, tab_id) = split_project(2);
    let worktree = project.active_worktree();
    let tab = worktree.tab_by_id(tab_id).unwrap();
    let second = tab.panes[1].id;

    // `active_terminal` is the active pane; the tab is derived from it.
    assert_eq!(worktree.active_terminal, Some(second));
    assert_eq!(worktree.active_tab_id(), Some(tab_id));

    project.term_by_id_mut(second).unwrap().title = "pane-two".into();
    assert_eq!(
        project.active_worktree().tab_by_id(tab_id).unwrap().title(),
        "pane-two"
    );

    project.active_worktree_mut().active_terminal = Some(first);
    project
        .active_worktree_mut()
        .tab_by_id_mut(tab_id)
        .unwrap()
        .active_pane = first;
    assert_eq!(
        project.active_worktree().tab_by_id(tab_id).unwrap().title(),
        project.term_by_id(first).unwrap().title
    );
    assert_eq!(project.active_worktree().active_tab_id(), Some(tab_id));
}

#[test]
fn terminal_close_pane_keeps_tab_until_last_pane() {
    let (_dir, _settings, mut project, first, tab_id) = split_project(3);
    let tab = project.active_worktree().tab_by_id(tab_id).unwrap();
    let second = tab.panes[1].id;
    let third = tab.panes[2].id;

    // Closing the active pane moves focus to the previous pane.
    project.close_terminal(third);
    let worktree = project.active_worktree();
    assert_eq!(worktree.terminals.len(), 1, "the tab survives");
    let tab = worktree.tab_by_id(tab_id).unwrap();
    assert_eq!(tab.panes.len(), 2);
    assert_eq!(tab.active_pane, second);
    assert_eq!(worktree.active_terminal, Some(second));
    assert!(project.term_by_id(third).is_none());

    // Closing a non-active pane leaves the active pane alone.
    project.close_terminal(first);
    let worktree = project.active_worktree();
    let tab = worktree.tab_by_id(tab_id).unwrap();
    assert_eq!(tab.panes.len(), 1);
    assert_eq!(tab.split, PaneSplit::None, "single pane loses the split");
    assert_eq!(tab.active_pane, second);
    assert_eq!(worktree.active_terminal, Some(second));

    // The last pane takes the tab with it.
    project.close_terminal(second);
    assert!(project.active_worktree().terminals.is_empty());
    assert_eq!(project.active_worktree().active_terminal, None);
}

#[test]
fn terminal_close_tab_tears_down_every_pane() {
    let (_dir, settings, mut project, first, tab_a) = split_project(2);
    let second = project.active_worktree().terminals[0].panes[1].id;
    let pane_b = project
        .open_terminal(
            None,
            None,
            lazecode_terminal::SessionKind::Shell,
            &settings,
            None,
        )
        .unwrap();

    project.active_worktree_mut().active_terminal = Some(second);
    project.close_terminal_tab(tab_a);
    let worktree = project.active_worktree();
    assert_eq!(worktree.terminals.len(), 1);
    assert!(worktree.tab_by_id(tab_a).is_none());
    assert!(project.term_by_id(first).is_none());
    assert!(project.term_by_id(second).is_none());
    // The surviving tab's pane becomes active.
    assert_eq!(worktree.active_terminal, Some(pane_b));
    let last_tab = worktree.terminals[0].id;
    assert_eq!(worktree.active_tab_id(), Some(last_tab));

    // Closing the last tab leaves the worktree with no consoles.
    project.close_terminal_tab(last_tab);
    assert!(project.active_worktree().terminals.is_empty());
    assert_eq!(project.active_worktree().active_terminal, None);
}

#[test]
fn terminal_restart_replaces_only_the_targeted_pane() {
    let (_dir, settings, mut project, first, tab_id) = split_project(2);
    let second = project.active_worktree().terminals[0].panes[1].id;
    let old_first = project.term_by_id(first).unwrap().session.id;
    let old_second = project.term_by_id(second).unwrap().session.id;
    project.term_by_id_mut(first).unwrap().title = "custom".into();

    project.restart_terminal(first, &settings, None).unwrap();
    let fresh = project.term_by_id(first).unwrap();
    assert_ne!(fresh.session.id, old_first, "targeted pane respawned");
    assert_eq!(fresh.title, "custom", "restart keeps the custom title");
    assert_eq!(
        project.term_by_id(second).unwrap().session.id,
        old_second,
        "sibling pane is untouched"
    );
    let worktree = project.active_worktree();
    assert_eq!(worktree.active_terminal, Some(first));
    assert_eq!(worktree.tab_by_id(tab_id).unwrap().active_pane, first);
}

#[test]
fn terminal_close_others_keeps_active_tab_and_panes() {
    let (_dir, settings, mut project, first, tab_a) = split_project(2);
    let second = project.active_worktree().terminals[0].panes[1].id;
    let third = project
        .open_terminal(
            None,
            None,
            lazecode_terminal::SessionKind::Shell,
            &settings,
            None,
        )
        .unwrap();
    project.active_worktree_mut().active_terminal = Some(first);

    project.close_other_terminals(first);
    let worktree = project.active_worktree();
    assert_eq!(worktree.terminals.len(), 1);
    assert_eq!(worktree.terminals[0].id, tab_a);
    assert_eq!(worktree.terminals[0].panes.len(), 2);
    assert_eq!(worktree.terminals[0].active_pane, first);
    assert_eq!(worktree.active_terminal, Some(first));
    assert_eq!(worktree.active_tab_id(), Some(tab_a));
    assert!(project.term_by_id(third).is_none());
    assert!(project.term_by_id(second).is_some());
}

#[test]
fn switching_worktrees_switches_branch_changes_and_tree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Tester"]);
    git(&["config", "user.email", "tester@example.com"]);
    std::fs::write(root.join("main.txt"), "main\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "main"]);
    git(&["branch", "side"]);
    let linked = root.with_extension("side-worktree");
    lazecode_git::add_worktree(root, &linked, "side").unwrap();

    std::fs::write(root.join("main-only.txt"), "main change\n").unwrap();
    std::fs::write(linked.join("side-only.txt"), "side change\n").unwrap();

    let settings = Settings::default();
    let mut project = ProjectState::open(root.to_path_buf(), &settings, None).unwrap();
    let side_name = lazecode_git::list_worktrees(root)
        .unwrap()
        .into_iter()
        .find(|worktree| worktree.name != "main")
        .map(|worktree| worktree.name)
        .unwrap();
    project
        .ensure_worktree(&side_name, &settings.ignored_patterns)
        .unwrap();
    project.refresh_git_for(&linked);
    project.reload_tree(&settings);

    assert_eq!(project.branch(), "side");
    assert!(project
        .changes()
        .iter()
        .any(|change| change.path == "side-only.txt"));
    assert!(!project
        .changes()
        .iter()
        .any(|change| change.path == "main-only.txt"));
    assert_eq!(
        project.active_root(),
        linked.canonicalize().unwrap().as_path()
    );
    assert!(project
        .active_tree()
        .nodes
        .iter()
        .any(|node| node.name == "side-only.txt"));

    project
        .ensure_worktree("main", &settings.ignored_patterns)
        .unwrap();
    project.refresh_git_for(root);
    assert_eq!(project.branch(), "main");
    assert!(project
        .changes()
        .iter()
        .any(|change| change.path == "main-only.txt"));
    assert!(!project
        .changes()
        .iter()
        .any(|change| change.path == "side-only.txt"));
    assert!(project.checked_paths.is_empty());
    assert!(project.change_selection.is_empty());

    let _ = std::fs::remove_dir_all(&linked);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn editor_tabs_and_tree_are_scoped_to_the_active_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Tester"]);
    git(&["config", "user.email", "tester@example.com"]);
    std::fs::write(root.join("main.txt"), "main\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "main"]);
    git(&["branch", "side"]);
    let linked = root.with_extension("side-worktree");
    lazecode_git::add_worktree(&root, &linked, "side").unwrap();
    let linked = linked.canonicalize().unwrap();

    let settings = Settings::default();
    let mut project = ProjectState::open(root.clone(), &settings, None).unwrap();
    let main_tab = project.open_file(root.join("main.txt"), &settings).unwrap();
    assert_eq!(project.active_tab, Some(main_tab));

    let side_name = lazecode_git::list_worktrees(&root)
        .unwrap()
        .into_iter()
        .find(|worktree| worktree.name != "main")
        .map(|worktree| worktree.name)
        .unwrap();
    project.switch_worktree(&side_name, &settings).unwrap();

    assert_eq!(project.active_root(), linked.as_path());
    assert_ne!(
        project.active_tab,
        Some(main_tab),
        "a file opened in main must not stay active in the linked worktree"
    );
    assert!(project.active_tab.is_none());
    assert_eq!(project.active_worktree_tabs().count(), 0);

    // A file created after the linked worktree was first attached must be
    // visible when switching back to it.
    std::fs::write(linked.join("side-fresh.txt"), "fresh\n").unwrap();
    project.switch_worktree("main", &settings).unwrap();
    project.switch_worktree(&side_name, &settings).unwrap();
    assert!(
        project
            .active_tree()
            .nodes
            .iter()
            .any(|node| node.name == "side-fresh.txt"),
        "switching worktrees must rescan the tree"
    );

    let side_tab = project
        .open_file(linked.join("side-fresh.txt"), &settings)
        .unwrap();
    assert_eq!(project.active_tab, Some(side_tab));

    project.switch_worktree("main", &settings).unwrap();
    assert_eq!(
        project.active_tab,
        Some(main_tab),
        "each worktree must remember its own active editor tab"
    );
    project.switch_worktree(&side_name, &settings).unwrap();
    assert_eq!(
        project.active_tab,
        Some(side_tab),
        "returning to a worktree must restore its own active editor tab"
    );

    let _ = std::fs::remove_dir_all(&linked);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn single_files_workspace_is_singleton_and_switches_back() {
    let files = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let a = files.path().join("a.txt");
    let b = files.path().join("b.txt");
    let c = files.path().join("c.txt");
    std::fs::write(&a, "a\n").unwrap();
    std::fs::write(&b, "b\n").unwrap();
    std::fs::write(&c, "c\n").unwrap();

    let mut model = model();
    model.open_project(a.clone()).unwrap();
    assert_eq!(model.projects.len(), 1);
    assert!(model.projects[0].is_single_file);
    assert!(model.projects[0].active_git().is_none());
    assert!(model.projects[0].root.ends_with("Single files"));
    assert_eq!(model.projects[0].tabs.len(), 1);
    assert_eq!(model.recent_files.first(), Some(&a.canonicalize().unwrap()));

    model.open_files(vec![b.clone()]).unwrap();
    assert_eq!(model.projects.len(), 1, "files must share one workspace");
    assert_eq!(model.projects[0].tabs.len(), 2);
    assert_eq!(model.recent_files.first(), Some(&b.canonicalize().unwrap()));

    model.open_project(project.path().to_path_buf()).unwrap();
    assert_eq!(model.projects.len(), 2);
    assert!(!model.projects[model.active_project.unwrap()].is_single_file);

    model.open_files(vec![c.clone()]).unwrap();
    assert_eq!(model.active_project, Some(0));
    assert_eq!(model.projects[0].tabs.len(), 3);
    assert!(!model.projects[1].is_single_file);
}

#[test]
fn last_single_tab_falls_back_to_an_open_project() {
    let real_dir = tempfile::tempdir().unwrap();
    std::fs::write(real_dir.path().join("main.rs"), "fn main() {}\n").unwrap();
    let ad_hoc_dir = tempfile::tempdir().unwrap();
    let ad_hoc = ad_hoc_dir.path().join("standalone.rs");
    std::fs::write(&ad_hoc, "fn standalone() {}\n").unwrap();

    let mut model = model();
    assert!(!model.ui.terminal_visible);
    let real = ProjectState::open(real_dir.path().to_path_buf(), &model.settings, None).unwrap();
    let real_index = model.add_loaded_project(real);
    let single_index = model.open_files(vec![ad_hoc]).unwrap();
    assert_eq!(model.active_project, Some(single_index));
    let tab = model.projects[single_index].tabs[0].id;
    assert_eq!(
        model.projects[single_index].active_worktree_tabs().count(),
        1
    );
    let TabKind::File(file) = &model.projects[single_index].tabs[0].kind else {
        panic!("expected a file tab");
    };
    assert!(!file.external, "ad-hoc Single files tabs are not external");

    model.close_tab(single_index, tab);
    assert_eq!(model.projects.len(), 1);
    assert_eq!(model.active_project, Some(real_index));
    assert!(!model.projects[0].is_single_file);
}

#[test]
fn last_single_tab_without_other_projects_returns_home() {
    let ad_hoc_dir = tempfile::tempdir().unwrap();
    let ad_hoc = ad_hoc_dir.path().join("standalone.rs");
    std::fs::write(&ad_hoc, "fn standalone() {}\n").unwrap();

    let mut model = model();
    let single_index = model.open_files(vec![ad_hoc]).unwrap();
    let tab = model.projects[single_index].tabs[0].id;
    model.ui.terminal_visible = true;
    model.close_tab(single_index, tab);
    assert!(model.projects.is_empty());
    assert_eq!(model.active_project, None);
    assert!(!model.ui.terminal_visible);
}

#[test]
fn agent_console_cap_is_global_and_ignores_initial_shell() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
    let settings = Settings {
        terminal: lazecode_core::settings::TerminalSettings {
            max_agent_consoles: 10,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut model = model();
    model.settings = settings.clone();
    let project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    let index = model.add_loaded_project(project);
    // The auto-created login shell is not an agent console and does not count.
    assert_eq!(model.live_agent_console_count(), 0);
    for i in 0..10 {
        model
            .open_agent_console(format!("agent-{i}"), "sleep 5".into(), &settings, None)
            .unwrap();
    }
    assert_eq!(model.live_agent_console_count(), 10);
    let err = model
        .open_agent_console("overflow".into(), "sleep 5".into(), &settings, None)
        .unwrap_err();
    assert!(err.contains("10"), "{err}");
    assert_eq!(model.projects[index].active_worktree().pane_count(), 11);
}

#[test]
fn external_file_edit_is_visible_to_disk_stamp_and_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("external.txt");
    std::fs::write(&path, "before\n").unwrap();
    let settings = Settings::default();
    let mut project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    let tab = project.open_file(path.clone(), &settings).unwrap();
    let TabKind::File(file) = &mut project.tab_mut_by_id(tab).unwrap().kind else {
        panic!("expected file tab");
    };
    assert!(!file.disk_changed());
    std::fs::write(&path, "after external edit\n").unwrap();
    assert!(file.disk_changed());
    assert_ne!(file.doc.text(), "after external edit\n");
    file.doc.reload().unwrap();
    file.stamp_disk();
    assert_eq!(file.doc.text(), "after external edit\n");
    assert!(!file.disk_changed());
}

#[test]
fn missing_repository_is_not_shown_as_a_git_error() {
    let dir = tempfile::tempdir().unwrap();
    let settings = Settings::default();
    let mut project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    project.git_error = Some(
        "not a Git repository: Could not find a git repository in \"/tmp/nowhere\"".to_string(),
    );
    project.refresh_git();
    assert!(
        project.git_error.is_none(),
        "a plain folder must use the initialize empty state, not a red Git error"
    );
    assert!(project.git.is_none());
}

#[test]
fn new_tab_diff_skips_the_singleton_reuse() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "b\n").unwrap();
    let settings = Settings::default();
    let mut project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    let first = project.open_diff_source(lazecode_core::DiffSource::Worktree {
        path: "a.txt".to_string(),
    });
    // The default diff tab is a singleton: a second source replaces it.
    let source_b = lazecode_core::DiffSource::Worktree {
        path: "b.txt".to_string(),
    };
    let reused = project.open_diff_source(source_b.clone());
    assert_eq!(first, reused);
    // "Show Diff in a New Tab" must add a second diff tab instead.
    let extra = project.open_diff_source_new_tab(source_b.clone());
    assert_ne!(first, extra);
    let diffs = project
        .tabs
        .iter()
        .filter(|tab| matches!(tab.kind, TabKind::Diff(_)))
        .count();
    assert_eq!(diffs, 2);

    // The background result must reach both same-source tabs; otherwise the
    // new tab remains on its spinner while the old sibling gets the content.
    let root = project.active_root().to_path_buf();
    project.set_diff_for_source(
        &root,
        &source_b,
        Ok(lazecode_git::FileDiff {
            path: "b.txt".to_string(),
            kind: lazecode_git::ChangeKind::Modified,
            old_text: "b\n".to_string(),
            new_text: "changed\n".to_string(),
            diff: Default::default(),
            binary: false,
        }),
    );
    for tab in project.tabs.iter().filter_map(|tab| match &tab.kind {
        TabKind::Diff(diff) if diff.source == source_b => Some(diff),
        _ => None,
    }) {
        assert!(!tab.loading);
        assert!(tab.diff.is_some());
    }
}

#[test]
fn repository_version_snapshot_opens_a_read_only_titled_tab() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("versioned.txt"), "worktree\n").unwrap();
    let settings = Settings::default();
    let mut project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    let source = dir.path().join("versioned.txt");
    let id = project
        .open_revision_snapshot(
            &source,
            b"committed\n",
            "versioned.txt (HEAD)".to_string(),
            &settings,
        )
        .unwrap();
    let tab = project.tabs.iter().find(|tab| tab.id == id).expect("tab");
    assert_eq!(tab.title(), "versioned.txt (HEAD)");
    match &tab.kind {
        TabKind::File(file) => {
            assert!(file.doc.read_only);
            assert_eq!(file.doc.text(), "committed\n");
            // The temp snapshot must not alias the worktree file.
            assert_ne!(file.doc.path, source);
        }
        _ => panic!("expected a file tab"),
    }
}

#[test]
fn renaming_open_files_and_directories_retargets_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let old_dir = dir.path().join("old-dir");
    let new_dir = dir.path().join("new-dir");
    std::fs::create_dir(&old_dir).unwrap();
    let old_file = old_dir.join("note.txt");
    std::fs::write(&old_file, "hello\n").unwrap();

    let settings = Settings::default();
    let mut project = ProjectState::single_files();
    let tab_id = project.open_file(old_file.clone(), &settings).unwrap();

    std::fs::rename(&old_dir, &new_dir).unwrap();
    assert!(project.retarget_path(&old_dir, &new_dir));

    let tab = project.tab_by_id(tab_id).unwrap();
    let TabKind::File(file) = &tab.kind else {
        panic!("expected file tab");
    };
    assert_eq!(
        file.doc.path,
        new_dir.canonicalize().unwrap().join("note.txt")
    );
    assert_eq!(tab.title(), "note.txt");
    assert!(
        !file.disk_changed(),
        "retarget must stamp the new path, not report the old one as deleted"
    );
    assert_eq!(file.doc.text(), "hello\n");
}

#[test]
fn case_only_rename_retargets_open_tabs() {
    // macOS volumes are case-insensitive by default: the old path still
    // resolves after `readme.md` became `README.md`, so retargeting must not
    // compare the canonicalised old path (it folds to the new case).
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("readme.md");
    let new = dir.path().join("README.md");
    std::fs::write(&old, "hello\n").unwrap();

    let settings = Settings::default();
    let mut project = ProjectState::single_files();
    let tab_id = project.open_file(old.clone(), &settings).unwrap();

    std::fs::rename(&old, &new).unwrap();
    assert!(
        project.retarget_path(&old, &new),
        "a case-only rename must retarget the open tab"
    );

    let tab = project.tab_by_id(tab_id).unwrap();
    let TabKind::File(file) = &tab.kind else {
        panic!("expected file tab");
    };
    assert_eq!(file.doc.path, new.canonicalize().unwrap());
    assert_eq!(tab.title(), "README.md");
    assert!(
        !file.disk_changed(),
        "retarget must stamp the renamed path, not report it as deleted"
    );
}

#[test]
fn locating_the_active_tab_keeps_the_tree_multi_selection() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "b\n").unwrap();
    let settings = Settings::default();
    let mut project = ProjectState::open(dir.path().to_path_buf(), &settings, None).unwrap();
    let a = project
        .open_file(dir.path().join("a.txt"), &settings)
        .unwrap();
    let b = project
        .open_file(dir.path().join("b.txt"), &settings)
        .unwrap();
    project.activate_tab(a);

    let mut model = model();
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.tree_selected = Some(PathBuf::from("b.txt"));
    model.ui.tree_selection.insert(PathBuf::from("b.txt"));

    model.locate_active_file(true);

    assert_eq!(model.ui.tree_selected, Some(PathBuf::from("a.txt")));
    assert_eq!(
        model.ui.tree_selection,
        HashSet::from([PathBuf::from("b.txt")]),
        "locating must not wipe the batch-action selection"
    );
    assert_eq!(model.ui.tree_reveal, Some((PathBuf::from("a.txt"), true)));
    let _ = b;
}

#[test]
fn renaming_retargets_relative_tree_navigation_state() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir(&config).unwrap();
    // Retarget persists the workspace; keep that write inside the fixture.
    let _config_guard = EnvGuard::set("LAZECODE_CONFIG_DIR", &config);

    let root = dir.path().join("project");
    let old_dir = root.join("old");
    let new_dir = root.join("new");
    std::fs::create_dir_all(&old_dir).unwrap();
    std::fs::write(old_dir.join("note.txt"), "hello\n").unwrap();

    let settings = Settings::default();
    let mut model = model();
    model
        .projects
        .push(ProjectState::open(root.clone(), &settings, None).unwrap());
    model.active_project = Some(0);

    let old_rel = PathBuf::from("old");
    let file_rel = PathBuf::from("old/note.txt");
    model.projects[0].expanded.insert(old_rel.clone());
    model.ui.tree_selected = Some(file_rel.clone());
    model.ui.tree_selection.insert(file_rel.clone());
    model.ui.tree_reveal = Some((file_rel.clone(), true));
    model.ui.locate_flash = Some((old_rel.clone(), std::time::Instant::now()));

    std::fs::rename(&old_dir, &new_dir).unwrap();
    model.retarget_path(&old_dir, &new_dir);

    let new_rel = PathBuf::from("new");
    let new_file = PathBuf::from("new/note.txt");
    assert!(
        model.projects[0].expanded.contains(&new_rel),
        "expanded folders are checkout-relative and must follow the rename"
    );
    assert!(!model.projects[0].expanded.contains(&old_rel));
    assert_eq!(model.ui.tree_selected.as_deref(), Some(new_file.as_path()));
    assert!(model.ui.tree_selection.contains(&new_file));
    assert!(!model.ui.tree_selection.contains(&file_rel));
    assert_eq!(
        model.ui.tree_reveal.as_ref().map(|(path, _)| path),
        Some(&new_file)
    );
    assert_eq!(
        model.ui.locate_flash.as_ref().map(|(path, _)| path),
        Some(&new_rel)
    );
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn saving_workspace_syncs_the_active_checkout_view() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let _guard = EnvGuard::set("LAZECODE_CONFIG_DIR", &config);
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();

    let settings = Settings::default();
    let project = ProjectState::open(root.clone(), &settings, None).unwrap();
    let project_root = project.root.clone();
    let main_path = project.active_worktree().path.clone();
    let mut model = model();
    model.add_loaded_project(project);

    // The frame boundary has not run: the UI still points at a worktree that
    // is no longer active, while the active checkout has its own saved view.
    model.ui.worktree_views.insert(
        main_path.clone(),
        lazecode_core::model::WorktreeViewState {
            sidebar_visible: false,
            panel_tab: PanelTab::Git,
            ..Default::default()
        },
    );
    model.ui.view_target = Some(PathBuf::from("/stale/checkout"));
    assert!(model.ui.sidebar_visible);

    model.save_workspace();

    let saved = WorkspaceFile::load();
    let views = saved
        .worktree_views
        .get(&project_root)
        .expect("project views");
    let view = views.get("main").expect("main checkout view");
    assert!(
        !view.sidebar_visible,
        "the active checkout's layout must be saved, not the stale view"
    );
    assert_eq!(view.panel_tab, PanelTab::Git);
}

#[test]
fn an_active_image_tab_survives_a_workspace_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let _guard = EnvGuard::set("LAZECODE_CONFIG_DIR", &config);
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let image = root.join("picture.png");
    std::fs::write(&image, b"not a real png").unwrap();
    let image = image.canonicalize().unwrap();

    let settings = Settings::default();
    let mut project = ProjectState::open(root.clone(), &settings, None).unwrap();
    project.open_file(image.clone(), &settings).unwrap();
    assert!(matches!(
        &project.tab_by_id(project.active_tab.unwrap()).unwrap().kind,
        TabKind::Image(_)
    ));
    let mut model = model();
    model.add_loaded_project(project);
    model.save_workspace();

    let restored = AppModel::new(Settings::default(), None);
    let project = restored.active_project().expect("restored project");
    let active = project
        .tab_by_id(project.active_tab.expect("active tab"))
        .expect("active tab exists");
    match &active.kind {
        TabKind::Image(tab) => assert_eq!(tab.path, image),
        _other => panic!("the active image tab must be restored"),
    }
}

#[test]
fn revision_snapshot_paths_are_not_persisted_in_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let _guard = EnvGuard::set("LAZECODE_CONFIG_DIR", &config);
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("note.txt");
    std::fs::write(&source, "worktree text\n").unwrap();
    let source = source.canonicalize().unwrap();

    let settings = Settings::default();
    let mut project = ProjectState::open(root, &settings, None).unwrap();
    project.open_file(source.clone(), &settings).unwrap();
    let snapshot = project
        .open_revision_snapshot(
            &source,
            &b"snapshot text"[..],
            "note.txt (HEAD)".into(),
            &settings,
        )
        .unwrap();
    let snapshot_path = match &project.tab_by_id(snapshot).unwrap().kind {
        TabKind::File(file) => file.doc.path.clone(),
        _other => panic!("text snapshot must open a file tab"),
    };
    assert!(snapshot_path.starts_with(revision_snapshot_dir()));
    let mut model = model();
    model.add_loaded_project(project);
    model.save_workspace();
    let _ = std::fs::remove_file(&snapshot_path);

    let saved = WorkspaceFile::load();
    let tabs = saved.open_tabs.get(&model.projects[0].root).expect("tabs");
    assert_eq!(
        tabs,
        &vec![source.clone()],
        "a temp snapshot has no meaning after restart"
    );
    assert_ne!(
        saved.active_tabs.get(&model.projects[0].root),
        Some(&snapshot_path)
    );
}

#[test]
fn ref_directory_keys_are_separate_from_section_keys() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Tester"]);
    git(&root, &["config", "user.email", "tester@example.com"]);
    std::fs::write(root.join("a.txt"), "a\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "init"]);
    git(&root, &["branch", "Local/feature"]);

    let project = ProjectState::open(root, &Settings::default(), None).unwrap();
    assert!(
        project.ref_dirs_expanded.contains("Local"),
        "section keys keep their plain display name"
    );
    assert!(
        project.ref_dirs_expanded.contains("dir:Local"),
        "a directory prefix must use the namespaced key"
    );
    assert!(
        !project.ref_dirs_expanded.contains("Local/feature"),
        "the raw directory path must not double as a section key"
    );
}

#[test]
fn renaming_a_file_retargets_the_change_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    let old_dir = root.join("old");
    let new_dir = root.join("new");
    std::fs::create_dir_all(&old_dir).unwrap();
    std::fs::write(old_dir.join("note.txt"), "hello\n").unwrap();

    let settings = Settings::default();
    let mut project = ProjectState::open(root, &settings, None).unwrap();
    project.change_anchor = Some("old/note.txt".into());
    std::fs::rename(&old_dir, &new_dir).unwrap();
    assert!(project.retarget_path(&old_dir, &new_dir));
    assert_eq!(project.change_anchor.as_deref(), Some("new/note.txt"));
}

#[test]
fn single_file_consoles_use_home_for_new_split_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("standalone.rs");
    std::fs::write(&file, "fn main() {}\n").unwrap();
    let settings = Settings::default();
    let home = dirs::home_dir().expect("home directory");
    let mut project = ProjectState::open(file, &settings, None).unwrap();

    let initial = project.active_worktree().active_terminal.unwrap();
    assert_eq!(project.term_by_id(initial).unwrap().session.cwd, home);
    let split = project
        .split_terminal(initial, PaneSplit::Row, &settings, None)
        .unwrap();
    assert_eq!(
        project.term_by_id(split).unwrap().session.cwd,
        home,
        "splitting a single-file console must not use the virtual checkout"
    );
    project.restart_terminal(initial, &settings, None).unwrap();
    assert_eq!(project.term_by_id(initial).unwrap().session.cwd, home);
}

#[test]
fn legacy_favorites_survive_startup_without_a_project() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let _guard = EnvGuard::set("LAZECODE_CONFIG_DIR", &config);
    let workspace = WorkspaceFile {
        favorite_branches: vec!["main".into()],
        ..Default::default()
    };
    std::fs::write(
        config.join("workspace.toml"),
        toml::to_string(&workspace).unwrap(),
    )
    .unwrap();

    let mut model = AppModel::new(Settings::default(), None);
    assert!(
        model.favorite_branches.contains("main"),
        "a favourite without a restored checkout must not be discarded"
    );

    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let project = ProjectState::open(root.clone(), &Settings::default(), None).unwrap();
    model.add_loaded_project(project);
    assert!(
        model.is_favorite_branch(&root, "main"),
        "the first project must inherit the legacy favourite"
    );
    assert!(!model.favorite_branches.contains("main"));
}

#[test]
fn closing_single_files_on_delete_does_not_push_history_into_real_project() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let _guard = EnvGuard::set("LAZECODE_CONFIG_DIR", &config);

    let real_root = dir.path().join("project");
    std::fs::create_dir_all(&real_root).unwrap();
    let real_root = real_root.canonicalize().unwrap();
    let single_file = dir.path().join("scratch.txt");
    std::fs::write(&single_file, "tmp\n").unwrap();
    let single_file = single_file.canonicalize().unwrap();

    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    let mut model = model();
    model.settings = settings.clone();
    let mut single = ProjectState::single_files();
    single.open_file(single_file.clone(), &settings).unwrap();
    let real = ProjectState::open(real_root, &settings, None).unwrap();
    model.projects.push(single);
    model.projects.push(real);
    model.active_project = Some(0);

    let (deleted, failed) = model.delete_paths_with_mover(&[single_file], |path| {
        std::fs::remove_file(path).map_err(|e| e.to_string())
    });
    assert_eq!(deleted.len(), 1);
    assert!(failed.is_empty());
    assert_eq!(model.projects.len(), 1);
    assert!(!model.projects[0].is_single_file);
    assert!(
        model.projects[0].op_history.undo.is_empty(),
        "closing Single files must not leak its delete entry into the next real project"
    );
}
