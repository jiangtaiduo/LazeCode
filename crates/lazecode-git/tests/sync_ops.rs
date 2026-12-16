use lazecode_git::{
    clone, delete_remote_branch, fetch_all, pending_commits, pending_count, pull, pull_branch,
    push, push_tag, remote_add, remote_list, remote_remove, remote_rename, remote_set_url,
    update_branch, PullMode,
};
use std::path::Path;
use std::process::Command;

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

#[test]
fn remote_list_add_rename_seturl_remove_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "T"]);
    git(root, &["config", "user.email", "t@e"]);
    std::fs::write(root.join("f.txt"), "x\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "one"]);

    // add
    remote_add(root, "origin", "https://example.com/repo.git").unwrap();
    let remotes = remote_list(root).unwrap();
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].name, "origin");
    assert_eq!(remotes[0].url, "https://example.com/repo.git");

    // set-url + rename
    remote_set_url(root, "origin", "https://example.com/other.git").unwrap();
    remote_rename(root, "origin", "upstream").unwrap();
    let remotes = remote_list(root).unwrap();
    assert_eq!(remotes[0].name, "upstream");
    assert_eq!(remotes[0].url, "https://example.com/other.git");

    // remove
    remote_remove(root, "upstream").unwrap();
    assert!(remote_list(root).unwrap().is_empty());
}

#[test]
fn remote_list_picks_first_fetch_url_and_applies_instead_of() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "T"]);
    git(root, &["config", "user.email", "t@e"]);
    remote_add(root, "origin", "gh:org/first.git").unwrap();
    git(
        root,
        &["config", "--add", "remote.origin.url", "gh:org/second.git"],
    );
    git(
        root,
        &["config", "url.https://github.com/.insteadOf", "gh:"],
    );

    let remotes = remote_list(root).unwrap();
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].name, "origin");
    assert_eq!(remotes[0].url, "https://github.com/org/first.git");
}

#[test]
fn push_fetch_pull_against_local_bare_remote() {
    // up-stream bare repo
    let upstream = tempfile::tempdir().unwrap();
    let upstream_path = upstream.path().join("origin.git");
    git(
        upstream.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            upstream_path.to_str().unwrap(),
        ],
    );

    // work repo 1 (clone doesn't matter here; init then push -u)
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "T"]);
    git(root, &["config", "user.email", "t@e"]);
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "one"]);
    remote_add(root, "origin", upstream_path.to_str().unwrap()).unwrap();

    // Push with --set-upstream (this creates remote HEAD ref to main).
    push(root, "origin", "main", true, false).unwrap();

    // Pull on a second clone of the same remote
    let second = tempfile::tempdir().unwrap();
    let second_path = second.path().join("work");
    clone(upstream_path.to_str().unwrap(), &second_path).unwrap();
    assert_eq!(
        std::fs::read_to_string(second_path.join("a.txt")).unwrap(),
        "one\n"
    );

    // Commit again on the first repo; push; second pull fast-forwards.
    std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    git(root, &["commit", "-qam", "two"]);
    push(root, "origin", "main", false, false).unwrap();
    pull(&second_path, PullMode::FastForwardOnly).unwrap();
    assert_eq!(
        std::fs::read_to_string(second_path.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );

    // pending count on the second clone is 0 after pull.
    assert_eq!(pending_count(&second_path, "main").unwrap(), 0);
    // pending count on the first clone is 0 after push.
    assert_eq!(pending_count(root, "main").unwrap(), 0);

    // fetch --prune is a no-op against a healthy remote.
    fetch_all(&second_path).unwrap();
}

#[test]
fn failed_clone_removes_the_partial_destination() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("clone");
    let err = clone("file:///definitely-missing-lazecode-repo", &dest).unwrap_err();
    assert!(!err.to_string().is_empty());
    assert!(
        !dest.exists(),
        "a failed clone must not leave a partial destination directory"
    );
}

#[test]
fn failed_clone_preserves_preexisting_empty_directory_and_idle_cancel_does_not_poison() {
    let dir = tempfile::tempdir().unwrap();
    let existing_empty = dir.path().join("preexisting");
    std::fs::create_dir(&existing_empty).unwrap();
    let _ = clone("file:///definitely-missing-lazecode-repo", &existing_empty).unwrap_err();
    assert!(
        existing_empty.is_dir(),
        "a failed clone must keep a pre-existing empty directory intact"
    );
    assert!(
        std::fs::read_dir(&existing_empty).unwrap().next().is_none(),
        "pre-existing directory must be restored to empty after failed clone"
    );

    #[cfg(unix)]
    {
        let dangling = dir.path().join("dangling");
        std::os::unix::fs::symlink(dir.path().join("missing-target"), &dangling).unwrap();
        let err = clone("file:///definitely-missing-lazecode-repo", &dangling).unwrap_err();
        assert!(!err.to_string().is_empty());
        assert!(
            std::fs::symlink_metadata(&dangling).is_ok_and(|meta| meta.file_type().is_symlink()),
            "existing symlink destination must be rejected, not deleted"
        );
    }

    // Cancelling an idle per-request token must not poison a subsequent real
    // clone; avoid the process-global cancel_clone here so parallel tests that
    // are cloning cannot be cancelled by this test.
    let idle = lazecode_git::CloneCancellation::new();
    idle.cancel();
    assert!(idle.is_cancelled());
    drop(idle);
    let upstream = tempfile::tempdir().unwrap();
    let upstream_path = upstream.path().join("origin.git");
    git(
        upstream.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            upstream_path.to_str().unwrap(),
        ],
    );
    let url = format!("file://{}", upstream_path.display());
    let cloned = dir.path().join("fresh");
    clone(&url, &cloned).expect("subsequent clone must not be poisoned by earlier cancel");
    assert!(cloned.join(".git").is_dir());
}

#[test]
fn fetch_prunes_stale_remote_tracking_refs() {
    let upstream = tempfile::tempdir().unwrap();
    let upstream_path = upstream.path().join("origin.git");
    git(
        upstream.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            upstream_path.to_str().unwrap(),
        ],
    );
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "T"]);
    git(root, &["config", "user.email", "t@e"]);
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "one"]);
    remote_add(root, "origin", upstream_path.to_str().unwrap()).unwrap();
    push(root, "origin", "main", true, false).unwrap();

    let second = tempfile::tempdir().unwrap();
    let second_path = second.path().join("work");
    clone(upstream_path.to_str().unwrap(), &second_path).unwrap();
    let head = git(&second_path, &["rev-parse", "HEAD"]);
    git(
        &second_path,
        &["update-ref", "refs/remotes/origin/gone", &head],
    );
    fetch_all(&second_path).unwrap();
    let refs = git(&second_path, &["for-each-ref", "refs/remotes/origin"]);
    assert!(!refs.contains("origin/gone"), "{refs}");
    assert!(refs.contains("origin/main"), "{refs}");
}

#[test]
fn push_rejects_non_fast_forward_and_force_overwrites() {
    let upstream = tempfile::tempdir().unwrap();
    let upstream_path = upstream.path().join("origin.git");
    git(
        upstream.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            upstream_path.to_str().unwrap(),
        ],
    );
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "T"]);
    git(root, &["config", "user.email", "t@e"]);
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "one"]);
    remote_add(root, "origin", upstream_path.to_str().unwrap()).unwrap();
    push(root, "origin", "main", true, false).unwrap();
    assert_eq!(git(root, &["config", "branch.main.remote"]), "origin");
    assert_eq!(
        git(root, &["config", "branch.main.merge"]),
        "refs/heads/main"
    );

    std::fs::write(root.join("a.txt"), "two\n").unwrap();
    git(root, &["commit", "-qam", "two"]);
    push(root, "origin", "main", false, false).unwrap();
    git(root, &["commit", "--amend", "-qm", "two rewritten"]);
    let error = push(root, "origin", "main", false, false).unwrap_err();
    assert!(error.to_string().contains("fast-forward"), "{error}");
    push(root, "origin", "main", false, true).unwrap();
    assert_eq!(
        git(&upstream_path, &["rev-parse", "main"]),
        git(root, &["rev-parse", "HEAD"])
    );
}

#[test]
fn remote_branch_delete_and_tag_push_against_bare_remote() {
    let upstream = tempfile::tempdir().unwrap();
    let upstream_path = upstream.path().join("origin.git");
    git(
        upstream.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            upstream_path.to_str().unwrap(),
        ],
    );
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "T"]);
    git(root, &["config", "user.email", "t@e"]);
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "one"]);
    remote_add(root, "origin", upstream_path.to_str().unwrap()).unwrap();
    push(root, "origin", "main", true, false).unwrap();

    git(root, &["branch", "docs-only"]);
    push(root, "origin", "docs-only", false, false).unwrap();
    fetch_all(root).unwrap();
    delete_remote_branch(root, "origin/docs-only").unwrap();
    let heads = git(root, &["ls-remote", "--heads", "origin"]);
    assert!(!heads.contains("docs-only"), "{heads}");
    assert!(!git(root, &["for-each-ref", "refs/remotes/origin/docs-only"]).contains("docs-only"));

    git(root, &["tag", "v9.9.9"]);
    push_tag(root, "origin", "v9.9.9").unwrap();
    let tags = git(root, &["ls-remote", "--tags", "origin"]);
    assert!(tags.contains("refs/tags/v9.9.9"), "{tags}");
}

#[test]
fn pending_commits_are_limited_to_upstream_range() {
    let upstream = tempfile::tempdir().unwrap();
    let upstream_path = upstream.path().join("origin.git");
    git(
        upstream.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            upstream_path.to_str().unwrap(),
        ],
    );
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "T"]);
    git(root, &["config", "user.email", "t@e"]);
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "one"]);
    remote_add(root, "origin", upstream_path.to_str().unwrap()).unwrap();
    push(root, "origin", "main", true, false).unwrap();

    std::fs::write(root.join("b.txt"), "two\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "two"]);
    let pending = pending_commits(root, Some("origin/main"), "main", 20).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].message, "two");
    push(root, "origin", "main", false, false).unwrap();
    assert!(pending_commits(root, Some("origin/main"), "main", 20)
        .unwrap()
        .is_empty());
}

#[test]
fn push_rejects_option_like_remote_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "T"]);
    git(root, &["config", "user.email", "t@e"]);
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "init"]);

    for remote in [
        "--upload-pack=touch /tmp/pwned",
        "-origin",
        "",
        "origin main",
        "../escape",
    ] {
        let error = push(root, remote, "main", false, false)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("remote name") || error.contains("invalid remote name"),
            "{error}"
        );
    }
}

#[test]
fn pull_branch_rebase_and_merge_work_without_upstream_configured() {
    let bare = tempfile::tempdir().unwrap();
    let bare_path = bare.path().join("upstream.git");
    // The bare remote's HEAD must name the branch the tests push, whatever
    // `init.defaultBranch` the host git ships with.
    git(
        bare.path(),
        &["init", "--bare", "-b", "main", bare_path.to_str().unwrap()],
    );

    let seed = tempfile::tempdir().unwrap();
    let seed_root = seed.path();
    git(seed_root, &["init", "-q", "-b", "main"]);
    git(seed_root, &["config", "user.name", "T"]);
    git(seed_root, &["config", "user.email", "t@e"]);
    std::fs::write(seed_root.join("base.txt"), "base\n").unwrap();
    git(seed_root, &["add", "."]);
    git(seed_root, &["commit", "-q", "-m", "base"]);
    remote_add(seed_root, "origin", bare_path.to_str().unwrap()).unwrap();
    push(seed_root, "origin", "main", true, false).unwrap();

    git(seed_root, &["checkout", "-q", "-b", "docs-only"]);
    std::fs::write(seed_root.join("docs.txt"), "docs v1\n").unwrap();
    git(seed_root, &["add", "."]);
    git(seed_root, &["commit", "-q", "-m", "docs v1"]);
    push(seed_root, "origin", "docs-only", true, false).unwrap();

    let work = tempfile::tempdir().unwrap();
    let local_root = work.path().join("local");
    clone(bare_path.to_str().unwrap(), &local_root).unwrap();
    git(&local_root, &["config", "user.name", "L"]);
    git(&local_root, &["config", "user.email", "l@e"]);
    git(&local_root, &["checkout", "-q", "-b", "pick-test"]);
    std::fs::write(local_root.join("local.txt"), "local\n").unwrap();
    git(&local_root, &["add", "."]);
    git(&local_root, &["commit", "-q", "-m", "local commit"]);

    pull_branch(&local_root, "origin/docs-only", PullMode::Merge).unwrap();
    assert_eq!(
        std::fs::read_to_string(local_root.join("docs.txt")).unwrap(),
        "docs v1\n"
    );
    assert_eq!(
        std::fs::read_to_string(local_root.join("local.txt")).unwrap(),
        "local\n"
    );

    std::fs::write(seed_root.join("docs2.txt"), "docs v2\n").unwrap();
    git(seed_root, &["add", "."]);
    git(seed_root, &["commit", "-q", "-m", "docs v2"]);
    push(seed_root, "origin", "docs-only", false, false).unwrap();

    pull_branch(&local_root, "origin/docs-only", PullMode::Rebase).unwrap();
    assert_eq!(
        std::fs::read_to_string(local_root.join("docs2.txt")).unwrap(),
        "docs v2\n"
    );
    assert_eq!(
        std::fs::read_to_string(local_root.join("local.txt")).unwrap(),
        "local\n"
    );
}

#[test]
fn update_branch_fast_forwards_non_current_and_blocks_linked_worktree() {
    let bare = tempfile::tempdir().unwrap();
    let bare_path = bare.path().join("upstream.git");
    // The bare remote's HEAD must name the branch the tests push, whatever
    // `init.defaultBranch` the host git ships with.
    git(
        bare.path(),
        &["init", "--bare", "-b", "main", bare_path.to_str().unwrap()],
    );

    let seed = tempfile::tempdir().unwrap();
    let seed_root = seed.path();
    git(seed_root, &["init", "-q", "-b", "main"]);
    git(seed_root, &["config", "user.name", "T"]);
    git(seed_root, &["config", "user.email", "t@e"]);
    std::fs::write(seed_root.join("a.txt"), "one\n").unwrap();
    git(seed_root, &["add", "."]);
    git(seed_root, &["commit", "-q", "-m", "one"]);
    remote_add(seed_root, "origin", bare_path.to_str().unwrap()).unwrap();
    push(seed_root, "origin", "main", true, false).unwrap();

    git(seed_root, &["checkout", "-q", "-b", "feature/wt"]);
    std::fs::write(seed_root.join("wt.txt"), "wt1\n").unwrap();
    git(seed_root, &["add", "."]);
    git(seed_root, &["commit", "-q", "-m", "wt1"]);
    push(seed_root, "origin", "feature/wt", true, false).unwrap();

    let work = tempfile::tempdir().unwrap();
    let local_root = work.path().join("local");
    clone(bare_path.to_str().unwrap(), &local_root).unwrap();
    git(&local_root, &["config", "user.name", "L"]);
    git(&local_root, &["config", "user.email", "l@e"]);
    git(
        &local_root,
        &[
            "checkout",
            "-q",
            "-b",
            "feature/wt",
            "--track",
            "origin/feature/wt",
        ],
    );
    git(&local_root, &["checkout", "-q", "-b", "pick-test"]);
    let wt_dir = local_root.join(".worktrees").join("wt");
    git(
        &local_root,
        &["worktree", "add", wt_dir.to_str().unwrap(), "feature/wt"],
    );

    git(seed_root, &["checkout", "-q", "main"]);
    std::fs::write(seed_root.join("b.txt"), "two\n").unwrap();
    git(seed_root, &["add", "."]);
    git(seed_root, &["commit", "-q", "-m", "two"]);
    push(seed_root, "origin", "main", false, false).unwrap();

    git(seed_root, &["checkout", "-q", "feature/wt"]);
    std::fs::write(seed_root.join("wt2.txt"), "wt2\n").unwrap();
    git(seed_root, &["add", "."]);
    git(seed_root, &["commit", "-q", "-m", "wt2"]);
    push(seed_root, "origin", "feature/wt", false, false).unwrap();

    update_branch(&local_root, "main").unwrap();
    assert_eq!(
        git(&local_root, &["rev-parse", "main"]),
        git(&local_root, &["rev-parse", "origin/main"])
    );

    let wt_err = update_branch(&local_root, "feature/wt")
        .unwrap_err()
        .to_string();
    assert!(wt_err.contains("worktree"), "{wt_err}");
    assert_ne!(
        git(&local_root, &["rev-parse", "feature/wt"]),
        git(&local_root, &["rev-parse", "origin/feature/wt"])
    );
}

#[test]
fn delete_remote_branch_handles_slash_branch_name() {
    let bare = tempfile::tempdir().unwrap();
    let bare_path = bare.path().join("upstream.git");
    // The bare remote's HEAD must name the branch the tests push, whatever
    // `init.defaultBranch` the host git ships with.
    git(
        bare.path(),
        &["init", "--bare", "-b", "main", bare_path.to_str().unwrap()],
    );

    let seed = tempfile::tempdir().unwrap();
    let seed_root = seed.path();
    git(seed_root, &["init", "-q", "-b", "main"]);
    git(seed_root, &["config", "user.name", "T"]);
    git(seed_root, &["config", "user.email", "t@e"]);
    std::fs::write(seed_root.join("a.txt"), "one\n").unwrap();
    git(seed_root, &["add", "."]);
    git(seed_root, &["commit", "-q", "-m", "one"]);
    remote_add(seed_root, "origin", bare_path.to_str().unwrap()).unwrap();
    push(seed_root, "origin", "main", true, false).unwrap();
    git(seed_root, &["checkout", "-q", "-b", "feature/login"]);
    std::fs::write(seed_root.join("login.txt"), "login\n").unwrap();
    git(seed_root, &["add", "."]);
    git(seed_root, &["commit", "-q", "-m", "login"]);
    push(seed_root, "origin", "feature/login", true, false).unwrap();

    let work = tempfile::tempdir().unwrap();
    let local_root = work.path().join("local");
    clone(bare_path.to_str().unwrap(), &local_root).unwrap();
    delete_remote_branch(&local_root, "origin/feature/login").unwrap();

    let remote_heads = git(&local_root, &["ls-remote", "--heads", "origin"]);
    assert!(!remote_heads.contains("feature/login"), "{remote_heads}");
}
