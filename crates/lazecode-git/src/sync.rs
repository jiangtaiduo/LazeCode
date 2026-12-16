//! Remote sync: push, fetch, clone and fast-forward-only pull use native gix
//! transport; pull merge/rebase still uses `git`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::anyhow;
use gix::bstr::ByteSlice;
use gix::refs::transaction::{PreviousValue, RefEdit};

use crate::{discover, Result};

/// Documented network watchdog. A hung transport (including its ssh/askpass
/// children) must never block the UI forever.
const NETWORK_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Quit cancels active and queued clones so closing the window does not wait
/// for a large network copy. A token can be created before the job is queued,
/// so cancellation also works while the worker has not started yet.
static CLONE_TOKENS: std::sync::Mutex<Vec<std::sync::Arc<AtomicBool>>> =
    std::sync::Mutex::new(Vec::new());

/// Cancellation handle for one clone request. Registering at command-dispatch
/// time (rather than inside the worker) covers queued/deferred jobs too.
pub struct CloneCancellation {
    flag: std::sync::Arc<AtomicBool>,
}

impl CloneCancellation {
    pub fn new() -> Self {
        let flag = std::sync::Arc::new(AtomicBool::new(false));
        let mut tokens = CLONE_TOKENS.lock().unwrap_or_else(|e| e.into_inner());
        tokens.push(std::sync::Arc::clone(&flag));
        Self { flag }
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }

    /// Cancel only this clone request, useful for scoped cancellation/tests.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }
}

impl Default for CloneCancellation {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CloneCancellation {
    fn drop(&mut self) {
        let mut tokens = CLONE_TOKENS.lock().unwrap_or_else(|e| e.into_inner());
        tokens.retain(|item| !std::sync::Arc::ptr_eq(item, &self.flag));
    }
}

pub fn cancel_clone() {
    let tokens = CLONE_TOKENS.lock().unwrap_or_else(|e| e.into_inner());
    for token in tokens.iter() {
        token.store(true, Ordering::Relaxed);
    }
}

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

fn timeout() -> Duration {
    // Test hook: keeps the watchdog deterministic without waiting ten minutes.
    std::env::var("LAZECODE_GIT_NETWORK_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs)
        .unwrap_or(NETWORK_TIMEOUT)
}

fn kill_process_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        // `porcelain()` puts the child in its own process group, so this also
        // terminates credential helpers, hooks and transport children.
        unsafe {
            kill(-(child.id() as i32), 9);
        }
    }
    let _ = child.kill();
}

/// Spawn git with piped output and bound its wait to `timeout`. Both pipes
/// are drained on dedicated threads: `try_wait` alone would deadlock when a
/// child fills a pipe before exiting. On expiry the whole process group is
/// killed before reaping the child.
fn output_with_timeout(
    command: Command,
    args: &[&str],
    timeout: Duration,
    label: &str,
) -> Result<Output> {
    output_with_timeout_cancelable(command, args, timeout, label, None)
}

fn output_with_timeout_cancelable(
    mut command: Command,
    args: &[&str],
    timeout: Duration,
    label: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Output> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(anyhow!("{label} cancelled"));
    }
    let mut child = command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| anyhow!("{label} failed to spawn: {error}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("{label} has no stdout pipe"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("{label} has no stderr pipe"))?;
    let stdout_reader = std::thread::Builder::new()
        .name("lazecode-git-stdout".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).map(|_| bytes)
        })
        .map_err(|error| anyhow!("{label} cannot start stdout reader: {error}"))?;
    let stderr_reader = std::thread::Builder::new()
        .name("lazecode-git-stderr".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes).map(|_| bytes)
        })
        .map_err(|error| anyhow!("{label} cannot start stderr reader: {error}"))?;

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child
            .try_wait()
            .map_err(|error| anyhow!("{label} failed to wait: {error}"))?
        {
            Some(status) => break status,
            None if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) => {
                kill_process_group(&mut child);
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(anyhow!("{label} cancelled"));
            }
            None if Instant::now() >= deadline => {
                kill_process_group(&mut child);
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(anyhow!("{label} timed out after {}s", timeout.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let stdout = stdout_reader
        .join()
        .map_err(|_| anyhow!("{label} stdout reader panicked"))?
        .map_err(|error| anyhow!("{label} failed to read stdout: {error}"))?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| anyhow!("{label} stderr reader panicked"))?
        .map_err(|error| anyhow!("{label} failed to read stderr: {error}"))?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn run_git_with_timeout(root: &Path, args: &[&str], timeout: Duration) -> Result<String> {
    let output = output_with_timeout(crate::porcelain(root), args, timeout, "git")?;
    if !output.status.success() {
        return Err(anyhow!(
            "{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Run the `git` binary in `root` (non-interactive) and return trimmed
/// stdout. Shared with the push/fetch transports.
pub(crate) fn run_git(root: &Path, args: &[&str]) -> Result<String> {
    run_git_with_timeout(root, args, timeout())
}

/// Reject names git would interpret as options or that cannot be represented
/// as a single ref-name component.
fn validated_remote_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty()
        || name.starts_with('-')
        || name.starts_with('/')
        || name.ends_with('/')
        || name.ends_with('.')
        || name.ends_with(".lock")
        || name.contains("..")
        || name.contains("@{")
        || name.chars().any(|character| {
            character.is_whitespace()
                || character.is_control()
                || matches!(character, '\\' | ':' | '?' | '*' | '[' | '~' | '^')
        })
    {
        anyhow::bail!("unsuitable remote name '{name}'");
    }
    Ok(name)
}

// ---------------- remote management ----------------

#[derive(Clone, Debug)]
pub struct RemoteInfo {
    pub name: String,
    /// Fetch URL (first of many).
    pub url: String,
}

pub fn remote_list(root: &Path) -> Result<Vec<RemoteInfo>> {
    let repo = discover(root)?;
    let mut remotes = Vec::new();
    for name in repo.remote_names() {
        let Some(name_str) = name.to_str().ok() else {
            continue;
        };
        let Ok(remote) = repo.find_remote(name_str) else {
            continue;
        };
        let Some(url) = remote.url(gix::remote::Direction::Fetch) else {
            continue;
        };
        remotes.push(RemoteInfo {
            name: name_str.to_string(),
            url: url.to_bstring().to_string(),
        });
    }
    Ok(remotes)
}

pub fn remote_add(root: &Path, name: &str, url: &str) -> Result<()> {
    let name = validated_remote_name(name)?;
    run_git(root, &["remote", "add", "--", name, url]).map(drop)
}

pub fn remote_remove(root: &Path, name: &str) -> Result<()> {
    let name = validated_remote_name(name)?;
    run_git(root, &["remote", "remove", "--", name]).map(drop)
}

pub fn remote_rename(root: &Path, from: &str, to: &str) -> Result<()> {
    let from = validated_remote_name(from)?;
    let to = validated_remote_name(to)?;
    run_git(root, &["remote", "rename", from, to]).map(drop)
}

pub fn remote_set_url(root: &Path, name: &str, url: &str) -> Result<()> {
    let name = validated_remote_name(name)?;
    run_git(root, &["remote", "set-url", "--", name, url]).map(drop)
}

// ---------------- sync operations ----------------

/// Push the current branch via native receive-pack. `force` skips the local
/// fast-forward check but still sends the last known remote oid
/// (force-with-lease).
pub fn push(
    root: &Path,
    remote: &str,
    branch: &str,
    set_upstream: bool,
    force: bool,
) -> Result<String> {
    crate::push::push(root, remote, branch, set_upstream, force)
}

/// Push `local_branch` to `target_branch` on `remote`.
pub fn push_to(
    root: &Path,
    remote: &str,
    local_branch: &str,
    target_branch: &str,
    set_upstream: bool,
    force: bool,
) -> Result<String> {
    crate::push::push_to(
        root,
        remote,
        local_branch,
        target_branch,
        set_upstream,
        force,
    )
}

/// Commits on `branch` after `upstream` (or the newest commits when no
/// upstream is configured), used by the Push dialog.
pub fn pending_commits(
    root: &Path,
    upstream: Option<&str>,
    branch: &str,
    limit: usize,
) -> Result<Vec<crate::CommitInfo>> {
    use crate::LogOptions;
    let range = upstream
        .filter(|upstream| !upstream.trim().is_empty())
        .map(|upstream| format!("{upstream}..{branch}"))
        .unwrap_or_else(|| branch.to_string());
    crate::log(
        root,
        LogOptions {
            limit,
            branch: Some(range),
            topo_order: false,
            ..Default::default()
        },
    )
}

/// Commits on `local_branch` not yet on `remote/target_branch`. When the exact
/// remote-tracking ref does not exist yet (e.g. pushing a brand-new branch),
/// hides all existing remote refs on `remote` so shared history is excluded.
pub fn pending_commits_for_target(
    root: &Path,
    remote: &str,
    local_branch: &str,
    target_branch: &str,
    limit: usize,
) -> Result<Vec<crate::CommitInfo>> {
    let repo = discover(root)?;
    let local_ref = format!("refs/heads/{local_branch}");
    let tip = repo
        .find_reference(local_ref.as_str())
        .ok()
        .and_then(|r| r.target().try_id().map(|id| id.to_owned()))
        .or_else(|| crate::resolve_commit(&repo, local_branch).ok());
    let Some(tip) = tip else {
        return Ok(Vec::new());
    };
    let target_tracking = format!("refs/remotes/{remote}/{target_branch}");
    if let Some(target_id) = repo
        .find_reference(target_tracking.as_str())
        .ok()
        .and_then(|r| r.target().try_id().map(|id| id.to_owned()))
    {
        return crate::log::log_with_hidden(&repo, tip, vec![target_id], limit);
    }
    let prefix = format!("refs/remotes/{remote}/");
    let mut hidden = Vec::new();
    if let Ok(refs) = repo.references() {
        if let Ok(all) = refs.all() {
            for reference in all.flatten() {
                let name = reference.name().to_string();
                if name.starts_with(&prefix) && !name.ends_with("/HEAD") {
                    if let Some(id) = reference.target().try_id() {
                        hidden.push(id.to_owned());
                    }
                }
            }
        }
    }
    crate::log::log_with_hidden(&repo, tip, hidden, limit)
}

/// Delete a remote branch (`full_name` is e.g. `origin/docs-only`) and its
/// tracking ref after the server confirms.
pub fn delete_remote_branch(root: &Path, full_name: &str) -> Result<String> {
    let (remote, branch) = full_name
        .split_once('/')
        .ok_or_else(|| anyhow!("remote branch must be '<remote>/<branch>'"))?;
    validated_remote_name(remote)?;
    if branch.is_empty() || validated_remote_name(branch).is_err() {
        anyhow::bail!("unsuitable remote branch name '{full_name}'");
    }
    run_git(root, &["push", remote, "--delete", branch])?;
    let repo = discover(root)?;
    let tracking = format!("refs/remotes/{full_name}");
    if let Ok(reference) = repo.find_reference(tracking.as_str()) {
        if let Some(target) = reference.target().try_id().map(|id| id.to_owned()) {
            let edit = RefEdit::delete(
                tracking.as_str().try_into()?,
                PreviousValue::MustExistAndMatch(gix::refs::Target::Object(target)),
            );
            let _ = repo.edit_reference(edit);
        }
    }
    Ok(format!("Deleted remote branch {full_name}"))
}

pub fn push_tags(root: &Path, remote: &str) -> Result<String> {
    let remote = validated_remote_name(remote)?;
    run_git(root, &["push", remote, "--tags"])
}

/// Push tags reachable from `branch` to `remote` (matches PyCharm's
/// `Push tags: Current Branch`).
pub fn push_branch_tags(root: &Path, remote: &str, branch: &str) -> Result<String> {
    let remote = validated_remote_name(remote)?;
    let branch = validated_remote_name(branch)?;
    let rev = format!("refs/heads/{branch}");
    let out = run_git(root, &["tag", "--merged", &rev])?;
    let tags: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if tags.is_empty() {
        return Ok(String::new());
    }
    let mut args: Vec<String> = vec!["push".into(), remote.to_string(), "--".into()];
    for tag in tags {
        args.push(format!("refs/tags/{tag}"));
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git(root, &argv)
}

/// Push one local tag to `remote`.
pub fn push_tag(root: &Path, remote: &str, tag: &str) -> Result<String> {
    let remote = validated_remote_name(remote)?;
    if tag.is_empty()
        || tag.starts_with('-')
        || tag.contains(':')
        || tag.contains("..")
        || tag.chars().any(char::is_whitespace)
    {
        anyhow::bail!("unsuitable tag name '{tag}'");
    }
    run_git(root, &["push", remote, &format!("refs/tags/{tag}")])
}

/// Fetch all remotes and prune stale remote-tracking branches.
///
/// Uses the `git` binary: gix's fetch is single-threaded while indexing the
/// received pack on this build (no `gix` "parallel" feature), which is much
/// slower than native git on large repositories.
pub fn fetch_all(root: &Path) -> Result<String> {
    run_git(root, &["fetch", "--all", "--prune"])?;
    let names = discover(root)?
        .remote_names()
        .into_iter()
        .map(|name| name.to_string())
        .collect::<Vec<_>>();
    Ok(names
        .iter()
        .map(|name| format!("{name}: fetched"))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Fetch one remote through the native transport (used by fast-forward pull,
/// which then re-reads the refs the git process just updated).
fn fetch_remote(root: &Path, name: &str) -> Result<()> {
    let name = validated_remote_name(name)?;
    run_git(root, &["fetch", "--prune", "--", name]).map(drop)
}

/// Pull the current branch's upstream using the requested mode.
pub fn pull(root: &Path, mode: PullMode) -> Result<String> {
    if mode == PullMode::FastForwardOnly {
        return pull_fast_forward(root);
    }
    let flag = match mode {
        PullMode::Rebase => "--rebase",
        PullMode::Merge => "--no-rebase",
        PullMode::FastForwardOnly => unreachable!(),
    };
    let output = output_with_timeout(
        crate::porcelain(root),
        &["pull", flag],
        timeout(),
        "git pull",
    )?;
    if !output.status.success() {
        return Err(anyhow!(
            "{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stderr).trim().to_string())
}

fn pull_fast_forward(root: &Path) -> Result<String> {
    let repo = discover(root)?;
    let head = repo.head()?;
    if head.is_unborn() || head.is_detached() {
        anyhow::bail!("fast-forward pull requires a checked-out branch");
    }
    let branch = head
        .referent_name()
        .map(|name| name.shorten().to_string())
        .unwrap_or_default();
    let config = repo.config_snapshot();
    let remote = config
        .string(&format!("branch.{branch}.remote"))
        .map(|value| value.to_string())
        .ok_or_else(|| anyhow!("branch '{branch}' has no upstream remote"))?;
    let merge = config
        .string(&format!("branch.{branch}.merge"))
        .map(|value| value.to_string())
        .ok_or_else(|| anyhow!("branch '{branch}' has no upstream branch"))?;
    let leaf = merge.strip_prefix("refs/heads/").unwrap_or(&merge);
    fetch_remote(root, &remote)?;
    let upstream_ref = format!("refs/remotes/{remote}/{leaf}");
    let repo = discover(root)?;
    let upstream = repo
        .find_reference(upstream_ref.as_str())
        .ok()
        .and_then(|reference| reference.target().try_id().map(|id| id.to_owned()))
        .ok_or_else(|| anyhow!("remote-tracking ref {upstream_ref} is missing"))?;
    fast_forward_head(root, &repo, upstream)
}

fn fast_forward_head(
    root: &Path,
    repo: &gix::Repository,
    target_id: gix::ObjectId,
) -> Result<String> {
    let head = repo.head()?;
    if head.is_unborn() || head.is_detached() {
        anyhow::bail!("fast-forward pull requires a checked-out branch");
    }
    if crate::status::snapshot(root)?.has_tracked_changes() {
        anyhow::bail!("cannot fast-forward: working tree has uncommitted changes");
    }
    let head_id = repo.head_id()?.detach();
    let base = repo
        .merge_base(head_id, target_id)?
        .ok_or_else(|| anyhow!("no common ancestor with upstream"))?
        .detach();
    if base != head_id {
        anyhow::bail!("cannot fast-forward: local branch has diverged");
    }
    crate::history::reset(
        root,
        &target_id.to_string(),
        crate::history::ResetMode::Hard,
    )?;
    Ok("fast-forwarded".to_string())
}

/// Fetch `remote` and integrate `full_remote_branch` (`<remote>/<branch>`) into
/// the currently checked-out branch using `mode`.
pub fn pull_branch(root: &Path, full_remote_branch: &str, mode: PullMode) -> Result<String> {
    let full = full_remote_branch.trim();
    let (remote, branch) = full
        .split_once('/')
        .ok_or_else(|| anyhow!("remote branch must be '<remote>/<branch>'"))?;
    validated_remote_name(remote)?;
    if branch.is_empty() || validated_remote_name(branch).is_err() {
        anyhow::bail!("unsuitable remote branch name '{full}'");
    }
    fetch_remote(root, remote)?;
    let tracking_ref = format!("refs/remotes/{remote}/{branch}");
    let repo = discover(root)?;
    let target_id = repo
        .find_reference(tracking_ref.as_str())
        .ok()
        .and_then(|reference| reference.target().try_id().map(|id| id.to_owned()))
        .ok_or_else(|| anyhow!("remote-tracking ref {tracking_ref} is missing"))?;
    let target_spec = format!("{remote}/{branch}");
    match mode {
        PullMode::Merge => crate::history::merge(root, &target_spec),
        PullMode::Rebase => crate::history::rebase(root, &target_spec),
        PullMode::FastForwardOnly => fast_forward_head(root, &repo, target_id),
    }
}

/// Update one local branch from its configured upstream (fast-forward if
/// behind; pulls when it is the checked-out branch).
pub fn update_branch(root: &Path, branch: &str) -> Result<String> {
    let branch = validated_remote_name(branch)?;
    let repo = discover(root)?;
    let current = repo
        .head()
        .ok()
        .and_then(|head| head.referent_name().map(|name| name.shorten().to_string()));
    if current.as_deref() == Some(branch) {
        return pull(root, PullMode::Merge);
    }
    let current_workdir = crate::workdir(&repo)
        .ok()
        .map(|p| p.canonicalize().unwrap_or(p));
    if let Ok(worktrees) = crate::worktree::list_worktrees(root) {
        for wt in worktrees {
            if Some(&wt.path) != current_workdir.as_ref() && wt.branch.as_deref() == Some(branch) {
                anyhow::bail!(
                    "cannot update '{branch}': checked out in worktree '{}'",
                    wt.name
                );
            }
        }
    }
    let config = repo.config_snapshot();
    let remote = config
        .string(&format!("branch.{branch}.remote"))
        .map(|value| value.to_string())
        .ok_or_else(|| anyhow!("branch '{branch}' has no upstream branch"))?;
    let merge = config
        .string(&format!("branch.{branch}.merge"))
        .map(|value| value.to_string())
        .ok_or_else(|| anyhow!("branch '{branch}' has no upstream branch"))?;
    let leaf = merge.strip_prefix("refs/heads/").unwrap_or(&merge);
    fetch_remote(root, &remote)?;

    let repo = discover(root)?;
    let local_full = format!("refs/heads/{branch}");
    let local_id = repo
        .find_reference(local_full.as_str())
        .ok()
        .and_then(|reference| reference.target().try_id().map(|id| id.to_owned()))
        .ok_or_else(|| anyhow!("branch '{branch}' does not exist"))?;
    let upstream_ref = format!("refs/remotes/{remote}/{leaf}");
    let upstream_id = repo
        .find_reference(upstream_ref.as_str())
        .ok()
        .and_then(|reference| reference.target().try_id().map(|id| id.to_owned()))
        .ok_or_else(|| anyhow!("remote-tracking ref {upstream_ref} is missing"))?;
    if local_id == upstream_id {
        return Ok(format!("{branch}: already up to date"));
    }
    let base = repo
        .merge_base(local_id, upstream_id)?
        .ok_or_else(|| anyhow!("branch '{branch}' has no common ancestor with upstream"))?
        .detach();
    if base == upstream_id {
        return Ok(format!("{branch}: ahead of upstream"));
    }
    if base != local_id {
        anyhow::bail!("cannot fast-forward diverged branch '{branch}'");
    }
    let full_name: gix::refs::FullName = local_full.as_str().try_into()?;
    let mut edit = RefEdit::update(
        full_name,
        gix::refs::Target::Object(upstream_id),
        PreviousValue::MustExistAndMatch(gix::refs::Target::Object(local_id)),
        format!("update {branch} from {remote}/{leaf}"),
    );
    edit.deref = false;
    repo.edit_reference(edit)?;
    Ok(format!("Updated {branch}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullMode {
    Merge,
    Rebase,
    FastForwardOnly,
}

fn cleanup_failed_clone(destination: &Path, pre_existing_empty: bool) {
    if !pre_existing_empty {
        let _ = std::fs::remove_dir_all(destination);
        return;
    }
    if let Ok(entries) = std::fs::read_dir(destination) {
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|ty| ty.is_dir()) {
                let _ = std::fs::remove_dir_all(path);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Clone `url` into `destination` (directory must not exist or be empty).
///
/// Native git: the same pack-indexing cost as fetch made gix clones of large
/// repositories much slower than the `git` binary.
pub fn clone(url: &str, destination: &Path) -> Result<PathBuf> {
    let cancel = CloneCancellation::new();
    clone_with_cancellation(url, destination, &cancel)
}

/// Clone using a cancellation handle created before the job was queued.
pub fn clone_with_cancellation(
    url: &str,
    destination: &Path,
    cancel: &CloneCancellation,
) -> Result<PathBuf> {
    clone_inner(url, destination, Some(&cancel.flag))
}

fn clone_inner(url: &str, destination: &Path, cancel: Option<&AtomicBool>) -> Result<PathBuf> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(anyhow!("git clone cancelled"));
    }
    let pre_existing_empty = match std::fs::symlink_metadata(destination) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                anyhow::bail!(
                    "{} already exists and is not an empty directory",
                    destination.display()
                );
            }
            let empty = std::fs::read_dir(destination)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false);
            if !empty {
                anyhow::bail!("{} already exists and is not empty", destination.display());
            }
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return Err(err.into()),
    };
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let target = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("clone destination has no directory name"))?;
    let output = output_with_timeout_cancelable(
        crate::porcelain(parent),
        &["clone", "--", url, target],
        timeout(),
        "git clone",
        cancel,
    )
    .inspect_err(|_err| {
        cleanup_failed_clone(destination, pre_existing_empty);
    })?;
    if !output.status.success() {
        cleanup_failed_clone(destination, pre_existing_empty);
        return Err(anyhow!(
            "{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(destination.to_path_buf())
}

/// Commits not on any remote-tracking branch (`git log @{u}..` estimate).
pub fn pending_count(root: &Path, branch: &str) -> Result<usize> {
    crate::status::pending_count(root, branch)
}
