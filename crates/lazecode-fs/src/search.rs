use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{FsError, Result};

#[derive(Clone, Debug)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// Optional glob restricting the file name (e.g. `*.rs`).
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

fn include_matcher(options: &SearchOptions) -> Result<Option<globset::GlobMatcher>, FsError> {
    match &options.include {
        Some(glob) if !glob.trim().is_empty() => {
            let glob = glob.trim();
            Ok(Some(
                globset::Glob::new(glob)
                    .map_err(|err| FsError::Pattern(err.to_string()))?
                    .compile_matcher(),
            ))
        }
        _ => Ok(None),
    }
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

/// Replace matching text in files under `root`. Returns total number of replacements made.
pub fn replace_in_files(
    root: &Path,
    query: &str,
    replacement: &str,
    options: &SearchOptions,
    cancel: Option<&AtomicBool>,
) -> Result<usize> {
    if query.is_empty() {
        return Ok(0);
    }
    let matcher = search_matcher(query, options)?;

    let mut total_count = 0;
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
        crate::file::write_atomic(&candidate.path, replaced.as_bytes())?;
        total_count += count;
    }
    Ok(total_count)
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
}
