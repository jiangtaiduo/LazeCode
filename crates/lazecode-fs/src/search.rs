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

/// Editor buffers and `write_text_file` both assume LF text plus a separate
/// `Eol` style; raw file text must be normalized before it becomes a snapshot.
fn to_lf(text: String) -> String {
    if text.contains("\r\n") {
        text.replace("\r\n", "\n")
    } else {
        text
    }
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
/// exclusions (`*.ts,*.tsx,!*.d.ts`).
struct IncludeFilter {
    include: Option<globset::GlobSet>,
    exclude: globset::GlobSet,
}

impl IncludeFilter {
    fn is_match(&self, name: &str) -> bool {
        if self.exclude.is_match(name) {
            return false;
        }
        self.include
            .as_ref()
            .map_or(true, |matcher| matcher.is_match(name))
    }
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
    for pattern in spec
        .split([',', ';'])
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
    {
        if let Some(pattern) = pattern.strip_prefix('!') {
            let pattern = pattern.trim();
            if pattern.is_empty() {
                continue;
            }
            let glob =
                globset::Glob::new(pattern).map_err(|err| FsError::Pattern(err.to_string()))?;
            exclude.add(glob);
        } else {
            let glob =
                globset::Glob::new(pattern).map_err(|err| FsError::Pattern(err.to_string()))?;
            include.add(glob);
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
    text: String,
}

/// Candidate files in walk order. Both search and replace use this walk so a
/// display limit in the search panel can never truncate a replace operation.
fn candidate_files<'a>(
    root: &'a Path,
    options: &'a SearchOptions,
    cancel: Option<&'a AtomicBool>,
) -> Result<impl Iterator<Item = CandidateFile> + 'a, FsError> {
    let include = include_matcher(options)?;
    let walker = ignore::WalkBuilder::new(root)
        .hidden(true)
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
            if include
                .as_ref()
                .is_some_and(|matcher| !matcher.is_match(name))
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
            if bytes.iter().take(8192).any(|b| *b == 0) {
                return None;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                return None;
            };
            Some(CandidateFile {
                path: entry.path().to_path_buf(),
                relative: entry
                    .path()
                    .strip_prefix(root)
                    .unwrap_or(entry.path())
                    .to_path_buf(),
                text: text.to_string(),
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
    'files: for candidate in candidate_files(root, options, cancel)? {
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
    pub before_text: String,
    pub after_text: String,
    pub count: usize,
    pub eol: crate::Eol,
}

/// Replace matching text in files under `root`. Returns total number of replacements made.
pub fn replace_in_files(
    root: &Path,
    query: &str,
    replacement: &str,
    options: &SearchOptions,
    cancel: Option<&AtomicBool>,
) -> Result<usize> {
    let (total_count, _) =
        replace_in_files_detailed(root, query, replacement, options, cancel)?;
    Ok(total_count)
}

/// Replace matching text in files under `root` and return both the total
/// match count and per-file before/after snapshots for workspace undo/history.
pub fn replace_in_files_detailed(
    root: &Path,
    query: &str,
    replacement: &str,
    options: &SearchOptions,
    cancel: Option<&AtomicBool>,
) -> Result<(usize, Vec<ReplacedFileDetail>)> {
    if query.is_empty() {
        return Ok((0, Vec::new()));
    }
    let matcher = search_matcher(query, options)?;

    let mut total_count = 0;
    let mut details = Vec::new();
    for candidate in candidate_files(root, options, cancel)? {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            break;
        }
        let count = matcher.find_iter(&candidate.text).count();
        if count == 0 {
            continue;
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
        let eol = crate::Eol::detect(candidate.text.as_bytes());
        crate::file::write_atomic(&candidate.path, after_text.as_bytes())?;
        total_count += count;
        // Snapshots feed the editor rope and `write_text_file`, which re-apply
        // `eol` themselves; hand them LF text or CRLF files double every `\r`.
        details.push(ReplacedFileDetail {
            path: candidate.path,
            before_text: to_lf(candidate.text),
            after_text: to_lf(after_text),
            count,
            eol,
        });
    }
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
}
