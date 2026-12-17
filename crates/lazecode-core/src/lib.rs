//! Application model for LazeCode: projects, open tabs, terminals, settings
//! and Git snapshots. This crate contains no UI and no winit/egui types.

pub mod commands;
pub mod gitref;
pub mod local_history;
pub mod lsp;
pub mod model;
pub mod op_history;
pub mod settings;
pub mod updater;

pub use commands::{Command, PushTagsMode};
pub use gitref::{FlatRefRow, RefTreeEntry, RefTreeNode};
pub use local_history::{
    FileChangeRecord, HistoryActionKind, LocalHistoryEntry, LocalHistoryStore, RestoredPath,
    SnapshotSide, SnapshotState,
};
pub use lsp::{
    language_id_for_path, Diagnostic, DiagnosticSeverity, DocumentSymbol, LspManager, LspPosition,
    LspRange, ServerKey, WorkspaceEdit,
};
pub use model::{
    aggregate_commit_files, capture_deleted_entries, is_json_path, is_revision_snapshot_path,
    is_snapshot_ignored, revision_snapshot_dir, selected_commit_range, AppModel,
    CommitRangeDetails, CompareBranchesSideView, CompareBranchesState, CompareDateFilter,
    CompareDetail, CompareSession, DatePreset, DiffSource, DiffTab, DiffViewMode, DiskState,
    FileTab, GitSubtab, ImageTab, LogQuery, MarkdownViewMode, PaneSplit, PanelTab, ProjectState,
    SidebarView, Tab, TabKind, TerminalPane, TerminalPlacement, TerminalTab, Toast, ToastKind,
    UiState, WorktreeState, MAX_PANES_PER_TAB, TOAST_LIFETIME,
};
pub use op_history::{
    ClosedTabRecord, CopiedSnapshot, DeletedEntrySnapshot, DeletedSnapshot, MultiFileEditSnapshot,
    PathMove, WorkspaceActionKind, WorkspaceOperationEntry, WorkspaceOperationHistory,
};
pub use settings::{Language, Settings, ThemeMode, ThemeSkin, UiScheme, WorkspaceFile};
