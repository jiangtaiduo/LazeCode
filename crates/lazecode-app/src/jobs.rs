use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use lazecode_core::{
    AppModel, Command, DiffSource, DiffViewMode, ProjectState, Settings, TabKind, ToastKind,
};
use lazecode_fs::SearchHit;
use lazecode_git::{BranchInfo, CommitDetails, CommitInfo, FileDiff, LogOptions, RepoSnapshot};
use lazecode_terminal::Notifier;
use lazecode_ui::UiRuntime;

/// Mixed file/folder picker for "Open": NSOpenPanel is the only chooser that
/// returns either a directory or several files.
#[cfg(target_os = "macos")]
fn pick_open_paths() -> Vec<PathBuf> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSString;

    unsafe {
        let panel: *mut AnyObject = msg_send![objc2::class!(NSOpenPanel), openPanel];
        if panel.is_null() {
            return Vec::new();
        }
        let _: () = msg_send![panel, setCanChooseFiles: true];
        let _: () = msg_send![panel, setCanChooseDirectories: true];
        let _: () = msg_send![panel, setAllowsMultipleSelection: true];
        let title = NSString::from_str("Open");
        let _: () = msg_send![panel, setTitle: &*title];
        // NSModalResponseOK == 1.
        let response: isize = msg_send![panel, runModal];
        if response != 1 {
            return Vec::new();
        }
        let urls: *mut AnyObject = msg_send![panel, URLs];
        if urls.is_null() {
            return Vec::new();
        }
        let count: usize = msg_send![urls, count];
        let mut paths = Vec::with_capacity(count);
        for index in 0..count {
            let url: *mut AnyObject = msg_send![urls, objectAtIndex: index];
            if url.is_null() {
                continue;
            }
            let path: *mut AnyObject = msg_send![url, path];
            if path.is_null() {
                continue;
            }
            let utf8: *const std::ffi::c_char = msg_send![path, UTF8String];
            if !utf8.is_null() {
                paths.push(PathBuf::from(
                    std::ffi::CStr::from_ptr(utf8)
                        .to_string_lossy()
                        .into_owned(),
                ));
            }
        }
        paths
    }
}

#[cfg(not(target_os = "macos"))]
fn pick_open_paths() -> Vec<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Open")
        .pick_files()
        .unwrap_or_default()
}

mod apply;
mod execute;
mod refresh;

/// Commit count loaded per log page. Small enough for a snappy first frame,
/// big enough that a repo rarely needs more than a couple of pages.
const LOG_PAGE_SIZE: usize = 300;

/// Build `gix` options for one page of a filtered log; `offset` re-walks from
/// the same tips so layout stays prefix-stable.
fn log_options_from_query(
    query: &lazecode_core::LogQuery,
    job_root: &std::path::Path,
    limit: usize,
    offset: usize,
) -> LogOptions {
    let head_ancestors = if query.all_refs || !query.branch.trim().is_empty() {
        // Only meaningful when history carries non-HEAD commits; cheap walk.
        lazecode_git::head_ancestors(job_root)
    } else {
        None
    };
    let since = match query.date {
        lazecode_core::DatePreset::All => (query.since > 0).then_some(query.since),
        lazecode_core::DatePreset::Today => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            Some(now - (now % 86400))
        }
        lazecode_core::DatePreset::Week => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            Some(now.saturating_sub(7 * 86400))
        }
        lazecode_core::DatePreset::Month => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            Some(now.saturating_sub(30 * 86400))
        }
    };
    let has_branch = !query.branch.trim().is_empty();
    LogOptions {
        limit: limit + offset,
        first_parent: query.first_parent,
        no_merges: query.no_merges,
        topo_order: query.topo_order,
        author: (!query.author.trim().is_empty()).then(|| query.author.clone()),
        since,
        path: (!query.path.trim().is_empty()).then(|| query.path.clone()),
        all_refs: query.all_refs && !has_branch,
        branch: has_branch.then(|| query.branch.trim().to_string()),
        head_ancestors,
        range_walk: false,
    }
}

/// Stable key so unrelated filter edits don't clobber the in-flight dedup.
fn log_query_fingerprint(query: &lazecode_core::LogQuery) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}",
        query.branch,
        query.author,
        query.path,
        query.date as u8,
        query.since,
        query.all_refs,
        query.first_parent,
        query.no_merges,
        query.topo_order,
    )
}

/// Compact payload fingerprint for job keys. Mutating commands with different
/// payloads must not be silently deduplicated by `spawn`.
fn payload_hash<T: std::hash::Hash>(value: &T) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(value, &mut hasher);
    std::hash::Hasher::finish(&hasher)
}

/// Save keys are scoped per path so concurrent writes to the same file never
/// race on disk or trip each other's `disk_stamp` conflict check.
fn save_key(path: &std::path::Path) -> String {
    format!("save:{}", path.display())
}

fn commit_key(
    root: &std::path::Path,
    paths: &[String],
    excluded: &[String],
    message: &str,
    amend: bool,
) -> String {
    format!(
        "commit:{}:{}",
        root.display(),
        payload_hash(&(paths, excluded, message, amend))
    )
}

fn commit_paths_key(root: &std::path::Path, paths: &[String], message: &str) -> String {
    format!(
        "commit-paths:{}:{}",
        root.display(),
        payload_hash(&(paths, message))
    )
}

fn delete_branch_key(root: &std::path::Path, name: &str, force: bool) -> String {
    format!("delete-branch:{}:{name}:{force}", root.display())
}

fn remote_add_key(root: &std::path::Path, name: &str, url: &str) -> String {
    format!(
        "remote-add:{}:{}:{}",
        root.display(),
        name,
        payload_hash(&url)
    )
}

fn replace_key(root: &std::path::Path, query: &str, replacement: &str, options: &str) -> String {
    format!(
        "replace-in-files:{}:{}",
        root.display(),
        payload_hash(&(query, replacement, options))
    )
}

fn amend_message_key(root: &std::path::Path, message: &str) -> String {
    format!("amend_msg:{}:{}", root.display(), payload_hash(&message))
}

pub enum JobResult {
    ProjectLoaded {
        path: PathBuf,
        result: Result<Box<ProjectState>, String>,
    },
    CloneFinished {
        dest: PathBuf,
        result: Result<(), String>,
    },
    TreeLoaded {
        root: PathBuf,
        tree: lazecode_fs::tree::FileTree,
    },
    GitRefreshed {
        root: PathBuf,
        result: Result<RepoSnapshot, String>,
    },
    CmpSessionLoaded {
        root: PathBuf,
        from: String,
        to: String,
        local: bool,
        result: Result<Vec<lazecode_git::CompareFile>, String>,
    },
    LogLoaded {
        root: PathBuf,
        branch: Option<String>,
        query: lazecode_core::LogQuery,
        /// Page offset this job loaded (0 = fresh full query).
        offset: usize,
        result: Result<Vec<CommitInfo>, String>,
    },
    BranchesLoaded {
        root: PathBuf,
        result: Option<Vec<BranchInfo>>,
        tags: Option<Vec<String>>,
        worktrees: Option<Vec<lazecode_git::WorktreeInfo>>,
        remotes: Option<Vec<lazecode_git::RemoteInfo>>,
    },
    CommitDetails {
        root: PathBuf,
        id: String,
        result: Result<Box<CommitDetails>, String>,
    },
    /// Git-log multi-selection detail list. `key` is the selection signature;
    /// results whose key no longer matches the current selection are dropped.
    CommitRangeDetails {
        root: PathBuf,
        key: String,
        result: Result<Vec<lazecode_git::CompareFile>, String>,
    },
    DiffLoaded {
        root: PathBuf,
        source: DiffSource,
        result: Result<FileDiff, String>,
    },
    SearchDone {
        root: PathBuf,
        request_id: u64,
        query: String,
        result: Result<Vec<SearchHit>, String>,
    },
    OpDone {
        root: PathBuf,
        message: String,
        ok: bool,
        refresh: bool,
        reload_files: bool,
        clear_commit_message: bool,
    },
    /// A safe `git branch -d` was rejected because the branch is not merged;
    /// the UI should show the explicit force-delete confirmation.
    BranchDeleteNeedsForce { root: PathBuf, name: String },
    /// 文件更改已回滚：除常规刷新外，还要关闭已不存在文件的编辑器标签
    /// （对齐稳定版：新增/未跟踪文件回滚后关闭标签页）。`failed` 列出
    /// 未能回滚的路径，成功子集仍要关闭标签。
    Discarded {
        root: PathBuf,
        paths: Vec<String>,
        failed: Vec<String>,
        message: String,
    },
    /// Untracked working-tree items moved to system Trash in the background
    /// with Local History & workspace Undo snapshots captured beforehand.
    UntrackedDeleted {
        root: PathBuf,
        abs_paths: Vec<PathBuf>,
        deleted_items: Vec<lazecode_core::DeletedSnapshot>,
        local_history_id: Option<u64>,
        failed: Vec<String>,
        message: String,
    },
    /// Multi-file edit (ReplaceInFiles or LSP Rename) finished in the background
    /// and carries composite before/after snapshots for workspace Undo/Redo.
    MultiFileEditDone {
        root: PathBuf,
        history_kind: lazecode_core::HistoryActionKind,
        label: String,
        files: Vec<lazecode_core::MultiFileEditSnapshot>,
        message: String,
        ok: bool,
        refresh: bool,
        sync_open_buffers: bool,
    },
    /// 分支比较整单回填（按 root+refs+paths 匹配 UiState 缓存；root 防
    /// 跨项目同名分支错配）。
    CompareBranchesLoaded {
        root: PathBuf,
        left: String,
        right: String,
        left_path: String,
        right_path: String,
        result: Result<lazecode_git::CompareBranches, String>,
    },
    /// 某一侧「Load More」的提交列表回填。
    CompareBranchesCommits {
        root: PathBuf,
        side: u8,
        exclude: String,
        include: String,
        result: Result<(Vec<lazecode_git::CommitInfo>, bool), String>,
    },
    /// 详情列文件清单回填（root+key 匹配）。
    CompareFilesLoaded {
        root: PathBuf,
        key: String,
        result: Result<Vec<lazecode_git::CompareFile>, String>,
    },
    Saved {
        root: PathBuf,
        path: PathBuf,
        revision: u64,
        expected_stamp: DiskStamp,
        wrote_stamp: DiskStamp,
        result: Result<(), String>,
    },
    RepositoryVersionLoaded {
        root: PathBuf,
        path: String,
        label: String,
        result: Result<Vec<u8>, String>,
    },
    WorktreeAdded {
        project_root: PathBuf,
        name: String,
        /// Checkout path plus the fully loaded tree/Git/watcher state. The
        /// worker owns the scan so attaching a worktree cannot stall the UI.
        result: Result<(PathBuf, Box<lazecode_core::WorktreeState>), String>,
    },
    WorktreeRemoved {
        project_root: PathBuf,
        name: String,
        result: Result<(), String>,
    },
    /// Snapshot taken off the UI thread before removing a worktree. The
    /// dialog (or the removal job) is decided by `apply` on the UI thread.
    WorktreeRemoveChecked {
        project_root: PathBuf,
        name: String,
        worktree_path: PathBuf,
        force: bool,
        /// Number of local changes, or the explicit reason the check failed.
        result: Result<usize, String>,
    },
    /// Three-way conflict content for the Resolve dialog, loaded off-thread.
    ConflictContentLoaded {
        root: PathBuf,
        path: String,
        result: Result<lazecode_git::MergeFile3Way, String>,
    },
}

pub struct JobCompletion {
    pub key: String,
    pub result: JobResult,
}

const JOB_QUEUE_CAPACITY: usize = 128;
const JOB_WORKERS: usize = 8;

/// Bounded work item: a burst of searches or SaveAll must not create an
/// unbounded number of threads or result messages.
type QueuedJob = (String, Box<dyn FnOnce() -> JobResult + Send>);

/// A job that could not be submitted to the bounded worker channel. `name`
/// is kept for the retry log; the closure is owned until it finally runs.
type DeferredJob = (String, &'static str, Box<dyn FnOnce() -> JobResult + Send>);

/// Shared metadata identity of a file, including the load-time baseline kept
/// on `FileTab`. Reuses the core type so save jobs and tabs compare the same
/// value without conversions.
pub type DiskStamp = Option<lazecode_core::model::DiskStamp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpawnStatus {
    Queued,
    Deferred,
    Duplicate,
    Disconnected,
}

struct PendingSave {
    root: PathBuf,
    data: SaveData,
    revision: u64,
}

fn panicked_result() -> JobResult {
    JobResult::OpDone {
        root: PathBuf::new(),
        message: "background task panicked".to_string(),
        ok: false,
        refresh: false,
        reload_files: false,
        clear_commit_message: false,
    }
}

pub struct JobQueue {
    pub rx: Receiver<JobCompletion>,
    submit_tx: Sender<QueuedJob>,
    in_flight: HashSet<String>,
    deferred_keys: HashSet<String>,
    in_flight_saves: HashMap<PathBuf, u64>,
    pending_saves: HashMap<PathBuf, PendingSave>,
    pending_git: HashSet<PathBuf>,
    /// Worktrees whose reload was requested mid-scan; re-queued when the running
    /// scan completes so watcher bursts coalesce.
    pending_trees: HashSet<PathBuf>,
    /// Files whose dirty buffer raced an external write. Auto-save is held
    /// back and the warning is reported once until Save/Reload resolves it.
    conflicts: HashSet<PathBuf>,
    /// Log/branch refreshes requested while the same query was in flight.
    /// Dropping these would leave the panel showing pre-op data.
    pending_log: HashSet<(PathBuf, usize)>,
    pending_branches: HashSet<PathBuf>,
    /// Diff/compare refreshes requested while the same key was in flight.
    /// Without these, an operation that lands mid-load can leave the old
    /// pre-operation content painted forever.
    pending_diffs: HashSet<String>,
    pending_compare_local: HashSet<String>,
    /// Cancel flags for the latest find-in-files per worktree, so rapid typing
    search_cancels: HashMap<PathBuf, (u64, Arc<AtomicBool>)>,
    /// Work that could not be handed to a worker because the bounded submit
    /// channel was full. Retried on the next UI poll instead of vanishing.
    deferred: Vec<DeferredJob>,
    /// Failures that need a model/runtime update (toast, state rollback) but
    /// have no worker completion to apply.
    failed_results: Vec<JobResult>,
    /// Deterministic submission failure for the queue-deficit regression
    /// tests; never set outside tests.
    #[cfg(test)]
    fail_next_spawn: bool,
    #[cfg(test)]
    fail_next_spawn_disconnected: bool,
}

impl JobQueue {
    pub fn new(notifier: Arc<dyn Notifier>) -> Self {
        let (result_tx, rx) = crossbeam_channel::bounded(JOB_QUEUE_CAPACITY);
        let (submit_tx, submit_rx) = crossbeam_channel::bounded::<QueuedJob>(JOB_QUEUE_CAPACITY);
        for index in 0..JOB_WORKERS {
            let worker_rx = submit_rx.clone();
            let worker_tx = result_tx.clone();
            let worker_notifier = notifier.clone();
            if let Err(err) = std::thread::Builder::new()
                .name(format!("lazecode-job-{index}"))
                .spawn(move || {
                    while let Ok((key, job)) = worker_rx.recv() {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                            .unwrap_or_else(|_| panicked_result());
                        let _ = worker_tx.send(JobCompletion { key, result });
                        worker_notifier.notify();
                    }
                })
            {
                log::error!("cannot start job worker {index}: {err}");
            }
        }
        Self {
            rx,
            submit_tx,
            in_flight: HashSet::new(),
            deferred_keys: HashSet::new(),
            in_flight_saves: HashMap::new(),
            pending_saves: HashMap::new(),
            pending_git: HashSet::new(),
            pending_trees: HashSet::new(),
            conflicts: HashSet::new(),
            pending_log: HashSet::new(),
            pending_branches: HashSet::new(),
            pending_diffs: HashSet::new(),
            pending_compare_local: HashSet::new(),
            search_cancels: HashMap::new(),
            deferred: Vec::new(),
            failed_results: Vec::new(),
            #[cfg(test)]
            fail_next_spawn: false,
            #[cfg(test)]
            fail_next_spawn_disconnected: false,
        }
    }

    /// Re-submit work that was rejected by the bounded channel. Called from
    /// the UI's job poll, so retries are naturally throttled to frame rate.
    pub(crate) fn retry_deferred(&mut self) -> bool {
        if self.deferred.is_empty() {
            return false;
        }
        let deferred = std::mem::take(&mut self.deferred);
        self.deferred_keys.clear();
        let mut retried = false;
        for (key, name, job) in deferred {
            if self.in_flight.contains(&key) || self.deferred_keys.contains(&key) {
                // An equal-key job is already running or re-queued; its
                // completion is the answer to this request too.
                continue;
            }
            match self.submit_tx.try_send((key.clone(), job)) {
                Ok(()) => {
                    self.in_flight.insert(key);
                    retried = true;
                }
                Err(crossbeam_channel::TrySendError::Full(queued)) => {
                    self.deferred_keys.insert(key.clone());
                    self.deferred.push((key, name, queued.1));
                }
                Err(err) => log::error!("cannot retry {name} for {key}: {err}"),
            }
        }
        retried
    }

    /// Queue a failure that must be surfaced through the normal result path.
    pub(crate) fn report_failure(&mut self, result: JobResult) {
        self.failed_results.push(result);
    }

    /// Apply the failures recorded by `report_failure` on the UI thread.
    pub(crate) fn apply_failures(&mut self, model: &mut AppModel, runtime: &mut UiRuntime) -> bool {
        if self.failed_results.is_empty() {
            return false;
        }
        // Take the queue first: applying a failure may queue more work.
        let failures = std::mem::take(&mut self.failed_results);
        for result in failures {
            self.apply(
                model,
                runtime,
                JobCompletion {
                    key: String::new(),
                    result,
                },
            );
        }
        true
    }

    /// True while a save for this exact path is queued, deferred, or running.
    pub fn is_saving(&self, path: &std::path::Path) -> bool {
        let key = save_key(path);
        self.in_flight.contains(&key)
            || self.deferred_keys.contains(&key)
            || self.pending_saves.contains_key(path)
    }

    /// Record that `path` changed externally under a dirty buffer. Auto-save
    /// must not overwrite the external content before the user decides.
    pub fn mark_conflict(&mut self, path: &std::path::Path) {
        self.conflicts.insert(path.to_path_buf());
    }

    /// The user saved or reloaded the file; release the conflict hold.
    pub fn clear_conflict(&mut self, path: &std::path::Path) {
        self.conflicts.remove(path);
    }

    pub fn is_conflicted(&self, path: &std::path::Path) -> bool {
        self.conflicts.contains(path)
    }

    /// Revision of the newest save already queued, deferred, or running for `path`.
    pub fn saving_revision(&self, path: &std::path::Path) -> Option<u64> {
        self.pending_saves
            .get(path)
            .map(|pending| pending.revision)
            .or_else(|| self.in_flight_saves.get(path).copied())
    }

    /// Test helper: true while any key is in flight. Production quit checks
    /// `has_pending_work()`, which also covers deferred and failed results.
    #[cfg(test)]
    pub fn has_in_flight(&self) -> bool {
        !self.in_flight.is_empty()
    }

    /// Includes work that was rejected by the bounded submit channel and is
    /// waiting for retry; quitting would otherwise silently drop it.
    pub fn has_pending_work(&self) -> bool {
        !self.in_flight.is_empty()
            || !self.deferred.is_empty()
            || !self.pending_saves.is_empty()
            || !self.failed_results.is_empty()
    }

    /// Disk identity captured when a save is queued. A mismatch at job start
    /// means another process wrote the file in between and the save must not
    /// silently overwrite it.
    pub fn disk_stamp(path: &std::path::Path) -> DiskStamp {
        lazecode_core::model::DiskStamp::read(path)
    }

    /// Queue a buffer save without blocking the UI thread on fsync.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn queue_save(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        text: String,
        encoding: Option<&'static encoding_rs::Encoding>,
        eol: lazecode_fs::Eol,
        bom: bool,
        revision: u64,
        disk_stamp: DiskStamp,
    ) {
        self.queue_save_with_history(
            root, path, text, encoding, eol, bom, revision, disk_stamp, None,
        );
    }

    /// Queue a buffer save and record its diff into `history_store` once written.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_save_with_history(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        text: String,
        encoding: Option<&'static encoding_rs::Encoding>,
        eol: lazecode_fs::Eol,
        bom: bool,
        revision: u64,
        disk_stamp: DiskStamp,
        history_store: Option<lazecode_core::LocalHistoryStore>,
    ) {
        let data = SaveData {
            text,
            encoding,
            eol,
            bom,
            disk_stamp,
            history_store,
        };
        let key = save_key(&path);
        if self.in_flight.contains(&key) || self.deferred_keys.contains(&key) {
            self.pending_saves.insert(
                path,
                PendingSave {
                    root,
                    data,
                    revision,
                },
            );
            return;
        }
        self.dispatch_save(root, path, data, revision);
    }

    pub(crate) fn dispatch_save(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        data: SaveData,
        revision: u64,
    ) {
        let key = save_key(&path);
        let job_path = path.clone();
        let failure_root = root.clone();
        let failure_path = path.clone();
        let expected_stamp = data.disk_stamp;
        let history_store = data.history_store;
        let status = self.spawn("save", key, move || {
            let current = Self::disk_stamp(&job_path);
            if current != expected_stamp {
                return JobResult::Saved {
                    root,
                    path: job_path,
                    revision,
                    expected_stamp,
                    wrote_stamp: current,
                    result: Err("file changed on disk while the save was pending".into()),
                };
            }
            let before_bytes = if history_store.is_some() {
                lazecode_core::LocalHistoryStore::capture_disk_bytes(&job_path)
            } else {
                None
            };
            let result = lazecode_fs::file::write_text_file_preserving_link(
                &job_path,
                &data.text,
                data.encoding,
                data.eol,
                data.bom,
            )
            .map_err(|err| err.to_string());
            let wrote_stamp = if result.is_ok() {
                if let Some(store) = history_store {
                    let after_bytes = std::fs::read(&job_path).ok();
                    let rel = store.rel_path(&job_path);
                    let _ = store.record(
                        lazecode_core::HistoryActionKind::Save,
                        rel.clone(),
                        vec![
                            lazecode_core::local_history::PendingHistoryChange::for_bytes(
                                rel,
                                None,
                                before_bytes,
                                after_bytes,
                            ),
                        ],
                    );
                }
                Self::disk_stamp(&job_path)
            } else {
                None
            };
            JobResult::Saved {
                root,
                path: job_path,
                revision,
                expected_stamp,
                wrote_stamp,
                result,
            }
        });
        match status {
            SpawnStatus::Queued | SpawnStatus::Deferred => {
                self.in_flight_saves.insert(path, revision);
            }
            SpawnStatus::Duplicate => {}
            SpawnStatus::Disconnected => {
                self.report_failure(JobResult::Saved {
                    root: failure_root,
                    path: failure_path,
                    revision,
                    expected_stamp,
                    wrote_stamp: None,
                    result: Err("save worker channel is disconnected".into()),
                });
            }
        }
    }

    fn spawn(
        &mut self,
        name: &'static str,
        key: String,
        job: impl FnOnce() -> JobResult + Send + 'static,
    ) -> SpawnStatus {
        if self.in_flight.contains(&key) || self.deferred_keys.contains(&key) {
            log::debug!("dropping duplicate {name} job for {key}");
            return SpawnStatus::Duplicate;
        }
        #[cfg(test)]
        {
            if self.fail_next_spawn_disconnected {
                self.fail_next_spawn_disconnected = false;
                return SpawnStatus::Disconnected;
            }
            if self.fail_next_spawn {
                self.fail_next_spawn = false;
                self.deferred_keys.insert(key.clone());
                self.deferred.push((key, name, Box::new(job)));
                return SpawnStatus::Deferred;
            }
        }
        match self.submit_tx.try_send((key.clone(), Box::new(job))) {
            Ok(()) => {
                self.in_flight.insert(key);
                SpawnStatus::Queued
            }
            Err(crossbeam_channel::TrySendError::Full(queued)) => {
                log::warn!("job queue full, deferring {name} for {key}");
                self.deferred_keys.insert(key.clone());
                self.deferred.push((key, name, queued.1));
                SpawnStatus::Deferred
            }
            Err(crossbeam_channel::TrySendError::Disconnected(_)) => {
                log::error!("cannot submit {name} for {key}: worker channel disconnected");
                SpawnStatus::Disconnected
            }
        }
    }
}

pub(crate) struct SaveData {
    text: String,
    encoding: Option<&'static encoding_rs::Encoding>,
    eol: lazecode_fs::Eol,
    bom: bool,
    pub(crate) disk_stamp: DiskStamp,
    pub(crate) history_store: Option<lazecode_core::LocalHistoryStore>,
}

/// Move only the selected local changes to `target` using a temporary shelf.
/// Refuses to proceed if other local changes exist, so the target checkout
/// cannot silently carry them across; restores the selected changes on the
/// original branch if checkout fails.
fn cherry_pick_selected_changes(
    root: &std::path::Path,
    paths: &[String],
    target: &str,
) -> anyhow::Result<String> {
    let target = target.trim();
    if target.is_empty() {
        anyhow::bail!("target branch is empty");
    }
    if paths.is_empty() {
        anyhow::bail!("no changes selected");
    }
    let snapshot = lazecode_git::snapshot(root)?;
    let Some(current) = snapshot.branch.clone() else {
        anyhow::bail!("cannot cherry-pick while HEAD is detached");
    };
    if current == target {
        anyhow::bail!("already on branch '{target}'");
    }
    let selected: std::collections::BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let changed: std::collections::BTreeSet<&str> = snapshot
        .changes
        .iter()
        .map(|change| change.path.as_str())
        .collect();
    if changed.is_empty() {
        anyhow::bail!("no local changes to cherry-pick");
    }
    if let Some(path) = changed.iter().find(|path| !selected.contains(**path)) {
        anyhow::bail!(
            "unselected local change would be carried to '{target}': {path}; \
             commit, stash, or include it first"
        );
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let temp = format!("lazecode-cherry-pick-{stamp}");
    let shelf_exists = |name: &str| {
        lazecode_git::shelf_list(root)
            .map(|shelves| shelves.iter().any(|shelf| shelf.name == name))
            .unwrap_or(false)
    };
    if shelf_exists(&temp) {
        anyhow::bail!("temporary shelf '{temp}' already exists; nothing was moved");
    }
    // Shelve first: this reverts exactly the selected paths, leaving a clean
    // worktree for the target checkout.
    if let Err(err) = lazecode_git::shelf_save_paths(root, &temp, paths) {
        if !shelf_exists(&temp) {
            return Err(anyhow::anyhow!(
                "could not prepare selected changes: {err}; nothing was moved"
            ));
        }
        // `shelf_save_paths` writes the shelf before retracting the paths. If
        // a retraction failed midway, the shelf is the only complete copy of
        // the selection; try to put it back instead of claiming nothing moved.
        return Err(match shelf_restore_scoped(root, &temp, None, None, true) {
            Ok(()) => anyhow::anyhow!(
                "could not prepare selected changes: {err}; changes restored on '{current}'"
            ),
            Err(restore_err) => anyhow::anyhow!(
                "could not prepare selected changes: {err}; also failed to restore them: \
                 {restore_err} (shelf '{temp}' was kept)"
            ),
        });
    }
    if let Err(err) = lazecode_git::checkout_branch(root, target) {
        let restore = shelf_restore_scoped(root, &temp, None, None, true);
        return Err(match restore {
            Ok(()) => {
                anyhow::anyhow!(
                    "cannot check out '{target}': {err}; changes restored on '{current}'"
                )
            }
            Err(restore_err) => anyhow::anyhow!(
                "cannot check out '{target}': {err}; also failed to restore changes on \
                 '{current}': {restore_err} (shelf '{temp}' was kept)"
            ),
        });
    }
    match shelf_restore_scoped(root, &temp, None, None, true) {
        Ok(()) => Ok(format!(
            "Moved selected changes from '{current}' onto '{target}' (uncommitted)"
        )),
        Err(err) => Err(anyhow::anyhow!(
            "changes were moved to '{target}' but applying them did not complete cleanly: \
             {err}; inspect the worktree and shelf '{temp}'"
        )),
    }
}

/// Restore a shelf (all or `paths` only) into `target_list` (created if
/// absent); `delete_after` removes the shelf entry on success.
fn shelf_restore_scoped(
    root: &std::path::Path,
    name: &str,
    paths: Option<&[String]>,
    target_list: Option<&str>,
    delete_after: bool,
) -> anyhow::Result<()> {
    match paths {
        Some(selected) => lazecode_git::shelf_restore_partial(root, name, selected)?,
        None => lazecode_git::shelf_restore(root, name, false)?,
    }
    if let Some(list) = target_list {
        let mut lists = lazecode_git::Changelists::open(root);
        if !lists.lists().iter().any(|existing| existing == list) {
            lists.create_list(list)?;
        }
        let assigned = match paths {
            Some(selected) => selected.to_vec(),
            None => lazecode_git::shelf_files(root, name)?,
        };
        lists.assign_many(&assigned, list)?;
    }
    if delete_after {
        lazecode_git::shelf_delete(root, name)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lazecode_core::UiState;

    struct NoopNotifier;

    impl Notifier for NoopNotifier {
        fn notify(&self) {}
    }

    fn empty_model() -> AppModel {
        AppModel {
            settings: Settings::default(),
            projects: Vec::new(),
            active_project: None,
            ui: UiState::default(),
            toasts: Vec::new(),
            recent: Vec::new(),
            recent_files: Vec::new(),
            commands: Vec::new(),
            notifier: None,
            lsp: lazecode_core::LspManager::new(true, None),
            should_quit: false,
            version: "test",
            favorite_branches: HashSet::new(),
            git_cmd_log: Vec::new(),
        }
    }

    fn run_and_apply(queue: &mut JobQueue, completion: JobCompletion) {
        let mut model = empty_model();
        let mut runtime = UiRuntime::default();
        queue.apply(&mut model, &mut runtime, completion);
    }

    #[test]
    fn completed_save_and_op_jobs_release_their_keys() {
        let mut queue = JobQueue::new(Arc::new(NoopNotifier));

        queue.spawn("test-save", "save:/tmp/a".into(), || JobResult::Saved {
            root: PathBuf::new(),
            path: PathBuf::from("/tmp/a"),
            revision: 0,
            expected_stamp: None,
            wrote_stamp: None,
            result: Ok(()),
        });
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        run_and_apply(&mut queue, completion);
        assert!(!queue.in_flight.contains("save:/tmp/a"));

        queue.spawn("test-op", "commit:/repo".into(), || JobResult::OpDone {
            root: PathBuf::new(),
            message: "ok".into(),
            ok: true,
            refresh: false,
            reload_files: false,
            clear_commit_message: false,
        });
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        run_and_apply(&mut queue, completion);
        assert!(!queue.in_flight.contains("commit:/repo"));
    }

    #[test]
    fn panicking_job_releases_its_key() {
        let mut queue = JobQueue::new(Arc::new(NoopNotifier));
        queue.spawn("test-panic", "git:/repo".into(), || panic!("boom"));
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        run_and_apply(&mut queue, completion);
        assert!(!queue.in_flight.contains("git:/repo"));
    }
    #[test]
    fn refresh_log_spawns_and_completes_job() {
        let mut queue = JobQueue::new(Arc::new(NoopNotifier));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        queue.refresh_log(root.clone(), lazecode_core::LogQuery::default(), 0);
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("refresh_log should produce completion");
        let key = completion.key.clone();
        let mut model = empty_model();
        let mut project = ProjectState::open(root, &Settings::default(), None).unwrap();
        project.log_paging = true;
        model.projects.push(project);
        model.active_project = Some(0);
        let mut runtime = UiRuntime::default();
        queue.apply(&mut model, &mut runtime, completion);
        assert!(!queue.in_flight.contains(&key));
        assert!(!model.projects[0].log.is_empty());
        assert!(!model.projects[0].log_paging);
    }
    fn temp_repo(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lazecode-app-{name}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let remote = root.with_extension("remote.git");
        std::process::Command::new("git")
            .args([
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                remote.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        (root, remote)
    }

    fn git_ok(root: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn commit(repo: &std::path::Path, file: &str, text: &str, message: &str) {
        std::fs::write(repo.join(file), text).unwrap();
        git_ok(repo, &["add", "."]);
        git_ok(repo, &["commit", "-q", "-m", message]);
    }

    fn open_command_model(root: &std::path::Path) -> (AppModel, UiRuntime, JobQueue) {
        let settings = Settings::default();
        let notifier: Arc<dyn Notifier> = Arc::new(NoopNotifier);
        let mut model = empty_model();
        model.settings = settings.clone();
        let project = ProjectState::open(root.to_path_buf(), &settings, Some(notifier.clone()))
            .expect("open project");
        model.projects.push(project);
        model.active_project = Some(0);
        let queue = JobQueue::new(notifier);
        (model, UiRuntime::default(), queue)
    }

    fn run_command(
        queue: &mut JobQueue,
        model: &mut AppModel,
        runtime: &mut UiRuntime,
        command: Command,
    ) {
        queue.execute(model, runtime, command);
        while !queue.in_flight.is_empty() {
            // Worktree adds load their tree/Git snapshot in the worker. On a
            // busy CI box several parallel Git fixtures can stretch this well
            // past a minute, so do not turn machine load into a flaky failure.
            let completion = queue
                .rx
                .recv_timeout(std::time::Duration::from_secs(300))
                .expect("job completion");
            queue.apply(model, runtime, completion);
        }
    }

    #[test]
    fn fetch_all_command_updates_remote_tracking() {
        let (root, remote) = temp_repo("fetch");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        git_ok(
            &root,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git_ok(&root, &["push", "-q", "-u", "origin", "main"]);

        let other = root.with_extension("other");
        git_ok(
            &root,
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        git_ok(&other, &["config", "user.name", "Other"]);
        git_ok(&other, &["config", "user.email", "other@e"]);
        commit(&other, "b.txt", "two\n", "remote two");
        let remote_head = git_ok(&other, &["rev-parse", "HEAD"]);
        git_ok(&other, &["push", "-q", "origin", "main"]);

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        run_command(&mut queue, &mut model, &mut runtime, Command::FetchAll);
        assert_eq!(
            git_ok(&root, &["rev-parse", "refs/remotes/origin/main"]),
            remote_head
        );
        let toast = model
            .toasts
            .last()
            .map(|toast| toast.message.clone())
            .unwrap_or_default();
        assert!(!toast.contains("M4"), "{toast}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn remove_dirty_worktree_prompts_force_then_removes() {
        let (root, remote) = temp_repo("worktree-dirty");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        git_ok(&root, &["branch", "side"]);
        let worktree_path = root.with_extension("wt-dirty");
        lazecode_git::add_worktree(&root, &worktree_path, "side").unwrap();
        std::fs::write(worktree_path.join("a.txt"), "uncommitted\n").unwrap();

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        let worktree_name = lazecode_git::list_worktrees(&root)
            .unwrap()
            .into_iter()
            .find(|wt| wt.name != "main")
            .map(|wt| wt.name)
            .unwrap();
        let ignored_patterns = model.settings.ignored_patterns.clone();
        model.projects[0]
            .ensure_worktree(&worktree_name, &ignored_patterns)
            .unwrap();
        assert_eq!(model.projects[0].worktrees.len(), 2);

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::RemoveWorktree {
                name: worktree_name.clone(),
                force: false,
            },
        );
        assert!(worktree_path.exists());
        assert!(matches!(
            runtime.dialog,
            lazecode_ui::runtime::DialogState::RemoveWorktree {
                dirty: true,
                changes,
                ..
            } if changes > 0
        ));

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::RemoveWorktree {
                name: worktree_name,
                force: true,
            },
        );
        assert!(!worktree_path.exists());
        assert_eq!(model.projects[0].worktrees.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn worktree_removed_with_late_dirty_tab_detaches_worktree_and_keeps_tab() {
        let (root, remote) = temp_repo("worktree-late-dirty");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        git_ok(&root, &["branch", "side"]);
        let worktree_path = root.with_extension("wt-late-dirty");
        lazecode_git::add_worktree(&root, &worktree_path, "side").unwrap();

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        let worktree_name = lazecode_git::list_worktrees(&root)
            .unwrap()
            .into_iter()
            .find(|wt| wt.name != "main")
            .map(|wt| wt.name)
            .unwrap();
        let ignored = model.settings.ignored_patterns.clone();
        model.projects[0]
            .ensure_worktree(&worktree_name, &ignored)
            .unwrap();
        assert_eq!(model.projects[0].active_worktree, 1);
        let linked_path = model.projects[0].active_root().to_path_buf();
        let tab_id = model.projects[0]
            .open_file(linked_path.join("a.txt"), &model.settings)
            .unwrap();
        let term_id = model.projects[0]
            .open_terminal(
                None,
                None,
                lazecode_terminal::SessionKind::Shell,
                &model.settings,
                None,
            )
            .unwrap();
        // Make a tab dirty as if edited while background removal was already running.
        if let Some(TabKind::File(file)) =
            model.projects[0].tab_mut_by_id(tab_id).map(|t| &mut t.kind)
        {
            file.doc.insert_char('!');
            assert!(file.doc.dirty);
        }

        let project_root = model.projects[0].root.clone();
        queue.apply(
            &mut model,
            &mut runtime,
            JobCompletion {
                key: String::new(),
                result: JobResult::WorktreeRemoved {
                    project_root,
                    name: worktree_name,
                    result: Ok(()),
                },
            },
        );

        assert_eq!(model.projects[0].worktrees.len(), 1);
        assert_eq!(model.projects[0].active_worktree, 0);
        assert!(model.projects[0].term_by_id(term_id).is_none());
        let kept = model.projects[0]
            .tab_by_id(tab_id)
            .expect("dirty tab must be preserved");
        let main_root = model.projects[0].worktrees[0].path.clone();
        assert_eq!(kept.worktree, main_root);
        assert!(kept.is_dirty());
        let (kept_path, expected_text) = match &kept.kind {
            TabKind::File(file) => {
                assert!(
                    file.doc.path.starts_with(&main_root),
                    "re-homed dirty tab must point inside the main worktree: {}",
                    file.doc.path.display()
                );
                assert_ne!(
                    file.doc.path,
                    main_root.join("a.txt"),
                    "recovery must not overwrite an existing main-worktree file"
                );
                assert_eq!(file.disk_state, lazecode_core::DiskState::Missing);
                (file.doc.path.clone(), file.doc.text())
            }
            _ => panic!("expected file tab"),
        };

        queue.execute(&mut model, &mut runtime, Command::SaveTab(tab_id));
        while !queue.in_flight.is_empty() {
            let completion = queue
                .rx
                .recv_timeout(std::time::Duration::from_secs(60))
                .expect("save completion");
            queue.apply(&mut model, &mut runtime, completion);
        }
        assert_eq!(
            std::fs::read_to_string(&kept_path).unwrap(),
            expected_text,
            "saving the recovered tab must write its re-homed path"
        );
        assert_eq!(
            std::fs::read_to_string(worktree_path.join("a.txt")).unwrap(),
            "one\n",
            "saving the recovered tab must not write the removed worktree path"
        );
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(tab_id).map(|tab| &tab.kind)
        {
            assert!(!file.doc.dirty, "successful save must clear the dirty flag");
        }

        let _ = lazecode_git::remove_worktree(&root, &worktree_path, true);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn create_worktree_auto_ignores_default_dir_and_skips_on_failure() {
        let (root, _remote) = temp_repo("worktree-gitignore-create");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        assert!(!root.join(".gitignore").exists());

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        // Failing creation (already-checked-out branch `main`) must not create `.gitignore`.
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CreateWorktree {
                name: "wt-fail".into(),
                branch: "main".into(),
                location: std::path::PathBuf::new(),
            },
        );
        assert!(!root.join(".gitignore").exists());
        assert!(!root.join(".worktrees").join("wt-fail").exists());

        // First successful creation with empty location uses `.worktrees/<name>` and creates `.gitignore`.
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CreateWorktree {
                name: "wt-first".into(),
                branch: "feat-first".into(),
                location: std::path::PathBuf::new(),
            },
        );
        assert!(root.join(".worktrees").join("wt-first").is_dir());
        let first_ignore = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        assert_eq!(first_ignore, "# worktree\n.worktrees/\n");

        // Second worktree inside `.worktrees` must not duplicate the `.gitignore` entry.
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CreateWorktree {
                name: "wt-second".into(),
                branch: "feat-second".into(),
                location: root.join(".worktrees").join("wt-second"),
            },
        );
        assert!(root.join(".worktrees").join("wt-second").is_dir());
        assert_eq!(
            std::fs::read_to_string(root.join(".gitignore")).unwrap(),
            first_ignore
        );

        // Existing `.gitignore` without trailing newline gets `.worktrees/` appended cleanly.
        let (root_existing, _remote2) = temp_repo("worktree-gitignore-append");
        git_ok(&root_existing, &["init", "-q", "-b", "main"]);
        git_ok(&root_existing, &["config", "user.name", "T"]);
        git_ok(&root_existing, &["config", "user.email", "t@e"]);
        commit(&root_existing, "a.txt", "one\n", "one");
        std::fs::write(root_existing.join(".gitignore"), "target/").unwrap();
        let (mut model2, mut runtime2, mut queue2) = open_command_model(&root_existing);
        run_command(
            &mut queue2,
            &mut model2,
            &mut runtime2,
            Command::CreateWorktree {
                name: "wt-append".into(),
                branch: "feat-append".into(),
                location: std::path::PathBuf::new(),
            },
        );
        assert!(root_existing.join(".worktrees").join("wt-append").is_dir());
        assert_eq!(
            std::fs::read_to_string(root_existing.join(".gitignore")).unwrap(),
            "target/\n\n# worktree\n.worktrees/\n"
        );
    }

    #[test]
    fn create_worktrees_with_distinct_branches_and_reject_reuse() {
        let (root, remote) = temp_repo("worktree-create");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        for name in ["wt-a", "wt-b"] {
            run_command(
                &mut queue,
                &mut model,
                &mut runtime,
                Command::CreateWorktree {
                    name: name.into(),
                    branch: format!("feature-{name}"),
                    location: root.join(".worktrees").join(name),
                },
            );
            assert!(
                root.join(".worktrees").join(name).is_dir(),
                "{name} checkout missing"
            );
        }
        assert_eq!(
            std::fs::read_to_string(root.join(".gitignore")).unwrap(),
            "# worktree\n.worktrees/\n"
        );
        assert_eq!(model.projects[0].worktrees.len(), 3);
        assert_eq!(model.projects[0].branch(), "feature-wt-b");
        assert_eq!(
            model.projects[0].active_root(),
            root.join(".worktrees")
                .join("wt-b")
                .canonicalize()
                .unwrap()
                .as_path()
        );

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CreateWorktree {
                name: "wt-reuse".into(),
                branch: "feature-wt-a".into(),
                location: root.join(".worktrees").join("wt-reuse"),
            },
        );
        assert_eq!(model.projects[0].worktrees.len(), 3);
        assert_eq!(lazecode_git::list_worktrees(&root).unwrap().len(), 3);
        assert!(!root.join(".worktrees").join("wt-reuse").exists());
        assert!(
            model
                .toasts
                .last()
                .is_some_and(|toast| matches!(toast.kind, ToastKind::Error)),
            "reusing a checked-out branch must report an error"
        );

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::RemoveWorktree {
                name: "main".into(),
                force: false,
            },
        );
        assert_eq!(model.projects[0].worktrees.len(), 3);
        assert!(root.join("a.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn switch_worktree_updates_branch_and_changes() {
        let (root, remote) = temp_repo("worktree-switch");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        git_ok(&root, &["branch", "side"]);
        let linked = root.with_extension("side-worktree");
        lazecode_git::add_worktree(&root, &linked, "side").unwrap();
        std::fs::write(linked.join("side-only.txt"), "side change\n").unwrap();
        let side_name = lazecode_git::list_worktrees(&root)
            .unwrap()
            .into_iter()
            .find(|worktree| worktree.name != "main")
            .map(|worktree| worktree.name)
            .unwrap();

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        let settings = model.settings.clone();
        let main_tab = model.projects[0]
            .open_file(root.join("a.txt"), &settings)
            .unwrap();
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::SwitchWorktree(side_name.clone()),
        );
        assert_eq!(model.projects[0].branch(), "side");
        assert_eq!(
            model.projects[0].active_root(),
            linked.canonicalize().unwrap().as_path()
        );
        assert!(model.projects[0]
            .changes()
            .iter()
            .any(|change| change.path == "side-only.txt"));
        assert_eq!(model.projects[0].active_worktree_tabs().count(), 0);
        assert_ne!(model.projects[0].active_tab, Some(main_tab));

        // A file created while the worktree is attached but not focused must
        // appear after switching back.
        std::fs::write(linked.join("side-later.txt"), "later\n").unwrap();
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::SwitchWorktree("main".into()),
        );
        assert_eq!(model.projects[0].active_tab, Some(main_tab));
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::SwitchWorktree(side_name),
        );
        assert!(model.projects[0]
            .active_tree()
            .nodes
            .iter()
            .any(|node| node.name == "side-later.txt"));

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::SwitchWorktree("main".into()),
        );
        assert_eq!(model.projects[0].branch(), "main");
        assert!(!model.projects[0]
            .changes()
            .iter()
            .any(|change| change.path == "side-only.txt"));

        let _ = std::fs::remove_dir_all(&linked);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn delete_branch_command_requires_force_and_then_succeeds() {
        let (root, remote) = temp_repo("delete");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        git_ok(&root, &["checkout", "-q", "-b", "side"]);
        commit(&root, "side.txt", "side\n", "side");
        git_ok(&root, &["checkout", "-q", "main"]);

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::DeleteBranch {
                name: "side".into(),
                force: false,
            },
        );
        assert!(
            git_ok(&root, &["show-ref", "--verify", "refs/heads/side"]).contains("refs/heads/side")
        );
        assert!(matches!(
            runtime.dialog,
            lazecode_ui::runtime::DialogState::DeleteBranch {
                ref name,
                force: true,
                remote: false,
                ..
            } if name == "side"
        ));
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::DeleteBranch {
                name: "side".into(),
                force: true,
            },
        );
        let refs = git_ok(&root, &["for-each-ref", "refs/heads/"]);
        assert!(!refs.contains("refs/heads/side"));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }
    #[test]
    fn branch_tag_and_remote_commands_work_end_to_end() {
        let (root, remote) = temp_repo("branches");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        let first = git_ok(&root, &["rev-parse", "HEAD"]);
        git_ok(
            &root,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git_ok(&root, &["push", "-q", "-u", "origin", "main"]);
        commit(&root, "b.txt", "two\n", "two");
        git_ok(&root, &["branch", "docs-only"]);
        git_ok(&root, &["push", "-q", "origin", "docs-only"]);
        git_ok(&root, &["branch", "-D", "docs-only"]);
        git_ok(&root, &["tag", "v1", &first]);
        git_ok(&root, &["fetch", "-q", "origin"]);

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CheckoutBranch("origin/docs-only".into()),
        );
        assert_eq!(git_ok(&root, &["branch", "--show-current"]), "docs-only");
        assert_eq!(
            git_ok(&root, &["rev-parse", "docs-only@{upstream}"]),
            git_ok(&root, &["rev-parse", "origin/docs-only"])
        );

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CheckoutBranch("main".into()),
        );
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CheckoutRevision("v1".into()),
        );
        assert_eq!(git_ok(&root, &["rev-parse", "HEAD"]), first);
        assert!(git_ok(&root, &["branch", "--show-current"]).is_empty());

        git_ok(&root, &["checkout", "-q", "main"]);
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CreateBranch {
                name: "from-first".into(),
                start_point: Some(first.clone()),
                checkout: true,
            },
        );
        assert_eq!(git_ok(&root, &["branch", "--show-current"]), "from-first");
        assert_eq!(git_ok(&root, &["rev-parse", "HEAD"]), first);

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::DeleteRemoteBranch("origin/docs-only".into()),
        );
        let heads = git_ok(&root, &["ls-remote", "--heads", "origin"]);
        assert!(!heads.contains("docs-only"), "{heads}");

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::PushTag {
                remote: "origin".into(),
                tag: "v1".into(),
            },
        );
        let tags = git_ok(&root, &["ls-remote", "--tags", "origin"]);
        assert!(tags.contains("refs/tags/v1"), "{tags}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }
    #[test]
    fn push_tags_and_remote_edit_commands_work() {
        let (root, remote) = temp_repo("sync");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        git_ok(
            &root,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git_ok(&root, &["tag", "v1"]);

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::Push {
                remote: "origin".into(),
                branch: "main".into(),
                target_branch: "main".into(),
                set_upstream: true,
                force: false,
                push_tags: true,
                tags_mode: lazecode_core::PushTagsMode::All,
            },
        );
        assert!(git_ok(&root, &["ls-remote", "--heads", "origin"]).contains("refs/heads/main"));
        assert!(git_ok(&root, &["ls-remote", "--tags", "origin"]).contains("refs/tags/v1"));

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::RemoteEdit {
                from: "origin".into(),
                name: "upstream".into(),
                url: remote.to_str().unwrap().to_string(),
            },
        );
        assert_eq!(
            git_ok(&root, &["remote", "get-url", "upstream"]),
            remote.to_str().unwrap()
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn push_custom_target_branch_and_current_branch_tags_mode_work() {
        let (root, remote) = temp_repo("push-target-tags");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "base.txt", "base\n", "base");
        git_ok(
            &root,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git_ok(&root, &["push", "-u", "origin", "main"]);

        // Create an unrelated branch with its own tag that must NOT be pushed
        // when pushing `main` with `PushTagsMode::CurrentBranch`.
        git_ok(&root, &["checkout", "-b", "side"]);
        commit(&root, "side.txt", "side\n", "side commit");
        git_ok(&root, &["tag", "v-side"]);

        git_ok(&root, &["checkout", "main"]);
        git_ok(&root, &["checkout", "-b", "feat-local"]);
        commit(&root, "feat.txt", "feat\n", "feat commit");
        git_ok(&root, &["tag", "v-feat"]);

        // Pending discovery for an unpushed local branch must exclude commits
        // already on `origin`.
        let pending = lazecode_git::pending_commits_for_target(
            &root,
            "origin",
            "feat-local",
            "feat-remote",
            50,
        )
        .unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].message, "feat commit");

        let files =
            lazecode_git::commits_files(&root, std::slice::from_ref(&pending[0].id)).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "feat.txt");

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::Push {
                remote: "origin".into(),
                branch: "feat-local".into(),
                target_branch: "feat-remote".into(),
                set_upstream: true,
                force: false,
                push_tags: true,
                tags_mode: lazecode_core::PushTagsMode::CurrentBranch,
            },
        );
        let remote_heads = git_ok(&root, &["ls-remote", "--heads", "origin"]);
        assert!(remote_heads.contains("refs/heads/feat-remote"));
        let remote_tags = git_ok(&root, &["ls-remote", "--tags", "origin"]);
        assert!(remote_tags.contains("refs/tags/v-feat"));
        assert!(!remote_tags.contains("refs/tags/v-side"));

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn cherry_pick_selected_changes_moves_only_selected_changes() {
        let (root, remote) = temp_repo("cherry-changes");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "base\n", "base");
        git_ok(&root, &["branch", "target"]);

        // An unselected change must block the move instead of leaking onto
        // the target branch.
        std::fs::write(root.join("a.txt"), "selected\n").unwrap();
        std::fs::write(root.join("b.txt"), "other\n").unwrap();
        let err = cherry_pick_selected_changes(&root, &["a.txt".to_string()], "target")
            .unwrap_err()
            .to_string();
        assert!(err.contains("unselected"), "{err}");
        assert_eq!(git_ok(&root, &["branch", "--show-current"]), "main");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "selected\n"
        );

        std::fs::remove_file(root.join("b.txt")).unwrap();
        let message =
            cherry_pick_selected_changes(&root, &["a.txt".to_string()], "target").unwrap();
        assert!(message.contains("target"), "{message}");
        assert_eq!(git_ok(&root, &["branch", "--show-current"]), "target");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "selected\n"
        );
        assert!(lazecode_git::shelf_list(&root).unwrap().is_empty());
        git_ok(&root, &["checkout", "-f", "main"]);
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "base\n"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn cherry_pick_moves_untracked_files_and_restores_on_checkout_failure() {
        let (root, remote) = temp_repo("cherry-untracked");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "base\n", "base");
        git_ok(&root, &["branch", "target"]);

        std::fs::write(root.join("a.txt"), "selected\n").unwrap();
        std::fs::write(root.join("new.txt"), "untracked\n").unwrap();
        let paths = ["a.txt".to_string(), "new.txt".to_string()];
        let message = cherry_pick_selected_changes(&root, &paths, "target").unwrap();
        assert!(message.contains("target"), "{message}");
        assert_eq!(git_ok(&root, &["branch", "--show-current"]), "target");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "selected\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("new.txt")).unwrap(),
            "untracked\n"
        );
        assert!(lazecode_git::shelf_list(&root).unwrap().is_empty());

        // A failed checkout must put the selection back on the original
        // branch and remove the temporary shelf.
        git_ok(&root, &["checkout", "-f", "main"]);
        std::fs::remove_file(root.join("new.txt")).unwrap();
        std::fs::write(root.join("a.txt"), "rollback\n").unwrap();
        let err = cherry_pick_selected_changes(&root, &["a.txt".to_string()], "missing-branch")
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot check out"), "{err}");
        assert_eq!(git_ok(&root, &["branch", "--show-current"]), "main");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "rollback\n"
        );
        assert!(lazecode_git::shelf_list(&root).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn stash_clear_command_drops_every_entry_and_reports_success() {
        let (root, remote) = temp_repo("stash-clear");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "base\n", "base");
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        git_ok(&root, &["stash", "push", "-q", "-m", "one"]);
        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        git_ok(&root, &["stash", "push", "-q", "-m", "two"]);
        assert_eq!(lazecode_git::stash_list(&root).unwrap().len(), 2);

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        run_command(&mut queue, &mut model, &mut runtime, Command::StashClear);
        assert!(lazecode_git::stash_list(&root).unwrap().is_empty());
        assert!(model
            .toasts
            .last()
            .is_some_and(|toast| toast.message.contains('2')));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn queued_save_refuses_to_overwrite_an_external_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "original\n").unwrap();
        let stamp = JobQueue::disk_stamp(&path);
        // Another tool writes between snapshotting the buffer and the worker
        // starting; the queued save must not replace that content.
        std::fs::write(&path, "external\n").unwrap();

        let mut queue = JobQueue::new(Arc::new(NoopNotifier));
        assert!(!queue.has_in_flight());
        queue.queue_save(
            dir.path().to_path_buf(),
            path.clone(),
            "our buffer\n".into(),
            None,
            lazecode_fs::Eol::Lf,
            false,
            7,
            stamp,
        );
        assert!(queue.has_in_flight());
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the worker must report the save");
        match completion.result {
            JobResult::Saved {
                result: Err(err), ..
            } => assert!(err.contains("changed on disk")),
            _ => panic!("expected a save conflict"),
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external\n");
    }

    fn open_dirty_file(
        model: &mut AppModel,
        path: &std::path::Path,
        text: &str,
    ) -> (u64, DiskStamp) {
        let settings = model.settings.clone();
        let id = model.projects[0]
            .open_file(path.to_path_buf(), &settings)
            .unwrap();
        let tab = model.projects[0].tab_mut_by_id(id).unwrap();
        let TabKind::File(file) = &mut tab.kind else {
            panic!("expected a file tab");
        };
        file.doc.select_all();
        file.doc.insert_text(text);
        assert!(file.doc.dirty);
        (id, file.disk_stamp)
    }

    #[test]
    fn save_tab_refuses_a_change_written_after_the_tab_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "original\n").unwrap();
        let (mut model, mut runtime, mut queue) = open_command_model(dir.path());
        let (id, baseline) = open_dirty_file(&mut model, &path, "our buffer\n");

        // Another tool writes after the baseline was captured.
        std::fs::write(&path, "external change\n").unwrap();
        run_command(&mut queue, &mut model, &mut runtime, Command::SaveTab(id));

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "external change\n",
            "a save with a stale baseline must not overwrite the external write"
        );
        assert!(
            model
                .toasts
                .iter()
                .any(|toast| toast.message.contains("changed on disk")),
            "the conflict must be reported"
        );
        let tab = model.projects[0].tab_by_id(id).unwrap();
        let TabKind::File(file) = &tab.kind else {
            panic!("expected a file tab");
        };
        assert!(
            file.doc.dirty,
            "the buffer must stay dirty after the conflict"
        );
        assert_eq!(
            file.disk_stamp, baseline,
            "the load-time baseline must be kept so auto-save stays blocked"
        );
    }

    #[test]
    fn save_tab_updates_the_disk_baseline_after_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "original\n").unwrap();
        let (mut model, mut runtime, mut queue) = open_command_model(dir.path());
        let (id, _) = open_dirty_file(&mut model, &path, "our buffer\n");

        run_command(&mut queue, &mut model, &mut runtime, Command::SaveTab(id));

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "our buffer\n");
        let tab = model.projects[0].tab_by_id(id).unwrap();
        let TabKind::File(file) = &tab.kind else {
            panic!("expected a file tab");
        };
        assert!(!file.doc.dirty);
        assert_eq!(
            file.disk_stamp,
            JobQueue::disk_stamp(&path),
            "a successful save must advance the conflict baseline"
        );
    }

    #[test]
    fn mutating_job_keys_include_the_payload() {
        let root = PathBuf::from("/repo");
        assert_eq!(save_key(&root.join("a")), save_key(&root.join("a")));
        assert_ne!(save_key(&root.join("a")), save_key(&root.join("b")));
        assert_ne!(
            commit_key(&root, &["a".into()], &[], "one", false),
            commit_key(&root, &["a".into()], &[], "two", false)
        );
        assert_ne!(
            commit_paths_key(&root, &["a".into()], "one"),
            commit_paths_key(&root, &["a".into()], "two")
        );
        assert_ne!(
            delete_branch_key(&root, "feature", false),
            delete_branch_key(&root, "feature", true)
        );
        assert_ne!(
            remote_add_key(&root, "origin", "url-a"),
            remote_add_key(&root, "origin", "url-b")
        );
        assert_ne!(
            replace_key(&root, "a", "b", "opts-1"),
            replace_key(&root, "a", "b", "opts-2")
        );
        assert_ne!(
            amend_message_key(&root, "first msg"),
            amend_message_key(&root, "second msg")
        );
    }

    #[test]
    fn log_loaded_tail_page_marks_reached_end_before_empty_retry() {
        let (root, remote) = temp_repo("log-tail-end");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        let project_root = model.projects[0].root.clone();
        let make_commit = |idx: usize| lazecode_git::CommitInfo {
            id: format!("{:040x}", idx + 1),
            short: format!("{:07x}", idx + 1),
            message: format!("m-{idx}"),
            body: String::new(),
            author: "T".into(),
            email: "t@e".into(),
            time: 1_000 - idx as i64,
            parents: Vec::new(),
            in_head: Some(true),
            refs: Vec::new(),
            lane: 0,
            lane_count: 1,
            edges: Vec::new(),
        };

        // Page 0 returned a full LOG_PAGE_SIZE batch, so more history may exist.
        model.projects[0].log = (0..LOG_PAGE_SIZE).map(make_commit).collect();
        model.projects[0].log_reached_end = false;

        // Next page walks `offset + LOG_PAGE_SIZE` and yields 15 new commits
        // (total 315 < 600): history is already exhausted without a 3rd walk.
        let tail_batch: Vec<_> = (0..(LOG_PAGE_SIZE + 15)).map(make_commit).collect();
        let query = model.projects[0].log_query.clone();
        queue.apply(
            &mut model,
            &mut runtime,
            JobCompletion {
                key: String::new(),
                result: JobResult::LogLoaded {
                    root: project_root,
                    branch: None,
                    query,
                    offset: LOG_PAGE_SIZE,
                    result: Ok(tail_batch),
                },
            },
        );
        assert_eq!(model.projects[0].log.len(), LOG_PAGE_SIZE + 15);
        assert!(
            model.projects[0].log_reached_end,
            "partial tail page (< offset + LOG_PAGE_SIZE) must mark log_reached_end"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn two_saves_of_one_path_with_different_text_both_run() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "old\n").unwrap();
        let stamp = JobQueue::disk_stamp(&path);
        let mut queue = JobQueue::new(Arc::new(NoopNotifier));
        for (text, revision) in [("one\n", 1), ("two\n", 2)] {
            queue.queue_save(
                dir.path().to_path_buf(),
                path.clone(),
                text.into(),
                None,
                lazecode_fs::Eol::Lf,
                false,
                revision,
                stamp,
            );
        }
        // Only one write per path runs at a time; newer revisions wait in
        // `pending_saves` so concurrent disk_stamp checks never race.
        assert_eq!(queue.in_flight.len(), 1);
        assert_eq!(queue.pending_saves.len(), 1);
        assert!(queue.is_saving(&path));
        let mut revisions = Vec::new();
        for _ in 0..2 {
            let completion = queue
                .rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("sequential saves must both complete");
            if let JobResult::Saved {
                revision,
                ref result,
                ..
            } = &completion.result
            {
                assert!(result.is_ok(), "unexpected save error: {result:?}");
                revisions.push(*revision);
            }
            run_and_apply(&mut queue, completion);
        }
        assert_eq!(revisions, vec![1, 2]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\n");
    }

    #[test]
    fn save_spawn_failure_is_reported_and_retried() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "old\n").unwrap();
        let stamp = JobQueue::disk_stamp(&path);
        let mut queue = JobQueue::new(Arc::new(NoopNotifier));
        queue.fail_next_spawn = true;
        queue.queue_save(
            dir.path().to_path_buf(),
            path.clone(),
            "new\n".into(),
            None,
            lazecode_fs::Eol::Lf,
            false,
            1,
            stamp,
        );
        assert!(!queue.has_in_flight());
        assert!(queue.is_saving(&path));
        let mut model = empty_model();
        let mut runtime = UiRuntime::default();
        assert!(
            !queue.apply_failures(&mut model, &mut runtime),
            "full-queue deferral retries silently without an error toast"
        );
        assert!(
            queue.retry_deferred(),
            "the deferred save must be re-queued"
        );
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("retried save must complete");
        match &completion.result {
            JobResult::Saved { result: Ok(()), .. } => {}
            _ => panic!("expected the retried save to succeed"),
        }
        run_and_apply(&mut queue, completion);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");

        queue.fail_next_spawn_disconnected = true;
        let stamp = JobQueue::disk_stamp(&path);
        queue.queue_save(
            dir.path().to_path_buf(),
            path.clone(),
            "broken\n".into(),
            None,
            lazecode_fs::Eol::Lf,
            false,
            2,
            stamp,
        );
        assert!(queue.apply_failures(&mut model, &mut runtime));
        assert!(
            model
                .toasts
                .iter()
                .any(|toast| toast.message.contains("Save failed")),
            "a disconnected worker channel must be surfaced"
        );
    }

    #[test]
    fn search_spawn_failure_rolls_back_searching_state() {
        let root = tempfile::tempdir().unwrap();
        let (mut model, mut runtime, mut queue) = open_command_model(root.path());
        runtime.search.query = "needle".into();
        runtime.search.request_id = 7;
        runtime.search.searching = true;
        runtime.search.searched = false;
        queue.fail_next_spawn = true;
        queue.execute(
            &mut model,
            &mut runtime,
            Command::Search {
                query: "needle".into(),
                request_id: 7,
                options: lazecode_fs::SearchOptions::default(),
            },
        );
        assert!(
            runtime.search.searching,
            "deferred search keeps spinner alive until retry runs"
        );
        assert!(model.toasts.is_empty());
        assert!(queue.retry_deferred());
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("deferred search must complete");
        queue.apply(&mut model, &mut runtime, completion);
        assert!(!runtime.search.searching && runtime.search.searched);

        runtime.search.query = "needle".into();
        runtime.search.request_id = 8;
        runtime.search.searching = true;
        runtime.search.searched = false;
        queue.fail_next_spawn_disconnected = true;
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::Search {
                query: "needle".into(),
                request_id: 8,
                options: lazecode_fs::SearchOptions::default(),
            },
        );
        assert!(
            !runtime.search.searching && runtime.search.searched,
            "the spinner must stop when the worker channel is disconnected"
        );
        assert!(model
            .toasts
            .iter()
            .any(|toast| toast.message.contains("Search could not be queued")));
        let canonical_root = root.path().canonicalize().unwrap();
        assert!(
            !queue.search_cancels.contains_key(&canonical_root),
            "the stale cancel flag must be removed"
        );
    }

    #[test]
    fn refresh_spawn_failure_marks_pending_and_retries() {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().to_path_buf();
        let (mut model, mut runtime, mut queue) = open_command_model(&root_path);
        queue.fail_next_spawn = true;
        queue.refresh_git(root_path.clone(), None);
        assert!(!queue.has_in_flight());
        assert!(
            !queue.pending_git.contains(&root_path),
            "deferred job is already queued; must not double-queue in pending_git"
        );
        // A second request while the first is still deferred coalesces into pending_git.
        queue.refresh_git(root_path.clone(), None);
        assert!(queue.pending_git.contains(&root_path));
        assert!(queue.retry_deferred());
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("retried git refresh must complete");
        queue.apply(&mut model, &mut runtime, completion);
        assert!(!queue.pending_git.contains(&root_path));
        assert!(
            queue.in_flight.iter().any(|key| key.starts_with("git:")),
            "the pending refresh must be re-queued"
        );
    }

    #[test]
    fn project_load_spawn_failure_is_visible_and_retried() {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().to_path_buf();
        let (mut model, mut runtime, mut queue) = open_command_model(&root_path);
        queue.fail_next_spawn = true;
        queue.load_project(root_path.clone(), Settings::default(), None);
        assert!(
            !queue.apply_failures(&mut model, &mut runtime),
            "deferred project load retries silently"
        );
        assert!(queue.retry_deferred());
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("retried project load must complete");
        match &completion.result {
            JobResult::ProjectLoaded { result: Ok(_), .. } => {}
            _ => panic!("expected the retried project load to succeed"),
        }
        run_and_apply(&mut queue, completion);

        queue.fail_next_spawn_disconnected = true;
        queue.load_project(root_path, Settings::default(), None);
        assert!(queue.apply_failures(&mut model, &mut runtime));
        assert!(model
            .toasts
            .iter()
            .any(|toast| toast.message.contains("Cannot open")));
    }

    #[test]
    fn pull_failure_still_refreshes_and_reloads_files() {
        let (root, remote) = temp_repo("pull-fail-refresh");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        queue.execute(
            &mut model,
            &mut runtime,
            Command::Pull {
                mode: lazecode_git::PullMode::FastForwardOnly,
            },
        );
        let completion = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("pull job must complete");
        match &completion.result {
            JobResult::OpDone {
                ok: false,
                refresh: true,
                reload_files: true,
                ..
            } => {}
            _ => panic!("failed pull must refresh and reload"),
        }
        queue.apply(&mut model, &mut runtime, completion);
        assert!(
            queue.in_flight.iter().any(|key| key.starts_with("git:")),
            "the failed pull must trigger a git refresh"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn commit_push_intent_does_not_survive_rejection() {
        let root = tempfile::tempdir().unwrap();
        let (mut model, mut runtime, mut queue) = open_command_model(root.path());
        model.projects[0].open_push_after_commit = true;
        model.projects[0].commit_message.clear();
        queue.execute(&mut model, &mut runtime, Command::Commit);
        assert!(
            !model.projects[0].open_push_after_commit,
            "an empty commit message must clear the pending push intent"
        );

        let git_root = model.projects[0].active_root().to_path_buf();
        model.projects[0].open_push_after_commit = true;
        queue.apply(
            &mut model,
            &mut runtime,
            JobCompletion {
                key: format!("commit:{}", git_root.display()),
                result: JobResult::OpDone {
                    root: git_root,
                    message: "rejected".into(),
                    ok: false,
                    refresh: false,
                    reload_files: false,
                    clear_commit_message: false,
                },
            },
        );
        assert!(
            !model.projects[0].open_push_after_commit,
            "a failed commit result must clear the pending push intent"
        );
    }

    #[test]
    fn partial_discard_closes_successful_tabs_and_reports_failed_paths() {
        let (root, remote) = temp_repo("discard-partial");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        let settings = model.settings.clone();
        let tab = model.projects[0]
            .open_file(root.join("a.txt"), &settings)
            .unwrap();
        std::fs::write(root.join("a.txt"), "locally changed\n").unwrap();
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::DiscardFiles(vec!["a.txt".into(), "../outside.txt".into()]),
        );
        assert!(
            model.projects[0].tab_by_id(tab).is_none(),
            "the successfully discarded file's tab must not linger"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "one\n"
        );
        assert!(
            model
                .toasts
                .iter()
                .any(|toast| toast.message.contains("../outside.txt")),
            "the failed path must be reported, not silently dropped"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn worktree_removal_snapshots_in_a_job_and_reports_check_failures() {
        let (root, remote) = temp_repo("worktree-async-check");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        git_ok(&root, &["branch", "side"]);
        let worktree_path = root.with_extension("wt-async");
        lazecode_git::add_worktree(&root, &worktree_path, "side").unwrap();
        std::fs::write(worktree_path.join("a.txt"), "dirty\n").unwrap();
        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        let name = lazecode_git::list_worktrees(&root)
            .unwrap()
            .into_iter()
            .find(|wt| wt.name != "main")
            .map(|wt| wt.name)
            .unwrap();
        let ignored = model.settings.ignored_patterns.clone();
        model.projects[0].ensure_worktree(&name, &ignored).unwrap();
        queue.execute(
            &mut model,
            &mut runtime,
            Command::RemoveWorktree {
                name: name.clone(),
                force: false,
            },
        );
        assert!(
            queue
                .in_flight
                .iter()
                .any(|key| key.starts_with("worktree-check:")),
            "the snapshot must be a background job"
        );
        assert!(
            !matches!(
                runtime.dialog,
                lazecode_ui::runtime::DialogState::RemoveWorktree { .. }
            ),
            "no dialog before the background check arrives"
        );
        assert!(worktree_path.exists());
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::RemoveWorktree {
                name: name.clone(),
                force: false,
            },
        );
        assert!(matches!(
            runtime.dialog,
            lazecode_ui::runtime::DialogState::RemoveWorktree {
                dirty: true,
                changes,
                ..
            } if changes > 0
        ));

        runtime.dialog = lazecode_ui::runtime::DialogState::None;
        queue.apply(
            &mut model,
            &mut runtime,
            JobCompletion {
                key: format!("worktree-check:{}:{name}", root.display()),
                result: JobResult::WorktreeRemoveChecked {
                    project_root: root.clone(),
                    name: name.clone(),
                    worktree_path: worktree_path.clone(),
                    force: false,
                    result: Err("snapshot failed".into()),
                },
            },
        );
        assert!(model
            .toasts
            .iter()
            .any(|toast| toast.message.contains("snapshot failed")));
        assert!(
            worktree_path.exists(),
            "a failed check must not remove anything"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
        let _ = std::fs::remove_dir_all(&worktree_path);
    }

    #[test]
    fn checkout_and_rebase_runs_one_atomic_job_and_respects_dirty_editors() {
        let (root, remote) = temp_repo("checkout-rebase");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "base");
        git_ok(&root, &["checkout", "-q", "-b", "feature"]);
        git_ok(&root, &["checkout", "-q", "main"]);
        commit(&root, "b.txt", "two\n", "main tip");
        let main_tip = git_ok(&root, &["rev-parse", "main"]);

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        let settings = model.settings.clone();
        let tab = model.projects[0]
            .open_file(root.join("b.txt"), &settings)
            .unwrap();
        if let TabKind::File(file) = &mut model.projects[0].tab_mut_by_id(tab).unwrap().kind {
            file.doc.dirty = true;
        }
        queue.execute(
            &mut model,
            &mut runtime,
            Command::CheckoutAndRebase {
                branch: "feature".into(),
                onto: "main".into(),
            },
        );
        assert!(
            !queue.has_in_flight(),
            "dirty editors must block both steps"
        );
        assert_eq!(
            git_ok(&root, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "main"
        );

        if let TabKind::File(file) = &mut model.projects[0].tab_mut_by_id(tab).unwrap().kind {
            file.doc.dirty = false;
        }
        queue.execute(
            &mut model,
            &mut runtime,
            Command::CheckoutAndRebase {
                branch: "feature".into(),
                onto: "main".into(),
            },
        );
        assert_eq!(queue.in_flight.len(), 1, "one job must do both steps");
        assert!(queue.in_flight.iter().any(|key| key.starts_with("crb:")));
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CheckoutAndRebase {
                branch: "feature".into(),
                onto: "main".into(),
            },
        );
        assert_eq!(
            git_ok(&root, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "feature"
        );
        assert_eq!(git_ok(&root, &["rev-parse", "HEAD"]), main_tip);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn conflict_content_failure_toasts_and_success_opens_resolve_dialog() {
        let root = tempfile::tempdir().unwrap();
        let (mut model, mut runtime, mut queue) = open_command_model(root.path());
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::LoadConflictContent {
                path: "missing.txt".into(),
            },
        );
        assert!(
            model
                .toasts
                .iter()
                .any(|toast| matches!(toast.kind, ToastKind::Error)),
            "a failed three-way read must be visible"
        );
        queue.apply(
            &mut model,
            &mut runtime,
            JobCompletion {
                key: "conflict:test".into(),
                result: JobResult::ConflictContentLoaded {
                    root: root.path().canonicalize().unwrap(),
                    path: "a.txt".into(),
                    result: Ok(lazecode_git::MergeFile3Way {
                        path: "a.txt".into(),
                        ours: "ours".into(),
                        theirs: "theirs".into(),
                        base: None,
                        worktree: "worktree".into(),
                    }),
                },
            },
        );
        assert!(matches!(
            runtime.dialog,
            lazecode_ui::runtime::DialogState::ConflictResolve {
                ref path,
                ref ours,
                ref theirs,
                ref worktree,
            } if path == "a.txt" && ours == "ours" && theirs == "theirs" && worktree == "worktree"
        ));
    }

    #[test]
    fn git_refreshed_after_external_commit_clears_open_worktree_diff() {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        git_ok(&root_path, &["init", "-b", "main"]);
        git_ok(&root_path, &["config", "user.email", "test@example.com"]);
        git_ok(&root_path, &["config", "user.name", "Tester"]);
        std::fs::write(root_path.join("a.txt"), "one\n").unwrap();
        git_ok(&root_path, &["add", "a.txt"]);
        git_ok(&root_path, &["commit", "-m", "initial"]);

        // Modify a.txt and open its Working Tree Diff tab.
        std::fs::write(root_path.join("a.txt"), "one\ntwo\n").unwrap();
        let (mut model, mut runtime, mut queue) = open_command_model(&root_path);
        queue.refresh_git(root_path.clone(), None);
        let snap1 = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        queue.apply(&mut model, &mut runtime, snap1);

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::OpenDiff("a.txt".into()),
        );
        let tab_id = model.projects[0].active_tab.expect("diff tab opened");
        let before = match &model.projects[0].tab_by_id(tab_id).unwrap().kind {
            TabKind::Diff(d) => d.diff.as_ref().expect("initial diff loaded").clone(),
            _ => panic!("expected diff tab"),
        };
        assert!(
            !before.diff.hunks.is_empty(),
            "initial diff must show hunks"
        );

        // Commit externally and run a git refresh: open worktree diff must reload & clear.
        git_ok(&root_path, &["add", "a.txt"]);
        git_ok(&root_path, &["commit", "-m", "commit all"]);
        queue.refresh_git(root_path.clone(), None);
        let snap2 = queue
            .rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        queue.apply(&mut model, &mut runtime, snap2);
        assert!(
            queue.in_flight.iter().any(|k| k.starts_with("diff:")),
            "GitRefreshed must re-request stale open worktree diff tabs"
        );
        while queue.has_in_flight() {
            let reloaded = queue
                .rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            queue.apply(&mut model, &mut runtime, reloaded);
        }

        let after = match &model.projects[0].tab_by_id(tab_id).unwrap().kind {
            TabKind::Diff(d) => d.diff.as_ref().expect("reloaded diff").clone(),
            _ => panic!("expected diff tab"),
        };
        assert!(
            after.diff.hunks.is_empty(),
            "committed worktree diff must clear hunks"
        );
        assert_eq!(after.diff.additions, 0);
        assert_eq!(after.diff.deletions, 0);
        let _ = std::fs::remove_dir_all(&root_path);
    }

    #[test]
    fn compare_swap_flips_open_compare_commits_diff_tab() {
        let (root, remote) = temp_repo("compare-swap-diff");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "c1");
        let c1 = git_ok(&root, &["rev-parse", "HEAD"]);
        commit(&root, "a.txt", "one\ntwo\n", "c2");
        let c2 = git_ok(&root, &["rev-parse", "HEAD"]);

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CompareOpen {
                from: c1.clone(),
                to: c2.clone(),
            },
        );
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::OpenCompareCommitsDiff {
                from: c1.clone(),
                to: c2.clone(),
                path: "a.txt".into(),
            },
        );
        run_command(&mut queue, &mut model, &mut runtime, Command::CompareSwap);

        let session = model.projects[0].compare_session.as_ref().unwrap();
        assert_eq!(
            (session.from.as_str(), session.to.as_str()),
            (c2.as_str(), c1.as_str())
        );
        let tab_matches = model.projects[0].tabs.iter().any(|tab| match &tab.kind {
            TabKind::Diff(diff) => matches!(
                &diff.source,
                DiffSource::CompareCommits { from, to, path }
                    if *from == c2 && *to == c1 && path == "a.txt"
            ),
            _ => false,
        });
        assert!(
            tab_matches,
            "open CompareCommits diff tab must swap with session"
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn stash_shelf_and_sequencer_toasts_respect_language_setting() {
        let (root, remote) = temp_repo("i18n-toasts");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "c1");

        for lang in [
            lazecode_core::Language::English,
            lazecode_core::Language::Chinese,
        ] {
            let zh = lang.is_zh();
            let (mut model, mut runtime, mut queue) = open_command_model(&root);
            model.settings.language = lang;

            std::fs::write(root.join("a.txt"), "one\nstash\n").unwrap();
            run_command(
                &mut queue,
                &mut model,
                &mut runtime,
                Command::StashPush {
                    message: Some("s".into()),
                    include_untracked: false,
                },
            );
            std::fs::write(root.join("a.txt"), "one\nshelf\n").unwrap();
            run_command(
                &mut queue,
                &mut model,
                &mut runtime,
                Command::ShelfSave {
                    name: "s1".into(),
                    paths: vec!["a.txt".into()],
                },
            );
            run_command(
                &mut queue,
                &mut model,
                &mut runtime,
                Command::ShelfDelete("s1".into()),
            );

            let mut cmds = vec![
                (Command::StashApply("stash@{0}".into()), true),
                (Command::StashPop("stash@{0}".into()), false),
                (Command::ShelfPurgeDeleted("s1".into()), false),
                (Command::RebaseAbort, false),
                (Command::AbortCherryPick, false),
                (Command::RevertAbort, false),
            ];
            for (cmd, reset_after) in cmds.drain(..) {
                model.toasts.clear();
                run_command(&mut queue, &mut model, &mut runtime, cmd);
                let msg = model
                    .toasts
                    .last()
                    .map(|t| t.message.as_str())
                    .unwrap_or("");
                let has_cjk = msg.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
                if zh {
                    assert!(has_cjk, "expected Chinese toast in ZH mode, got '{msg}'");
                } else {
                    assert!(!has_cjk, "expected English toast in EN mode, got '{msg}'");
                }
                if reset_after {
                    git_ok(&root, &["reset", "--hard", "HEAD"]);
                }
            }
            git_ok(&root, &["reset", "--hard", "HEAD"]);
        }

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn pull_branch_update_branches_and_delete_branches_execute_end_to_end() {
        let bare = tempfile::tempdir().unwrap();
        let bare_path = bare.path().join("upstream.git");
        // The bare remote's HEAD must name the branch the test pushes,
        // whatever `init.defaultBranch` the host git ships with.
        git_ok(
            bare.path(),
            &["init", "--bare", "-b", "main", bare_path.to_str().unwrap()],
        );

        let (seed, seed_remote) = temp_repo("pull-update-del-seed");
        git_ok(&seed, &["init", "-q", "-b", "main"]);
        git_ok(&seed, &["config", "user.name", "T"]);
        git_ok(&seed, &["config", "user.email", "t@e"]);
        commit(&seed, "base.txt", "base\n", "base");
        git_ok(
            &seed,
            &["remote", "add", "origin", bare_path.to_str().unwrap()],
        );
        git_ok(&seed, &["push", "-q", "-u", "origin", "main"]);

        for b in [
            "docs-only",
            "feature/b1",
            "feature/wt",
            "feature/del-local",
            "feature/del-remote",
        ] {
            git_ok(&seed, &["checkout", "-q", "-b", b, "main"]);
            commit(
                &seed,
                &format!("{}.txt", b.replace('/', "_")),
                "v1\n",
                &format!("{b} v1"),
            );
            git_ok(&seed, &["push", "-q", "-u", "origin", b]);
        }
        git_ok(&seed, &["tag", "v0.1.1", "main"]);
        git_ok(&seed, &["push", "-q", "origin", "v0.1.1"]);

        let (root, remote) = temp_repo("pull-update-del-local");
        git_ok(&root, &["clone", "-q", bare_path.to_str().unwrap(), "."]);
        git_ok(&root, &["config", "user.name", "L"]);
        git_ok(&root, &["config", "user.email", "l@e"]);
        git_ok(&root, &["fetch", "-q", "--tags", "origin"]);
        git_ok(
            &root,
            &[
                "checkout",
                "-q",
                "-b",
                "feature/b1",
                "--track",
                "origin/feature/b1",
            ],
        );
        git_ok(
            &root,
            &[
                "checkout",
                "-q",
                "-b",
                "feature/wt",
                "--track",
                "origin/feature/wt",
            ],
        );
        git_ok(
            &root,
            &[
                "checkout",
                "-q",
                "-b",
                "feature/del-local",
                "origin/feature/del-local",
            ],
        );
        git_ok(&root, &["checkout", "-q", "-b", "pick-test", "main"]);
        let wt_dir = root.join(".worktrees").join("wt-b");
        git_ok(
            &root,
            &["worktree", "add", wt_dir.to_str().unwrap(), "feature/wt"],
        );

        // Seed advances docs-only, feature/b1, feature/wt
        git_ok(&seed, &["checkout", "-q", "feature/b1"]);
        commit(&seed, "b1_v2.txt", "b1 v2\n", "b1 v2");
        git_ok(&seed, &["push", "-q", "origin", "feature/b1"]);

        git_ok(&seed, &["checkout", "-q", "feature/wt"]);
        commit(&seed, "wt_v2.txt", "wt v2\n", "wt v2");
        git_ok(&seed, &["push", "-q", "origin", "feature/wt"]);

        let (mut model, mut runtime, mut queue) = open_command_model(&root);

        // 1. PullBranch (Merge & Rebase) works on branch with NO upstream configured.
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::PullBranch {
                remote_branch: "origin/docs-only".into(),
                mode: lazecode_git::PullMode::Merge,
            },
        );
        assert!(
            root.join("docs-only.txt").exists(),
            "PullBranch merge should bring docs-only.txt"
        );

        git_ok(&seed, &["checkout", "-q", "docs-only"]);
        commit(&seed, "docs_v2.txt", "docs v2\n", "docs v2");
        git_ok(&seed, &["push", "-q", "origin", "docs-only"]);

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::PullBranch {
                remote_branch: "origin/docs-only".into(),
                mode: lazecode_git::PullMode::Rebase,
            },
        );
        assert!(
            root.join("docs_v2.txt").exists(),
            "PullBranch rebase should bring docs_v2.txt"
        );

        // 2. UpdateBranches fast-forwards non-current tracking branch and blocks linked worktree (ZH).
        model.settings.language = lazecode_core::Language::Chinese;
        model.toasts.clear();
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::UpdateBranches(vec!["feature/b1".into(), "feature/wt".into()]),
        );
        assert_eq!(
            git_ok(&root, &["rev-parse", "feature/b1"]),
            git_ok(&root, &["rev-parse", "origin/feature/b1"]),
            "non-current tracking branch should fast-forward"
        );
        assert_ne!(
            git_ok(&root, &["rev-parse", "feature/wt"]),
            git_ok(&root, &["rev-parse", "origin/feature/wt"]),
            "linked worktree branch must not be rewritten out from under worktree"
        );
        assert!(
            model.toasts.iter().any(|t| t
                .message
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))),
            "partial failure toast should be localized in ZH"
        );

        // 3. DeleteBranches sequentially removes remote branch + tag, protects unmerged local when force=false, then force-deletes it; failing current branch in ZH.
        model.toasts.clear();
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::DeleteBranches {
                names: vec![
                    "feature/del-local".into(),
                    "origin/feature/del-remote".into(),
                    "v0.1.1".into(),
                ],
                force: false,
            },
        );
        let remote_heads = git_ok(&root, &["ls-remote", "--heads", "origin"]);
        assert!(!remote_heads.contains("feature/del-remote"));
        let local_tags = git_ok(&root, &["tag", "-l"]);
        assert!(!local_tags.lines().any(|l| l == "v0.1.1"));
        let local_refs_before_force = git_ok(
            &root,
            &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
        );
        assert!(
            local_refs_before_force
                .lines()
                .any(|l| l == "feature/del-local"),
            "unmerged local branch must be kept when force=false"
        );
        assert!(
            model.toasts.iter().any(|t| {
                t.message
                    .chars()
                    .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
            }),
            "unmerged failure in mixed delete should surface ZH message"
        );

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::DeleteBranches {
                names: vec!["feature/del-local".into()],
                force: true,
            },
        );
        let local_refs = git_ok(
            &root,
            &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
        );
        assert!(!local_refs.lines().any(|l| l == "feature/del-local"));

        model.toasts.clear();
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::DeleteBranches {
                names: vec!["pick-test".into()],
                force: false,
            },
        );
        assert!(
            model.toasts.iter().any(|t| {
                matches!(t.kind, ToastKind::Error)
                    && t.message
                        .chars()
                        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
            }),
            "deleting checked-out branch must fail with localized ZH toast"
        );

        let _ = std::fs::remove_dir_all(&seed);
        let _ = std::fs::remove_dir_all(&seed_remote);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn cherry_pick_revert_and_drop_many_run_sequentially_without_index_lock_races() {
        let (root, remote) = temp_repo("seq-multi-commit");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "base.txt", "base\n", "base");
        git_ok(&root, &["checkout", "-q", "-b", "feature"]);
        commit(&root, "f1.txt", "f1\n", "f1");
        let c1 = git_ok(&root, &["rev-parse", "HEAD"]);
        commit(&root, "f2.txt", "f2\n", "f2");
        let c2 = git_ok(&root, &["rev-parse", "HEAD"]);
        commit(&root, "f3.txt", "f3\n", "f3");
        let c3 = git_ok(&root, &["rev-parse", "HEAD"]);
        git_ok(&root, &["checkout", "-q", "main"]);

        let (mut model, mut runtime, mut queue) = open_command_model(&root);

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CherryPickMany(vec![c1.clone(), c2.clone(), c3.clone()]),
        );
        assert!(
            root.join("f1.txt").exists()
                && root.join("f2.txt").exists()
                && root.join("f3.txt").exists()
        );

        let m3 = git_ok(&root, &["rev-parse", "HEAD"]);
        let m2 = git_ok(&root, &["rev-parse", "HEAD~1"]);
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::RevertMany(vec![m3, m2]),
        );
        assert!(root.join("f1.txt").exists());
        assert!(!root.join("f2.txt").exists() && !root.join("f3.txt").exists());

        // Drop commits c3 and c2 on feature branch
        git_ok(&root, &["checkout", "-q", "feature"]);
        run_command(&mut queue, &mut model, &mut runtime, Command::ReloadGit);
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::DropCommits {
                hashes: vec![c3, c2],
                force: false,
            },
        );
        assert!(root.join("f1.txt").exists());
        assert!(!root.join("f2.txt").exists() && !root.join("f3.txt").exists());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn worktree_switch_and_remove_work_for_unattached_linked_worktrees() {
        let (root, remote) = temp_repo("unattached-wt-ops");
        git_ok(&root, &["init", "-q", "-b", "pick-test"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "one\n", "one");
        for name in ["wt-1", "wt-2", "wt-3"] {
            git_ok(&root, &["branch", name]);
            let wt_dir = root.join(".worktrees").join(name);
            git_ok(&root, &["worktree", "add", wt_dir.to_str().unwrap(), name]);
        }

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        assert_eq!(model.projects[0].worktrees.len(), 1);
        assert_eq!(model.projects[0].git_worktrees.len(), 4);

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::SwitchWorktree("wt-1".into()),
        );
        assert_eq!(model.projects[0].worktrees.len(), 2);
        assert!(
            model.projects[0].active_root().ends_with(".worktrees/wt-1"),
            "active root should be .worktrees/wt-1, got {:?}",
            model.projects[0].active_root()
        );

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::RemoveWorktree {
                name: "wt-2".into(),
                force: false,
            },
        );
        assert!(
            !root.join(".worktrees").join("wt-2").exists(),
            "clean unattached worktree wt-2 should be removed"
        );
        assert_eq!(model.projects[0].git_worktrees.len(), 3);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn change_file_context_execution_commands_work_end_to_end() {
        let (root, remote) = temp_repo("change-ctx-exec");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.txt", "v1\n", "init a");
        commit(&root, "b.txt", "b1\n", "init b");
        git_ok(&root, &["branch", "target"]);

        std::fs::write(root.join("a.txt"), "v2\n").unwrap();
        std::fs::write(root.join("b.txt"), "b2\n").unwrap();

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        run_command(&mut queue, &mut model, &mut runtime, Command::ReloadGit);

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::OpenIndexDiff("a.txt".into()),
        );
        assert!(model.projects[0].tabs.iter().any(|t| matches!(
            &t.kind,
            TabKind::Diff(d) if matches!(&d.source, DiffSource::Index { path } if path == "a.txt")
        )));

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::OpenRepositoryVersion {
                path: "a.txt".into(),
            },
        );
        assert!(model.projects[0].tabs.iter().any(|t| matches!(
            &t.kind,
            TabKind::File(f) if f.doc.text() == "v1\n"
        )));

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::GetFileFromRevision {
                path: "b.txt".into(),
                revision: "HEAD".into(),
            },
        );
        assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "b1\n");

        // Dirty unselected file blocks CherryPickChanges in ZH cleanly
        std::fs::write(root.join("b.txt"), "b2\n").unwrap();
        model.settings.language = lazecode_core::Language::Chinese;
        model.toasts.clear();
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CherryPickChanges {
                paths: vec!["a.txt".into()],
                target: "target".into(),
            },
        );
        assert!(
            model.toasts.iter().any(|t| {
                matches!(t.kind, ToastKind::Error)
                    && t.message
                        .chars()
                        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
            }),
            "expected ZH localized error when unselected changes exist"
        );
        assert_eq!(git_ok(&root, &["branch", "--show-current"]), "main");

        // CommitPaths commits b.txt cleanly, leaving a.txt modified
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CommitPaths {
                paths: vec!["b.txt".into()],
                message: "commit b".into(),
            },
        );
        assert_eq!(git_ok(&root, &["log", "-1", "--pretty=%s"]), "commit b");
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "v2\n");

        // Now CherryPickChanges moves a.txt change onto target branch
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::CherryPickChanges {
                paths: vec!["a.txt".into()],
                target: "target".into(),
            },
        );
        assert_eq!(git_ok(&root, &["branch", "--show-current"]), "target");
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "v2\n");

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn add_to_vcs_and_unstage_round_trip_returns_added_file_to_unversioned() {
        let (root, remote) = temp_repo("unstage-added-rt");
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "init.txt", "base\n", "init");

        std::fs::write(root.join("testee.txt"), "keep local content\n").unwrap();
        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        run_command(&mut queue, &mut model, &mut runtime, Command::ReloadGit);

        assert!(model.projects[0]
            .changes()
            .iter()
            .any(|c| c.path == "testee.txt" && c.untracked));

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::AddToVcs(vec!["testee.txt".into()]),
        );
        assert!(model.projects[0].changes().iter().any(|c| {
            c.path == "testee.txt"
                && !c.untracked
                && c.staged == Some(lazecode_git::ChangeKind::Added)
        }));
        model.projects[0].checked_paths.insert("testee.txt".into());

        // OpenRepositoryVersion on Added file localizes missing-in-HEAD error in ZH
        model.settings.language = lazecode_core::Language::Chinese;
        model.toasts.clear();
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::OpenRepositoryVersion {
                path: "testee.txt".into(),
            },
        );
        assert!(
            model.toasts.iter().any(|t| t.message.contains("HEAD")),
            "expected HEAD notice toast for newly added file"
        );

        // Unstage moves testee.txt back to Unversioned Files without deleting disk file
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::Unstage(vec!["testee.txt".into()]),
        );
        assert_eq!(
            std::fs::read_to_string(root.join("testee.txt")).unwrap(),
            "keep local content\n"
        );
        assert!(!model.projects[0].checked_paths.contains("testee.txt"));
        assert!(model.projects[0]
            .changes()
            .iter()
            .any(|c| c.path == "testee.txt" && c.untracked && c.staged.is_none()));

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn save_tab_records_local_history_only_when_bytes_change_and_resets_clean_revision() {
        let (root, remote) = temp_repo("save-local-history");
        let hist_dir = tempfile::tempdir().unwrap();
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "notes.txt", "line1\n", "init");

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        model.projects[0].local_history_base = Some(hist_dir.path().to_path_buf());
        let file_path = root.join("notes.txt");
        let tab_id = model.open_file_in(0, file_path.clone()).unwrap();
        if let Some(TabKind::File(file)) =
            model.projects[0].tab_mut_by_id(tab_id).map(|t| &mut t.kind)
        {
            file.doc.insert_text("draft_");
            assert!(file.doc.dirty);
        }

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::SaveTab(tab_id),
        );
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(tab_id).map(|t| &t.kind) {
            assert!(
                !file.doc.dirty,
                "Saved job marks document clean at saved revision"
            );
        }
        let store = model.local_history_for(&root);
        let entries = store.list_entries_for_path("notes.txt", false);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0.kind, lazecode_core::HistoryActionKind::Save);

        // Saving again with identical disk bytes does not spam duplicate Local History rows.
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::SaveTab(tab_id),
        );
        assert_eq!(store.list_entries_for_path("notes.txt", false).len(), 1);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn replace_in_files_and_lsp_workspace_edit_undo_redo_and_sync_open_tabs() {
        let (root, remote) = temp_repo("replace-lsp-undo");
        let hist_dir = tempfile::tempdir().unwrap();
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "a.rs", "fn old_name() -> i32 { 1 }\n", "init a");
        commit(&root, "b.rs", "fn call() -> i32 { old_name() }\n", "init b");

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        model.projects[0].local_history_base = Some(hist_dir.path().to_path_buf());
        let a_tab = model.open_file_in(0, root.join("a.rs")).unwrap();

        // 1. ReplaceInFiles replaces across open (a.rs) and closed (b.rs) files.
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::ReplaceInFiles {
                query: "old_name".into(),
                replacement: "mid_name".into(),
                options: lazecode_fs::SearchOptions::default(),
            },
        );
        assert_eq!(
            std::fs::read_to_string(root.join("a.rs")).unwrap(),
            "fn mid_name() -> i32 { 1 }\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.rs")).unwrap(),
            "fn call() -> i32 { mid_name() }\n"
        );
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(a_tab).map(|t| &t.kind) {
            assert_eq!(file.doc.text(), "fn mid_name() -> i32 { 1 }\n");
            assert!(!file.doc.dirty);
        }

        // Workspace Undo reverts both disk files AND open tab buffer cleanly.
        run_command(&mut queue, &mut model, &mut runtime, Command::WorkspaceUndo);
        assert_eq!(
            std::fs::read_to_string(root.join("a.rs")).unwrap(),
            "fn old_name() -> i32 { 1 }\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.rs")).unwrap(),
            "fn call() -> i32 { old_name() }\n"
        );
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(a_tab).map(|t| &t.kind) {
            assert_eq!(file.doc.text(), "fn old_name() -> i32 { 1 }\n");
            assert!(!file.doc.dirty, "undone disk-backed tab must stay clean");
        }

        // Workspace Redo reapplies both disk files & open tab.
        run_command(&mut queue, &mut model, &mut runtime, Command::WorkspaceRedo);
        assert_eq!(
            std::fs::read_to_string(root.join("b.rs")).unwrap(),
            "fn call() -> i32 { mid_name() }\n"
        );
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(a_tab).map(|t| &t.kind) {
            assert_eq!(file.doc.text(), "fn mid_name() -> i32 { 1 }\n");
            assert!(!file.doc.dirty, "redone disk-backed tab must stay clean");
        }

        // 2. ApplyWorkspaceEdit (LSP Rename style) records composite undo & LspRename Local History.
        let edit = lazecode_core::WorkspaceEdit {
            files: vec![
                (
                    root.join("a.rs"),
                    vec![lazecode_text::LspTextEdit::new(0, 3, 0, 11, "final_fn")],
                ),
                (
                    root.join("b.rs"),
                    vec![lazecode_text::LspTextEdit::new(0, 19, 0, 27, "final_fn")],
                ),
            ],
        };
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::ApplyWorkspaceEdit(edit),
        );
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(a_tab).map(|t| &t.kind) {
            assert_eq!(file.doc.text(), "fn final_fn() -> i32 { 1 }\n");
            assert!(file.doc.dirty, "open buffer rename stays unsaved");
        }
        assert_eq!(
            std::fs::read_to_string(root.join("a.rs")).unwrap(),
            "fn mid_name() -> i32 { 1 }\n",
            "an open buffer must not be written behind the editor's back"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.rs")).unwrap(),
            "fn call() -> i32 { final_fn() }\n"
        );
        let store = model.local_history_for(&root);
        let lsp_entries = store.list_entries_for_path("a.rs", false);
        assert!(lsp_entries
            .iter()
            .any(|(e, _)| e.kind == lazecode_core::HistoryActionKind::LspRename));

        run_command(&mut queue, &mut model, &mut runtime, Command::WorkspaceUndo);
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(a_tab).map(|t| &t.kind) {
            assert_eq!(file.doc.text(), "fn mid_name() -> i32 { 1 }\n");
            assert!(
                !file.doc.dirty,
                "undoing a buffer-only rename must mark the buffer clean once it matches disk"
            );
        }
        assert_eq!(
            std::fs::read_to_string(root.join("a.rs")).unwrap(),
            "fn mid_name() -> i32 { 1 }\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.rs")).unwrap(),
            "fn call() -> i32 { mid_name() }\n"
        );

        // An out-of-range edit on an open buffer must never fall back to writing disk behind its back.
        let invalid_open = lazecode_core::WorkspaceEdit {
            files: vec![(
                root.join("a.rs"),
                vec![lazecode_text::LspTextEdit::new(99, 0, 99, 5, "broken")],
            )],
        };
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::ApplyWorkspaceEdit(invalid_open),
        );
        assert_eq!(
            std::fs::read_to_string(root.join("a.rs")).unwrap(),
            "fn mid_name() -> i32 { 1 }\n",
            "failed open-buffer edit must not touch disk"
        );
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(a_tab).map(|t| &t.kind) {
            assert_eq!(file.doc.text(), "fn mid_name() -> i32 { 1 }\n");
        }

        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let secret = outside.path().join("secret.rs");
            std::fs::write(&secret, "fn final_fn() {}\n").unwrap();
            let link = root.join("link.rs");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            let sym_edit = lazecode_core::WorkspaceEdit {
                files: vec![(
                    link,
                    vec![lazecode_text::LspTextEdit::new(0, 3, 0, 11, "pwned")],
                )],
            };
            run_command(
                &mut queue,
                &mut model,
                &mut runtime,
                Command::ApplyWorkspaceEdit(sym_edit),
            );
            assert_eq!(
                std::fs::read_to_string(&secret).unwrap(),
                "fn final_fn() {}\n",
                "ApplyWorkspaceEdit must not follow a closed leaf symlink"
            );

            let nested_target = outside.path().join("nested.rs");
            std::fs::write(&nested_target, "fn final_fn() {}\n").unwrap();
            let dir_link = root.join("dir_link");
            std::os::unix::fs::symlink(outside.path(), &dir_link).unwrap();
            let ancestor_sym_edit = lazecode_core::WorkspaceEdit {
                files: vec![(
                    dir_link.join("nested.rs"),
                    vec![lazecode_text::LspTextEdit::new(0, 3, 0, 11, "pwned")],
                )],
            };
            run_command(
                &mut queue,
                &mut model,
                &mut runtime,
                Command::ApplyWorkspaceEdit(ancestor_sym_edit),
            );
            assert_eq!(
                std::fs::read_to_string(&nested_target).unwrap(),
                "fn final_fn() {}\n",
                "ApplyWorkspaceEdit must not write through a symlinked ancestor directory"
            );
        }

        // Open buffers wait for the background disk worker to finish and are not
        // clobbered if the user edits them while the disk job is in flight.
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(a_tab).map(|t| &t.kind) {
            assert_eq!(file.doc.text(), "fn mid_name() -> i32 { 1 }\n");
        }
        let concurrent_edit = lazecode_core::WorkspaceEdit {
            files: vec![
                (
                    root.join("a.rs"),
                    vec![lazecode_text::LspTextEdit::new(0, 3, 0, 11, "next_fn")],
                ),
                (
                    root.join("b.rs"),
                    vec![lazecode_text::LspTextEdit::new(0, 19, 0, 27, "next_fn")],
                ),
            ],
        };
        queue.execute(
            &mut model,
            &mut runtime,
            Command::ApplyWorkspaceEdit(concurrent_edit),
        );
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(a_tab).map(|t| &t.kind) {
            assert_eq!(
                file.doc.text(),
                "fn mid_name() -> i32 { 1 }\n",
                "open buffer must not mutate before MultiFileEditDone completes"
            );
        }
        if let Some(TabKind::File(file)) =
            model.projects[0].tab_mut_by_id(a_tab).map(|t| &mut t.kind)
        {
            file.doc.insert_char('/');
        }
        while !queue.in_flight.is_empty() {
            let completion = queue
                .rx
                .recv_timeout(std::time::Duration::from_secs(60))
                .expect("job completion");
            queue.apply(&mut model, &mut runtime, completion);
        }
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(a_tab).map(|t| &t.kind) {
            assert!(
                file.doc.text().starts_with('/'),
                "user's concurrent edit must not be overwritten: {:?}",
                file.doc.text()
            );
        }

        // A lossy-decoded file must never be rewritten by a workspace symbol edit.
        let lossy = root.join("lossy.bin");
        let original = vec![0xEF, 0xBB, 0xBF, b'f', 0xFF, b'o', b'o'];
        std::fs::write(&lossy, &original).unwrap();
        let lossy_edit = lazecode_core::WorkspaceEdit {
            files: vec![(
                lossy.clone(),
                vec![lazecode_text::LspTextEdit::new(0, 0, 0, 1, "X")],
            )],
        };
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::ApplyWorkspaceEdit(lossy_edit),
        );
        assert_eq!(
            std::fs::read(&lossy).unwrap(),
            original,
            "ApplyWorkspaceEdit must skip lossily decoded files"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let readonly = root.join("readonly.rs");
            std::fs::write(&readonly, "fn old_name() {}\n").unwrap();
            std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o444)).unwrap();
            let readonly_edit = lazecode_core::WorkspaceEdit {
                files: vec![(
                    readonly.clone(),
                    vec![lazecode_text::LspTextEdit::new(0, 3, 0, 11, "next_fn")],
                )],
            };
            run_command(
                &mut queue,
                &mut model,
                &mut runtime,
                Command::ApplyWorkspaceEdit(readonly_edit),
            );
            assert_eq!(
                std::fs::read_to_string(&readonly).unwrap(),
                "fn old_name() {}\n",
                "ApplyWorkspaceEdit must skip closed read-only files"
            );
            std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o644)).unwrap();
        }

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn discard_files_and_apply_patch_capture_local_history_and_restore_recovers_edits() {
        let (root, remote) = temp_repo("discard-rollback-lh");
        let hist_dir = tempfile::tempdir().unwrap();
        git_ok(&root, &["init", "-q", "-b", "main"]);
        git_ok(&root, &["config", "user.name", "T"]);
        git_ok(&root, &["config", "user.email", "t@e"]);
        commit(&root, "tracked.txt", "line1\nline2\n", "init");

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        model.projects[0].local_history_base = Some(hist_dir.path().to_path_buf());
        let tab_id = model.open_file_in(0, root.join("tracked.txt")).unwrap();

        // Dirty tracked file on disk + discard -> BeforeDiscard captured, then RestoreLocalHistory recovers.
        std::fs::write(root.join("tracked.txt"), "line1\nvaluable_wip\n").unwrap();
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::DiscardFiles(vec!["tracked.txt".into()]),
        );
        assert_eq!(
            std::fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "line1\nline2\n"
        );
        let store = model.local_history_for(&root);
        let discard_entry = store
            .list_entries_for_path("tracked.txt", false)
            .into_iter()
            .find(|(e, _)| e.kind == lazecode_core::HistoryActionKind::BeforeDiscard)
            .expect("DiscardFiles must record BeforeDiscard in Local History")
            .0
            .id;

        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::RestoreLocalHistory {
                root: root.clone(),
                entry_id: discard_entry,
                rel_path: "tracked.txt".into(),
                before_side: true,
            },
        );
        assert_eq!(
            std::fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "line1\nvaluable_wip\n"
        );
        if let Some(TabKind::File(file)) = model.projects[0].tab_by_id(tab_id).map(|t| &t.kind) {
            assert_eq!(file.doc.text(), "line1\nvaluable_wip\n");
        }

        // Hunk rollback via reverse ApplyPatch captures BeforeRollback in Local History.
        let diff_patch = git_ok(&root, &["diff", "tracked.txt"]);
        assert!(!diff_patch.is_empty());
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::ApplyPatch {
                patch: diff_patch,
                cached: false,
                reverse: true,
                root: root.clone(),
            },
        );
        assert_eq!(
            std::fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "line1\nline2\n"
        );
        assert!(store
            .list_entries_for_path("tracked.txt", false)
            .iter()
            .any(|(e, _)| e.kind == lazecode_core::HistoryActionKind::BeforeRollback));

        // Close an open tab & reopen via Command::ReopenClosedTab. A tab
        // removed by DiscardFiles is intentionally not put on that stack.
        let tab_id = if model.projects[0].tab_by_id(tab_id).is_some() {
            tab_id
        } else {
            model.open_file_in(0, root.join("tracked.txt")).unwrap()
        };
        model.close_tab(0, tab_id);
        assert!(model.projects[0].tabs.is_empty());
        run_command(
            &mut queue,
            &mut model,
            &mut runtime,
            Command::ReopenClosedTab,
        );
        assert_eq!(model.projects[0].tabs.len(), 1);
        assert!(runtime.editor_focus.is_some());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&remote);
    }

    /// Replace-in-files sync must not overwrite a buffer holding unsaved edits:
    /// the replacement text comes from disk and never contains them.
    #[test]
    fn multi_file_sync_leaves_dirty_buffers_alone() {
        let root = std::env::temp_dir().join(format!(
            "lazecode-app-sync-dirty-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("a.txt");
        std::fs::write(&path, "before text\n").unwrap();

        let (mut model, mut runtime, mut queue) = open_command_model(&root);
        let tab_id = model.open_file_in(0, path.clone()).unwrap();
        if let Some(tab) = model.projects[0].tab_mut_by_id(tab_id) {
            if let TabKind::File(file) = &mut tab.kind {
                // Unsaved user edit on top of the on-disk content.
                file.doc.insert_text("// draft\n");
                assert!(file.doc.dirty);
            }
        }

        let snap = lazecode_core::MultiFileEditSnapshot {
            path: path.clone(),
            before_text: "before text\n".into(),
            after_text: "after text\n".into(),
            wrote_disk: true,
            encoding: None,
            eol: lazecode_fs::Eol::Lf,
            had_bom: false,
        };
        // Disk got the replacement; the buffer must keep its unsaved text.
        std::fs::write(&path, "after text\n").unwrap();
        let job_root = model.projects[0].active_root().to_path_buf();
        queue.apply(
            &mut model,
            &mut runtime,
            JobCompletion {
                key: "replace-in-files:test".into(),
                result: JobResult::MultiFileEditDone {
                    root: job_root,
                    history_kind: lazecode_core::HistoryActionKind::ReplaceInFiles,
                    label: "Replace".into(),
                    files: vec![snap],
                    message: "done".into(),
                    ok: true,
                    refresh: false,
                    sync_open_buffers: true,
                },
            },
        );

        let tab = model.projects[0].tab_by_id(tab_id).unwrap();
        let TabKind::File(file) = &tab.kind else {
            panic!("expected file tab");
        };
        assert!(file.doc.dirty, "dirty buffer must stay dirty");
        assert_eq!(file.doc.text(), "// draft\nbefore text\n");

        // A clean buffer tracking the same path is synced in place.
        if let Some(tab) = model.projects[0].tab_mut_by_id(tab_id) {
            if let TabKind::File(file) = &mut tab.kind {
                let _ = file.doc.reload();
                assert!(!file.doc.dirty);
            }
        }
        let snap = lazecode_core::MultiFileEditSnapshot {
            path: path.clone(),
            before_text: "after text\n".into(),
            after_text: "final text\n".into(),
            wrote_disk: true,
            encoding: None,
            eol: lazecode_fs::Eol::Lf,
            had_bom: false,
        };
        std::fs::write(&path, "final text\n").unwrap();
        let job_root = model.projects[0].active_root().to_path_buf();
        queue.apply(
            &mut model,
            &mut runtime,
            JobCompletion {
                key: "replace-in-files:test2".into(),
                result: JobResult::MultiFileEditDone {
                    root: job_root,
                    history_kind: lazecode_core::HistoryActionKind::ReplaceInFiles,
                    label: "Replace".into(),
                    files: vec![snap],
                    message: "done".into(),
                    ok: true,
                    refresh: false,
                    sync_open_buffers: true,
                },
            },
        );
        let tab = model.projects[0].tab_by_id(tab_id).unwrap();
        let TabKind::File(file) = &tab.kind else {
            panic!("expected file tab");
        };
        assert_eq!(file.doc.text(), "final text\n");
        assert!(!file.doc.dirty);

        let _ = std::fs::remove_dir_all(&root);
    }
}
