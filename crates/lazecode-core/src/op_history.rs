//! Workspace-level Undo/Redo operation stack and closed-tab history.
//!
//! Mirrors PyCharm's workspace `UndoManager`: non-text filesystem actions
//! (create, rename, move, copy, trash-delete) and cross-file composite edits
//! (`ReplaceInFiles`, LSP `ApplyWorkspaceEdit`) push reversible entries onto a
//! per-project stack, paired with [`crate::local_history::LocalHistoryStore`].

use std::path::PathBuf;

use crate::local_history::now_epoch_ms;

/// Maximum entries retained on a project's workspace undo/redo stack.
pub const MAX_WORKSPACE_UNDO_ENTRIES: usize = 100;
/// Maximum closed-tab records remembered per project (`⌘⇧T`).
pub const MAX_CLOSED_TABS: usize = 32;
/// Inline byte budget per deleted-tree snapshot held in RAM for instant undo;
/// larger payloads fall back to [`crate::local_history::LocalHistoryStore`].
pub const MAX_INLINE_DELETE_BYTES: usize = 4 * 1024 * 1024;

/// Closed editor tab metadata so `Reopen Closed Tab` restores path & caret.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedTabRecord {
    pub worktree: PathBuf,
    pub path: PathBuf,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub scroll_line: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathMove {
    pub from: PathBuf,
    pub to: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopiedSnapshot {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedEntrySnapshot {
    pub abs_path: PathBuf,
    pub rel_path: String,
    pub is_dir: bool,
    /// For a symlink, the raw link target captured with `read_link`; undo
    /// recreates the link instead of materialising a regular file.
    pub link_target: Option<PathBuf>,
    pub bytes: Option<Vec<u8>>,
    pub was_open_tab: bool,
    pub cursor_line: usize,
    pub cursor_col: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedSnapshot {
    pub abs_path: PathBuf,
    pub is_dir: bool,
    pub entries: Vec<DeletedEntrySnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultiFileEditSnapshot {
    pub path: PathBuf,
    pub before_text: String,
    pub after_text: String,
    pub wrote_disk: bool,
    pub encoding: Option<&'static encoding_rs::Encoding>,
    pub eol: lazecode_fs::Eol,
    pub had_bom: bool,
}

/// Reversible workspace or multi-file operation recorded onto the undo stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceActionKind {
    CreatePath {
        path: PathBuf,
        is_dir: bool,
        /// Filled on Undo if the created file/dir was subsequently written to,
        /// so Redo does not lose newly added contents.
        captured_files: Vec<DeletedEntrySnapshot>,
    },
    RenamePath {
        old_path: PathBuf,
        new_path: PathBuf,
    },
    MovePaths {
        moves: Vec<PathMove>,
    },
    CopyPaths {
        copies: Vec<CopiedSnapshot>,
    },
    DeletePaths {
        items: Vec<DeletedSnapshot>,
    },
    MultiFileEdit {
        label: String,
        files: Vec<MultiFileEditSnapshot>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceOperationEntry {
    pub id: u64,
    pub timestamp_ms: u64,
    pub root: PathBuf,
    pub local_history_id: Option<u64>,
    pub action: WorkspaceActionKind,
}

impl WorkspaceOperationEntry {
    /// Human-readable description for confirmations, toasts, and history list.
    pub fn summary(&self, zh: bool) -> String {
        match &self.action {
            WorkspaceActionKind::CreatePath { path, is_dir, .. } => {
                let name = display_name(path);
                if *is_dir {
                    if zh {
                        format!("新建目录 {name}")
                    } else {
                        format!("Create Folder {name}")
                    }
                } else if zh {
                    format!("新建文件 {name}")
                } else {
                    format!("Create File {name}")
                }
            }
            WorkspaceActionKind::RenamePath { old_path, new_path } => {
                let old_name = display_name(old_path);
                let new_name = display_name(new_path);
                if zh {
                    format!("重命名 {old_name} → {new_name}")
                } else {
                    format!("Rename {old_name} → {new_name}")
                }
            }
            WorkspaceActionKind::MovePaths { moves } => {
                if moves.len() == 1 {
                    let name = display_name(&moves[0].from);
                    if zh {
                        format!("移动 {name}")
                    } else {
                        format!("Move {name}")
                    }
                } else if zh {
                    format!("移动 {} 项", moves.len())
                } else {
                    format!("Move {} items", moves.len())
                }
            }
            WorkspaceActionKind::CopyPaths { copies } => {
                if copies.len() == 1 {
                    let name = display_name(&copies[0].dest);
                    if zh {
                        format!("复制为 {name}")
                    } else {
                        format!("Copy {name}")
                    }
                } else if zh {
                    format!("复制 {} 项", copies.len())
                } else {
                    format!("Copy {} items", copies.len())
                }
            }
            WorkspaceActionKind::DeletePaths { items } => {
                if items.len() == 1 {
                    let name = display_name(&items[0].abs_path);
                    if zh {
                        format!("删除 {name}")
                    } else {
                        format!("Delete {name}")
                    }
                } else if zh {
                    format!("删除 {} 项", items.len())
                } else {
                    format!("Delete {} items", items.len())
                }
            }
            WorkspaceActionKind::MultiFileEdit { label, files } => {
                if !label.is_empty() {
                    label.clone()
                } else if zh {
                    format!("多文件编辑 ({} 个文件)", files.len())
                } else {
                    format!("Multi-file Edit ({} files)", files.len())
                }
            }
        }
    }
}

/// Per-project workspace Undo/Redo operation stack.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceOperationHistory {
    next_id: u64,
    pub undo: Vec<WorkspaceOperationEntry>,
    pub redo: Vec<WorkspaceOperationEntry>,
}

impl WorkspaceOperationHistory {
    pub fn push(
        &mut self,
        root: PathBuf,
        local_history_id: Option<u64>,
        action: WorkspaceActionKind,
    ) -> u64 {
        self.next_id = self.next_id.saturating_add(1).max(1);
        let id = self.next_id;
        self.redo.clear();
        self.undo.push(WorkspaceOperationEntry {
            id,
            timestamp_ms: now_epoch_ms(),
            root,
            local_history_id,
            action,
        });
        if self.undo.len() > MAX_WORKSPACE_UNDO_ENTRIES {
            let excess = self.undo.len() - MAX_WORKSPACE_UNDO_ENTRIES;
            self.undo.drain(0..excess);
        }
        id
    }

    pub fn peek_undo(&self) -> Option<&WorkspaceOperationEntry> {
        self.undo.last()
    }

    pub fn peek_redo(&self) -> Option<&WorkspaceOperationEntry> {
        self.redo.last()
    }

    pub fn pop_undo(&mut self) -> Option<WorkspaceOperationEntry> {
        self.undo.pop()
    }

    pub fn push_redo(&mut self, entry: WorkspaceOperationEntry) {
        self.redo.push(entry);
        if self.redo.len() > MAX_WORKSPACE_UNDO_ENTRIES {
            let excess = self.redo.len() - MAX_WORKSPACE_UNDO_ENTRIES;
            self.redo.drain(0..excess);
        }
    }

    pub fn pop_redo(&mut self) -> Option<WorkspaceOperationEntry> {
        self.redo.pop()
    }

    pub fn push_undo_restored(&mut self, entry: WorkspaceOperationEntry) {
        self.undo.push(entry);
        if self.undo.len() > MAX_WORKSPACE_UNDO_ENTRIES {
            let excess = self.undo.len() - MAX_WORKSPACE_UNDO_ENTRIES;
            self.undo.drain(0..excess);
        }
    }
}

fn display_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}
