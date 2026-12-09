//! Regressions for the Git-panel/keyboard/terminal audit fixes owned by the UI crate.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use egui::{Pos2, RawInput, Rect, Vec2, ViewportId, ViewportIdMap, ViewportInfo};
use lazecode_core::{DatePreset, LogQuery, Settings, ThemeMode};
use lazecode_git::{BranchInfo, ChangeKind, CommitInfo, FileStat};
use lazecode_terminal::{spawn, CellData, Snapshot, SpawnOptions, TerminalMatch, ATTR_HIDDEN};
use lazecode_ui::panel::{
    branch_dir_expanded, branch_dir_key, branch_section_expanded, branch_section_key,
    commit_file_cache_key, copy_selected_refs, delete_branch_dialog, log_date_since_at,
    log_shift_range, ref_list_cache_key, take_author_pick,
};
use lazecode_ui::terminal::presentable_search_hit;
use lazecode_ui::theme::Theme;

fn branch(name: &str, remote: bool) -> BranchInfo {
    BranchInfo {
        name: name.to_string(),
        full_name: name.to_string(),
        remote,
        current: false,
        target: "head".to_string(),
        tracking: None,
        ahead: 0,
        behind: 0,
    }
}

fn commit(id: &str) -> CommitInfo {
    CommitInfo {
        id: id.to_string(),
        short: id.to_string(),
        message: id.to_string(),
        body: String::new(),
        author: "test".to_string(),
        email: "test@example.com".to_string(),
        time: 0,
        parents: Vec::new(),
        in_head: None,
        refs: Vec::new(),
        lane: 0,
        lane_count: 0,
        edges: Vec::new(),
    }
}

fn file(path: &str) -> FileStat {
    FileStat {
        path: path.to_string(),
        kind: ChangeKind::Modified,
        additions: 1,
        deletions: 0,
        binary: false,
    }
}

fn input(rect: Rect, t: f64) -> RawInput {
    let mut viewports = ViewportIdMap::default();
    viewports.insert(
        ViewportId::ROOT,
        ViewportInfo {
            native_pixels_per_point: Some(2.0),
            inner_rect: Some(rect),
            outer_rect: Some(rect),
            focused: Some(true),
            ..Default::default()
        },
    );
    RawInput {
        screen_rect: Some(rect),
        viewports,
        time: Some(t),
        ..Default::default()
    }
}

#[test]
fn delete_dialog_keeps_remote_flag_from_branch_metadata() {
    let branches = vec![
        branch("origin/feature/a", true),
        branch("feature/a", false),
        branch("main", false),
    ];
    assert_eq!(
        delete_branch_dialog("origin/feature/a", "main", &branches),
        Some(("origin/feature/a".to_string(), true))
    );
    assert_eq!(
        delete_branch_dialog("feature/a", "main", &branches),
        Some(("feature/a".to_string(), false))
    );
    assert_eq!(delete_branch_dialog("main", "main", &branches), None);
}

#[test]
fn log_date_filters_use_local_midnight_and_day_buckets() {
    // 20:00 UTC is already the next day in UTC+8: a UTC-midnight cutoff is
    // visibly wrong for "Today".
    let day = 1_700_000_000i64.div_euclid(86_400) * 86_400;
    let now = day + 20 * 3_600;
    let gmtoff = 8 * 3_600;
    let query = |date| LogQuery {
        date,
        ..LogQuery::default()
    };

    let today = log_date_since_at(&query(DatePreset::Today), now, gmtoff).unwrap();
    assert_eq!(
        today,
        day + 86_400 - gmtoff,
        "Today must start at local midnight"
    );
    assert_eq!(
        log_date_since_at(&query(DatePreset::Today), now + 3_600, gmtoff),
        Some(today),
        "two instants in the same local day must share one cache key"
    );

    let week = log_date_since_at(&query(DatePreset::Week), now + 3_600, gmtoff);
    let month = log_date_since_at(&query(DatePreset::Month), now + 3_600, gmtoff);
    assert_eq!(week, Some(today - 7 * 86_400));
    assert_eq!(month, Some(today - 30 * 86_400));
    assert_eq!(
        week,
        log_date_since_at(&query(DatePreset::Week), now, gmtoff)
    );

    let mut explicit = query(DatePreset::All);
    explicit.since = 1234;
    assert_eq!(log_date_since_at(&explicit, now, gmtoff), Some(1234));
}

#[test]
fn ref_section_and_directory_expansion_keys_are_independent() {
    let mut expanded = HashSet::new();
    expanded.insert(branch_section_key("Local"));

    assert!(branch_section_expanded(&expanded, "Local"));
    assert!(
        !branch_dir_expanded(&expanded, "Local"),
        "a directory named Local must not toggle the Local section"
    );
    expanded.insert(branch_dir_key("Local"));
    assert_eq!(branch_dir_key("a/b"), "dir:a/b");
    assert_eq!(branch_section_key("a/b"), "a/b");
    assert!(branch_dir_expanded(&expanded, "Local"));
    // The reverse collision matters too: opening a folder must not implicitly
    // open a section that happens to share the folder's name.
    let mut folder_only = HashSet::new();
    folder_only.insert(branch_dir_key("Remote"));
    assert!(!branch_section_expanded(&folder_only, "Remote"));
}

#[test]
fn derived_panel_cache_keys_ignore_hashset_iteration_order() {
    let branches = vec![branch("main", false), branch("origin/main", true)];
    let tags = vec!["v1".to_string(), "v2".to_string()];
    let favorites_a: HashSet<String> = ["main".to_string(), "v1".to_string()].into_iter().collect();
    let favorites_b: HashSet<String> = ["v1".to_string(), "main".to_string()].into_iter().collect();
    let expanded_a: HashSet<String> = ["src".to_string(), "tests".to_string()]
        .into_iter()
        .collect();
    let expanded_b: HashSet<String> = ["tests".to_string(), "src".to_string()]
        .into_iter()
        .collect();

    let key = ref_list_cache_key(
        &branches,
        "main",
        &tags,
        "ma",
        Path::new("/repo"),
        &favorites_a,
        &expanded_a,
    );
    assert_eq!(
        key,
        ref_list_cache_key(
            &branches,
            "main",
            &tags,
            "ma",
            Path::new("/repo"),
            &favorites_b,
            &expanded_b,
        )
    );
    let mut changed = expanded_a.clone();
    changed.insert(branch_dir_key("src/lib"));
    assert_ne!(
        key,
        ref_list_cache_key(
            &branches,
            "main",
            &tags,
            "ma",
            Path::new("/repo"),
            &favorites_a,
            &changed,
        )
    );

    let files = vec![file("src/a.rs"), file("README.md")];
    let reversed = vec![file("README.md"), file("src/a.rs")];
    assert_eq!(
        commit_file_cache_key("abc", &files, &expanded_a),
        commit_file_cache_key("abc", &reversed, &expanded_b)
    );
    assert_ne!(
        commit_file_cache_key("abc", &files, &expanded_a),
        commit_file_cache_key("def", &files, &expanded_a)
    );
    assert_ne!(
        commit_file_cache_key("abc", &files, &expanded_a),
        commit_file_cache_key("abc", &files, &changed)
    );
}

#[test]
fn author_pick_is_consumed_only_after_project_validation() {
    let mut pick = Some((1usize, Some("alice".to_string())));
    assert_eq!(take_author_pick(&mut pick, 0, 2), None);
    assert!(pick.is_some(), "a pick for another project must survive");
    assert_eq!(take_author_pick(&mut pick, 2, 2), None);
    assert!(pick.is_some(), "a pick for a missing project must survive");
    assert_eq!(
        take_author_pick(&mut pick, 1, 2),
        Some(Some("alice".to_string()))
    );
    assert!(pick.is_none());
}

#[test]
fn shift_range_starts_at_the_active_commit() {
    let visible: Vec<CommitInfo> = ["a", "b", "c", "d", "e"]
        .iter()
        .map(|id| commit(id))
        .collect();
    let stale_selection = vec!["a".to_string(), "e".to_string()];
    assert_eq!(
        log_shift_range(&visible, Some("e"), &stale_selection, "c"),
        vec!["c", "d", "e"]
    );
    assert_eq!(
        log_shift_range(&visible, Some("a"), &stale_selection, "c"),
        vec!["a", "b", "c"]
    );
}

#[test]
fn alt_screen_search_hits_are_not_highlighted_or_scrolled_to() {
    let hit = TerminalMatch {
        line: -5,
        col: 2,
        len: 4,
    };
    let mut snapshot = Snapshot {
        rows: 24,
        history_size: 100,
        ..Snapshot::default()
    };
    assert_eq!(
        presentable_search_hit(Some(hit), &snapshot).map(|hit| hit.line),
        Some(-5)
    );

    snapshot.modes.alt_screen = true;
    assert!(
        presentable_search_hit(Some(hit), &snapshot).is_none(),
        "alt-grid hits must not highlight a main-screen row"
    );

    snapshot.modes.alt_screen = false;
    snapshot.rows = 2;
    let off_screen = TerminalMatch { line: 3, ..hit };
    assert!(presentable_search_hit(Some(off_screen), &snapshot).is_none());
    assert!(presentable_search_hit(Some(TerminalMatch { line: -101, ..hit }), &snapshot).is_none());
}

fn draw_terminal(
    ctx: &egui::Context,
    session: &lazecode_terminal::Session,
    snapshot: &mut Snapshot,
    theme: &Theme,
    rect: Rect,
    refresh: bool,
) -> egui::FullOutput {
    let mut selection = None;
    let mut search = lazecode_ui::runtime::TermSearchState::default();
    let mut resize = lazecode_ui::runtime::TermResizeGate::default();
    let mut preedit = String::new();
    let mut wheel = 0.0f32;
    let mut graphics = lazecode_ui::terminal::GraphicsCache::default();
    let mut output = ctx.run_ui(input(rect, 1.0), |ui| {
        lazecode_ui::terminal::draw(
            ui,
            session,
            snapshot,
            &mut selection,
            &mut search,
            &mut resize,
            false,
            &mut preedit,
            &mut wheel,
            &mut graphics,
            refresh,
            theme,
            rect,
            1,
            13.0,
            false,
        );
    });
    output.textures_delta.clear();
    output
}

fn text_shapes(output: &egui::FullOutput) -> Vec<(String, Pos2)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            egui::Shape::Text(text) => out.push((text.galley.text().to_string(), text.pos)),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    walk(shape, out);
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

#[test]
fn hidden_cells_do_not_pull_following_text_left() {
    let session = spawn(SpawnOptions {
        command: Some("sleep 30".to_string()),
        ..SpawnOptions::default()
    })
    .expect("spawn terminal");
    let ctx = egui::Context::default();
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    lazecode_ui::install_fonts(&ctx, &settings);
    let theme = Theme::for_mode(ThemeMode::Dark);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 500.0));
    let mut snapshot = Snapshot::default();
    let _ = draw_terminal(&ctx, &session, &mut snapshot, &theme, rect, false);
    std::thread::sleep(Duration::from_millis(200));
    session.snapshot_into(&mut snapshot);

    let cols = snapshot.cols;
    snapshot.cells = vec![CellData::default(); cols * snapshot.rows];
    for (col, ch) in "abc".chars().enumerate() {
        snapshot.cells[col].ch = ch;
    }
    snapshot.cells[3].ch = 'X';
    snapshot.cells[3].attrs = ATTR_HIDDEN;
    for (offset, ch) in "def".chars().enumerate() {
        snapshot.cells[4 + offset].ch = ch;
    }

    let output = draw_terminal(&ctx, &session, &mut snapshot, &theme, rect, false);
    let texts = text_shapes(&output);
    let before = texts
        .iter()
        .find(|(text, _)| text.starts_with("abc"))
        .map(|(_, pos)| *pos)
        .expect("visible run before hidden cell");
    let after = texts
        .iter()
        .find(|(text, _)| text.starts_with("def"))
        .map(|(_, pos)| *pos)
        .expect("visible run after hidden cell");
    assert!(
        texts.iter().all(|(text, _)| !text.contains('X')),
        "hidden cell must not be painted: {texts:?}"
    );
    assert!(
        after.x > before.x + 20.0,
        "text after a hidden cell must keep its own column: {before:?} -> {after:?}"
    );
}

#[test]
fn branch_copy_yields_to_a_focused_text_edit() {
    let ctx = egui::Context::default();
    let settings = Settings {
        lsp_enabled: false,
        ..Settings::default()
    };
    lazecode_ui::install_fonts(&ctx, &settings);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));

    let mut focused = ctx.run_ui(input(rect, 1.0), |ui| {
        let mut text = String::new();
        let response = ui.text_edit_singleline(&mut text);
        response.request_focus();
        assert!(ctx.text_edit_focused());
        assert!(!copy_selected_refs(
            ui,
            &["feature/a".to_string()],
            None,
            None
        ));
    });
    focused.textures_delta.clear();
    assert!(
        focused
            .platform_output
            .commands
            .iter()
            .all(|command| !matches!(command, egui::OutputCommand::CopyText(_))),
        "a focused text field must keep its own copy result"
    );

    let idle_ctx = egui::Context::default();
    lazecode_ui::install_fonts(&idle_ctx, &settings);
    let mut idle = idle_ctx.run_ui(input(rect, 1.0), |ui| {
        assert!(copy_selected_refs(
            ui,
            &["feature/a".to_string()],
            None,
            None
        ));
    });
    idle.textures_delta.clear();
    assert!(idle.platform_output.commands.iter().any(
        |command| matches!(command, egui::OutputCommand::CopyText(text) if text == "feature/a")
    ));
}
