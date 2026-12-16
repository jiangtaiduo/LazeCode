//! Find/search/palette/LSP UI state and the palette command model.

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use lazecode_fs::SearchHit;
use lazecode_text::Cursor;

use crate::icons::Icon;

#[derive(Default)]
pub struct FindState {
    pub open: bool,
    pub last_revision: u64,
    pub last_signature: String,
    pub query: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub regex: bool,
    pub whole_word: bool,
    pub replace_expanded: bool,
    pub matches: Vec<(Cursor, Cursor)>,
    pub index: usize,
    pub focus_requested: bool,
    pub opened_frame: u64,
}

#[derive(Default)]
pub struct SearchState {
    pub open: bool,
    pub query: String,
    pub replacement: String,
    pub replace_mode: bool,
    pub file_mask: String,
    pub case_sensitive: bool,
    pub regex: bool,
    pub whole_word: bool,
    pub results: Vec<SearchHit>,
    pub selected: usize,
    pub searched: bool,
    pub focus_requested: bool,
    pub request_id: u64,
    pub opened_frame: u64,
    /// When the query/flags last changed; drives the short debounce before
    /// the async filesystem search starts.
    pub dirty_since: Option<f64>,
    /// Query+flags signature represented by the current results.
    pub signature: String,
    pub searching: bool,
    /// Files whose match rows are collapsed in the result tree.
    pub collapsed: HashSet<PathBuf>,
}

#[derive(Default)]
pub struct PaletteState {
    pub query: String,
    pub selected: usize,
    pub focus_requested: bool,
    pub opened_frame: u64,
    /// Query represented by `selected`; a new query starts at the first row.
    pub last_query: String,
    /// Last built item list. Sharing via `Rc` lets the draw loop keep using it
    /// after `execute` mutably borrows the runtime.
    pub cache: Option<PaletteBuildCache>,
    /// Flat file list for repositories whose explorer tree was truncated.
    pub file_index: Option<PaletteFileIndex>,
}

/// Background flat index for palette fuzzy search when the explorer's bounded
/// tree (20k entries) cannot represent the repository.
pub struct PaletteFileIndex {
    pub root: PathBuf,
    pub generation: u64,
    pub paths: Option<Rc<Vec<PathBuf>>>,
    pub rx: Option<Receiver<Vec<PathBuf>>>,
    pub refresh_at: Instant,
}

/// Cached palette rows plus the model/query fingerprint they were built for.
pub struct PaletteBuildCache {
    pub key: String,
    pub items: Rc<Vec<PaletteItem>>,
}

#[derive(Default)]
pub struct LspHoverState {
    pub tab_id: u64,
    pub line: usize,
    pub col: usize,
    pub pointer: egui::Pos2,
    /// When the pointer settled on this character.
    pub since: Option<Instant>,
    pub request: Option<i64>,
    pub requested_at: Option<Instant>,
    pub result: Option<lazecode_core::lsp::Hover>,
}

#[derive(Default)]
pub struct LspCompletionState {
    pub tab_id: u64,
    pub request: Option<i64>,
    pub requested_at: Option<Instant>,
    pub items: Vec<lazecode_core::lsp::CompletionItem>,
    pub selected: usize,
    /// Start of the word prefix that `insert_text` replaces.
    pub prefix_start: Cursor,
    /// Cursor and revision when the request was sent; a response that arrives
    /// after the user moved or typed is stale and must not be inserted.
    pub request_cursor: Cursor,
    pub revision: u64,
    /// Caret screen position, refreshed by the editor while the popup is open.
    pub anchor: egui::Pos2,
}

#[derive(Default)]
pub struct LspSymbolState {
    pub tab_id: u64,
    pub request: Option<i64>,
    pub requested_at: Option<Instant>,
    pub items: Vec<lazecode_core::lsp::DocumentSymbol>,
    pub selected: usize,
}

/// Cross-frame state for the optional language-server features. Requests are
/// ids into `AppModel::lsp`; completed responses are polled here each frame.
#[derive(Default)]
pub struct LspUiState {
    pub hover: Option<LspHoverState>,
    pub completion: Option<LspCompletionState>,
    pub symbols: Option<LspSymbolState>,
    /// Set by the editor after a completion trigger character.
    pub completion_due: Option<(u64, Instant)>,
    /// Set by Cmd+Click / F12; sent after the current input batch.
    pub goto_request: Option<(u64, Cursor)>,
    /// Set by Option+Cmd+L.
    pub format_request: Option<u64>,
    /// Set by Cmd+Shift+O.
    pub symbols_request: Option<u64>,
    pub goto_pending: Option<i64>,
    /// `(tab id, request id, document revision the request was built from)`.
    pub format_pending: Option<(u64, i64, u64)>,
    pub rename_pending: Option<i64>,
}

pub struct PaletteItem {
    pub icon: Icon,
    pub title: String,
    pub subtitle: String,
    pub shortcut: Option<String>,
    pub action: PaletteAction,
}

#[derive(Clone, Debug)]
pub enum PaletteAction {
    OpenFile(std::path::PathBuf),
    /// Open a file and place the caret at a 1-based line/column.
    OpenFileAt {
        path: std::path::PathBuf,
        line: usize,
        col: Option<usize>,
    },
    ToggleSidebar,
    ToggleConsole,
    ToggleBottomPanel,
    OpenSettings,
    CheckUpdates,
    ToggleTheme,
    ToggleZenMode,
    SetScheme(lazecode_core::UiScheme),
    OpenProject,
    NewTerminal,
    SaveFile,
    CloseTab,
    OpenGitLog,
    RefreshGit,
    OpenSearch,
    OpenPush,
    OpenPull,
    OpenRemotes,
    FetchAll,
    StashChanges,
    ShelvedChanges,
    About,
    SwitchProject(usize),
    SwitchWorktree {
        project: usize,
        name: String,
    },
    CloneRepo,
    StashManager,
    ShelfManager,
    GitTools,
    CompareBranches,
    GoToLine,
    FormatDocument,
    FormatJson,
    MinifyJson,
    GoToSymbol,
    RenameSymbol,
    GoToDefinition,
    LocalHistory,
    OperationHistory,
    WorkspaceUndo,
    WorkspaceRedo,
    ReopenClosedTab,
    Quit,
}
