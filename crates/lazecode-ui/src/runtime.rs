//! UI runtime state: per-frame view state, menu/dialog/search/terminal state
//! and the `UiRuntime` implementation.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use lazecode_core::{AppModel, ProjectState};
use lazecode_terminal::{probe_busy_many, BusyTarget, Snapshot};

use crate::update_ui::UpdateState;

mod branch;
mod dialog;
mod log;
mod menu;
mod search;
mod terminal;

pub use branch::*;
pub use dialog::*;
pub use log::*;
pub use menu::*;
pub use search::*;
pub use terminal::*;

/// Derived Git-panel views reused across frames while their inputs are unchanged.
pub(crate) struct RefListCache {
    pub(crate) key: String,
    pub(crate) local: Vec<lazecode_git::BranchInfo>,
    pub(crate) remote: Vec<lazecode_git::BranchInfo>,
    pub(crate) tags: Vec<String>,
    pub(crate) local_flat: Vec<lazecode_core::gitref::FlatRefRow>,
    pub(crate) remote_flat: Vec<lazecode_core::gitref::FlatRefRow>,
}

/// Derived commit-file tree/rows reused while the commit or expansion set is unchanged.
pub(crate) struct CommitFileCache {
    pub(crate) key: String,
    pub(crate) tree: lazecode_git::CommitFileTreeNode,
    pub(crate) flat: Vec<lazecode_git::FlatFileRow>,
}

pub(crate) type ChangelistsCacheEntry = (
    PathBuf,
    PathBuf,
    Option<std::time::SystemTime>,
    std::sync::Arc<lazecode_git::Changelists>,
);
pub(crate) type DiffRowCacheEntry = (
    (u64, String, usize, usize, usize, u64),
    std::sync::Arc<(Vec<crate::diff_view::DiffRow>, usize)>,
);
pub(crate) type CompareDagCacheEntry = ((usize, String, String), lazecode_git::DagLayout);
use terminal::{PendingCloseProbe, PendingQuitProbe};

#[derive(Clone, Copy, Debug)]
pub(crate) struct TabDragState {
    pub(crate) tab_id: u64,
    pub(crate) start_pos: egui::Pos2,
    pub(crate) active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveListRegion {
    FilesTree,
    ChangesList,
    StashList,
    ShelfList,
    CompareDrawer,
    GitBranchesTree,
    GitLogCommits,
    GitCommitDetails,
    CompareBranchesPane(u8),
    CompareBranchesDetails(u8),
    Editor,
    Terminal,
}

/// Overlay state remembered after the previous frame's shortcut pass. Escape
/// is often consumed while an overlay is drawn (search, menus, dialogs);
/// comparing this snapshot keeps the shared handler from closing two layers
/// on one key press.
#[derive(Clone, Copy, Default)]
pub(crate) struct OverlaySnapshot {
    initialized: bool,
    palette: bool,
    update: bool,
    dialog: bool,
    menu: bool,
    agent_menu: bool,
    settings: bool,
    about: bool,
    search: bool,
    find: bool,
}

impl OverlaySnapshot {
    pub(crate) fn capture(model: &AppModel, rt: &UiRuntime) -> Self {
        Self {
            initialized: true,
            palette: model.ui.command_palette_open,
            update: rt.update_open,
            dialog: !matches!(rt.dialog, DialogState::None),
            menu: rt.menu.is_some() || rt.tree_submenu.is_some() || rt.branch_submenu.is_some(),
            agent_menu: rt.agent_menu.is_some(),
            settings: rt.settings_open,
            about: rt.about_open,
            search: rt.search.open,
            find: rt.find.open,
        }
    }

    /// True when an overlay that was open at the last shortcut pass has since
    /// closed itself (typically by handling Escape while being drawn).
    pub(crate) fn closed_since(&self, model: &AppModel, rt: &UiRuntime) -> bool {
        let previous = if self.initialized {
            *self
        } else {
            return false;
        };
        (previous.palette && !model.ui.command_palette_open)
            || (previous.update && !rt.update_open)
            || (previous.dialog && matches!(rt.dialog, DialogState::None))
            || (previous.menu
                && rt.menu.is_none()
                && rt.tree_submenu.is_none()
                && rt.branch_submenu.is_none())
            || (previous.agent_menu && rt.agent_menu.is_none())
            || (previous.settings && !rt.settings_open)
            || (previous.about && !rt.about_open)
            || (previous.search && !rt.search.open)
            || (previous.find && !rt.find.open)
    }

    /// Menus, dialogs, the palette and the updater dismiss themselves on
    /// Escape while being drawn. Search must leave the key to them instead of
    /// closing itself in the same frame.
    pub(crate) fn had_esc_overlay(&self) -> bool {
        self.initialized
            && (self.palette || self.update || self.dialog || self.menu || self.agent_menu)
    }
}

pub struct UiRuntime {
    pub(crate) lsp: LspUiState,
    pub(crate) palette: PaletteState,
    pub search: SearchState,
    pub(crate) find: FindState,
    pub menu: Option<MenuState>,
    pub dialog: DialogState,
    /// One-off close/quit `ps` probes running off-thread, drained by the
    /// `poll_*_probe` helpers.
    pending_close_probe: Option<PendingCloseProbe>,
    pending_quit_probe: Option<PendingQuitProbe>,
    pub terminal_snapshots: HashMap<u64, Snapshot>,
    pub terminal_selections: HashMap<u64, Option<TermSelection>>,
    pub terminal_focus: Option<u64>,
    pub(crate) terminal_search: HashMap<u64, TermSearchState>,
    pub(crate) terminal_scroll_fraction: HashMap<u64, f32>,
    pub terminal_preedit: HashMap<u64, String>,
    /// Fractional trackpad wheel remainder per terminal session.
    pub terminal_wheel: HashMap<u64, f32>,
    /// Reflow debounce per pane (a drag must not rewrap the scrollback per frame).
    pub(crate) terminal_resize: HashMap<u64, TermResizeGate>,
    /// Last snapshot wake counter per terminal; skips rebuilding unchanged grids.
    pub(crate) terminal_wake: HashMap<u64, u64>,
    /// egui textures for each pane's kitty graphics images.
    pub(crate) terminal_graphics: HashMap<u64, crate::terminal::GraphicsCache>,
    /// Per-pane process activity from the 2s background probe.
    pub terminal_busy: HashMap<u64, TerminalBusyState>,
    /// Unread completion/failure badges for non-active projects keyed by project root.
    pub project_attention: HashMap<PathBuf, ProjectAttention>,
    /// Filtered Git-log view + lane layout, reused until its inputs change.
    pub(crate) git_log_cache: Option<GitLogCache>,
    /// Filtered/sorted Git branch rows, rebuilt only when their inputs change.
    pub(crate) ref_list_cache: Option<RefListCache>,
    /// Commit file tree and flattened rows for the open commit details.
    pub(crate) commit_file_cache: Option<CommitFileCache>,
    /// Set by the app shell: wakes the event loop when an off-thread close/
    /// quit probe finishes, so the confirmation dialog lands next frame
    /// instead of waiting for the next poll deadline.
    pub wake_notifier: Option<std::sync::Arc<dyn lazecode_terminal::Notifier>>,
    pub editor_focus: Option<u64>,
    pub(crate) editor_drag: Option<u64>,
    /// Vertical scroll offset of the project rail (0 = newest/top).
    pub(crate) project_rail_scroll: f32,
    /// Lazily uploaded titlebar copy of the packaged application icon.
    pub(crate) app_icon: Option<egui::TextureHandle>,
    /// Titlebar control rectangles in egui/window coordinates. The macOS
    /// native `zoom:` guard uses these to keep double-clicks on buttons from
    /// reaching AppKit's titlebar zoom.
    pub titlebar_controls: Vec<egui::Rect>,
    pub(crate) sidebar_drag: bool,
    pub(crate) panel_drag: bool,
    pub(crate) terminal_drag: bool,
    pub(crate) md_text_cache: Option<(u64, u64, String)>,
    pub(crate) changelists_cache: Option<ChangelistsCacheEntry>,
    pub(crate) diff_row_cache: Option<DiffRowCacheEntry>,
    pub(crate) worktree_list_cache:
        Option<(PathBuf, std::time::Instant, Vec<lazecode_git::WorktreeInfo>)>,
    pub(crate) compare_dag_cache: [Option<CompareDagCacheEntry>; 2],
    pub(crate) image_meta_cache: HashMap<PathBuf, (String, String)>,
    /// 分支比较页：pane 高度分隔条拖拽中（松手时落盘 settings）。
    /// Diff 页边缘气球：文案 + 出现时刻（1.8s 后消失）。
    pub(crate) diff_balloon: Option<(String, std::time::Instant)>,
    /// Diff 页导航后的滚动定位请求（tab id, 组序号）。
    pub diff_scroll: Option<(u64, usize)>,
    /// Diff 视图模式下拉打开中的 tab。
    pub(crate) diff_mode_open: Option<u64>,
    pub(crate) diff_mode_menu_rect: Option<egui::Rect>,
    pub(crate) diff_mode_select_rect: Option<egui::Rect>,
    /// 分支比较页：每侧的 DAG 图开关与详情根行折叠（会话内瞬时态）。
    pub(crate) cb_show_graph: [bool; 2],
    pub(crate) cb_root_collapsed: [bool; 2],
    pub(crate) compare_split_drag: bool,
    /// 分支比较页：详情列宽度分隔条拖拽中。
    pub(crate) compare_details_drag: bool,
    pub settings_open: bool,
    /// Settings changed the UI/editor/terminal font: reinstall before the
    /// next frame so egui does not keep galleys from the old atlas.
    pub fonts_dirty: bool,
    pub about_open: bool,
    /// Software update window (settings → Updates / auto-check notice).
    pub update_open: bool,
    /// Update endpoint results, in-flight job and staging status.
    pub update: UpdateState,
    pub(crate) applied_theme: Option<(
        lazecode_core::ThemeMode,
        lazecode_core::ThemeSkin,
        lazecode_core::UiScheme,
        bool,
    )>,
    pub(crate) last_frame: Instant,
    pub(crate) md_cache: egui_commonmark::CommonMarkCache,
    /// Per-tab rendered-Markdown scroll offset, in points.
    pub(crate) md_scroll: HashMap<u64, f32>,
    /// Bounded decoded-image cache for image tabs (not `egui_extras`' global
    /// loader cache, which never evicts).
    pub(crate) image_cache: crate::image_cache::ImageCache,
    /// Open image paths, used to drop textures as soon as a tab closes.
    pub(crate) media_project_roots: Vec<PathBuf>,
    pub(crate) media_markdown_paths: HashSet<PathBuf>,
    pub(crate) media_gif_paths: HashSet<PathBuf>,
    pub(crate) agent_menu: Option<egui::Rect>,
    pub(crate) agent_menu_frame: u64,
    /// Per-frame rects of open popovers, pushed by the overlay draw code and
    /// taken by the shell at the start of the next frame: egui routes the
    /// wheel by rect containment only (no z-order test), so panels need to
    /// know where an overlay drawn later in the frame will land.
    pub(crate) menu_hit_rects: Vec<egui::Rect>,
    pub(crate) frame_count: u64,
    pub(crate) branch_create_error: Option<String>,
    pub(crate) last_revealed_tab: Option<u64>,
    pub(crate) last_revealed_terminal_tab: Option<u64>,
    pub(crate) editor_tab_drag: Option<TabDragState>,
    pub(crate) terminal_tab_drag: Option<TabDragState>,
    pub active_list_region: Option<ActiveListRegion>,
    pub(crate) editor_cursor_moved_at: Option<f64>,
    pub(crate) last_revealed_cmp_file: Option<String>,
    pub(crate) ime_preedit: String,
    /// Last non-empty preedit of the active composition. Winit sends
    /// `Preedit("")` right before `Commit`, so the raw composition text is
    /// kept to recognize a raw-letter commit (whose syllable-separator spaces
    /// must not reach the buffer).
    pub(crate) ime_last_preedit: String,
    /// True while a Chinese/Japanese/Korean IME owns an uncommitted
    /// composition. Enter must select the candidate, not confirm the dialog
    /// or insert a newline, and other keys/text belong to the IME.
    pub(crate) ime_composing: bool,
    /// Cross-frame guard for the Space that confirmed a candidate: macOS can
    /// forward that key as `KeyboardInput` right after (or a frame after) the
    /// `Commit`. The guards drop that one leaked key/text pair, never a real
    /// space typed later.
    pub(crate) ime_space_guard_key: bool,
    pub(crate) ime_space_guard_text: bool,
    pub(crate) ime_space_guard_at: Option<Instant>,
    /// Whether the previous frame had a surface asking egui for IME input.
    /// A composition cannot outlive that focus: winit clears its marked text
    /// on `set_ime_allowed(false)` (and on input-source changes) without
    /// emitting `Preedit("")`/`Commit`, and egui-winit drops `Ime::Disabled`,
    /// so the filter itself must treat the next frame as composition-free.
    pub ime_focus_seen: bool,
    // --- 提交抽屉（稳定版 CommitDrawer）状态 ---
    /// Commit / Shelf 页签。
    pub commit_tab: CommitTab,
    /// 稳定版 ^P：Group by Directory（树视图）。
    pub(crate) commit_tree_view: bool,
    /// 稳定版：是否展示被 .gitignore 忽略的文件。
    pub(crate) commit_show_ignored: bool,
    /// Shelf 页签数据（页签激活时同步加载：读本地补丁文件，无子进程）。
    pub shelf_entries: Vec<lazecode_git::ShelfEntry>,
    pub shelf_deleted: Vec<lazecode_git::ShelfEntry>,
    /// 已加载的架藏数据所属仓库（切换项目后重新加载）。
    pub shelf_loaded: Option<std::path::PathBuf>,
    /// 架藏名 → 文件列表（加载时从补丁解析）。
    pub shelf_files_map: HashMap<String, Vec<String>>,
    pub shelf_selected: Option<String>,
    /// 选中的架藏文件（仓库相对路径，单架藏内多选）。
    pub shelf_file_sel: Vec<String>,
    // --- Stash 页签状态 ---
    /// 贮藏列表（抽屉可见时按仓库加载；决定页签是否显示）。
    pub stash_entries: Vec<lazecode_git::StashEntry>,
    /// 已加载贮藏数据所属仓库（切换项目或 git 变更后重新加载）。
    pub stash_loaded: Option<std::path::PathBuf>,
    /// 当前选中的贮藏，如 `stash@{0}`。
    pub stash_selected: Option<String>,
    /// 展开的贮藏条目（`stash@{n}`）。每个条目独立展开/折叠；首帧只展开
    /// 第一条，避免多条贮藏各自铺开整棵文件树。
    pub stash_expanded: std::collections::HashSet<String>,
    /// 折叠的树根/目录键（`<stash>:tracked:…` / `<stash>:untracked:…`；
    /// 默认展开）。
    pub stash_collapsed: std::collections::HashSet<String>,
    /// 选中的贮藏文件（仓库相对路径）。
    pub stash_file_sel: Option<String>,
    pub(crate) new_ignore_pattern: String,
    pub(crate) tree_submenu: Option<(String, egui::Rect)>,
    pub(crate) branch_submenu: Option<BranchSubmenuState>,
    pub(crate) branch_menu_selected: Option<String>,
    pub(crate) branch_menu_last_pointer: Option<egui::Pos2>,
    pub(crate) branch_menu_focus_input: bool,
    pub(crate) branch_tree_cursor: Option<String>,
    pub(crate) commit_file_selected: Option<String>,
    pub(crate) commit_files_flat_view: bool,
    pub(crate) branch_sections_collapsed: std::collections::HashSet<String>,
    /// 控制台侧栏两级分组的折叠键（`p:<项目根>` / `w:<worktree 路径>`；
    /// 默认为空，即全部展开）。
    pub(crate) consoles_collapsed: std::collections::HashSet<String>,
    /// Overlay state from the previous shortcut pass (Escape guard).
    pub(crate) overlay_snapshot: OverlaySnapshot,
    /// Frame in which an overlay already consumed Escape while being drawn.
    pub(crate) escape_handled_frame: u64,
    /// Compare filter cache, one entry per side.
    pub(crate) compare_filter_cache: [Option<crate::compare::CompareFilterCache>; 2],
    /// 设置页快捷键录入态：`Some(动作)` = 等待用户按下新组合键。
    pub keybind_capture: Option<crate::keybindings::Action>,
    /// File tree clipboard for Copy / Cut / Paste across folders.
    pub tree_clipboard: Option<TreeClipboard>,
    /// Active drag-and-drop source paths in the file tree.
    pub tree_drag_paths: Option<Vec<std::path::PathBuf>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeClipboardMode {
    Copy,
    Cut,
}

#[derive(Clone, Debug)]
pub struct TreeClipboard {
    pub mode: TreeClipboardMode,
    pub paths: Vec<std::path::PathBuf>,
}

impl Default for UiRuntime {
    fn default() -> Self {
        Self {
            lsp: LspUiState::default(),
            palette: PaletteState::default(),
            search: SearchState::default(),
            find: FindState::default(),
            menu: None,
            dialog: DialogState::None,
            pending_close_probe: None,
            pending_quit_probe: None,
            overlay_snapshot: OverlaySnapshot::default(),
            escape_handled_frame: 0,
            compare_filter_cache: std::array::from_fn(|_| None),
            terminal_snapshots: HashMap::new(),
            terminal_selections: HashMap::new(),
            terminal_focus: None,
            terminal_search: HashMap::new(),
            terminal_scroll_fraction: HashMap::new(),
            terminal_preedit: HashMap::new(),
            terminal_wheel: HashMap::new(),
            terminal_resize: HashMap::new(),
            terminal_wake: HashMap::new(),
            terminal_graphics: HashMap::new(),
            terminal_busy: HashMap::new(),
            project_attention: HashMap::new(),
            git_log_cache: None,
            ref_list_cache: None,
            commit_file_cache: None,
            wake_notifier: None,
            new_ignore_pattern: String::new(),
            editor_focus: None,
            editor_drag: None,
            project_rail_scroll: 0.0,
            app_icon: None,
            titlebar_controls: Vec::new(),
            sidebar_drag: false,
            panel_drag: false,
            terminal_drag: false,
            md_text_cache: None,
            changelists_cache: None,
            diff_row_cache: None,
            worktree_list_cache: None,
            compare_dag_cache: std::array::from_fn(|_| None),
            image_meta_cache: HashMap::new(),
            diff_balloon: None,
            diff_scroll: None,
            diff_mode_open: None,
            diff_mode_menu_rect: None,
            diff_mode_select_rect: None,
            cb_show_graph: [true, true],
            cb_root_collapsed: [false, false],
            compare_split_drag: false,
            compare_details_drag: false,
            settings_open: false,
            fonts_dirty: false,
            about_open: false,
            update_open: false,
            update: UpdateState::default(),
            applied_theme: None,
            last_frame: Instant::now(),
            md_cache: egui_commonmark::CommonMarkCache::default(),
            md_scroll: HashMap::new(),
            image_cache: crate::image_cache::ImageCache::default(),
            media_project_roots: Vec::new(),
            media_markdown_paths: HashSet::new(),
            media_gif_paths: HashSet::new(),
            agent_menu: None,
            agent_menu_frame: 0,
            menu_hit_rects: Vec::new(),
            frame_count: 0,
            branch_create_error: None,
            last_revealed_tab: None,
            last_revealed_terminal_tab: None,
            editor_tab_drag: None,
            terminal_tab_drag: None,
            active_list_region: None,
            editor_cursor_moved_at: None,
            last_revealed_cmp_file: None,
            ime_preedit: String::new(),
            ime_last_preedit: String::new(),
            ime_composing: false,
            ime_space_guard_key: false,
            ime_space_guard_text: false,
            ime_space_guard_at: None,
            ime_focus_seen: false,
            commit_tab: CommitTab::Commit,
            commit_tree_view: false,
            commit_show_ignored: false,
            shelf_entries: Vec::new(),
            shelf_deleted: Vec::new(),
            shelf_loaded: None,
            shelf_files_map: HashMap::new(),
            shelf_selected: None,
            shelf_file_sel: Vec::new(),
            stash_entries: Vec::new(),
            stash_loaded: None,
            stash_selected: None,
            stash_expanded: std::collections::HashSet::new(),
            stash_collapsed: std::collections::HashSet::new(),
            stash_file_sel: None,
            tree_submenu: None,
            branch_submenu: None,
            branch_menu_selected: None,
            branch_menu_last_pointer: None,
            branch_menu_focus_input: false,
            branch_tree_cursor: None,
            commit_file_selected: None,
            commit_files_flat_view: false,
            branch_sections_collapsed: std::collections::HashSet::new(),
            consoles_collapsed: std::collections::HashSet::new(),
            keybind_capture: None,
            tree_clipboard: None,
            tree_drag_paths: None,
        }
    }
}

/// Chinese IME preedits separate syllables with spaces (`ni hao`,
/// `test c c d`, `啊 b`). A raw commit equals the composition the IME was
/// displaying: those spaces are rendered separators, not typed text, so strip
/// them. Space-only input (a typed space in Korean 2-Set) stays untouched;
/// candidate commits are not equal to the composition and never reach here.
fn strip_ime_separators(text: &str) -> String {
    if text.is_empty() || text.chars().all(|ch| ch == ' ') {
        return text.to_string();
    }
    text.chars().filter(|ch| *ch != ' ').collect()
}

fn sanitize_ime_commit(commit: &str, composition: &str, ended_composition: bool) -> String {
    let mut text = if composition.is_empty() {
        commit.to_string()
    } else {
        let trimmed = commit.trim();
        let raw_composition =
            commit == composition || (!trimmed.is_empty() && trimmed == composition.trim());
        if raw_composition {
            strip_ime_separators(commit)
        } else {
            commit.to_string()
        }
    };
    // Some CJK IMEs put the candidate-confirming Space into the commit
    // itself (macOS Korean 2-Set commits `ㅠ `; Chinese IMEs can append the
    // separator the same way). A space-only commit is a typed space and
    // stays; otherwise trailing ASCII spaces are that confirm key, not text.
    if ended_composition && text.chars().any(|ch| !ch.is_whitespace()) && text.ends_with(' ') {
        text = text.trim_end_matches(' ').to_string();
    }
    text
}

fn is_ime_space_text(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| ch == ' ' || ch == '\u{3000}')
}

impl UiRuntime {
    /// Chinese/Japanese/Korean IMEs can report the Enter that leaves a
    /// composition as a plain key event without an `ImeEvent::Commit` (macOS
    /// Shuangpin does). Every text surface treats Enter as "confirm", so when
    /// a composition is active: commit the preedit text into the focused
    /// field, drop the key, and let the next Enter confirm the dialog.
    ///
    /// The same pass protects the focused surface from keys the IME already
    /// consumed but the platform still forwarded: digits/Space/Backspace/Text
    /// during an active preedit must not edit the document or reach a PTY.
    /// A candidate-confirming Space that surfaces right after its `Commit`
    /// (macOS can forward the same key as `KeyboardInput`) is dropped once,
    /// and raw-letter commits lose their rendered syllable-separator spaces.
    ///
    /// If the IME does send its own `Commit` in the same frame, keep its
    /// candidate text untouched. Either way the Enter that ends composition is
    /// suppressed; the next Enter confirms normally.
    pub fn filter_ime_enter(&mut self, ui: &egui::Ui) {
        // Nothing asked for IME input last frame, so any composition state is
        // stale: winit cleared its marked text without telling egui (see
        // `ime_focus_seen`). Dropping it here is what keeps a later Enter from
        // committing a preedit that no longer exists on screen.
        if !self.ime_focus_seen {
            self.ime_composing = false;
            self.ime_preedit.clear();
            self.ime_last_preedit.clear();
            self.ime_space_guard_key = false;
            self.ime_space_guard_text = false;
            self.ime_space_guard_at = None;
        }
        let pointer_pressed = ui.input(|input| input.pointer.any_pressed());
        if pointer_pressed {
            self.ime_composing = false;
            self.ime_preedit.clear();
            self.ime_last_preedit.clear();
            self.ime_space_guard_key = false;
            self.ime_space_guard_text = false;
            self.ime_space_guard_at = None;
        }
        let now = Instant::now();
        if self
            .ime_space_guard_at
            .is_some_and(|at| now.duration_since(at) > std::time::Duration::from_millis(150))
        {
            self.ime_space_guard_key = false;
            self.ime_space_guard_text = false;
            self.ime_space_guard_at = None;
        }
        let events = ui.input(|input| input.events.clone());
        // A frame with IME events proves the composition is live. Without
        // one, a keyboard event means the IME either lost composition without
        // an event (input-source switch) or the platform forwarded a key the
        // IME consumed; only the commit-space guard applies there.
        let frame_has_ime = events
            .iter()
            .any(|event| matches!(event, egui::Event::Ime(_)));
        // Only treat a commit as Space-confirmed when the same event batch
        // actually carries the Space that selected the candidate. A bare
        // Commit (number-key selection, direct commit, or platforms that do
        // not forward the selection Space) must not arm a guard that would
        // swallow the user's real Space within the next 150ms.
        let frame_has_space_input = events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Space,
                    pressed: true,
                    ..
                }
            ) || matches!(event, egui::Event::Text(text) if is_ime_space_text(text))
        });

        // Pass 1: the composition state this frame's event batch leaves.
        let mut composing = self.ime_composing;
        let mut preedit = self.ime_preedit.clone();
        let mut last_preedit = self.ime_last_preedit.clone();
        let mut ime_activity = false;
        let mut committed_any = false;
        for event in &events {
            match event {
                egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                    preedit = text.clone();
                    composing = !text.is_empty();
                    if composing {
                        last_preedit = text.clone();
                    }
                    ime_activity = true;
                }
                egui::Event::Ime(egui::ImeEvent::Commit(_)) => {
                    preedit.clear();
                    composing = false;
                    last_preedit.clear();
                    ime_activity = true;
                    committed_any = true;
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } => {
                    preedit.clear();
                    composing = false;
                    last_preedit.clear();
                }
                _ => {}
            }
        }
        if pointer_pressed {
            preedit.clear();
            composing = false;
            last_preedit.clear();
        }
        let enter_pressed = ui.input(|input| input.key_pressed(egui::Key::Enter));
        let suppress_enter = enter_pressed && (composing || ime_activity);
        let mut synthetic_commit = None;
        if enter_pressed && composing {
            // macOS/egui-winit reports the Enter that leaves a composition as
            // a plain key event, without an ImeEvent::Commit. Synthesize the
            // commit so the preedit text lands in the field, then drop the
            // key so it cannot also press the dialog's confirm button.
            if !committed_any && !preedit.is_empty() {
                let text = strip_ime_separators(&preedit);
                if !text.is_empty() {
                    synthetic_commit = Some(text);
                }
            }
            preedit.clear();
            composing = false;
            last_preedit.clear();
        }

        // Pass 2: drop leaked composition input and sanitize raw commits.
        let mut local_composing = frame_has_ime && self.ime_composing && !pointer_pressed;
        // Escape must be consumed when it cancels a live composition even if
        // the IME sent Preedit("") first or omitted Ime events from this frame.
        // A Commit before Escape ends composition, so a later Escape closes the
        // dialog normally.
        let mut escape_composing = self.ime_composing && !pointer_pressed;
        let mut local_last_preedit = if pointer_pressed {
            String::new()
        } else {
            self.ime_last_preedit.clone()
        };
        let mut guard_space_key = self.ime_space_guard_key;
        let mut guard_space_text = self.ime_space_guard_text;
        let mut guard_at = self.ime_space_guard_at;
        let mut dropped_space_key = false;
        let mut dropped_space_text = false;
        let mut stale_composition_cleared = false;
        let mut retained =
            Vec::with_capacity(events.len() + usize::from(synthetic_commit.is_some()));
        for event in events {
            match event {
                egui::Event::Ime(egui::ImeEvent::Preedit {
                    text,
                    active_range_chars,
                }) => {
                    local_composing = !text.is_empty();
                    escape_composing = true;
                    if local_composing {
                        local_last_preedit = text.clone();
                        guard_space_key = false;
                        guard_space_text = false;
                        guard_at = None;
                    }
                    retained.push(egui::Event::Ime(egui::ImeEvent::Preedit {
                        text,
                        active_range_chars,
                    }));
                }
                egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                    let ended_composition = local_composing || !local_last_preedit.is_empty();
                    let sanitized =
                        sanitize_ime_commit(&text, &local_last_preedit, ended_composition);
                    retained.push(egui::Event::Ime(egui::ImeEvent::Commit(sanitized)));
                    local_composing = false;
                    escape_composing = false;
                    local_last_preedit.clear();
                    // Drop a Space leaked in this same batch after a
                    // Space-confirmed commit. A bare Commit may have come from a
                    // number key, mouse click or direct commit; arming a
                    // cross-frame guard for it would swallow real typing.
                    if ended_composition
                        && !enter_pressed
                        && !pointer_pressed
                        && frame_has_space_input
                    {
                        guard_space_key = true;
                        guard_space_text = true;
                        guard_at = Some(now);
                    } else if ended_composition {
                        guard_space_key = false;
                        guard_space_text = false;
                        guard_at = None;
                    }
                }
                egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed: true,
                    ..
                } if suppress_enter || local_composing => {
                    // Enter confirmed a candidate or belongs to the IME; the
                    // synthetic commit above replaces a missing Commit.
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } if local_composing || escape_composing => {
                    // Escape cancels the composition; it must not also close
                    // the dialog or clear the editor selection.
                    local_composing = false;
                    escape_composing = false;
                    local_last_preedit.clear();
                }
                egui::Event::Text(text) => {
                    if local_composing {
                        // The IME owns text input while composing: a leaked
                        // `Text(" ")` per candidate selection would otherwise
                        // append spaces to the document that outlive the
                        // composition.
                    } else if guard_space_text && is_ime_space_text(&text) {
                        guard_space_text = false;
                        guard_at = None;
                        dropped_space_text = true;
                    } else {
                        guard_space_key = false;
                        guard_space_text = false;
                        guard_at = None;
                        if !frame_has_ime {
                            stale_composition_cleared = true;
                        }
                        retained.push(egui::Event::Text(text));
                    }
                }
                egui::Event::Key {
                    key: egui::Key::Space,
                    pressed: true,
                    ..
                } if local_composing || guard_space_key => {
                    if !local_composing {
                        guard_space_key = false;
                        guard_at = None;
                        dropped_space_key = true;
                    }
                }
                egui::Event::Key {
                    key:
                        egui::Key::Backspace
                        | egui::Key::Delete
                        | egui::Key::Tab
                        | egui::Key::Num0
                        | egui::Key::Num1
                        | egui::Key::Num2
                        | egui::Key::Num3
                        | egui::Key::Num4
                        | egui::Key::Num5
                        | egui::Key::Num6
                        | egui::Key::Num7
                        | egui::Key::Num8
                        | egui::Key::Num9,
                    pressed: true,
                    ..
                } if local_composing => {
                    // Candidate navigation/editing keys belong to the IME;
                    // a leaked Backspace would delete committed text.
                }
                egui::Event::Key { pressed: true, .. } if !frame_has_ime => {
                    if guard_space_key || guard_space_text {
                        guard_space_key = false;
                        guard_space_text = false;
                        guard_at = None;
                    }
                    stale_composition_cleared = true;
                    retained.push(event);
                }
                egui::Event::Key {
                    key: egui::Key::Space,
                    pressed: false,
                    ..
                } if guard_space_key || guard_space_text => {
                    // Release paired with a leaked selection-space press.
                }
                other => {
                    if (guard_space_key || guard_space_text)
                        && matches!(
                            other,
                            egui::Event::Key { pressed: true, .. }
                                | egui::Event::Text(_)
                                | egui::Event::Paste(_)
                                | egui::Event::Copy
                                | egui::Event::Cut
                        )
                    {
                        guard_space_key = false;
                        guard_space_text = false;
                        guard_at = None;
                    }
                    if !frame_has_ime
                        && matches!(
                            other,
                            egui::Event::Paste(_) | egui::Event::Key { pressed: true, .. }
                        )
                    {
                        stale_composition_cleared = true;
                    }
                    retained.push(other);
                }
            }
        }
        if let Some(text) = synthetic_commit {
            retained.push(egui::Event::Ime(egui::ImeEvent::Commit(text)));
        }
        // A key guard consumed without a paired text event came from a
        // platform that only forwarded the press; don't leave the text guard
        // armed to swallow a later real space.
        if dropped_space_key && !dropped_space_text {
            guard_space_text = false;
        }
        if dropped_space_text && !dropped_space_key {
            guard_space_key = false;
        }
        if stale_composition_cleared {
            composing = false;
            preedit.clear();
            last_preedit.clear();
        }
        ui.input_mut(|input| input.events = retained);
        self.ime_preedit = preedit;
        self.ime_composing = composing;
        self.ime_last_preedit = last_preedit;
        self.ime_space_guard_key = guard_space_key;
        self.ime_space_guard_text = guard_space_text;
        self.ime_space_guard_at = if guard_space_key || guard_space_text {
            guard_at.or(Some(now))
        } else {
            None
        };
    }

    /// Decode the packaged application icon once and reuse it in the
    /// titlebar and the empty-workspace page.
    pub fn app_icon_texture(&mut self, ctx: &egui::Context) -> egui::TextureId {
        self.app_icon
            .get_or_insert_with(|| {
                let bytes = include_bytes!("../../../packaging/macos/icon-1024.png");
                let decoded = image::load_from_memory(bytes)
                    .expect("embedded LazeCode application icon must be a valid PNG")
                    .to_rgba8();
                let resized = image::imageops::resize(
                    &decoded,
                    64,
                    64,
                    image::imageops::FilterType::Lanczos3,
                );
                let pixels = egui::ColorImage::from_rgba_unmultiplied([64, 64], resized.as_raw());
                ctx.load_texture("lazecode-app-icon", pixels, egui::TextureOptions::LINEAR)
            })
            .id()
    }

    /// True while a full-screen surface or popover owns input. Used by the
    /// shell to place a full-screen hit-test blocker and by the editor and
    /// terminal to keep keystrokes out of the document behind it.
    pub fn blocks_input(&self, model: &AppModel) -> bool {
        self.settings_open
            || self.about_open
            || self.search.open
            || model.ui.command_palette_open
            || self.menu.is_some()
            || self.agent_menu.is_some()
            || self.update_open
            || !matches!(self.dialog, DialogState::None)
    }

    /// True when any overlay *other than the search panel* owns input. Search
    /// itself must not suppress its own query field's keys.
    pub(crate) fn other_overlay_open(&self, model: &AppModel) -> bool {
        self.settings_open
            || self.about_open
            || model.ui.command_palette_open
            || self.menu.is_some()
            || self.tree_submenu.is_some()
            || self.branch_submenu.is_some()
            || self.agent_menu.is_some()
            || self.update_open
            || self.find.open
            || !matches!(self.dialog, DialogState::None)
    }

    /// Hand this frame's popover rects to the shell and start a fresh buffer.
    pub fn take_menu_hit_rects(&mut self) -> Vec<egui::Rect> {
        std::mem::take(&mut self.menu_hit_rects)
    }

    /// True when scroll-wheel input this frame belongs to an overlay instead
    /// of the panels underneath: modals own the whole window, popover menus
    /// own their (previous frame's) rects. egui delivers the wheel to every
    /// scroll surface containing the pointer — first consumer wins, and
    /// panels always draw before overlays — so the shell must intercept the
    /// delta before the panels run.
    pub fn blocks_wheel(
        &self,
        model: &AppModel,
        pos: Option<egui::Pos2>,
        menu_rects: &[egui::Rect],
    ) -> bool {
        self.settings_open
            || self.about_open
            || self.search.open
            || model.ui.command_palette_open
            || self.update_open
            || !matches!(self.dialog, DialogState::None)
            || pos.is_some_and(|pos| menu_rects.iter().any(|rect| rect.contains(pos)))
    }

    /// Close the topmost overlay. Used by Escape and by the native Cmd+W
    /// menu accelerator while a modal (settings, dialog, update, menu) owns
    /// input; it must never close the editor tab underneath.
    pub fn close_overlay(&mut self, model: &mut AppModel) {
        if model.ui.command_palette_open {
            model.ui.command_palette_open = false;
            self.palette.focus_requested = false;
        } else if self.update_open {
            // Checking may be dismissed; its worker keeps running and a found
            // release reappears as the title-bar badge. Downloading and
            // installing must stay visible until they finish.
            if !matches!(
                self.update.view(&model.settings),
                crate::update_ui::UpdateView::Downloading { .. }
                    | crate::update_ui::UpdateView::Installing
            ) {
                self.update_open = false;
            }
        } else if !matches!(self.dialog, DialogState::None) {
            self.dialog = DialogState::None;
        } else if self.menu.is_some()
            || self.tree_submenu.is_some()
            || self.branch_submenu.is_some()
        {
            self.menu = None;
            self.tree_submenu = None;
            self.branch_submenu = None;
            self.branch_menu_selected = None;
            self.branch_menu_last_pointer = None;
            self.branch_menu_focus_input = false;
        } else if self.agent_menu.is_some() {
            self.agent_menu = None;
        } else if self.settings_open {
            self.settings_open = false;
        } else if self.about_open {
            self.about_open = false;
        } else if self.search.open {
            self.search.open = false;
        } else if self.find.open {
            self.find.open = false;
        }
    }

    pub fn open_menu(&mut self, kind: MenuKind, anchor: egui::Rect, payload: Option<String>) {
        self.tree_submenu = None;
        self.branch_submenu = None;
        self.branch_menu_selected = None;
        self.branch_menu_last_pointer = None;
        self.branch_menu_focus_input = matches!(kind, MenuKind::Branch);
        self.menu = Some(MenuState {
            kind,
            anchor,
            payload,
            opened_frame: self.frame_count,
        });
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
        self.tree_submenu = None;
        self.branch_submenu = None;
        self.branch_menu_selected = None;
        self.branch_menu_last_pointer = None;
        self.branch_menu_focus_input = false;
    }
    pub fn toggle_menu(&mut self, kind: MenuKind, anchor: egui::Rect, payload: Option<String>) {
        if matches!(&self.menu, Some(m) if m.kind == kind) {
            self.close_menu();
        } else {
            self.open_menu(kind, anchor, payload);
        }
    }

    pub(crate) fn changelists(
        &mut self,
        root: &std::path::Path,
    ) -> std::sync::Arc<lazecode_git::Changelists> {
        if let Some((cached_root, store_path, cached_mtime, cached)) = &self.changelists_cache {
            if cached_root == root {
                let current_mtime = std::fs::metadata(store_path)
                    .ok()
                    .and_then(|meta| meta.modified().ok());
                if current_mtime == *cached_mtime {
                    return cached.clone();
                }
            }
        }
        let loaded = std::sync::Arc::new(lazecode_git::Changelists::open(root));
        let store_path = loaded.store_path();
        let mtime = std::fs::metadata(&store_path)
            .ok()
            .and_then(|meta| meta.modified().ok());
        self.changelists_cache = Some((root.to_path_buf(), store_path, mtime, loaded.clone()));
        loaded
    }

    pub(crate) fn worktrees_cached(
        &mut self,
        root: &std::path::Path,
    ) -> Vec<lazecode_git::WorktreeInfo> {
        if let Some((cached_root, at, list)) = &self.worktree_list_cache {
            if cached_root == root && at.elapsed() < std::time::Duration::from_secs(2) {
                return list.clone();
            }
        }
        let list = lazecode_git::list_worktrees(root).unwrap_or_default();
        self.worktree_list_cache =
            Some((root.to_path_buf(), std::time::Instant::now(), list.clone()));
        list
    }

    pub fn open_agent_menu(&mut self, anchor: egui::Rect) {
        self.agent_menu = Some(anchor);
        self.agent_menu_frame = self.frame_count;
    }

    pub fn toggle_agent_menu(&mut self, anchor: egui::Rect) {
        if self.agent_menu.is_some() {
            self.agent_menu = None;
        } else {
            self.open_agent_menu(anchor);
        }
    }

    pub fn set_editor_focus(&mut self, id: u64) {
        self.editor_focus = Some(id);
        self.terminal_focus = None;
    }

    pub fn set_terminal_focus(&mut self, id: u64) {
        self.terminal_focus = Some(id);
        self.editor_focus = None;
    }

    /// Clear any egui widget/`TextEdit` focus so typing surfaces (`editor` or
    /// `terminal`) own subsequent keyboard events instead of focused chrome or
    /// background inputs.
    pub fn clear_egui_focus(ctx: &egui::Context) {
        ctx.memory_mut(|memory| {
            memory.move_focus(egui::FocusDirection::None);
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
    }

    /// Focus the active worktree's terminal pane when opening the terminal
    /// dock, dropping editor/widget focus so immediate keystrokes land in the
    /// shell.
    pub fn focus_active_terminal(&mut self, model: &mut AppModel, ctx: Option<&egui::Context>) {
        if let Some(ctx) = ctx {
            Self::clear_egui_focus(ctx);
            ctx.request_repaint();
        }
        self.focus_list_region(model, ActiveListRegion::Terminal);
        self.editor_focus = None;
        let pane_id = model.active_project_mut().and_then(|project| {
            let worktree = project.active_worktree_mut();
            if let Some(pane_id) = worktree.active_tab().map(|tab| tab.active_pane) {
                return Some(pane_id);
            }
            let fallback = worktree.terminals.first().map(|tab| tab.active_pane);
            if let Some(id) = fallback {
                worktree.active_terminal = Some(id);
            }
            fallback
        });
        if let Some(id) = pane_id {
            self.set_terminal_focus(id);
        }
    }

    /// Hide the terminal dock and clear terminal focus so hidden panes stop
    /// intercepting shortcuts or IME input.
    pub fn hide_terminal_dock(&mut self, model: &mut AppModel) {
        model.ui.terminal_visible = false;
        self.terminal_focus = None;
    }

    /// Copy or cut `paths` into the tree clipboard and update text clipboard.
    pub fn set_tree_clipboard(
        &mut self,
        ctx: &egui::Context,
        model: &mut AppModel,
        mode: TreeClipboardMode,
        paths: Vec<std::path::PathBuf>,
    ) {
        if paths.is_empty() {
            return;
        }
        let text = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        ctx.copy_text(text);
        let zh = model.settings.language.is_zh();
        let msg = match (mode, paths.len(), zh) {
            (TreeClipboardMode::Cut, 1, true) => "已剪切文件，可在目标目录粘贴".to_string(),
            (TreeClipboardMode::Cut, 1, false) => {
                "Cut 1 item — paste in destination folder".to_string()
            }
            (TreeClipboardMode::Cut, n, true) => format!("已剪切 {n} 项，可在目标目录粘贴"),
            (TreeClipboardMode::Cut, n, false) => {
                format!("Cut {n} items — paste in destination folder")
            }
            (TreeClipboardMode::Copy, 1, true) => "已复制文件".to_string(),
            (TreeClipboardMode::Copy, 1, false) => "Copied 1 item".to_string(),
            (TreeClipboardMode::Copy, n, true) => format!("已复制 {n} 项"),
            (TreeClipboardMode::Copy, n, false) => format!("Copied {n} items"),
        };
        self.tree_clipboard = Some(TreeClipboard { mode, paths });
        model.toast(msg, lazecode_core::ToastKind::Info);
    }

    /// Open `DialogState::ConfirmWorkspaceUndo` if the active project has an
    /// undo/redo workspace operation; otherwise toast a friendly notice.
    pub fn request_workspace_undo_dialog(&mut self, model: &AppModel, is_redo: bool) -> bool {
        let zh = model.settings.language.is_zh();
        let entry = model.active_project().and_then(|project| {
            if is_redo {
                project.op_history.peek_redo()
            } else {
                project.op_history.peek_undo()
            }
        });
        if let Some(entry) = entry {
            self.dialog = DialogState::ConfirmWorkspaceUndo {
                is_redo,
                summary: entry.summary(zh),
            };
            true
        } else {
            false
        }
    }

    /// Open `DialogState::ConfirmWorkspaceUndo` or show an informational toast
    /// when there is no recorded workspace operation to undo/redo.
    pub fn trigger_workspace_undo_or_toast(&mut self, model: &mut AppModel, is_redo: bool) {
        if !self.request_workspace_undo_dialog(model, is_redo) {
            let msg = if is_redo {
                crate::tr!(
                    model,
                    "No workspace operation to redo",
                    "没有可重做的工作区操作"
                )
            } else {
                crate::tr!(
                    model,
                    "No workspace operation to undo",
                    "没有可撤销的工作区操作"
                )
            };
            model.toast(msg.to_string(), lazecode_core::ToastKind::Info);
        }
    }

    /// Open Local History scoped to the active editor file (for `Timeline`) or
    /// the whole project (for `OperationStack`, or when no file tab is active).
    pub fn open_active_local_history(&mut self, model: &AppModel, tab: HistoryDialogTab) {
        let scope = if tab == HistoryDialogTab::OperationStack {
            String::new()
        } else {
            model
                .active_project()
                .and_then(|p| {
                    let root = p.active_root();
                    p.active_tab
                        .and_then(|id| p.tab_by_id(id))
                        .and_then(|t| t.path())
                        .map(|abs| {
                            std::path::Path::new(abs)
                                .strip_prefix(root)
                                .map(|r| r.to_string_lossy().into_owned())
                                .unwrap_or_else(|_| abs.to_string())
                        })
                })
                .unwrap_or_default()
        };
        let include_children = scope.is_empty();
        self.open_local_history(model, scope, include_children, tab);
    }

    /// Open the Local History & Operation Stack modal for `scope_rel` (empty = project-wide).
    pub fn open_local_history(
        &mut self,
        model: &AppModel,
        scope_rel: String,
        include_children: bool,
        tab: HistoryDialogTab,
    ) {
        let Some(project) = model.active_project() else {
            return;
        };
        let root = project.active_root().to_path_buf();
        self.dialog = DialogState::LocalHistory(Box::new(LocalHistoryDialogState {
            root,
            scope_rel,
            include_children,
            tab,
            compare_with_current: true,
            filter: String::new(),
            entries: Vec::new(),
            selected: 0,
            loaded: false,
            diff_cache: None,
        }));
    }

    /// Execute Copy/Cut Paste into `dest_dir`, recording workspace Undo/Redo &
    /// Local History entries cleanly.
    pub fn paste_tree_clipboard(&mut self, model: &mut AppModel, dest_dir: &std::path::Path) {
        let Some(clip) = self.tree_clipboard.clone() else {
            return;
        };
        let zh = model.settings.language.is_zh();
        match clip.mode {
            TreeClipboardMode::Copy => match model.copy_paths_recorded(&clip.paths, dest_dir) {
                Ok(created) => {
                    let count = created.len();
                    if count > 0 {
                        model.toast(
                            if zh {
                                format!("已粘贴 {count} 项副本")
                            } else {
                                format!("Pasted {count} copied item(s)")
                            },
                            lazecode_core::ToastKind::Success,
                        );
                    }
                }
                Err(err) => model.toast(err, lazecode_core::ToastKind::Error),
            },
            TreeClipboardMode::Cut => {
                let mut moves = Vec::new();
                for src in &clip.paths {
                    let Some(name) = src.file_name() else {
                        continue;
                    };
                    let target = dest_dir.join(name);
                    moves.push((src.clone(), target));
                }
                match model.move_paths_recorded(moves) {
                    Ok(count) => {
                        self.tree_clipboard = None;
                        if count > 0 {
                            model.toast(
                                if zh {
                                    format!("已移动 {count} 项")
                                } else {
                                    format!("Moved {count} item(s)")
                                },
                                lazecode_core::ToastKind::Success,
                            );
                        }
                    }
                    Err(err) => model.toast(err, lazecode_core::ToastKind::Error),
                }
            }
        }
    }

    /// Move list/region focus to `region`, clearing stale selections in other
    /// pure-selection regions while letting context-driving commit lists retain
    /// their data in an unfocused visual state.
    pub fn focus_list_region(&mut self, model: &mut AppModel, region: ActiveListRegion) {
        if self.active_list_region == Some(region) {
            return;
        }
        self.active_list_region = Some(region);
        if region != ActiveListRegion::FilesTree {
            model.ui.tree_selection.clear();
            model.ui.tree_selected = None;
        }
        if region != ActiveListRegion::StashList {
            self.stash_file_sel = None;
        }
        if region != ActiveListRegion::ShelfList {
            self.shelf_file_sel.clear();
        }
        if region != ActiveListRegion::CompareDrawer {
            self.last_revealed_cmp_file = None;
        }
        if let Some(project) = model.active_project_mut() {
            if region != ActiveListRegion::ChangesList {
                project.change_selection.clear();
                project.change_anchor = None;
            }
            if region != ActiveListRegion::CompareDrawer {
                if let Some(session) = project.compare_session.as_mut() {
                    session.selected = None;
                }
            }
            if region != ActiveListRegion::GitBranchesTree {
                project.ref_selection.clear();
            }
        }
        for side in 0..=1u8 {
            if region != ActiveListRegion::CompareBranchesDetails(side) {
                let view = if side == 0 {
                    &mut model.ui.compare_branches.left_view
                } else {
                    &mut model.ui.compare_branches.right_view
                };
                view.selected_file = None;
            }
        }
    }

    pub fn list_region_focused(&self, region: ActiveListRegion, window_focused: bool) -> bool {
        window_focused && self.active_list_region == Some(region)
    }

    /// True when a text surface (console or editor) owns the keyboard: no
    /// overlay/text field is taking keys, and the focused surface is the
    /// active pane/tab of the active project.
    pub fn typing_surface_owns_keys(&self, model: &AppModel, ctx: &egui::Context) -> bool {
        if self.blocks_input(model) || ctx.text_edit_focused() {
            return false;
        }
        let Some(project) = model.active_project() else {
            return false;
        };
        if let Some(pane_id) = self.terminal_focus {
            if !model.ui.terminal_visible || self.terminal_search.values().any(|search| search.open)
            {
                return false;
            }
            let worktree = project.active_worktree();
            return worktree
                .active_tab_id()
                .and_then(|tab_id| worktree.tab_by_id(tab_id))
                .is_some_and(|tab| tab.active_pane == pane_id);
        }
        if let Some(tab_id) = self.editor_focus {
            return project.active_tab == Some(tab_id)
                && project
                    .tab_by_id(tab_id)
                    .is_some_and(|tab| matches!(tab.kind, lazecode_core::TabKind::File(_)));
        }
        false
    }

    pub fn open_palette(&mut self) {
        self.palette.query.clear();
        self.palette.selected = 0;
        self.palette.focus_requested = true;
        self.palette.opened_frame = self.frame_count;
        self.menu = None;
        self.agent_menu = None;
        self.settings_open = false;
        self.about_open = false;
        self.search.open = false;
        self.find.open = false;
        self.dialog = DialogState::None;
    }

    pub fn close_overlays(&mut self) {
        self.menu = None;
        self.agent_menu = None;
        self.dialog = DialogState::None;
        self.search.open = false;
        self.settings_open = false;
        self.about_open = false;
        self.diff_mode_open = None;
        self.diff_mode_menu_rect = None;
    }

    /// Dismiss an open diff-view dropdown before any widget in the frame can
    /// consume the outside click. Resetting PointerState is what prevents the
    /// click from also activating toolbar buttons, the diff body, or panels
    /// underneath the menu.
    pub(crate) fn dismiss_diff_mode_if_clicked_outside(
        &mut self,
        ctx: &egui::Context,
        model: &AppModel,
    ) {
        if self.diff_mode_open.is_none() {
            self.diff_mode_menu_rect = None;
            return;
        }
        if self.blocks_input(model) {
            self.diff_mode_open = None;
            self.diff_mode_menu_rect = None;
            return;
        }
        let click = ctx.input(|input| {
            input
                .pointer
                .any_click()
                .then(|| input.pointer.interact_pos())
                .flatten()
        });
        let Some(pos) = click else {
            return;
        };
        let inside_menu = self
            .diff_mode_menu_rect
            .is_some_and(|rect| rect.contains(pos));
        let inside_select = self
            .diff_mode_select_rect
            .is_some_and(|rect| rect.contains(pos));
        if !inside_menu && !inside_select {
            self.diff_mode_open = None;
            self.diff_mode_menu_rect = None;
            ctx.input_mut(|input| {
                input.pointer = egui::PointerState::default();
                input
                    .events
                    .retain(|event| !matches!(event, egui::Event::PointerButton { .. }));
            });
        }
    }

    /// Drop decoded images for closed image tabs and flush `egui_extras`
    /// caches for Markdown previews when their project/tab set changes.
    pub fn prune_media_caches(&mut self, ctx: &egui::Context, model: &AppModel) {
        use lazecode_core::TabKind;

        let mut open_images = HashSet::new();
        let mut gifs = HashSet::new();
        let mut markdown = HashSet::new();
        let mut markdown_tabs = HashSet::new();
        let mut roots = Vec::with_capacity(model.projects.len());
        for project in &model.projects {
            roots.push(project.root.clone());
            for worktree in project.worktrees.iter().skip(1) {
                roots.push(worktree.path.clone());
            }
            for tab in &project.tabs {
                match &tab.kind {
                    TabKind::Image(image) => {
                        open_images.insert(image.path.clone());
                        if image
                            .path
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
                        {
                            gifs.insert(image.path.clone());
                        }
                    }
                    TabKind::File(file)
                        if file
                            .doc
                            .path
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| {
                                ext.eq_ignore_ascii_case("md")
                                    || ext.eq_ignore_ascii_case("markdown")
                            }) =>
                    {
                        markdown.insert(file.doc.path.clone());
                        markdown_tabs.insert(tab.id);
                    }
                    _ => {}
                }
            }
        }

        self.image_cache.retain_paths(&open_images);
        self.image_meta_cache
            .retain(|path, _| open_images.contains(path));
        self.md_scroll
            .retain(|tab_id, _| markdown_tabs.contains(tab_id));

        if roots != self.media_project_roots
            || markdown != self.media_markdown_paths
            || gifs != self.media_gif_paths
        {
            // Flush the markdown/image caches on project or Markdown-tab
            // changes; per-frame flushing would reload visible images.
            ctx.forget_all_images();
            self.md_cache = egui_commonmark::CommonMarkCache::default();
            self.media_project_roots = roots;
            self.media_markdown_paths = markdown;
            self.media_gif_paths = gifs;
        }
    }

    /// Clear any unread background terminal completion/failure badge for `root`.
    pub fn clear_project_attention(&mut self, root: &std::path::Path) {
        self.project_attention.remove(root);
    }

    /// Record completion/failure of a foreground command in a non-active project.
    /// `Failed` takes precedence over `Completed`.
    pub fn note_background_terminal_exit(
        &mut self,
        root: &std::path::Path,
        exit_code: Option<i32>,
        was_substantive: bool,
    ) {
        if exit_code.is_some_and(|code| code != 0) {
            self.project_attention
                .insert(root.to_path_buf(), ProjectAttention::Failed);
        } else if was_substantive {
            self.project_attention
                .entry(root.to_path_buf())
                .or_insert(ProjectAttention::Completed);
        }
    }

    /// Switch active project, clear any unread background completion badge on
    /// the destination project, and reset per-session terminal rendering state.
    pub fn switch_project(&mut self, model: &mut AppModel, index: usize) {
        model.switch_project(index);
        if let Some(root) = model
            .projects
            .get(index)
            .map(|project| project.root.clone())
        {
            self.clear_project_attention(&root);
        }
        self.clear_terminal_cache();
    }

    /// Jump directly to a specific project's terminal pane, revealing the
    /// terminal dock, clearing any background attention dot on that project,
    /// and giving that pane keyboard focus.
    pub fn activate_terminal_pane(
        &mut self,
        model: &mut AppModel,
        project_index: usize,
        worktree_index: usize,
        pane_id: u64,
    ) -> bool {
        let valid = model
            .projects
            .get(project_index)
            .and_then(|project| project.worktrees.get(worktree_index))
            .is_some_and(|worktree| {
                worktree
                    .terminals
                    .iter()
                    .any(|tab| tab.pane(pane_id).is_some())
            });
        if !valid {
            return false;
        }
        let switched_project = model.active_project != Some(project_index);
        if switched_project {
            self.switch_project(model, project_index);
        } else if let Some(root) = model
            .projects
            .get(project_index)
            .map(|project| project.root.clone())
        {
            self.clear_project_attention(&root);
        }
        if let Some(project) = model.projects.get_mut(project_index) {
            project.active_worktree = worktree_index;
            if let Some(worktree) = project.worktrees.get_mut(worktree_index) {
                if let Some(tab) = worktree
                    .terminals
                    .iter_mut()
                    .find(|tab| tab.pane(pane_id).is_some())
                {
                    tab.active_pane = pane_id;
                }
                worktree.active_terminal = Some(pane_id);
            }
        }
        model.ui.terminal_visible = true;
        if model.ui.terminal_placement == lazecode_core::TerminalPlacement::Bottom {
            model.ui.panel_visible = false;
        }
        model.ui.panel_tab = lazecode_core::PanelTab::Console;
        if !switched_project {
            self.clear_terminal_cache();
        }
        self.focus_list_region(model, ActiveListRegion::Terminal);
        self.set_terminal_focus(pane_id);
        true
    }

    /// Aggregate live process activity and unread background attention for
    /// one project. Outputting consoles float first in `active_entries`.
    pub fn project_activity(&self, project: &ProjectState) -> ProjectActivity {
        let mut out = ProjectActivity {
            attention: self.project_attention.get(&project.root).copied(),
            ..ProjectActivity::default()
        };
        for (worktree_index, worktree) in project.worktrees.iter().enumerate() {
            for pane in worktree.terminals.iter().flat_map(|tab| tab.panes.iter()) {
                let Some(state) = self.terminal_busy.get(&pane.id) else {
                    continue;
                };
                if !state.busy {
                    continue;
                }
                out.busy_count += 1;
                if state.outputting {
                    out.outputting_count += 1;
                }
                for command in &state.commands {
                    if !out.commands.iter().any(|existing| existing == command) {
                        out.commands.push(command.clone());
                    }
                }
                let label = if pane.title != pane.session.command_label {
                    // 手动重命名后即使有前台命令也显示自定义名。
                    pane.title.clone()
                } else if state.commands.is_empty() {
                    pane.title.clone()
                } else {
                    state.commands.join(" ")
                };
                out.active_entries.push(ActiveConsoleEntry {
                    worktree_index,
                    worktree_name: worktree.name.clone(),
                    pane_id: pane.id,
                    label,
                    commands: state.commands.clone(),
                    outputting: state.outputting,
                    elapsed_secs: pane.started.elapsed().as_secs(),
                });
            }
        }
        out.active_entries
            .sort_by_key(|entry| std::cmp::Reverse(entry.outputting));
        out
    }

    /// Aggregate live process activity for one project.
    pub fn project_busy(&self, project: &ProjectState) -> TerminalBusyState {
        let activity = self.project_activity(project);
        TerminalBusyState {
            busy: activity.busy_count > 0,
            outputting: activity.outputting_count > 0,
            commands: activity.commands,
            last_output_ms: None,
        }
    }

    pub fn busy_count(&self) -> usize {
        self.terminal_busy
            .values()
            .filter(|state| state.busy)
            .count()
    }

    pub fn busy_commands_for(&self, pane_ids: &[u64]) -> Vec<String> {
        let mut commands = Vec::new();
        for id in pane_ids {
            let Some(state) = self.terminal_busy.get(id) else {
                continue;
            };
            if !state.busy {
                continue;
            }
            for command in &state.commands {
                if !commands.iter().any(|existing| existing == command) {
                    commands.push(command.clone());
                }
            }
        }
        commands
    }

    /// Probe panes off-thread, bypassing the 2s cache (used on close/quit).
    fn spawn_busy_probe(
        &self,
        model: &AppModel,
        pane_ids: &[u64],
    ) -> std::sync::mpsc::Receiver<Vec<(u64, TerminalBusyState)>> {
        struct ProbeInput {
            id: u64,
            target: BusyTarget,
            output_ms: Option<u64>,
            input_ms: Option<u64>,
            resize_ms: Option<u64>,
            was_outputting: bool,
        }
        let mut rows: Vec<ProbeInput> = Vec::new();
        for project in &model.projects {
            for pane in project
                .worktrees
                .iter()
                .flat_map(|worktree| worktree.terminals.iter())
                .flat_map(|tab| tab.panes.iter())
            {
                if !pane_ids.contains(&pane.id) {
                    continue;
                }
                let was_outputting = self
                    .terminal_busy
                    .get(&pane.id)
                    .is_some_and(|state| state.outputting);
                rows.push(ProbeInput {
                    id: pane.id,
                    target: pane.session.busy_target(),
                    output_ms: pane.session.last_output_ms(),
                    input_ms: pane.session.last_input_ms(),
                    resize_ms: pane.session.last_resize_ms(),
                    was_outputting,
                });
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = self.wake_notifier.clone();
        std::thread::Builder::new()
            .name("lazecode-close-probe".to_string())
            .spawn(move || {
                let targets: Vec<BusyTarget> = rows.iter().map(|row| row.target.clone()).collect();
                let infos = probe_busy_many(&targets);
                let results: Vec<(u64, TerminalBusyState)> = rows
                    .into_iter()
                    .zip(infos)
                    .map(|(row, info)| {
                        (
                            row.id,
                            TerminalBusyState {
                                busy: info.busy,
                                outputting: console_outputting(
                                    info.busy,
                                    row.output_ms,
                                    row.input_ms,
                                    row.resize_ms,
                                    row.was_outputting,
                                ),
                                commands: info.commands,
                                last_output_ms: row.output_ms,
                            },
                        )
                    })
                    .collect();
                let _ = tx.send(results);
                if let Some(notifier) = &wake {
                    notifier.notify();
                }
            })
            .ok();
        rx
    }

    fn apply_busy_results(&mut self, results: Vec<(u64, TerminalBusyState)>) {
        for (id, state) in results {
            self.terminal_busy.insert(id, state);
        }
    }

    /// Ask before killing panes when a busy command is running. The probe
    /// runs off-thread; `poll_pending_close_probe` applies the outcome.
    pub fn request_terminal_close(&mut self, model: &mut AppModel, action: TerminalCloseAction) {
        let pane_ids = self.terminal_close_panes(model, &action);
        if pane_ids.is_empty() {
            self.apply_terminal_close(model, action);
            return;
        }
        let rx = self.spawn_busy_probe(model, &pane_ids);
        self.pending_close_probe = Some(PendingCloseProbe {
            action,
            pane_ids,
            rx,
        });
    }

    /// Drain a finished close probe (if any) and apply its decision: close
    /// the panes when idle, otherwise show the confirmation dialog. Returns
    /// true when the UI should redraw.
    pub fn poll_pending_close_probe(&mut self, model: &mut AppModel) -> bool {
        let Some(pending) = self.pending_close_probe.as_mut() else {
            return false;
        };
        let results = match pending.rx.try_recv() {
            Ok(results) => results,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        let pane_ids = pending.pane_ids.clone();
        let action = pending.action.clone();
        self.pending_close_probe = None;
        self.apply_busy_results(results);
        let commands = self.busy_commands_for(&pane_ids);
        if commands.is_empty() {
            self.apply_terminal_close(model, action);
        } else {
            self.dialog = DialogState::ConfirmTerminalClose { action, commands };
        }
        true
    }

    pub fn apply_terminal_close(&mut self, model: &mut AppModel, action: TerminalCloseAction) {
        match action {
            TerminalCloseAction::Pane(pane_id) => {
                let Some((project_index, _, _)) =
                    model
                        .projects
                        .iter()
                        .enumerate()
                        .find_map(|(index, project)| {
                            project
                                .pane_owner(pane_id)
                                .map(|owner| (index, owner.0, owner.1))
                        })
                else {
                    return;
                };
                let project = &mut model.projects[project_index];
                project.close_terminal(pane_id);
                self.forget_terminal(pane_id);
                if model.active_project == Some(project_index) {
                    match project.active_worktree().active_terminal {
                        Some(next) => self.set_terminal_focus(next),
                        None => self.terminal_focus = None,
                    }
                }
            }
            TerminalCloseAction::Tab(tab_id) => {
                let Some(project_index) = model.projects.iter().position(|project| {
                    project
                        .worktrees
                        .iter()
                        .any(|worktree| worktree.tab_by_id(tab_id).is_some())
                }) else {
                    return;
                };
                let panes: Vec<u64> = model.projects[project_index]
                    .worktrees
                    .iter()
                    .find_map(|worktree| worktree.tab_by_id(tab_id))
                    .map(|tab| tab.panes.iter().map(|pane| pane.id).collect())
                    .unwrap_or_default();
                let project = &mut model.projects[project_index];
                project.close_terminal_tab(tab_id);
                for id in panes {
                    self.forget_terminal(id);
                }
                if model.active_project == Some(project_index) {
                    match project.active_worktree().active_terminal {
                        Some(next) => self.set_terminal_focus(next),
                        None => self.terminal_focus = None,
                    }
                }
            }
            TerminalCloseAction::Others(keep_pane) => {
                let Some(project_index) = model
                    .projects
                    .iter()
                    .position(|project| project.term_by_id(keep_pane).is_some())
                else {
                    return;
                };
                let project = &mut model.projects[project_index];
                let keep_tab = project
                    .active_worktree()
                    .tab_of_pane(keep_pane)
                    .map(|tab| tab.id);
                let doomed: Vec<u64> = project
                    .active_worktree()
                    .terminals
                    .iter()
                    .filter(|tab| Some(tab.id) != keep_tab)
                    .flat_map(|tab| tab.panes.iter().map(|pane| pane.id))
                    .collect();
                project.close_other_terminals(keep_pane);
                for id in doomed {
                    self.forget_terminal(id);
                }
                self.set_terminal_focus(keep_pane);
            }
            TerminalCloseAction::All => {
                let Some(project_index) = model.active_project else {
                    return;
                };
                let project = &mut model.projects[project_index];
                let doomed: Vec<u64> = project
                    .active_worktree()
                    .terminals
                    .iter()
                    .flat_map(|tab| tab.panes.iter().map(|pane| pane.id))
                    .collect();
                project.close_all_terminals();
                for id in doomed {
                    self.forget_terminal(id);
                }
                self.terminal_focus = None;
            }
            TerminalCloseAction::Project(index) => {
                if index >= model.projects.len() {
                    return;
                }
                let active = model.active_project == Some(index);
                // Snapshots and probes are keyed by pane id; forget the closed
                // project's panes instead of clearing every other project's
                // last complete frame.
                let doomed: Vec<u64> = model.projects[index]
                    .worktrees
                    .iter()
                    .flat_map(|worktree| worktree.terminals.iter())
                    .flat_map(|tab| tab.panes.iter().map(|pane| pane.id))
                    .collect();
                model.close_project(index);
                for id in doomed {
                    self.forget_terminal(id);
                }
                model.save_workspace();
                self.clear_terminal_cache();
                if active {
                    self.terminal_focus = None;
                }
            }
        }
    }

    fn terminal_close_panes(&self, model: &AppModel, action: &TerminalCloseAction) -> Vec<u64> {
        match action {
            TerminalCloseAction::Pane(id) => vec![*id],
            TerminalCloseAction::Tab(tab_id) => model
                .projects
                .iter()
                .flat_map(|project| project.worktrees.iter())
                .find_map(|worktree| worktree.tab_by_id(*tab_id))
                .map(|tab| tab.panes.iter().map(|pane| pane.id).collect())
                .unwrap_or_default(),
            TerminalCloseAction::Others(keep) => model
                .projects
                .iter()
                .find(|project| project.term_by_id(*keep).is_some())
                .and_then(|project| {
                    project
                        .active_worktree()
                        .tab_of_pane(*keep)
                        .map(|tab| tab.id)
                })
                .map(|keep_tab| {
                    model
                        .projects
                        .iter()
                        .find(|project| project.term_by_id(*keep).is_some())
                        .into_iter()
                        .flat_map(|project| project.active_worktree().terminals.iter())
                        .filter(|tab| tab.id != keep_tab)
                        .flat_map(|tab| tab.panes.iter().map(|pane| pane.id))
                        .collect()
                })
                .unwrap_or_default(),
            TerminalCloseAction::All => model
                .active_project()
                .map(|project| {
                    project
                        .active_worktree()
                        .terminals
                        .iter()
                        .flat_map(|tab| tab.panes.iter().map(|pane| pane.id))
                        .collect()
                })
                .unwrap_or_default(),
            TerminalCloseAction::Project(index) => model
                .projects
                .get(*index)
                .map(|project| {
                    project
                        .worktrees
                        .iter()
                        .flat_map(|worktree| worktree.terminals.iter())
                        .flat_map(|tab| tab.panes.iter().map(|pane| pane.id))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Begin the async quit guard: probe every console off-thread, then
    /// `poll_quit_probe` either shows the Quit dialog (unsaved tabs, running
    /// commands) or sets `should_quit`.
    pub fn request_quit_probe(&mut self, model: &AppModel) {
        let pane_ids: Vec<u64> = model
            .projects
            .iter()
            .flat_map(|project| project.worktrees.iter())
            .flat_map(|worktree| worktree.terminals.iter())
            .flat_map(|tab| tab.panes.iter().map(|pane| pane.id))
            .collect();
        let rx = self.spawn_busy_probe(model, &pane_ids);
        self.pending_quit_probe = Some(PendingQuitProbe { pane_ids, rx });
    }

    /// Drain a finished quit probe and apply its decision. Returns true when
    /// the UI should redraw.
    pub fn poll_quit_probe(&mut self, model: &mut AppModel) -> bool {
        let Some(pending) = self.pending_quit_probe.as_mut() else {
            return false;
        };
        let results = match pending.rx.try_recv() {
            Ok(results) => results,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        let pane_ids = pending.pane_ids.clone();
        self.pending_quit_probe = None;
        self.apply_busy_results(results);
        let commands = self.busy_commands_for(&pane_ids);
        let unsaved = model
            .projects
            .iter()
            .any(|project| project.tabs.iter().any(|tab| tab.is_dirty()));
        if unsaved || !commands.is_empty() {
            self.dialog = DialogState::Quit {
                commands,
                restart_update: false,
            };
        } else {
            model.should_quit = true;
        }
        true
    }

    pub fn clear_terminal_cache(&mut self) {
        // Drop a stale focus id from another project or its console looks
        // dead until clicked; the panel latches the new active session.
        // Snapshot cells are per pane and are the last complete frames: keep
        // them so the first draw after a switch can hold a coherent screen
        // while a TUI finishes its resize repaint. `forget_terminal` frees
        // them when the pane closes.
        self.terminal_selections.clear();
        self.terminal_search.clear();
        self.terminal_preedit.clear();
        self.terminal_wheel.clear();
        self.terminal_graphics.clear();
        self.terminal_resize.clear();
        // Keep `terminal_busy`: switching projects must not make a running
        // green ring disappear until the next 2s probe. Entries are keyed by
        // globally unique pane ids and `forget_terminal` removes closed ones.
        self.terminal_focus = None;
    }

    /// Drop cached rendering state for one closed pane (its PTY is gone).
    pub fn forget_terminal(&mut self, id: u64) {
        self.terminal_snapshots.remove(&id);
        self.terminal_selections.remove(&id);
        self.terminal_search.remove(&id);
        self.terminal_preedit.remove(&id);
        self.terminal_wheel.remove(&id);
        self.terminal_wake.remove(&id);
        self.terminal_graphics.remove(&id);
        self.terminal_busy.remove(&id);
        self.terminal_scroll_fraction.remove(&id);
        self.terminal_resize.remove(&id);
        if self.terminal_focus == Some(id) {
            self.terminal_focus = None;
        }
    }

    /// Drop per-pane state for panes the model no longer owns. The core can
    /// close panes on its own (`settle_single_files_workspace` drops an
    /// emptied Single files project outright), so call-site cleanup is not
    /// exhaustive; one retain per frame is cheap and idempotent, and keeps
    /// kitty texture caches from outliving their panes.
    pub fn prune_terminal_caches(&mut self, model: &AppModel) {
        let mut live = std::collections::HashSet::new();
        let mut live_roots = std::collections::HashSet::new();
        for project in &model.projects {
            live_roots.insert(project.root.clone());
            for worktree in &project.worktrees {
                for tab in &worktree.terminals {
                    live.extend(tab.panes.iter().map(|pane| pane.id));
                }
            }
        }
        let alive = |id: &u64| live.contains(id);
        self.terminal_snapshots.retain(|id, _| alive(id));
        self.terminal_selections.retain(|id, _| alive(id));
        self.terminal_search.retain(|id, _| alive(id));
        self.terminal_preedit.retain(|id, _| alive(id));
        self.terminal_wheel.retain(|id, _| alive(id));
        self.terminal_wake.retain(|id, _| alive(id));
        self.terminal_graphics.retain(|id, _| alive(id));
        self.terminal_busy.retain(|id, _| alive(id));
        self.terminal_scroll_fraction.retain(|id, _| alive(id));
        self.terminal_resize.retain(|id, _| alive(id));
        self.project_attention
            .retain(|root, _| live_roots.contains(root));
        if self.terminal_focus.is_some_and(|id| !alive(&id)) {
            self.terminal_focus = None;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_output_lights_marquee() {
        assert!(console_outputting(true, Some(100), None, None, false));
    }

    #[test]
    fn input_echo_does_not_light_marquee() {
        assert!(!console_outputting(true, Some(100), Some(180), None, false));
        assert!(console_outputting(true, Some(100), Some(350), None, false));
    }

    #[test]
    fn resize_repaint_does_not_light_marquee() {
        assert!(!console_outputting(true, Some(100), None, Some(300), false));
        assert!(console_outputting(true, Some(100), None, Some(700), false));
    }

    #[test]
    fn resize_keeps_an_already_hot_marquee() {
        assert!(console_outputting(true, Some(100), None, Some(300), true));
    }

    #[test]
    fn stale_output_or_idle_console_stays_dark() {
        assert!(!console_outputting(true, Some(2_500), None, None, false));
        assert!(!console_outputting(false, Some(100), None, None, false));
    }

    fn enter_event() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn preedit_event(text: &str) -> egui::Event {
        egui::Event::Ime(egui::ImeEvent::Preedit {
            text: text.to_string(),
            active_range_chars: None,
        })
    }

    fn filter_frame(rt: &mut UiRuntime, events: Vec<egui::Event>) -> (bool, Option<String>) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut enter = false;
        let mut commit = None;
        let mut output = ctx.run_ui(input, |ui| {
            rt.filter_ime_enter(ui);
            enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            commit = ui.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::Ime(egui::ImeEvent::Commit(text)) => Some(text.clone()),
                    _ => None,
                })
            });
        });
        output.textures_delta.clear();
        (enter, commit)
    }

    #[test]
    fn ime_preedit_enter_commits_instead_of_confirming() {
        let mut rt = UiRuntime::default();
        let (enter, commit) = filter_frame(&mut rt, vec![preedit_event("ce"), enter_event()]);
        assert!(!enter, "Enter must not confirm the dialog");
        assert_eq!(
            commit.as_deref(),
            Some("ce"),
            "Enter must commit the preedit text"
        );
        let (enter, _) = filter_frame(&mut rt, vec![enter_event()]);
        assert!(enter, "the next Enter confirms normally");
    }

    #[test]
    fn ime_direct_enter_strips_preedit_separators() {
        let mut rt = UiRuntime::default();
        let (enter, commit) =
            filter_frame(&mut rt, vec![preedit_event("test c c d"), enter_event()]);
        assert!(!enter, "Enter must not confirm the dialog");
        assert_eq!(
            commit.as_deref(),
            Some("testccd"),
            "IME syllable separators must not reach the text field"
        );

        // Incremental Pinyin preedits mix converted characters and remaining
        // syllables (`啊 b`); their separators must be stripped as well.
        let mut rt = UiRuntime::default();
        let (enter, commit) = filter_frame(&mut rt, vec![preedit_event("啊 b"), enter_event()]);
        assert!(!enter);
        assert_eq!(commit.as_deref(), Some("啊b"));
    }

    #[test]
    fn ime_commit_enter_is_not_a_confirm() {
        let mut rt = UiRuntime::default();
        let (enter, commit) = filter_frame(
            &mut rt,
            vec![
                preedit_event("ce"),
                egui::Event::Ime(egui::ImeEvent::Commit("测".into())),
                enter_event(),
            ],
        );
        assert!(
            !enter,
            "the Enter that commits a candidate must not confirm"
        );
        assert_eq!(
            commit.as_deref(),
            Some("测"),
            "the IME's own commit must not be replaced"
        );
    }

    #[test]
    fn plain_enter_still_confirms() {
        let mut rt = UiRuntime::default();
        let (enter, _) = filter_frame(&mut rt, vec![enter_event()]);
        assert!(enter);
    }

    fn filter_events(rt: &mut UiRuntime, events: Vec<egui::Event>) -> Vec<egui::Event> {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut kept = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            rt.filter_ime_enter(ui);
            kept = ui.input(|input| input.events.clone());
        });
        output.textures_delta.clear();
        kept
    }

    fn ikey(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn ime_commits(events: &[egui::Event]) -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                egui::Event::Ime(egui::ImeEvent::Commit(text)) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn ime_composition_drops_leaked_keys_and_text() {
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        let kept = filter_events(&mut rt, vec![preedit_event("ni hao")]);
        assert!(matches!(
            kept.as_slice(),
            [egui::Event::Ime(egui::ImeEvent::Preedit { .. })]
        ));
        assert!(rt.ime_composing);

        let kept = filter_events(
            &mut rt,
            vec![
                ikey(egui::Key::Num1, true),
                egui::Event::Text("1".into()),
                ikey(egui::Key::Space, true),
                egui::Event::Text(" ".into()),
                ikey(egui::Key::Backspace, true),
                preedit_event("ni hao"),
            ],
        );
        assert!(
            kept.iter()
                .all(|event| matches!(event, egui::Event::Ime(egui::ImeEvent::Preedit { .. }))),
            "only the IME preedit may survive composition: {kept:?}"
        );
    }

    #[test]
    fn ime_candidate_space_leak_after_commit_is_dropped_once() {
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event("ni hao")]);
        let kept = filter_events(
            &mut rt,
            vec![
                preedit_event(""),
                egui::Event::Ime(egui::ImeEvent::Commit("你好".into())),
                ikey(egui::Key::Space, true),
                egui::Event::Text(" ".into()),
                ikey(egui::Key::Space, false),
            ],
        );
        assert_eq!(ime_commits(&kept), vec!["你好"]);
        assert!(
            !kept
                .iter()
                .any(|event| matches!(event, egui::Event::Text(_))),
            "the Space that confirmed the candidate must not reach the buffer: {kept:?}"
        );
        assert!(!kept.iter().any(|event| matches!(
            event,
            egui::Event::Key {
                key: egui::Key::Space,
                pressed: true,
                ..
            }
        )));

        // A real space in a later frame is ordinary input.
        let kept = filter_events(&mut rt, vec![egui::Event::Text(" ".into())]);
        assert!(kept
            .iter()
            .any(|event| matches!(event, egui::Event::Text(text) if text == " ")));

        // A second real space in the same frame as the commit survives.
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event("ni")]);
        let kept = filter_events(
            &mut rt,
            vec![
                preedit_event(""),
                egui::Event::Ime(egui::ImeEvent::Commit("你".into())),
                ikey(egui::Key::Space, true),
                egui::Event::Text(" ".into()),
                ikey(egui::Key::Space, true),
                egui::Event::Text(" ".into()),
            ],
        );
        let spaces = kept
            .iter()
            .filter(|event| matches!(event, egui::Event::Text(text) if text == " "))
            .count();
        assert_eq!(
            spaces, 1,
            "one leaked selection space is dropped, the typed one stays"
        );
    }

    #[test]
    fn ime_raw_composition_commit_strips_separator_spaces_only() {
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event("ni hao")]);
        let kept = filter_events(
            &mut rt,
            vec![
                preedit_event(""),
                egui::Event::Ime(egui::ImeEvent::Commit("ni hao".into())),
            ],
        );
        assert_eq!(ime_commits(&kept), vec!["nihao"]);

        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event("ni hao")]);
        let kept = filter_events(
            &mut rt,
            vec![
                preedit_event(""),
                egui::Event::Ime(egui::ImeEvent::Commit("你好".into())),
            ],
        );
        assert_eq!(ime_commits(&kept), vec!["你好"]);

        // A candidate commit that includes the confirming Space must not
        // append it after the Chinese text.
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event("ni hao")]);
        let kept = filter_events(
            &mut rt,
            vec![
                preedit_event(""),
                egui::Event::Ime(egui::ImeEvent::Commit("你好 ".into())),
            ],
        );
        assert_eq!(ime_commits(&kept), vec!["你好"]);

        // Korean 2-Set commits a typed space as a composition of its own.
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event(" ")]);
        let kept = filter_events(
            &mut rt,
            vec![
                preedit_event(""),
                egui::Event::Ime(egui::ImeEvent::Commit(" ".into())),
            ],
        );
        assert_eq!(ime_commits(&kept), vec![" "]);
    }

    #[test]
    fn ime_space_after_bare_commit_is_not_swallowed() {
        // A bare Commit (number selection, direct commit, or a platform that
        // does not forward the selection Space) has no same-frame proof that
        // Space confirmed the candidate. The user's next Space is real input.
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event("ni")]);
        let kept = filter_events(
            &mut rt,
            vec![
                preedit_event(""),
                egui::Event::Ime(egui::ImeEvent::Commit("你".into())),
            ],
        );
        assert_eq!(ime_commits(&kept), vec!["你"]);
        let kept = filter_events(
            &mut rt,
            vec![
                ikey(egui::Key::Space, true),
                egui::Event::Text(" ".into()),
                ikey(egui::Key::Space, false),
            ],
        );
        assert!(
            kept.iter()
                .any(|event| matches!(event, egui::Event::Text(text) if text == " ")),
            "a real Space after a bare commit must reach the buffer: {kept:?}"
        );
        assert!(kept.iter().any(|event| matches!(
            event,
            egui::Event::Key {
                key: egui::Key::Space,
                pressed: true,
                ..
            }
        )));

        // Numeric selection followed by a real Space must also survive.
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event("ni")]);
        filter_events(
            &mut rt,
            vec![
                ikey(egui::Key::Num1, true),
                egui::Event::Ime(egui::ImeEvent::Commit("你".into())),
            ],
        );
        let kept = filter_events(&mut rt, vec![egui::Event::Text(" ".into())]);
        assert!(
            kept.iter()
                .any(|event| matches!(event, egui::Event::Text(text) if text == " ")),
            "Space after numeric selection must not be swallowed: {kept:?}"
        );

        // Escape after Preedit("") still cancels composition without closing
        // the dialog; the next Escape is a normal key.
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event("ni")]);
        let kept = filter_events(
            &mut rt,
            vec![preedit_event(""), ikey(egui::Key::Escape, true)],
        );
        assert!(!kept.iter().any(|event| matches!(
            event,
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            }
        )));
        let kept = filter_events(&mut rt, vec![ikey(egui::Key::Escape, true)]);
        assert!(kept.iter().any(|event| matches!(
            event,
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            }
        )));

        // Switching the input source mid-composition clears winit's marked
        // text without an event; ordinary typing must not be swallowed.
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        filter_events(&mut rt, vec![preedit_event("ni hao")]);
        let kept = filter_events(&mut rt, vec![egui::Event::Text("a".into())]);
        assert!(
            kept.iter()
                .any(|event| matches!(event, egui::Event::Text(text) if text == "a")),
            "plain typing after a silent composition end must pass through"
        );
        assert!(!rt.ime_composing);
        assert!(rt.ime_preedit.is_empty());
        // And the next Enter is a real Enter.
        let kept = filter_events(&mut rt, vec![ikey(egui::Key::Enter, true)]);
        assert!(kept.iter().any(|event| matches!(
            event,
            egui::Event::Key {
                key: egui::Key::Enter,
                pressed: true,
                ..
            }
        )));
    }

    #[test]
    fn losing_ime_focus_drops_a_stale_composition() {
        // Frame N: a text field holds IME focus and the IME reports a preedit.
        let mut rt = UiRuntime {
            ime_focus_seen: true,
            ..UiRuntime::default()
        };
        let (enter, _) = filter_frame(&mut rt, vec![preedit_event("ce")]);
        assert!(!enter);
        assert!(rt.ime_composing);

        // Frame N+1: the focused surface is gone. winit cleared its marked
        // text without an event egui can see, so the Enter must be a real
        // confirm and must not commit the stale preedit.
        rt.ime_focus_seen = false;
        let (enter, commit) = filter_frame(&mut rt, vec![enter_event()]);
        assert!(enter, "a stale preedit must not swallow the next Enter");
        assert_eq!(commit, None, "a stale preedit must not be committed");
        assert!(!rt.ime_composing);
        assert!(rt.ime_preedit.is_empty());
    }

    #[test]
    fn background_attention_prefers_failed_over_completed() {
        let mut rt = UiRuntime::default();
        let root = std::path::PathBuf::from("/tmp/attention-demo");
        rt.note_background_terminal_exit(&root, Some(0), false);
        assert_eq!(rt.project_attention.get(&root), None);
        rt.note_background_terminal_exit(&root, Some(0), true);
        assert_eq!(
            rt.project_attention.get(&root).copied(),
            Some(ProjectAttention::Completed)
        );
        rt.note_background_terminal_exit(&root, Some(101), false);
        assert_eq!(
            rt.project_attention.get(&root).copied(),
            Some(ProjectAttention::Failed)
        );
        // Subsequent zero exit does not downgrade an unread failure.
        rt.note_background_terminal_exit(&root, Some(0), true);
        assert_eq!(
            rt.project_attention.get(&root).copied(),
            Some(ProjectAttention::Failed)
        );
        rt.clear_project_attention(&root);
        assert_eq!(rt.project_attention.get(&root), None);
    }
}
