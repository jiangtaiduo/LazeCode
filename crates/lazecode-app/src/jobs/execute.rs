//! Command dispatch: one arm per `Command`, each spawning the matching
//! background job.

use std::path::Path;

use super::*;
fn move_discard_trash_paths(
    root: &Path,
    rel_path: &str,
    trashed: &mut std::collections::HashSet<PathBuf>,
) -> Result<(), String> {
    let paths = lazecode_git::paths_to_trash_before_discard(root, rel_path)
        .map_err(|err| err.to_string())?;
    for rel in paths {
        let abs = root.join(&rel);
        if !trashed.insert(abs.clone()) {
            continue;
        }
        if std::fs::symlink_metadata(&abs).is_ok() {
            lazecode_fs::move_to_trash(&abs).map_err(|err| format!("{rel}: {err}"))?;
        }
    }
    Ok(())
}

/// True when `path` itself is a symlink or traverses a symlink under any open
/// workspace root (or has a symlinked immediate parent when outside those roots).
fn has_symlink_target_or_ancestor(roots: &[PathBuf], path: &Path) -> bool {
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return true;
    }
    for root in roots {
        if root.as_os_str().is_empty() {
            continue;
        }
        let canon_root = lazecode_core::settings::canonical(root);
        let matched = path
            .strip_prefix(root)
            .ok()
            .map(|rel| (root.as_path(), rel))
            .or_else(|| {
                path.strip_prefix(&canon_root)
                    .ok()
                    .map(|rel| (canon_root.as_path(), rel))
            });
        if let Some((base, rel)) = matched {
            let mut cur = base.to_path_buf();
            for comp in rel.components() {
                cur.push(comp);
                if std::fs::symlink_metadata(&cur).is_ok_and(|meta| meta.file_type().is_symlink()) {
                    return true;
                }
            }
            return false;
        }
    }
    path.parent().is_some_and(|parent| {
        std::fs::symlink_metadata(parent).is_ok_and(|meta| meta.file_type().is_symlink())
    })
}

/// Validate that a repo-relative path has only normal segments (no `..` or root).
fn safe_rel_path(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() {
        return None;
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some(root.join(rel_path))
}

/// Check whether `dir_abs` on disk contains exclusively files/symlinks present
/// in `selected` (no `.git`, no unselected files, no empty subdirectories).
fn dir_covered_exclusively_by_selected(
    root: &Path,
    dir_abs: &Path,
    selected: &HashSet<&str>,
) -> bool {
    let Ok(read_dir) = std::fs::read_dir(dir_abs) else {
        return false;
    };
    let mut had_entry = false;
    for entry in read_dir {
        let Ok(entry) = entry else {
            return false;
        };
        if entry.file_name().eq_ignore_ascii_case(".git") {
            return false;
        }
        let Ok(ty) = entry.file_type() else {
            return false;
        };
        let path = entry.path();
        if ty.is_dir() {
            if !dir_covered_exclusively_by_selected(root, &path, selected) {
                return false;
            }
            had_entry = true;
        } else if ty.is_file() || ty.is_symlink() {
            let Ok(rel) = path.strip_prefix(root) else {
                return false;
            };
            let rel_str = rel.to_string_lossy();
            if !selected.contains(rel_str.as_ref()) {
                return false;
            }
            had_entry = true;
        } else {
            return false;
        }
    }
    had_entry
}

/// Coalesce purely-untracked directory subtrees into single trash targets so
/// deleting thousands of files (e.g. `node_modules`) never sends thousands of
/// individual trash requests while keeping ignored/tracked siblings untouched.
fn resolve_untracked_trash_targets(root: &Path, paths: &[String]) -> Vec<PathBuf> {
    if paths.len() <= 16 {
        return paths
            .iter()
            .filter_map(|p| safe_rel_path(root, p))
            .collect();
    }
    let selected: HashSet<&str> = paths.iter().map(String::as_str).collect();
    #[derive(Default)]
    struct Node<'a> {
        dirs: std::collections::BTreeMap<&'a str, Node<'a>>,
        files: Vec<&'a str>,
    }
    let mut tree = Node::default();
    for path in paths {
        if safe_rel_path(root, path).is_none() {
            continue;
        }
        let mut cur = &mut tree;
        let parts: Vec<&str> = path.split('/').collect();
        for seg in &parts[..parts.len().saturating_sub(1)] {
            cur = cur.dirs.entry(*seg).or_default();
        }
        cur.files.push(path.as_str());
    }
    fn collect_targets(
        root: &Path,
        prefix: &str,
        node: &Node<'_>,
        selected: &HashSet<&str>,
        out: &mut Vec<PathBuf>,
    ) {
        for (seg, child) in &node.dirs {
            let dir_rel = if prefix.is_empty() {
                (*seg).to_string()
            } else {
                format!("{prefix}/{seg}")
            };
            let dir_abs = root.join(&dir_rel);
            if dir_covered_exclusively_by_selected(root, &dir_abs, selected) {
                out.push(dir_abs);
            } else {
                collect_targets(root, &dir_rel, child, selected, out);
            }
        }
        for file_rel in &node.files {
            if let Some(abs) = safe_rel_path(root, file_rel) {
                out.push(abs);
            }
        }
    }
    let mut out = Vec::new();
    collect_targets(root, "", &tree, &selected, &mut out);
    out
}

/// Localize well-known English diagnostics emitted by git CLI / `lazecode_git`
/// when `zh` is enabled; unknown messages pass through untouched.
fn localize_git_error(err: &str, zh: bool) -> String {
    if !zh {
        return err.to_string();
    }
    let trimmed = err.trim();
    if let Some(files) = trimmed.strip_prefix("stash applied with conflicts:") {
        return format!("恢复贮藏时发生冲突：{}", files.trim());
    }
    if trimmed.contains("rebase conflict: resolve the unmerged files") {
        return "变基冲突：请先解决未合并的文件".to_string();
    }
    if trimmed.contains("no rebase in progress") {
        return "当前没有进行中的变基".to_string();
    }
    if trimmed.contains("no cherry-pick in progress") {
        return "当前没有进行中的 Cherry-Pick".to_string();
    }
    if trimmed.contains("no revert in progress") {
        return "当前没有进行中的 Revert".to_string();
    }
    if trimmed.contains("merge conflict: resolve the unmerged files") {
        return "存在合并冲突：请先解决未合并的文件".to_string();
    }
    if trimmed.contains("there is no merge to abort") || trimmed.contains("MERGE_HEAD missing") {
        return "当前没有进行中的合并".to_string();
    }
    if trimmed.contains("already checked out in worktree") {
        return format!("目标分支已在其他工作树检出：{trimmed}");
    }
    if trimmed.contains("checked out in worktree") {
        return format!("该分支正在其他工作树使用，无法直接操作：{trimmed}");
    }
    if trimmed.contains("has staged or unstaged changes")
        || trimmed.contains("working tree has uncommitted changes")
    {
        return "工作区存在未提交的更改，请先提交或贮藏后再试".to_string();
    }
    if trimmed.contains("unselected local change would be carried to") {
        return format!(
            "存在未选中的本地更改会随分支切换带走，请先提交、贮藏或一并包含：{trimmed}"
        );
    }
    if trimmed.contains("cannot cherry-pick while HEAD is detached") {
        return "分离头指针状态下无法拣选更改到其他分支".to_string();
    }
    if trimmed.contains("has no upstream") || trimmed.contains("There is no tracking information") {
        return "当前分支未配置上游追踪分支".to_string();
    }
    if trimmed.contains("cannot fast-forward diverged branch") {
        return format!("本地与上游已分叉，无法快进更新：{trimmed}");
    }
    if trimmed.contains("squash selection must be the newest contiguous commits") {
        return "压缩提交必须选中当前分支顶部的连续提交".to_string();
    }
    if trimmed.contains("squashing the root commit is not supported") {
        return "不支持压缩根提交".to_string();
    }
    if trimmed.contains("cannot delete the current branch") {
        return "无法删除当前所在分支".to_string();
    }
    if trimmed.contains("is not tracked in HEAD") {
        return format!("该文件尚未提交到 HEAD：{trimmed}");
    }
    if trimmed.contains("not fully merged") {
        return format!("分支尚未完全合并：{trimmed}");
    }
    err.to_string()
}

fn workspace_edit_payload_hash(
    open_snapshots: &[lazecode_core::MultiFileEditSnapshot],
    disk_edits: &[(PathBuf, Vec<lazecode_text::LspTextEdit>)],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for snapshot in open_snapshots {
        snapshot.path.hash(&mut hasher);
        snapshot.before_text.hash(&mut hasher);
        snapshot.after_text.hash(&mut hasher);
        snapshot.wrote_disk.hash(&mut hasher);
        snapshot.had_bom.hash(&mut hasher);
    }
    for (path, edits) in disk_edits {
        path.hash(&mut hasher);
        for edit in edits {
            edit.start_line.hash(&mut hasher);
            edit.start_character.hash(&mut hasher);
            edit.end_line.hash(&mut hasher);
            edit.end_character.hash(&mut hasher);
            edit.new_text.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Run a multi-commit git mutation sequentially in one worker so queued operations
/// never race on `HEAD` or `.git/index.lock`; stops cleanly at the first failure.
fn run_sequential_git_batch<T, E: std::fmt::Display>(
    items: &[String],
    zh: bool,
    verb_zh: &str,
    verb_en: &str,
    mut op: impl FnMut(&str) -> Result<T, E>,
) -> (bool, String) {
    let total = items.len();
    if total == 0 {
        return (
            true,
            if zh {
                format!("没有需要{verb_zh}的提交")
            } else {
                format!("No commits to {verb_en}")
            },
        );
    }
    let mut done = 0usize;
    for item in items {
        if let Err(err) = op(item) {
            let localized = localize_git_error(&err.to_string(), zh);
            let msg = if done == 0 {
                localized
            } else if zh {
                format!("已完成 {done}/{total}，后续{verb_zh}失败：{localized}")
            } else {
                format!("{verb_en} {done}/{total} succeeded before error: {localized}")
            };
            return (false, msg);
        }
        done += 1;
    }
    let msg = if zh {
        format!("已{verb_zh} {done} 个提交")
    } else {
        format!("{verb_en} {done} commit(s)")
    };
    (true, msg)
}

/// The "commit and push" intent is a one-shot request: a rejected or
/// unqueued commit must not leave the push dialog armed for a later commit.
fn clear_commit_push_intent(model: &mut AppModel) {
    if let Some(project) = model.active_project_mut() {
        project.open_push_after_commit = false;
    }
}

impl JobQueue {
    pub fn execute(&mut self, model: &mut AppModel, runtime: &mut UiRuntime, command: Command) {
        if model
            .active_project()
            .is_some_and(|project| project.is_single_file)
            && matches!(
                &command,
                Command::Search { .. } | Command::ReplaceInFiles { .. }
            )
        {
            model.toast(
                if model.settings.language.is_zh() {
                    "单文件模式没有项目根目录；请从文件所在项目中使用全局搜索"
                } else {
                    "Single files has no project root; open a folder to search across files"
                },
                ToastKind::Warning,
            );
            return;
        }
        match command {
            Command::OpenProjectDialog => {
                let mut directories = Vec::new();
                let mut files = Vec::new();
                for path in pick_open_paths() {
                    if path.is_dir() {
                        directories.push(path);
                    } else if path.is_file() {
                        files.push(path);
                    }
                }
                for directory in directories {
                    self.load_project(directory, model.settings.clone(), model.notifier.clone());
                }
                if !files.is_empty() {
                    match model.open_files(files) {
                        Ok(_) => runtime.clear_terminal_cache(),
                        Err(err) => model.toast(err, ToastKind::Error),
                    }
                }
            }
            Command::SavePatch(paths) => {
                // 稳定版 Create Patch from Local Changes：保存对话框在 UI
                // 线程（与 OpenProjectDialog 同一先例），写文件走后台任务。
                let default_name = match paths.len() {
                    1 => paths[0].rsplit('/').next().unwrap_or("changes").to_string(),
                    _ => "changes".to_string(),
                };
                let Some(dest) = rfd::FileDialog::new()
                    .set_title("Create Patch")
                    .set_file_name(format!("{default_name}.patch"))
                    .add_filter("Patch files", &["patch", "diff"])
                    .save_file()
                else {
                    return;
                };
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let paths = paths.clone();
                self.spawn(
                    "save-patch",
                    format!("patch:{root:?}:{paths:?}:{dest:?}"),
                    move || {
                        let result =
                            lazecode_git::diff_patch_paths(&root, &paths).and_then(|patch| {
                                std::fs::write(&dest, patch).map_err(|err| anyhow::anyhow!("{err}"))
                            });
                        let name = dest
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(()) => {
                                    if zh {
                                        format!("补丁已保存到 {name}")
                                    } else {
                                        format!("Patch saved to {name}")
                                    }
                                }
                                Err(err) => err.to_string(),
                            },
                            ok: result.is_ok(),
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::OpenProject(path) => {
                if path.is_file() {
                    match model.open_files(vec![path]) {
                        Ok(_) => runtime.clear_terminal_cache(),
                        Err(err) => model.toast(err, ToastKind::Error),
                    }
                } else {
                    self.load_project(path, model.settings.clone(), model.notifier.clone());
                }
            }
            Command::CloneRepository { url, dest } => {
                if model.should_quit {
                    return;
                }
                let zh = model.settings.language.is_zh();
                let dest_display = dest.display().to_string();
                let canon_dest = dest
                    .parent()
                    .zip(dest.file_name())
                    .map(|(p, name)| lazecode_core::settings::canonical(p).join(name))
                    .unwrap_or_else(|| lazecode_core::settings::canonical(&dest));
                let key = format!("clone:{}", canon_dest.display());
                let cancellation = lazecode_git::CloneCancellation::new();
                let status = self.spawn("clone", key, move || {
                    let result = lazecode_git::clone_with_cancellation(&url, &dest, &cancellation)
                        .map(drop)
                        .map_err(|err| err.to_string());
                    JobResult::CloneFinished { dest, result }
                });
                if status == SpawnStatus::Disconnected {
                    model.toast(
                        if zh {
                            format!("无法启动克隆任务：{dest_display}")
                        } else {
                            format!("Could not start cloning into {dest_display}")
                        },
                        ToastKind::Error,
                    );
                }
            }
            Command::CloseProject(index) => {
                let dirty = model
                    .project_at(index)
                    .is_some_and(|project| project.tabs.iter().any(|tab| tab.is_dirty()));
                if dirty {
                    model.toast(
                        if model.settings.language.is_zh() {
                            "该项目有未保存的文件，请先保存或关闭标签页"
                        } else {
                            "This project has unsaved files; save or close its tabs first"
                        },
                        ToastKind::Warning,
                    );
                } else {
                    // Busy state is probed off-thread; the project closes (or a
                    // confirmation opens) on a later frame.
                    runtime.request_terminal_close(
                        model,
                        lazecode_ui::runtime::TerminalCloseAction::Project(index),
                    );
                }
            }
            Command::ReloadGit => {
                if let Some(project) = model.active_project() {
                    let root = project.active_root().to_path_buf();
                    self.refresh_git(root, model.notifier.clone());
                }
            }
            Command::ReloadTree => {
                let settings = model.settings.clone();
                if let Some(project) = model.active_project_mut() {
                    if !project.is_single_file {
                        // Watchers cache the ignore list; a settings edit must
                        // rebuild them before the tree scan starts.
                        project.rebuild_watchers(&settings);
                        let root = project.active_root().to_path_buf();
                        self.refresh_tree(root, Arc::new(settings.ignored_patterns.clone()));
                    }
                }
            }
            Command::Stage(paths) => {
                if let Some(project) = model.active_project() {
                    let root = project.active_root().to_path_buf();
                    let zh = model.settings.language.is_zh();
                    let key = format!("stage:{}:{}", root.display(), paths.join("\u{1}"));
                    let job_root = root.clone();
                    self.spawn("stage", key, move || {
                        let result = lazecode_git::stage(&job_root, &paths);
                        match result {
                            Ok(()) => JobResult::OpDone {
                                root: job_root,
                                message: if zh {
                                    format!("已暂存 {} 个文件", paths.len())
                                } else {
                                    format!("Staged {} files", paths.len())
                                },
                                ok: true,
                                refresh: true,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                            Err(err) => JobResult::OpDone {
                                root: job_root,
                                message: err.to_string(),
                                ok: false,
                                refresh: false,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                        }
                    });
                }
            }
            Command::Unstage(paths) => {
                let zh = model.settings.language.is_zh();
                if let Some(project) = model.active_project_mut() {
                    let root = project.active_root().to_path_buf();
                    let added_paths: std::collections::HashSet<String> = project
                        .changes()
                        .iter()
                        .filter(|c| c.staged == Some(lazecode_git::ChangeKind::Added))
                        .map(|c| c.path.clone())
                        .collect();
                    for path in &paths {
                        if added_paths.contains(path) {
                            project.checked_paths.remove(path);
                        }
                    }
                    let key = format!("unstage:{}:{}", root.display(), payload_hash(&paths));
                    let job_root = root.clone();
                    self.spawn("unstage", key, move || {
                        let result = lazecode_git::unstage(&job_root, &paths);
                        match result {
                            Ok(()) => JobResult::OpDone {
                                root: job_root,
                                message: if zh {
                                    format!("已将 {} 个文件移出暂存区", paths.len())
                                } else {
                                    format!("Unstaged {} files", paths.len())
                                },
                                ok: true,
                                refresh: true,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                            Err(err) => JobResult::OpDone {
                                root: job_root,
                                message: localize_git_error(&err.to_string(), zh),
                                ok: false,
                                refresh: false,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                        }
                    });
                }
            }
            Command::Commit => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let message = project.commit_message.clone();
                let amend = project.amend;
                let paths = project.checked_changes();
                let excluded: Vec<String> = project
                    .changes()
                    .iter()
                    .map(|change| change.path.clone())
                    .filter(|path| !paths.contains(path))
                    .collect();
                let changes = project.changes().len();
                let zh = model.settings.language.is_zh();
                if message.trim().is_empty() {
                    model.toast(
                        if zh {
                            "请先填写提交信息"
                        } else {
                            "Add a commit message first"
                        },
                        ToastKind::Warning,
                    );
                    clear_commit_push_intent(model);
                    return;
                }
                if changes == 0 && !amend {
                    model.toast(
                        if zh {
                            "没有可提交内容"
                        } else {
                            "Nothing to commit"
                        },
                        ToastKind::Warning,
                    );
                    clear_commit_push_intent(model);
                    return;
                }
                let key = commit_key(&root, &paths, &excluded, &message, amend);
                let job_root = root.clone();
                let status = self.spawn("commit", key, move || {
                    let result =
                        lazecode_git::commit_checked(&job_root, &paths, &excluded, &message, amend);
                    match result {
                        Ok(id) => JobResult::OpDone {
                            root: job_root,
                            message: if zh {
                                format!("已提交 {}", &id[..id.len().min(8)])
                            } else {
                                format!("Committed {}", &id[..id.len().min(8)])
                            },
                            ok: true,
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: true,
                        },
                        Err(err) => JobResult::OpDone {
                            root: job_root,
                            message: err.to_string(),
                            ok: false,
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                    }
                });
                if status == SpawnStatus::Disconnected {
                    clear_commit_push_intent(model);
                    model.toast(
                        if zh {
                            "提交未能启动，请重试"
                        } else {
                            "Commit could not be queued; please retry"
                        },
                        ToastKind::Error,
                    );
                }
            }
            Command::CommitPaths { paths, message } => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let excluded: Vec<String> = project
                    .changes()
                    .iter()
                    .map(|change| change.path.clone())
                    .filter(|path| !paths.contains(path))
                    .collect();
                let zh = model.settings.language.is_zh();
                if message.trim().is_empty() {
                    model.toast(
                        if zh {
                            "请先填写提交信息"
                        } else {
                            "Add a commit message first"
                        },
                        ToastKind::Warning,
                    );
                    return;
                }
                let key = commit_paths_key(&root, &paths, &message);
                let job_root = root.clone();
                let message = message.clone();
                self.spawn("commit-paths", key, move || {
                    let result =
                        lazecode_git::commit_checked(&job_root, &paths, &excluded, &message, false);
                    match result {
                        Ok(id) => JobResult::OpDone {
                            root: job_root,
                            message: if zh {
                                format!("已提交 {}", &id[..id.len().min(8)])
                            } else {
                                format!("Committed {}", &id[..id.len().min(8)])
                            },
                            ok: true,
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                        Err(err) => JobResult::OpDone {
                            root: job_root,
                            message: err.to_string(),
                            ok: false,
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                    }
                });
            }
            Command::ChangelistCreate(name) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let name = name.clone();
                self.spawn(
                    "clist-create",
                    format!("clist:{root:?}:{name}"),
                    move || {
                        let mut lists = lazecode_git::Changelists::open(&root);
                        let result = lists.create_list_checked(&name).map(|_| ());
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已创建变更列表 {name}")
                                    } else {
                                        format!("Created changelist {name}")
                                    }
                                }
                                Err(err) => err.to_string(),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::ChangelistDelete { name, rollback } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let history_store = model.local_history_for(&root);
                let dirty_map = model.dirty_bytes_by_path();
                let name = name.clone();
                self.spawn(
                    "clist-delete",
                    format!("clist-d:{root:?}:{name}:{rollback}"),
                    move || {
                        // rollback=true 逐文件回滚（对齐稳定版 deleteChangelist
                        // 的 Rollback 分支）；否则文件隐式回归默认列表。
                        let mut lists = lazecode_git::Changelists::open(&root);
                        let orphans = match lists.remove_list(&name) {
                            Ok(orphans) => orphans,
                            Err(error) => {
                                return JobResult::OpDone {
                                    root: root.clone(),
                                    message: error.to_string(),
                                    ok: false,
                                    refresh: false,
                                    reload_files: false,
                                    clear_commit_message: false,
                                };
                            }
                        };
                        let result: anyhow::Result<Vec<String>> = if rollback {
                            let mut pre_discard = Vec::new();
                            for path in &orphans {
                                let abs = root.join(path);
                                if std::fs::symlink_metadata(&abs).is_ok() {
                                    pre_discard.extend(
                                        history_store.collect_tree_changes(&abs, true, &dirty_map),
                                    );
                                }
                            }
                            if !pre_discard.is_empty() {
                                let _ = history_store.record(
                                    lazecode_core::HistoryActionKind::BeforeDiscard,
                                    format!("{} item(s)", orphans.len()),
                                    pre_discard,
                                );
                            }
                            let mut first_error: Option<anyhow::Error> = None;
                            let mut trashed_paths = std::collections::HashSet::new();
                            for path in &orphans {
                                if let Err(err) =
                                    move_discard_trash_paths(&root, path, &mut trashed_paths)
                                {
                                    if first_error.is_none() {
                                        first_error = Some(anyhow::anyhow!(err));
                                    }
                                    continue;
                                }
                                if let Err(err) = lazecode_git::discard_file_changes(&root, path) {
                                    if first_error.is_none() {
                                        first_error = Some(err);
                                    }
                                }
                            }
                            match first_error {
                                None => Ok(orphans),
                                Some(err) => Err(err),
                            }
                        } else {
                            Ok(orphans)
                        };
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(orphans) => {
                                    if zh {
                                        format!("已删除变更列表 {name}（{} 个文件）", orphans.len())
                                    } else {
                                        format!(
                                            "Deleted changelist {name} ({} files)",
                                            orphans.len()
                                        )
                                    }
                                }
                                Err(err) => err.to_string(),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: rollback,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::ChangelistAssign { paths, list } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let paths = paths.clone();
                let count = paths.len();
                self.spawn(
                    "clist-assign",
                    format!("clist-a:{root:?}:{list}:{paths:?}"),
                    move || {
                        let mut lists = lazecode_git::Changelists::open(&root);
                        match lists.assign_many(&paths, &list) {
                            Ok(()) => JobResult::OpDone {
                                root,
                                message: if zh {
                                    format!("已移动 {count} 个文件到 {list}")
                                } else {
                                    format!("Moved {count} files to {list}")
                                },
                                ok: true,
                                refresh: true,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                            Err(error) => JobResult::OpDone {
                                root,
                                message: error.to_string(),
                                ok: false,
                                refresh: false,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                        }
                    },
                );
            }
            Command::CompareBranches {
                left,
                right,
                left_path,
                right_path,
            } => {
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "cb",
                    format!("cb:{root:?}:{left}:{right}:{left_path}:{right_path}"),
                    move || {
                        let result = lazecode_git::compare_branches(
                            &root,
                            &left,
                            &right,
                            Some(&left_path),
                            Some(&right_path),
                            1000,
                        )
                        .map_err(|err| err.to_string());
                        JobResult::CompareBranchesLoaded {
                            root,
                            left,
                            right,
                            left_path,
                            right_path,
                            result,
                        }
                    },
                );
            }
            Command::CompareBranchesMore {
                side,
                exclude,
                include,
                limit,
                path,
            } => {
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "cb-more",
                    format!("cbm:{root:?}:{side}:{exclude}:{include}:{limit}:{path}"),
                    move || {
                        // 多取 1 条探测截断（对齐稳定版 fetch_limit=limit+1）。
                        let options = lazecode_git::LogOptions {
                            limit: limit + 1,
                            branch: Some(format!("{exclude}..{include}")),
                            topo_order: true,
                            path: (!path.is_empty()).then_some(path.clone()),
                            ..Default::default()
                        };
                        let result = lazecode_git::log(&root, options)
                            .map(|mut commits| {
                                let truncated = commits.len() > limit;
                                commits.truncate(limit);
                                (commits, truncated)
                            })
                            .map_err(|err| err.to_string());
                        JobResult::CompareBranchesCommits {
                            root,
                            side,
                            exclude,
                            include,
                            result,
                        }
                    },
                );
            }
            Command::CompareFiles {
                key,
                commit,
                from,
                to,
            } => {
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("cb-files", format!("cbf:{root:?}:{key}"), move || {
                    let result = if !commit.is_empty() {
                        lazecode_git::commit_files(&root, &commit)
                    } else {
                        lazecode_git::compare_commits(&root, &from, &to)
                    }
                    .map_err(|err| err.to_string());
                    JobResult::CompareFilesLoaded { root, key, result }
                });
            }
            Command::CheckoutBranch(name) => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let dirty = project
                    .tabs
                    .iter()
                    .any(|tab| matches!(tab.kind, TabKind::File(_)) && tab.is_dirty());
                if dirty {
                    model.toast(
                        if model.settings.language.is_zh() {
                            "切换分支前请先保存或放弃编辑器中的未保存修改"
                        } else {
                            "Save or discard editor changes before switching branches"
                        },
                        ToastKind::Warning,
                    );
                    return;
                }
                let root = project.active_root().to_path_buf();
                let zh = model.settings.language.is_zh();
                let key = format!("checkout:{}:{name}", root.display());
                let job_root = root.clone();
                self.spawn("checkout", key, move || {
                    let result = lazecode_git::checkout_branch(&job_root, &name);
                    match result {
                        Ok(()) => JobResult::OpDone {
                            root: job_root,
                            message: if zh {
                                format!("已切换到 {name}")
                            } else {
                                format!("Checked out {name}")
                            },
                            ok: true,
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        },
                        Err(err) => JobResult::OpDone {
                            root: job_root,
                            message: localize_git_error(&err.to_string(), zh),
                            ok: false,
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                    }
                });
            }
            Command::CheckoutAndRebase { branch, onto } => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let dirty = project
                    .tabs
                    .iter()
                    .any(|tab| matches!(tab.kind, TabKind::File(_)) && tab.is_dirty());
                if dirty {
                    model.toast(
                        if model.settings.language.is_zh() {
                            "切换分支前请先保存或放弃编辑器中的未保存修改"
                        } else {
                            "Save or discard editor changes before switching branches"
                        },
                        ToastKind::Warning,
                    );
                    return;
                }
                let root = project.active_root().to_path_buf();
                let zh = model.settings.language.is_zh();
                self.spawn(
                    "checkout-rebase",
                    format!("crb:{root:?}:{branch}:{onto}"),
                    move || {
                        if let Err(err) = lazecode_git::checkout_branch(&root, &branch) {
                            return JobResult::OpDone {
                                root,
                                message: localize_git_error(&err.to_string(), zh),
                                ok: false,
                                refresh: false,
                                reload_files: false,
                                clear_commit_message: false,
                            };
                        }
                        let result = lazecode_git::rebase(&root, &onto);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已切换到 {branch} 并变基到 {onto}")
                                    } else {
                                        format!("Checked out {branch} and rebased onto {onto}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::LoadConflictContent { path } => {
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "conflict-content",
                    format!("conflict:{root:?}:{path}"),
                    move || {
                        let result = lazecode_git::merge_file_content(&root, &path)
                            .map_err(|err| err.to_string());
                        JobResult::ConflictContentLoaded { root, path, result }
                    },
                );
            }
            Command::CreateBranch {
                name,
                start_point,
                checkout,
            } => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let zh = model.settings.language.is_zh();
                let key = format!(
                    "branch:{}:{name}:{}:{checkout}",
                    root.display(),
                    start_point.as_deref().unwrap_or("")
                );
                let job_root = root.clone();
                self.spawn("branch", key, move || {
                    let result = lazecode_git::create_branch_from(
                        &job_root,
                        &name,
                        start_point.as_deref(),
                        checkout,
                    );
                    match result {
                        Ok(()) => JobResult::OpDone {
                            root: job_root,
                            message: if zh {
                                if let Some(start) = start_point.as_deref() {
                                    format!("已从 {start} 创建分支 {name}")
                                } else {
                                    format!("已创建分支 {name}")
                                }
                            } else if let Some(start) = start_point.as_deref() {
                                format!("Created branch {name} from {start}")
                            } else {
                                format!("Created branch {name}")
                            },
                            ok: true,
                            refresh: true,
                            reload_files: checkout,
                            clear_commit_message: false,
                        },
                        Err(err) => JobResult::OpDone {
                            root: job_root,
                            message: err.to_string(),
                            ok: false,
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                    }
                });
            }
            Command::DeleteBranch { name, force } => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let zh = model.settings.language.is_zh();
                let key = delete_branch_key(&root, &name, force);
                let job_root = root.clone();
                self.spawn("delete-branch", key, move || {
                    let result = if force {
                        lazecode_git::force_delete_branch(&job_root, &name)
                    } else {
                        lazecode_git::delete_branch(&job_root, &name)
                    };
                    match result {
                        Ok(()) => JobResult::OpDone {
                            root: job_root,
                            message: if zh {
                                format!("已删除分支 {name}")
                            } else {
                                format!("Deleted branch {name}")
                            },
                            ok: true,
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                        Err(err) if !force && err.to_string().contains("not fully merged") => {
                            JobResult::BranchDeleteNeedsForce {
                                root: job_root,
                                name,
                            }
                        }
                        Err(err) => JobResult::OpDone {
                            root: job_root,
                            message: localize_git_error(&err.to_string(), zh),
                            ok: false,
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                    }
                });
            }
            Command::DeleteBranches { names, force } => {
                let zh = model.settings.language.is_zh();
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let key = format!(
                    "delete-branches:{}:{force}:{}",
                    root.display(),
                    payload_hash(&names)
                );
                self.spawn("delete-branches", key, move || {
                    let branches = lazecode_git::branches(&root).unwrap_or_default();
                    let tags = lazecode_git::tags(&root).unwrap_or_default();
                    let mut deleted = 0usize;
                    let mut errors: Vec<String> = Vec::new();
                    for name in &names {
                        let res: Result<(), anyhow::Error> =
                            if branches.iter().any(|b| b.remote && b.name == *name) {
                                lazecode_git::delete_remote_branch(&root, name).map(drop)
                            } else if branches.iter().any(|b| !b.remote && b.name == *name) {
                                if force {
                                    lazecode_git::force_delete_branch(&root, name)
                                } else {
                                    lazecode_git::delete_branch(&root, name)
                                }
                            } else if tags.iter().any(|t| t == name) {
                                lazecode_git::delete_tag(&root, name)
                            } else {
                                Err(anyhow::anyhow!("ref '{name}' does not exist"))
                            };
                        match res {
                            Ok(()) => deleted += 1,
                            Err(err) => errors.push(format!(
                                "{name}: {}",
                                localize_git_error(&err.to_string(), zh)
                            )),
                        }
                    }
                    let ok = errors.is_empty();
                    let message = if ok {
                        if zh {
                            format!("已删除 {deleted} 个引用")
                        } else {
                            format!("Deleted {deleted} ref(s)")
                        }
                    } else if deleted == 0 {
                        errors.join("; ")
                    } else if zh {
                        format!("已删除 {deleted} 个，部分失败：{}", errors.join("; "))
                    } else {
                        format!("Deleted {deleted}; failed: {}", errors.join("; "))
                    };
                    JobResult::OpDone {
                        root,
                        message,
                        ok,
                        refresh: deleted > 0,
                        reload_files: false,
                        clear_commit_message: false,
                    }
                });
            }
            Command::DeleteRemoteBranch(name) => {
                let zh = model.settings.language.is_zh();
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let key = format!("delete-remote-branch:{}:{name}", root.display());
                let job_root = root.clone();
                self.spawn("delete-remote-branch", key, move || {
                    let result = lazecode_git::delete_remote_branch(&job_root, &name);
                    JobResult::OpDone {
                        root: job_root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    format!("已删除远程分支 {name}")
                                } else {
                                    format!("Deleted remote branch {name}")
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: result.is_ok(),
                        reload_files: false,
                        clear_commit_message: false,
                    }
                });
            }
            Command::RenameBranch { from, to } => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let zh = model.settings.language.is_zh();
                let key = format!("rename-branch:{}:{from}:{to}", root.display());
                let job_root = root.clone();
                self.spawn("rename-branch", key, move || {
                    let result = lazecode_git::rename_branch(&job_root, &from, &to);
                    match result {
                        Ok(_) => JobResult::OpDone {
                            root: job_root,
                            message: if zh {
                                format!("已重命名分支 {from} → {to}")
                            } else {
                                format!("Renamed branch {from} → {to}")
                            },
                            ok: true,
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                        Err(err) => JobResult::OpDone {
                            root: job_root,
                            message: localize_git_error(&err.to_string(), zh),
                            ok: false,
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                    }
                });
            }
            Command::CreateTag {
                name,
                commit,
                message,
            } => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let zh = model.settings.language.is_zh();
                let key = format!(
                    "create-tag:{}:{name}:{commit}:{}",
                    root.display(),
                    payload_hash(&message)
                );
                let job_root = root.clone();
                self.spawn("create-tag", key, move || {
                    let result =
                        lazecode_git::create_tag(&job_root, &name, &commit, message.as_deref());
                    match result {
                        Ok(()) => JobResult::OpDone {
                            root: job_root,
                            message: if zh {
                                format!("已创建标签 {name}")
                            } else {
                                format!("Created tag {name}")
                            },
                            ok: true,
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                        Err(err) => JobResult::OpDone {
                            root: job_root,
                            message: localize_git_error(&err.to_string(), zh),
                            ok: false,
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                    }
                });
            }
            Command::DeleteTag(name) => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let zh = model.settings.language.is_zh();
                let key = format!("delete-tag:{}:{name}", root.display());
                let job_root = root.clone();
                self.spawn("delete-tag", key, move || {
                    let result = lazecode_git::delete_tag(&job_root, &name);
                    match result {
                        Ok(()) => JobResult::OpDone {
                            root: job_root,
                            message: if zh {
                                format!("已删除标签 {name}")
                            } else {
                                format!("Deleted tag {name}")
                            },
                            ok: true,
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                        Err(err) => JobResult::OpDone {
                            root: job_root,
                            message: localize_git_error(&err.to_string(), zh),
                            ok: false,
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        },
                    }
                });
            }
            Command::FetchAll => {
                let Some(project) = model.active_project() else {
                    model.toast(
                        if model.settings.language.is_zh() {
                            "没有活动项目"
                        } else {
                            "No active project"
                        },
                        ToastKind::Warning,
                    );
                    return;
                };
                let root = project.active_root().to_path_buf();
                let zh = model.settings.language.is_zh();
                self.spawn("fetch-all", format!("fetch-all:{root:?}"), move || {
                    let result = lazecode_git::fetch_all(&root);
                    JobResult::OpDone {
                        root: root.clone(),
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已获取全部远程更新".to_string()
                                } else {
                                    "Fetched all remotes".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: result.is_ok(),
                        reload_files: false,
                        clear_commit_message: false,
                    }
                });
            }
            Command::Push {
                remote,
                branch,
                target_branch,
                set_upstream,
                force,
                push_tags,
                tags_mode,
            } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let effective_target = if target_branch.trim().is_empty() {
                    branch.clone()
                } else {
                    target_branch
                };
                self.spawn(
                    "push",
                    format!(
                        "push:{root:?}:{remote}:{branch}:{effective_target}:{set_upstream}:{force}:{push_tags}:{tags_mode:?}"
                    ),
                    move || {
                        let branch_result = lazecode_git::push_to(
                            &root,
                            &remote,
                            &branch,
                            &effective_target,
                            set_upstream,
                            force,
                        );
                        let tags_result = if branch_result.is_ok() && push_tags {
                            Some(match tags_mode {
                                lazecode_core::PushTagsMode::All => {
                                    lazecode_git::push_tags(&root, &remote)
                                }
                                lazecode_core::PushTagsMode::CurrentBranch => {
                                    lazecode_git::push_branch_tags(&root, &remote, &branch)
                                }
                            })
                        } else {
                            None
                        };
                        let result = match (branch_result, tags_result) {
                            (Ok(_text), Some(Err(err))) => Err(anyhow::anyhow!(if zh {
                                format!("分支已推送，但标签推送失败：{err}")
                            } else {
                                format!("branch pushed, but tags failed: {err}")
                            })),
                            (Ok(text), _) => Ok(text),
                            (Err(err), _) => Err(err),
                        };
                        match result {
                            Ok(_text) => JobResult::OpDone {
                                root: root.clone(),
                                message: if zh {
                                    if effective_target == branch {
                                        format!("已推送 {branch} 到 {remote}")
                                    } else {
                                        format!("已推送 {branch} 到 {remote}:{effective_target}")
                                    }
                                } else if effective_target == branch {
                                    format!("Pushed {branch} to {remote}")
                                } else {
                                    format!("Pushed {branch} to {remote}:{effective_target}")
                                },
                                ok: true,
                                refresh: true,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                            Err(err) => JobResult::OpDone {
                                root: root.clone(),
                                message: localize_git_error(&err.to_string(), zh),
                                ok: false,
                                // A branch push may have succeeded before tag
                                // pushing failed; refresh anyway.
                                refresh: true,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                        }
                    },
                );
            }
            Command::PushTag { remote, tag } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "push-tag",
                    format!("push-tag:{root:?}:{remote}:{tag}"),
                    move || {
                        let result = lazecode_git::push_tag(&root, &remote, &tag);
                        JobResult::OpDone {
                            root: root.clone(),
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已推送标签 {tag} 到 {remote}")
                                    } else {
                                        format!("Pushed tag {tag} to {remote}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: result.is_ok(),
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::Pull { mode } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("pull", format!("pull:{root:?}:{mode:?}"), move || {
                    let result = lazecode_git::pull(&root, mode);
                    match result {
                        Ok(text) => JobResult::OpDone {
                            root: root.clone(),
                            message: {
                                if zh {
                                    "已拉取最新提交".to_string()
                                } else {
                                    "Pulled latest commits".to_string()
                                }
                            },
                            ok: true,
                            refresh: true,
                            reload_files: !text.is_empty(),
                            clear_commit_message: false,
                        },
                        Err(err) => JobResult::OpDone {
                            root: root.clone(),
                            message: localize_git_error(&err.to_string(), zh),
                            ok: false,
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        },
                    }
                });
            }
            Command::PullBranch {
                remote_branch,
                mode,
            } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let rb = remote_branch.clone();
                self.spawn(
                    "pull-branch",
                    format!("pull-b:{root:?}:{rb}:{mode:?}"),
                    move || {
                        let result = lazecode_git::pull_branch(&root, &rb, mode);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已将 {rb} 拉取并集成到当前分支")
                                    } else {
                                        format!("Pulled {rb} into current branch")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::UpdateBranches(names) => {
                let zh = model.settings.language.is_zh();
                let Some(project) = model.active_project() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let key = format!("update-branches:{root:?}:{}", payload_hash(&names));
                self.spawn("update-branches", key, move || {
                    let branches = lazecode_git::branches(&root).unwrap_or_default();
                    let has_remote = names
                        .iter()
                        .any(|n| branches.iter().any(|b| b.remote && b.name == *n));
                    let locals: Vec<String> = names
                        .iter()
                        .filter(|n| branches.iter().any(|b| !b.remote && b.name == **n))
                        .cloned()
                        .collect();
                    let mut notes: Vec<String> = Vec::new();
                    let mut errors: Vec<String> = Vec::new();
                    if has_remote {
                        match lazecode_git::fetch_all(&root) {
                            Ok(_) => notes.push(if zh {
                                "已获取远程更新".to_string()
                            } else {
                                "Fetched remote updates".to_string()
                            }),
                            Err(err) => errors.push(localize_git_error(&err.to_string(), zh)),
                        }
                    }
                    let mut updated = 0usize;
                    for branch in &locals {
                        match lazecode_git::update_branch(&root, branch) {
                            Ok(status) => {
                                updated += 1;
                                if locals.len() == 1 && !has_remote {
                                    notes.push(if status.contains("already up to date") {
                                        if zh {
                                            format!("{branch} 已是最新")
                                        } else {
                                            status
                                        }
                                    } else if status.contains("ahead of upstream") {
                                        if zh {
                                            format!("{branch} 领先于上游")
                                        } else {
                                            status
                                        }
                                    } else if zh {
                                        format!("已更新分支 {branch}")
                                    } else {
                                        status
                                    });
                                }
                            }
                            Err(err) => errors.push(format!(
                                "{branch}: {}",
                                localize_git_error(&err.to_string(), zh)
                            )),
                        }
                    }
                    let ok = errors.is_empty();
                    let message = if !errors.is_empty() {
                        errors.join("; ")
                    } else if !notes.is_empty() && locals.len() <= 1 && !has_remote {
                        notes.join("; ")
                    } else if zh {
                        format!("已更新 {} 个分支", updated + usize::from(has_remote))
                    } else {
                        format!("Updated {} target(s)", updated + usize::from(has_remote))
                    };
                    JobResult::OpDone {
                        root,
                        message,
                        ok,
                        refresh: true,
                        reload_files: updated > 0,
                        clear_commit_message: false,
                    }
                });
            }
            Command::RemoteAdd { name, url } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "remote-add",
                    remote_add_key(&root, &name, &url),
                    move || {
                        let result = lazecode_git::remote_add(&root, &name, &url);
                        match result {
                            Ok(()) => JobResult::OpDone {
                                root: root.clone(),
                                message: if zh {
                                    format!("已添加远程 {name}")
                                } else {
                                    format!("Added remote {name}")
                                },
                                ok: true,
                                refresh: true,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                            Err(err) => JobResult::OpDone {
                                root: root.clone(),
                                message: err.to_string(),
                                ok: false,
                                refresh: false,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                        }
                    },
                );
            }
            Command::RemoteRemove(name) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "remote-remove",
                    format!("remote-rm:{root:?}:{name}"),
                    move || {
                        let result = lazecode_git::remote_remove(&root, &name);
                        match result {
                            Ok(()) => JobResult::OpDone {
                                root: root.clone(),
                                message: if zh {
                                    format!("已移除远程 {name}")
                                } else {
                                    format!("Removed remote {name}")
                                },
                                ok: true,
                                refresh: true,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                            Err(err) => JobResult::OpDone {
                                root: root.clone(),
                                message: err.to_string(),
                                ok: false,
                                refresh: false,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                        }
                    },
                );
            }
            Command::RemoteRename { from, to } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "remote-rename",
                    format!("remote-rn:{root:?}:{from}:{to}"),
                    move || {
                        let ok = lazecode_git::remote_rename(&root, &from, &to);
                        let message = match &ok {
                            Ok(()) => {
                                if zh {
                                    format!("已重命名远程 {from} → {to}")
                                } else {
                                    format!("Renamed remote {from} → {to}")
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        };
                        JobResult::OpDone {
                            root,
                            message,
                            ok: ok.is_ok(),
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::RemoteSetUrl { name, url } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "remote-url",
                    format!("remote-url:{root:?}:{name}:{url}"),
                    move || {
                        let ok = lazecode_git::remote_set_url(&root, &name, &url);
                        let message = match &ok {
                            Ok(()) => {
                                if zh {
                                    format!("已更新远程 {name}")
                                } else {
                                    format!("Updated remote {name}")
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        };
                        JobResult::OpDone {
                            root,
                            message,
                            ok: ok.is_ok(),
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::RemoteEdit { from, name, url } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "remote-edit",
                    format!("remote-edit:{root:?}:{from}:{name}:{}", payload_hash(&url)),
                    move || {
                        let result = (|| -> anyhow::Result<()> {
                            if from != name {
                                lazecode_git::remote_rename(&root, &from, &name)?;
                            }
                            lazecode_git::remote_set_url(&root, &name, &url)?;
                            Ok(())
                        })();
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(()) => {
                                    if zh {
                                        format!("已更新远程 {name}")
                                    } else {
                                        format!("Updated remote {name}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: result.is_ok(),
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::Merge { ref_name } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("merge", format!("merge:{root:?}:{ref_name}"), move || {
                    let result = lazecode_git::merge(&root, &ref_name);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    format!("已合并 {ref_name}")
                                } else {
                                    format!("Merged {ref_name}")
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::MergeContinue => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("merge-c", format!("mc:{root:?}"), move || {
                    let result = lazecode_git::merge_continue(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "合并已完成".to_string()
                                } else {
                                    "Merge finished".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::MergeAbort => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("merge-a", format!("ma:{root:?}"), move || {
                    let result = lazecode_git::merge_abort(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已中止合并".to_string()
                                } else {
                                    "Merge aborted".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::Rebase { onto } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("rebase", format!("rb:{root:?}:{onto}"), move || {
                    let result = lazecode_git::rebase(&root, &onto);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    format!("已变基到 {onto}")
                                } else {
                                    format!("Rebased onto {onto}")
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::InteractiveRebase { onto, steps } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "rebase-i",
                    format!("rbi:{root:?}:{onto}:{steps:?}"),
                    move || {
                        let result = lazecode_git::rebase_interactive(&root, &onto, &steps);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已完成到 {onto} 的交互式变基")
                                    } else {
                                        format!("Interactive rebase onto {onto} done")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::RebaseContinue => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("rebase-c", format!("rc:{root:?}"), move || {
                    let result = lazecode_git::rebase_continue(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已继续变基".to_string()
                                } else {
                                    "Rebase continuing".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::RebaseAbort => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("rebase-a", format!("ra:{root:?}"), move || {
                    let result = lazecode_git::rebase_abort(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已中止变基".to_string()
                                } else {
                                    "Rebase aborted".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::RebaseSkip => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("rebase-s", format!("rs:{root:?}"), move || {
                    let result = lazecode_git::rebase_skip(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已跳过当前变基提交".to_string()
                                } else {
                                    "Rebase skipped".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::CherryPick { hash } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("cherry-pick", format!("cp:{root:?}:{hash}"), move || {
                    let result = lazecode_git::cherry_pick(&root, &hash);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => if zh {
                                format!("已 cherry-pick {hash}")
                            } else {
                                format!("Cherry-picked {hash}")
                            }
                            .to_string(),
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::CherryPickMany(hashes) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let key = format!("cp-many:{root:?}:{}", payload_hash(&hashes));
                self.spawn("cherry-pick-many", key, move || {
                    let (ok, message) = run_sequential_git_batch(
                        &hashes,
                        zh,
                        "cherry-pick",
                        "Cherry-picked",
                        |hash| lazecode_git::cherry_pick(&root, hash),
                    );
                    JobResult::OpDone {
                        root,
                        message,
                        ok,
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::ContinueCherryPick => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("cp-continue", format!("cpc:{root:?}"), move || {
                    let result = lazecode_git::history::cherry_pick_continue(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "cherry-pick 继续".to_string()
                                } else {
                                    "Cherry-pick continuing".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::AbortCherryPick => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("cp-abort", format!("cpa:{root:?}"), move || {
                    let result = lazecode_git::history::cherry_pick_abort(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "cherry-pick 已中止".to_string()
                                } else {
                                    "Cherry-pick aborted".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::RevertContinue => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("revert-continue", format!("rvc:{root:?}"), move || {
                    let result = lazecode_git::revert_continue(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已继续 Revert".to_string()
                                } else {
                                    "Revert continuing".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::RevertAbort => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("revert-abort", format!("rva:{root:?}"), move || {
                    let result = lazecode_git::revert_abort(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已中止 Revert".to_string()
                                } else {
                                    "Revert aborted".to_string()
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::RevertCommit { hash } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("revert", format!("rv:{root:?}:{hash}"), move || {
                    let result = lazecode_git::revert(&root, &hash);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    format!("已 revert {hash}")
                                } else {
                                    format!("Reverted {hash}")
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::RevertMany(hashes) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let key = format!("rv-many:{root:?}:{}", payload_hash(&hashes));
                self.spawn("revert-many", key, move || {
                    let (ok, message) =
                        run_sequential_git_batch(&hashes, zh, "revert", "Reverted", |hash| {
                            lazecode_git::revert(&root, hash)
                        });
                    JobResult::OpDone {
                        root,
                        message,
                        ok,
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::DropCommit { hash, force } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("drop", format!("drop:{root:?}:{hash}:{force}"), move || {
                    let result = lazecode_git::drop_commit(&root, &hash, force);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    format!("已删除提交 {hash}")
                                } else {
                                    format!("Dropped commit {hash}")
                                }
                            }
                            Err(err) => localize_git_error(&err.to_string(), zh),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::DropCommits { hashes, force } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let key = format!("drop-many:{root:?}:{force}:{}", payload_hash(&hashes));
                self.spawn("drop-many", key, move || {
                    let (ok, message) =
                        run_sequential_git_batch(&hashes, zh, "删除提交", "Dropped", |hash| {
                            lazecode_git::drop_commit(&root, hash, force)
                        });
                    JobResult::OpDone {
                        root,
                        message,
                        ok,
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::ResetTo { hash, mode } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn(
                    "reset",
                    format!("reset:{root:?}:{hash}:{mode:?}"),
                    move || {
                        let result = lazecode_git::reset(&root, &hash, mode);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已重置到 {hash}")
                                    } else {
                                        format!("Reset to {hash}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::SquashCommits { hashes, message } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let hashes = hashes.clone();
                let message = message.clone();
                self.spawn(
                    "squash",
                    format!(
                        "sq:{root:?}:{}:{}",
                        payload_hash(&hashes),
                        payload_hash(&message)
                    ),
                    move || {
                        let result = lazecode_git::squash_commits(&root, &hashes, Some(&message));
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(msg) => {
                                    if zh {
                                        format!("压缩提交成功: {msg}")
                                    } else {
                                        format!("Squash succeeded: {msg}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::AddToVcs(paths) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let paths = paths.clone();
                let job_key = format!("vcsa:{root:?}:{}", payload_hash(&paths));
                self.spawn("vcs-add", job_key, move || {
                    // 对齐稳定版 handleAddToVcs：git add 后刷新快照，
                    // 文件随之移出 Unversioned 组；toast 文案也逐字对齐。
                    let result = lazecode_git::ops::stage(&root, &paths);
                    let what = if paths.len() > 1 {
                        paths.len().to_string()
                    } else {
                        paths
                            .first()
                            .and_then(|path| path.rsplit('/').next())
                            .unwrap_or("")
                            .to_string()
                    };
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(()) => {
                                if zh {
                                    format!("已将 {what} 加入版本控制")
                                } else {
                                    format!("Added {what} to version control")
                                }
                            }
                            Err(err) => {
                                if zh {
                                    format!("加入版本控制失败：{err}")
                                } else {
                                    format!("Failed to add to version control: {err}")
                                }
                            }
                        },
                        ok: result.is_ok(),
                        // 未跟踪 → 已暂存是状态列表的结构性变化，必须刷新。
                        refresh: true,
                        reload_files: false,
                        clear_commit_message: false,
                    }
                });
            }
            Command::DeleteUntrackedPaths(paths) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let history_store = model.local_history_for(&root);
                let dirty_map = model.dirty_bytes_by_path();
                let open_tabs: std::collections::HashMap<PathBuf, (usize, usize)> = model
                    .projects
                    .iter()
                    .flat_map(|p| p.tabs.iter())
                    .filter_map(|tab| match &tab.kind {
                        TabKind::File(file) => Some((
                            lazecode_core::settings::canonical(&file.doc.path),
                            (file.doc.cursor.line, file.doc.cursor.col),
                        )),
                        _ => None,
                    })
                    .collect();
                let paths = paths.clone();
                let job_key = format!("vcstrash:{root:?}:{}", payload_hash(&paths));
                self.spawn("vcs-trash", job_key, move || {
                    let targets = resolve_untracked_trash_targets(&root, &paths);
                    // Snapshot everything before deleting: undo needs the
                    // bytes/cursors of files that no longer exist afterwards.
                    let mut snapshots = Vec::new();
                    for target in &targets {
                        let Ok(meta) = std::fs::symlink_metadata(target) else {
                            continue;
                        };
                        let is_symlink = meta.file_type().is_symlink();
                        let is_dir = meta.is_dir() && !is_symlink;
                        let pending_hist = if is_symlink {
                            Vec::new()
                        } else {
                            history_store.collect_tree_changes(target, true, &dirty_map)
                        };
                        let entries = lazecode_core::capture_deleted_entries(
                            &history_store,
                            target,
                            &dirty_map,
                            &open_tabs,
                        );
                        snapshots.push((
                            target.clone(),
                            pending_hist,
                            lazecode_core::DeletedSnapshot {
                                abs_path: target.clone(),
                                is_dir,
                                entries,
                            },
                        ));
                    }

                    // Delete one at a time so a failure on one item cannot
                    // hide the files that were already trashed.
                    let mut abs_paths: Vec<PathBuf> = Vec::new();
                    let mut failed: Vec<String> = Vec::new();
                    for (path, outcome) in lazecode_fs::file::move_all_to_trash_detailed(&targets) {
                        match outcome {
                            Ok(()) => abs_paths.push(path),
                            Err(err) => failed.push(format!("{}: {err}", path.display())),
                        }
                    }
                    let trashed: std::collections::HashSet<PathBuf> =
                        abs_paths.iter().cloned().collect();
                    let mut pending_hist = Vec::new();
                    let mut deleted_items = Vec::new();
                    for (path, history, item) in snapshots {
                        if trashed.contains(&path) {
                            pending_hist.extend(history);
                            deleted_items.push(item);
                        }
                    }
                    let count = abs_paths.len();
                    let lh_id = if deleted_items.is_empty() {
                        None
                    } else {
                        history_store
                            .record(
                                lazecode_core::HistoryActionKind::Delete,
                                format!("{count} item(s)"),
                                pending_hist,
                            )
                            .ok()
                            .flatten()
                    };
                    let message = if !failed.is_empty() {
                        if zh {
                            format!(
                                "已删除 {count} 项；失败 {} 项：{}",
                                failed.len(),
                                failed.join("；")
                            )
                        } else {
                            format!(
                                "Deleted {count} item(s); {} failed: {}",
                                failed.len(),
                                failed.join("; ")
                            )
                        }
                    } else if count == 1 {
                        let name = abs_paths[0]
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| paths[0].clone());
                        if zh {
                            format!("已删除 {name}（已移入废纸篓，可按 ⌘Z 撤销）")
                        } else {
                            format!("Deleted {name} (moved to the trash, ⌘Z to undo)")
                        }
                    } else if zh {
                        format!("已删除 {count} 个文件（已移入废纸篓，可按 ⌘Z 撤销）")
                    } else {
                        format!("Deleted {count} files (moved to the trash, ⌘Z to undo)")
                    };
                    JobResult::UntrackedDeleted {
                        root,
                        abs_paths,
                        deleted_items,
                        local_history_id: lh_id,
                        failed,
                        message,
                    }
                });
            }
            Command::DiscardFiles(paths) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let history_store = model.local_history_for(&root);
                let dirty_map = model.dirty_bytes_by_path();
                let paths = paths.clone();
                self.spawn("discard", format!("disc:{root:?}:{paths:?}"), move || {
                    // Snapshot pre-discard changes into Local History BEFORE touching disk.
                    let mut pre_discard_hist = Vec::new();
                    for path in &paths {
                        let abs = root.join(path);
                        if std::fs::symlink_metadata(&abs).is_ok() {
                            pre_discard_hist
                                .extend(history_store.collect_tree_changes(&abs, true, &dirty_map));
                        }
                    }
                    if !pre_discard_hist.is_empty() {
                        let _ = history_store.record(
                            lazecode_core::HistoryActionKind::BeforeDiscard,
                            format!("{} item(s)", paths.len()),
                            pre_discard_hist,
                        );
                    }

                    // Roll back per file: a failure on one path must not
                    // suppress the successful subset or hide the failed paths.
                    let mut discarded = Vec::new();
                    let mut failed = Vec::new();
                    let mut trashed_paths = std::collections::HashSet::new();
                    for path in &paths {
                        // Determine untracked/staged-new paths in the worker
                        // rather than trusting the UI's cached change list, and
                        // move them to Trash before discard_file_changes can
                        // unlink them. If Trash fails, skip the path.
                        if let Err(err) = move_discard_trash_paths(&root, path, &mut trashed_paths)
                        {
                            failed.push(format!("{path}: {err}"));
                            continue;
                        }
                        match lazecode_git::discard_file_changes(&root, path) {
                            Ok(()) => discarded.push(path.clone()),
                            Err(err) => failed.push(format!("{path}: {err}")),
                        }
                    }
                    let count = discarded.len();
                    let message = if failed.is_empty() {
                        if zh {
                            format!("已放弃 {count} 个文件的更改（已在本地历史保留快照）")
                        } else {
                            format!("Discarded changes in {count} files (saved in Local History)")
                        }
                    } else if zh {
                        format!(
                            "已放弃 {count} 个文件的更改；以下文件回滚失败：{}",
                            failed.join("; ")
                        )
                    } else {
                        format!(
                            "Discarded changes in {count} files; failed to discard: {}",
                            failed.join("; ")
                        )
                    };
                    JobResult::Discarded {
                        root,
                        paths: discarded,
                        failed,
                        message,
                    }
                });
            }
            Command::CheckoutRevision(revision) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let revision = revision.clone();
                self.spawn(
                    "checkout_rev",
                    format!("corev:{root:?}:{revision}"),
                    move || {
                        let result = lazecode_git::checkout_ref(&root, &revision);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已检出版本 {revision}")
                                    } else {
                                        format!("Checked out revision {revision}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::GitInit => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("init", format!("init:{root:?}"), move || {
                    let result = lazecode_git::git_init(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "Git 仓库初始化成功".to_string()
                                } else {
                                    "Git repository initialized".to_string()
                                }
                            }
                            Err(err) => err.to_string(),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: false,
                        clear_commit_message: false,
                    }
                });
            }
            Command::UndoCommitHead => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("undo_head", format!("undo:{root:?}"), move || {
                    let result = lazecode_git::undo_commit_head(&root);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已撤销 HEAD 提交（保留改动）".to_string()
                                } else {
                                    "Undid HEAD commit".to_string()
                                }
                            }
                            Err(err) => err.to_string(),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::EditCommitMessageHead(message) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let message = message.clone();
                let key = amend_message_key(&root, &message);
                self.spawn("amend_msg", key, move || {
                    let result = lazecode_git::amend_commit_message(&root, &message);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已修改提交信息".to_string()
                                } else {
                                    "Amended commit message".to_string()
                                }
                            }
                            Err(err) => err.to_string(),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: false,
                        clear_commit_message: false,
                    }
                });
            }
            Command::GoToLine(line) => {
                if let Some(project) = model.active_project_mut() {
                    if let Some(active_id) = project.active_tab {
                        if let Some(tab) = project.tab_mut_by_id(active_id) {
                            if let lazecode_core::TabKind::File(file) = &mut tab.kind {
                                let target_line = line.saturating_sub(1);
                                file.doc.cursor.line =
                                    target_line.min(file.doc.line_count().saturating_sub(1));
                                file.doc.cursor.col = 0;
                                file.doc.selection = None;
                                file.doc.scroll_line = target_line.saturating_sub(5) as f32;
                            }
                        }
                    }
                }
            }
            Command::OpenFileAt {
                path,
                line,
                character,
            } => {
                let index = model
                    .projects
                    .iter()
                    .position(|project| {
                        project
                            .worktrees
                            .iter()
                            .any(|worktree| path.starts_with(&worktree.path))
                    })
                    .or(model.active_project);
                let Some(index) = index else {
                    return;
                };
                match model.open_file_in(index, path.clone()) {
                    Ok(tab_id) => {
                        model.active_project = Some(index);
                        if let Some(tab) = model.projects[index].tab_mut_by_id(tab_id) {
                            if let lazecode_core::TabKind::File(file) = &mut tab.kind {
                                let cursor = file.doc.lsp_cursor(line, character);
                                file.doc.set_cursor(cursor, false);
                                file.doc.scroll_line = cursor.line.saturating_sub(6) as f32;
                            }
                        }
                    }
                    Err(error) => {
                        let zh = model.settings.language.is_zh();
                        let message = if zh {
                            format!("无法打开 {}: {error}", path.display())
                        } else {
                            format!("Cannot open {}: {error}", path.display())
                        };
                        model.toast(message, ToastKind::Error);
                    }
                }
            }
            Command::ApplyWorkspaceEdit(edit) => {
                let zh = model.settings.language.is_zh();
                let active_root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                struct OpenEdit {
                    path: PathBuf,
                    edits: Vec<lazecode_text::LspTextEdit>,
                }
                let mut open_snapshots: Vec<lazecode_core::MultiFileEditSnapshot> = Vec::new();
                let mut open_edits: Vec<OpenEdit> = Vec::new();
                let mut disk_edits: Vec<(PathBuf, Vec<lazecode_text::LspTextEdit>)> = Vec::new();
                let mut changed = 0usize;
                for (path, edits) in edit.files {
                    if edits.is_empty() {
                        continue;
                    }
                    let target_canon = lazecode_core::settings::canonical(&path);
                    let mut found = None;
                    for project in &model.projects {
                        for tab in &project.tabs {
                            if let lazecode_core::TabKind::File(file) = &tab.kind {
                                if lazecode_core::settings::canonical(&file.doc.path)
                                    == target_canon
                                {
                                    found = Some((
                                        file.doc.path.clone(),
                                        file.doc.text(),
                                        file.doc.encoding,
                                        file.doc.eol,
                                        file.doc.had_bom,
                                        file.doc.read_only,
                                        file.doc.lossy,
                                    ));
                                    break;
                                }
                            }
                        }
                        if found.is_some() {
                            break;
                        }
                    }
                    let Some((doc_path, before_text, encoding, eol, had_bom, read_only, lossy)) =
                        found
                    else {
                        disk_edits.push((path, edits));
                        continue;
                    };
                    if read_only || lossy {
                        model.toast(
                            if zh {
                                format!(
                                    "{} 为只读或含无法解码字节，未执行符号重命名",
                                    doc_path.display()
                                )
                            } else {
                                format!(
                                    "{} is read-only or contains undecodable bytes; symbol rename skipped it",
                                    doc_path.display()
                                )
                            },
                            ToastKind::Warning,
                        );
                        continue;
                    }
                    // Simulate first so duplicate requests can be rejected
                    // without mutating the live buffer.
                    match lazecode_text::lsp::apply_text_edits(&before_text, &edits) {
                        Ok(after_text) if after_text != before_text => {
                            open_snapshots.push(lazecode_core::MultiFileEditSnapshot {
                                path: doc_path.clone(),
                                before_text,
                                after_text,
                                wrote_disk: false,
                                encoding,
                                eol,
                                had_bom,
                            });
                            open_edits.push(OpenEdit {
                                path: doc_path,
                                edits,
                            });
                            changed += 1;
                        }
                        Ok(_) => {}
                        Err(err) => {
                            model.toast(
                                if zh {
                                    format!("{} 与已打开缓冲区不匹配，已跳过符号重命名：{err}", doc_path.display())
                                } else {
                                    format!(
                                        "{} does not match the open buffer; symbol rename skipped it: {err}",
                                        doc_path.display()
                                    )
                                },
                                ToastKind::Warning,
                            );
                        }
                    }
                }
                let label = if zh {
                    "符号重命名".to_string()
                } else {
                    "Symbol Rename".to_string()
                };
                let apply_open_buffers = |model: &mut AppModel, open_edits: &[OpenEdit]| -> usize {
                    let mut applied = 0usize;
                    for open in open_edits {
                        let canon = lazecode_core::settings::canonical(&open.path);
                        'outer: for project in &mut model.projects {
                            for tab in &mut project.tabs {
                                if let lazecode_core::TabKind::File(file) = &mut tab.kind {
                                    if lazecode_core::settings::canonical(&file.doc.path) == canon {
                                        if file.doc.apply_text_edits(&open.edits) {
                                            applied += 1;
                                        }
                                        break 'outer;
                                    }
                                }
                            }
                        }
                    }
                    applied
                };
                if disk_edits.is_empty() {
                    if changed > 0 {
                        let applied = apply_open_buffers(model, &open_edits);
                        model.record_multi_file_edit(
                            &active_root,
                            lazecode_core::HistoryActionKind::LspRename,
                            label,
                            open_snapshots,
                        );
                        let message = if zh {
                            format!("已更新 {applied} 个文件")
                        } else {
                            format!("Updated {applied} file(s)")
                        };
                        model.toast(message, ToastKind::Success);
                    }
                } else {
                    let workspace_roots: Vec<PathBuf> = model
                        .projects
                        .iter()
                        .filter(|project| !project.is_single_file)
                        .flat_map(|project| {
                            std::iter::once(project.root.clone())
                                .chain(project.worktrees.iter().map(|wt| wt.path.clone()))
                        })
                        .collect();
                    let key = format!(
                        "workspace-edit:{}:{}",
                        active_root.display(),
                        workspace_edit_payload_hash(&open_snapshots, &disk_edits)
                    );
                    let job_snapshots = open_snapshots.clone();
                    let status = self.spawn("workspace-edit", key, move || {
                        let mut disk_changed = 0usize;
                        let mut failed: Vec<String> = Vec::new();
                        let mut all_snapshots = job_snapshots;
                        for (path, edits) in disk_edits {
                            if has_symlink_target_or_ancestor(&workspace_roots, &path) {
                                failed.push(format!("{}: skipped symlink", path.display()));
                                continue;
                            }
                            if std::fs::metadata(&path)
                                .map(|meta| meta.permissions().readonly())
                                .unwrap_or(false)
                            {
                                failed.push(format!("{}: read-only; skipped", path.display()));
                                continue;
                            }
                            match lazecode_fs::file::read_text_file(&path) {
                                Ok(file) if file.lossy => {
                                    failed.push(format!(
                                        "{}: decoded lossily; skipped",
                                        path.display()
                                    ));
                                }
                                Ok(file) => {
                                    match lazecode_text::lsp::apply_text_edits(&file.text, &edits) {
                                        Ok(text) if text != file.text => {
                                            if let Err(error) = lazecode_fs::file::write_text_file(
                                                &path,
                                                &text,
                                                file.encoding,
                                                file.eol,
                                                file.had_bom,
                                            ) {
                                                failed.push(format!("{}: {error}", path.display()));
                                            } else {
                                                all_snapshots.push(
                                                    lazecode_core::MultiFileEditSnapshot {
                                                        path: path.clone(),
                                                        before_text: file.text,
                                                        after_text: text,
                                                        wrote_disk: true,
                                                        encoding: file.encoding,
                                                        eol: file.eol,
                                                        had_bom: file.had_bom,
                                                    },
                                                );
                                                disk_changed += 1;
                                            }
                                        }
                                        Ok(_) => {}
                                        Err(error) => {
                                            failed.push(format!("{}: {error}", path.display()))
                                        }
                                    }
                                }
                                Err(error) => failed.push(format!("{}: {error}", path.display())),
                            }
                        }
                        let total = changed + disk_changed;
                        let ok = failed.is_empty();
                        let message = if let Some(error) = failed.first() {
                            if zh {
                                format!("重命名部分失败 ({} 处错误): {error}", failed.len())
                            } else {
                                format!(
                                    "Rename partially failed ({} error(s)): {error}",
                                    failed.len()
                                )
                            }
                        } else if total > 0 {
                            if zh {
                                format!("已更新 {total} 个文件")
                            } else {
                                format!("Updated {total} file(s)")
                            }
                        } else if zh {
                            "没有需要更新的文件".to_string()
                        } else {
                            "No files changed".to_string()
                        };
                        JobResult::MultiFileEditDone {
                            root: active_root,
                            history_kind: lazecode_core::HistoryActionKind::LspRename,
                            label,
                            files: all_snapshots,
                            message,
                            ok,
                            refresh: disk_changed > 0,
                            sync_open_buffers: true,
                        }
                    });
                    match status {
                        SpawnStatus::Queued | SpawnStatus::Deferred => {}
                        SpawnStatus::Duplicate => {}
                        SpawnStatus::Disconnected => {
                            model.toast(
                                if zh {
                                    "符号重命名任务无法启动，未修改任何文件"
                                } else {
                                    "Symbol rename could not be queued; nothing was changed"
                                },
                                ToastKind::Error,
                            );
                        }
                    }
                }
            }
            Command::StashPush {
                message,
                include_untracked,
            } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let message = message.clone();
                let key = format!(
                    "stash:{root:?}:{}:{include_untracked}",
                    payload_hash(&message)
                );
                self.spawn("stash-push", key, move || {
                    let result = lazecode_git::stash_push(
                        &root,
                        message.as_deref(),
                        false,
                        include_untracked,
                    );
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    "已贮藏更改".to_string()
                                } else {
                                    "Changes stashed".to_string()
                                }
                            }
                            Err(err) => err.to_string(),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: true,
                        clear_commit_message: false,
                    }
                });
            }
            Command::StashApply(stash) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let stash = stash.clone();
                self.spawn(
                    "stash-apply",
                    format!("stash-a:{root:?}:{stash}"),
                    move || {
                        let result = lazecode_git::stash_apply(&root, &stash);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已恢复 {stash}")
                                    } else {
                                        format!("Applied {stash}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::StashDrop(stash) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let stash = stash.clone();
                self.spawn(
                    "stash-drop",
                    format!("stash-d:{root:?}:{stash}"),
                    move || {
                        let result = lazecode_git::stash_drop(&root, &stash);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已删除 {stash}")
                                    } else {
                                        format!("Dropped {stash}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::StashPop(stash) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let stash = stash.clone();
                self.spawn(
                    "stash-pop",
                    format!("stash-p:{root:?}:{stash}"),
                    move || {
                        let result = lazecode_git::stash_pop(&root, &stash);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已弹出 {stash}")
                                    } else {
                                        format!("Popped {stash}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::StashClear => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                self.spawn("stash-clear", format!("stash-c:{root:?}"), move || {
                    // 丢弃后索引前移；先查列表，空列表是成功终点，而不是
                    // 把 stash_drop 的「no entries」错误当成失败。
                    let mut dropped = 0usize;
                    let mut error = None;
                    loop {
                        match lazecode_git::stash_list(&root) {
                            Ok(list) if list.is_empty() => break,
                            Ok(_) => {}
                            Err(err) => {
                                error = Some(err.to_string());
                                break;
                            }
                        }
                        match lazecode_git::stash_drop(&root, "stash@{0}") {
                            Ok(_) => dropped += 1,
                            Err(err) => {
                                error = Some(err.to_string());
                                break;
                            }
                        }
                    }
                    let ok = error.is_none();
                    JobResult::OpDone {
                        root,
                        message: match error {
                            Some(err) => err,
                            None if zh => format!("已清空 {dropped} 条贮藏"),
                            None => format!("Cleared {dropped} stash entr(y/ies)"),
                        },
                        ok,
                        refresh: true,
                        reload_files: false,
                        clear_commit_message: false,
                    }
                });
            }
            Command::ShelfSave { name, paths } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let name = name.clone();
                self.spawn(
                    "shelf-save",
                    format!("shelf:{root:?}:{name}:{}", payload_hash(&paths)),
                    move || {
                        // paths 空 = 全部已跟踪变更；否则只架藏给定路径
                        // （对齐稳定版「只架藏勾选文件」）。
                        let result = lazecode_git::shelf_save_paths(&root, &name, &paths);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已贮藏为 {name}")
                                    } else {
                                        format!("Shelved as {name}")
                                    }
                                }
                                Err(err) => err.to_string(),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::ShelfDelete(name) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let name = name.clone();
                self.spawn("shelf-delete", format!("shelf-del:{root:?}:{name}"), move || {
                    let result = lazecode_git::shelf_delete(&root, &name);
                    JobResult::OpDone {
                        root,
                        message: match &result {
                            Ok(_) => {
                                if zh {
                                    format!("已删除架藏 {name}（可在最近删除中恢复）")
                                } else {
                                    format!("Deleted shelf {name} (restorable from Recently Deleted)")
                                }
                            }
                            Err(err) => err.to_string(),
                        },
                        ok: result.is_ok(),
                        refresh: true,
                        reload_files: false,
                        clear_commit_message: false,
                    }
                });
            }
            Command::ShelfRename { from, to } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let (from, to) = (from.clone(), to.clone());
                self.spawn(
                    "shelf-rename",
                    format!("shelf-ren:{root:?}:{from}:{to}"),
                    move || {
                        let result = lazecode_git::shelf_rename(&root, &from, &to);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已重命名为 {to}")
                                    } else {
                                        format!("Renamed to {to}")
                                    }
                                }
                                Err(err) => err.to_string(),
                            },
                            ok: result.is_ok(),
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::ShelfRestoreDeleted(name) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let name = name.clone();
                self.spawn(
                    "shelf-restore-del",
                    format!("shelf-resdel:{root:?}:{name}"),
                    move || {
                        let result = lazecode_git::shelf_restore_deleted(&root, &name);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已恢复架藏 {name}")
                                    } else {
                                        format!("Restored shelf {name}")
                                    }
                                }
                                Err(err) => err.to_string(),
                            },
                            ok: result.is_ok(),
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::ShelfPurgeDeleted(name) => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let name = name.clone();
                self.spawn(
                    "shelf-purge",
                    format!("shelf-purge:{root:?}:{name}"),
                    move || {
                        let result = lazecode_git::shelf_purge_deleted(&root, &name);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        "已彻底清除".to_string()
                                    } else {
                                        "Purged".to_string()
                                    }
                                }
                                Err(err) => err.to_string(),
                            },
                            ok: result.is_ok(),
                            refresh: false,
                            reload_files: false,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::ShelfRestore {
                name,
                paths,
                target_list,
                delete_after,
            } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let name = name.clone();
                let d_after = delete_after;
                self.spawn(
                    "shelf-restore",
                    format!(
                        "shelf-r:{root:?}:{name}:{}:{}:{d_after}",
                        payload_hash(&paths),
                        payload_hash(&target_list)
                    ),
                    move || {
                        // `paths` restores only selected files; `target_list`
                        // assigns them to that changelist (created if absent).
                        let result = shelf_restore_scoped(
                            &root,
                            &name,
                            paths.as_deref(),
                            target_list.as_deref(),
                            d_after,
                        );
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        format!("已恢复架藏 {name}")
                                    } else {
                                        format!("Unshelved {name}")
                                    }
                                }
                                Err(err) => err.to_string(),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::ApplyPatch {
                patch,
                cached,
                reverse,
                root,
            } => {
                let zh = model.settings.language.is_zh();
                let history_store = (!cached && reverse).then(|| model.local_history_for(&root));
                let dirty_map = if history_store.is_some() {
                    model.dirty_bytes_by_path()
                } else {
                    std::collections::HashMap::new()
                };
                self.spawn(
                    "apply-patch",
                    format!(
                        "apply:{}:{}",
                        root.display(),
                        payload_hash(&(&patch, cached, reverse))
                    ),
                    move || {
                        if let Some(store) = &history_store {
                            let mut changes = Vec::new();
                            for rel in patch_target_paths(&patch) {
                                let abs = root.join(&rel);
                                if abs.exists() {
                                    changes
                                        .extend(store.collect_tree_changes(&abs, true, &dirty_map));
                                }
                            }
                            if !changes.is_empty() {
                                let _ = store.record(
                                    lazecode_core::HistoryActionKind::BeforeRollback,
                                    "Hunk Rollback",
                                    changes,
                                );
                            }
                        }
                        let result = lazecode_git::apply_patch(&root, &patch, cached, reverse);
                        match result {
                            Ok(()) => JobResult::OpDone {
                                root,
                                message: if zh {
                                    if cached {
                                        if reverse {
                                            "已从暂存区取消该块".to_string()
                                        } else {
                                            "已暂存该块".to_string()
                                        }
                                    } else {
                                        "已放弃该块的修改".to_string()
                                    }
                                } else if cached {
                                    if reverse {
                                        "Hunk unstaged".to_string()
                                    } else {
                                        "Hunk staged".to_string()
                                    }
                                } else {
                                    "Hunk rolled back".to_string()
                                },
                                ok: true,
                                refresh: true,
                                reload_files: true,
                                clear_commit_message: false,
                            },
                            Err(err) => JobResult::OpDone {
                                root,
                                message: err.to_string(),
                                ok: false,
                                refresh: false,
                                reload_files: false,
                                clear_commit_message: false,
                            },
                        }
                    },
                );
            }
            Command::CompareOpen { from, to } => {
                let Some(project) = model.active_project_mut() else {
                    return;
                };
                project.compare_session = Some(lazecode_core::model::CompareSession {
                    from: from.clone(),
                    to: to.clone(),
                    loading: true,
                    group_by_dir: true,
                    root_expanded: true,
                    ..Default::default()
                });
                let root = project.active_root().to_path_buf();
                model.ui.sidebar_view = lazecode_core::model::SidebarView::Compare;
                model.ui.sidebar_visible = true;
                self.spawn(
                    "compare-files",
                    format!("cmp:{root:?}:{from}:{to}"),
                    move || {
                        let result = lazecode_git::compare_commits(&root, &from, &to)
                            .map_err(|err| err.to_string());
                        JobResult::CmpSessionLoaded {
                            root,
                            from,
                            to,
                            local: false,
                            result,
                        }
                    },
                );
            }
            Command::OpenCompareWithLocal { commit } => {
                let Some(project) = model.active_project_mut() else {
                    return;
                };
                project.compare_session = Some(lazecode_core::model::CompareSession {
                    from: commit.clone(),
                    to: String::new(),
                    local: true,
                    loading: true,
                    group_by_dir: true,
                    root_expanded: true,
                    ..Default::default()
                });
                let root = project.active_root().to_path_buf();
                model.ui.sidebar_view = lazecode_core::model::SidebarView::Compare;
                model.ui.sidebar_visible = true;
                self.load_compare_local(root, commit);
            }
            Command::CompareSwap => {
                let Some(project) = model.active_project_mut() else {
                    return;
                };
                let Some(session) = project.compare_session.as_mut() else {
                    return;
                };
                if session.local {
                    return;
                }
                let old_from = session.from.clone();
                let old_to = session.to.clone();
                std::mem::swap(&mut session.from, &mut session.to);
                session.selected = None;
                session.loading = true;
                let (from, to) = (session.from.clone(), session.to.clone());
                let root = project.active_root().to_path_buf();
                // 已打开的 diff 单例标签同步换向并重载。
                let open_diff = project.tabs.iter_mut().find_map(|tab| match &mut tab.kind {
                    TabKind::Diff(diff) => match &diff.source {
                        DiffSource::CompareCommits { from: f, to: t, .. }
                            if *f == old_from && *t == old_to =>
                        {
                            Some(diff.path.clone())
                        }
                        _ => None,
                    },
                    _ => None,
                });
                if let Some(path) = open_diff {
                    let source = DiffSource::CompareCommits {
                        from: from.clone(),
                        to: to.clone(),
                        path,
                    };
                    if let Some(project) = model.active_project_mut() {
                        project.open_diff_source(source.clone());
                    }
                    self.diff_source(root.clone(), source);
                }
                self.spawn(
                    "compare-files",
                    format!("cmp:{root:?}:{from}:{to}"),
                    move || {
                        let result = lazecode_git::compare_commits(&root, &from, &to)
                            .map_err(|err| err.to_string());
                        JobResult::CmpSessionLoaded {
                            root,
                            from,
                            to,
                            local: false,
                            result,
                        }
                    },
                );
            }
            Command::CompareClose => {
                if let Some(project) = model.active_project_mut() {
                    project.compare_session = None;
                }
                model.ui.sidebar_view = lazecode_core::model::SidebarView::Git;
                model.ui.sidebar_visible = true;
            }
            Command::RefreshLog | Command::LogFilterChanged => {
                if let Some(project) = model.active_project_mut() {
                    project.log_loading = true;
                    project.log_paging = false;
                    project.log_reached_end = false;
                }
                if let Some(project) = model.active_project() {
                    let root = project.active_root().to_path_buf();
                    let query = project.log_query.clone();
                    self.refresh_log(root.clone(), query, 0);
                    self.refresh_branches(root);
                }
            }
            Command::LogLoadMore => {
                let Some(project) = model.active_project() else {
                    return;
                };
                if project.log_reached_end {
                    return;
                }
                let root = project.active_root().to_path_buf();
                let query = project.log_query.clone();
                let offset = project.log.len();
                if let Some(project) = model.active_project_mut() {
                    project.log_paging = true;
                }
                self.refresh_log(root, query, offset);
            }
            Command::SelectCommit(id) => {
                if let Some(project) = model.active_project_mut() {
                    if let Some(range) = lazecode_core::selected_commit_range(
                        &project.log,
                        &project.selected_commits,
                    ) {
                        if project
                            .commit_range
                            .as_ref()
                            .map(|loaded| loaded.key.as_str())
                            != Some(range.key.as_str())
                        {
                            let root = project.active_root().to_path_buf();
                            if let Some(cached) = project.commit_range.take() {
                                project.commit_range = Some(cached.rekey_from(&range));
                            }
                            project.commit_range_attempted = Some(range.key.clone());
                            self.commit_range_details(root, &range);
                        }
                    } else if project
                        .commit_details
                        .as_ref()
                        .map(|details| details.info.id.as_str())
                        != Some(id.as_str())
                    {
                        let root = project.active_root().to_path_buf();
                        project.commit_details_attempted = None;
                        self.commit_details(root, id);
                    }
                }
            }
            Command::OpenDiff(path) => {
                if let Some(project) = model.active_project_mut() {
                    // 稳定版语义：diff 打开时该文件成为变更列表当前选中
                    // （selectedFile → 行选中同步）。
                    project.change_selection.clear();
                    project.change_selection.insert(path.clone());
                    project.change_anchor = Some(path.clone());
                    let source = DiffSource::Worktree { path };
                    project.open_diff_source(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::OpenDiffNewTab(path) => {
                if let Some(project) = model.active_project_mut() {
                    project.change_selection.clear();
                    project.change_selection.insert(path.clone());
                    project.change_anchor = Some(path.clone());
                    let source = DiffSource::Worktree { path };
                    project.open_diff_source_new_tab(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::OpenIndexDiff(path) => {
                if let Some(project) = model.active_project_mut() {
                    project.change_selection.clear();
                    project.change_selection.insert(path.clone());
                    project.change_anchor = Some(path.clone());
                    let source = DiffSource::Index { path };
                    project.open_diff_source(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::GetFileFromRevision { path, revision } => {
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let zh = model.settings.language.is_zh();
                self.spawn(
                    "get-from-revision",
                    format!("get-rev:{root:?}:{revision}:{path}"),
                    move || {
                        let result = lazecode_git::checkout_revision_path(&root, &revision, &path);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(()) => {
                                    if zh {
                                        format!("已从 {revision} 恢复 {path}")
                                    } else {
                                        format!("Restored {path} from {revision}")
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            // A failed checkout can still have touched paths
                            // (for example, an untracked-file collision after
                            // earlier writes). Refresh even on error.
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::CherryPickChanges { paths, target } => {
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let zh = model.settings.language.is_zh();
                let key_paths = paths.clone();
                self.spawn(
                    "cherry-pick-changes",
                    format!(
                        "cherry-changes:{root:?}:{target}:{}",
                        payload_hash(&key_paths)
                    ),
                    move || {
                        let result = cherry_pick_selected_changes(&root, &key_paths, &target);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) if zh => {
                                    format!("已将选中更改移动到 {target}（未提交）")
                                }
                                Ok(message) => message.clone(),
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::OpenCommitDiff { commit, path } => {
                if let Some(project) = model.active_project_mut() {
                    let source = DiffSource::Commit { commit, path };
                    project.open_diff_source(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::OpenStashDiff { stash, path } => {
                if let Some(project) = model.active_project_mut() {
                    let source = DiffSource::Stash {
                        stash: stash.clone(),
                        path: path.clone(),
                    };
                    project.open_diff_source(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::OpenStashDiffNewTab { stash, path } => {
                if let Some(project) = model.active_project_mut() {
                    let source = DiffSource::Stash {
                        stash: stash.clone(),
                        path: path.clone(),
                    };
                    project.open_diff_source_new_tab(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::OpenStashBeforeLocalDiff { stash, path } => {
                if let Some(project) = model.active_project_mut() {
                    let source = DiffSource::StashBeforeLocal {
                        stash: stash.clone(),
                        path: path.clone(),
                    };
                    project.open_diff_source(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::OpenRepositoryVersion { path } => {
                let Some(project) = model.active_project_mut() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let relative = path.clone();
                let label = std::path::Path::new(&relative)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| relative.clone());
                let label = format!("{label} (HEAD)");
                let job_root = root.clone();
                let job_relative = relative.clone();
                let zh = model.settings.language.is_zh();
                self.spawn(
                    "repo-version",
                    format!("repo-version:{root:?}:{relative}"),
                    move || {
                        let result = lazecode_git::head_file_bytes(&job_root, &job_relative)
                            .map_err(|err| localize_git_error(&err.to_string(), zh));
                        JobResult::RepositoryVersionLoaded {
                            root: job_root,
                            path: job_relative,
                            label,
                            result,
                        }
                    },
                );
            }
            Command::OpenRevisionVersion { path, revision } => {
                let Some(project) = model.active_project_mut() else {
                    return;
                };
                let root = project.active_root().to_path_buf();
                let relative = path.clone();
                let short: String = revision.chars().take(8).collect();
                let name = std::path::Path::new(&relative)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| relative.clone());
                let label = format!("{name} ({short})");
                let job_root = root.clone();
                let job_relative = relative.clone();
                self.spawn(
                    "rev-version",
                    format!("rev-version:{root:?}:{revision}:{relative}"),
                    move || {
                        let result =
                            lazecode_git::revision_file_bytes(&job_root, &revision, &job_relative)
                                .map_err(|err| err.to_string());
                        JobResult::RepositoryVersionLoaded {
                            root: job_root,
                            path: job_relative,
                            label,
                            result,
                        }
                    },
                );
            }
            Command::CherryPickStashPaths { stash, paths } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let stash = stash.clone();
                let paths = paths.clone();
                self.spawn(
                    "stash-apply-paths",
                    format!("stash-ap:{root:?}:{stash}:{paths:?}"),
                    move || {
                        let result = lazecode_git::stash_apply_paths(&root, &stash, &paths);
                        JobResult::OpDone {
                            root,
                            message: match &result {
                                Ok(_) => {
                                    if zh {
                                        if paths.len() == 1 {
                                            format!("已拣选 {}", paths[0])
                                        } else {
                                            format!("已拣选 {} 个文件", paths.len())
                                        }
                                    } else if paths.len() == 1 {
                                        format!("Cherry-picked {}", paths[0])
                                    } else {
                                        format!("Cherry-picked {} files", paths.len())
                                    }
                                }
                                Err(err) => localize_git_error(&err.to_string(), zh),
                            },
                            ok: result.is_ok(),
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::Unstash {
                stash,
                branch,
                pop,
                reinstate_index,
            } => {
                let zh = model.settings.language.is_zh();
                let root = model
                    .active_project()
                    .map(|project| project.active_root().to_path_buf())
                    .unwrap_or_default();
                let stash = stash.clone();
                let branch = branch.clone();
                self.spawn(
                    "stash-unstash",
                    format!("stash-u:{root:?}:{stash}:{branch:?}:{pop}:{reinstate_index}"),
                    move || {
                        let result = (|| -> Result<String, String> {
                            if let Some(branch) = branch.as_deref() {
                                lazecode_git::create_branch(&root, branch, true)
                                    .map_err(|err| err.to_string())?;
                            }
                            lazecode_git::stash_apply_with(
                                &root,
                                &stash,
                                &lazecode_git::StashApplyOptions {
                                    paths: None,
                                    reinstate_index,
                                },
                            )
                            .map_err(|err| err.to_string())?;
                            if pop {
                                lazecode_git::stash_drop(&root, &stash)
                                    .map_err(|err| err.to_string())?;
                            }
                            Ok(match branch {
                                Some(branch) => {
                                    if zh {
                                        format!("已在 {branch} 上恢复 {stash}")
                                    } else {
                                        format!("Unstashed {stash} onto {branch}")
                                    }
                                }
                                None => {
                                    if zh {
                                        format!("已恢复 {stash}")
                                    } else {
                                        format!("Unstashed {stash}")
                                    }
                                }
                            })
                        })();
                        let ok = result.is_ok();
                        let message = match result {
                            Ok(message) => message,
                            Err(err) => localize_git_error(&err, zh),
                        };
                        JobResult::OpDone {
                            root,
                            message,
                            ok,
                            refresh: true,
                            reload_files: true,
                            clear_commit_message: false,
                        }
                    },
                );
            }
            Command::OpenCompareWithLocalDiff { commit, path } => {
                if let Some(project) = model.active_project_mut() {
                    let source = DiffSource::CompareWithLocal { commit, path };
                    project.open_diff_source(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::OpenCompareCommitsDiff { from, to, path } => {
                if let Some(project) = model.active_project_mut() {
                    if let Some(session) = project.compare_session.as_mut() {
                        session.selected = Some(path.clone());
                        let parts: Vec<&str> = path.split('/').collect();
                        for i in 1..parts.len() {
                            let parent = parts[..i].join("/");
                            session.collapsed.remove(&parent);
                        }
                        session.root_expanded = true;
                    }
                    let source = DiffSource::CompareCommits { from, to, path };
                    project.open_diff_source(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::OpenFilesDiff { old_path, new_path } => {
                if let Some(project) = model.active_project_mut() {
                    let source = DiffSource::Files { old_path, new_path };
                    project.open_diff_source(source.clone());
                    let root = project.active_root().to_path_buf();
                    self.diff_source(root, source);
                }
            }
            Command::ToggleDiffViewMode(tab_id) => {
                if let Some(project) = model.active_project_mut() {
                    if let Some(tab) = project.tab_mut_by_id(tab_id) {
                        if let TabKind::Diff(diff) = &mut tab.kind {
                            diff.view_mode = match diff.view_mode {
                                DiffViewMode::Unified => DiffViewMode::SideBySide,
                                DiffViewMode::SideBySide => DiffViewMode::Unified,
                            };
                        }
                    }
                }
            }
            Command::NextDiffHunk(tab_id) => {
                if let Some(project) = model.active_project_mut() {
                    if let Some(tab) = project.tab_mut_by_id(tab_id) {
                        if let TabKind::Diff(diff) = &mut tab.kind {
                            let total = diff.diff.as_ref().map(|d| d.diff.hunks.len()).unwrap_or(0);
                            if total > 0 {
                                diff.current_hunk = (diff.current_hunk + 1) % total;
                            }
                        }
                    }
                }
            }
            Command::PrevDiffHunk(tab_id) => {
                if let Some(project) = model.active_project_mut() {
                    if let Some(tab) = project.tab_mut_by_id(tab_id) {
                        if let TabKind::Diff(diff) = &mut tab.kind {
                            let total = diff.diff.as_ref().map(|d| d.diff.hunks.len()).unwrap_or(0);
                            if total > 0 {
                                diff.current_hunk = (diff.current_hunk + total - 1) % total;
                            }
                        }
                    }
                }
            }
            Command::Search {
                query,
                request_id,
                options,
            } => {
                if let Some(project) = model.active_project() {
                    let root = project.active_root().to_path_buf();
                    // Revoke the previous scan; `search_in_files` polls the flag
                    // between files and unwinds quickly.
                    if let Some((_, stale)) = self.search_cancels.remove(&root) {
                        stale.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.search_cancels
                        .insert(root.clone(), (request_id, cancel.clone()));
                    let key = format!("search:{}:{request_id}", root.display());
                    let job_root = root.clone();
                    let job_query = query.clone();
                    let status = self.spawn("search", key, move || {
                        let result = lazecode_fs::search_in_files(
                            &job_root,
                            &job_query,
                            &options,
                            Some(&cancel),
                        )
                        .map_err(|err| err.to_string());
                        JobResult::SearchDone {
                            root: job_root,
                            request_id,
                            query: job_query,
                            result,
                        }
                    });
                    if status == SpawnStatus::Disconnected {
                        // The UI set `searching` before queuing; put it back
                        // when the worker channel is dead.
                        if self
                            .search_cancels
                            .get(&root)
                            .is_some_and(|(id, _)| *id == request_id)
                        {
                            self.search_cancels.remove(&root);
                        }
                        runtime.search.searching = false;
                        runtime.search.searched = true;
                        model.toast(
                            if model.settings.language.is_zh() {
                                "搜索未能启动，请重试"
                            } else {
                                "Search could not be queued; please retry"
                            },
                            ToastKind::Error,
                        );
                    }
                }
            }
            Command::ReplaceInFiles {
                query,
                replacement,
                options,
            } => {
                let zh = model.settings.language.is_zh();
                if let Some(project) = model.active_project() {
                    let root = project.active_root().to_path_buf();
                    let key = replace_key(&root, &query, &replacement, &format!("{options:?}"));
                    self.spawn("replace-in-files", key, move || {
                        let label = if zh {
                            format!("全局替换：{query} → {replacement}")
                        } else {
                            format!("Replace in Files: {query} -> {replacement}")
                        };
                        match lazecode_fs::replace_in_files_detailed(
                            &root,
                            &query,
                            &replacement,
                            &options,
                            None,
                        ) {
                            Ok((count, details)) => {
                                let files: Vec<lazecode_core::MultiFileEditSnapshot> = details
                                    .into_iter()
                                    .map(|d| lazecode_core::MultiFileEditSnapshot {
                                        path: d.path,
                                        before_text: d.before_text,
                                        after_text: d.after_text,
                                        wrote_disk: true,
                                        encoding: d.encoding,
                                        eol: d.eol,
                                        had_bom: d.had_bom,
                                    })
                                    .collect();
                                let msg = if zh {
                                    format!(
                                        "已完成全局替换：修改了 {count} 处匹配（可在操作历史中撤销）"
                                    )
                                } else {
                                    format!(
                                        "Replaced {count} occurrences across project (undoable)"
                                    )
                                };
                                JobResult::MultiFileEditDone {
                                    root,
                                    history_kind: lazecode_core::HistoryActionKind::ReplaceInFiles,
                                    label,
                                    files,
                                    message: msg,
                                    ok: true,
                                    refresh: true,
                                    sync_open_buffers: true,
                                }
                            }
                            Err(err) => JobResult::MultiFileEditDone {
                                root,
                                history_kind: lazecode_core::HistoryActionKind::ReplaceInFiles,
                                label,
                                files: Vec::new(),
                                message: err.to_string(),
                                ok: false,
                                refresh: false,
                                sync_open_buffers: false,
                            },
                        }
                    });
                }
            }
            Command::SaveTab(id) => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let Some(tab) = project.tab_by_id(id) else {
                    return;
                };
                let root = tab.worktree.clone();
                let history_store = model.local_history_for(&root);
                let Some(project) = model.active_project_mut() else {
                    return;
                };
                let Some(tab) = project.tab_mut_by_id(id) else {
                    return;
                };
                let TabKind::File(file) = &mut tab.kind else {
                    return;
                };
                if file.doc.read_only {
                    model.toast(
                        if model.settings.language.is_zh() {
                            "此文件为只读"
                        } else {
                            "This file is read-only"
                        },
                        ToastKind::Warning,
                    );
                    return;
                }
                if file.doc.lossy {
                    model.toast(
                        if model.settings.language.is_zh() {
                            "该文件解码时有替换字符，保存会损坏原文件"
                        } else {
                            "This file was decoded lossily; saving would corrupt it"
                        },
                        ToastKind::Warning,
                    );
                    return;
                }
                let path = file.doc.path.clone();
                // Compare against the baseline captured when the tab was
                // loaded/saved, not against the disk as it is right now.
                // Otherwise a write by another tool is silently overwritten.
                let stamp = file.disk_stamp;
                self.queue_save_with_history(
                    root,
                    path,
                    file.doc.text(),
                    file.doc.encoding,
                    file.doc.eol,
                    file.doc.had_bom,
                    file.doc.revision,
                    stamp,
                    Some(history_store),
                );
            }
            Command::SaveAll => {
                let ids: Vec<u64> = model
                    .active_project()
                    .map(|project| {
                        project
                            .tabs
                            .iter()
                            .filter(|tab| tab.is_dirty())
                            .map(|tab| tab.id)
                            .collect()
                    })
                    .unwrap_or_default();
                for id in ids {
                    self.execute(model, runtime, Command::SaveTab(id));
                }
            }
            Command::NewTerminal => {
                let settings = model.settings.clone();
                let notifier = model.notifier.clone();
                // With nothing open the console belongs to the hidden virtual
                // "Single files" checkout; it must not register HOME.
                let index = model
                    .active_project
                    .unwrap_or_else(|| model.ensure_single_files());
                if let Some(project) = model.projects.get_mut(index) {
                    match project.open_terminal(
                        None,
                        None,
                        lazecode_terminal::SessionKind::Shell,
                        &settings,
                        notifier,
                    ) {
                        Ok(id) => {
                            runtime.focus_list_region(
                                model,
                                lazecode_ui::runtime::ActiveListRegion::Terminal,
                            );
                            runtime.set_terminal_focus(id);
                        }
                        Err(err) => {
                            model.toast(err, ToastKind::Error);
                        }
                    }
                }
                model.active_project = Some(index);
                model.ui.terminal_visible = true;
                if model.ui.terminal_placement == lazecode_core::TerminalPlacement::Bottom {
                    model.ui.panel_visible = false;
                }
                model.ui.panel_tab = lazecode_core::PanelTab::Console;
            }
            Command::NewTerminalCommand { title, command } => {
                let settings = model.settings.clone();
                let notifier = model.notifier.clone();
                match model.open_agent_console(title, command, &settings, notifier) {
                    Ok(id) => {
                        runtime.focus_list_region(
                            model,
                            lazecode_ui::runtime::ActiveListRegion::Terminal,
                        );
                        runtime.set_terminal_focus(id);
                        model.ui.terminal_visible = true;
                        if model.ui.terminal_placement == lazecode_core::TerminalPlacement::Bottom {
                            model.ui.panel_visible = false;
                        }
                        model.ui.panel_tab = lazecode_core::PanelTab::Console;
                    }
                    Err(err) => {
                        model.toast(err, ToastKind::Warning);
                    }
                }
            }
            Command::CloseTerminal(id) => {
                runtime.request_terminal_close(
                    model,
                    lazecode_ui::runtime::TerminalCloseAction::Pane(id),
                );
            }
            Command::CreateWorktree {
                name,
                branch,
                location,
            } => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let project_root = project.root.clone();
                let destination = if location.as_os_str().is_empty() {
                    project_root
                        .join(lazecode_git::DEFAULT_WORKTREES_DIR)
                        .join(&name)
                } else {
                    location
                };
                if destination.exists() {
                    model.toast(
                        if model.settings.language.is_zh() {
                            format!("路径已存在：{}", destination.display())
                        } else {
                            format!("Path already exists: {}", destination.display())
                        },
                        ToastKind::Error,
                    );
                    return;
                }
                let key = format!(
                    "worktree-add:{}:{name}:{}:{branch:?}",
                    project_root.display(),
                    destination.display()
                );
                let job_name = name.clone();
                let branch_clone = branch.clone();
                let ignored_patterns = model.settings.ignored_patterns.clone();
                self.spawn("worktree-add", key, move || {
                    let result = if branch_clone.trim().is_empty() {
                        lazecode_git::add_worktree_detached_at_head(&project_root, &destination)
                            .map_err(|err| err.to_string())
                    } else {
                        let b = branch_clone.trim();
                        let _ = lazecode_git::create_branch(&project_root, b, false);
                        lazecode_git::add_worktree(&project_root, &destination, b)
                            .map_err(|err| err.to_string())
                    };
                    if result.is_ok() {
                        // 默认在当前项目的 .worktrees 下，创建成功后自动确保写入 .gitignore（无则自动创建）。
                        if let Err(err) =
                            lazecode_git::ensure_worktree_gitignored(&project_root, &destination)
                        {
                            log::warn!(
                                "failed to update .gitignore for worktree {}: {err}",
                                destination.display()
                            );
                        }
                    }
                    // Scan the new checkout here: the tree walk, Git snapshot
                    // and watcher setup are the expensive parts, and doing
                    // them on the UI thread froze the window.
                    let result = result.map(|path| {
                        let state = lazecode_core::WorktreeState::load(
                            job_name.clone(),
                            path.clone(),
                            false,
                            &ignored_patterns,
                        );
                        (path, Box::new(state))
                    });
                    JobResult::WorktreeAdded {
                        project_root,
                        name: job_name,
                        result,
                    }
                });
            }
            Command::SwitchWorktree(name) => {
                let mut switched = None;
                let settings = model.settings.clone();
                if let Some(project) = model.active_project_mut() {
                    match project.switch_worktree_lazy(&name, &settings) {
                        Ok(_) => {
                            switched = Some((
                                project.active_root().to_path_buf(),
                                project.log_query.clone(),
                                project.root.clone(),
                                true,
                            ));
                        }
                        Err(err) => {
                            model.toast(err, ToastKind::Error);
                        }
                    }
                }
                if let Some((active_root, query, project_root, needs_tree_refresh)) = switched {
                    if needs_tree_refresh {
                        self.refresh_tree(
                            active_root.clone(),
                            Arc::new(settings.ignored_patterns.clone()),
                        );
                    }
                    self.refresh_git(active_root.clone(), None);
                    self.refresh_log(active_root, query, 0);
                    self.refresh_branches(project_root);
                }
            }
            Command::RemoveWorktree { name, force } => {
                let Some(project) = model.active_project() else {
                    return;
                };
                let project_root = project.root.clone();
                let attached = project
                    .worktrees
                    .iter()
                    .find(|worktree| worktree.name == name);
                let registered = project
                    .git_worktrees
                    .iter()
                    .find(|worktree| worktree.name == name);
                let is_main = attached.is_some_and(|w| w.is_main) || name == "main";
                let worktree_path = attached
                    .map(|w| w.path.clone())
                    .or_else(|| registered.map(|w| w.path.clone()));
                let Some(worktree_path) = worktree_path else {
                    return;
                };
                if project
                    .tabs
                    .iter()
                    .any(|tab| tab.worktree == worktree_path && tab.is_dirty())
                {
                    model.toast(
                        if model.settings.language.is_zh() {
                            "该工作树有未保存的编辑器修改，请先保存或关闭标签页"
                        } else {
                            "This worktree has unsaved editor changes; save or close its tabs first"
                        },
                        ToastKind::Warning,
                    );
                    return;
                }
                if is_main {
                    model.toast(
                        if model.settings.language.is_zh() {
                            "主工作树不能被删除"
                        } else {
                            "The main worktree cannot be removed"
                        },
                        ToastKind::Error,
                    );
                    return;
                }
                if force {
                    self.finish_worktree_removal(
                        model,
                        runtime,
                        project_root,
                        name,
                        worktree_path,
                        true,
                    );
                    return;
                }
                // Snapshot on a worker: scanning a large worktree on the UI
                // thread stalls input. `apply` decides between the force
                // prompt and the removal once the result arrives.
                let zh = model.settings.language.is_zh();
                let key = format!("worktree-check:{}:{name}:{force}", project_root.display());
                let job_name = name.clone();
                let job_path = worktree_path.clone();
                let status = self.spawn("worktree-check", key, move || {
                    let result = lazecode_git::snapshot(&job_path)
                        .map(|snapshot| snapshot.changes.len())
                        .map_err(|err| err.to_string());
                    JobResult::WorktreeRemoveChecked {
                        project_root,
                        name: job_name,
                        worktree_path: job_path,
                        force,
                        result,
                    }
                });
                if status == SpawnStatus::Disconnected {
                    model.toast(
                        if zh {
                            "无法检查工作树状态，未执行删除；请重试"
                        } else {
                            "Could not check the worktree; nothing was removed; please retry"
                        },
                        ToastKind::Error,
                    );
                }
            }
            Command::WorkspaceUndo => match model.undo_workspace_operation() {
                Ok(msg) => model.toast(msg, ToastKind::Success),
                Err(err) => model.toast(err, ToastKind::Warning),
            },
            Command::WorkspaceRedo => match model.redo_workspace_operation() {
                Ok(msg) => model.toast(msg, ToastKind::Success),
                Err(err) => model.toast(err, ToastKind::Warning),
            },
            Command::ReopenClosedTab => match model.reopen_last_closed_tab() {
                Ok(id) => {
                    model.ui.reveal_editor_area();
                    runtime.set_editor_focus(id);
                    runtime
                        .focus_list_region(model, lazecode_ui::runtime::ActiveListRegion::Editor);
                }
                Err(err) => model.toast(err, ToastKind::Info),
            },
            Command::RestoreLocalHistory {
                root,
                entry_id,
                rel_path,
                before_side,
            } => {
                let store = model.local_history_for(&root);
                let side = if before_side {
                    lazecode_core::SnapshotSide::Before
                } else {
                    lazecode_core::SnapshotSide::After
                };
                match store.restore_change(entry_id, &rel_path, side) {
                    Ok(lazecode_core::RestoredPath {
                        path: abs_path,
                        moved_from,
                    }) => {
                        let canon = lazecode_core::settings::canonical(&abs_path);
                        let zh = model.settings.language.is_zh();
                        // A rename/move revert lands on the other path; move open
                        // tabs along so the editor does not keep a dead name.
                        if let Some(from) = moved_from {
                            model.retarget_path_memory(&from, &abs_path);
                        }
                        if abs_path.is_file() {
                            for project in &mut model.projects {
                                for tab in &mut project.tabs {
                                    if let TabKind::File(file) = &mut tab.kind {
                                        if lazecode_core::settings::canonical(&file.doc.path)
                                            == canon
                                        {
                                            // Unsaved edits are not on disk; reloading
                                            // would drop them and clear undo. Leave such
                                            // buffers to the user, matching the watcher.
                                            if file.doc.dirty {
                                                continue;
                                            }
                                            let _ = file.doc.reload();
                                            file.stamp_disk();
                                        }
                                    }
                                }
                            }
                        } else if !abs_path.exists() {
                            model.close_tabs_under_paths(std::slice::from_ref(&abs_path));
                            model.settle_single_files_workspace();
                        }
                        model.save_workspace();
                        model.queue(Command::ReloadTree);
                        model.queue(Command::ReloadGit);
                        model.toast(
                            if zh {
                                format!("已从本地历史恢复 {rel_path}")
                            } else {
                                format!("Restored {rel_path} from Local History")
                            },
                            ToastKind::Success,
                        );
                    }
                    Err(err) => model.toast(err.to_string(), ToastKind::Error),
                }
            }
            Command::SaveWorkspace => model.save_workspace(),
            Command::Quit => model.should_quit = true,
        }
    }

    /// Close the doomed worktree's consoles and queue the actual removal.
    /// Runs on the UI thread after the background snapshot has been checked.
    pub(super) fn finish_worktree_removal(
        &mut self,
        model: &mut AppModel,
        _runtime: &mut UiRuntime,
        project_root: PathBuf,
        name: String,
        worktree_path: PathBuf,
        force: bool,
    ) {
        let Some(project_index) = model
            .projects
            .iter()
            .position(|project| project.root == project_root)
        else {
            return;
        };
        if model.projects[project_index]
            .tabs
            .iter()
            .any(|tab| tab.worktree == worktree_path && tab.is_dirty())
        {
            model.toast(
                if model.settings.language.is_zh() {
                    "该工作树有未保存的编辑器修改，请先保存或关闭标签页"
                } else {
                    "This worktree has unsaved editor changes; save or close its tabs first"
                },
                ToastKind::Warning,
            );
            return;
        }
        let key = format!("worktree-remove:{}:{name}:{force}", project_root.display());
        let job_name = name.clone();
        let status = self.spawn("worktree-remove", key, move || {
            let result = lazecode_git::remove_worktree(&project_root, &worktree_path, force)
                .map_err(|err| err.to_string());
            JobResult::WorktreeRemoved {
                project_root,
                name: job_name,
                result,
            }
        });
        if status == SpawnStatus::Disconnected {
            model.toast(
                if model.settings.language.is_zh() {
                    "无法启动工作树删除任务，请重试"
                } else {
                    "Could not queue worktree removal; please retry"
                },
                ToastKind::Error,
            );
        }
    }
}

fn patch_target_paths(patch: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in patch.lines() {
        if let Some(rest) = line
            .strip_prefix("+++ b/")
            .or_else(|| line.strip_prefix("--- a/"))
        {
            let trimmed = rest.trim();
            if trimmed != "/dev/null" && !trimmed.is_empty() && !paths.iter().any(|p| p == trimmed)
            {
                paths.push(trimmed.to_string());
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_untracked_trash_targets_coalesces_only_pure_untracked_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("expert-agent/node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join("expert-agent/packages/src/types")).unwrap();
        std::fs::write(root.join("expert-agent/.env"), "SECRET=1\n").unwrap();

        let mut selected = Vec::new();
        for i in 0..20 {
            let rel = format!("expert-agent/node_modules/pkg/f{i}.js");
            std::fs::write(root.join(&rel), "x").unwrap();
            selected.push(rel);
        }
        let loose = "expert-agent/packages/loose.ts".to_string();
        std::fs::write(root.join(&loose), "y").unwrap();
        selected.push(loose.clone());

        let targets = resolve_untracked_trash_targets(root, &selected);
        assert_eq!(
            targets,
            vec![
                root.join("expert-agent/node_modules"),
                root.join("expert-agent/packages/loose.ts"),
            ]
        );
    }
}
