//! Regression coverage for review findings: file/directory transitions,
//! index-only dirty state, in-progress sequencer guards, stash index
//! reinstatement, shelf path quoting, branch config migration, upstream
//! resolution and checkout/config failure handling.

use std::path::Path;
use std::process::Command;

use lazecode_git::{
    apply_patch, branches, checkout_branch, diff_patch_paths, rename_branch, reset, shelf_files,
    shelf_import_patch, shelf_restore, shelf_save, snapshot, stash_apply_with, stash_drop,
    stash_list, stash_push, ResetMode, StashApplyOptions,
};

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn git_raw(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", message]);
    git(dir, &["rev-parse", "HEAD"])
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Tester"]);
    git(dir.path(), &["config", "user.email", "tester@example.com"]);
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    commit_all(dir.path(), "init");
    dir
}

// ---------------- finding 1: file ↔ directory transitions ----------------

#[test]
fn hard_reset_switches_file_to_directory_and_back() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("foo"), "file\n").unwrap();
    let file_commit = commit_all(root, "foo file");
    git(root, &["rm", "-q", "foo"]);
    std::fs::create_dir(root.join("foo")).unwrap();
    std::fs::write(root.join("foo/bar"), "inside\n").unwrap();
    let dir_commit = commit_all(root, "foo directory");
    git(root, &["tag", "file-point", &file_commit]);
    git(root, &["tag", "dir-point", &dir_commit]);

    // directory → file
    reset(root, "file-point", ResetMode::Hard).unwrap();
    assert!(root.join("foo").is_file());
    assert!(!root.join("foo/bar").exists());
    assert_eq!(std::fs::read_to_string(root.join("foo")).unwrap(), "file\n");

    // file → directory
    reset(root, "dir-point", ResetMode::Hard).unwrap();
    assert!(root.join("foo").is_dir());
    assert_eq!(
        std::fs::read_to_string(root.join("foo/bar")).unwrap(),
        "inside\n"
    );
}

#[test]
fn fast_forward_merge_switches_file_to_directory_and_back() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("foo"), "file\n").unwrap();
    let file_commit = commit_all(root, "foo file");

    git(root, &["checkout", "-qb", "advance"]);
    git(root, &["rm", "-q", "foo"]);
    std::fs::create_dir(root.join("foo")).unwrap();
    std::fs::write(root.join("foo/bar"), "inside\n").unwrap();
    let dir_commit = commit_all(root, "foo directory");

    git(root, &["checkout", "-q", "main"]);
    lazecode_git::merge(root, "advance").unwrap();
    assert!(root.join("foo").is_dir());
    assert_eq!(
        std::fs::read_to_string(root.join("foo/bar")).unwrap(),
        "inside\n"
    );

    git(root, &["checkout", "-qb", "back", &dir_commit]);
    git(root, &["rm", "-q", "-r", "foo"]);
    std::fs::write(root.join("foo"), "file again\n").unwrap();
    commit_all(root, "back to file");
    git(root, &["checkout", "-q", "main"]);
    assert_eq!(git(root, &["rev-parse", "HEAD"]), dir_commit);
    lazecode_git::merge(root, "back").unwrap();
    assert!(root.join("foo").is_file());
    assert_eq!(
        std::fs::read_to_string(root.join("foo")).unwrap(),
        "file again\n"
    );
    let _ = file_commit;
}

#[test]
fn fast_forward_pull_switches_file_to_directory_and_back() {
    let source = repo();
    let bare = tempfile::tempdir().unwrap();
    git(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
    git(
        source.path(),
        &["remote", "add", "origin", bare.path().to_str().unwrap()],
    );
    git(source.path(), &["push", "-q", "-u", "origin", "main"]);

    let work_dir = tempfile::tempdir().unwrap();
    let work = work_dir.path().join("work");
    let clone = Command::new("git")
        .args([
            "clone",
            "-q",
            bare.path().to_str().unwrap(),
            work.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        clone.status.success(),
        "{}",
        String::from_utf8_lossy(&clone.stderr)
    );

    // file → directory upstream.
    std::fs::write(source.path().join("foo"), "file\n").unwrap();
    commit_all(source.path(), "add foo file");
    git(source.path(), &["push", "-q", "origin", "main"]);
    lazecode_git::pull(&work, lazecode_git::PullMode::FastForwardOnly).unwrap();
    assert!(work.join("foo").is_file());

    git(source.path(), &["rm", "-q", "foo"]);
    std::fs::create_dir(source.path().join("foo")).unwrap();
    std::fs::write(source.path().join("foo/bar"), "inside\n").unwrap();
    commit_all(source.path(), "foo becomes directory");
    git(source.path(), &["push", "-q", "origin", "main"]);
    lazecode_git::pull(&work, lazecode_git::PullMode::FastForwardOnly).unwrap();
    assert!(work.join("foo").is_dir());
    assert_eq!(
        std::fs::read_to_string(work.join("foo/bar")).unwrap(),
        "inside\n"
    );

    // directory → file upstream.
    git(source.path(), &["rm", "-q", "-r", "foo"]);
    std::fs::write(source.path().join("foo"), "file again\n").unwrap();
    commit_all(source.path(), "directory becomes file");
    git(source.path(), &["push", "-q", "origin", "main"]);
    lazecode_git::pull(&work, lazecode_git::PullMode::FastForwardOnly).unwrap();
    assert!(work.join("foo").is_file());
    assert_eq!(
        std::fs::read_to_string(work.join("foo")).unwrap(),
        "file again\n"
    );
}

#[test]
fn apply_patch_switches_tracked_file_to_directory() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("foo"), "file\n").unwrap();
    commit_all(root, "foo file");
    // Build the worktree directory state without touching HEAD, then let the
    // shelf patch representation carry the transition back in.
    git(root, &["rm", "-q", "foo"]);
    std::fs::create_dir(root.join("foo")).unwrap();
    std::fs::write(root.join("foo/bar"), "inside\n").unwrap();
    let patch = diff_patch_paths(root, &["foo".to_string(), "foo/bar".to_string()]).unwrap();
    git(root, &["reset", "-q", "--hard"]);
    assert!(root.join("foo").is_file());

    apply_patch(root, &patch, false, false).unwrap();
    assert!(root.join("foo").is_dir());
    assert_eq!(
        std::fs::read_to_string(root.join("foo/bar")).unwrap(),
        "inside\n"
    );
}

// ---------------- finding 2: index-only divergence ----------------

#[test]
fn snapshot_clean_but_index_only_change_blocks_checkout() {
    let dir = repo();
    let root = dir.path();
    git(root, &["branch", "other"]);
    std::fs::write(root.join("a.txt"), "staged\n").unwrap();
    git(root, &["add", "a.txt"]);
    // Restore the worktree content to HEAD without touching the index.
    std::fs::write(root.join("a.txt"), "one\n").unwrap();

    let snapshot = snapshot(root).unwrap();
    assert!(
        snapshot.changes.is_empty(),
        "net worktree diff must be clean: {:?}",
        snapshot.changes
    );
    assert!(snapshot.has_tracked_changes(), "index-only change is dirty");

    let error = checkout_branch(root, "other").unwrap_err().to_string();
    assert!(error.contains("staged or unstaged"), "{error}");
    assert_eq!(git(root, &["show", ":a.txt"]), "staged");
}

// ---------------- finding 3: in-progress operations ----------------

#[test]
fn second_merge_refuses_without_rewriting_index_or_merge_head() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("a.txt"), "base\n").unwrap();
    commit_all(root, "base");
    git(root, &["checkout", "-qb", "feature"]);
    std::fs::write(root.join("a.txt"), "feature\n").unwrap();
    commit_all(root, "feature");
    git(root, &["checkout", "-q", "main"]);
    std::fs::write(root.join("a.txt"), "main\n").unwrap();
    commit_all(root, "main");

    lazecode_git::merge(root, "feature").unwrap_err();
    assert!(root.join(".git/MERGE_HEAD").exists());
    let index_before = std::fs::read(root.join(".git/index")).unwrap();
    let merge_head_before = std::fs::read(root.join(".git/MERGE_HEAD")).unwrap();

    let error = lazecode_git::merge(root, "feature")
        .unwrap_err()
        .to_string();
    assert!(error.contains("already in progress"), "{error}");
    assert_eq!(
        std::fs::read(root.join(".git/index")).unwrap(),
        index_before
    );
    assert_eq!(
        std::fs::read(root.join(".git/MERGE_HEAD")).unwrap(),
        merge_head_before
    );

    let rebase_error = lazecode_git::rebase(root, "feature")
        .unwrap_err()
        .to_string();
    assert!(rebase_error.contains("in progress"), "{rebase_error}");
}

// ---------------- finding 4: stash index reinstatement ----------------

#[test]
fn stash_apply_reinstates_index_only_change() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("a.txt"), "staged\n").unwrap();
    git(root, &["add", "a.txt"]);
    // The worktree matches HEAD again; only the index carries the change.
    std::fs::write(root.join("a.txt"), "one\n").unwrap();

    stash_push(root, Some("index only"), false, false).unwrap();
    assert_eq!(stash_list(root).unwrap().len(), 1);

    stash_apply_with(
        root,
        "stash@{0}",
        &StashApplyOptions {
            paths: None,
            reinstate_index: true,
        },
    )
    .unwrap();

    assert_eq!(git(root, &["diff", "--cached", "--name-only"]), "a.txt");
    let staged = git(root, &["show", ":a.txt"]);
    assert_eq!(staged, "staged");
    assert!(snapshot(root).unwrap().has_tracked_changes());
    stash_drop(root, "stash@{0}").unwrap();
}

#[test]
fn stash_pop_still_applies_and_drops() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    stash_push(root, Some("work"), false, false).unwrap();
    lazecode_git::stash_pop(root, "stash@{0}").unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );
    assert!(stash_list(root).unwrap().is_empty());
}

// ---------------- findings 5 & 6: shelf path quoting ----------------

#[test]
fn shelf_round_trips_backslash_unicode_and_tab_paths() {
    let dir = repo();
    let root = dir.path();
    let names = ["a\\b.txt", "héllo.txt", "foo\tbar.txt", "a b.txt"];
    for name in names {
        std::fs::write(root.join(name), "before\n").unwrap();
    }
    commit_all(root, "add special paths");
    for name in names {
        std::fs::write(root.join(name), "after\n").unwrap();
    }

    shelf_save(root, "special").unwrap();
    let mut files = shelf_files(root, "special").unwrap();
    files.sort();
    let mut expected: Vec<String> = names.iter().map(|name| name.to_string()).collect();
    expected.sort();
    assert_eq!(files, expected);
    for name in names {
        assert_eq!(
            std::fs::read_to_string(root.join(name)).unwrap(),
            "before\n",
            "{name:?} was retracted"
        );
    }

    shelf_restore(root, "special", false).unwrap();
    for name in names {
        assert_eq!(
            std::fs::read_to_string(root.join(name)).unwrap(),
            "after\n",
            "{name:?} was restored"
        );
    }
}

#[test]
fn imported_git_patch_round_trips_special_paths() {
    let dir = repo();
    let root = dir.path();
    let names = ["héllo.txt", "foo\tbar.txt", "a b.txt"];
    for name in names {
        std::fs::write(root.join(name), "before\n").unwrap();
    }
    commit_all(root, "add special paths");
    for name in names {
        std::fs::write(root.join(name), "after\n").unwrap();
    }
    let patch = git(root, &["diff", "--no-color"]);
    let patch_file = root.join("import.patch");
    std::fs::write(&patch_file, format!("{patch}\n")).unwrap();
    git(root, &["checkout", "-q", "--", "."]);

    shelf_import_patch(root, &patch_file, Some("imported")).unwrap();
    shelf_restore(root, "imported", false).unwrap();
    for name in names {
        assert_eq!(std::fs::read_to_string(root.join(name)).unwrap(), "after\n");
    }
}

// ---------------- finding 7: rename migrates branch config ----------------

#[test]
fn rename_branch_moves_upstream_configuration() {
    let dir = repo();
    let root = dir.path();
    git(
        root,
        &["remote", "add", "up", "https://example.invalid/repo.git"],
    );
    git(root, &["config", "branch.main.remote", "up"]);
    git(root, &["config", "branch.main.merge", "refs/heads/main"]);
    git(root, &["config", "branch.main.rebase", "true"]);

    rename_branch(root, "main", "trunk").unwrap();
    assert_eq!(git(root, &["config", "--get", "branch.trunk.remote"]), "up");
    assert_eq!(
        git(root, &["config", "--get", "branch.trunk.merge"]),
        "refs/heads/main"
    );
    assert_eq!(
        git(root, &["config", "--get", "branch.trunk.rebase"]),
        "true"
    );
    let old = git_raw(root, &["config", "--get", "branch.main.remote"]);
    assert!(!old.status.success(), "old branch section must be gone");
}

// ---------------- finding 8: configured upstream in branches() ----------------

#[test]
fn branches_resolves_configured_upstream_not_origin() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("b.txt"), "two\n").unwrap();
    commit_all(root, "second");
    let head = git(root, &["rev-parse", "HEAD"]);
    let parent = git(root, &["rev-parse", "HEAD~1"]);
    git(
        root,
        &["remote", "add", "up", "https://example.invalid/repo.git"],
    );
    git(root, &["update-ref", "refs/remotes/up/main", &parent]);
    git(root, &["config", "branch.main.remote", "up"]);
    git(root, &["config", "branch.main.merge", "refs/heads/main"]);

    let listed = branches(root).unwrap();
    let main = listed
        .iter()
        .find(|branch| branch.name == "main" && !branch.remote)
        .unwrap();
    assert_eq!(main.tracking.as_deref(), Some("up/main"));
    assert_eq!(main.ahead, 1);
    assert_eq!(main.behind, 0);

    // No configured upstream: an origin ref alone must not be guessed.
    git(root, &["config", "--unset", "branch.main.remote"]);
    git(root, &["config", "--unset", "branch.main.merge"]);
    git(root, &["update-ref", "refs/remotes/origin/main", &head]);
    let listed = branches(root).unwrap();
    let main = listed
        .iter()
        .find(|branch| branch.name == "main" && !branch.remote)
        .unwrap();
    assert_eq!(main.tracking, None);
}

// ---------------- finding 9: checkout lock ----------------

#[test]
fn checkout_refuses_while_index_lock_is_held() {
    let dir = repo();
    let root = dir.path();
    git(root, &["branch", "other"]);
    let lock = root.join(".git/index.lock");
    std::fs::write(&lock, "held\n").unwrap();
    let error = checkout_branch(root, "other").unwrap_err().to_string();
    assert!(
        error.contains("index") || error.contains("lock") || error.contains("exists"),
        "{error}"
    );
    assert_eq!(git(root, &["branch", "--show-current"]), "main");
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "one\n"
    );
    std::fs::remove_file(&lock).unwrap();
    checkout_branch(root, "other").unwrap();
    assert_eq!(git(root, &["branch", "--show-current"]), "other");
}

// ---------------- finding 10: remote checkout with broken config ----------------

#[test]
fn remote_checkout_survives_unwritable_config() {
    let dir = repo();
    let root = dir.path();
    let head = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", "refs/remotes/origin/feature", &head]);
    let config = root.join(".git/config");
    let saved = root.join(".git/config.saved");
    std::fs::rename(&config, &saved).unwrap();
    std::fs::create_dir(&config).unwrap();

    let result = checkout_branch(root, "origin/feature");
    // Clean up before asserting so a panic does not leave a broken repo.
    std::fs::remove_dir(&config).unwrap();
    std::fs::rename(&saved, &config).unwrap();
    result.unwrap();

    assert_eq!(
        std::fs::read_to_string(root.join(".git/HEAD"))
            .unwrap()
            .trim(),
        "ref: refs/heads/feature"
    );
    assert_eq!(git(root, &["branch", "--show-current"]), "feature");
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "one\n"
    );
}

// ---------------- finding 11: stash drop ordering ----------------

#[test]
fn stash_drop_middle_entry_stays_consistent() {
    let dir = repo();
    let root = dir.path();
    for (content, message) in [
        ("two\n", "first"),
        ("three\n", "second"),
        ("four\n", "third"),
    ] {
        std::fs::write(root.join("a.txt"), content).unwrap();
        stash_push(root, Some(message), false, false).unwrap();
    }
    assert_eq!(stash_list(root).unwrap().len(), 3);
    stash_drop(root, "stash@{1}").unwrap();
    let subjects: Vec<String> = stash_list(root)
        .unwrap()
        .iter()
        .map(|entry| entry.message())
        .collect();
    assert_eq!(subjects, vec!["third".to_string(), "first".to_string()]);
    assert_eq!(git(root, &["rev-parse", "refs/stash"]).len(), 40);
}

#[test]
fn stash_drop_lock_failure_leaves_ref_and_reflog_untouched() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("a.txt"), "two\n").unwrap();
    stash_push(root, Some("first"), false, false).unwrap();
    std::fs::write(root.join("a.txt"), "three\n").unwrap();
    stash_push(root, Some("second"), false, false).unwrap();

    let before_ref = git(root, &["rev-parse", "refs/stash"]);
    let log_path = root.join(".git/logs/refs/stash");
    let before_log = std::fs::read_to_string(&log_path).unwrap();
    std::fs::write(root.join(".git/logs/refs/stash.lock"), "held\n").unwrap();
    assert!(stash_drop(root, "stash@{1}").is_err());
    std::fs::remove_file(root.join(".git/logs/refs/stash.lock")).unwrap();
    assert_eq!(git(root, &["rev-parse", "refs/stash"]), before_ref);
    assert_eq!(std::fs::read_to_string(&log_path).unwrap(), before_log);
}
