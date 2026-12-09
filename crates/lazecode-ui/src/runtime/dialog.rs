//! Dialog state: every modal variant, its payload and the Git-tools tab.

use super::menu::{GitToolsTab, RebaseTodoRow};
use super::terminal::TerminalCloseAction;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryDialogTab {
    #[default]
    Timeline,
    OperationStack,
}

pub struct LocalHistoryDialogState {
    pub root: std::path::PathBuf,
    pub scope_rel: String,
    pub include_children: bool,
    pub tab: HistoryDialogTab,
    pub compare_with_current: bool,
    pub filter: String,
    pub entries: Vec<(
        lazecode_core::LocalHistoryEntry,
        lazecode_core::FileChangeRecord,
    )>,
    pub selected: usize,
    pub loaded: bool,
    /// Memoized result of `resolve_diff_texts` for the selected row: blob inflate
    /// plus a full diff must not run on every repaint.
    pub diff_cache: Option<DiffCache>,
}

/// Key and payload for the memoized timeline preview.
pub struct DiffCache {
    pub key: (u64, String, bool),
    pub left: String,
    pub right: String,
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PushFocusPane {
    #[default]
    Commits,
    Files,
}

pub enum PushAsyncEvent {
    Files {
        key: String,
        result: Result<Vec<lazecode_git::CompareFile>, String>,
    },
    Preview {
        key: String,
        path: String,
        result: Result<lazecode_git::FileDiff, String>,
    },
}

pub struct PushDialogUi {
    pub target_branch: String,
    pub editing_target: bool,
    pub target_draft: String,
    pub tags_mode: lazecode_core::PushTagsMode,
    pub remote_menu_open: bool,
    pub tags_menu_open: bool,
    pub push_menu_open: bool,
    pub help_open: bool,
    pub split_ratio: f32,
    pub details_ratio: f32,
    pub header_selected: bool,
    pub selected_commits: Vec<String>,
    pub anchor_commit: Option<String>,
    pub selected_file: Option<String>,
    pub collapsed_dirs: std::collections::HashSet<String>,
    pub show_details: bool,
    pub show_preview: bool,
    pub focus_pane: PushFocusPane,
    pub files_cache: std::collections::HashMap<String, Vec<lazecode_git::CompareFile>>,
    pub files_error: Option<String>,
    pub preview_cache: std::collections::HashMap<(String, String), lazecode_git::FileDiff>,
    pub preview_error: Option<String>,
    pub in_flight: std::collections::HashSet<String>,
    pub tx: Option<std::sync::mpsc::Sender<PushAsyncEvent>>,
    pub rx: Option<std::sync::mpsc::Receiver<PushAsyncEvent>>,
}

impl PushDialogUi {
    pub fn with_target(target_branch: String) -> Self {
        Self {
            target_branch,
            ..Default::default()
        }
    }
}

impl Default for PushDialogUi {
    fn default() -> Self {
        Self {
            target_branch: String::new(),
            editing_target: false,
            target_draft: String::new(),
            tags_mode: lazecode_core::PushTagsMode::All,
            remote_menu_open: false,
            tags_menu_open: false,
            push_menu_open: false,
            help_open: false,
            split_ratio: 0.48,
            details_ratio: 0.32,
            header_selected: true,
            selected_commits: Vec::new(),
            anchor_commit: None,
            selected_file: None,
            collapsed_dirs: std::collections::HashSet::new(),
            show_details: true,
            show_preview: false,
            focus_pane: PushFocusPane::Commits,
            files_cache: std::collections::HashMap::new(),
            files_error: None,
            preview_cache: std::collections::HashMap::new(),
            preview_error: None,
            in_flight: std::collections::HashSet::new(),
            tx: None,
            rx: None,
        }
    }
}

/// Flattened visible row in the `Unversioned Files` browse modal.
#[derive(Clone, Debug)]
pub struct UnversionedRow {
    pub key: String,
    pub label: String,
    pub depth: usize,
    pub is_dir: bool,
    pub count: usize,
    pub dir_hint: String,
}

/// Cached state for the PyCharm-style `Unversioned Files` browse dialog so
/// tens of thousands of untracked entries stay responsive at 60 FPS.
pub struct UnversionedDialogUi {
    pub tree_view: bool,
    pub view_menu_open: bool,
    pub collapsed_dirs: std::collections::HashSet<String>,
    pub selected_keys: std::collections::HashSet<String>,
    pub anchor_key: Option<String>,
    pub pending_delete: Option<Vec<String>>,
    pub context_menu: Option<egui::Pos2>,
    pub(crate) cached_fingerprint: u64,
    pub(crate) untracked_paths: Vec<String>,
    pub(crate) roots: Vec<crate::sidebar::CompressedDir>,
    pub(crate) all_dir_keys: Vec<String>,
    pub(crate) rows_dirty: bool,
    pub(crate) rows: Vec<UnversionedRow>,
}

impl Default for UnversionedDialogUi {
    fn default() -> Self {
        Self {
            tree_view: true,
            view_menu_open: false,
            collapsed_dirs: std::collections::HashSet::new(),
            selected_keys: std::collections::HashSet::new(),
            anchor_key: None,
            pending_delete: None,
            context_menu: None,
            cached_fingerprint: 0,
            untracked_paths: Vec::new(),
            roots: Vec::new(),
            all_dir_keys: Vec::new(),
            rows_dirty: true,
            rows: Vec::new(),
        }
    }
}

pub enum DialogState {
    None,
    NewBranch {
        value: String,
        start_point: Option<String>,
        checkout: bool,
        error: Option<String>,
    },
    DeleteBranch {
        name: String,
        force: bool,
        remote: bool,
        error: Option<String>,
    },
    ConfirmDeleteBranches {
        names: Vec<String>,
        force: bool,
    },
    RenameBranch {
        from: String,
        value: String,
        error: Option<String>,
    },
    Push {
        remote: String,
        branch: String,
        set_upstream: bool,
        force: bool,
        push_tags: bool,
        remotes: Vec<lazecode_git::RemoteInfo>,
        pending: Vec<lazecode_git::CommitInfo>,
        status: Option<String>,
        ui: Box<PushDialogUi>,
    },
    Pull {
        mode: lazecode_git::PullMode,
        status: Option<String>,
    },
    Remotes {
        remotes: Vec<lazecode_git::RemoteInfo>,
        new_name: String,
        new_url: String,
        editing: Option<String>,
        error: Option<String>,
    },
    Reset {
        hash: String,
        mode: lazecode_git::ResetMode,
    },
    NewTag {
        commit: String,
        value: String,
        message: String,
        error: Option<String>,
    },
    NewWorktree {
        name: String,
        branch: String,
        create_new: bool,
        location: String,
        error: Option<String>,
    },
    CheckoutRevision {
        value: String,
        error: Option<String>,
    },
    RemoveWorktree {
        name: String,
        worktree_path: std::path::PathBuf,
        dirty: bool,
        changes: usize,
    },
    CloseDirtyTab {
        tab_id: u64,
        name: String,
    },
    /// A terminal tab/pane/project still has commands running; confirm before
    /// killing them.
    ConfirmTerminalClose {
        action: TerminalCloseAction,
        commands: Vec<String>,
    },
    NewFile {
        dir: std::path::PathBuf,
        value: String,
        error: Option<String>,
    },
    NewDirectory {
        dir: std::path::PathBuf,
        value: String,
        error: Option<String>,
    },
    RenamePath {
        old_path: std::path::PathBuf,
        value: String,
        error: Option<String>,
    },
    DeletePath {
        path: std::path::PathBuf,
        is_dir: bool,
    },
    /// 未跟踪文件批量 Delete…：全部移入系统废纸篓（对齐稳定版
    /// trashUnversionedConfirm；单文件走 DeletePath 复用同一确认）。
    ConfirmDeleteUntracked {
        paths: Vec<std::path::PathBuf>,
    },
    /// 删除架藏前确认（稳定版删除架藏/架藏文件都有确认；此前直接删）。
    ConfirmDeleteShelf {
        name: String,
        /// true = 「最近删除」中的彻底删除（不可恢复）。
        purge: bool,
        /// true when opened from ShelfManager so confirming returns there.
        from_manager: bool,
    },
    /// 丢弃单个或全部 Git Stash 前确认。
    ConfirmDropStash {
        /// `Some(stash)` = 丢弃指定贮藏；`None` = 清空全部贮藏。
        stash: Option<String>,
    },
    ConflictResolve {
        path: String,
        ours: String,
        theirs: String,
        worktree: String,
    },
    FileHistory {
        path: String,
        entries: Vec<lazecode_git::HistoryEntry>,
        selected: usize,
        /// 首帧已加载过（空列表≠未加载，避免每帧重复起 git 子进程）。
        loaded: bool,
    },
    GitTools {
        tab: GitToolsTab,
        submodules: Vec<lazecode_git::SubmoduleEntry>,
        lfs_status: Option<lazecode_git::LfsStatus>,
        /// 两个页签各加载一次（空子模块列表≠未加载，避免每帧 spawn git）。
        loaded: (bool, bool),
    },
    CloneRepo {
        url: String,
        dest: String,
        error: Option<String>,
    },
    InteractiveRebase {
        onto: String,
        todos: Vec<RebaseTodoRow>,
    },
    Squash {
        commits: Vec<String>,
        value: String,
        error: Option<String>,
    },
    /// 架藏保存：`paths` 为勾选/选中的文件（空=全部已跟踪变更）。
    NewShelf {
        value: String,
        error: Option<String>,
        paths: Vec<String>,
    },
    /// 重命名架藏。
    RenameShelf {
        from: String,
        value: String,
        error: Option<String>,
    },
    GoToLine {
        value: String,
        error: Option<String>,
    },
    RenameTerminal {
        terminal_id: u64,
        value: String,
        error: Option<String>,
    },
    /// LSP `textDocument/rename` (F2). `path`/`line`/`col` pin the symbol;
    /// `value` is the new name.
    RenameSymbol {
        tab_id: u64,
        path: String,
        line: usize,
        col: usize,
        value: String,
        error: Option<String>,
    },
    NewChangelist {
        value: String,
        error: Option<String>,
    },
    /// Stash 按钮（对齐稳定版 StashDialog）：说明 + 是否含未跟踪文件。
    StashCreate {
        message: String,
        include_untracked: bool,
        error: Option<String>,
    },
    /// Unstash… 对话框：当前分支、可选新分支、弹出 / 恢复索引。
    Unstash {
        stash: String,
        /// 贮藏说明（对话框标题）。
        message: String,
        /// 当前分支（只读行）。
        branch: String,
        as_new_branch: String,
        pop: bool,
        reinstate_index: bool,
        error: Option<String>,
    },
    StashManager {
        stashes: Vec<lazecode_git::StashEntry>,
        selected: usize,
        /// 列表加载失败原因（原先静默置空，用户无从感知）。
        error: Option<String>,
        /// 首帧已加载过（空列表≠未加载，避免每帧重复 spawn git）。
        loaded: bool,
    },
    /// Discard（Rollback）前的统一确认弹窗。
    ConfirmDiscard {
        paths: Vec<String>,
    },
    /// 删除变更列表确认：移入默认列表 or 回滚（丢弃）其文件更改。
    DeleteChangelist {
        name: String,
        count: usize,
        rollback: bool,
    },
    /// Unshelve（对齐稳定版）：逐文件勾选 + 目标 changelist（现有列表或
    /// 新建）。`files` 为 (path, selected)。
    Unshelve {
        name: String,
        files: Vec<(String, bool)>,
        target: Option<String>,
        new_name: String,
        error: Option<String>,
    },
    /// 右键「Commit File(s)...」：为显式路径集输入提交信息。
    CommitFiles {
        paths: Vec<String>,
        value: String,
        error: Option<String>,
    },
    /// 「Get from Revision」：输入 revision，把单个路径恢复为该版本。
    GetFileFromRevision {
        path: String,
        revision: String,
        error: Option<String>,
    },
    /// 把选中的本地更改提取成一个独立提交（其余更改保持未提交）。
    ExtractChanges {
        paths: Vec<String>,
        value: String,
        error: Option<String>,
    },
    /// 把选中的本地更改拣选到另一个分支的工作区。
    CherryPickChanges {
        paths: Vec<String>,
        target: String,
        error: Option<String>,
    },
    ShelfManager {
        shelves: Vec<lazecode_git::ShelfEntry>,
        selected: usize,
        /// 列表加载失败原因（原先静默置空，用户无从感知）。
        error: Option<String>,
        /// 首帧已加载过（空列表≠未加载，避免每帧重复 spawn git）。
        loaded: bool,
    },
    /// PyCharm-style modal browser for large unversioned file sets (`browse`).
    UnversionedFiles {
        ui: Box<UnversionedDialogUi>,
    },
    /// Confirmation before undoing or redoing a filesystem / multi-file workspace
    /// operation (`⌘Z` / `⌘⇧Z` outside text surfaces, PyCharm-style).
    ConfirmWorkspaceUndo {
        is_redo: bool,
        summary: String,
    },
    /// PyCharm-style Local History & Workspace Operation Stack browser.
    LocalHistory(Box<LocalHistoryDialogState>),
    Quit {
        commands: Vec<String>,
        /// Set when quitting is the last step of applying an update; the
        /// confirmation handler relaunches the installed build instead of
        /// only exiting.
        restart_update: bool,
    },
}
