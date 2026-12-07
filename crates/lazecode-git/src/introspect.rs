//! Blame and file history via `git` (gix blame is primitive), plus submodule
//! inventory and native LFS status/track.

use std::path::Path;

use anyhow::anyhow;

use crate::Result;

fn run_raw(root: &Path, args: &[&str]) -> Result<String> {
    let output = crate::porcelain(root)
        .args(args)
        .output()
        .map_err(|err| anyhow!("git spawn failed: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(anyhow!("{}{}", stdout.trim(), stderr.trim()));
    }
    Ok(stdout.trim_end_matches(['\r', '\n']).to_string())
}

fn run(root: &Path, args: &[&str]) -> Result<String> {
    Ok(run_raw(root, args)?.trim().to_string())
}

// ---------------- blame ----------------

#[derive(Clone, Debug)]
pub struct BlameLine {
    pub hash: String,
    pub short: String,
    pub author: String,
    pub time: i64,
    /// 1-based line number this row came from (renames resolved by git).
    pub line: usize,
    pub content: String,
}

pub fn blame(root: &Path, path: &str) -> Result<Vec<BlameLine>> {
    let output = run_raw(root, &["blame", "--porcelain", "--", path])?;
    // Passing structure: "<hash> <line> <n>" header; metadata until "summary";
    // entry then "	" content line; subsequent rows of the same commit print
    // only the hash header (no metadata).
    struct Pending {
        hash: String,
        line_no: usize,
        author: String,
        time: i64,
    }
    let mut pending: Option<Pending> = None;
    let mut entries: Vec<BlameLine> = Vec::new();
    let mut commit_meta: std::collections::HashMap<String, (String, i64)> =
        std::collections::HashMap::new();
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix('\t') {
            if let Some(state) = pending.take() {
                let (author, time) = commit_meta
                    .get(&state.hash)
                    .cloned()
                    .unwrap_or((state.author, state.time));
                entries.push(BlameLine {
                    hash: state.hash.chars().take(40).collect(),
                    short: state.hash.chars().take(8).collect(),
                    author,
                    time,
                    line: state.line_no,
                    content: rest.to_string(),
                });
            }
            continue;
        }
        // Commit header starts with a 40-hex hash. Repeated headers for the
        // same commit carry no metadata, so reuse the cached author/time.
        if line.len() >= 40 && line.chars().take(40).all(|c| c.is_ascii_hexdigit()) {
            let mut parts = line.splitn(4, ' ');
            let hash = parts.next().unwrap_or("").to_string();
            let line_no: usize = parts.next().unwrap_or("").parse().unwrap_or(0);
            let (author, time) = commit_meta.get(&hash).cloned().unwrap_or_default();
            pending = Some(Pending {
                hash,
                line_no,
                author,
                time,
            });
            continue;
        }
        if let Some(state) = pending.as_mut() {
            if let Some(rest) = line.strip_prefix("author ") {
                state.author = rest.to_string();
            } else if let Some(rest) = line.strip_prefix("author-time ") {
                state.time = rest.parse().unwrap_or(state.time);
            }
            if !state.author.is_empty() {
                commit_meta.insert(state.hash.clone(), (state.author.clone(), state.time));
            }
        }
    }
    Ok(entries)
}

// ---------------- file history ----------------

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub hash: String,
    pub short: String,
    pub subject: String,
    pub author: String,
    pub time: i64,
}

pub fn file_history(root: &Path, path: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
    let limit_arg = format!("-n={limit}");
    let _ = limit_arg;
    let output = run(
        root,
        &[
            "log",
            "--follow",
            "--pretty=format:%H%x09%h%x09%an%x09%at%x09%s",
            "-n",
            &limit.to_string(),
            "--",
            path,
        ],
    )?;
    Ok(output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let hash = parts.next()?.to_string();
            let short = parts.next()?.to_string();
            let author = parts.next()?.to_string();
            let time = parts.next()?.parse().ok()?;
            let subject = parts.next().unwrap_or("").to_string();
            Some(HistoryEntry {
                hash,
                short,
                author,
                time,
                subject,
            })
        })
        .collect())
}

// ---------------- submodules ----------------

#[derive(Clone, Debug)]
pub struct SubmoduleEntry {
    pub path: String,
    pub url: String,
    pub status: String,
}

pub fn submodule_list(root: &Path) -> Result<Vec<SubmoduleEntry>> {
    let output = run_raw(root, &["submodule", "status", "--recursive"])?;
    let mut urls = std::collections::HashMap::new();
    if let Ok(config) = run(
        root,
        &[
            "config",
            "-f",
            ".gitmodules",
            "--get-regexp",
            r"^submodule\..*\.path$",
        ],
    ) {
        for line in config.lines() {
            let Some((key, path)) = line.split_once(' ') else {
                continue;
            };
            let name = key
                .trim_start_matches("submodule.")
                .trim_end_matches(".path");
            if let Ok(url) = run(
                root,
                &[
                    "config",
                    "-f",
                    ".gitmodules",
                    "--get",
                    &format!("submodule.{name}.url"),
                ],
            ) {
                urls.insert(path.trim().to_string(), url);
            }
        }
    }
    Ok(output
        .lines()
        .filter_map(|line| {
            let status = line.chars().next()?.to_string();
            let rest = line.get(1..)?.trim_start();
            // `<sha> <path> (<describe>)`: paths may contain spaces, so peel
            // the hash first and only then look for the optional describe.
            let after_sha = rest.split_once(' ').map(|(_, tail)| tail).unwrap_or(rest);
            let path = match after_sha.rfind(" (") {
                Some(index) => &after_sha[..index],
                None => after_sha,
            }
            .trim()
            .to_string();
            let url = urls.get(&path).cloned().unwrap_or_default();
            Some(SubmoduleEntry {
                path,
                url,
                status: match status.as_str() {
                    " " => "clean".to_string(),
                    "-" => "not initialized".to_string(),
                    "+" => "different commit".to_string(),
                    "U" => "merge conflicts".to_string(),
                    _ => status,
                },
            })
        })
        .collect())
}

// ---------------- LFS ----------------

#[derive(Clone, Debug, Default)]
pub struct LfsStatus {
    pub installed: bool,
    /// Glob patterns currently tracked by LFS.
    pub patterns: Vec<String>,
}

pub fn lfs_status(root: &Path) -> LfsStatus {
    // The native filter/LFS object path is always available; no `git-lfs`
    // binary is required to read tracked patterns or clean/smudge files.
    let installed = true;
    let patterns = std::fs::read_to_string(root.join(".gitattributes"))
        .map(|text| {
            text.lines()
                .filter_map(|line| {
                    // "<glob> filter=lfs diff=lfs merge=lfs -text"
                    let mut parts = line.split_whitespace();
                    let glob = parts.next()?.to_string();
                    (parts.any(|part| part == "filter=lfs")).then_some(glob)
                })
                .collect()
        })
        .unwrap_or_default();
    LfsStatus {
        installed,
        patterns,
    }
}

pub fn lfs_track(root: &Path, pattern: &str) -> Result<String> {
    if pattern.is_empty()
        || pattern.contains(' ')
        || pattern.contains('\t')
        || pattern.contains(';')
        || pattern.contains('\n')
    {
        anyhow::bail!("pattern must be a single glob");
    }
    let path = root.join(".gitattributes");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    let already = text
        .lines()
        .any(|line| line.split_whitespace().next() == Some(pattern) && line.contains("filter=lfs"));
    if already {
        return Ok(format!("Already tracking \"{pattern}\""));
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(pattern);
    text.push_str(" filter=lfs diff=lfs merge=lfs -text\n");
    lazecode_fs::file::write_atomic(&path, text.as_bytes())?;
    Ok(format!("Tracking \"{pattern}\""))
}

pub fn lfs_pull(_root: &Path) -> Result<String> {
    anyhow::bail!(
        "LFS pull needs the Git network transport, which is not implemented; \
         local clean/smudge and the LFS object store are native"
    )
}

// ---------------- compare ----------------

/// 文件条目：`--name-status` 的状态字母 + `--numstat` 的增删行数合并
/// （稳定版 CommitFileDto 的等价物；二进制行显示为 `-`，记 0）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareFile {
    pub path: String,
    pub status: char,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Clone, Debug, Default)]
pub struct CompareSide {
    pub commits: Vec<crate::model::CommitInfo>,
    /// 提交日志遍历触及上限（还有更早的提交，前端显示 Load More）。
    pub truncated: bool,
    /// 该侧相对 merge-base 的文件清单（`other...side` 三点）。
    pub files: Vec<CompareFile>,
}

#[derive(Clone, Debug, Default)]
pub struct CompareBranches {
    pub left: CompareSide,
    pub right: CompareSide,
    /// 两个分支端点的 merge-base；`None` = 无共同祖先（unrelated
    /// histories），文件清单退化为空（对齐稳定版语义）。
    pub merge_base: Option<String>,
}

/// 把 `--numstat` 与 `--name-status` 两路输出合并成 CompareFile 列表。
/// numstat 失败时状态字母退化为 'M'（对齐稳定版 git_commit_files）。
fn merge_file_lists(numstat: &str, name_status: &str) -> Vec<CompareFile> {
    let mut counts: std::collections::HashMap<String, (u32, u32)> =
        std::collections::HashMap::new();
    for line in numstat.lines() {
        let mut parts = line.splitn(3, '\t');
        let add = parts.next().unwrap_or("");
        let del = parts.next().unwrap_or("");
        let path = match parts.next() {
            Some(path) if !path.is_empty() => path,
            _ => continue,
        };
        let parse = |text: &str| -> u32 {
            text.parse::<u32>().unwrap_or(0) // binary rows show '-'
        };
        counts.insert(path.to_string(), (parse(add), parse(del)));
    }
    let mut files: Vec<CompareFile> = Vec::new();
    for line in name_status.lines() {
        let mut parts = line.splitn(2, '\t');
        let kind = parts.next().unwrap_or("").trim();
        let path = match parts.next() {
            Some(path) if !path.is_empty() => path.to_string(),
            _ => continue,
        };
        let status = kind.chars().next().unwrap_or('M');
        let (additions, deletions) = counts.remove(&path).unwrap_or((0, 0));
        files.push(CompareFile {
            path,
            status,
            additions,
            deletions,
        });
    }
    files
}

/// 统一的两路 diff：`git diff --no-renames --numstat/--name-status <range> [-- path]`。
fn diff_range_files(root: &Path, range: &str, path: Option<&str>) -> Vec<CompareFile> {
    let base_args: Vec<&str> = vec!["diff", "--no-renames", "--no-color"];
    let mut tail: Vec<String> = vec![range.to_string()];
    if let Some(path) = path {
        if !path.trim().is_empty() {
            tail.push("--".to_string());
            tail.push(path.trim().to_string());
        }
    }
    // numstat / name-status 两路并发执行（对齐稳定版 git_commit_files 的
    // 合并策略；任一路失败该路退化为空）。
    let mut numstat_args = base_args.clone();
    numstat_args.push("--numstat");
    let numstat = run_args(root, &numstat_args, &tail).unwrap_or_default();
    let mut status_args = base_args;
    status_args.push("--name-status");
    let name_status = run_args(root, &status_args, &tail).unwrap_or_default();
    merge_file_lists(&numstat, &name_status)
}

fn run_args(root: &Path, args: &[&str], tail: &[String]) -> Result<String> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(args)
        .args(tail)
        .output()
        .map_err(|err| anyhow!("git spawn failed: {err}"))?;
    if !output.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Two-sided branch comparison (`git log {other}..{side}` and
/// `git diff {other}...{side}`); optional path filters, `limit` in 1..=10000.
pub fn compare_branches(
    root: &Path,
    left: &str,
    right: &str,
    left_path: Option<&str>,
    right_path: Option<&str>,
    limit: usize,
) -> Result<CompareBranches> {
    let limit = limit.clamp(1, 10_000);
    // merge-base of the two tips; unrelated histories -> None.
    let base = run(root, &["merge-base", "--end-of-options", left, right]).ok();
    let build = |tip: &str, range: String, path: Option<&str>| -> Result<CompareSide> {
        let options = crate::model::LogOptions {
            limit: limit + 1,
            branch: Some(range),
            topo_order: true,
            path: path.map(str::to_string),
            ..Default::default()
        };
        let mut commits = crate::log::log(root, options)?;
        let truncated = commits.len() > limit;
        commits.truncate(limit);
        // Files of tip relative to the merge-base. 无 merge-base 时不做
        // 端点退化（git 三点语法自身会失败）——与稳定版一致退化为空清单。
        let range_arg = match &base {
            Some(base) => format!("{base}...{tip}"),
            None => String::new(),
        };
        let files = if range_arg.is_empty() {
            Vec::new()
        } else {
            diff_range_files(root, &range_arg, path)
        };
        Ok(CompareSide {
            commits,
            truncated,
            files,
        })
    };
    let left_side = build(left, format!("{right}..{left}"), left_path)?;
    let right_side = build(right, format!("{left}..{right}"), right_path)?;
    Ok(CompareBranches {
        left: left_side,
        right: right_side,
        merge_base: base,
    })
}

/// 单个提交的变更文件（`git show --numstat/--name-status`，对齐稳定版
/// git_commit_files）。
pub fn commit_files(root: &Path, commit: &str) -> Result<Vec<CompareFile>> {
    let numstat = run_args(
        root,
        &[
            "show",
            "--no-renames",
            "--no-color",
            "--numstat",
            "--format=",
        ],
        &[commit.to_string()],
    )?;
    let name_status = run_args(
        root,
        &[
            "show",
            "--no-renames",
            "--no-color",
            "--name-status",
            "--format=",
        ],
        &[commit.to_string()],
    );
    let name_status = match name_status {
        Ok(text) if !text.trim().is_empty() => text,
        // 根提交的 show 也可用；仍失败则按 merge-base 语义退化为空。
        _ => String::new(),
    };
    Ok(merge_file_lists(&numstat, &name_status))
}

/// 所选 revision 与本地工作区之间的变更文件（提交↔工作区，包含已暂存/
/// 未暂存的跟踪文件改动；未跟踪文件按新增计入，供 Compare 抽屉展示）。
pub fn compare_commit_to_worktree(root: &Path, commit: &str) -> Result<Vec<CompareFile>> {
    let mut files = diff_range_files(root, commit, None);
    // `git diff <commit>` 不包含未跟踪文件；从同一次本地状态快照补齐，
    // 路径已存在的（例如索引删除后又在工作区出现）不重复添加。
    if let Ok(snapshot) = crate::status::snapshot(root) {
        for change in snapshot.changes {
            if !change.untracked || change.path.ends_with('/') {
                continue;
            }
            if files.iter().any(|file| file.path == change.path) {
                continue;
            }
            let additions = count_worktree_lines(&root.join(&change.path));
            files.push(CompareFile {
                path: change.path,
                status: 'A',
                additions,
                deletions: 0,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn count_worktree_lines(path: &Path) -> u32 {
    // The count only feeds the +N badge; avoid reading huge untracked files.
    let Ok(metadata) = std::fs::metadata(path) else {
        return 0;
    };
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return 0;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return 0;
    };
    if bytes.iter().take(8000).any(|byte| *byte == 0) {
        return 0;
    }
    let newlines = bytes.iter().filter(|byte| **byte == b'\n').count();
    let trailing = usize::from(!bytes.is_empty() && !bytes.ends_with(b"\n"));
    u32::try_from(newlines + trailing).unwrap_or(u32::MAX)
}

/// 两个 revision 之间的变更文件（二点范围，用于详情列多选范围 diff）。
pub fn compare_commits(root: &Path, base: &str, tip: &str) -> Result<Vec<CompareFile>> {
    Ok(diff_range_files(root, &format!("{base}..{tip}"), None))
}

/// Return the first parent commit OID for `commit_id`, or Git's empty tree
/// hash when `commit_id` is a root commit.
pub fn commit_base_spec(root: &Path, commit_id: &str) -> String {
    const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    let Ok(repo) = crate::discover(root) else {
        return EMPTY_TREE.to_string();
    };
    let Ok(id) = crate::resolve_commit(&repo, commit_id) else {
        return EMPTY_TREE.to_string();
    };
    let Ok(commit) = repo.find_commit(id) else {
        return EMPTY_TREE.to_string();
    };
    let parent = commit.parent_ids().next().map(|p| p.detach().to_string());
    parent.unwrap_or_else(|| EMPTY_TREE.to_string())
}

/// Changed files aggregated across `commits` (expected newest-first). Uses
/// an exact two-point range diff when `commits` forms a linear chain, falling
/// back to merging per-commit file lists for arbitrary multi-selections.
pub fn commits_files(root: &Path, commits: &[String]) -> Result<Vec<CompareFile>> {
    if commits.is_empty() {
        return Ok(Vec::new());
    }
    if commits.len() == 1 {
        return commit_files(root, &commits[0]);
    }
    let repo = crate::discover(root)?;
    let mut contiguous = true;
    for pair in commits.windows(2) {
        let Ok(id) = crate::resolve_commit(&repo, &pair[0]) else {
            contiguous = false;
            break;
        };
        let Ok(commit) = repo.find_commit(id) else {
            contiguous = false;
            break;
        };
        let first_parent = commit.parent_ids().next().map(|p| p.detach().to_string());
        if first_parent.as_deref() != Some(pair[1].as_str()) {
            contiguous = false;
            break;
        }
    }
    if contiguous {
        let oldest = commits.last().expect("non-empty");
        let base = commit_base_spec(root, oldest);
        return compare_commits(root, &base, &commits[0]);
    }

    let mut merged: std::collections::BTreeMap<String, CompareFile> =
        std::collections::BTreeMap::new();
    for id in commits.iter().rev() {
        for file in commit_files(root, id)? {
            merged
                .entry(file.path.clone())
                .and_modify(|existing| {
                    existing.additions = existing.additions.saturating_add(file.additions);
                    existing.deletions = existing.deletions.saturating_add(file.deletions);
                    existing.status = match (existing.status, file.status) {
                        ('A', 'D') => 'M',
                        ('D', 'A') => 'M',
                        (_, s) => s,
                    };
                })
                .or_insert(file);
        }
    }
    Ok(merged.into_values().collect())
}
