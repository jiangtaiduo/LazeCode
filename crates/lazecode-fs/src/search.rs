use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{FsError, Result};

#[derive(Clone, Debug)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// Optional file mask: comma/semicolon-separated globs, `!` excludes
    /// (`*.ts,*.tsx,!*.d.ts`).
    pub include: Option<String>,
    pub max_results: usize,
    pub max_file_bytes: u64,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            whole_word: false,
            regex: false,
            include: None,
            max_results: 500,
            max_file_bytes: 2 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub path: PathBuf,
    pub line: usize,
    /// Byte range inside `line_text`.
    pub start: usize,
    pub end: usize,
    pub line_text: String,
}

/// Compile a text filter into a regex, honouring the search flags.
pub fn compile_regex(query: &str, case_sensitive: bool) -> Result<regex::Regex, FsError> {
    regex::RegexBuilder::new(query)
        .case_insensitive(!case_sensitive)
        .size_limit(4 * 1024 * 1024)
        .build()
        .map_err(|err| FsError::Pattern(err.to_string()))
}

fn search_matcher(query: &str, options: &SearchOptions) -> Result<regex::Regex, FsError> {
    let escaped = regex::escape(query);
    let pattern = if options.regex {
        query.to_string()
    } else {
        escaped
    };
    let pattern = if options.whole_word && !options.regex {
        format!(r"\b{pattern}\b")
    } else {
        pattern
    };
    regex::RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .size_limit(4 * 1024 * 1024)
        .build()
        .map_err(|err| FsError::Pattern(err.to_string()))
}

/// A file-mask filter. PyCharm accepts comma-separated globs and `!` for
/// exclusions (`*.ts,*.tsx,!*.d.ts`). Braces/character classes may contain a
/// comma, so only top-level separators split the spec.
struct IncludeFilter {
    include: Option<globset::GlobSet>,
    exclude: globset::GlobSet,
}

impl IncludeFilter {
    /// Match both the basename (PyCharm's `*.ts` applies at any depth) and the
    /// checkout-relative path (`src/**/*.ts`).
    fn is_match(&self, relative: &Path, name: &str) -> bool {
        let relative = relative.to_string_lossy().replace('\\', "/");
        if self.exclude.is_match(name) || self.exclude.is_match(&relative) {
            return false;
        }
        self.include
            .as_ref()
            .is_none_or(|matcher| matcher.is_match(name) || matcher.is_match(&relative))
    }
}

fn compile_glob(pattern: &str) -> Result<globset::Glob, FsError> {
    globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map_err(|err| FsError::Pattern(err.to_string()))
}

/// Split a mask on top-level commas/semicolons only. Commas inside `{a,b}`
/// alternation and `[a,b]` character classes are part of the pattern, and an
/// escaped separator (`\,`) stays literal.
fn split_mask(spec: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut braces = 0i32;
    let mut brackets = 0i32;
    let mut chars = spec.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                current.push(ch);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '{' => {
                braces += 1;
                current.push(ch);
            }
            '}' => {
                braces = (braces - 1).max(0);
                current.push(ch);
            }
            '[' => {
                brackets += 1;
                current.push(ch);
            }
            ']' => {
                brackets = (brackets - 1).max(0);
                current.push(ch);
            }
            ',' | ';' if braces == 0 && brackets == 0 => {
                let part = current.trim();
                if !part.is_empty() {
                    parts.push(part.to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let part = current.trim();
    if !part.is_empty() {
        parts.push(part.to_string());
    }
    parts
}

fn include_matcher(options: &SearchOptions) -> Result<Option<IncludeFilter>, FsError> {
    let Some(spec) = options
        .include
        .as_deref()
        .filter(|spec| !spec.trim().is_empty())
    else {
        return Ok(None);
    };
    let mut include = globset::GlobSetBuilder::new();
    let mut exclude = globset::GlobSetBuilder::new();
    let mut has_include = false;
    for pattern in split_mask(spec) {
        if let Some(pattern) = pattern.strip_prefix('!') {
            let pattern = pattern.trim();
            if pattern.is_empty() {
                continue;
            }
            exclude.add(compile_glob(pattern)?);
        } else {
            include.add(compile_glob(&pattern)?);
            has_include = true;
        }
    }
    Ok(Some(IncludeFilter {
        include: has_include
            .then(|| {
                include
                    .build()
                    .map_err(|err| FsError::Pattern(err.to_string()))
            })
            .transpose()?,
        exclude: exclude
            .build()
            .map_err(|err| FsError::Pattern(err.to_string()))?,
    }))
}

struct CandidateFile {
    path: PathBuf,
    relative: PathBuf,
    /// LF-normalized text decoded with the file's detected encoding.
    text: String,
    encoding: Option<&'static encoding_rs::Encoding>,
    eol: crate::Eol,
    had_bom: bool,
    lossy: bool,
    /// Original on-disk bytes, kept only for Replace in Files rollback.
    raw: Option<Vec<u8>>,
}

/// Candidate files in walk order. Both search and replace use this walk so a
/// display limit in the search panel can never truncate a replace operation.
fn candidate_files<'a>(
    root: &'a Path,
    options: &'a SearchOptions,
    cancel: Option<&'a AtomicBool>,
    keep_raw: bool,
) -> Result<impl Iterator<Item = CandidateFile> + 'a, FsError> {
    let include = include_matcher(options)?;
    // Hidden files are *not* skipped: `.github/workflows/ci.yml` and `.env` are
    // tracked project files. `.git` and other default ignored directories are
    // still filtered below, and gitignore rules keep applying.
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .follow_links(false)
        .max_depth(Some(64))
        .filter_entry(|entry| !crate::is_default_ignored(entry.file_name()))
        .build();
    Ok(walker
        .take_while(move |_| !cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)))
        .filter_map(move |entry| {
            let Ok(entry) = entry else { return None };
            if !entry.file_type().is_some_and(|ty| ty.is_file()) {
                return None;
            }
            let name = entry.file_name().to_str()?;
            let relative = entry
                .path()
                .strip_prefix(root)
                .unwrap_or(entry.path())
                .to_path_buf();
            if include
                .as_ref()
                .is_some_and(|matcher| !matcher.is_match(&relative, name))
            {
                return None;
            }
            let Ok(metadata) = entry.metadata() else {
                return None;
            };
            if metadata.len() > options.max_file_bytes {
                return None;
            }
            let Ok(bytes) = std::fs::read(entry.path()) else {
                return None;
            };
            let Ok(file) = crate::file::decode_text_bytes(entry.path(), &bytes) else {
                return None;
            };
            Some(CandidateFile {
                path: entry.path().to_path_buf(),
                relative,
                text: file.text,
                encoding: file.encoding,
                eol: file.eol,
                had_bom: file.had_bom,
                lossy: file.lossy,
                raw: keep_raw.then_some(bytes),
            })
        }))
}

/// Search file contents under `root`. The walk respects `.gitignore`.
///
/// Cancellation is cooperative: pass `Some(&flag)` and set it to true to stop.
pub fn search_in_files(
    root: &Path,
    query: &str,
    options: &SearchOptions,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<SearchHit>> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let matcher = search_matcher(query, options)?;

    let mut hits = Vec::new();
    'files: for candidate in candidate_files(root, options, cancel, false)? {
        for (line_idx, line) in candidate.text.split_inclusive('\n').enumerate() {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                break 'files;
            }
            let line_text = line.trim_end_matches(['\r', '\n']);
            for found in matcher.find_iter(line_text) {
                hits.push(SearchHit {
                    path: candidate.relative.clone(),
                    line: line_idx + 1,
                    start: found.start(),
                    end: found.end(),
                    line_text: line_text.to_string(),
                });
                if hits.len() >= options.max_results {
                    break 'files;
                }
            }
        }
    }
    Ok(hits)
}

/// Per-file diff metadata emitted by [`replace_in_files_detailed`] so callers
/// can record composite multi-file undo entries and Local History snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacedFileDetail {
    pub path: PathBuf,
    /// LF-normalized snapshot text.
    pub before_text: String,
    /// LF-normalized snapshot text.
    pub after_text: String,
    pub count: usize,
    pub eol: crate::Eol,
    /// Encoding detected before the replace, so undo restores the same bytes.
    pub encoding: Option<&'static encoding_rs::Encoding>,
    pub had_bom: bool,
}

/// Upper bound on the before/after text kept for one Replace in Files undo
/// entry. Files come from a walk capped by `max_file_bytes`, but the caller
/// controls that setting; an explicit cap keeps a single huge file from
/// exhausting memory.
pub const MAX_REPLACE_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
/// Upper bound on the number of files in one Replace in Files undo entry.
pub const MAX_REPLACE_FILES: usize = 2048;

#[derive(Clone, Copy)]
struct ReplaceBudget {
    max_bytes: usize,
    max_files: usize,
}

impl Default for ReplaceBudget {
    fn default() -> Self {
        Self {
            max_bytes: MAX_REPLACE_SNAPSHOT_BYTES,
            max_files: MAX_REPLACE_FILES,
        }
    }
}

struct PendingReplace {
    path: PathBuf,
    before_text: String,
    after_text: String,
    before_bytes: Vec<u8>,
    after_bytes: Vec<u8>,
    count: usize,
    eol: crate::Eol,
    encoding: Option<&'static encoding_rs::Encoding>,
    had_bom: bool,
}

fn replace_budget_error(root: &Path, message: String) -> FsError {
    FsError::Write {
        path: root.to_path_buf(),
        source: std::io::Error::other(message),
    }
}

/// Replace matching text in files under `root`. Returns total number of replacements made.
pub fn replace_in_files(
    root: &Path,
    query: &str,
    replacement: &str,
    options: &SearchOptions,
    cancel: Option<&AtomicBool>,
) -> Result<usize> {
    let (total_count, _) = replace_in_files_detailed(root, query, replacement, options, cancel)?;
    Ok(total_count)
}

/// Replace matching text in files under `root` and return both the total
/// match count and per-file before/after snapshots for workspace undo/history.
///
/// The operation is all-or-nothing: every replacement is computed and written
/// to a sibling temporary file first, then the temporaries are renamed into
/// place. A failure while preparing or committing restores already replaced
/// files from their original bytes, so `Err` never means a partial replace.
pub fn replace_in_files_detailed(
    root: &Path,
    query: &str,
    replacement: &str,
    options: &SearchOptions,
    cancel: Option<&AtomicBool>,
) -> Result<(usize, Vec<ReplacedFileDetail>)> {
    replace_in_files_bounded(
        root,
        query,
        replacement,
        options,
        cancel,
        ReplaceBudget::default(),
        |_| {},
    )
}

fn replace_in_files_bounded(
    root: &Path,
    query: &str,
    replacement: &str,
    options: &SearchOptions,
    cancel: Option<&AtomicBool>,
    budget: ReplaceBudget,
    mut before_commit: impl FnMut(&[PendingReplace]),
) -> Result<(usize, Vec<ReplacedFileDetail>)> {
    if query.is_empty() {
        return Ok((0, Vec::new()));
    }
    let matcher = search_matcher(query, options)?;

    let mut total_count = 0;
    let mut snapshot_bytes = 0usize;
    let mut pending: Vec<PendingReplace> = Vec::new();
    for candidate in candidate_files(root, options, cancel, true)? {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            break;
        }
        let count = matcher.find_iter(&candidate.text).count();
        if count == 0 {
            continue;
        }
        if candidate.lossy {
            return Err(FsError::Lossy {
                path: candidate.path,
            });
        }
        // A literal query's replacement is text, not a regex expansion:
        // `$HOME` and `$1` must survive verbatim. Real regex queries keep
        // capture expansion.
        let replaced = if options.regex {
            matcher.replace_all(&candidate.text, replacement)
        } else {
            matcher.replace_all(&candidate.text, regex::NoExpand(replacement))
        };
        let after_text = replaced.into_owned();
        if after_text == candidate.text {
            continue;
        }
        // Encode with the detected encoding/eol so replacing a Windows-1252 or
        // UTF-16 file never rewrites it as UTF-8.
        let after_bytes = crate::file::encode_text_file(
            &after_text,
            candidate.encoding,
            candidate.eol,
            candidate.had_bom,
        )
        .map_err(|err| match err {
            FsError::Unmappable { encoding, .. } => FsError::Unmappable {
                path: candidate.path.clone(),
                encoding,
            },
            other => other,
        })?;
        let before_bytes = candidate
            .raw
            .expect("replace walks always keep the original bytes");
        let entry_bytes = before_bytes.len().saturating_add(after_bytes.len());
        if entry_bytes > budget.max_bytes {
            return Err(replace_budget_error(
                root,
                format!(
                    "Replace in Files cannot snapshot {} ({} bytes of undo data, limit {} bytes); \
                     narrow the file mask and retry",
                    candidate.path.display(),
                    entry_bytes,
                    budget.max_bytes
                ),
            ));
        }
        if pending.len() + 1 > budget.max_files {
            return Err(replace_budget_error(
                root,
                format!(
                    "Replace in Files would touch more than {} files; narrow the file mask and retry",
                    budget.max_files
                ),
            ));
        }
        snapshot_bytes = snapshot_bytes.saturating_add(entry_bytes);
        if snapshot_bytes > budget.max_bytes {
            return Err(replace_budget_error(
                root,
                format!(
                    "Replace in Files would keep {} bytes of undo snapshots (limit {} bytes); \
                     narrow the file mask and retry",
                    snapshot_bytes, budget.max_bytes
                ),
            ));
        }
        total_count += count;
        pending.push(PendingReplace {
            path: candidate.path,
            before_text: candidate.text,
            after_text,
            before_bytes,
            after_bytes,
            count,
            eol: candidate.eol,
            encoding: candidate.encoding,
            had_bom: candidate.had_bom,
        });
    }

    if pending.is_empty() {
        return Ok((0, Vec::new()));
    }

    // Phase 1: write every replacement to a sibling temporary. Any failure
    // drops the prepared writes, removing their temporaries and leaving every
    // target byte-for-byte unchanged.
    let mut prepared = Vec::with_capacity(pending.len());
    for replace in &pending {
        prepared.push(crate::file::prepare_write(
            &replace.path,
            &replace.after_bytes,
        )?);
    }

    before_commit(&pending);

    // Phase 2: commit the renames. A failure restores the files committed so
    // far from their original bytes; remaining temporaries drop automatically.
    for (index, write) in prepared.into_iter().enumerate() {
        if let Err(err) = write.commit() {
            let mut rollback_error = None;
            for replace in pending[..index].iter().rev() {
                if let Err(rollback) =
                    crate::file::write_atomic(&replace.path, &replace.before_bytes)
                {
                    rollback_error.get_or_insert(rollback);
                }
            }
            if let Some(rollback) = rollback_error {
                return Err(replace_budget_error(
                    root,
                    format!("{err}; restoring already replaced files also failed: {rollback}"),
                ));
            }
            return Err(err);
        }
    }

    let details = pending
        .into_iter()
        .map(|replace| ReplacedFileDetail {
            path: replace.path,
            before_text: replace.before_text,
            after_text: replace.after_text,
            count: replace.count,
            eol: replace.eol,
            encoding: replace.encoding,
            had_bom: replace.had_bom,
        })
        .collect();
    Ok((total_count, details))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_matches_and_respects_include() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn main() {}\nlet x = 1;\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "fn main() {}\n").unwrap();
        let options = SearchOptions {
            include: Some("*.rs".into()),
            ..Default::default()
        };
        let hits = search_in_files(dir.path(), "main", &options, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, PathBuf::from("a.rs"));
        assert_eq!(hits[0].line, 1);
        assert_eq!(&hits[0].line_text[hits[0].start..hits[0].end], "main");
    }

    #[test]
    fn include_mask_supports_lists_and_exclusions() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.ts", "b.tsx", "c.ts"] {
            std::fs::write(dir.path().join(name), "needle\n").unwrap();
        }
        let options = SearchOptions {
            include: Some("*.ts, *.tsx, !c.ts".into()),
            ..Default::default()
        };
        let mut paths: Vec<_> = search_in_files(dir.path(), "needle", &options, None)
            .unwrap()
            .into_iter()
            .map(|hit| hit.path)
            .collect();
        paths.sort();
        assert_eq!(paths, [PathBuf::from("a.ts"), PathBuf::from("b.tsx")]);
    }

    #[test]
    fn whole_word() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "main domain\n").unwrap();
        let options = SearchOptions {
            whole_word: true,
            ..Default::default()
        };
        let hits = search_in_files(dir.path(), "main", &options, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].start, 0);
    }

    #[cfg(unix)]
    #[test]
    fn replace_in_files_skips_leaf_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("target.txt");
        std::fs::write(&target, "needle\n").unwrap();
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let options = SearchOptions::default();
        assert_eq!(
            replace_in_files(dir.path(), "needle", "changed", &options, None).unwrap(),
            0,
            "replace must not follow a symlink out of the search root"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "needle\n");
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn replace_reaches_files_past_the_display_result_limit() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(
                dir.path().join(name),
                "needle one needle two\nneedle three\n",
            )
            .unwrap();
        }
        let options = SearchOptions {
            max_results: 1,
            ..Default::default()
        };
        assert_eq!(
            search_in_files(dir.path(), "needle", &options, None)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            replace_in_files(dir.path(), "needle", "found", &options, None).unwrap(),
            9
        );
        for name in ["a.txt", "b.txt", "c.txt"] {
            let content = std::fs::read_to_string(dir.path().join(name)).unwrap();
            assert!(!content.contains("needle"), "{name}: {content:?}");
            assert_eq!(content.matches("found").count(), 3, "{name}: {content:?}");
        }
    }

    #[test]
    fn literal_replacement_keeps_dollar_signs_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "use $HOME now\n").unwrap();
        let options = SearchOptions::default();
        assert_eq!(
            replace_in_files(dir.path(), "$HOME", "$HOME-$1-${name}", &options, None).unwrap(),
            1
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "use $HOME-$1-${name} now\n"
        );
    }

    #[test]
    fn regex_replacement_still_expands_captures() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "alpha-42\n").unwrap();
        let options = SearchOptions {
            regex: true,
            ..Default::default()
        };
        assert_eq!(
            replace_in_files(dir.path(), r"(alpha)-(\d+)", "$2/$1", &options, None).unwrap(),
            1
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "42/alpha\n");
    }

    #[test]
    fn replace_details_normalize_crlf_text_and_report_crlf_eol() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "alpha one\r\nalpha two\r\n").unwrap();
        let (count, details) =
            replace_in_files_detailed(dir.path(), "alpha", "beta", &SearchOptions::default(), None)
                .unwrap();
        assert_eq!(count, 2);
        assert_eq!(details.len(), 1);
        let detail = &details[0];
        // Disk keeps the file's CRLF style (raw bytes are written).
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"beta one\r\nbeta two\r\n".to_vec()
        );
        // Snapshots are LF-only so `write_text_file` does not double the `\r`.
        assert_eq!(detail.before_text, "alpha one\nalpha two\n");
        assert_eq!(detail.after_text, "beta one\nbeta two\n");
        assert_eq!(detail.eol, crate::Eol::CrLf);
        assert_eq!(detail.count, 2);
    }

    #[test]
    fn include_mask_keeps_brace_alternation_and_character_classes() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.rs", "b.ts", "c.js", "a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.path().join(name), "needle\n").unwrap();
        }
        let options = SearchOptions {
            include: Some("*.{rs,ts}".into()),
            ..Default::default()
        };
        let mut paths: Vec<_> = search_in_files(dir.path(), "needle", &options, None)
            .unwrap()
            .into_iter()
            .map(|hit| hit.path)
            .collect();
        paths.sort();
        assert_eq!(paths, [PathBuf::from("a.rs"), PathBuf::from("b.ts")]);

        let options = SearchOptions {
            include: Some("[ab].txt".into()),
            ..Default::default()
        };
        let mut paths: Vec<_> = search_in_files(dir.path(), "needle", &options, None)
            .unwrap()
            .into_iter()
            .map(|hit| hit.path)
            .collect();
        paths.sort();
        assert_eq!(paths, [PathBuf::from("a.txt"), PathBuf::from("b.txt")]);
    }

    #[test]
    fn include_mask_splits_only_top_level_separators() {
        assert_eq!(
            split_mask(r"a\,b.txt,*.{rs,ts};[a,b].txt"),
            vec![
                r"a\,b.txt".to_string(),
                "*.{rs,ts}".to_string(),
                "[a,b].txt".to_string()
            ]
        );
        assert_eq!(split_mask(" , "), Vec::<String>::new());
    }

    #[test]
    fn include_mask_matches_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/deep")).unwrap();
        std::fs::create_dir_all(dir.path().join("other")).unwrap();
        std::fs::write(dir.path().join("src/deep/x.ts"), "needle\n").unwrap();
        std::fs::write(dir.path().join("src/z.js"), "needle\n").unwrap();
        std::fs::write(dir.path().join("other/y.ts"), "needle\n").unwrap();

        let options = SearchOptions {
            include: Some("src/**/*.ts".into()),
            ..Default::default()
        };
        let paths: Vec<_> = search_in_files(dir.path(), "needle", &options, None)
            .unwrap()
            .into_iter()
            .map(|hit| hit.path)
            .collect();
        assert_eq!(paths, [PathBuf::from("src/deep/x.ts")]);

        // A single `*` must not cross a path separator.
        let options = SearchOptions {
            include: Some("src/*.ts".into()),
            ..Default::default()
        };
        assert!(search_in_files(dir.path(), "needle", &options, None)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn search_covers_tracked_dotfiles_but_not_git_metadata() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".github/workflows")).unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".github/workflows/ci.yml"), "run: needle\n").unwrap();
        std::fs::write(dir.path().join(".env"), "needle=1\n").unwrap();
        std::fs::write(dir.path().join(".git/config"), "needle\n").unwrap();

        let mut paths: Vec<_> =
            search_in_files(dir.path(), "needle", &SearchOptions::default(), None)
                .unwrap()
                .into_iter()
                .map(|hit| hit.path)
                .collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                PathBuf::from(".env"),
                PathBuf::from(".github/workflows/ci.yml")
            ]
        );
    }

    #[test]
    fn search_and_replace_decode_latin1_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.txt");
        // 0xE9 is `é` in Latin-1/Windows-1252 and invalid UTF-8.
        std::fs::write(&path, b"caf\xe9 needle\n").unwrap();

        let hits = search_in_files(dir.path(), "needle", &SearchOptions::default(), None).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0].line_text.contains("café"),
            "{:?}",
            hits[0].line_text
        );

        let (_, details) = replace_in_files_detailed(
            dir.path(),
            "needle",
            "found",
            &SearchOptions::default(),
            None,
        )
        .unwrap();
        assert_eq!(details.len(), 1);
        assert!(details[0].encoding.is_some());
        // The replacement round-trips through the detected encoding.
        assert_eq!(std::fs::read(&path).unwrap(), b"caf\xe9 found\n".to_vec());
    }

    #[cfg(unix)]
    #[test]
    fn replace_commit_failure_restores_every_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let first_dir = dir.path().join("first");
        let second_dir = dir.path().join("second");
        std::fs::create_dir_all(&first_dir).unwrap();
        std::fs::create_dir_all(&second_dir).unwrap();
        let first = first_dir.join("a.txt");
        let second = second_dir.join("b.txt");
        std::fs::write(&first, "needle\n").unwrap();
        std::fs::write(&second, "needle\n").unwrap();

        let blocked = std::cell::RefCell::new(PathBuf::new());
        let result = replace_in_files_bounded(
            dir.path(),
            "needle",
            "found",
            &SearchOptions::default(),
            None,
            ReplaceBudget::default(),
            |pending| {
                assert!(pending.len() >= 2);
                // Make the *last* commit fail: earlier renames must be rolled
                // back to prove the operation is all-or-nothing.
                let parent = pending.last().unwrap().path.parent().unwrap().to_path_buf();
                std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
                *blocked.borrow_mut() = parent;
            },
        );
        let error = result.unwrap_err();
        assert!(!error.to_string().is_empty());

        // Restore write permission so the tempdir can be cleaned up, then
        // remove a temporary the read-only directory could not drop.
        let blocked = blocked.into_inner();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o755)).unwrap();
        for entry in std::fs::read_dir(&blocked).unwrap().flatten() {
            if entry.file_name().to_string_lossy().contains(".laze-") {
                let _ = std::fs::remove_file(entry.path());
            }
        }

        assert_eq!(std::fs::read_to_string(&first).unwrap(), "needle\n");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "needle\n");
    }

    #[test]
    fn replace_budget_rejects_before_any_write() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("a.txt");
        let second = dir.path().join("b.txt");
        std::fs::write(&first, "needle\n").unwrap();
        std::fs::write(&second, "needle\n").unwrap();

        // Per-entry cap.
        let err = replace_in_files_bounded(
            dir.path(),
            "needle",
            "found",
            &SearchOptions::default(),
            None,
            ReplaceBudget {
                max_bytes: 4,
                max_files: 10,
            },
            |_| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("narrow the file mask"), "{err}");

        // File-count cap.
        let err = replace_in_files_bounded(
            dir.path(),
            "needle",
            "found",
            &SearchOptions::default(),
            None,
            ReplaceBudget {
                max_bytes: usize::MAX,
                max_files: 1,
            },
            |_| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("more than 1 files"), "{err}");

        assert_eq!(std::fs::read_to_string(&first).unwrap(), "needle\n");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "needle\n");
    }
}
