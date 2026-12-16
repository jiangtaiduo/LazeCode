use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use gix::bstr::ByteSlice;
use gix::hash::ObjectId;
use gix::index::entry::{Flags, Mode, Stage, Stat};
use gix::refs::transaction::{PreviousValue, RefEdit};
use gix::refs::{FullName, Target};

use crate::tree::{
    blob_bytes, commit_tree_map, head_tree_map, index_map, index_state_from_tree, materialize_tree,
    write_tree_from_index, TreeEntry, TreeMap,
};
use crate::{discover, workdir, Result};

pub(crate) fn open_index(repo: &gix::Repository) -> Result<gix::index::File> {
    open_index_impl(repo, false)
}

/// Like [`open_index`], but allows unmerged stages (conflict resolution);
/// on-disk format guards still apply.
pub(crate) fn open_conflicted_index(repo: &gix::Repository) -> Result<gix::index::File> {
    open_index_impl(repo, true)
}

fn open_index_impl(repo: &gix::Repository, allow_unmerged: bool) -> Result<gix::index::File> {
    let mut file = if repo.index_path().exists() {
        repo.open_index()?
    } else {
        gix::index::File::from_state(
            gix::index::State::new(repo.object_hash()),
            repo.index_path(),
        )
    };
    if file.version() == gix::index::Version::V4 {
        anyhow::bail!(
            "this repository uses index v4; LazeCode refuses to rewrite it because that would drop \
             its extensions. Run `git update-index --index-version 2` first."
        );
    }
    if file.link().is_some() {
        anyhow::bail!("split index is not supported yet; refusing to rewrite .git/index");
    }
    if file.untracked().is_some() {
        anyhow::bail!("untracked cache extension is present; refusing to rewrite .git/index");
    }
    if file.fs_monitor().is_some() {
        anyhow::bail!("FSMonitor extension is present; refusing to rewrite .git/index");
    }
    // `REUC` is optional resolve-undo state; gix cannot serialize it, so drop
    // it rather than lose it silently.
    if file.resolve_undo().is_some() {
        file.remove_resolve_undo();
    }
    if !allow_unmerged
        && file
            .entries()
            .iter()
            .any(|entry| entry.stage() != Stage::Unconflicted)
    {
        anyhow::bail!(
            "the index has unresolved conflicts; resolve them before using LazeCode's Git write \
             operations"
        );
    }
    Ok(file)
}

/// Reject absolute, `..`, other non-normal components and Git internals
/// before joining onto the worktree. Git paths use `/`; on Unix `\` is a
/// legal filename char.
pub(crate) fn validate_repo_path(path: &str) -> Result<PathBuf> {
    let relative = Path::new(path);
    if relative.as_os_str().is_empty() || relative.is_absolute() {
        anyhow::bail!("refusing empty or absolute repository path {path:?}");
    }
    if relative
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        anyhow::bail!("refusing non-normal repository path {path:?}");
    }
    // Git itself never allows paths inside its own administrative directory;
    // a case-insensitive match closes the loophole on case-folding volumes.
    if relative.components().any(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(".git")
    }) {
        anyhow::bail!("refusing to write inside the repository metadata: {path:?}");
    }
    Ok(relative.to_path_buf())
}

/// Like [`validate_repo_path`], but also rejects paths that resolve inside
/// the repository's git dir (or its common dir, for linked worktrees),
/// including via a symlinked ancestor.
pub(crate) fn validate_repo_path_in(repo: &gix::Repository, path: &str) -> Result<PathBuf> {
    let relative = validate_repo_path(path)?;
    let candidate = workdir(repo)?.join(&relative);
    let resolved = crate::filter::canonical_existing_prefix(&candidate)?;
    let git_dir = std::fs::canonicalize(repo.git_dir())?;
    let common_dir = std::fs::canonicalize(repo.common_dir())?;
    if resolved.starts_with(&git_dir) || resolved.starts_with(&common_dir) {
        anyhow::bail!("refusing to write inside Git metadata via '{path}'");
    }
    Ok(relative)
}

/// Verify every existing component below `workdir` is a real directory, not a
/// symlink. This prevents a tracked or untracked symlink from redirecting
/// checkout writes outside the worktree.
pub(crate) fn safe_worktree_join(workdir: &Path, path: &str) -> Result<PathBuf> {
    let relative = validate_repo_path(path)?;
    let mut current = workdir.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    for (index, component) in components.iter().enumerate() {
        current.push(component.as_os_str());
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if index + 1 < components.len() {
                    if metadata.file_type().is_symlink() {
                        anyhow::bail!(
                            "refusing to write through symlink {} while checking out {path}",
                            current.display()
                        );
                    }
                    if !metadata.is_dir() {
                        anyhow::bail!(
                            "{} is not a directory while checking out {path}",
                            current.display()
                        );
                    }
                } else if metadata.is_dir() {
                    anyhow::bail!(
                        "refusing to replace directory {} with a file",
                        current.display()
                    );
                } else if !metadata.is_file() && !metadata.file_type().is_symlink() {
                    anyhow::bail!("refusing to replace non-regular file {}", current.display());
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                anyhow::bail!("cannot inspect {}: {err}", current.display());
            }
        }
    }
    Ok(workdir.join(relative))
}

/// Reject a target tree that would overwrite a file the caller does not own.
/// `tracked` covers both the index and HEAD: a path present in either is safe
/// to replace even if one side currently sees it as deleted.
pub(crate) fn ensure_no_untracked_overwrite(
    workdir: &Path,
    target_map: &TreeMap,
    tracked: impl Fn(&str) -> bool,
) -> Result<()> {
    for path in target_map.keys() {
        let relative = validate_repo_path(path)?;
        if std::fs::symlink_metadata(workdir.join(relative)).is_ok() && !tracked(path) {
            anyhow::bail!("untracked file '{path}' would be overwritten");
        }
    }
    Ok(())
}

fn ensure_safe_ancestors(workdir: &Path, path: &str) -> Result<()> {
    ensure_safe_ancestors_ignoring(workdir, path, &BTreeSet::new())
}

/// Like [`ensure_safe_ancestors`], but skips components that the checkout
/// itself will remove as part of a file↔directory switch.
pub(crate) fn ensure_safe_ancestors_ignoring(
    workdir: &Path,
    path: &str,
    ignored: &BTreeSet<String>,
) -> Result<()> {
    let relative = validate_repo_path(path)?;
    let mut current = workdir.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    for (index, component) in components
        .iter()
        .enumerate()
        .take(components.len().saturating_sub(1))
    {
        current.push(component.as_os_str());
        let prefix: PathBuf = components[..=index].iter().collect();
        if ignored.contains(&prefix.to_string_lossy().to_string()) {
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    anyhow::bail!(
                        "refusing to write through symlink {} while checking out {path}",
                        current.display()
                    );
                }
                // A plain file scheduled for replacement cannot contain nested
                // entries on disk, so deeper prefixes need no stat calls.
                Ok(metadata) if metadata.file_type().is_file() => return Ok(()),
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            }
        }
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    anyhow::bail!(
                        "refusing to write through symlink {} while checking out {path}",
                        current.display()
                    );
                }
                if !metadata.is_dir() {
                    anyhow::bail!(
                        "{} is not a directory while checking out {path}",
                        current.display()
                    );
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// True when `dir` contains no file or symlink outside `tracked`. Empty or
/// absent directories are safe to replace with a file.
fn directory_only_tracked(workdir: &Path, dir: &str, tracked: &BTreeSet<String>) -> Result<bool> {
    fn walk(workdir: &Path, current: &Path, tracked: &BTreeSet<String>) -> Result<bool> {
        let entries = match std::fs::read_dir(current) {
            Ok(entries) => entries,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(20) =>
            {
                return Ok(true)
            }
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let path = entry?.path();
            let relative = path
                .strip_prefix(workdir)
                .map_err(|error| anyhow::anyhow!("cannot inspect {}: {error}", path.display()))?
                .to_string_lossy()
                .to_string();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.is_dir() && !metadata.file_type().is_symlink() {
                if !walk(workdir, &path, tracked)? {
                    return Ok(false);
                }
            } else if !tracked.contains(&relative) {
                return Ok(false);
            }
        }
        Ok(true)
    }
    let start = workdir.join(validate_repo_path(dir)?);
    match std::fs::symlink_metadata(&start) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return Ok(false),
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(20) =>
        {
            return Ok(true)
        }
        Err(error) => return Err(error.into()),
    }
    walk(workdir, &start, tracked)
}

/// Compute the file↔directory flips for a materialisation (reset, merge,
/// conflict write, stash cleanup). `old_paths` are the entries the operation
/// removes; `owned` starts with every path the operation may replace and is
/// extended with target directories whose on-disk contents are entirely
/// owned. A tracked file can become a directory (and vice versa); the
/// returned set names paths whose ancestor checks must be skipped because the
/// operation itself removes/creates them.
pub(crate) fn plan_file_directory_switches<'a>(
    workdir: &Path,
    old_paths: &BTreeSet<String>,
    owned: &mut BTreeSet<String>,
    target_paths: impl Iterator<Item = &'a String>,
) -> Result<BTreeSet<String>> {
    let mut switched = BTreeSet::new();
    for target in target_paths {
        // Only proper path prefixes of `target` can match an owned file; walk
        // the components instead of scanning every tracked path per target.
        let mut split = 0usize;
        while let Some(offset) = target[split..].find('/') {
            let end = split + offset;
            let prefix = &target[..end];
            if owned.contains(prefix) {
                let is_plain_file = match std::fs::symlink_metadata(workdir.join(prefix)) {
                    Ok(metadata) => metadata.file_type().is_file(),
                    Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                };
                if is_plain_file {
                    // A tracked symlink is not a plain file: replacing it with a
                    // directory must still trip the symlink ancestor guard.
                    switched.insert(prefix.to_string());
                }
            }
            split = end + 1;
        }
        if !owned.contains(target) && directory_only_tracked(workdir, target, owned)? {
            owned.insert(target.clone());
            let start = format!("{target}/");
            let has_descendants = old_paths
                .range(start.clone()..)
                .take_while(|old| old.starts_with(&start))
                .next()
                .is_some();
            if has_descendants {
                switched.insert(target.clone());
            }
        }
    }
    Ok(switched)
}

pub(crate) fn remove_empty_parents(workdir: &Path, relative: &Path) {
    let mut parent = relative.parent();
    while let Some(path) = parent {
        if path.as_os_str().is_empty() {
            break;
        }
        if std::fs::remove_dir(workdir.join(path)).is_err() {
            break;
        }
        parent = path.parent();
    }
}

/// Hold git's `index.lock` for the entire read-modify-write sequence. A
/// plain `File::write()` only locks the final rename, which lets two writers
/// read the same stale index and silently drop one another's entries.
pub(crate) struct IndexLock<'repo> {
    repo: &'repo gix::Repository,
    lock: gix::lock::File,
}

impl<'repo> IndexLock<'repo> {
    pub(crate) fn acquire(repo: &'repo gix::Repository) -> Result<Self> {
        let lock = gix::lock::File::acquire_to_update_resource(
            repo.index_path(),
            gix::lock::acquire::Fail::Immediately,
            None,
            0,
        )?;
        Ok(Self { repo, lock })
    }

    /// Read the current index while this lock is held.
    pub(crate) fn open(&self) -> Result<gix::index::File> {
        open_index(self.repo)
    }

    pub(crate) fn open_conflicted(&self) -> Result<gix::index::File> {
        open_conflicted_index(self.repo)
    }

    pub(crate) fn path(&self) -> std::path::PathBuf {
        self.repo.index_path()
    }

    /// Serialize into the held lock file and publish it atomically.
    pub(crate) fn commit(mut self, file: &gix::index::File) -> Result<()> {
        file.write_to(&mut self.lock, gix::index::write::Options::default())?;
        self.lock.commit()?;
        Ok(())
    }
}

/// Restore a pre-operation index through the git lock protocol so a
/// concurrent writer cannot be clobbered by a rollback.
pub(crate) fn restore_index(repo: &gix::Repository, old_index: Option<Vec<u8>>) {
    let fail = gix::lock::acquire::Fail::Immediately;
    match old_index {
        Some(bytes) => {
            let result = (|| -> Result<()> {
                let mut lock =
                    gix::lock::File::acquire_to_update_resource(repo.index_path(), fail, None, 0)?;
                std::io::Write::write_all(&mut lock, &bytes)?;
                lock.commit().map_err(|error| error.error)?;
                Ok(())
            })();
            if let Err(error) = result {
                log::error!("index rollback failed: {error}");
            }
        }
        None => {
            // Holding the lock marker is enough: readers see no index and
            // concurrent writers cannot publish one while we remove it.
            let result = (|| -> Result<()> {
                let _lock =
                    gix::lock::Marker::acquire_to_hold_resource(repo.index_path(), fail, None, 0)?;
                match std::fs::remove_file(repo.index_path()) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(error.into()),
                }
            })();
            if let Err(error) = result {
                log::error!("index removal rollback failed: {error}");
            }
        }
    }
}

/// Stage the given worktree-relative paths.
pub fn stage(root: &Path, paths: &[String]) -> Result<()> {
    stage_impl(root, paths, false)
}

/// Stage paths even when the index still has unmerged stages, which is how a
/// conflict is resolved: the stages are replaced by a single stage-0 entry.
pub(crate) fn stage_resolving_conflicts(root: &Path, paths: &[String]) -> Result<()> {
    stage_impl(root, paths, true)
}

fn stage_impl(root: &Path, paths: &[String], allow_unmerged: bool) -> Result<()> {
    let repo = discover(root)?;
    let workdir = workdir(&repo)?;
    let lock = IndexLock::acquire(&repo)?;
    let file = if allow_unmerged {
        lock.open_conflicted()?
    } else {
        lock.open()?
    };
    let index_path = lock.path();
    let state = stage_state(&repo, &workdir, file, paths)?;
    lock.commit(&gix::index::File::from_state(state, index_path))?;
    Ok(())
}

fn stage_state(
    repo: &gix::Repository,
    workdir: &Path,
    file: gix::index::File,
    paths: &[String],
) -> Result<gix::index::State> {
    let (mut state, _) = file.into_parts();
    let mut filters = crate::filter::FilterContext::new(repo)?;
    for path in paths {
        validate_repo_path_in(repo, path)?;
        let abs = safe_worktree_join(workdir, path)?;
        let meta = match std::fs::symlink_metadata(&abs) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Staging a deletion is only valid for a path that is actually
                // tracked. A missing untracked path must not silently succeed.
                let tracked = state
                    .entries()
                    .iter()
                    .any(|entry| entry.path(&state).to_str().ok() == Some(path.as_str()));
                if !tracked {
                    anyhow::bail!("cannot stage {path}: no such file and it is not tracked");
                }
                state.remove_entries(|_, candidate, _| {
                    candidate.to_str().ok() == Some(path.as_str())
                });
                continue;
            }
            Err(err) => return Err(anyhow::anyhow!("cannot stat {path}: {err}")),
        };
        let (data, mode) = if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&abs)?;
            (
                target.to_string_lossy().into_owned().into_bytes(),
                Mode::SYMLINK,
            )
        } else if meta.is_dir() {
            anyhow::bail!(
                "{path} is a directory; submodules and directory staging are not supported"
            );
        } else if !meta.is_file() {
            anyhow::bail!("{path} is not a regular file; refusing to stage it");
        } else {
            let lfs = filters.filter_driver(path)?.as_deref() == Some("lfs");
            if !lfs && meta.len() > crate::MAX_STAGE_BYTES {
                anyhow::bail!(
                    "{path} is too large to stage ({:.1} MiB, limit {:.0} MiB); configure filter=lfs for large files",
                    meta.len() as f64 / (1024.0 * 1024.0),
                    crate::MAX_STAGE_BYTES as f64 / (1024.0 * 1024.0)
                );
            }
            use std::os::unix::fs::PermissionsExt;
            let mode = if meta.permissions().mode() & 0o111 != 0 {
                Mode::FILE_EXECUTABLE
            } else {
                Mode::FILE
            };
            (filters.clean_file(path, &abs)?, mode)
        };
        let id = repo.write_blob(&data)?.detach();
        let stat = gix::index::fs::Metadata::from_path_no_follow(&abs)
            .ok()
            .and_then(|meta| Stat::from_fs(&meta).ok())
            .unwrap_or_default();
        state.remove_entries(|_, candidate, _| candidate.to_str().ok() == Some(path.as_str()));
        state.dangerously_push_entry(stat, id, Flags::empty(), mode, path.as_str().into());
    }
    state.remove_tree();
    state.sort_entries();
    Ok(state)
}

/// Reset the index entries for `paths` back to HEAD.
pub fn unstage(root: &Path, paths: &[String]) -> Result<()> {
    let repo = discover(root)?;
    let lock = IndexLock::acquire(&repo)?;
    let head_map = head_tree_map(&repo)?;
    let file = lock.open()?;
    let index_path = lock.path();
    let (mut state, _) = file.into_parts();
    let mut pending_inserts = Vec::new();
    let mut inserted_paths = std::collections::HashSet::new();
    for path in paths {
        validate_repo_path_in(&repo, path)?;
        if state.entries().iter().any(|entry| {
            entry.mode == Mode::COMMIT && entry.path(&state).as_bytes() == path.as_bytes()
        }) {
            anyhow::bail!("cannot unstage submodule {path}: submodule support is not implemented");
        }
        match head_map.get(path) {
            Some(entry) => {
                let mode = Mode::from_bits_truncate(entry.mode);
                if let Some(current) =
                    state.entry_mut_by_path_and_stage(path.as_str().into(), Stage::Unconflicted)
                {
                    current.id = entry.oid;
                    current.mode = mode;
                    current.stat = Stat::default();
                } else if inserted_paths.insert(path.as_str()) {
                    pending_inserts.push((entry.oid, mode, path.as_str()));
                }
            }
            None => {
                state.remove_entries(|_, candidate, _| {
                    candidate.to_str().ok() == Some(path.as_str())
                });
            }
        }
    }
    for (oid, mode, path) in pending_inserts {
        state.dangerously_push_entry(Stat::default(), oid, Flags::empty(), mode, path.into());
    }
    state.remove_tree();
    state.sort_entries();
    lock.commit(&gix::index::File::from_state(state, index_path))?;
    Ok(())
}

/// Stage the checked paths, reset the explicitly unchecked ones out of the
/// index, then commit. Git always records the whole index, so this is what
/// makes the UI's per-file checkboxes the exact commit set.
pub fn commit_checked(
    root: &Path,
    paths: &[String],
    _excluded: &[String],
    message: &str,
    amend: bool,
) -> Result<String> {
    run_commit_hooks(root, message, amend, |message| {
        commit_checked_inner(root, paths, message, amend)
    })
}

fn commit_checked_inner(
    root: &Path,
    paths: &[String],
    message: &str,
    amend: bool,
) -> Result<String> {
    if message.trim().is_empty() {
        anyhow::bail!("commit message is empty");
    }
    let repo = discover(root)?;
    let workdir = workdir(&repo)?;
    for marker in ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        if repo.git_dir().join(marker).exists() {
            anyhow::bail!(
                "cannot commit while {marker} exists: merge/cherry-pick/revert sequencing is not \
                 implemented"
            );
        }
    }
    for marker in ["rebase-merge", "rebase-apply"] {
        if repo.git_dir().join(marker).exists() {
            anyhow::bail!("cannot commit during a rebase: rebase is not implemented");
        }
    }
    let lock = IndexLock::acquire(&repo)?;
    let index_path = lock.path();
    let old_index = std::fs::read(&index_path).ok();
    let index_file = lock.open()?;
    let (mut real_state, _) = index_file.into_parts();
    if real_state
        .entries()
        .iter()
        .any(|entry| entry.mode == Mode::COMMIT)
    {
        anyhow::bail!(
            "cannot commit while submodules are present: submodule support is not implemented"
        );
    }

    // Build the commit tree from HEAD plus only the checked worktree paths.
    // The real index is never staged/un-staged, so previously staged files
    // outside the checked set keep their index state (stable partial commit).
    let mut tree_map = head_tree_map(&repo)?;
    let mut filters = crate::filter::FilterContext::new(&repo)?;
    for path in paths {
        validate_repo_path_in(&repo, path)?;
        let abs = safe_worktree_join(&workdir, path)?;
        let meta = match std::fs::symlink_metadata(&abs) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                tree_map.remove(path);
                continue;
            }
            Err(err) => return Err(anyhow::anyhow!("cannot stat {path}: {err}")),
        };
        let (data, mode) = if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&abs)?;
            (target.to_string_lossy().into_owned().into_bytes(), 0o120000)
        } else if meta.is_dir() {
            anyhow::bail!("{path} is a directory; directory commits are not supported");
        } else if !meta.is_file() {
            anyhow::bail!("{path} is not a regular file; refusing to commit it");
        } else {
            let lfs = filters.filter_driver(path)?.as_deref() == Some("lfs");
            if !lfs && meta.len() > crate::MAX_STAGE_BYTES {
                anyhow::bail!(
                    "{path} is too large to commit ({:.1} MiB, limit {:.0} MiB); configure filter=lfs for large files",
                    meta.len() as f64 / (1024.0 * 1024.0),
                    crate::MAX_STAGE_BYTES as f64 / (1024.0 * 1024.0)
                );
            }
            use std::os::unix::fs::PermissionsExt;
            let mode = if meta.permissions().mode() & 0o111 != 0 {
                0o100755
            } else {
                0o100644
            };
            (filters.clean_file(path, &abs)?, mode)
        };
        let oid = repo.write_blob(&data)?.detach();
        tree_map.insert(path.clone(), TreeEntry { oid, mode });
    }
    let temp_state = index_state_from_tree(&repo, &tree_map);
    let tree = write_tree_from_index(&repo, &temp_state)?;

    let head = repo.head_id().ok().map(|id| id.detach());
    let parents: Vec<ObjectId> = if amend {
        match head {
            Some(head) => repo
                .find_commit(head)?
                .parent_ids()
                .map(|parent| parent.detach())
                .collect(),
            None => anyhow::bail!("cannot amend: repository has no commits"),
        }
    } else {
        head.into_iter().collect()
    };
    let subject: String = message.lines().next().unwrap_or("").trim().to_string();
    let new_commit = repo.new_commit(message, tree, parents).map_err(|err| {
        anyhow::anyhow!("cannot create commit: {err}. Check user.name/user.email in Git config")
    })?;
    let new_id = new_commit.id().detach();
    let expected = if amend {
        PreviousValue::MustExistAndMatch(Target::Object(
            head.ok_or_else(|| anyhow::anyhow!("cannot amend without HEAD"))?,
        ))
    } else {
        match head {
            Some(head) => PreviousValue::MustExistAndMatch(Target::Object(head)),
            None => PreviousValue::MustNotExist,
        }
    };

    // Make the checked paths clean relative to the new HEAD while leaving
    // every other index entry (including staged files) exactly as it was.
    let mut pending_inserts = Vec::new();
    let mut inserted_paths = std::collections::HashSet::new();
    for path in paths {
        validate_repo_path_in(&repo, path)?;
        let committed = tree_map.get(path);
        let existing =
            real_state.entry_index_by_path_and_stage(path.as_str().into(), Stage::Unconflicted);
        match (committed, existing) {
            (Some(entry), Some(index)) => {
                let current = &mut real_state.entries_mut()[index];
                current.id = entry.oid;
                current.mode = Mode::from_bits_truncate(entry.mode);
                current.stat = Stat::default();
            }
            (Some(entry), None) => {
                if inserted_paths.insert(path.as_str()) {
                    pending_inserts.push((
                        entry.oid,
                        Mode::from_bits_truncate(entry.mode),
                        path.as_str(),
                    ));
                }
            }
            (None, Some(index)) => {
                real_state.remove_entry_at_index(index);
            }
            (None, None) => {}
        }
    }
    for (oid, mode, path) in pending_inserts {
        real_state.dangerously_push_entry(Stat::default(), oid, Flags::empty(), mode, path.into());
    }
    real_state.remove_tree();
    real_state.sort_entries();
    lock.commit(&gix::index::File::from_state(real_state, index_path))?;

    // Publish HEAD only after the index is durable. A failed ref update must
    // not leave the checked paths looking committed in the index.
    let name: FullName = "HEAD".try_into()?;
    let mut edit = RefEdit::update(
        name,
        new_id,
        expected,
        format!("commit{}: {subject}", if amend { " (amend)" } else { "" }),
    );
    edit.deref = true;
    if let Err(error) = repo.edit_reference(edit) {
        restore_index(&repo, old_index);
        return Err(error.into());
    }
    Ok(new_id.to_string())
}

/// Commit the index (optionally amending HEAD), running the standard commit
/// hooks in git's order.
pub fn commit(root: &Path, message: &str, amend: bool) -> Result<String> {
    run_commit_hooks(root, message, amend, |message| {
        commit_inner(root, message, amend)
    })
}

fn run_commit_hooks<T>(
    root: &Path,
    message: &str,
    amend: bool,
    create: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    if message.trim().is_empty() {
        anyhow::bail!("commit message is empty");
    }
    let repo = discover(root)?;
    let git_dir = repo.git_dir().to_path_buf();
    let head = repo.head_id().ok().map(|id| id.detach());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or(0);
    let message_path = git_dir.join(format!(
        ".lazecode-commit-msg-{}-{nanos}",
        std::process::id()
    ));
    std::fs::write(&message_path, message)?;
    let message_arg = message_path.to_string_lossy().into_owned();
    let result = (|| {
        crate::hooks::run(root, "pre-commit", &[], None)?;
        let mut prepare_args: Vec<String> = vec![message_arg.clone()];
        if amend {
            prepare_args.push("commit".to_string());
            if let Some(head) = head {
                prepare_args.push(head.to_string());
            }
        } else {
            prepare_args.push("message".to_string());
        }
        let prepare_refs: Vec<&str> = prepare_args.iter().map(String::as_str).collect();
        crate::hooks::run(root, "prepare-commit-msg", &prepare_refs, None)?;
        crate::hooks::run(root, "commit-msg", &[message_arg.as_str()], None)?;
        let edited = std::fs::read_to_string(&message_path)?;
        if edited.trim().is_empty() {
            anyhow::bail!("commit message is empty after commit-msg hook");
        }
        let created = create(&edited)?;
        if let Err(error) = crate::hooks::run(root, "post-commit", &[], None) {
            log::warn!("post-commit hook reported an error: {error}");
        }
        Ok(created)
    })();
    let _ = std::fs::remove_file(&message_path);
    result
}

/// Commit the index (optionally amending HEAD).
fn commit_inner(root: &Path, message: &str, amend: bool) -> Result<String> {
    if message.trim().is_empty() {
        anyhow::bail!("commit message is empty");
    }
    let repo = discover(root)?;
    for marker in ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        if repo.git_dir().join(marker).exists() {
            anyhow::bail!(
                "cannot commit while {marker} exists: merge/cherry-pick/revert sequencing is not \
                 implemented"
            );
        }
    }
    for marker in ["rebase-merge", "rebase-apply"] {
        if repo.git_dir().join(marker).exists() {
            anyhow::bail!("cannot commit during a rebase: rebase is not implemented");
        }
    }
    let file = open_index(&repo)?;
    let (state, _) = file.into_parts();
    if state
        .entries()
        .iter()
        .any(|entry| entry.mode == Mode::COMMIT)
    {
        anyhow::bail!(
            "cannot commit while submodules are present: submodule support is not implemented"
        );
    }
    let tree = write_tree_from_index(&repo, &state)?;
    let head = repo.head_id().ok().map(|id| id.detach());
    let parents: Vec<ObjectId> = if amend {
        match head {
            Some(head) => repo
                .find_commit(head)?
                .parent_ids()
                .map(|parent| parent.detach())
                .collect(),
            None => anyhow::bail!("cannot amend: repository has no commits"),
        }
    } else {
        head.into_iter().collect()
    };
    let subject: String = message.lines().next().unwrap_or("").trim().to_string();
    let new_commit = repo
        .new_commit(message, tree, parents.clone())
        .map_err(|err| {
            anyhow::anyhow!("cannot create commit: {err}. Check user.name/user.email in Git config")
        })?;
    let new_id = new_commit.id().detach();
    let expected = if amend {
        PreviousValue::MustExistAndMatch(Target::Object(
            head.ok_or_else(|| anyhow::anyhow!("cannot amend without HEAD"))?,
        ))
    } else {
        match head {
            Some(head) => PreviousValue::MustExistAndMatch(Target::Object(head)),
            None => PreviousValue::MustNotExist,
        }
    };
    let name: FullName = "HEAD".try_into()?;
    let mut edit = RefEdit::update(
        name,
        new_id,
        expected,
        format!("commit{}: {subject}", if amend { " (amend)" } else { "" }),
    );
    edit.deref = true;
    repo.edit_reference(edit)?;
    Ok(new_id.to_string())
}

fn head_branch_name(repo: &gix::Repository) -> Option<String> {
    repo.head()
        .ok()
        .and_then(|head| head.referent_name().map(|name| name.shorten().to_string()))
}

pub fn create_branch(root: &Path, name: &str, checkout: bool) -> Result<()> {
    create_branch_from(root, name, None, checkout)
}

/// Create a branch at `start_point` (HEAD when empty). `start_point` accepts
/// a local branch, remote-tracking branch, tag or commit hash.
pub fn create_branch_from(
    root: &Path,
    name: &str,
    start_point: Option<&str>,
    checkout: bool,
) -> Result<()> {
    let name = name.trim();
    if name.is_empty() {
        anyhow::bail!("branch name is empty");
    }
    let repo = discover(root)?;
    let target = match start_point.map(str::trim).filter(|value| !value.is_empty()) {
        Some("HEAD") | None => repo.head_id()?.detach(),
        Some(spec) => resolve_start_point(&repo, spec)?,
    };
    if checkout {
        let snapshot = crate::status::snapshot(root)?;
        if snapshot.has_tracked_changes() {
            anyhow::bail!("cannot switch branches: the worktree has staged or unstaged changes");
        }
    }
    create_local_ref(&repo, name, target, start_point.unwrap_or("HEAD"))?;
    if checkout {
        if let Err(error) = checkout_branch(root, name) {
            // Do not leave behind a branch the user never got to use.
            let _ = repo.edit_reference(RefEdit::delete(
                format!("refs/heads/{name}").try_into()?,
                PreviousValue::MustExist,
            ));
            return Err(error);
        }
    }
    Ok(())
}

fn create_local_ref(
    repo: &gix::Repository,
    name: &str,
    target: ObjectId,
    source: &str,
) -> Result<()> {
    let full = format!("refs/heads/{name}");
    let full_name: FullName = full.as_str().try_into()?;
    let edit = RefEdit::update(
        full_name,
        target,
        PreviousValue::MustNotExist,
        format!("branch: Created from {source}"),
    );
    repo.edit_reference(edit)?;
    Ok(())
}

fn resolve_start_point(repo: &gix::Repository, spec: &str) -> Result<ObjectId> {
    if let Ok(id) = crate::resolve_commit(repo, spec) {
        return Ok(id);
    }
    for prefix in ["refs/remotes/", "refs/tags/"] {
        let name = format!("{prefix}{spec}");
        if let Ok(mut reference) = repo.find_reference(name.as_str()) {
            if let Ok(commit) = reference.peel_to_commit() {
                return Ok(commit.id().detach());
            }
            if let Some(id) = reference.target().try_id() {
                return Ok(id.to_owned());
            }
        }
    }
    anyhow::bail!("unknown start point '{spec}'")
}

pub fn delete_branch(root: &Path, name: &str) -> Result<()> {
    delete_branch_impl(root, name, false)
}

/// Force-delete a branch, bypassing Git's merged check. Callers must have
/// shown an explicit confirmation before using this.
pub fn force_delete_branch(root: &Path, name: &str) -> Result<()> {
    delete_branch_impl(root, name, true)
}

fn delete_branch_impl(root: &Path, name: &str, force: bool) -> Result<()> {
    let name = name.trim();
    let repo = discover(root)?;
    if head_branch_name(&repo).as_deref() == Some(name) {
        anyhow::bail!("cannot delete the current branch");
    }
    if let Ok(worktrees) = crate::worktree::list_worktrees(root) {
        for wt in worktrees {
            if let Some(ref b) = wt.branch {
                if b == name {
                    anyhow::bail!(
                        "cannot delete branch '{name}': checked out in worktree '{}'",
                        wt.name
                    );
                }
            }
        }
    }
    if name.is_empty() {
        anyhow::bail!("branch name is empty");
    }
    let full = format!("refs/heads/{name}");
    let target = repo
        .find_reference(full.as_str())
        .ok()
        .and_then(|reference| reference.target().try_id().map(|id| id.to_owned()))
        .ok_or_else(|| anyhow::anyhow!("branch '{name}' does not exist"))?;
    if !force {
        let head = repo.head_id()?.detach();
        let merged = repo.merge_base(head, target)?.map(|base| base.detach()) == Some(target);
        if !merged {
            anyhow::bail!(
                "branch '{name}' is not fully merged; confirm force deletion to remove it"
            );
        }
    }
    let full_name: FullName = full.as_str().try_into()?;
    repo.edit_reference(RefEdit::delete(full_name, PreviousValue::MustExist))?;
    Ok(())
}

fn remote_tracking_parts(name: &str) -> Option<(&str, &str)> {
    let (remote, branch) = name.split_once('/')?;
    if remote.is_empty() || branch.is_empty() {
        return None;
    }
    Some((remote, branch))
}

/// Switch branches by materialising the target tree on a clean worktree, then
/// updating the index and HEAD. Refuses to run on a dirty worktree.
enum BackupKind {
    Missing,
    File { copy: PathBuf, mode: u32 },
    Symlink(PathBuf),
    Directory,
}

pub(crate) struct CheckoutBackup {
    workdir: PathBuf,
    dir: PathBuf,
    entries: Vec<(PathBuf, BackupKind)>,
    /// Paths whose type changes during this checkout; ancestor checks must
    /// skip them because they are removed or created by the checkout itself.
    switched: BTreeSet<String>,
}

impl CheckoutBackup {
    pub(crate) fn capture<'a>(
        repo: &gix::Repository,
        workdir: &Path,
        paths: impl Iterator<Item = &'a String>,
    ) -> Result<Self> {
        Self::capture_with(repo, workdir, paths, &BTreeSet::new())
    }

    pub(crate) fn capture_with<'a>(
        repo: &gix::Repository,
        workdir: &Path,
        paths: impl Iterator<Item = &'a String>,
        switched: &BTreeSet<String>,
    ) -> Result<Self> {
        let unique: std::collections::BTreeSet<&String> = paths.collect();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let dir = repo
            .git_dir()
            .join(format!("lazecode-checkout-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let mut entries = Vec::with_capacity(unique.len());
        for (index, path) in unique.into_iter().enumerate() {
            let _ = validate_repo_path_in(repo, path)?;
            let abs = Self::join(workdir, path, switched)?;
            let kind = match std::fs::symlink_metadata(&abs) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    BackupKind::Symlink(std::fs::read_link(&abs)?)
                }
                Ok(metadata) if metadata.is_file() => {
                    use std::os::unix::fs::PermissionsExt;
                    let copy = dir.join(index.to_string());
                    std::fs::copy(&abs, &copy)?;
                    BackupKind::File {
                        copy,
                        mode: metadata.permissions().mode(),
                    }
                }
                Ok(_) => BackupKind::Directory,
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(20) =>
                {
                    BackupKind::Missing
                }
                Err(error) => anyhow::bail!("cannot stat '{path}': {error}"),
            };
            entries.push((PathBuf::from(path), kind));
        }
        Ok(Self {
            workdir: workdir.to_path_buf(),
            dir,
            entries,
            switched: switched.clone(),
        })
    }

    fn join(workdir: &Path, path: &str, switched: &BTreeSet<String>) -> Result<PathBuf> {
        let relative = validate_repo_path(path)?;
        let components: Vec<_> = relative.components().collect();
        let mut current = workdir.to_path_buf();
        for (index, component) in components.iter().enumerate() {
            current.push(component.as_os_str());
            let prefix: PathBuf = components[..=index].iter().collect();
            if switched.contains(&prefix.to_string_lossy().to_string()) {
                continue;
            }
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) if index + 1 < components.len() => {
                    if metadata.file_type().is_symlink() {
                        anyhow::bail!(
                            "refusing to write through symlink {} while checking out {path}",
                            current.display()
                        );
                    }
                    if !metadata.is_dir() {
                        anyhow::bail!(
                            "{} is not a directory while checking out {path}",
                            current.display()
                        );
                    }
                }
                Ok(metadata) if metadata.is_dir() => {
                    anyhow::bail!(
                        "refusing to replace directory {} with a file",
                        current.display()
                    );
                }
                Ok(metadata) if !metadata.is_file() && !metadata.file_type().is_symlink() => {
                    anyhow::bail!("refusing to replace non-regular file {}", current.display());
                }
                Ok(_) => {}
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(20) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(workdir.join(relative))
    }

    pub(crate) fn restore(&self) -> Result<()> {
        // Pass 1 (deepest-first): remove newly created paths (`Missing`) and
        // any non-directory blocker where a backed-up directory must live.
        for (path, kind) in self.entries.iter().rev() {
            let abs = Self::join(&self.workdir, &path.to_string_lossy(), &self.switched)?;
            match kind {
                BackupKind::Missing => {
                    if let Ok(metadata) = std::fs::symlink_metadata(&abs) {
                        if metadata.is_dir() {
                            let _ = std::fs::remove_dir(&abs);
                        } else {
                            let _ = std::fs::remove_file(&abs);
                        }
                    }
                }
                BackupKind::Directory => {
                    if let Ok(metadata) = std::fs::symlink_metadata(&abs) {
                        if !metadata.is_dir() {
                            std::fs::remove_file(&abs)?;
                        }
                    }
                }
                BackupKind::File { .. } | BackupKind::Symlink(_) => {}
            }
        }
        // Pass 2 (top-down): recreate directories first, then restore files and
        // symlinks without ever following an existing symlink at the target.
        for (path, kind) in &self.entries {
            let abs = Self::join(&self.workdir, &path.to_string_lossy(), &self.switched)?;
            match kind {
                BackupKind::Missing => {}
                BackupKind::Directory => {
                    std::fs::create_dir_all(&abs)?;
                }
                BackupKind::File { copy, mode } => {
                    if let Some(parent) = abs.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    match std::fs::symlink_metadata(&abs) {
                        Ok(metadata) if metadata.file_type().is_symlink() => {
                            std::fs::remove_file(&abs)?;
                        }
                        Ok(metadata) if metadata.is_dir() => {
                            if self.switched.contains(&path.to_string_lossy().to_string()) {
                                std::fs::remove_dir_all(&abs)?;
                            } else {
                                let _ = std::fs::remove_dir(&abs);
                            }
                        }
                        _ => {}
                    }
                    std::fs::copy(copy, &abs)?;
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&abs, std::fs::Permissions::from_mode(*mode))?;
                }
                BackupKind::Symlink(target) => {
                    if let Some(parent) = abs.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    match std::fs::symlink_metadata(&abs) {
                        Ok(metadata) if metadata.is_dir() => {
                            let _ = std::fs::remove_dir_all(&abs);
                        }
                        Ok(_) => {
                            let _ = std::fs::remove_file(&abs);
                        }
                        Err(_) => {}
                    }
                    std::os::unix::fs::symlink(target, &abs)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn discard(self) {
        let _ = std::fs::remove_dir_all(self.dir);
    }
}

pub fn checkout_branch(root: &Path, name: &str) -> Result<()> {
    let name = name.trim();
    let repo = discover(root)?;
    let workdir = workdir(&repo)?;
    // A remote-tracking ref has no local branch yet: create the local
    // tracking branch, then check it out. This is what the branch tree's
    // "Checkout" action does for origin/<branch>.
    if repo
        .find_reference(format!("refs/heads/{name}").as_str())
        .is_err()
    {
        if let Some(tracking) = remote_tracking_parts(name) {
            let (remote, short) = tracking;
            let remote_ref = format!("refs/remotes/{name}");
            if let Ok(reference) = repo.find_reference(remote_ref.as_str()) {
                if repo
                    .find_reference(format!("refs/heads/{short}").as_str())
                    .is_ok()
                {
                    return checkout_branch(root, short);
                }
                let target = reference
                    .target()
                    .try_id()
                    .map(|id| id.to_owned())
                    .ok_or_else(|| anyhow::anyhow!("remote branch '{name}' has no target"))?;
                let snapshot = crate::status::snapshot(root)?;
                if snapshot.has_tracked_changes() {
                    anyhow::bail!(
                        "cannot switch branches: the worktree has staged or unstaged changes"
                    );
                }
                create_local_ref(&repo, short, target, name)?;
                if let Err(error) = checkout_branch(root, short) {
                    // Only the checkout itself justifies deleting the branch;
                    // a config failure below must never leave HEAD dangling.
                    let _ = repo.edit_reference(RefEdit::delete(
                        format!("refs/heads/{short}").try_into()?,
                        PreviousValue::MustExist,
                    ));
                    return Err(error);
                }
                if let Err(error) = crate::push::write_upstream(&repo, short, remote) {
                    // The branch is checked out and usable; losing the
                    // upstream setting is not worth a dangling HEAD or a
                    // failure the caller would read as "nothing happened".
                    log::warn!(
                        "checked out {short} but could not record upstream {remote}: {error}"
                    );
                }
                return Ok(());
            }
        }
    }
    if let Ok(worktrees) = crate::worktree::list_worktrees(root) {
        let current_workdir = workdir
            .canonicalize()
            .unwrap_or_else(|_| workdir.to_path_buf());
        for wt in worktrees {
            if wt.path != current_workdir {
                if let Some(ref b) = wt.branch {
                    if b == name {
                        anyhow::bail!(
                            "cannot checkout '{name}': already checked out in worktree '{}' ({})",
                            wt.name,
                            wt.path.display()
                        );
                    }
                }
            }
        }
    }
    let full = format!("refs/heads/{name}");
    let target_ref = repo
        .find_reference(full.as_str())
        .map_err(|_| anyhow::anyhow!("branch '{name}' does not exist"))?;
    let target_id = target_ref
        .target()
        .try_id()
        .map(|id| id.to_owned())
        .ok_or_else(|| anyhow::anyhow!("branch '{name}' has no target"))?;
    // Hold the index lock for the whole read-modify-write sequence: a
    // concurrent stage must not slip in between the dirty check and the index
    // rewrite we publish below.
    let lock = IndexLock::acquire(&repo)?;
    let snapshot = crate::status::snapshot(&workdir)?;
    if snapshot.has_tracked_changes() {
        anyhow::bail!("cannot switch branches: the worktree has staged or unstaged changes");
    }
    let target_tree = repo.find_commit(target_id)?.tree()?;
    if crate::tree::tree_has_gitlinks(&repo, target_tree)? {
        anyhow::bail!("cannot switch branches: submodules are not supported");
    }
    if let Ok(head) = repo.head() {
        if !head.is_unborn() && crate::tree::tree_has_gitlinks(&repo, repo.head_tree()?)? {
            anyhow::bail!("cannot switch branches: submodules are not supported");
        }
    }
    let target_map = commit_tree_map(&repo, target_id)?;
    let head_map = head_tree_map(&repo)?;
    let old_index = lock.open()?;
    if old_index
        .entries()
        .iter()
        .any(|entry| entry.mode == Mode::COMMIT)
    {
        anyhow::bail!("cannot switch branches: submodules are not supported");
    }
    let old_map = index_map(&old_index);

    // A tracked file can become a directory (and vice versa). Those paths
    // must not trip the ancestor/overwrite guards: the checkout removes the
    // old files first, but only when everything inside a replaced directory
    // is tracked, so untracked content is never discarded.
    let old_paths: BTreeSet<String> = old_map.keys().cloned().collect();
    let mut owned: BTreeSet<String> = old_map.keys().chain(head_map.keys()).cloned().collect();
    let switched =
        plan_file_directory_switches(&workdir, &old_paths, &mut owned, target_map.keys())?;
    for path in target_map.keys().chain(old_map.keys()) {
        ensure_safe_ancestors_ignoring(&workdir, path, &switched)?;
    }
    ensure_no_untracked_overwrite(&workdir, &target_map, |path| owned.contains(path))?;

    let backup = CheckoutBackup::capture_with(
        &repo,
        &workdir,
        old_map.keys().chain(target_map.keys()),
        &switched,
    )?;
    let old_index_bytes = std::fs::read(repo.index_path()).ok();
    let old_head = repo
        .head_id()
        .ok()
        .map(|id| id.to_string())
        .unwrap_or_else(|| "0".repeat(40));
    let checkout_name: FullName = full.as_str().try_into()?;
    let result = (|| -> Result<()> {
        for path in old_map.keys() {
            if target_map.contains_key(path) {
                continue;
            }
            let relative = validate_repo_path_in(&repo, path)?;
            let abs = workdir.join(&relative);
            match std::fs::symlink_metadata(&abs) {
                Ok(metadata) if metadata.is_dir() && switched.contains(path) => {
                    std::fs::remove_dir_all(&abs)?;
                    remove_empty_parents(&workdir, &relative);
                }
                Ok(metadata) if metadata.is_dir() => {
                    anyhow::bail!(
                        "refusing to remove directory {} while switching branches",
                        abs.display()
                    );
                }
                Ok(_) => {
                    std::fs::remove_file(&abs)?;
                    remove_empty_parents(&workdir, &relative);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => anyhow::bail!("cannot remove {}: {err}", abs.display()),
            }
        }
        for path in target_map.keys() {
            safe_worktree_join(&workdir, path)?;
        }
        materialize_tree(&repo, &target_map)?;
        let state = index_state_from_tree(&repo, &target_map);
        let index_file = gix::index::File::from_state(state, lock.path());
        lock.commit(&index_file)?;

        let message = format!("checkout: moving to {checkout_name}");
        let mut edit = RefEdit::update(
            "HEAD".try_into()?,
            Target::Symbolic(checkout_name.clone()),
            PreviousValue::Any,
            message,
        );
        edit.deref = false;
        repo.edit_reference(edit)?;
        Ok(())
    })();
    if let Err(error) = result {
        if let Err(restore_error) = backup.restore() {
            log::error!("checkout rollback failed: {restore_error}");
        }
        restore_index(&repo, old_index_bytes);
        return Err(error);
    }
    backup.discard();
    let new_head = target_id.to_string();
    if let Err(error) = crate::hooks::run(root, "post-checkout", &[&old_head, &new_head, "1"], None)
    {
        log::warn!("post-checkout hook reported an error: {error}");
    }
    Ok(())
}

#[allow(dead_code)]
fn _blob(repo: &gix::Repository, id: ObjectId) -> Vec<u8> {
    blob_bytes(repo, id).unwrap_or_default()
}

/// Move every `branch.<from>.*` value to `branch.<to>.*` in `.git/config`.
/// Returns the previous config bytes so a failed ref transaction can restore
/// the file. Git stores `remote`/`merge` (and rebase/description) here; losing
/// them on rename silently detaches the branch from its upstream.
fn rename_branch_config(repo: &gix::Repository, from: &str, to: &str) -> Result<Option<Vec<u8>>> {
    let path = repo.common_dir().join("config");
    let old = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut config =
        gix::config::File::from_path_no_includes(path.clone(), gix::config::Source::Local)?;
    let values: Vec<(String, Vec<gix::bstr::BString>)> = {
        let Some(mut sections) = config.sections_by_name("branch") else {
            return Ok(None);
        };
        let Some(section) = sections.find(|section| {
            section
                .header()
                .subsection_name()
                .map(|name| name.to_str().ok() == Some(from))
                .unwrap_or(false)
        }) else {
            return Ok(None);
        };
        let names: Vec<String> = section.value_names().collect();
        names
            .into_iter()
            .map(|name| {
                let values = section.values(&name);
                (name, values)
            })
            .collect()
    };
    config.remove_section("branch", from);
    {
        let mut target = config.new_section("branch", to)?;
        for (name, values) in values {
            for value in values {
                target.push(name.as_str(), value.as_bstr())?;
            }
        }
    }
    let mut bytes = Vec::new();
    config.write_to(&mut bytes)?;
    lazecode_fs::file::write_atomic(&path, &bytes)?;
    Ok(Some(old))
}

/// Rename a local branch in place (`branch -m`). Refuses if the target exists.
/// Every ref edit is prepared in one transaction, so a failed lock on any of
/// them leaves the old branch, the new branch and HEAD untouched.
pub fn rename_branch(root: &Path, from: &str, to: &str) -> Result<String> {
    let from = from.trim();
    let to = to.trim();
    if to.is_empty() {
        anyhow::bail!("new branch name is empty");
    }
    let from_full: FullName = format!("refs/heads/{from}").as_str().try_into()?;
    let to_full: FullName = format!("refs/heads/{to}").as_str().try_into()?;
    let repo = discover(root)?;
    let reference = repo
        .find_reference(from_full.as_bstr())
        .map_err(|_| anyhow::anyhow!("branch '{from}' does not exist"))?;
    if repo.try_find_reference(to_full.as_bstr())?.is_some() {
        anyhow::bail!("branch '{to}' already exists");
    }
    let target = reference
        .target()
        .try_id()
        .map(|id| id.to_owned())
        .ok_or_else(|| anyhow::anyhow!("branch '{from}' has no target"))?;
    // Other worktrees carry their own HEAD symref; renaming a branch checked out
    // elsewhere would leave that worktree pointing at a deleted ref.
    let current_workdir = repo
        .workdir()
        .map(|dir| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
    if let Ok(worktrees) = crate::worktree::list_worktrees(root) {
        for wt in worktrees {
            let wt_canon = std::fs::canonicalize(&wt.path).unwrap_or_else(|_| wt.path.clone());
            if current_workdir.as_ref() != Some(&wt_canon) && wt.branch.as_deref() == Some(from) {
                anyhow::bail!(
                    "cannot rename branch '{from}': checked out in worktree '{}'",
                    wt.name
                );
            }
        }
    }
    let log = format!("branch: renamed {from} to {to}");
    let mut edits = vec![
        RefEdit::update(
            to_full.clone(),
            Target::Object(target),
            PreviousValue::MustNotExist,
            log.as_str(),
        ),
        RefEdit::delete(from_full, PreviousValue::MustExist),
    ];
    // HEAD points at the old branch name; retarget it when we renamed the
    // currently checked-out branch.
    if head_branch_name(&repo).as_deref() == Some(from) {
        let mut edit = RefEdit::update(
            "HEAD".try_into()?,
            Target::Symbolic(to_full),
            PreviousValue::Any,
            format!("branch: updated HEAD to {to}").as_str(),
        );
        edit.deref = false;
        edits.push(edit);
    }
    let previous_config = rename_branch_config(&repo, from, to)?;
    if let Err(error) = repo.edit_references(edits) {
        if let Some(bytes) = previous_config {
            let config_path = repo.common_dir().join("config");
            if let Err(restore_error) = lazecode_fs::file::write_atomic(&config_path, &bytes) {
                log::error!("branch config rollback failed: {restore_error}");
            }
        }
        return Err(error.into());
    }
    Ok(to.to_string())
}

/// Create a tag at `commit` (HEAD when empty). Only lightweight tags are
/// written in this pass; annotated tags are a M6 item.
pub fn create_tag(root: &Path, name: &str, commit: &str, _message: Option<&str>) -> Result<()> {
    let name = name.trim();
    if name.is_empty() {
        anyhow::bail!("tag name is empty");
    }
    if name.contains("..") || name.starts_with('-') {
        anyhow::bail!("unsuitable tag name '{name}'");
    }
    let repo = discover(root)?;
    let target = if commit.trim().is_empty() {
        repo.head_id()?.detach()
    } else {
        crate::resolve_commit(&repo, commit.trim())?
    };
    let full: FullName = format!("refs/tags/{name}").as_str().try_into()?;
    if repo.try_find_reference(full.as_bstr())?.is_some() {
        anyhow::bail!("tag '{name}' already exists");
    }
    repo.edit_reference(RefEdit::update(
        full,
        target,
        PreviousValue::MustNotExist,
        "tag: created (lightweight)",
    ))?;
    Ok(())
}

/// Delete a tag ref in the local repository.
pub fn delete_tag(root: &Path, name: &str) -> Result<()> {
    let name = name.trim();
    let full: FullName = format!("refs/tags/{name}").as_str().try_into()?;
    let repo = discover(root)?;
    repo.edit_reference(RefEdit::delete(full, PreviousValue::MustExist))?;
    Ok(())
}

/// Apply a unified patch to the worktree (or index with `cached`) after a
/// `git apply --check` dry run. `git` is used for `add -p`-style hunk staging.
pub fn apply_patch(root: &Path, patch: &str, cached: bool, reverse: bool) -> Result<()> {
    if patch.trim().is_empty() {
        anyhow::bail!("patch is empty");
    }
    if patch.len() > 16 * 1024 * 1024 {
        anyhow::bail!("patch is too large (limit 16 MiB)");
    }
    let patch = if patch.ends_with('\n') {
        patch.to_string()
    } else {
        format!("{patch}\n")
    };
    let repo = discover(root)?;
    let worktree = workdir(&repo)?;
    let files = crate::patch::parse(&patch)?;

    enum Update {
        Delete,
        Write { data: Vec<u8>, mode: u32 },
    }
    struct Planned {
        path: String,
        update: Update,
    }
    let mut planned = Vec::with_capacity(files.len());

    if cached {
        let lock = IndexLock::acquire(&repo)?;
        let index = lock.open()?;
        for file in &files {
            let (path, create, delete) = file.operation(reverse)?;
            let relative = validate_repo_path_in(&repo, path)?;
            let path = relative.to_string_lossy().to_string();
            let entry = index.entry_by_path(path.as_str().into());
            if create && entry.is_some() {
                anyhow::bail!("patch creates '{path}', which already exists in the index");
            }
            if !create && entry.is_none() {
                anyhow::bail!("patch modifies '{path}', which is not in the index");
            }
            let old = entry
                .map(|entry| blob_bytes(&repo, entry.id))
                .transpose()?
                .unwrap_or_default();
            let data = crate::patch::apply(&old, file, reverse)?;
            if delete && !data.is_empty() {
                anyhow::bail!("deletion patch for '{path}' does not remove the whole file");
            }
            let mode = file
                .mode(reverse)
                .or_else(|| entry.map(|entry| entry.mode.bits()))
                .unwrap_or(0o100644);
            planned.push(Planned {
                path,
                update: if delete {
                    Update::Delete
                } else {
                    Update::Write { data, mode }
                },
            });
        }
        // Validate file/directory switches against the whole index. The index
        // cannot hold both `foo` and `foo/bar`; writing such a state produces
        // an invalid tree.
        let existing_paths: BTreeSet<String> = index
            .entries()
            .iter()
            .filter_map(|entry| {
                entry
                    .path(&index)
                    .to_str()
                    .ok()
                    .map(|path| path.to_string())
            })
            .collect();
        let deleted_paths: BTreeSet<&str> = planned
            .iter()
            .filter(|item| matches!(item.update, Update::Delete))
            .map(|item| item.path.as_str())
            .collect();
        let written_paths: BTreeSet<&str> = planned
            .iter()
            .filter(|item| matches!(item.update, Update::Write { .. }))
            .map(|item| item.path.as_str())
            .collect();
        for item in &planned {
            if !matches!(item.update, Update::Write { .. }) {
                continue;
            }
            let mut split = 0usize;
            while let Some(offset) = item.path[split..].find('/') {
                let end = split + offset;
                let ancestor = &item.path[..end];
                if (existing_paths.contains(ancestor) && !deleted_paths.contains(ancestor))
                    || written_paths.contains(ancestor)
                {
                    anyhow::bail!("patch writes '{}' beneath file '{ancestor}'", item.path);
                }
                split = end + 1;
            }
            let prefix = format!("{}/", item.path);
            if existing_paths
                .range(prefix.clone()..)
                .take_while(|path| path.starts_with(&prefix))
                .any(|path| !deleted_paths.contains(path.as_str()))
            {
                anyhow::bail!(
                    "patch writes file '{}' over indexed directory entries",
                    item.path
                );
            }
        }
        let index_path = lock.path();
        let (mut state, _) = index.into_parts();
        for item in planned {
            state.remove_entries(|_, candidate, _| {
                candidate
                    .to_str()
                    .map(|path| path == item.path)
                    .unwrap_or(false)
            });
            if let Update::Write { data, mode } = item.update {
                let oid = repo.write_blob(&data)?.detach();
                state.dangerously_push_entry(
                    Stat::default(),
                    oid,
                    Flags::empty(),
                    Mode::from_bits_truncate(mode),
                    item.path.as_str().into(),
                );
            }
        }
        state.remove_tree();
        state.sort_entries();
        lock.commit(&gix::index::File::from_state(state, index_path))?;
        return Ok(());
    }

    // Shelf patches are generated from canonical blobs, so compare and apply
    // them to cleaned bytes, then convert the result back for the worktree.
    let mut filters = crate::filter::FilterContext::new(&repo)?;
    // Plain regular files this patch deletes. A create like `foo/bar` can
    // legitimately sit behind a tracked file `foo` removed by the same patch,
    // whereas a symlink `foo` must still trip the ancestor guard.
    let mut deleted_plain_files: BTreeSet<String> = BTreeSet::new();
    for file in &files {
        let (path, _, delete) = file.operation(reverse)?;
        if delete {
            let relative = validate_repo_path_in(&repo, path)?;
            let rel = relative.to_string_lossy().to_string();
            if ensure_safe_ancestors(&worktree, &rel).is_ok()
                && std::fs::symlink_metadata(worktree.join(&relative))
                    .is_ok_and(|meta| meta.file_type().is_file())
            {
                deleted_plain_files.insert(rel);
            }
        }
    }
    for file in &files {
        let (path, create, delete) = file.operation(reverse)?;
        let relative = validate_repo_path_in(&repo, path)?;
        let path = relative.to_string_lossy().to_string();
        ensure_safe_ancestors_ignoring(&worktree, &path, &deleted_plain_files)?;
        let abs = worktree.join(&relative);
        let metadata = std::fs::symlink_metadata(&abs);
        if create && metadata.is_ok() {
            anyhow::bail!("patch creates '{path}', which already exists");
        }
        if !create && metadata.is_err() {
            anyhow::bail!("patch modifies '{path}', which does not exist");
        }
        let (old, old_mode) = match &metadata {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let target = std::fs::read_link(&abs)?;
                (target.to_string_lossy().into_owned().into_bytes(), 0o120000)
            }
            Ok(metadata) if metadata.is_file() => {
                use std::os::unix::fs::PermissionsExt;
                let mode = if metadata.permissions().mode() & 0o111 != 0 {
                    0o100755
                } else {
                    0o100644
                };
                let canonical = if filters.filter_driver(&path)?.as_deref() == Some("lfs") {
                    filters.clean_file(&path, &abs)?
                } else {
                    filters.clean(&path, std::fs::read(&abs)?)?
                };
                (canonical, mode)
            }
            Ok(_) => anyhow::bail!("patch target '{path}' is not a regular file"),
            Err(_) if create => (Vec::new(), 0o100644),
            Err(error) => anyhow::bail!("cannot stat '{path}': {error}"),
        };
        let data = crate::patch::apply(&old, file, reverse)?;
        if delete && !data.is_empty() {
            anyhow::bail!("deletion patch for '{path}' does not remove the whole file");
        }
        let mode = file.mode(reverse).unwrap_or(old_mode);
        let data = if delete || mode == 0o120000 {
            data
        } else {
            let oid = repo.write_blob(&data)?.detach().to_string();
            filters.smudge(&path, &oid, data)?
        };
        planned.push(Planned {
            path,
            update: if delete {
                Update::Delete
            } else {
                Update::Write { data, mode }
            },
        });
    }

    let paths: Vec<String> = planned.iter().map(|item| item.path.clone()).collect();
    let old_paths: BTreeSet<String> = paths.iter().cloned().collect();
    let mut owned = old_paths.clone();
    let target_paths: Vec<String> = planned
        .iter()
        .filter(|item| matches!(item.update, Update::Write { .. }))
        .map(|item| item.path.clone())
        .collect();
    let switched =
        plan_file_directory_switches(&worktree, &old_paths, &mut owned, target_paths.iter())?;
    for path in &paths {
        ensure_safe_ancestors_ignoring(&worktree, path, &switched)?;
    }
    let backup = CheckoutBackup::capture_with(&repo, &worktree, paths.iter(), &switched)?;
    let result = (|| -> Result<()> {
        // Delete first: a file→directory switch cannot create `foo/bar`
        // while `foo` is still a file, and a directory→file switch cannot
        // write `foo` while the directory is non-empty.
        for item in &planned {
            if !matches!(item.update, Update::Delete) {
                continue;
            }
            let abs = safe_worktree_join(&worktree, &item.path)?;
            std::fs::remove_file(&abs)?;
            remove_empty_parents(&worktree, Path::new(&item.path));
        }
        for item in &planned {
            let Update::Write { data, mode } = &item.update else {
                continue;
            };
            let abs = safe_worktree_join(&worktree, &item.path)?;
            if let Some(parent) = abs.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if *mode == 0o120000 {
                let _ = std::fs::remove_file(&abs);
                std::os::unix::fs::symlink(String::from_utf8_lossy(data).to_string(), &abs)?;
                continue;
            }
            lazecode_fs::file::write_atomic(&abs, data)?;
            use std::os::unix::fs::PermissionsExt;
            let perms = if *mode & 0o111 != 0 { 0o755 } else { 0o644 };
            std::fs::set_permissions(&abs, std::fs::Permissions::from_mode(perms))?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        if let Err(restore_error) = backup.restore() {
            log::error!("patch rollback failed: {restore_error}");
        }
        return Err(error);
    }
    backup.discard();
    Ok(())
}

/// Initialize a new Git repository at `root`.
pub fn git_init(root: &Path) -> Result<()> {
    std::fs::create_dir_all(root)?;
    gix::init(root).map_err(|err| anyhow::anyhow!("git init failed: {err}"))?;
    Ok(())
}

/// Return the worktree paths that must be moved to the Trash before
/// `discard_file_changes` can safely operate on `rel_path`.
///
/// A path with no HEAD entry is untracked/staged-new: moving it to Trash first
/// keeps discard recoverable. For a mixed directory, only staged-new index
/// entries under it are returned; untracked siblings are already preserved by
/// `discard_file_changes`.
pub fn paths_to_trash_before_discard(root: &Path, rel_path: &str) -> Result<Vec<String>> {
    let repo = discover(root)?;
    let workdir = workdir(&repo)?;
    let relative = validate_repo_path_in(&repo, rel_path)?;
    let rel_path = relative.to_string_lossy().to_string();
    ensure_safe_ancestors(&workdir, &rel_path)?;
    let prefix = format!("{rel_path}/");
    let head_map = head_tree_map(&repo)?;
    let head_matches = head_map
        .keys()
        .any(|path| path == &rel_path || path.starts_with(&prefix));
    let lock = IndexLock::acquire(&repo)?;
    let opened = lock.open()?;
    let mut index_under: Vec<String> = opened
        .entries()
        .iter()
        .filter_map(|entry| {
            entry
                .path(&opened)
                .to_str()
                .ok()
                .filter(|path| *path == rel_path || path.starts_with(&prefix))
                .map(str::to_string)
        })
        .collect();
    if !head_matches {
        if let Ok(metadata) = std::fs::symlink_metadata(workdir.join(&relative)) {
            if metadata.is_dir() && !index_under.is_empty() {
                for indexed in &index_under {
                    ensure_safe_ancestors(&workdir, indexed)?;
                }
                return Ok(index_under);
            }
            return Ok(vec![rel_path]);
        }
    } else {
        index_under.retain(|path| !head_map.contains_key(path));
    }
    for indexed in &index_under {
        ensure_safe_ancestors(&workdir, indexed)?;
    }
    Ok(index_under)
}

/// Discard changes for a file or directory (rollback to HEAD or delete untracked).
pub fn discard_file_changes(root: &Path, rel_path: &str) -> Result<()> {
    let repo = discover(root)?;
    let workdir = workdir(&repo)?;
    let relative = validate_repo_path_in(&repo, rel_path)?;
    let rel_path = relative.to_string_lossy().to_string();
    let head_map = head_tree_map(&repo)?;
    let lock = IndexLock::acquire(&repo)?;
    let index_path = lock.path();
    let opened = lock.open()?;
    let prefix = format!("{rel_path}/");
    let index_paths: Vec<String> = opened
        .entries()
        .iter()
        .filter_map(|entry| {
            entry
                .path(&opened)
                .to_str()
                .ok()
                .filter(|path| *path == rel_path || path.starts_with(&prefix))
                .map(str::to_string)
        })
        .collect();
    let head_matches: TreeMap = head_map
        .iter()
        .filter(|(path, _)| *path == &rel_path || path.starts_with(&prefix))
        .map(|(path, entry)| (path.clone(), *entry))
        .collect();
    let mut state = if !head_matches.is_empty() {
        // Delete any staged/newly tracked paths under `rel_path` that were not in HEAD.
        let (mut old_state, _) = opened.into_parts();
        let to_remove: Vec<String> = index_paths
            .iter()
            .filter(|candidate| !head_matches.contains_key(candidate.as_str()))
            .cloned()
            .collect();
        for stale in &to_remove {
            let abs = safe_worktree_join(&workdir, stale)?;
            if let Ok(meta) = std::fs::symlink_metadata(&abs) {
                if meta.is_dir() {
                    let _ = std::fs::remove_dir_all(&abs);
                } else {
                    let _ = std::fs::remove_file(&abs);
                }
            }
            remove_empty_parents(&workdir, Path::new(stale));
        }
        if !to_remove.is_empty() {
            old_state.remove_entries(|_, candidate, _| {
                candidate
                    .to_str()
                    .is_ok_and(|c| to_remove.iter().any(|item| item == c))
            });
        }
        materialize_tree(&repo, &head_matches)?;
        let restore_paths: Vec<String> = head_matches.keys().cloned().collect();
        let file = gix::index::File::from_state(old_state, index_path.clone());
        stage_state(&repo, &workdir, file, &restore_paths)?
    } else {
        ensure_safe_ancestors(&workdir, &rel_path)?;
        let full = workdir.join(&relative);
        let to_remove = index_paths;
        if let Ok(metadata) = std::fs::symlink_metadata(&full) {
            if metadata.is_dir() {
                // Only remove worktree files that are actually indexed under
                // this path; untracked siblings must survive a discard.
                for stale in &to_remove {
                    let abs = safe_worktree_join(&workdir, stale)?;
                    if let Ok(meta) = std::fs::symlink_metadata(&abs) {
                        if meta.is_dir() {
                            let _ = std::fs::remove_dir(&abs);
                        } else {
                            std::fs::remove_file(&abs)?;
                        }
                    }
                    // The caller may already have moved staged-new files to
                    // Trash, so prune now-empty directories even when `abs` is
                    // already gone.
                    remove_empty_parents(&workdir, Path::new(stale));
                }
                if to_remove.is_empty() {
                    // No indexed entry belongs under this path: the caller is
                    // discarding a wholly untracked directory, so remove its
                    // content. Mixed directories keep untracked siblings above.
                    std::fs::remove_dir_all(&full)?;
                }
            } else {
                std::fs::remove_file(&full)?;
            }
        }
        let (mut state, _) = opened.into_parts();
        state.remove_entries(|_, candidate, _| {
            candidate
                .to_str()
                .map(|candidate| candidate == rel_path || candidate.starts_with(&prefix))
                .unwrap_or(false)
        });
        state
    };
    state.remove_tree();
    state.sort_entries();
    lock.commit(&gix::index::File::from_state(state, index_path))?;
    Ok(())
}
