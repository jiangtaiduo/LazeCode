//! Recorded filesystem & cross-file operations backed by the per-project
//! [`WorkspaceOperationHistory`] and persistent [`LocalHistoryStore`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::local_history::{
    HistoryActionKind, LocalHistoryStore, PendingHistoryChange, SnapshotState,
    MAX_HISTORY_FILE_BYTES,
};
use crate::op_history::{
    ClosedTabRecord, CopiedSnapshot, DeletedEntrySnapshot, DeletedSnapshot, MultiFileEditSnapshot,
    PathMove, WorkspaceActionKind, WorkspaceOperationEntry, MAX_CLOSED_TABS,
    MAX_INLINE_DELETE_BYTES,
};
use crate::settings::canonical;

use super::*;

impl AppModel {
    /// Keep small projects synchronous for immediate tests/UX, but never run
    /// a multi-thousand-entry rescan on the UI thread. Large/truncated trees
    /// are refreshed by the bounded background tree job instead.
    fn reload_tree_after_mutation(&mut self, index: usize, expand: Option<&Path>) {
        const SYNC_LIMIT: usize = 4_000;
        let settings = self.settings.clone();
        let small = self.projects.get(index).is_some_and(|project| {
            let tree = project.active_tree();
            !tree.truncated && tree.file_count <= SYNC_LIMIT
        });
        if small {
            if let Some(project) = self.projects.get_mut(index) {
                project.reload_tree(&settings);
                if let Some(path) = expand {
                    project.expand_parents(path, &settings.ignored_patterns);
                }
            }
        } else {
            self.queue(Command::ReloadTree);
        }
    }

    /// Local History store for `root` under the active config directory (or test override).
    pub fn local_history_for(&self, root: &Path) -> LocalHistoryStore {
        let canon = canonical(root);
        let base_override = self
            .projects
            .iter()
            .find(|project| {
                canonical(&project.root) == canon
                    || project
                        .worktrees
                        .iter()
                        .any(|wt| canonical(&wt.path) == canon)
            })
            .and_then(|project| project.local_history_base.clone());
        match base_override {
            Some(base) => LocalHistoryStore::open_at(base, &canon),
            None => LocalHistoryStore::for_project(root),
        }
    }

    /// Snapshot every dirty open editor buffer keyed by canonical file path so
    /// delete/discard operations preserve unsaved in-memory edits. Bytes are
    /// encoded exactly as a save would write them, so restoring a dirty UTF-16
    /// or CRLF file does not silently convert it to UTF-8/LF.
    pub fn dirty_bytes_by_path(&self) -> HashMap<PathBuf, Vec<u8>> {
        let mut map = HashMap::new();
        for project in &self.projects {
            for tab in &project.tabs {
                if let TabKind::File(file) = &tab.kind {
                    if file.doc.dirty {
                        let bytes = lazecode_fs::file::encode_text_file(
                            &file.doc.text(),
                            file.doc.encoding,
                            file.doc.eol,
                            file.doc.had_bom,
                        )
                        .unwrap_or_else(|_| file.doc.text().into_bytes());
                        map.insert(canonical(&file.doc.path), bytes);
                    }
                }
            }
        }
        map
    }

    /// Record a Local History entry for a single path (non-fatal on I/O error).
    pub fn record_local_history_changes(
        &self,
        root: &Path,
        kind: HistoryActionKind,
        label: impl Into<String>,
        changes: Vec<PendingHistoryChange>,
    ) -> Option<u64> {
        let store = self.local_history_for(root);
        match store.record(kind, label, changes) {
            Ok(id) => id,
            Err(err) => {
                log::warn!("local history record failed: {err}");
                None
            }
        }
    }

    /// Push a closed editor tab onto its owning project's reopen stack.
    pub fn record_closed_tab_for_project(&mut self, index: usize, tab: &Tab) {
        if let Some(project) = self.projects.get_mut(index) {
            project.record_closed_tab(tab);
        }
    }

    /// Reopen the most recently closed file tab in the active project (`⌘⇧T`).
    pub fn reopen_last_closed_tab(&mut self) -> Result<u64, String> {
        let Some(index) = self.active_project else {
            return Err("No active project".to_string());
        };
        let settings = self.settings.clone();
        let record = loop {
            let Some(rec) = self.projects[index].closed_tabs.pop() else {
                return Err(if self.settings.language.is_zh() {
                    "没有可恢复的已关闭标签页".to_string()
                } else {
                    "No closed tabs to reopen".to_string()
                });
            };
            if rec.path.is_file() {
                break rec;
            }
        };
        // A tab closed in a linked worktree must reopen there; opening it
        // while another checkout is focused would create a tab in the hidden
        // tab registry with no visible editor.
        let worktree_index = {
            let project = &self.projects[index];
            let record_worktree = canonical_after_rename(&record.worktree);
            project
                .worktrees
                .iter()
                .position(|worktree| canonical_after_rename(&worktree.path) == record_worktree)
                .or_else(|| {
                    project
                        .worktrees
                        .iter()
                        .enumerate()
                        .filter(|(_, worktree)| record.path.starts_with(&worktree.path))
                        .max_by_key(|(_, worktree)| worktree.path.components().count())
                        .map(|(idx, _)| idx)
                })
        };
        if let Some(worktree_index) = worktree_index {
            self.projects[index].focus_worktree(worktree_index);
        }
        let tab_id = self.open_file_in(index, record.path)?;
        if let Some(tab) = self.projects[index].tab_mut_by_id(tab_id) {
            if let TabKind::File(file) = &mut tab.kind {
                let line = record
                    .cursor_line
                    .min(file.doc.line_count().saturating_sub(1));
                let col = record
                    .cursor_col
                    .min(file.doc.line_content(line).chars().count());
                file.doc
                    .set_cursor(lazecode_text::Cursor { line, col }, false);
                file.doc.scroll_line = record
                    .scroll_line
                    .min(file.doc.line_count().saturating_sub(1) as f32);
            }
        }
        let _ = settings;
        Ok(tab_id)
    }

    /// Deepest project index matching `path`, falling back to `active_project`.
    pub fn project_index_for_path(&self, path: &Path) -> Option<usize> {
        let canon = canonical(path);
        self.projects
            .iter()
            .enumerate()
            .filter_map(|(idx, project)| {
                let mut best: Option<usize> = None;
                let root_canon = canonical(&project.root);
                if canon == root_canon || canon.starts_with(&root_canon) {
                    best = Some(root_canon.as_os_str().len());
                }
                for wt in &project.worktrees {
                    let wt_canon = canonical(&wt.path);
                    if canon == wt_canon || canon.starts_with(&wt_canon) {
                        let len = wt_canon.as_os_str().len();
                        best = Some(best.map_or(len, |cur| cur.max(len)));
                    }
                }
                best.map(|len| (idx, len))
            })
            .max_by_key(|(_, len)| *len)
            .map(|(idx, _)| idx)
            .or(self.active_project)
    }

    fn project_root_for_index(&self, index: Option<usize>) -> PathBuf {
        index
            .and_then(|idx| self.projects.get(idx))
            .map(|project| project.active_root().to_path_buf())
            .unwrap_or_default()
    }

    /// Create a new file or folder on disk and record it in both Local History
    /// and the workspace Undo stack.
    pub fn create_path_recorded(&mut self, target: &Path, is_dir: bool) -> Result<(), String> {
        if std::fs::symlink_metadata(target).is_ok() {
            return Err(if self.settings.language.is_zh() {
                if is_dir {
                    "目录已存在".to_string()
                } else {
                    "文件已存在".to_string()
                }
            } else if is_dir {
                "Directory already exists".to_string()
            } else {
                "File already exists".to_string()
            });
        }
        if is_dir {
            std::fs::create_dir_all(target).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(target, "").map_err(|e| e.to_string())?;
        }

        let proj_idx = self.project_index_for_path(target);
        let root = self.project_root_for_index(proj_idx);
        let lh_id = if !root.as_os_str().is_empty() {
            let store = self.local_history_for(&root);
            let rel = store.rel_path(target);
            let kind = if is_dir {
                HistoryActionKind::CreateDir
            } else {
                HistoryActionKind::CreateFile
            };
            self.record_local_history_changes(
                &root,
                kind,
                rel.clone(),
                vec![PendingHistoryChange {
                    rel_path: rel,
                    old_rel_path: None,
                    before_bytes: None,
                    before_state: Some(SnapshotState::Missing),
                    after_bytes: if is_dir { None } else { Some(Vec::new()) },
                    after_state: if is_dir {
                        Some(SnapshotState::Dir)
                    } else {
                        None
                    },
                }],
            )
        } else {
            None
        };
        if let Some(idx) = proj_idx {
            let project = &mut self.projects[idx];
            project.op_history.push(
                root.clone(),
                lh_id,
                WorkspaceActionKind::CreatePath {
                    path: target.to_path_buf(),
                    is_dir,
                    captured_files: Vec::new(),
                },
            );
        }
        if let Some(idx) = proj_idx {
            self.reload_tree_after_mutation(idx, Some(target));
        }
        self.queue(Command::ReloadGit);
        Ok(())
    }

    /// Rename a path without overwriting an existing target, retarget open tabs,
    /// and record in Local History + workspace Undo stack.
    pub fn rename_path_recorded(
        &mut self,
        old_path: &Path,
        new_path: &Path,
    ) -> Result<(), lazecode_fs::RenameError> {
        lazecode_fs::rename_no_overwrite(old_path, new_path)?;
        let old_canon = canonical_after_rename(old_path);
        // Canonicalise the parent only: `canonicalize` on a renamed symlink
        // resolves the link target and would retarget the wrong path.
        let new_canon = canonical_after_rename(new_path);
        self.retarget_path_memory(&old_canon, &new_canon);
        if new_canon.is_file() {
            self.note_recent_file(new_canon.clone());
        }

        let proj_idx = self.project_index_for_path(&new_canon);
        let root = self.project_root_for_index(proj_idx);
        let lh_id = if !root.as_os_str().is_empty() {
            let store = self.local_history_for(&root);
            let old_rel = store.rel_path(&old_canon);
            let new_rel = store.rel_path(&new_canon);
            let (_, bytes) = LocalHistoryStore::capture_disk_path(&new_canon);
            let is_dir = new_canon.is_dir();
            // A rename changes the *path*, not the content: the old name did not
            // exist before and does not exist after. `restore_change` uses
            // `old_rel_path` to move the entry back rather than rewrite bytes.
            self.record_local_history_changes(
                &root,
                HistoryActionKind::Rename,
                format!("{old_rel} -> {new_rel}"),
                vec![PendingHistoryChange {
                    rel_path: new_rel,
                    old_rel_path: Some(old_rel),
                    before_bytes: None,
                    before_state: Some(SnapshotState::Missing),
                    after_bytes: bytes,
                    after_state: if is_dir {
                        Some(SnapshotState::Dir)
                    } else {
                        None
                    },
                }],
            )
        } else {
            None
        };
        if let Some(idx) = proj_idx {
            self.projects[idx].op_history.push(
                root,
                lh_id,
                WorkspaceActionKind::RenamePath {
                    old_path: old_canon,
                    new_path: new_canon.clone(),
                },
            );
            self.reload_tree_after_mutation(idx, Some(&new_canon));
        }
        self.save_workspace();
        self.queue(Command::ReloadGit);
        Ok(())
    }

    /// Move one or more files/folders (`Cut` + `Paste` or tree drag-and-drop)
    /// into target locations, recording both Local History and Undo stack.
    pub fn move_paths_recorded(&mut self, pairs: Vec<(PathBuf, PathBuf)>) -> Result<usize, String> {
        let zh = self.settings.language.is_zh();
        let proj_idx = pairs
            .first()
            .and_then(|(src, _)| self.project_index_for_path(src))
            .or(self.active_project);
        let root = self.project_root_for_index(proj_idx);
        let store = (!root.as_os_str().is_empty()).then(|| self.local_history_for(&root));

        struct PreparedMove {
            from: PathBuf,
            to: PathBuf,
        }

        // Pre-flight every destination before the first rename: collisions,
        // duplicate destinations, and folder/child selections must fail
        // without touching disk. `canonical_after_rename` normalises the
        // parent without resolving a symlink's final component.
        let mut prepared: Vec<PreparedMove> = Vec::new();
        for (src, dst) in &pairs {
            let from = canonical_after_rename(src);
            let to = canonical_after_rename(dst);
            if from == to {
                continue;
            }
            let from_is_dir = std::fs::symlink_metadata(&from).is_ok_and(|meta| meta.is_dir());
            if from_is_dir && to.starts_with(&from) {
                return Err(if zh {
                    "不能将目录移动到自身内部".to_string()
                } else {
                    "Cannot move a folder into itself".to_string()
                });
            }
            if std::fs::symlink_metadata(&to).is_ok() && !lazecode_fs::same_entry(&from, &to) {
                return Err(if zh {
                    format!("目标已存在：{}", to.display())
                } else {
                    format!("Target already exists: {}", to.display())
                });
            }
            for existing in &prepared {
                if existing.to == to
                    || (std::fs::symlink_metadata(&existing.to).is_ok()
                        && std::fs::symlink_metadata(&to).is_ok()
                        && lazecode_fs::same_entry(&existing.to, &to))
                {
                    return Err(if zh {
                        format!("多个项目移动到同一目标：{}", to.display())
                    } else {
                        format!(
                            "Several items move to the same destination: {}",
                            to.display()
                        )
                    });
                }
                // Moving a folder and something inside it (or into another
                // selected item) cannot be applied in any order.
                if paths_overlap(&existing.from, &from)
                    || paths_overlap(&existing.to, &to)
                    || existing.to.starts_with(&from)
                    || to.starts_with(&existing.from)
                {
                    return Err(if zh {
                        "不能同时移动父目录和其中的项目".to_string()
                    } else {
                        "Cannot move a folder together with an item inside it".to_string()
                    });
                }
            }
            prepared.push(PreparedMove { from, to });
        }

        let mut completed: Vec<PathMove> = Vec::new();
        let mut history_changes: Vec<PendingHistoryChange> = Vec::new();
        for mv in prepared {
            let moved = (|| -> std::result::Result<(), lazecode_fs::RenameError> {
                if let Some(parent) = mv.to.parent() {
                    std::fs::create_dir_all(parent).map_err(lazecode_fs::RenameError::Io)?;
                }
                lazecode_fs::rename_no_overwrite(&mv.from, &mv.to)
            })();
            if let Err(err) = moved {
                // Mid-batch I/O failure: rename completed moves back in reverse
                // order so the operation is all-or-nothing.
                let mut rolled_back = false;
                for done in completed.iter().rev() {
                    if lazecode_fs::rename_no_overwrite(&done.to, &done.from).is_ok() {
                        self.retarget_path_memory(&done.to, &done.from);
                        rolled_back = true;
                    }
                }
                if rolled_back {
                    if let Some(idx) = proj_idx {
                        self.reload_tree_after_mutation(idx, None);
                    }
                    self.save_workspace();
                }
                return Err(match err {
                    lazecode_fs::RenameError::TargetExists { .. } => {
                        if zh {
                            format!("目标已存在：{}", mv.to.display())
                        } else {
                            format!("Target already exists: {}", mv.to.display())
                        }
                    }
                    lazecode_fs::RenameError::Io(io) => io.to_string(),
                });
            }

            let dst_canon = canonical_after_rename(&mv.to);
            self.retarget_path_memory(&mv.from, &dst_canon);
            if let Some(store) = &store {
                let old_rel = store.rel_path(&mv.from);
                let new_rel = store.rel_path(&dst_canon);
                let is_dir = std::fs::symlink_metadata(&dst_canon).is_ok_and(|meta| meta.is_dir());
                let (_, bytes) = LocalHistoryStore::capture_disk_path(&dst_canon);
                // Same path-move semantics as `rename_path_recorded`.
                history_changes.push(PendingHistoryChange {
                    rel_path: new_rel,
                    old_rel_path: Some(old_rel),
                    before_bytes: None,
                    before_state: Some(SnapshotState::Missing),
                    after_bytes: bytes,
                    after_state: if is_dir {
                        Some(SnapshotState::Dir)
                    } else {
                        None
                    },
                });
            }
            completed.push(PathMove {
                from: mv.from,
                to: dst_canon,
            });
        }

        if completed.is_empty() {
            return Ok(0);
        }
        let count = completed.len();
        let lh_id = if !root.as_os_str().is_empty() {
            self.record_local_history_changes(
                &root,
                HistoryActionKind::Move,
                format!("{count} item(s)"),
                history_changes,
            )
        } else {
            None
        };
        let expand_dest = completed.first().map(|pair| pair.to.clone());
        if let Some(idx) = proj_idx {
            let project = &mut self.projects[idx];
            project.op_history.push(
                root,
                lh_id,
                WorkspaceActionKind::MovePaths { moves: completed },
            );
        }
        if let Some(idx) = proj_idx {
            self.reload_tree_after_mutation(idx, expand_dest.as_deref());
        }
        self.save_workspace();
        self.queue(Command::ReloadGit);
        Ok(count)
    }

    /// Copy one or more files/folders into `dest_dir` with macOS/PyCharm style
    /// collision-free naming (`name copy.ext`), recording Local History + Undo.
    pub fn copy_paths_recorded(
        &mut self,
        sources: &[PathBuf],
        dest_dir: &Path,
    ) -> Result<Vec<PathBuf>, String> {
        if !dest_dir.is_dir() {
            return Err("Destination is not a directory".to_string());
        }
        let zh = self.settings.language.is_zh();
        let dest_dir = canonical(dest_dir);
        let proj_idx = self
            .project_index_for_path(&dest_dir)
            .or(self.active_project);
        let root = self.project_root_for_index(proj_idx);
        let store = (!root.as_os_str().is_empty()).then(|| self.local_history_for(&root));
        let dirty_map = self.dirty_bytes_by_path();

        struct PreparedCopy {
            source: PathBuf,
            dest: PathBuf,
            is_dir: bool,
        }

        // Resolve every target before copying so duplicate basenames get
        // distinct `copy` names and a folder/child selection fails cleanly.
        let mut reserved: HashSet<PathBuf> = HashSet::new();
        let mut prepared: Vec<PreparedCopy> = Vec::new();
        for src in sources {
            let source = canonical_after_rename(src);
            let Ok(meta) = std::fs::symlink_metadata(&source) else {
                continue;
            };
            let is_dir = meta.is_dir();
            if is_dir && dest_dir.starts_with(&source) {
                return Err(if zh {
                    "不能将目录复制到自身内部".to_string()
                } else {
                    "Cannot copy a folder into itself".to_string()
                });
            }
            if prepared
                .iter()
                .any(|existing| paths_overlap(&existing.source, &source))
            {
                return Err(if zh {
                    "不能同时复制父目录和其中的项目".to_string()
                } else {
                    "Cannot copy a folder together with an item inside it".to_string()
                });
            }
            let target = unique_copy_target_reserved(&source, &dest_dir, &reserved);
            reserved.insert(target.clone());
            prepared.push(PreparedCopy {
                source,
                dest: target,
                is_dir,
            });
        }

        let mut created: Vec<PathBuf> = Vec::new();
        let mut snapshots: Vec<CopiedSnapshot> = Vec::new();
        let mut history_changes: Vec<PendingHistoryChange> = Vec::new();
        for copy in prepared {
            if let Err(err) = copy_recursive(&copy.source, &copy.dest, &dirty_map) {
                // Remove everything this batch created (including the failed
                // target's partial tree) so Err means no copies remain.
                for path in created.iter().chain(std::iter::once(&copy.dest)).rev() {
                    remove_created_copy(path);
                }
                return Err(err.to_string());
            }
            if let Some(store) = &store {
                let mut changes = store.collect_tree_changes(&copy.dest, false, &HashMap::new());
                history_changes.append(&mut changes);
            }
            snapshots.push(CopiedSnapshot {
                source: copy.source,
                dest: copy.dest.clone(),
                is_dir: copy.is_dir,
            });
            created.push(copy.dest);
        }

        if snapshots.is_empty() {
            return Ok(Vec::new());
        }
        let lh_id = if !root.as_os_str().is_empty() {
            self.record_local_history_changes(
                &root,
                HistoryActionKind::Copy,
                format!("{} item(s)", snapshots.len()),
                history_changes,
            )
        } else {
            None
        };
        let expand_dest = created.first().cloned();
        if let Some(idx) = proj_idx {
            let project = &mut self.projects[idx];
            project.op_history.push(
                root,
                lh_id,
                WorkspaceActionKind::CopyPaths { copies: snapshots },
            );
        }
        if let Some(idx) = proj_idx {
            self.reload_tree_after_mutation(idx, expand_dest.as_deref());
        }
        self.queue(Command::ReloadGit);
        Ok(created)
    }

    /// Move `paths` to system Trash, snapshot contents (including dirty unsaved
    /// buffers) to Local History & workspace Undo stack, and close affected tabs.
    pub fn delete_paths_recorded(&mut self, paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<String>) {
        self.delete_paths_with_mover(paths, |path| {
            lazecode_fs::move_to_trash(path).map_err(|err| err.to_string())
        })
    }

    /// Shared delete-and-record core parameterized over the deletion primitive so
    /// tests can exercise the full undo/redo flow without touching the host Trash.
    pub fn delete_paths_with_mover(
        &mut self,
        paths: &[PathBuf],
        mut mover: impl FnMut(&Path) -> Result<(), String>,
    ) -> (Vec<PathBuf>, Vec<String>) {
        let mut deleted: Vec<PathBuf> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut items: Vec<DeletedSnapshot> = Vec::new();
        let mut history_changes: Vec<PendingHistoryChange> = Vec::new();
        let dirty_map = self.dirty_bytes_by_path();

        let proj_idx = paths
            .first()
            .and_then(|p| self.project_index_for_path(p))
            .or(self.active_project);
        let root = self.project_root_for_index(proj_idx);
        let store = self.local_history_for(&root);

        // Remember open tabs before deletion so Undo Delete can reopen them.
        let open_tabs_info = self.collect_open_tabs_map();

        for path in paths {
            // A symlink to a directory is still a link; following it here would
            // classify the snapshot as a directory tree.
            let is_dir = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
            let captured_entries =
                capture_deleted_entries(&store, path, &dirty_map, &open_tabs_info);
            let pending_hist = if !root.as_os_str().is_empty() {
                store.collect_tree_changes(path, true, &dirty_map)
            } else {
                Vec::new()
            };

            if let Err(err) = mover(path) {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                log::warn!("trash delete failed for {name}: {err}");
                failed.push(name);
                continue;
            }

            deleted.push(path.clone());
            history_changes.extend(pending_hist);
            items.push(DeletedSnapshot {
                abs_path: path.clone(),
                is_dir,
                entries: captured_entries,
            });
        }

        self.close_tabs_under_paths(&deleted);
        self.settle_single_files_workspace();

        if !items.is_empty() {
            let lh_id = if !root.as_os_str().is_empty() {
                self.record_local_history_changes(
                    &root,
                    HistoryActionKind::Delete,
                    format!("{} item(s)", items.len()),
                    history_changes,
                )
            } else {
                None
            };
            // `settle_single_files_workspace` may close the project that owned
            // these paths, shifting every later index; resolve by root now,
            // and never hijack a shifted real project when Single files closes.
            let idx = (!root.as_os_str().is_empty())
                .then(|| self.index_of_git_root(&root))
                .flatten();
            if let Some(idx) = idx {
                if let Some(project) = self.projects.get_mut(idx) {
                    project.op_history.push(
                        root,
                        lh_id,
                        WorkspaceActionKind::DeletePaths { items },
                    );
                }
                self.reload_tree_after_mutation(idx, None);
            }
        }
        self.queue(Command::ReloadGit);
        (deleted, failed)
    }

    /// Record a composite multi-file edit (ReplaceInFiles, LSP Rename) onto both
    /// Local History and the owning project's workspace Undo stack.
    pub fn record_multi_file_edit(
        &mut self,
        root: &Path,
        history_kind: HistoryActionKind,
        label: String,
        files: Vec<MultiFileEditSnapshot>,
    ) {
        if files.is_empty() {
            return;
        }
        let store = self.local_history_for(root);
        let history_changes: Vec<PendingHistoryChange> = files
            .iter()
            .map(|f| {
                PendingHistoryChange::for_bytes(
                    store.rel_path(&f.path),
                    None,
                    Some(f.before_text.as_bytes().to_vec()),
                    Some(f.after_text.as_bytes().to_vec()),
                )
            })
            .collect();
        let lh_id =
            self.record_local_history_changes(root, history_kind, label.clone(), history_changes);

        if let Some(project) = self.project_mut_for_git_root(root) {
            project.op_history.push(
                root.to_path_buf(),
                lh_id,
                WorkspaceActionKind::MultiFileEdit { label, files },
            );
        }
    }

    /// Undo the top operation of the active project's workspace Undo stack.
    pub fn undo_workspace_operation(&mut self) -> Result<String, String> {
        self.undo_workspace_operation_with_trash(|path| {
            lazecode_fs::move_to_trash(path).map_err(|err| err.to_string())
        })
    }

    /// Undo the top workspace operation using `trash_fn` for removals.
    pub fn undo_workspace_operation_with_trash(
        &mut self,
        mut trash_fn: impl FnMut(&Path) -> Result<(), String>,
    ) -> Result<String, String> {
        let zh = self.settings.language.is_zh();
        let Some(index) = self.active_project else {
            return Err("No active project".to_string());
        };
        let Some(mut entry) = self.projects[index].op_history.pop_undo() else {
            return Err(if zh {
                "没有可撤销的工作区操作".to_string()
            } else {
                "Nothing to undo".to_string()
            });
        };

        let summary = entry.summary(zh);
        let result = self.execute_workspace_undo(&mut entry, &mut trash_fn);
        let Some(after_index) = self.history_project_index(&entry, index) else {
            return match result {
                Ok(_) => Ok(if zh {
                    format!("已撤销：{summary}")
                } else {
                    format!("Undid: {summary}")
                }),
                Err(err) => Err(err),
            };
        };
        if let Err(err) = result {
            self.projects[after_index]
                .op_history
                .push_undo_restored(entry);
            // A multi-step move/copy can fail after renaming earlier paths;
            // reconcile tree/workspace/git state even though undo returned Err.
            self.reload_tree_after_mutation(after_index, None);
            self.save_workspace();
            self.queue(Command::ReloadGit);
            return Err(err);
        }

        self.projects[after_index].op_history.push_redo(entry);
        self.reload_tree_after_mutation(after_index, None);
        self.save_workspace();
        self.queue(Command::ReloadGit);
        Ok(if zh {
            format!("已撤销：{summary}")
        } else {
            format!("Undid: {summary}")
        })
    }

    /// Redo the top operation of the active project's workspace Redo stack.
    pub fn redo_workspace_operation(&mut self) -> Result<String, String> {
        self.redo_workspace_operation_with_trash(|path| {
            lazecode_fs::move_to_trash(path).map_err(|err| err.to_string())
        })
    }

    /// Redo the top workspace operation using `trash_fn` for removals.
    pub fn redo_workspace_operation_with_trash(
        &mut self,
        mut trash_fn: impl FnMut(&Path) -> Result<(), String>,
    ) -> Result<String, String> {
        let zh = self.settings.language.is_zh();
        let Some(index) = self.active_project else {
            return Err("No active project".to_string());
        };
        let Some(mut entry) = self.projects[index].op_history.pop_redo() else {
            return Err(if zh {
                "没有可重做的工作区操作".to_string()
            } else {
                "Nothing to redo".to_string()
            });
        };

        let summary = entry.summary(zh);
        let result = self.execute_workspace_redo(&mut entry, &mut trash_fn);
        let Some(after_index) = self.history_project_index(&entry, index) else {
            return match result {
                Ok(_) => Ok(if zh {
                    format!("已重做：{summary}")
                } else {
                    format!("Redid: {summary}")
                }),
                Err(err) => Err(err),
            };
        };
        if let Err(err) = result {
            self.projects[after_index].op_history.push_redo(entry);
            // Redo can also partially apply a multi-step move before failing.
            self.reload_tree_after_mutation(after_index, None);
            self.save_workspace();
            self.queue(Command::ReloadGit);
            return Err(err);
        }

        self.projects[after_index]
            .op_history
            .push_undo_restored(entry);
        self.reload_tree_after_mutation(after_index, None);
        self.save_workspace();
        self.queue(Command::ReloadGit);
        Ok(if zh {
            format!("已重做：{summary}")
        } else {
            format!("Redid: {summary}")
        })
    }

    /// Resolve the project that owns a history entry after an operation may
    /// have closed/moved the Single files workspace.
    fn history_project_index(
        &self,
        entry: &WorkspaceOperationEntry,
        fallback: usize,
    ) -> Option<usize> {
        if !entry.root.as_os_str().is_empty() {
            return self.projects.iter().position(|project| {
                project.root == entry.root
                    || project
                        .worktrees
                        .iter()
                        .any(|worktree| worktree.path == entry.root)
            });
        }
        if self
            .projects
            .get(fallback)
            .is_some_and(|project| project.is_single_file)
        {
            return Some(fallback);
        }
        self.projects
            .iter()
            .position(|project| project.is_single_file)
    }

    fn execute_workspace_undo(
        &mut self,
        entry: &mut WorkspaceOperationEntry,
        trash_fn: &mut impl FnMut(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let root = entry.root.clone();
        let store = (!root.as_os_str().is_empty()).then(|| self.local_history_for(&root));
        let mut history_changes: Vec<PendingHistoryChange> = Vec::new();
        let dirty_map = self.dirty_bytes_by_path();
        let open_tabs_info = self.collect_open_tabs_map();

        match &mut entry.action {
            WorkspaceActionKind::CreatePath {
                path,
                is_dir,
                captured_files,
            } => {
                if std::fs::symlink_metadata(&*path).is_ok() {
                    let s = store
                        .as_ref()
                        .cloned()
                        .unwrap_or_else(|| LocalHistoryStore::for_project(&root));
                    *captured_files =
                        capture_deleted_entries(&s, path, &dirty_map, &open_tabs_info);
                    if let Some(st) = &store {
                        history_changes.extend(st.collect_tree_changes(path, true, &dirty_map));
                    }
                    let is_empty_target = if *is_dir {
                        std::fs::read_dir(&*path).is_ok_and(|mut d| d.next().is_none())
                    } else {
                        std::fs::metadata(&*path).is_ok_and(|m| m.len() == 0)
                            && !dirty_map.contains_key(&canonical(path))
                    };
                    if is_empty_target {
                        if *is_dir {
                            std::fs::remove_dir(&*path).map_err(|e| e.to_string())?;
                        } else {
                            std::fs::remove_file(&*path).map_err(|e| e.to_string())?;
                        }
                    } else {
                        trash_fn(path)?;
                    }
                }
                self.close_tabs_under_paths(std::slice::from_ref(path));
            }
            WorkspaceActionKind::RenamePath { old_path, new_path } => {
                lazecode_fs::rename_no_overwrite(new_path, old_path).map_err(|e| match e {
                    lazecode_fs::RenameError::TargetExists { .. } => {
                        "Target path already exists".to_string()
                    }
                    lazecode_fs::RenameError::Io(io) => io.to_string(),
                })?;
                self.retarget_path_memory(new_path, old_path);
                if let Some(st) = &store {
                    history_changes.push(PendingHistoryChange {
                        rel_path: st.rel_path(old_path),
                        old_rel_path: Some(st.rel_path(new_path)),
                        before_bytes: None,
                        before_state: Some(SnapshotState::Missing),
                        after_bytes: None,
                        after_state: Some(SnapshotState::Missing),
                    });
                }
            }
            WorkspaceActionKind::MovePaths { moves } => {
                for mv in moves.iter().rev() {
                    if let Some(parent) = mv.from.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    lazecode_fs::rename_no_overwrite(&mv.to, &mv.from).map_err(|e| match e {
                        lazecode_fs::RenameError::TargetExists { .. } => {
                            format!("Target already exists: {}", mv.from.display())
                        }
                        lazecode_fs::RenameError::Io(io) => io.to_string(),
                    })?;
                    self.retarget_path_memory(&mv.to, &mv.from);
                    if let Some(st) = &store {
                        history_changes.push(PendingHistoryChange {
                            rel_path: st.rel_path(&mv.from),
                            old_rel_path: Some(st.rel_path(&mv.to)),
                            before_bytes: None,
                            before_state: Some(SnapshotState::Missing),
                            after_bytes: None,
                            after_state: Some(SnapshotState::Missing),
                        });
                    }
                }
            }
            WorkspaceActionKind::CopyPaths { copies } => {
                let mut trashed = Vec::new();
                for cp in copies.iter().rev() {
                    if std::fs::symlink_metadata(&cp.dest).is_ok() {
                        if let Some(st) = &store {
                            history_changes
                                .extend(st.collect_tree_changes(&cp.dest, true, &dirty_map));
                        }
                        trash_fn(&cp.dest)?;
                        trashed.push(cp.dest.clone());
                    }
                }
                self.close_tabs_under_paths(&trashed);
            }
            WorkspaceActionKind::DeletePaths { items } => {
                // Pre-flight: do not overwrite files created later at the same path.
                // `symlink_metadata` also catches a dangling symlink, which
                // `Path::exists` would miss and rename-over would destroy.
                for item in items.iter() {
                    if std::fs::symlink_metadata(&item.abs_path).is_ok() {
                        return Err(if self.settings.language.is_zh() {
                            format!("无法恢复，目标已存在：{}", item.abs_path.display())
                        } else {
                            format!(
                                "Cannot restore; path already exists: {}",
                                item.abs_path.display()
                            )
                        });
                    }
                }
                // Pre-flight: files whose bytes were never snapshotted (over the
                // 2 MiB history limit, past the inline budget, or pruned) cannot
                // be restored. Failing here keeps the operation on the stack and
                // tells the user instead of silently restoring a partial tree.
                // The entry is fetched once: reading it per file would re-parse
                // the index for every path.
                let record = entry
                    .local_history_id
                    .zip(store.as_ref())
                    .and_then(|(lh_id, st)| st.entry_by_id(lh_id));
                let mut truncated_dir: Option<&Path> = None;
                let mut unrecoverable: Vec<&Path> = Vec::new();
                for item in items.iter() {
                    for sub in &item.entries {
                        if sub.is_dir || sub.bytes.is_some() || sub.link_target.is_some() {
                            continue;
                        }
                        if sub.rel_path.is_empty() && sub.abs_path == item.abs_path {
                            truncated_dir = Some(&item.abs_path);
                            break;
                        }
                        let has_blob = record.as_ref().is_some_and(|record| {
                            record
                                .changes
                                .iter()
                                .find(|c| c.rel_path == sub.rel_path)
                                .is_some_and(|c| {
                                    store
                                        .as_ref()
                                        .is_some_and(|st| st.read_blob_bytes(&c.before).is_some())
                                })
                        });
                        if !has_blob {
                            unrecoverable.push(&sub.abs_path);
                        }
                    }
                }
                if let Some(dir) = truncated_dir {
                    return Err(if self.settings.language.is_zh() {
                        format!(
                            "无法撤销删除：{} 的快照不完整（超过 {} 项上限或存在不可读条目）",
                            dir.display(),
                            crate::local_history::MAX_DIR_CAPTURE_FILES
                        )
                    } else {
                        format!(
                            "Cannot undo the delete: snapshot for {} is incomplete (exceeded the {}-item limit or contained an unreadable entry)",
                            dir.display(),
                            crate::local_history::MAX_DIR_CAPTURE_FILES
                        )
                    });
                }
                if !unrecoverable.is_empty() {
                    let names: Vec<String> = unrecoverable
                        .iter()
                        .take(3)
                        .map(|path| path.display().to_string())
                        .collect();
                    let more = unrecoverable.len().saturating_sub(names.len());
                    return Err(if self.settings.language.is_zh() {
                        format!(
                            "无法撤销删除：{} 个文件未保存快照（超过 2 MB 或快照已被清理）：{}{}",
                            unrecoverable.len(),
                            names.join("、"),
                            if more > 0 {
                                format!(" 等 {more} 个")
                            } else {
                                String::new()
                            }
                        )
                    } else {
                        format!(
                            "Cannot undo the delete: {} file(s) were never snapshotted \
                             (over 2 MB or history was pruned): {}{}",
                            unrecoverable.len(),
                            names.join(", "),
                            if more > 0 {
                                format!(" and {more} more")
                            } else {
                                String::new()
                            }
                        )
                    });
                }
                let mut tabs_to_reopen: Vec<(PathBuf, usize, usize)> = Vec::new();
                let mut history_added = Vec::new();
                let mut created: Vec<(PathBuf, bool)> = Vec::new();
                let restore_result: Result<(), String> = (|| {
                    for item in items.iter() {
                        if item.is_dir && item.entries.is_empty() {
                            std::fs::create_dir_all(&item.abs_path).map_err(|e| e.to_string())?;
                            created.push((item.abs_path.clone(), true));
                        }
                        for sub in &item.entries {
                            if sub.is_dir {
                                let existed = std::fs::symlink_metadata(&sub.abs_path).is_ok();
                                std::fs::create_dir_all(&sub.abs_path)
                                    .map_err(|e| e.to_string())?;
                                if !existed {
                                    created.push((sub.abs_path.clone(), true));
                                }
                                continue;
                            }
                            if let Some(target) = &sub.link_target {
                                if let Some(parent) = sub.abs_path.parent() {
                                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                                }
                                create_symlink(target, &sub.abs_path).map_err(|e| e.to_string())?;
                                created.push((sub.abs_path.clone(), false));
                                continue;
                            }
                            let bytes = sub.bytes.clone().or_else(|| {
                                let change = record
                                    .as_ref()?
                                    .changes
                                    .iter()
                                    .find(|c| c.rel_path == sub.rel_path)?;
                                store.as_ref()?.read_blob_bytes(&change.before)
                            });
                            let Some(bytes) = bytes else {
                                let zh = self.settings.language.is_zh();
                                return Err(if zh {
                                    format!(
                                        "无法恢复 {}：快照内容缺失或已损坏",
                                        sub.abs_path.display()
                                    )
                                } else {
                                    format!(
                                        "Cannot restore {}: snapshot content is missing or corrupted",
                                        sub.abs_path.display()
                                    )
                                });
                            };
                            if let Some(parent) = sub.abs_path.parent() {
                                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                            }
                            lazecode_fs::file::write_atomic(&sub.abs_path, &bytes)
                                .map_err(|e| e.to_string())?;
                            created.push((sub.abs_path.clone(), false));
                            if sub.was_open_tab {
                                tabs_to_reopen.push((
                                    sub.abs_path.clone(),
                                    sub.cursor_line,
                                    sub.cursor_col,
                                ));
                            }
                            if store.is_some() {
                                history_added.push(PendingHistoryChange::for_bytes(
                                    sub.rel_path.clone(),
                                    None,
                                    None,
                                    Some(bytes),
                                ));
                            }
                        }
                    }
                    Ok(())
                })();
                if let Err(err) = restore_result {
                    for (path, is_dir) in created.into_iter().rev() {
                        if is_dir {
                            let _ = std::fs::remove_dir(&path);
                        } else {
                            let _ = std::fs::remove_file(&path);
                        }
                    }
                    return Err(err);
                }
                history_changes.extend(history_added);
                if let Some(idx) = self.project_index_for_path(
                    items.first().map(|i| i.abs_path.as_path()).unwrap_or(&root),
                ) {
                    for (path, line, col) in tabs_to_reopen {
                        if let Ok(tab_id) = self.open_file_in(idx, path) {
                            if let Some(tab) = self.projects[idx].tab_mut_by_id(tab_id) {
                                if let TabKind::File(file) = &mut tab.kind {
                                    let clamped_line =
                                        line.min(file.doc.line_count().saturating_sub(1));
                                    let clamped_col = col
                                        .min(file.doc.line_content(clamped_line).chars().count());
                                    file.doc.set_cursor(
                                        lazecode_text::Cursor {
                                            line: clamped_line,
                                            col: clamped_col,
                                        },
                                        false,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            WorkspaceActionKind::MultiFileEdit { files, .. } => {
                self.apply_multi_file_snapshots(
                    files,
                    false,
                    store.as_ref(),
                    &mut history_changes,
                )?;
            }
        }

        if !root.as_os_str().is_empty() && !history_changes.is_empty() {
            let label = entry.summary(self.settings.language.is_zh());
            self.record_local_history_changes(
                &root,
                HistoryActionKind::WorkspaceUndo,
                label,
                history_changes,
            );
        }
        Ok(())
    }

    fn execute_workspace_redo(
        &mut self,
        entry: &mut WorkspaceOperationEntry,
        trash_fn: &mut impl FnMut(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let root = entry.root.clone();
        let store = (!root.as_os_str().is_empty()).then(|| self.local_history_for(&root));
        let mut history_changes: Vec<PendingHistoryChange> = Vec::new();

        match &mut entry.action {
            WorkspaceActionKind::CreatePath {
                path,
                is_dir,
                captured_files,
            } => {
                if std::fs::symlink_metadata(&*path).is_ok() {
                    return Err(format!("Path already exists: {}", path.display()));
                }
                if captured_files.is_empty() {
                    if *is_dir {
                        std::fs::create_dir_all(&*path).map_err(|e| e.to_string())?;
                    } else {
                        if let Some(parent) = path.parent() {
                            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                        }
                        std::fs::write(&*path, "").map_err(|e| e.to_string())?;
                    }
                } else {
                    // Undo captured the folder's contents; oversized files have
                    // no bytes. Creating a partial tree would silently lose
                    // data, so fail before touching disk.
                    if let Some(missing) = captured_files
                        .iter()
                        .find(|sub| !sub.is_dir && sub.bytes.is_none() && sub.link_target.is_none())
                    {
                        return Err(if self.settings.language.is_zh() {
                            format!(
                                "无法重做：{} 的内容超过快照上限，未保存",
                                missing.abs_path.display()
                            )
                        } else {
                            format!(
                                "Cannot redo: contents of {} exceeded the snapshot limit and were not saved",
                                missing.abs_path.display()
                            )
                        });
                    }
                    for sub in captured_files.iter() {
                        if sub.is_dir {
                            std::fs::create_dir_all(&sub.abs_path).map_err(|e| e.to_string())?;
                        } else if let Some(link_target) = &sub.link_target {
                            if let Some(parent) = sub.abs_path.parent() {
                                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                            }
                            create_symlink(link_target, &sub.abs_path)
                                .map_err(|e| e.to_string())?;
                        } else if let Some(bytes) = &sub.bytes {
                            if let Some(parent) = sub.abs_path.parent() {
                                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                            }
                            lazecode_fs::file::write_atomic(&sub.abs_path, bytes)
                                .map_err(|e| e.to_string())?;
                        }
                    }
                }
            }
            WorkspaceActionKind::RenamePath { old_path, new_path } => {
                lazecode_fs::rename_no_overwrite(old_path, new_path).map_err(|e| match e {
                    lazecode_fs::RenameError::TargetExists { .. } => {
                        "Target path already exists".to_string()
                    }
                    lazecode_fs::RenameError::Io(io) => io.to_string(),
                })?;
                self.retarget_path_memory(old_path, new_path);
            }
            WorkspaceActionKind::MovePaths { moves } => {
                for mv in moves.iter() {
                    if let Some(parent) = mv.to.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    lazecode_fs::rename_no_overwrite(&mv.from, &mv.to).map_err(|e| match e {
                        lazecode_fs::RenameError::TargetExists { .. } => {
                            format!("Target already exists: {}", mv.to.display())
                        }
                        lazecode_fs::RenameError::Io(io) => io.to_string(),
                    })?;
                    self.retarget_path_memory(&mv.from, &mv.to);
                }
            }
            WorkspaceActionKind::CopyPaths { copies } => {
                let dirty_map = self.dirty_bytes_by_path();
                for cp in copies.iter() {
                    if std::fs::symlink_metadata(&cp.dest).is_ok() {
                        return Err(format!("Target already exists: {}", cp.dest.display()));
                    }
                    if std::fs::symlink_metadata(&cp.source).is_ok() {
                        copy_recursive(&cp.source, &cp.dest, &dirty_map)
                            .map_err(|e| e.to_string())?;
                    }
                }
            }
            WorkspaceActionKind::DeletePaths { items } => {
                let mut trashed = Vec::new();
                for item in items.iter() {
                    if std::fs::symlink_metadata(&item.abs_path).is_ok() {
                        if let Some(st) = &store {
                            history_changes.extend(st.collect_tree_changes(
                                &item.abs_path,
                                true,
                                &HashMap::new(),
                            ));
                        }
                        trash_fn(&item.abs_path)?;
                        trashed.push(item.abs_path.clone());
                    }
                }
                self.close_tabs_under_paths(&trashed);
                self.settle_single_files_workspace();
            }
            WorkspaceActionKind::MultiFileEdit { files, .. } => {
                self.apply_multi_file_snapshots(files, true, store.as_ref(), &mut history_changes)?;
            }
        }

        if !root.as_os_str().is_empty() && !history_changes.is_empty() {
            let label = entry.summary(self.settings.language.is_zh());
            self.record_local_history_changes(
                &root,
                HistoryActionKind::WorkspaceRedo,
                label,
                history_changes,
            );
        }
        Ok(())
    }

    fn apply_multi_file_snapshots(
        &mut self,
        files: &[MultiFileEditSnapshot],
        forward: bool,
        store: Option<&LocalHistoryStore>,
        history_changes: &mut Vec<PendingHistoryChange>,
    ) -> Result<(), String> {
        #[derive(Clone, Copy)]
        enum SnapTarget {
            Open { project: usize, tab: usize },
            Closed,
        }
        enum DiskBefore {
            NotNeeded,
            Missing,
            Bytes(Vec<u8>),
        }
        struct Plan<'a> {
            snap: &'a MultiFileEditSnapshot,
            target: SnapTarget,
            target_text: &'a String,
            prev_text: &'a String,
            current_text: String,
            was_dirty: bool,
            disk_before: DiskBefore,
        }
        let zh = self.settings.language.is_zh();
        let mut plans: Vec<Plan<'_>> = Vec::with_capacity(files.len());

        // Phase 1: validate every file before touching any buffer or disk.
        for snap in files {
            let target_text = if forward {
                &snap.after_text
            } else {
                &snap.before_text
            };
            let prev_text = if forward {
                &snap.before_text
            } else {
                &snap.after_text
            };
            let target_canon = canonical(&snap.path);
            let mut open = None;
            let mut open_text = None;
            let mut open_dirty = false;
            'find: for (project_idx, project) in self.projects.iter().enumerate() {
                for (tab_idx, tab) in project.tabs.iter().enumerate() {
                    if let TabKind::File(file) = &tab.kind {
                        if canonical(&file.doc.path) == target_canon {
                            if file.doc.read_only {
                                return Err(if zh {
                                    format!("文件为只读，无法撤销：{}", snap.path.display())
                                } else {
                                    format!(
                                        "File is read-only; cannot undo: {}",
                                        snap.path.display()
                                    )
                                });
                            }
                            let current = file.doc.text();
                            if current != *prev_text && current != *target_text {
                                return Err(if zh {
                                    format!(
                                        "文件已在撤销后修改，已取消撤销：{}",
                                        snap.path.display()
                                    )
                                } else {
                                    format!(
                                        "File changed since this operation, undo cancelled: {}",
                                        snap.path.display()
                                    )
                                });
                            }
                            open = Some(SnapTarget::Open {
                                project: project_idx,
                                tab: tab_idx,
                            });
                            open_dirty = file.doc.dirty;
                            open_text = Some(current);
                            break 'find;
                        }
                    }
                }
            }
            let current_text = if let Some(text) = open_text {
                let target = open.expect("open target matches text");
                let disk_before = if snap.wrote_disk {
                    match std::fs::read(&snap.path) {
                        Ok(bytes) => DiskBefore::Bytes(bytes),
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            DiskBefore::Missing
                        }
                        Err(err) => {
                            return Err(if zh {
                                format!(
                                    "无法预读文件，已取消操作：{}（{err}）",
                                    snap.path.display()
                                )
                            } else {
                                format!(
                                    "Cannot read {} before applying the operation, cancelled: {err}",
                                    snap.path.display()
                                )
                            });
                        }
                    }
                } else {
                    DiskBefore::NotNeeded
                };
                plans.push(Plan {
                    snap,
                    target,
                    target_text,
                    prev_text,
                    current_text: text,
                    was_dirty: open_dirty,
                    disk_before,
                });
                continue;
            } else {
                if !snap.wrote_disk {
                    return Err(if zh {
                        format!("无法撤销仅缓冲区编辑：文件未打开：{}", snap.path.display())
                    } else {
                        format!(
                            "Cannot undo a buffer-only edit; the file is not open: {}",
                            snap.path.display()
                        )
                    });
                }
                match std::fs::symlink_metadata(&snap.path) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(if zh {
                            format!("目标是符号链接，已取消撤销：{}", snap.path.display())
                        } else {
                            format!(
                                "Target is a symlink, undo cancelled: {}",
                                snap.path.display()
                            )
                        });
                    }
                    Ok(_) => {}
                    Err(_) => {
                        return Err(if zh {
                            format!("文件已不存在，已取消撤销：{}", snap.path.display())
                        } else {
                            format!(
                                "File no longer exists, undo cancelled: {}",
                                snap.path.display()
                            )
                        });
                    }
                }
                let current = lazecode_fs::file::read_text_file_with_limit(
                    &snap.path,
                    lazecode_fs::MAX_FORCE_FILE_BYTES,
                )
                .map_err(|err| {
                    if zh {
                        format!("无法校验文件，已取消撤销：{}（{err}）", snap.path.display())
                    } else {
                        format!(
                            "Cannot verify {} before undo, cancelled: {err}",
                            snap.path.display()
                        )
                    }
                })?;
                if current.text != *prev_text && current.text != *target_text {
                    return Err(if zh {
                        format!("文件已在撤销后修改，已取消撤销：{}", snap.path.display())
                    } else {
                        format!(
                            "File changed since this operation, undo cancelled: {}",
                            snap.path.display()
                        )
                    });
                }
                current.text
            };
            plans.push(Plan {
                snap,
                target: SnapTarget::Closed,
                target_text,
                prev_text,
                current_text,
                was_dirty: false,
                disk_before: DiskBefore::NotNeeded,
            });
        }

        // Phase 2: apply, rolling back already-applied files if a later write
        // fails. History entries are appended only for applied files.
        let mut applied: Vec<usize> = Vec::with_capacity(plans.len());
        for index in 0..plans.len() {
            let plan = &plans[index];
            let apply_result: Result<(), String> = match plan.target {
                SnapTarget::Open { project, tab } => {
                    match self
                        .projects
                        .get_mut(project)
                        .and_then(|project| project.tabs.get_mut(tab))
                    {
                        None => Err("open tab disappeared during undo".to_string()),
                        Some(tab) => match &mut tab.kind {
                            TabKind::File(file) => {
                                if file.doc.read_only {
                                    Err("file became read-only during undo".to_string())
                                } else if plan.snap.wrote_disk {
                                    // Write the disk first: if it fails, the live buffer is
                                    // still untouched and the rollback below has nothing to
                                    // restore for this plan.
                                    match lazecode_fs::file::write_text_file_preserving_link(
                                        &file.doc.path,
                                        plan.target_text,
                                        plan.snap.encoding,
                                        plan.snap.eol,
                                        plan.snap.had_bom,
                                    ) {
                                        Ok(()) => {
                                            if plan.current_text != *plan.target_text {
                                                file.doc.replace_all_text(plan.target_text);
                                            }
                                            // Read revision *after* replace_all_text so the
                                            // buffer is actually marked clean at the new rev.
                                            file.doc.mark_saved_at(file.doc.revision);
                                            file.stamp_disk();
                                            Ok(())
                                        }
                                        Err(err) => Err(err.to_string()),
                                    }
                                } else {
                                    if plan.current_text != *plan.target_text {
                                        file.doc.replace_all_text(plan.target_text);
                                    }
                                    // Undoing a buffer-only edit leaves the disk untouched; if
                                    // the restored text is what is actually on disk, the tab is
                                    // clean again. Redo deliberately stays dirty.
                                    if !forward {
                                        if let Ok(disk) =
                                            lazecode_fs::file::read_text_file_with_limit(
                                                &file.doc.path,
                                                lazecode_fs::MAX_FORCE_FILE_BYTES,
                                            )
                                        {
                                            if disk.text == *plan.target_text {
                                                file.doc.mark_saved_at(file.doc.revision);
                                                file.stamp_disk();
                                            }
                                        }
                                    }
                                    Ok(())
                                }
                            }
                            _ => Err("tab is no longer a file during undo".to_string()),
                        },
                    }
                }
                SnapTarget::Closed => lazecode_fs::file::write_text_file(
                    &plan.snap.path,
                    plan.target_text,
                    plan.snap.encoding,
                    plan.snap.eol,
                    plan.snap.had_bom,
                )
                .map_err(|err| err.to_string()),
            };
            if let Err(err) = apply_result {
                for applied_index in applied.iter().rev() {
                    let done = &plans[*applied_index];
                    match done.target {
                        SnapTarget::Open { project, tab } => {
                            if let Some(tab) = self
                                .projects
                                .get_mut(project)
                                .and_then(|project| project.tabs.get_mut(tab))
                            {
                                if let TabKind::File(file) = &mut tab.kind {
                                    if file.doc.text() != done.current_text {
                                        file.doc.replace_all_text(&done.current_text);
                                    }
                                    let mut disk_restored = true;
                                    if done.snap.wrote_disk {
                                        match &done.disk_before {
                                            DiskBefore::Bytes(bytes) => {
                                                if lazecode_fs::file::write_bytes_file_preserving_link(
                                                    &file.doc.path,
                                                    bytes,
                                                )
                                                .is_err()
                                                {
                                                    disk_restored = false;
                                                }
                                            }
                                            DiskBefore::Missing => {
                                                if let Err(err) = std::fs::remove_file(&file.doc.path)
                                                {
                                                    if err.kind()
                                                        != std::io::ErrorKind::NotFound
                                                    {
                                                        disk_restored = false;
                                                    }
                                                }
                                            }
                                            DiskBefore::NotNeeded => {}
                                        }
                                    }
                                    if done.was_dirty || !disk_restored {
                                        file.doc.dirty = true;
                                    } else {
                                        file.doc.mark_saved_at(file.doc.revision);
                                        file.stamp_disk();
                                    }
                                }
                            }
                        }
                        SnapTarget::Closed => {
                            if done.snap.wrote_disk {
                                let _ = lazecode_fs::file::write_text_file(
                                    &done.snap.path,
                                    &done.current_text,
                                    done.snap.encoding,
                                    done.snap.eol,
                                    done.snap.had_bom,
                                );
                            }
                        }
                    }
                }
                return Err(err);
            }
            applied.push(index);
        }
        for plan in &plans {
            if let Some(st) = store {
                history_changes.push(PendingHistoryChange::for_bytes(
                    st.rel_path(&plan.snap.path),
                    None,
                    Some(plan.prev_text.as_bytes().to_vec()),
                    Some(plan.target_text.as_bytes().to_vec()),
                ));
            }
        }
        Ok(())
    }

    fn collect_open_tabs_map(&self) -> HashMap<PathBuf, (usize, usize)> {
        let mut map = HashMap::new();
        for project in &self.projects {
            for tab in &project.tabs {
                if let TabKind::File(file) = &tab.kind {
                    map.insert(
                        canonical(&file.doc.path),
                        (file.doc.cursor.line, file.doc.cursor.col),
                    );
                }
            }
        }
        map
    }

    /// Close tabs matching or living under deleted `paths` WITHOUT pushing
    /// them to the closed-tab reopen stack (deleted files are restored via Undo Delete).
    pub fn close_tabs_under_paths(&mut self, paths: &[PathBuf]) {
        self.close_tabs_under_paths_inner(paths, false);
    }

    /// Close tabs under `paths`, but keep dirty buffers open so asynchronous
    /// destructive jobs cannot discard edits made after their snapshot.
    /// Returns the number of dirty tabs that were retained.
    pub fn close_tabs_under_paths_if_clean(&mut self, paths: &[PathBuf]) -> usize {
        self.close_tabs_under_paths_inner(paths, true)
    }

    fn close_tabs_under_paths_inner(&mut self, paths: &[PathBuf], skip_dirty: bool) -> usize {
        if paths.is_empty() {
            return 0;
        }
        let mut skipped = 0usize;
        for project in self.projects.iter_mut() {
            let mut closed: Vec<u64> = Vec::new();
            for path in paths {
                let target = canonical_after_rename(path);
                for tab in &project.tabs {
                    if let TabKind::File(file) = &tab.kind {
                        let tab_canon = canonical(&file.doc.path);
                        // `starts_with` is component-wise, so deleting `src`
                        // closes `src/a.rs` without matching `src2`. Do not
                        // ask the filesystem: by the time this runs the path is
                        // already in the trash.
                        let under = tab_canon.starts_with(&target);
                        if tab_canon == target || file.doc.path == *path || under {
                            if skip_dirty && file.doc.dirty {
                                skipped += 1;
                                continue;
                            }
                            closed.push(tab.id);
                        }
                    }
                }
            }
            closed.sort_unstable();
            closed.dedup();
            for tab_id in closed {
                // Both synchronous delete and async discard/delete remove the
                // tab as part of a destructive operation (recoverable via
                // Undo Delete / Local History), never via Cmd+Shift+T reopen.
                project.remove_tab_without_history(tab_id);
            }
        }
        skipped
    }
}

impl ProjectState {
    pub(crate) fn push_closed_tab_record(&mut self, record: ClosedTabRecord) {
        self.closed_tabs.retain(|entry| entry.path != record.path);
        self.closed_tabs.push(record);
        if self.closed_tabs.len() > MAX_CLOSED_TABS {
            let excess = self.closed_tabs.len() - MAX_CLOSED_TABS;
            self.closed_tabs.drain(0..excess);
        }
    }

    pub(crate) fn record_closed_tab(&mut self, tab: &Tab) {
        if let Some(record) = ClosedTabRecord::from_tab(tab) {
            self.push_closed_tab_record(record);
        }
    }
}

impl ClosedTabRecord {
    pub fn from_tab(tab: &Tab) -> Option<Self> {
        let TabKind::File(file) = &tab.kind else {
            return None;
        };
        if !file.doc.path.is_file() {
            return None;
        }
        Some(Self {
            worktree: tab.worktree.clone(),
            path: canonical(&file.doc.path),
            cursor_line: file.doc.cursor.line,
            cursor_col: file.doc.cursor.col,
            scroll_line: file.doc.scroll_line,
        })
    }
}

fn push_deleted_file(
    out: &mut Vec<DeletedEntrySnapshot>,
    inline_total: &mut usize,
    store: &LocalHistoryStore,
    path: &Path,
    dirty_map: &HashMap<PathBuf, Vec<u8>>,
    open_tabs: &HashMap<PathBuf, (usize, usize)>,
) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    // A symlink is captured as its link target. `fs::read` would follow it,
    // snapshot the target's bytes and restore a regular file in its place.
    if meta.file_type().is_symlink() {
        out.push(DeletedEntrySnapshot {
            abs_path: path.to_path_buf(),
            rel_path: store.rel_path(path),
            is_dir: false,
            link_target: std::fs::read_link(path).ok(),
            bytes: None,
            was_open_tab: false,
            cursor_line: 0,
            cursor_col: 0,
        });
        return;
    }
    let canon = canonical(path);
    let dirty = dirty_map.get(&canon).cloned();
    let disk = if dirty.is_none() && meta.len() as usize <= MAX_HISTORY_FILE_BYTES {
        std::fs::read(path).ok()
    } else {
        None
    };
    let bytes = dirty.or(disk).and_then(|b| {
        if *inline_total + b.len() <= MAX_INLINE_DELETE_BYTES {
            *inline_total += b.len();
            Some(b)
        } else {
            None
        }
    });
    let cursor = open_tabs.get(&canon).copied();
    out.push(DeletedEntrySnapshot {
        abs_path: path.to_path_buf(),
        rel_path: store.rel_path(path),
        is_dir: false,
        link_target: None,
        bytes,
        was_open_tab: cursor.is_some(),
        cursor_line: cursor.map_or(0, |(l, _)| l),
        cursor_col: cursor.map_or(0, |(_, c)| c),
    });
}

/// Snapshot a file, symlink, or bounded directory tree prior to deletion.
/// Symlinks are captured by link target without following; directories exceeding
/// `MAX_DIR_CAPTURE_FILES` append a sentinel entry so undo refuses partial restores.
pub fn capture_deleted_entries(
    store: &LocalHistoryStore,
    root_target: &Path,
    dirty_map: &HashMap<PathBuf, Vec<u8>>,
    open_tabs: &HashMap<PathBuf, (usize, usize)>,
) -> Vec<DeletedEntrySnapshot> {
    let mut out = Vec::new();
    let Ok(meta) = std::fs::symlink_metadata(root_target) else {
        return out;
    };
    let mut inline_total = 0usize;

    if meta.file_type().is_symlink() || !meta.is_dir() {
        push_deleted_file(
            &mut out,
            &mut inline_total,
            store,
            root_target,
            dirty_map,
            open_tabs,
        );
        return out;
    }

    out.push(DeletedEntrySnapshot {
        abs_path: root_target.to_path_buf(),
        rel_path: store.rel_path(root_target),
        is_dir: true,
        link_target: None,
        bytes: None,
        was_open_tab: false,
        cursor_line: 0,
        cursor_col: 0,
    });
    let max_entries = crate::local_history::MAX_DIR_CAPTURE_FILES;
    let mut entry_count = 0usize;
    // Any unreadable child means the snapshot cannot be restored completely;
    // treat it like exceeding the entry budget and leave the sentinel so
    // undo refuses a partial restore.
    let mut incomplete = false;
    let mut dirs = vec![root_target.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        if incomplete {
            break;
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            incomplete = true;
            break;
        };
        for entry in read {
            let Ok(entry) = entry else {
                incomplete = true;
                break;
            };
            let child = entry.path();
            if child.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            entry_count += 1;
            if entry_count > max_entries {
                incomplete = true;
                break;
            }
            let Ok(m) = std::fs::symlink_metadata(&child) else {
                incomplete = true;
                break;
            };
            if m.file_type().is_symlink() {
                // Links are restore-only entries; never descend into them.
                push_deleted_file(
                    &mut out,
                    &mut inline_total,
                    store,
                    &child,
                    dirty_map,
                    open_tabs,
                );
            } else if m.is_dir() {
                out.push(DeletedEntrySnapshot {
                    abs_path: child.clone(),
                    rel_path: store.rel_path(&child),
                    is_dir: true,
                    link_target: None,
                    bytes: None,
                    was_open_tab: false,
                    cursor_line: 0,
                    cursor_col: 0,
                });
                dirs.push(child);
            } else {
                push_deleted_file(
                    &mut out,
                    &mut inline_total,
                    store,
                    &child,
                    dirty_map,
                    open_tabs,
                );
            }
        }
    }
    if incomplete {
        // Pre-flight undo looks for a snapshot for this sentinel path and
        // refuses a partial restore.
        out.push(DeletedEntrySnapshot {
            abs_path: root_target.to_path_buf(),
            rel_path: String::new(),
            is_dir: false,
            link_target: None,
            bytes: None,
            was_open_tab: false,
            cursor_line: 0,
            cursor_col: 0,
        });
    }
    out
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    a == b || a.starts_with(b) || b.starts_with(a)
}

fn unique_copy_target_reserved(
    source: &Path,
    dest_dir: &Path,
    reserved: &HashSet<PathBuf>,
) -> PathBuf {
    let raw_name = source
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "copy".to_string());
    let is_dir = std::fs::symlink_metadata(source).is_ok_and(|meta| meta.is_dir());
    let taken = |path: &Path| std::fs::symlink_metadata(path).is_ok() || reserved.contains(path);
    let first = dest_dir.join(&raw_name);
    if !taken(&first) {
        return first;
    }
    let (stem, ext) = match is_dir {
        true => (raw_name.as_str(), None),
        false => match raw_name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, Some(e)),
            _ => (raw_name.as_str(), None),
        },
    };
    let build_name = |suffix: String| match ext {
        Some(ext) => format!("{stem} {suffix}.{ext}"),
        None => format!("{stem} {suffix}"),
    };
    let candidate = dest_dir.join(build_name("copy".to_string()));
    if !taken(&candidate) {
        return candidate;
    }
    for n in 2..1000usize {
        let next = dest_dir.join(build_name(format!("copy {n}")));
        if !taken(&next) {
            return next;
        }
    }
    candidate
}

/// Remove a copy this batch created, restoring the pre-copy state as closely
/// as possible (`remove_dir_all` handles a partially written tree).
fn remove_created_copy(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            let _ = std::fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(path);
        }
        Err(_) => {}
    }
}

fn create_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "symlinks are not supported on this platform",
        ))
    }
}

fn copy_recursive(
    src: &Path,
    dst: &Path,
    dirty_map: &HashMap<PathBuf, Vec<u8>>,
) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        // Preserve the link; `fs::copy` would dereference it and the undo
        // entry would delete a regular copy of the target instead.
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let target = std::fs::read_link(src)?;
        return create_symlink(&target, dst);
    }
    if !meta.is_dir() {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let canon = canonical(src);
        if let Some(bytes) = dirty_map.get(&canon) {
            std::fs::write(dst, bytes)?;
        } else {
            std::fs::copy(src, dst)?;
        }
        return Ok(());
    }
    std::fs::create_dir_all(dst)?;
    let mut stack: Vec<(PathBuf, PathBuf)> = vec![(src.to_path_buf(), dst.to_path_buf())];
    let mut seen: HashSet<PathBuf> = HashSet::new();
    while let Some((cur_src, cur_dst)) = stack.pop() {
        if !seen.insert(canonical(&cur_src)) {
            continue;
        }
        for entry in std::fs::read_dir(&cur_src)? {
            let entry = entry?;
            let child_src = entry.path();
            if child_src.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            let child_dst = cur_dst.join(entry.file_name());
            let m = std::fs::symlink_metadata(&child_src)?;
            if m.file_type().is_symlink() {
                let target = std::fs::read_link(&child_src)?;
                create_symlink(&target, &child_dst)?;
            } else if m.is_dir() {
                std::fs::create_dir_all(&child_dst)?;
                stack.push((child_src, child_dst));
            } else {
                let canon = canonical(&child_src);
                if let Some(bytes) = dirty_map.get(&canon) {
                    std::fs::write(&child_dst, bytes)?;
                } else {
                    std::fs::copy(&child_src, &child_dst)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    fn test_model(tag: &str) -> (tempfile::TempDir, tempfile::TempDir, AppModel) {
        let cfg = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        std::fs::write(proj.path().join("alpha.rs"), "fn main() {}\n").unwrap();
        let settings = Settings {
            lsp_enabled: false,
            ..Settings::default()
        };
        let mut model = AppModel {
            settings: settings.clone(),
            projects: Vec::new(),
            active_project: None,
            ui: UiState::default(),
            toasts: Vec::new(),
            recent: Vec::new(),
            recent_files: Vec::new(),
            commands: Vec::new(),
            notifier: None,
            lsp: LspManager::new(false, None),
            should_quit: false,
            version: "test",
            favorite_branches: HashSet::new(),
            git_cmd_log: Vec::new(),
        };
        let mut project = ProjectState::open(proj.path().to_path_buf(), &settings, None).unwrap();
        project.local_history_base = Some(cfg.path().to_path_buf());
        let _ = project.open_file(proj.path().join("alpha.rs"), &settings);
        model.projects.push(project);
        model.active_project = Some(0);
        let _ = tag;
        (cfg, proj, model)
    }

    #[test]
    fn workspace_create_rename_move_copy_delete_undo_redo_cycle() {
        let (_cfg, proj, mut model) = test_model("cycle");
        let root = canonical(proj.path());
        let created = root.join("created.txt");

        // 1. Create -> Undo -> Redo.
        model.create_path_recorded(&created, false).unwrap();
        assert!(created.exists());
        model
            .undo_workspace_operation_with_trash(|p| {
                std::fs::remove_file(p).map_err(|e| e.to_string())
            })
            .unwrap();
        assert!(!created.exists());
        model
            .redo_workspace_operation_with_trash(|p| {
                std::fs::remove_file(p).map_err(|e| e.to_string())
            })
            .unwrap();
        assert!(created.exists());

        // 2. Rename open file -> Undo -> Redo preserves tab buffer.
        let alpha = root.join("alpha.rs");
        let renamed = root.join("beta.rs");
        model.rename_path_recorded(&alpha, &renamed).unwrap();
        assert!(!alpha.exists() && renamed.exists());
        assert_eq!(model.projects[0].tabs[0].path().unwrap(), renamed.as_path());
        model
            .undo_workspace_operation_with_trash(|p| {
                std::fs::remove_file(p).map_err(|e| e.to_string())
            })
            .unwrap();
        assert!(alpha.exists() && !renamed.exists());
        assert_eq!(model.projects[0].tabs[0].path().unwrap(), alpha.as_path());

        // 3. Copy & Move into folder -> Undo Move -> Undo Copy.
        let folder = root.join("sub");
        model.create_path_recorded(&folder, true).unwrap();
        let copied = model
            .copy_paths_recorded(std::slice::from_ref(&alpha), &root)
            .unwrap();
        assert_eq!(copied.len(), 1);
        assert!(copied[0].exists());
        let moved_dest = folder.join("moved.txt");
        model
            .move_paths_recorded(vec![(copied[0].clone(), moved_dest.clone())])
            .unwrap();
        assert!(!copied[0].exists() && moved_dest.exists());
        model
            .undo_workspace_operation_with_trash(|p| {
                std::fs::remove_file(p).map_err(|e| e.to_string())
            })
            .unwrap();
        assert!(copied[0].exists() && !moved_dest.exists());

        // 4. Delete dirty open file -> Undo Delete restores dirty text & reopens tab!
        if let TabKind::File(file) = &mut model.projects[0].tabs[0].kind {
            file.doc.insert_text("// unsaved\n");
        }
        let (deleted, failed) = model.delete_paths_with_mover(std::slice::from_ref(&alpha), |p| {
            std::fs::remove_file(p).map_err(|e| e.to_string())
        });
        assert_eq!(deleted.len(), 1);
        assert!(failed.is_empty());
        assert!(!alpha.exists());
        assert!(model.projects[0].tabs.is_empty());

        model
            .undo_workspace_operation_with_trash(|p| {
                std::fs::remove_file(p).map_err(|e| e.to_string())
            })
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&alpha).unwrap(),
            "// unsaved\nfn main() {}\n"
        );
        assert_eq!(model.projects[0].tabs.len(), 1);
    }

    #[test]
    fn undo_delete_refuses_when_a_file_exceeds_snapshot_limit() {
        let (_cfg, proj, mut model) = test_model("undo-oversize");
        let root = canonical(proj.path());
        let dir = root.join("bigdir");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("small.txt"), "small\n").unwrap();
        // 3 MiB: over `MAX_HISTORY_FILE_BYTES`, so no bytes are captured.
        let big = dir.join("big.bin");
        std::fs::write(&big, vec![b'x'; 3 * 1024 * 1024]).unwrap();

        let (deleted, failed) = model.delete_paths_with_mover(std::slice::from_ref(&dir), |path| {
            std::fs::remove_dir_all(path).map_err(|e| e.to_string())
        });
        assert_eq!(deleted.len(), 1);
        assert!(failed.is_empty());
        assert!(!dir.exists());

        let err = model
            .undo_workspace_operation_with_trash(|p| {
                std::fs::remove_file(p).map_err(|e| e.to_string())
            })
            .unwrap_err();
        assert!(err.contains("big.bin"), "unexpected error: {err}");
        // Nothing was partially restored and the entry is still available.
        assert!(!dir.exists());
        assert_eq!(model.projects[0].op_history.undo.len(), 1);
    }

    #[test]
    fn undo_handles_crlf_files_without_false_staleness() {
        let (_cfg, proj, mut model) = test_model("undo-crlf");
        let root = canonical(proj.path());
        let closed = root.join("crlf.txt");
        // Disk holds CRLF; the snapshot stores LF text plus `Eol::CrLf`.
        std::fs::write(&closed, "beta one\r\nbeta two\r\n").unwrap();
        model.record_multi_file_edit(
            &root,
            HistoryActionKind::ReplaceInFiles,
            "Replace alpha -> beta".into(),
            vec![MultiFileEditSnapshot {
                path: closed.clone(),
                before_text: "alpha one\nalpha two\n".into(),
                after_text: "beta one\nbeta two\n".into(),
                wrote_disk: true,
                encoding: None,
                eol: lazecode_fs::Eol::CrLf,
                had_bom: false,
            }],
        );

        // The guard must recognize CRLF disk text as the operation's own output.
        model.undo_workspace_operation().unwrap();
        assert_eq!(
            std::fs::read(&closed).unwrap(),
            b"alpha one\r\nalpha two\r\n".to_vec()
        );

        model.redo_workspace_operation().unwrap();
        assert_eq!(
            std::fs::read(&closed).unwrap(),
            b"beta one\r\nbeta two\r\n".to_vec()
        );
    }

    #[test]
    fn move_refuses_before_touching_disk_when_any_target_exists() {
        let (_cfg, proj, mut model) = test_model("move-collision");
        let root = canonical(proj.path());
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        std::fs::write(&a, "a\n").unwrap();
        std::fs::write(&b, "b\n").unwrap();
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        // Only the *second* target collides.
        std::fs::write(dest.join("b.txt"), "existing\n").unwrap();

        let err = model
            .move_paths_recorded(vec![
                (a.clone(), dest.join("a.txt")),
                (b.clone(), dest.join("b.txt")),
            ])
            .unwrap_err();
        assert!(err.contains("b.txt"), "unexpected error: {err}");
        // Neither source moved, and nothing was recorded as undoable.
        assert!(
            a.exists(),
            "first move must not run before the collision is known"
        );
        assert!(b.exists());
        assert!(!dest.join("a.txt").exists());
        assert_eq!(
            std::fs::read_to_string(dest.join("b.txt")).unwrap(),
            "existing\n"
        );
        assert!(model.projects[0].op_history.undo.is_empty());
    }

    #[test]
    fn multi_file_edit_undo_redo_and_reopen_closed_tab() {
        let (_cfg, proj, mut model) = test_model("multi");
        let root = canonical(proj.path());
        let alpha = root.join("alpha.rs");
        let closed = root.join("closed.rs");
        std::fs::write(&closed, "let foo = 1;\n").unwrap();

        // Record MultiFileEdit across both open alpha.rs and closed closed.rs.
        if let TabKind::File(file) = &mut model.projects[0].tabs[0].kind {
            file.doc.replace_all_text("fn bar() {}\n");
            let rev = file.doc.revision;
            lazecode_fs::file::write_text_file(
                &file.doc.path,
                "fn bar() {}\n",
                file.doc.encoding,
                file.doc.eol,
                file.doc.had_bom,
            )
            .unwrap();
            file.doc.mark_saved_at(rev);
        }
        std::fs::write(&closed, "let bar = 1;\n").unwrap();
        model.record_multi_file_edit(
            &root,
            HistoryActionKind::ReplaceInFiles,
            "Replace foo/main -> bar".into(),
            vec![
                MultiFileEditSnapshot {
                    path: alpha.clone(),
                    before_text: "fn main() {}\n".into(),
                    after_text: "fn bar() {}\n".into(),
                    wrote_disk: true,
                    encoding: None,
                    eol: lazecode_fs::Eol::Lf,
                    had_bom: false,
                },
                MultiFileEditSnapshot {
                    path: closed.clone(),
                    before_text: "let foo = 1;\n".into(),
                    after_text: "let bar = 1;\n".into(),
                    wrote_disk: true,
                    encoding: None,
                    eol: lazecode_fs::Eol::Lf,
                    had_bom: false,
                },
            ],
        );

        // Undo reverts both files atomically and leaves open disk-synced tabs clean.
        model.undo_workspace_operation().unwrap();
        assert_eq!(std::fs::read_to_string(&alpha).unwrap(), "fn main() {}\n");
        assert_eq!(std::fs::read_to_string(&closed).unwrap(), "let foo = 1;\n");
        if let TabKind::File(file) = &model.projects[0].tabs[0].kind {
            assert_eq!(file.doc.text(), "fn main() {}\n");
            assert!(!file.doc.dirty, "undone disk-backed tab must be clean");
        }

        // Redo reapplies both files and keeps the open tab clean.
        model.redo_workspace_operation().unwrap();
        assert_eq!(std::fs::read_to_string(&alpha).unwrap(), "fn bar() {}\n");
        assert_eq!(std::fs::read_to_string(&closed).unwrap(), "let bar = 1;\n");
        if let TabKind::File(file) = &model.projects[0].tabs[0].kind {
            assert_eq!(file.doc.text(), "fn bar() {}\n");
            assert!(!file.doc.dirty, "redone disk-backed tab must be clean");
        }

        // Closing and reopening restores the closed tab at original cursor.
        let tab_id = model.projects[0].tabs[0].id;
        model.close_tab(0, tab_id);
        assert!(model.projects[0].tabs.is_empty());
        let reopened_id = model.reopen_last_closed_tab().unwrap();
        assert_eq!(model.projects[0].tabs.len(), 1);
        assert_eq!(model.projects[0].tabs[0].id, reopened_id);
    }

    /// Records one ReplaceInFiles-style edit over two files: `alpha.rs` (open)
    /// and `closed.rs` (no tab), leaving both in their post-replace state.
    fn record_replace_pair(model: &mut AppModel, root: &Path, alpha: &Path, closed: &Path) {
        if let TabKind::File(file) = &mut model.projects[0].tabs[0].kind {
            file.doc.replace_all_text("fn bar() {}\n");
            let rev = file.doc.revision;
            lazecode_fs::file::write_text_file(
                &file.doc.path,
                "fn bar() {}\n",
                file.doc.encoding,
                file.doc.eol,
                file.doc.had_bom,
            )
            .unwrap();
            file.doc.mark_saved_at(rev);
        }
        std::fs::write(closed, "let bar = 1;\n").unwrap();
        model.record_multi_file_edit(
            root,
            HistoryActionKind::ReplaceInFiles,
            "Replace foo -> bar".into(),
            vec![
                MultiFileEditSnapshot {
                    path: alpha.to_path_buf(),
                    before_text: "fn main() {}\n".into(),
                    after_text: "fn bar() {}\n".into(),
                    wrote_disk: true,
                    encoding: None,
                    eol: lazecode_fs::Eol::Lf,
                    had_bom: false,
                },
                MultiFileEditSnapshot {
                    path: closed.to_path_buf(),
                    before_text: "let foo = 1;\n".into(),
                    after_text: "let bar = 1;\n".into(),
                    wrote_disk: true,
                    encoding: None,
                    eol: lazecode_fs::Eol::Lf,
                    had_bom: false,
                },
            ],
        );
    }

    #[test]
    fn undo_refuses_to_clobber_unsaved_buffer_edits() {
        let (_cfg, proj, mut model) = test_model("undo-dirty");
        let root = canonical(proj.path());
        let alpha = root.join("alpha.rs");
        let closed = root.join("closed.rs");
        std::fs::write(&closed, "let foo = 1;\n").unwrap();
        record_replace_pair(&mut model, &root, &alpha, &closed);

        // User keeps typing in the open tab after the replace.
        if let TabKind::File(file) = &mut model.projects[0].tabs[0].kind {
            file.doc.replace_all_text("fn bar() {}\n// unsaved\n");
        }

        let err = model.undo_workspace_operation().unwrap_err();
        assert!(err.contains("alpha.rs"), "unexpected error: {err}");
        // Nothing was rewritten: both the newer buffer and the untouched disk
        // file survive, and the entry stays on the stack for a later retry.
        if let TabKind::File(file) = &model.projects[0].tabs[0].kind {
            assert_eq!(file.doc.text(), "fn bar() {}\n// unsaved\n");
        }
        assert_eq!(std::fs::read_to_string(&alpha).unwrap(), "fn bar() {}\n");
        assert_eq!(std::fs::read_to_string(&closed).unwrap(), "let bar = 1;\n");
        assert_eq!(model.projects[0].op_history.undo.len(), 1);
    }

    #[test]
    fn undo_refuses_to_clobber_tabless_file_edited_since_revert() {
        let (_cfg, proj, mut model) = test_model("undo-stale-disk");
        let root = canonical(proj.path());
        let alpha = root.join("alpha.rs");
        let closed = root.join("closed.rs");
        std::fs::write(&closed, "let foo = 1;\n").unwrap();
        record_replace_pair(&mut model, &root, &alpha, &closed);

        // Another tool rewrites the tab-less file after the operation.
        std::fs::write(&closed, "externally rewritten\n").unwrap();

        let err = model.undo_workspace_operation().unwrap_err();
        assert!(err.contains("closed.rs"), "unexpected error: {err}");
        assert_eq!(
            std::fs::read_to_string(&closed).unwrap(),
            "externally rewritten\n"
        );
        assert_eq!(model.projects[0].op_history.undo.len(), 1);

        // Once the file matches the operation's own output, undo proceeds.
        std::fs::write(&closed, "let bar = 1;\n").unwrap();
        model.undo_workspace_operation().unwrap();
        assert_eq!(std::fs::read_to_string(&closed).unwrap(), "let foo = 1;\n");
        assert_eq!(std::fs::read_to_string(&alpha).unwrap(), "fn main() {}\n");
    }

    #[cfg(unix)]
    fn symlink(target: &Path, link: &Path) {
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn undo_delete_recreates_a_symlink_instead_of_copying_its_target() {
        let (_cfg, proj, mut model) = test_model("symlink-delete");
        let root = canonical(proj.path());
        let target = root.join("target.txt");
        std::fs::write(&target, "payload\n").unwrap();
        let link = root.join("link.txt");
        symlink(&target, &link);

        let (deleted, failed) = model
            .delete_paths_with_mover(std::slice::from_ref(&link), |path| {
                std::fs::remove_file(path).map_err(|e| e.to_string())
            });
        assert_eq!(deleted, vec![link.clone()]);
        assert!(failed.is_empty());
        assert!(std::fs::symlink_metadata(&link).is_err());
        // The target itself must never be snapshotted or moved.
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "payload\n");

        model
            .undo_workspace_operation_with_trash(|path| {
                std::fs::remove_file(path).map_err(|e| e.to_string())
            })
            .unwrap();
        let meta = std::fs::symlink_metadata(&link).unwrap();
        assert!(meta.file_type().is_symlink(), "undo must restore a link");
        assert_eq!(std::fs::read_link(&link).unwrap(), target);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "payload\n");
    }

    #[cfg(unix)]
    #[test]
    fn rename_move_and_copy_preserve_a_symlink() {
        let (_cfg, proj, mut model) = test_model("symlink-ops");
        let root = canonical(proj.path());
        let target = root.join("target.txt");
        std::fs::write(&target, "payload\n").unwrap();
        let link = root.join("link.txt");
        symlink(&target, &link);

        // Rename: only the link moves, the target keeps its name and content.
        let renamed = root.join("renamed.txt");
        model.rename_path_recorded(&link, &renamed).unwrap();
        assert!(std::fs::symlink_metadata(&renamed)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_link(&renamed).unwrap(), target);
        assert!(target.exists(), "the symlink target must not move");
        assert!(!link.exists());

        // Move into a folder.
        let folder = root.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let moved = folder.join("renamed.txt");
        model
            .move_paths_recorded(vec![(renamed.clone(), moved.clone())])
            .unwrap();
        assert!(std::fs::symlink_metadata(&moved)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_link(&moved).unwrap(), target);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "payload\n");

        // Copy: the copy is another link, not a regular file with target bytes.
        let copies = model
            .copy_paths_recorded(std::slice::from_ref(&moved), &root)
            .unwrap();
        assert_eq!(copies.len(), 1);
        assert!(std::fs::symlink_metadata(&copies[0])
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_link(&copies[0]).unwrap(), target);
    }

    #[test]
    fn move_rejects_folder_and_child_and_duplicate_destinations() {
        let (_cfg, proj, mut model) = test_model("move-preflight");
        let root = canonical(proj.path());
        let folder = root.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let child = folder.join("child.txt");
        std::fs::write(&child, "child\n").unwrap();
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        let err = model
            .move_paths_recorded(vec![
                (folder.clone(), dest.join("folder")),
                (child.clone(), dest.join("child.txt")),
            ])
            .unwrap_err();
        assert!(!err.is_empty());
        assert!(folder.exists() && child.exists());
        assert!(!dest.join("folder").exists() && !dest.join("child.txt").exists());
        assert!(model.projects[0].op_history.undo.is_empty());

        let a = root.join("a.txt");
        let b = root.join("b.txt");
        std::fs::write(&a, "a\n").unwrap();
        std::fs::write(&b, "b\n").unwrap();
        let same = dest.join("same.txt");
        let err = model
            .move_paths_recorded(vec![(a.clone(), same.clone()), (b.clone(), same)])
            .unwrap_err();
        assert!(!err.is_empty());
        assert!(a.exists() && b.exists());
        assert!(model.projects[0].op_history.undo.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn move_rolls_back_completed_moves_when_a_later_one_fails() {
        use std::os::unix::fs::PermissionsExt;

        let (_cfg, proj, mut model) = test_model("move-rollback");
        let root = canonical(proj.path());
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        std::fs::write(&a, "a\n").unwrap();
        std::fs::write(&b, "b\n").unwrap();
        let ok = root.join("ok");
        let blocked = root.join("blocked");
        std::fs::create_dir_all(&ok).unwrap();
        std::fs::create_dir_all(&blocked).unwrap();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o555)).unwrap();

        let result = model.move_paths_recorded(vec![
            (a.clone(), ok.join("a.txt")),
            (b.clone(), blocked.join("b.txt")),
        ]);
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(result.is_err(), "the read-only destination must fail");
        assert!(a.exists(), "the completed first move must be rolled back");
        assert!(b.exists());
        assert!(!ok.join("a.txt").exists());
        assert!(model.projects[0].op_history.undo.is_empty());
    }

    #[test]
    fn copy_rejects_folder_and_child_selection() {
        let (_cfg, proj, mut model) = test_model("copy-preflight");
        let root = canonical(proj.path());
        let folder = root.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let child = folder.join("child.txt");
        std::fs::write(&child, "child\n").unwrap();
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        let err = model
            .copy_paths_recorded(&[folder.clone(), child], &dest)
            .unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
        assert!(model.projects[0].op_history.undo.is_empty());
    }

    #[test]
    fn copy_gives_duplicate_basenames_distinct_targets() {
        let (_cfg, proj, mut model) = test_model("copy-duplicate");
        let root = canonical(proj.path());
        let first_dir = root.join("first");
        let second_dir = root.join("second");
        std::fs::create_dir_all(&first_dir).unwrap();
        std::fs::create_dir_all(&second_dir).unwrap();
        let first = first_dir.join("a.txt");
        let second = second_dir.join("a.txt");
        std::fs::write(&first, "one\n").unwrap();
        std::fs::write(&second, "two\n").unwrap();
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        let copies = model.copy_paths_recorded(&[first, second], &dest).unwrap();
        assert_eq!(copies.len(), 2);
        assert_ne!(copies[0], copies[1]);
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(&copies[1]).unwrap(), "two\n");
    }

    #[cfg(unix)]
    #[test]
    fn copy_rolls_back_created_copies_when_a_source_fails() {
        use std::os::unix::fs::PermissionsExt;

        let (_cfg, proj, mut model) = test_model("copy-rollback");
        let root = canonical(proj.path());
        let good = root.join("good.txt");
        let bad = root.join("bad.txt");
        std::fs::write(&good, "good\n").unwrap();
        std::fs::write(&bad, "bad\n").unwrap();
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o000)).unwrap();
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        let result = model.copy_paths_recorded(&[good, bad.clone()], &dest);
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(result.is_err(), "an unreadable source must fail the batch");
        assert_eq!(
            std::fs::read_dir(&dest).unwrap().count(),
            0,
            "earlier copies must be removed"
        );
        assert!(model.projects[0].op_history.undo.is_empty());
    }

    #[test]
    fn delete_closes_tabs_under_a_deleted_directory() {
        let (_cfg, proj, mut model) = test_model("delete-child-tab");
        let root = canonical(proj.path());
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let child = src.join("a.rs");
        std::fs::write(&child, "fn a() {}\n").unwrap();
        let settings = model.settings.clone();
        model.projects[0]
            .open_file(child.clone(), &settings)
            .unwrap();
        assert!(model.projects[0]
            .tabs
            .iter()
            .any(|tab| tab.path() == child.to_str()));

        let (deleted, failed) = model.delete_paths_with_mover(std::slice::from_ref(&src), |path| {
            std::fs::remove_dir_all(path).map_err(|e| e.to_string())
        });
        assert_eq!(deleted, vec![src]);
        assert!(failed.is_empty());
        assert!(
            model.projects[0]
                .tabs
                .iter()
                .all(|tab| tab.path() != child.to_str()),
            "child tab must close after deleting its parent folder"
        );
        // The unrelated initially-open tab survives.
        assert!(model.projects[0]
            .tabs
            .iter()
            .any(|tab| tab.path() == root.join("alpha.rs").to_str()));
    }

    #[test]
    fn reopen_closed_tab_focuses_its_own_worktree() {
        let (_cfg, proj, mut model) = test_model("reopen-worktree");
        let root = canonical(proj.path());
        let linked = root.join("linked");
        std::fs::create_dir_all(&linked).unwrap();
        let linked_file = linked.join("linked.rs");
        std::fs::write(&linked_file, "fn linked() {}\n").unwrap();
        let worktree = WorktreeState::load("linked".into(), canonical(&linked), false, &[]);
        model.projects[0].worktrees.push(worktree);
        let settings = model.settings.clone();

        // Opening a file from the inactive checkout files the tab there but
        // leaves the main checkout focused.
        let tab_id = model.projects[0]
            .open_file(canonical(&linked_file), &settings)
            .unwrap();
        assert_eq!(model.projects[0].active_worktree, 0);
        model.projects[0].close_tab(tab_id);
        assert_eq!(model.projects[0].active_worktree, 0);

        let reopened = model.reopen_last_closed_tab().unwrap();
        assert_eq!(model.projects[0].active_worktree, 1);
        assert_eq!(model.projects[0].active_root(), linked.as_path());
        assert_eq!(model.projects[0].active_tab, Some(reopened));
        let tab = model.projects[0].tab_by_id(reopened).unwrap();
        assert_eq!(tab.worktree, linked);
    }

    #[test]
    fn redo_create_folder_fails_when_captured_content_was_not_snapshotted() {
        let (_cfg, proj, mut model) = test_model("redo-oversize");
        let root = canonical(proj.path());
        let folder = root.join("created");
        model.create_path_recorded(&folder, true).unwrap();
        let big = folder.join("big.bin");
        std::fs::write(&big, vec![b'x'; 5 * 1024 * 1024]).unwrap();

        model
            .undo_workspace_operation_with_trash(|path| {
                std::fs::remove_dir_all(path).map_err(|e| e.to_string())
            })
            .unwrap();
        assert!(!folder.exists());

        let err = model
            .redo_workspace_operation_with_trash(|path| {
                std::fs::remove_file(path).map_err(|e| e.to_string())
            })
            .unwrap_err();
        assert!(err.contains("big.bin"), "unexpected error: {err}");
        assert!(!folder.exists(), "redo must not create a partial folder");
        assert_eq!(model.projects[0].op_history.redo.len(), 1);
    }

    #[test]
    fn undo_refuses_buffer_only_snapshot_without_an_open_tab() {
        let (_cfg, proj, mut model) = test_model("buffer-only-tabless");
        let root = canonical(proj.path());
        let closed = root.join("closed.rs");
        std::fs::write(&closed, "a\n").unwrap();
        model.record_multi_file_edit(
            &root,
            HistoryActionKind::ReplaceInFiles,
            "buffer only".into(),
            vec![MultiFileEditSnapshot {
                path: closed.clone(),
                before_text: "a\n".into(),
                after_text: "b\n".into(),
                wrote_disk: false,
                encoding: None,
                eol: lazecode_fs::Eol::Lf,
                had_bom: false,
            }],
        );

        let err = model.undo_workspace_operation().unwrap_err();
        assert!(err.contains("closed.rs"), "unexpected error: {err}");
        assert_eq!(std::fs::read_to_string(&closed).unwrap(), "a\n");
        assert_eq!(model.projects[0].op_history.undo.len(), 1);
    }

    #[test]
    fn undo_refuses_to_resurrect_a_file_deleted_after_the_operation() {
        let (_cfg, proj, mut model) = test_model("undo-missing");
        let root = canonical(proj.path());
        let closed = root.join("closed.rs");
        std::fs::write(&closed, "b\n").unwrap();
        model.record_multi_file_edit(
            &root,
            HistoryActionKind::ReplaceInFiles,
            "replace".into(),
            vec![MultiFileEditSnapshot {
                path: closed.clone(),
                before_text: "a\n".into(),
                after_text: "b\n".into(),
                wrote_disk: true,
                encoding: None,
                eol: lazecode_fs::Eol::Lf,
                had_bom: false,
            }],
        );
        std::fs::remove_file(&closed).unwrap();

        let err = model.undo_workspace_operation().unwrap_err();
        assert!(err.contains("closed.rs"), "unexpected error: {err}");
        assert!(!closed.exists(), "undo must not resurrect a deleted file");
        assert_eq!(model.projects[0].op_history.undo.len(), 1);
    }

    #[test]
    fn undo_rollback_restores_dirty_buffer_and_prior_disk_bytes() {
        let (_cfg, proj, mut model) = test_model("undo-rollback-dirty");
        let root = canonical(proj.path());
        let first = root.join("first.rs");
        let missing_dir = root.join("sub");
        std::fs::create_dir_all(&missing_dir).unwrap();
        let second = missing_dir.join("second.rs");
        std::fs::write(&first, "after\n").unwrap();
        std::fs::write(&second, "after2\n").unwrap();
        let first_tab = model.open_file_in(0, first.clone()).unwrap();
        model.open_file_in(0, second.clone()).unwrap();

        // The open first buffer is dirty and already holds the undo target while
        // disk still holds the operation's output. Rollback must restore both.
        if let TabKind::File(file) = &mut model.projects[0].tab_mut_by_id(first_tab).unwrap().kind {
            file.doc.replace_all_text("before\n");
            file.doc.dirty = true;
        }
        std::fs::remove_dir_all(&missing_dir).unwrap();

        model.record_multi_file_edit(
            &root,
            HistoryActionKind::LspRename,
            "rename".into(),
            vec![
                MultiFileEditSnapshot {
                    path: first.clone(),
                    before_text: "before\n".into(),
                    after_text: "after\n".into(),
                    wrote_disk: true,
                    encoding: None,
                    eol: lazecode_fs::Eol::Lf,
                    had_bom: false,
                },
                MultiFileEditSnapshot {
                    path: second.clone(),
                    before_text: "before2\n".into(),
                    after_text: "after2\n".into(),
                    wrote_disk: true,
                    encoding: None,
                    eol: lazecode_fs::Eol::Lf,
                    had_bom: false,
                },
            ],
        );

        assert!(model.undo_workspace_operation().is_err());
        if let TabKind::File(file) = &model.projects[0].tab_by_id(first_tab).unwrap().kind {
            assert_eq!(file.doc.text(), "before\n");
            assert!(
                file.doc.dirty,
                "dirty buffer must stay dirty after rollback"
            );
        }
        assert_eq!(
            std::fs::read_to_string(&first).unwrap(),
            "after\n",
            "rollback must restore the file's prior disk bytes, not the buffer"
        );
    }

    #[test]
    fn undo_rollback_keeps_clean_state_for_saved_buffer_only_edit() {
        let (_cfg, proj, mut model) = test_model("undo-rollback-clean");
        let root = canonical(proj.path());
        let first = root.join("first.rs");
        let missing_dir = root.join("sub");
        std::fs::create_dir_all(&missing_dir).unwrap();
        let second = missing_dir.join("second.rs");
        std::fs::write(&first, "after\n").unwrap();
        std::fs::write(&second, "after2\n").unwrap();

        let first_tab = model.open_file_in(0, first.clone()).unwrap();
        model.open_file_in(0, second.clone()).unwrap();
        // Remove the second file's parent directory so Phase 1 open check succeeds
        // while Phase 2 disk write for `second.rs` fails and triggers rollback.
        std::fs::remove_dir_all(&missing_dir).unwrap();

        model.record_multi_file_edit(
            &root,
            HistoryActionKind::LspRename,
            "rename".into(),
            vec![
                MultiFileEditSnapshot {
                    path: first.clone(),
                    before_text: "before\n".into(),
                    after_text: "after\n".into(),
                    wrote_disk: false,
                    encoding: None,
                    eol: lazecode_fs::Eol::Lf,
                    had_bom: false,
                },
                MultiFileEditSnapshot {
                    path: second.clone(),
                    before_text: "before2\n".into(),
                    after_text: "after2\n".into(),
                    wrote_disk: true,
                    encoding: None,
                    eol: lazecode_fs::Eol::Lf,
                    had_bom: false,
                },
            ],
        );

        assert!(model.undo_workspace_operation().is_err());
        if let TabKind::File(file) = &model.projects[0].tab_by_id(first_tab).unwrap().kind {
            assert_eq!(file.doc.text(), "after\n");
            assert!(
                !file.doc.dirty,
                "rolled-back clean buffer-only tab must stay clean"
            );
        }
    }

    #[test]
    fn undo_delete_reports_item_limit_for_oversized_directory() {
        let (_cfg, proj, mut model) = test_model("delete-limit-msg");
        let root = canonical(proj.path());
        let big_dir = root.join("many");
        std::fs::create_dir_all(&big_dir).unwrap();
        for idx in 0..260 {
            std::fs::write(big_dir.join(format!("f{idx}.txt")), "x\n").unwrap();
        }
        let (_, failed) = model.delete_paths_with_mover(std::slice::from_ref(&big_dir), |path| {
            std::fs::remove_dir_all(path).map_err(|e| e.to_string())
        });
        assert!(failed.is_empty());

        let err = model.undo_workspace_operation().unwrap_err();
        assert!(err.contains("250"), "expected 250-item limit error: {err}");
    }

    #[cfg(unix)]
    #[test]
    fn undo_refuses_to_follow_closed_symlink() {
        let (_cfg, proj, mut model) = test_model("undo-closed-symlink");
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "after\n").unwrap();

        let root = canonical(proj.path());
        let link = root.join("closed.rs");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        model.record_multi_file_edit(
            &root,
            HistoryActionKind::ReplaceInFiles,
            "replace".into(),
            vec![MultiFileEditSnapshot {
                path: link.clone(),
                before_text: "before\n".into(),
                after_text: "after\n".into(),
                wrote_disk: true,
                encoding: None,
                eol: lazecode_fs::Eol::Lf,
                had_bom: false,
            }],
        );

        let err = model.undo_workspace_operation().unwrap_err();
        assert!(
            err.contains("closed.rs"),
            "closed symlink must be rejected cleanly: {err}"
        );
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "after\n");
    }

    #[test]
    fn async_close_skips_dirty_tabs_and_records_no_reopen_entry() {
        let (_cfg, proj, mut model) = test_model("async-close-history");
        let root = canonical(proj.path());
        let alpha = root.join("alpha.rs");
        let tab_id = model.projects[0].tabs[0].id;
        if let TabKind::File(file) = &mut model.projects[0].tabs[0].kind {
            file.doc.insert_char('!');
        }
        assert_eq!(
            model.close_tabs_under_paths_if_clean(std::slice::from_ref(&alpha)),
            1
        );
        assert!(model.projects[0].tab_by_id(tab_id).is_some());
        if let TabKind::File(file) = &mut model.projects[0].tab_mut_by_id(tab_id).unwrap().kind {
            file.doc.dirty = false;
        }
        assert_eq!(
            model.close_tabs_under_paths_if_clean(std::slice::from_ref(&alpha)),
            0
        );
        assert!(model.projects[0].tab_by_id(tab_id).is_none());
        assert!(
            model.projects[0].closed_tabs.is_empty(),
            "discarded/deleted tabs must not enter Cmd+Shift+T reopen history"
        );
    }

    #[test]
    fn ensure_tree_path_refreshes_file_to_directory_kind_change() {
        let (_cfg, proj, mut model) = test_model("locate-kind-change");
        let root = canonical(proj.path());
        let path = root.join("alpha.rs");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("nested.rs"), "fn nested() {}\n").unwrap();
        let rel = Path::new("alpha.rs").join("nested.rs");
        assert!(model.projects[0].ensure_tree_path(&rel, &model.settings.ignored_patterns));
        let tree = &mut model.projects[0].active_worktree_mut().tree;
        assert!(lazecode_fs::tree::find_mut(tree, Path::new("alpha.rs"))
            .is_some_and(|node| node.kind == lazecode_fs::tree::NodeKind::Folder));
        assert!(lazecode_fs::tree::find_mut(tree, &rel)
            .is_some_and(|node| node.kind == lazecode_fs::tree::NodeKind::File));
    }
}
