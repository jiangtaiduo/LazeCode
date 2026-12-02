use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn init() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Tester"]);
    git(dir.path(), &["config", "user.email", "tester@example.com"]);
    dir
}

#[test]
fn eol_attributes_keep_status_clean_and_store_lf() {
    let dir = init();
    std::fs::write(dir.path().join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
    std::fs::write(dir.path().join("a.txt"), "one\r\ntwo\r\n").unwrap();
    lazecode_git::stage(dir.path(), &[".gitattributes".into(), "a.txt".into()]).unwrap();
    lazecode_git::commit(dir.path(), "crlf", false).unwrap();

    let blob = git(dir.path(), &["cat-file", "-p", "HEAD:a.txt"]);
    assert_eq!(blob, "one\ntwo");
    let snap = lazecode_git::snapshot(dir.path()).unwrap();
    assert!(
        snap.changes.is_empty(),
        "CRLF worktree must be clean: {:?}",
        snap.changes
    );
}

#[test]
fn checked_commit_applies_clean_filters() {
    let dir = init();
    std::fs::write(dir.path().join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
    std::fs::write(dir.path().join("a.txt"), "one\r\n").unwrap();
    lazecode_git::stage(dir.path(), &[".gitattributes".into(), "a.txt".into()]).unwrap();
    lazecode_git::commit(dir.path(), "base", false).unwrap();

    std::fs::write(dir.path().join("a.txt"), "one\r\ntwo\r\n").unwrap();
    lazecode_git::commit_checked(dir.path(), &["a.txt".into()], &[], "update", false).unwrap();
    let blob = git(dir.path(), &["cat-file", "-p", "HEAD:a.txt"]);
    assert_eq!(blob, "one\ntwo");
}

#[test]
fn lfs_filter_stores_pointer_and_smudges_object() {
    let dir = init();
    std::fs::write(
        dir.path().join(".gitattributes"),
        "*.bin filter=lfs diff=lfs merge=lfs -text\n",
    )
    .unwrap();
    let content = b"\x00binary\xffpayload".to_vec();
    std::fs::write(dir.path().join("data.bin"), &content).unwrap();
    lazecode_git::stage(dir.path(), &[".gitattributes".into(), "data.bin".into()]).unwrap();
    lazecode_git::commit(dir.path(), "lfs", false).unwrap();

    let pointer = git(dir.path(), &["cat-file", "-p", "HEAD:data.bin"]);
    assert!(pointer.contains("version https://git-lfs.github.com/spec/v1"));
    assert!(pointer.contains(&format!("size {}", content.len())));
    assert!(
        dir.path().join(".git/lfs/objects").read_dir().is_ok(),
        "LFS object store must exist"
    );

    let pointer_bytes = pointer.into_bytes();
    let restored = lazecode_git::filter::smudge(
        dir.path(),
        "data.bin",
        "0000000000000000000000000000000000000000",
        pointer_bytes,
    )
    .unwrap();
    assert_eq!(restored, content);
}

#[test]
fn user_filter_commands_run_clean_and_smudge() {
    let dir = init();
    git(dir.path(), &["config", "filter.up.clean", "tr a-z A-Z"]);
    git(dir.path(), &["config", "filter.up.smudge", "tr A-Z a-z"]);
    std::fs::write(dir.path().join(".gitattributes"), "*.up filter=up\n").unwrap();
    std::fs::write(dir.path().join("a.up"), "hello\n").unwrap();
    lazecode_git::stage(dir.path(), &[".gitattributes".into(), "a.up".into()]).unwrap();
    lazecode_git::commit(dir.path(), "filtered", false).unwrap();

    let blob = git(dir.path(), &["cat-file", "-p", "HEAD:a.up"]);
    assert_eq!(blob, "HELLO");
    let restored = lazecode_git::filter::smudge(
        dir.path(),
        "a.up",
        "0000000000000000000000000000000000000000",
        blob.into_bytes(),
    )
    .unwrap();
    assert_eq!(String::from_utf8(restored).unwrap(), "hello");
}

#[test]
fn required_filter_failure_blocks_staging() {
    let dir = init();
    git(dir.path(), &["config", "filter.bad.clean", "false"]);
    git(dir.path(), &["config", "filter.bad.required", "true"]);
    std::fs::write(dir.path().join(".gitattributes"), "*.bad filter=bad\n").unwrap();
    std::fs::write(dir.path().join("a.bad"), "payload\n").unwrap();
    let error = lazecode_git::stage(dir.path(), &["a.bad".into()]).unwrap_err();
    assert!(error.to_string().contains("filter command failed"));
}

#[test]
fn ident_attribute_collapses_and_expands() {
    let dir = init();
    std::fs::write(dir.path().join(".gitattributes"), "*.id ident\n").unwrap();
    std::fs::write(dir.path().join("a.id"), "$Id$\n").unwrap();
    lazecode_git::stage(dir.path(), &[".gitattributes".into(), "a.id".into()]).unwrap();
    lazecode_git::commit(dir.path(), "ident", false).unwrap();

    let oid = git(dir.path(), &["rev-parse", "HEAD:a.id"]);
    let restored =
        lazecode_git::filter::smudge(dir.path(), "a.id", &oid, b"$Id$\n".to_vec()).unwrap();
    assert_eq!(
        String::from_utf8(restored).unwrap(),
        format!("$Id: {oid} $\n")
    );
    let collapsed =
        lazecode_git::filter::clean(dir.path(), "a.id", format!("$Id: {oid} $\n").into_bytes())
            .unwrap();
    assert_eq!(String::from_utf8(collapsed).unwrap(), "$Id$\n");
}

#[test]
fn failed_checkout_rolls_back_worktree_and_index() {
    let dir = init();
    std::fs::write(dir.path().join("keep.txt"), "keep\n").unwrap();
    lazecode_git::stage(dir.path(), &["keep.txt".into()]).unwrap();
    lazecode_git::commit(dir.path(), "base", false).unwrap();

    git(dir.path(), &["checkout", "-q", "-b", "broken"]);
    std::fs::write(dir.path().join(".gitattributes"), "*.bin filter=broken\n").unwrap();
    std::fs::write(dir.path().join("a.txt"), "target\n").unwrap();
    std::fs::write(dir.path().join("data.bin"), "payload\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "broken target"]);
    git(dir.path(), &["checkout", "-q", "main"]);
    git(dir.path(), &["config", "filter.broken.clean", "cat"]);
    git(dir.path(), &["config", "filter.broken.smudge", "false"]);
    git(dir.path(), &["config", "filter.broken.required", "true"]);

    let error = lazecode_git::checkout_branch(dir.path(), "broken").unwrap_err();
    assert!(
        error.to_string().contains("filter command failed"),
        "{error}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("keep.txt")).unwrap(),
        "keep\n"
    );
    assert!(!dir.path().join(".gitattributes").exists());
    assert!(!dir.path().join("a.txt").exists());
    assert!(!dir.path().join("data.bin").exists());
    let snap = lazecode_git::snapshot(dir.path()).unwrap();
    assert_eq!(snap.branch.as_deref(), Some("main"));
    assert!(snap.changes.is_empty(), "{:?}", snap.changes);
}

#[test]
fn lfs_streams_files_above_the_stage_limit() {
    let dir = init();
    std::fs::write(
        dir.path().join(".gitattributes"),
        "*.bin filter=lfs -text\n",
    )
    .unwrap();
    let content = vec![7u8; 17 * 1024 * 1024];
    std::fs::write(dir.path().join("big.bin"), &content).unwrap();
    lazecode_git::stage(dir.path(), &[".gitattributes".into(), "big.bin".into()]).unwrap();
    lazecode_git::commit(dir.path(), "big", false).unwrap();
    let pointer = git(dir.path(), &["cat-file", "-p", "HEAD:big.bin"]);
    assert!(pointer.contains(&format!("size {}", content.len())));
    assert!(lazecode_git::snapshot(dir.path())
        .unwrap()
        .changes
        .is_empty());

    git(dir.path(), &["checkout", "-q", "-b", "empty"]);
    git(dir.path(), &["rm", "-q", "-f", "big.bin"]);
    git(dir.path(), &["commit", "-q", "-m", "empty"]);
    lazecode_git::checkout_branch(dir.path(), "main").unwrap();
    assert_eq!(
        std::fs::metadata(dir.path().join("big.bin")).unwrap().len(),
        content.len() as u64
    );
}

#[test]
fn text_auto_normalizes_text_but_not_binary() {
    let dir = init();
    std::fs::write(
        dir.path().join(".gitattributes"),
        "*.txt text=auto\n*.bin text=auto\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("a.txt"), "one\r\ntwo\r\n").unwrap();
    std::fs::write(dir.path().join("a.bin"), b"one\r\n\x00two\r\n").unwrap();
    lazecode_git::stage(
        dir.path(),
        &[".gitattributes".into(), "a.txt".into(), "a.bin".into()],
    )
    .unwrap();
    lazecode_git::commit(dir.path(), "auto", false).unwrap();
    assert_eq!(
        git(dir.path(), &["cat-file", "-p", "HEAD:a.txt"]),
        "one\ntwo"
    );
    assert_eq!(
        git(dir.path(), &["cat-file", "-p", "HEAD:a.bin"]),
        "one\r\n\x00two"
    );
}

fn lfs_pointer(oid: &str, size: usize) -> String {
    format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n")
}

#[test]
fn lfs_pointer_with_absolute_or_parent_oid_never_reads_outside_objects() {
    let dir = init();
    std::fs::write(
        dir.path().join(".gitattributes"),
        "*.bin filter=lfs -text\n",
    )
    .unwrap();
    let secret = dir.path().join("secret.txt");
    std::fs::write(&secret, "TOP SECRET").unwrap();
    let size = std::fs::metadata(&secret).unwrap().len() as usize;

    let malicious = [
        secret.to_string_lossy().into_owned(),
        "../secret.txt".to_string(),
        format!("{}/../secret.txt", dir.path().display()),
        "a".repeat(64),
    ];
    for oid in malicious {
        let pointer = lfs_pointer(&oid, size);
        let smudged = lazecode_git::filter::smudge(
            dir.path(),
            "data.bin",
            "0000000000000000000000000000000000000000",
            pointer.as_bytes().to_vec(),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(smudged).unwrap(),
            pointer,
            "a rejected pointer must be left as pointer text"
        );

        let target = dir.path().join("materialized.bin");
        let _ = std::fs::remove_file(&target);
        let handled = lazecode_git::filter::smudge_lfs_to_file(
            dir.path(),
            "data.bin",
            pointer.as_bytes(),
            &target,
        )
        .unwrap();
        assert!(!handled, "object outside lfs/objects must not be used");
        assert!(!target.exists(), "no materialised file for a rejected oid");
    }
}

#[test]
fn lfs_object_symlink_outside_objects_is_not_followed() {
    let dir = init();
    std::fs::write(
        dir.path().join(".gitattributes"),
        "*.bin filter=lfs -text\n",
    )
    .unwrap();
    let secret = dir.path().join("secret.txt");
    std::fs::write(&secret, "TOP SECRET").unwrap();
    let oid = "b".repeat(64);
    let object = dir
        .path()
        .join(".git/lfs/objects")
        .join(&oid[..2])
        .join(&oid[2..4])
        .join(&oid);
    std::fs::create_dir_all(object.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&secret, &object).unwrap();

    let pointer = lfs_pointer(&oid, 10);
    let smudged = lazecode_git::filter::smudge(
        dir.path(),
        "data.bin",
        "0000000000000000000000000000000000000000",
        pointer.as_bytes().to_vec(),
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(smudged).unwrap(),
        pointer,
        "symlinked object must not be followed"
    );

    let target = dir.path().join("materialized.bin");
    let handled = lazecode_git::filter::smudge_lfs_to_file(
        dir.path(),
        "data.bin",
        pointer.as_bytes(),
        &target,
    )
    .unwrap();
    assert!(!handled);
    assert!(!target.exists());
}

#[test]
fn touching_filtered_files_keeps_status_clean() {
    let dir = init();
    let root = dir.path();
    std::fs::write(
        root.join(".gitattributes"),
        "*.txt text eol=crlf\n*.id ident\n*.bin filter=lfs -text\n",
    )
    .unwrap();
    std::fs::write(root.join("a.txt"), "one\r\ntwo\r\n").unwrap();
    std::fs::write(root.join("a.id"), "$Id$\n").unwrap();
    std::fs::write(root.join("data.bin"), b"\x00binary\xffpayload").unwrap();
    lazecode_git::stage(
        root,
        &[
            ".gitattributes".into(),
            "a.txt".into(),
            "a.id".into(),
            "data.bin".into(),
        ],
    )
    .unwrap();
    lazecode_git::commit(root, "filtered", false).unwrap();

    // Mirror a smudged ident worktree file; staging collapses it to `$Id$`
    // while recording the expanded on-disk size in the index stat cache.
    let oid = git(root, &["rev-parse", "HEAD:a.id"]);
    std::fs::write(root.join("a.id"), format!("$Id: {oid} $\n")).unwrap();
    lazecode_git::stage(root, &["a.id".into()]).unwrap();
    assert!(
        lazecode_git::snapshot(root).unwrap().changes.is_empty(),
        "filtered files must be clean before the touch"
    );

    for name in ["a.txt", "a.id", "data.bin"] {
        assert!(Command::new("touch")
            .arg(root.join(name))
            .status()
            .unwrap()
            .success());
    }
    let snap = lazecode_git::snapshot(root).unwrap();
    assert!(
        snap.changes.is_empty(),
        "touch must not report Modified: {:?}",
        snap.changes
            .iter()
            .map(|change| (&change.path, change.staged, change.unstaged))
            .collect::<Vec<_>>()
    );
}

// ---- audit #9 / #11 ----

#[test]
fn unspecified_text_attribute_respects_core_autocrlf() {
    let dir = init();
    let root = dir.path();
    git(root, &["config", "core.autocrlf", "true"]);
    std::fs::write(root.join("a.txt"), "one\r\ntwo\r\n").unwrap();
    lazecode_git::stage(root, &["a.txt".into()]).unwrap();
    lazecode_git::commit(root, "base", false).unwrap();

    assert_eq!(git(root, &["cat-file", "-p", "HEAD:a.txt"]), "one\ntwo");

    git(root, &["checkout", "-qb", "empty"]);
    git(root, &["rm", "-q", "a.txt"]);
    git(root, &["commit", "-qm", "empty"]);
    lazecode_git::checkout_branch(root, "main").unwrap();
    assert_eq!(
        std::fs::read(root.join("a.txt")).unwrap(),
        b"one\r\ntwo\r\n"
    );
}

#[test]
fn lfs_clean_refuses_a_symlinked_temporary_directory() {
    let dir = init();
    let root = dir.path();
    std::fs::write(root.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
    lazecode_git::stage(root, &[".gitattributes".into()]).unwrap();

    let outside = tempfile::tempdir().unwrap();
    let temp_root = root.join(".git/lfs/objects/tmp");
    std::fs::create_dir_all(temp_root.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(outside.path(), &temp_root).unwrap();

    let source = root.join("source.bin");
    std::fs::write(&source, vec![7u8; 4096]).unwrap();
    let error = lazecode_git::filter::clean_file(root, "big.bin", &source)
        .unwrap_err()
        .to_string();
    assert!(error.contains("symlink"), "{error}");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn lfs_smudge_refuses_a_symlinked_parent_and_leaves_no_temporary_files() {
    let dir = init();
    let root = dir.path();
    std::fs::write(root.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
    lazecode_git::stage(root, &[".gitattributes".into()]).unwrap();
    let source = root.join("source.bin");
    let content = vec![7u8; 4096];
    std::fs::write(&source, &content).unwrap();
    let pointer = lazecode_git::filter::clean_file(root, "big.bin", &source).unwrap();
    assert!(pointer.starts_with(b"version "));
    assert_eq!(
        std::fs::read_dir(root.join(".git/lfs/objects/tmp"))
            .unwrap()
            .count(),
        0,
        "temporary files must be removed after publishing an object"
    );

    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
    let error = lazecode_git::filter::smudge_lfs_to_file(
        root,
        "big.bin",
        &pointer,
        &root.join("link/out.bin"),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("symlink"), "{error}");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}
