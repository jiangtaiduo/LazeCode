//! Persistent project-scoped Local History snapshot store.
//!
//! Captures pre/post file states across saves, deletions, renames, moves,
//! multi-file replaces, LSP refactors, conflict resolutions, and Git discards
//! under `Settings::config_dir()/local-history/<project-key>/`.

use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use ring::digest::{Context as DigestContext, SHA256};
use serde::{Deserialize, Serialize};

use crate::settings::{canonical, Settings};

/// Maximum single-file payload captured by Local History (2 MiB).
pub const MAX_HISTORY_FILE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum total payload captured per directory tree operation (16 MiB).
pub const MAX_DIR_CAPTURE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum files captured per single directory delete/copy/move snapshot.
pub const MAX_DIR_CAPTURE_FILES: usize = 250;
/// Maximum entries kept per project store before pruning oldest records.
pub const MAX_ENTRIES_PER_PROJECT: usize = 400;
/// Maximum age for Local History records (14 days).
pub const MAX_HISTORY_AGE_MS: u64 = 14 * 24 * 60 * 60 * 1000;
/// Maximum on-disk blob cache size per project before old blobs are collected (64 MiB).
pub const MAX_STORE_BLOB_BYTES: u64 = 64 * 1024 * 1024;

static STORE_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();

fn lock_for_store(store_dir: &Path) -> Arc<Mutex<()>> {
    let map = STORE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(store_dir.to_path_buf())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// What user/app action created a Local History entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryActionKind {
    Save,
    CreateFile,
    CreateDir,
    Rename,
    Move,
    Copy,
    Delete,
    ReplaceInFiles,
    LspRename,
    BeforeDiscard,
    BeforeRollback,
    BeforeConflictResolve,
    ConflictResolved,
    ExternalReload,
    RevertHistory,
    WorkspaceUndo,
    WorkspaceRedo,
}

impl HistoryActionKind {
    /// Localized display label for UI lists & badges.
    pub fn display_label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Save, true) => "保存",
            (Self::Save, false) => "Save",
            (Self::CreateFile, true) => "新建文件",
            (Self::CreateFile, false) => "New File",
            (Self::CreateDir, true) => "新建目录",
            (Self::CreateDir, false) => "New Folder",
            (Self::Rename, true) => "重命名",
            (Self::Rename, false) => "Rename",
            (Self::Move, true) => "移动",
            (Self::Move, false) => "Move",
            (Self::Copy, true) => "复制",
            (Self::Copy, false) => "Copy",
            (Self::Delete, true) => "删除",
            (Self::Delete, false) => "Delete",
            (Self::ReplaceInFiles, true) => "全局替换",
            (Self::ReplaceInFiles, false) => "Replace in Files",
            (Self::LspRename, true) => "符号重命名",
            (Self::LspRename, false) => "Symbol Rename",
            (Self::BeforeDiscard, true) => "放弃更改前",
            (Self::BeforeDiscard, false) => "Before Discard",
            (Self::BeforeRollback, true) => "回滚变更块前",
            (Self::BeforeRollback, false) => "Before Rollback",
            (Self::BeforeConflictResolve, true) => "解决冲突前",
            (Self::BeforeConflictResolve, false) => "Before Resolve",
            (Self::ConflictResolved, true) => "解决冲突",
            (Self::ConflictResolved, false) => "Conflict Resolved",
            (Self::ExternalReload, true) => "外部变更前",
            (Self::ExternalReload, false) => "External Change",
            (Self::RevertHistory, true) => "历史恢复",
            (Self::RevertHistory, false) => "Revert",
            (Self::WorkspaceUndo, true) => "撤销操作",
            (Self::WorkspaceUndo, false) => "Undo",
            (Self::WorkspaceRedo, true) => "重做操作",
            (Self::WorkspaceRedo, false) => "Redo",
        }
    }
}

/// Which side of a [`FileChangeRecord`] to inspect or restore.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotSide {
    Before,
    After,
}

/// Content state of one file/folder at a point in time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SnapshotState {
    Missing,
    Dir,
    Blob {
        sha256: String,
        size: u64,
        is_binary: bool,
    },
    TooLarge {
        size: u64,
    },
}

/// Single path state transition recorded inside a [`LocalHistoryEntry`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChangeRecord {
    pub rel_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_rel_path: Option<String>,
    pub before: SnapshotState,
    pub after: SnapshotState,
}

/// One persisted timeline record for a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalHistoryEntry {
    pub id: u64,
    pub timestamp_ms: u64,
    pub kind: HistoryActionKind,
    #[serde(default)]
    pub label: String,
    pub changes: Vec<FileChangeRecord>,
}

/// Pending unsaved/pre-op change prepared before mutating disk or store.
#[derive(Clone, Debug)]
pub struct PendingHistoryChange {
    pub rel_path: String,
    pub old_rel_path: Option<String>,
    pub before_bytes: Option<Vec<u8>>,
    pub before_state: Option<SnapshotState>,
    pub after_bytes: Option<Vec<u8>>,
    pub after_state: Option<SnapshotState>,
}

impl PendingHistoryChange {
    pub fn for_bytes(
        rel_path: String,
        old_rel_path: Option<String>,
        before: Option<Vec<u8>>,
        after: Option<Vec<u8>>,
    ) -> Self {
        Self {
            rel_path,
            old_rel_path,
            before_state: if before.is_none() {
                Some(SnapshotState::Missing)
            } else {
                None
            },
            before_bytes: before,
            after_state: if after.is_none() {
                Some(SnapshotState::Missing)
            } else {
                None
            },
            after_bytes: after,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct HistoryIndex {
    next_id: u64,
    entries: Vec<LocalHistoryEntry>,
}

/// Project-scoped Local History repository on disk.
#[derive(Clone, Debug)]
pub struct LocalHistoryStore {
    root: PathBuf,
    store_dir: PathBuf,
}

/// Result of [`LocalHistoryStore::restore_change`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoredPath {
    /// Absolute path that now holds the restored state.
    pub path: PathBuf,
    /// Absolute path the state came from, when the change was a path move
    /// (rename/move). `None` for in-place content reverts.
    pub moved_from: Option<PathBuf>,
}

impl LocalHistoryStore {
    /// Open (lazily) the Local History store for `project_root` under the active
    /// `Settings::config_dir()/local-history/<hash>`.
    pub fn for_project(project_root: &Path) -> Self {
        let base = Settings::config_dir().join("local-history");
        Self::open_at(base, project_root)
    }

    /// Open a store under an explicit `base_dir` (primarily for isolated tests).
    pub fn open_at(base_dir: PathBuf, project_root: &Path) -> Self {
        let canon = canonical(project_root);
        let key = short_sha256_hex(canon.to_string_lossy().as_bytes(), 16);
        let store_dir = base_dir.join(key);
        Self {
            root: canon,
            store_dir,
        }
    }

    pub fn project_root(&self) -> &Path {
        &self.root
    }

    pub fn store_dir(&self) -> &Path {
        &self.store_dir
    }

    fn blobs_dir(&self) -> PathBuf {
        self.store_dir.join("blobs")
    }

    fn index_path(&self) -> PathBuf {
        self.store_dir.join("index.json")
    }

    /// Convert an absolute or relative path into a normalized forward-slash
    /// path relative to the store root.
    ///
    /// Returns an empty string for a path outside `self.root`: flattening an
    /// absolute path into components would make `safe_join_rel` re-prepend the
    /// root and write into a bogus subtree. Callers treat empty as "not in this
    /// store" and skip the history entry.
    pub fn rel_path(&self, path: &Path) -> String {
        let raw = if path.is_absolute() {
            if let Ok(rel) = path.strip_prefix(&self.root) {
                rel.to_path_buf()
            } else {
                let canon_path = canonical(path);
                match canon_path.strip_prefix(&self.root) {
                    Ok(rel) => rel.to_path_buf(),
                    Err(_) => return String::new(),
                }
            }
        } else {
            path.to_path_buf()
        };
        raw.components()
            .filter_map(|c| match c {
                std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// Read up to [`MAX_HISTORY_FILE_BYTES`] of an on-disk file, dirty overrides
    /// aside. Returns `None` for directories, symlinks, oversized or unreadable
    /// paths — callers treat a missing payload as "not restorable".
    pub fn capture_disk_bytes(path: &Path) -> Option<Vec<u8>> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if !meta.is_file() || meta.file_type().is_symlink() {
            return None;
        }
        if meta.len() as usize > MAX_HISTORY_FILE_BYTES {
            return None;
        }
        std::fs::read(path).ok()
    }

    /// Capture the bytes of `path` plus the snapshot state that describes them.
    /// A successful read reports [`SnapshotState::Blob`] only when the payload is
    /// present; the sha256 is content-addressed and does not imply a stored blob.
    pub fn capture_disk_path(path: &Path) -> (SnapshotState, Option<Vec<u8>>) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return (SnapshotState::Missing, None);
        };
        if meta.is_dir() {
            return (SnapshotState::Dir, None);
        }
        let len = meta.len();
        let Some(bytes) = Self::capture_disk_bytes(path) else {
            return if len as usize > MAX_HISTORY_FILE_BYTES {
                (SnapshotState::TooLarge { size: len }, None)
            } else {
                (SnapshotState::Missing, None)
            };
        };
        let is_binary = bytes.iter().take(8192).any(|&b| b == 0);
        (
            SnapshotState::Blob {
                sha256: short_sha256_hex(&bytes, 64),
                size: bytes.len() as u64,
                is_binary,
            },
            Some(bytes),
        )
    }

    /// Collect snapshots for a file or directory subtree on disk (for delete,
    /// copy, move, or before-discard snapshots), honoring safety limits.
    pub fn collect_tree_changes(
        &self,
        path: &Path,
        is_before: bool,
        dirty_overrides: &HashMap<PathBuf, Vec<u8>>,
    ) -> Vec<PendingHistoryChange> {
        let canon_target = canonical(path);
        let mut out = Vec::new();
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return out;
        };
        if !meta.is_dir() {
            let bytes = dirty_overrides
                .get(&canon_target)
                .cloned()
                .or_else(|| Self::capture_disk_bytes(path));
            let rel = self.rel_path(path);
            let (before_bytes, before_state, after_bytes, after_state) = if is_before {
                let st = if bytes.is_some() {
                    None
                } else if meta.len() as usize > MAX_HISTORY_FILE_BYTES {
                    Some(SnapshotState::TooLarge { size: meta.len() })
                } else {
                    Some(SnapshotState::Missing)
                };
                (bytes, st, None, Some(SnapshotState::Missing))
            } else {
                (None, Some(SnapshotState::Missing), bytes, None)
            };
            out.push(PendingHistoryChange {
                rel_path: rel,
                old_rel_path: None,
                before_bytes,
                before_state,
                after_bytes,
                after_state,
            });
            return out;
        }

        // Directory: record the root folder plus files underneath (skipping .git).
        let root_rel = self.rel_path(path);
        out.push(PendingHistoryChange {
            rel_path: root_rel,
            old_rel_path: None,
            before_bytes: None,
            before_state: Some(if is_before {
                SnapshotState::Dir
            } else {
                SnapshotState::Missing
            }),
            after_bytes: None,
            after_state: Some(if is_before {
                SnapshotState::Missing
            } else {
                SnapshotState::Dir
            }),
        });

        let mut stack = vec![path.to_path_buf()];
        let mut total_bytes = 0usize;
        let mut count = 0usize;
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if count >= MAX_DIR_CAPTURE_FILES {
                    break;
                }
                let child = entry.path();
                if child.file_name().is_some_and(|n| n == ".git") {
                    continue;
                }
                let Ok(m) = std::fs::symlink_metadata(&child) else {
                    continue;
                };
                if m.file_type().is_symlink() {
                    continue;
                }
                let rel = self.rel_path(&child);
                if m.is_dir() {
                    out.push(PendingHistoryChange {
                        rel_path: rel,
                        old_rel_path: None,
                        before_bytes: None,
                        before_state: Some(if is_before {
                            SnapshotState::Dir
                        } else {
                            SnapshotState::Missing
                        }),
                        after_bytes: None,
                        after_state: Some(if is_before {
                            SnapshotState::Missing
                        } else {
                            SnapshotState::Dir
                        }),
                    });
                    stack.push(child);
                    continue;
                }
                count += 1;
                let canon_child = canonical(&child);
                let mut file_bytes = dirty_overrides.get(&canon_child).cloned();
                let state_override = if file_bytes.is_none() {
                    if m.len() as usize > MAX_HISTORY_FILE_BYTES
                        || total_bytes + m.len() as usize > MAX_DIR_CAPTURE_BYTES
                    {
                        Some(SnapshotState::TooLarge { size: m.len() })
                    } else {
                        file_bytes = std::fs::read(&child).ok();
                        None
                    }
                } else {
                    None
                };
                if let Some(ref b) = file_bytes {
                    total_bytes += b.len();
                }
                let (before_bytes, before_state, after_bytes, after_state) = if is_before {
                    (
                        file_bytes,
                        state_override,
                        None,
                        Some(SnapshotState::Missing),
                    )
                } else {
                    (
                        None,
                        Some(SnapshotState::Missing),
                        file_bytes,
                        state_override,
                    )
                };
                out.push(PendingHistoryChange {
                    rel_path: rel,
                    old_rel_path: None,
                    before_bytes,
                    before_state,
                    after_bytes,
                    after_state,
                });
            }
        }
        out
    }

    /// Record a Local History entry atomically. Returns the assigned entry id if
    /// any non-empty changes were recorded.
    pub fn record(
        &self,
        kind: HistoryActionKind,
        label: impl Into<String>,
        pending: Vec<PendingHistoryChange>,
    ) -> anyhow::Result<Option<u64>> {
        // `rel_path` is the store's addressing key; an empty one cannot be
        // restored (`safe_join_rel` rejects it), so drop it here rather than
        // persisting an unusable entry.
        let pending: Vec<PendingHistoryChange> = pending
            .into_iter()
            .filter(|item| !item.rel_path.is_empty())
            .collect();
        if pending.is_empty() {
            return Ok(None);
        }
        let label = label.into();
        let lock = lock_for_store(&self.store_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

        std::fs::create_dir_all(self.blobs_dir())?;
        let mut records = Vec::with_capacity(pending.len());
        for item in pending {
            let before = match (item.before_bytes, item.before_state) {
                (Some(bytes), _) => self.store_blob(&bytes)?,
                (None, Some(state)) => state,
                (None, None) => SnapshotState::Missing,
            };
            let after = match (item.after_bytes, item.after_state) {
                (Some(bytes), _) => self.store_blob(&bytes)?,
                (None, Some(state)) => state,
                (None, None) => SnapshotState::Missing,
            };
            if before == after && item.old_rel_path.is_none() {
                continue;
            }
            records.push(FileChangeRecord {
                rel_path: item.rel_path,
                old_rel_path: item.old_rel_path,
                before,
                after,
            });
        }
        if records.is_empty() {
            return Ok(None);
        }

        let mut index = self.load_index_locked();
        index.next_id = index.next_id.saturating_add(1).max(1);
        let id = index.next_id;
        let now_ms = now_epoch_ms();
        index.entries.push(LocalHistoryEntry {
            id,
            timestamp_ms: now_ms,
            kind,
            label,
            changes: records,
        });
        let stale_blobs = self.prune_locked(&mut index, now_ms);
        self.save_index_locked(&index)?;
        // Delete orphaned blobs only after the index that no longer references
        // them is durable; a crash in between can leak files, never dangle a
        // live reference.
        for path in stale_blobs {
            let _ = std::fs::remove_file(path);
        }
        Ok(Some(id))
    }

    /// Return project entries newest-first.
    pub fn list_entries_for_project(&self) -> Vec<LocalHistoryEntry> {
        let lock = lock_for_store(&self.store_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries = self.load_index_locked().entries;
        entries.reverse();
        entries
    }

    /// Return one entry by id without cloning the whole index.
    pub fn entry_by_id(&self, entry_id: u64) -> Option<LocalHistoryEntry> {
        let lock = lock_for_store(&self.store_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.load_index_locked()
            .entries
            .into_iter()
            .find(|entry| entry.id == entry_id)
    }

    /// Bytes of the `before` snapshot for `rel_path` inside `entry_id`, if stored.
    ///
    /// Callers restoring many files from one entry should fetch the entry once
    /// (`entry_by_id`) and read each blob, instead of calling this per file: each
    /// call parses the index.
    pub fn before_blob_bytes(&self, entry_id: u64, rel_path: &str) -> Option<Vec<u8>> {
        let entry = self.entry_by_id(entry_id)?;
        let change = entry.changes.iter().find(|c| c.rel_path == rel_path)?;
        self.read_blob_bytes(&change.before)
    }

    /// Return entries affecting `rel_path` (newest-first), following renames and
    /// moves backward through history. When `include_children` is true (folder),
    /// matches any change whose path equals `rel_path` or lives under `rel_path/`.
    pub fn list_entries_for_path(
        &self,
        rel_path: &str,
        include_children: bool,
    ) -> Vec<(LocalHistoryEntry, FileChangeRecord)> {
        let target = normalize_rel(rel_path);
        if target.is_empty() {
            return self
                .list_entries_for_project()
                .into_iter()
                .flat_map(|entry| {
                    let clone = entry.clone();
                    entry
                        .changes
                        .into_iter()
                        .map(move |change| (clone.clone(), change))
                })
                .collect();
        }
        let entries = self.list_entries_for_project();
        let mut tracked_names: HashSet<String> = HashSet::from([target.clone()]);
        let mut out = Vec::new();
        for entry in entries {
            let mut matched_changes = Vec::new();
            for change in &entry.changes {
                let hit = if include_children {
                    tracked_names.iter().any(|name| {
                        change.rel_path == *name
                            || change.rel_path.starts_with(&format!("{name}/"))
                            || change.old_rel_path.as_ref().is_some_and(|old| {
                                old == name || old.starts_with(&format!("{name}/"))
                            })
                    })
                } else {
                    tracked_names.contains(&change.rel_path)
                        || change
                            .old_rel_path
                            .as_ref()
                            .is_some_and(|old| tracked_names.contains(old))
                };
                if hit {
                    matched_changes.push(change.clone());
                }
            }
            // Follow renames backward so viewing history of `new.rs` includes `old.rs`.
            for change in &matched_changes {
                if tracked_names.contains(&change.rel_path) {
                    if let Some(old) = &change.old_rel_path {
                        tracked_names.insert(old.clone());
                    }
                }
            }
            for change in matched_changes {
                out.push((entry.clone(), change));
            }
        }
        out
    }

    /// Read stored bytes for a [`SnapshotState::Blob`].
    pub fn read_blob_bytes(&self, state: &SnapshotState) -> Option<Vec<u8>> {
        let SnapshotState::Blob { sha256, size, .. } = state else {
            return None;
        };
        let path = self.blobs_dir().join(sha256);
        let compressed = std::fs::read(&path).ok()?;
        let decoder = ZlibDecoder::new(compressed.as_slice());
        let limit = (*size).min(MAX_HISTORY_FILE_BYTES as u64).saturating_add(1);
        let mut out = Vec::new();
        decoder.take(limit).read_to_end(&mut out).ok()?;
        if out.len() as u64 != *size || out.len() > MAX_HISTORY_FILE_BYTES {
            return None;
        }
        if short_sha256_hex(&out, 64) != *sha256 {
            return None;
        }
        Some(out)
    }

    /// Read stored UTF-8 text (lossy fallback for display) for a blob.
    pub fn read_blob_text(&self, state: &SnapshotState) -> Option<String> {
        let SnapshotState::Blob { is_binary, .. } = state else {
            return None;
        };
        if *is_binary {
            return None;
        }
        let bytes = self.read_blob_bytes(state)?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Restore a specific file change snapshot (`Before` or `After`) onto disk and
    /// record a `RevertHistory` audit entry. Returns the restored absolute path.
    ///
    /// A change carrying `old_rel_path` describes a path move (rename/move): its
    /// `before` state belongs to the old path and its `after` state to the new one.
    /// Reverting such a change moves the entry back instead of writing bytes to a
    /// single path, which would leave both names behind or duplicate a directory.
    pub fn restore_change(
        &self,
        entry_id: u64,
        rel_path: &str,
        side: SnapshotSide,
    ) -> anyhow::Result<RestoredPath> {
        let (target_state, old_rel_path) = {
            let lock = lock_for_store(&self.store_dir);
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let index = self.load_index_locked();
            let entry = index
                .entries
                .iter()
                .find(|e| e.id == entry_id)
                .ok_or_else(|| anyhow::anyhow!("Local history entry #{entry_id} not found"))?;
            let change = entry
                .changes
                .iter()
                .find(|c| c.rel_path == rel_path)
                .ok_or_else(|| {
                    anyhow::anyhow!("Path {rel_path} not in history entry #{entry_id}")
                })?;
            let state = match side {
                SnapshotSide::Before => change.before.clone(),
                SnapshotSide::After => change.after.clone(),
            };
            (state, change.old_rel_path.clone())
        };

        if let Some(old_rel) = old_rel_path {
            let (from_rel, to_rel) = match side {
                SnapshotSide::Before => (rel_path, old_rel.as_str()),
                SnapshotSide::After => (old_rel.as_str(), rel_path),
            };
            return self.move_entry_back(entry_id, from_rel, to_rel);
        }

        let abs = safe_join_rel(&self.root, rel_path)?;
        // Describe the *current* file honestly: if it is oversized the bytes are
        // absent, and recording `Missing` would make a later revert of this
        // revert delete a file that exists.
        let cur_exists = abs.exists();
        let cur_meta = std::fs::symlink_metadata(&abs).ok();
        let cur_bytes = Self::capture_disk_bytes(&abs);
        let cur_dir = cur_meta.as_ref().is_some_and(|m| m.is_dir());
        let cur_state = if !cur_exists {
            SnapshotState::Missing
        } else if cur_dir {
            SnapshotState::Dir
        } else if cur_bytes.is_some() {
            // Blob state is derived from the bytes below when recording.
            SnapshotState::Missing
        } else if let Some(meta) = &cur_meta {
            SnapshotState::TooLarge { size: meta.len() }
        } else {
            SnapshotState::Missing
        };

        let next_bytes = match &target_state {
            SnapshotState::Blob { .. } => {
                let bytes = self
                    .read_blob_bytes(&target_state)
                    .ok_or_else(|| anyhow::anyhow!("Snapshot blob is missing or corrupted"))?;
                if let Some(parent) = abs.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                lazecode_fs::file::write_atomic(&abs, &bytes)?;
                Some(bytes)
            }
            SnapshotState::Dir => {
                std::fs::create_dir_all(&abs)?;
                None
            }
            SnapshotState::Missing => {
                if abs.exists() {
                    if let Err(err) = lazecode_fs::move_to_trash(&abs) {
                        log::warn!("trash failed during history revert, fallback remove: {err}");
                        if abs.is_dir() {
                            std::fs::remove_dir_all(&abs)?;
                        } else {
                            std::fs::remove_file(&abs)?;
                        }
                    }
                }
                None
            }
            SnapshotState::TooLarge { size } => {
                anyhow::bail!("Snapshot skipped content because file exceeded limit ({size} bytes)")
            }
        };

        let _ = self.record(
            HistoryActionKind::RevertHistory,
            format!("#{entry_id} -> {rel_path}"),
            vec![PendingHistoryChange {
                rel_path: rel_path.to_string(),
                old_rel_path: None,
                before_bytes: cur_bytes,
                before_state: Some(cur_state),
                after_bytes: next_bytes,
                after_state: Some(target_state),
            }],
        );
        Ok(RestoredPath {
            path: abs,
            moved_from: None,
        })
    }

    /// Move a path back (or forward) for a rename/move history entry, recording the
    /// inverse change so the revert is itself undoable.
    fn move_entry_back(
        &self,
        entry_id: u64,
        from_rel: &str,
        to_rel: &str,
    ) -> anyhow::Result<RestoredPath> {
        let from_abs = safe_join_rel(&self.root, from_rel)?;
        let to_abs = safe_join_rel(&self.root, to_rel)?;
        if !from_abs.exists() {
            anyhow::bail!(
                "Cannot restore; path does not exist: {}",
                from_abs.display()
            );
        }
        if to_abs.exists() {
            anyhow::bail!("Cannot restore; path already exists: {}", to_abs.display());
        }
        if let Some(parent) = to_abs.parent() {
            std::fs::create_dir_all(parent)?;
        }
        lazecode_fs::rename_no_overwrite(&from_abs, &to_abs).map_err(|err| match err {
            lazecode_fs::RenameError::TargetExists { .. } => {
                anyhow::anyhow!("Path already exists: {}", to_abs.display())
            }
            lazecode_fs::RenameError::Io(io) => anyhow::anyhow!(io),
        })?;

        let _ = self.record(
            HistoryActionKind::RevertHistory,
            format!("#{entry_id} -> {to_rel}"),
            vec![PendingHistoryChange {
                rel_path: to_rel.to_string(),
                old_rel_path: Some(from_rel.to_string()),
                before_bytes: None,
                before_state: Some(SnapshotState::Missing),
                after_bytes: None,
                after_state: Some(SnapshotState::Missing),
            }],
        );
        Ok(RestoredPath {
            path: to_abs,
            moved_from: Some(from_abs),
        })
    }

    fn store_blob(&self, bytes: &[u8]) -> anyhow::Result<SnapshotState> {
        if bytes.len() > MAX_HISTORY_FILE_BYTES {
            return Ok(SnapshotState::TooLarge {
                size: bytes.len() as u64,
            });
        }
        let sha256 = short_sha256_hex(bytes, 64);
        let is_binary = bytes.iter().take(8192).any(|&b| b == 0);
        let blob_path = self.blobs_dir().join(&sha256);
        if !blob_path.exists() {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(bytes)?;
            let compressed = encoder.finish()?;
            lazecode_fs::file::write_atomic(&blob_path, &compressed)?;
        }
        Ok(SnapshotState::Blob {
            sha256,
            size: bytes.len() as u64,
            is_binary,
        })
    }

    fn load_index_locked(&self) -> HistoryIndex {
        let Ok(text) = std::fs::read_to_string(self.index_path()) else {
            return HistoryIndex::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    fn save_index_locked(&self, index: &HistoryIndex) -> anyhow::Result<()> {
        let json = serde_json::to_vec(index)?;
        lazecode_fs::file::write_atomic(&self.index_path(), &json)?;
        Ok(())
    }

    /// Trim entries and compute the orphan blob files to delete. Deletion is
    /// deferred to the caller until the updated index is persisted.
    fn prune_locked(&self, index: &mut HistoryIndex, now_ms: u64) -> Vec<PathBuf> {
        let cutoff = now_ms.saturating_sub(MAX_HISTORY_AGE_MS);
        index.entries.retain(|e| e.timestamp_ms >= cutoff);
        if index.entries.len() > MAX_ENTRIES_PER_PROJECT {
            let excess = index.entries.len() - MAX_ENTRIES_PER_PROJECT;
            index.entries.drain(0..excess);
        }

        let mut stale = Vec::new();
        // Collect referenced blobs and drop unreferenced or over-budget blobs.
        let referenced = collect_referenced_blobs(&index.entries);
        let blobs_dir = self.blobs_dir();
        if let Ok(read) = std::fs::read_dir(&blobs_dir) {
            let mut live_blobs: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
            let mut total_bytes = 0u64;
            for entry in read.flatten() {
                let path = entry.path();
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                if !referenced.contains(name) {
                    stale.push(path);
                    continue;
                }
                if let Ok(meta) = entry.metadata() {
                    let len = meta.len();
                    total_bytes = total_bytes.saturating_add(len);
                    let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
                    live_blobs.push((path, len, mtime));
                }
            }
            if total_bytes > MAX_STORE_BLOB_BYTES {
                // Drop oldest entries until referenced blobs fit under budget.
                while total_bytes > MAX_STORE_BLOB_BYTES && index.entries.len() > 1 {
                    index.entries.remove(0);
                    let still_needed = collect_referenced_blobs(&index.entries);
                    let mut retained = Vec::with_capacity(live_blobs.len());
                    total_bytes = 0;
                    for (path, len, mtime) in live_blobs.drain(..) {
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or_default();
                        if !still_needed.contains(name) {
                            stale.push(path);
                        } else {
                            total_bytes = total_bytes.saturating_add(len);
                            retained.push((path, len, mtime));
                        }
                    }
                    live_blobs = retained;
                }
            }
        }
        stale
    }
}

fn collect_referenced_blobs(entries: &[LocalHistoryEntry]) -> HashSet<String> {
    let mut set = HashSet::new();
    for entry in entries {
        for change in &entry.changes {
            if let SnapshotState::Blob { sha256, .. } = &change.before {
                set.insert(sha256.clone());
            }
            if let SnapshotState::Blob { sha256, .. } = &change.after {
                set.insert(sha256.clone());
            }
        }
    }
    set
}

fn normalize_rel(rel: &str) -> String {
    rel.trim()
        .trim_start_matches("./")
        .trim_matches('/')
        .replace('\\', "/")
}

fn safe_join_rel(root: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    let clean = normalize_rel(rel);
    if clean.is_empty() {
        anyhow::bail!("empty relative path");
    }
    let mut out = root.to_path_buf();
    for part in clean.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            anyhow::bail!("invalid path component in {rel}");
        }
        out.push(part);
    }
    Ok(out)
}

fn short_sha256_hex(bytes: &[u8], hex_chars: usize) -> String {
    let mut ctx = DigestContext::new(&SHA256);
    ctx.update(bytes);
    let digest = ctx.finish();
    let mut out = String::with_capacity(hex_chars);
    for byte in digest.as_ref() {
        if out.len() >= hex_chars {
            break;
        }
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_deduplicates_blobs_follows_renames_and_reverts() {
        let base = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let store = LocalHistoryStore::open_at(base.path().to_path_buf(), proj.path());

        let old_file = proj.path().join("alpha.rs");
        std::fs::write(&old_file, "v1\n").unwrap();

        let id1 = store
            .record(
                HistoryActionKind::Save,
                "",
                vec![PendingHistoryChange::for_bytes(
                    "alpha.rs".into(),
                    None,
                    Some(b"v0\n".to_vec()),
                    Some(b"v1\n".to_vec()),
                )],
            )
            .unwrap()
            .expect("entry1");

        // No-op save (before == after) must not emit duplicate noise.
        assert_eq!(
            store
                .record(
                    HistoryActionKind::Save,
                    "",
                    vec![PendingHistoryChange::for_bytes(
                        "alpha.rs".into(),
                        None,
                        Some(b"v1\n".to_vec()),
                        Some(b"v1\n".to_vec()),
                    )],
                )
                .unwrap(),
            None
        );

        let new_file = proj.path().join("beta.rs");
        std::fs::rename(&old_file, &new_file).unwrap();
        let id2 = store
            .record(
                HistoryActionKind::Rename,
                "alpha.rs -> beta.rs",
                vec![PendingHistoryChange {
                    rel_path: "beta.rs".into(),
                    old_rel_path: Some("alpha.rs".into()),
                    before_bytes: None,
                    before_state: Some(SnapshotState::Missing),
                    after_bytes: None,
                    after_state: Some(SnapshotState::Missing),
                }],
            )
            .unwrap()
            .expect("entry2");
        assert!(id2 > id1);

        let id3 = store
            .record(
                HistoryActionKind::Save,
                "",
                vec![PendingHistoryChange::for_bytes(
                    "beta.rs".into(),
                    None,
                    Some(b"v1\n".to_vec()),
                    Some(b"v2\n".to_vec()),
                )],
            )
            .unwrap()
            .expect("entry3");
        assert!(id3 > id2);

        // Querying beta.rs follows rename back to alpha.rs history.
        let items = store.list_entries_for_path("beta.rs", false);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].0.kind, HistoryActionKind::Save);
        assert_eq!(items[1].0.kind, HistoryActionKind::Rename);
        assert_eq!(items[2].0.kind, HistoryActionKind::Save);
        assert_eq!(
            store.read_blob_text(&items[2].1.before).as_deref(),
            Some("v0\n")
        );

        // Revert id1's Before snapshot back to alpha.rs.
        let restored = store
            .restore_change(id1, "alpha.rs", SnapshotSide::Before)
            .unwrap();
        assert_eq!(restored.moved_from, None);
        assert_eq!(std::fs::read_to_string(&restored.path).unwrap(), "v0\n");
    }

    #[test]
    fn collect_tree_changes_captures_dirty_unsaved_override_and_skips_git() {
        let base = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let folder = proj.path().join("pkg");
        std::fs::create_dir_all(folder.join(".git")).unwrap();
        std::fs::write(folder.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let file = folder.join("mod.rs");
        std::fs::write(&file, "on disk\n").unwrap();

        let store = LocalHistoryStore::open_at(base.path().to_path_buf(), proj.path());
        let mut dirty = HashMap::new();
        dirty.insert(canonical(&file), b"unsaved memory\n".to_vec());

        let pending = store.collect_tree_changes(&folder, true, &dirty);
        let id = store
            .record(HistoryActionKind::Delete, "pkg", pending)
            .unwrap()
            .expect("recorded");
        let list = store.list_entries_for_path("pkg", true);
        assert_eq!(list.len(), 2); // pkg dir + pkg/mod.rs (.git skipped)
        let mod_rec = list
            .iter()
            .find(|(_, c)| c.rel_path == "pkg/mod.rs")
            .expect("mod.rs record");
        assert_eq!(
            store.read_blob_text(&mod_rec.1.before).as_deref(),
            Some("unsaved memory\n")
        );

        std::fs::remove_dir_all(&folder).unwrap();
        store
            .restore_change(id, "pkg/mod.rs", SnapshotSide::Before)
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "unsaved memory\n");
    }

    #[test]
    fn rename_entry_revert_moves_the_path_back_instead_of_rewriting_bytes() {
        let base = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let store = LocalHistoryStore::open_at(base.path().to_path_buf(), proj.path());
        // The store canonicalizes its root; derive expectations from it.
        let old = store.project_root().join("old.txt");
        let new = store.project_root().join("new.txt");
        std::fs::create_dir_all(store.project_root()).unwrap();
        std::fs::write(&old, "content\n").unwrap();
        std::fs::rename(&old, &new).unwrap();
        let id = store
            .record(
                HistoryActionKind::Rename,
                "old.txt -> new.txt",
                vec![PendingHistoryChange {
                    rel_path: "new.txt".to_string(),
                    old_rel_path: Some("old.txt".to_string()),
                    before_bytes: None,
                    before_state: Some(SnapshotState::Missing),
                    after_bytes: Some(b"content\n".to_vec()),
                    after_state: None,
                }],
            )
            .unwrap()
            .expect("rename recorded");

        // Before -> the file is back at the old name, the new one is gone.
        let restored = store
            .restore_change(id, "new.txt", SnapshotSide::Before)
            .unwrap();
        assert_eq!(restored.path, old);
        assert_eq!(restored.moved_from.as_deref(), Some(new.as_path()));
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "content\n");
        assert!(!new.exists());

        // After -> forward again, so the revert is itself reversible.
        let again = store
            .restore_change(id, "new.txt", SnapshotSide::After)
            .unwrap();
        assert_eq!(again.path, new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "content\n");
        assert!(!old.exists());
    }

    #[test]
    fn record_drops_changes_whose_rel_path_is_outside_the_store_root() {
        let base = tempfile::tempdir().unwrap();
        let proj = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let abs = outside.path().join("elsewhere.txt");
        std::fs::write(&abs, "x\n").unwrap();

        let store = LocalHistoryStore::open_at(base.path().to_path_buf(), proj.path());
        // Paths outside the store root have no addressable key.
        assert_eq!(store.rel_path(&abs), "");

        let recorded = store
            .record(
                HistoryActionKind::Save,
                "elsewhere.txt",
                vec![PendingHistoryChange {
                    rel_path: store.rel_path(&abs),
                    old_rel_path: None,
                    before_bytes: Some(b"old\n".to_vec()),
                    after_bytes: Some(b"new\n".to_vec()),
                    before_state: None,
                    after_state: None,
                }],
            )
            .unwrap();
        assert_eq!(recorded, None, "unaddressable change must not be persisted");
        assert!(store.list_entries_for_project().is_empty());
    }
}
