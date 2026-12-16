use lazecode_git::apply_patch;
use std::process::Command;

fn git(dir: &std::path::Path, args: &[&str]) -> String {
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

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Tester"]);
    git(dir.path(), &["config", "user.email", "tester@example.com"]);
    std::fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    dir
}

#[test]
fn apply_patch_round_trip_worktree_and_index() {
    let dir = repo();
    let root = dir.path();
    let patch = "--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n";

    // Worktree apply.
    apply_patch(root, patch, false, false).unwrap();
    let worktree = std::fs::read_to_string(root.join("a.txt")).unwrap();
    assert!(worktree.contains("TWO"));

    // Reverse apply rolls it back.
    apply_patch(root, patch, false, true).unwrap();
    let rolled = std::fs::read_to_string(root.join("a.txt")).unwrap();
    assert!(rolled.contains("two") && !rolled.contains("TWO"));

    // Index-only (cached) apply leaves the worktree alone.
    apply_patch(root, patch, true, false).unwrap();
    assert!(std::fs::read_to_string(root.join("a.txt"))
        .unwrap()
        .contains("two"));
    let staged = git(root, &["diff", "--cached"]);
    assert!(staged.contains("TWO"), "{staged}");
}

#[test]
fn apply_patch_rejects_broken_and_empty() {
    let dir = repo();
    apply_patch(dir.path(), "", false, false).unwrap_err();
    let broken = "--- a/a.txt\n+++ b/a.txt\n@@ -999,1 +1,1 @@\n x\n+y\n";
    let err = apply_patch(dir.path(), broken, false, false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("does not apply"), "{err}");
}

#[test]
fn generated_patch_reverts_a_no_newline_file() {
    let dir = repo();
    let path = dir.path().join("testbb.txt");
    std::fs::write(&path, b"123123").unwrap();
    let patch = lazecode_text::unified_patch("testbb.txt", &lazecode_text::diff_text("", "123123"));
    apply_patch(dir.path(), &patch, false, true).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"");
}

#[test]
fn crlf_patch_body_applies_without_carriage_returns() {
    let dir = repo();
    let patch = "diff --git a/a.txt b/a.txt\r\n--- a/a.txt\r\n+++ b/a.txt\r\n@@ -1,3 +1,3 @@\r\n one\r\n-two\r\n+TWO\r\n three\r\n";
    apply_patch(dir.path(), patch, false, false).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "one\nTWO\nthree\n"
    );
}

#[test]
fn hunk_context_outside_search_window_is_rejected() {
    let dir = repo();
    let mut content = String::new();
    for line in 1..=200 {
        if line == 150 {
            content.push_str("unique-target\n");
        } else {
            content.push_str(&format!("line-{line}\n"));
        }
    }
    std::fs::write(dir.path().join("a.txt"), &content).unwrap();
    // The patch claims line 100, but its only match is 50 lines further down.
    let patch = "--- a/a.txt\n+++ b/a.txt\n@@ -100,1 +100,1 @@\n unique-target\n+WRONG\n";
    let error = apply_patch(dir.path(), patch, false, false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("does not apply"), "{error}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        content
    );
}

#[cfg(unix)]
#[test]
fn apply_patch_refuses_symlink_ancestor_even_when_deleted_by_same_patch() {
    let dir = repo();
    let root = dir.path();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "top secret\n").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
    git(root, &["add", "link"]);
    git(root, &["commit", "-q", "-m", "add symlink"]);

    let target = outside.path().to_string_lossy().to_string();
    let patch = format!(
        "diff --git a/link b/link\n\
         deleted file mode 120000\n\
         --- a/link\n\
         +++ /dev/null\n\
         @@ -1 +0,0 @@\n\
         -{target}\n\
         \\ No newline at end of file\n\
         diff --git a/link/pwn.txt b/link/pwn.txt\n\
         new file mode 100644\n\
         --- /dev/null\n\
         +++ b/link/pwn.txt\n\
         @@ -0,0 +1 @@\n\
         +owned\n"
    );
    let err = apply_patch(root, &patch, false, false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("symlink"), "{err}");
    assert!(!outside.path().join("pwn.txt").exists());
}

#[test]
fn apply_patch_switches_deleted_file_to_nested_directory() {
    let dir = repo();
    let root = dir.path();
    std::fs::write(root.join("foo"), "old\n").unwrap();
    git(root, &["add", "foo"]);
    git(root, &["commit", "-q", "-m", "add file foo"]);

    let patch = "diff --git a/foo b/foo\n\
                 deleted file mode 100644\n\
                 --- a/foo\n\
                 +++ /dev/null\n\
                 @@ -1 +0,0 @@\n\
                 -old\n\
                 diff --git a/foo/sub/bar.txt b/foo/sub/bar.txt\n\
                 new file mode 100644\n\
                 --- /dev/null\n\
                 +++ b/foo/sub/bar.txt\n\
                 @@ -0,0 +1 @@\n\
                 +nested\n";
    apply_patch(root, patch, false, false).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("foo/sub/bar.txt")).unwrap(),
        "nested\n"
    );
}
