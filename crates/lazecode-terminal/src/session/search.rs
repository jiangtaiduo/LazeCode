//! Full-history search across the hot grid and the cold spool.
//!
//! The hot scan copies bounded row chunks while holding the VT lock and runs
//! the matcher outside it, so a no-match query over a long scrollback cannot
//! stall frame snapshots. Rows are addressed by stable absolute ids; a reset
//! or column reflow invalidates the id space, so the scan restarts.

use super::*;

/// Hits are capped so the find bar stays responsive.
const MAX_HITS: usize = 2_000;
/// Rows copied per lock acquisition; bounds how long a frame waits.
const CHUNK_ROWS: usize = 256;
/// Restarts allowed when output evicts rows or the grid reflows mid-scan.
const MAX_RESTARTS: usize = 3;

struct Compiled {
    regex: Option<RegexSearch>,
    /// Pattern the cold store scans with (escaped literal for a bad regex).
    pattern: String,
    /// Case-folded literal used when the query is not a valid regex at all.
    folded: String,
}

fn compile(query: &str) -> Compiled {
    match RegexSearch::new(query) {
        Ok(regex) => Compiled {
            regex: Some(regex),
            pattern: query.to_string(),
            folded: query.to_lowercase(),
        },
        Err(_) => {
            // Escaping keeps rio's smart-case: lowercase queries fold case,
            // uppercase ones stay case-sensitive.
            let literal = escape_literal_pattern(query);
            match RegexSearch::new(&literal) {
                Ok(regex) => Compiled {
                    regex: Some(regex),
                    pattern: literal,
                    folded: query.to_lowercase(),
                },
                Err(_) => Compiled {
                    regex: None,
                    pattern: query.to_string(),
                    folded: query.to_lowercase(),
                },
            }
        }
    }
}

fn match_line(id: i64) -> i32 {
    id.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// Full-history search shared by the synchronous and background entry points.
pub(super) fn search_all(
    term: &FairMutex<Crosswords<Proxy>>,
    spool: &Mutex<SpoolState>,
    query: &str,
    cancel: &AtomicBool,
) -> Vec<TerminalMatch> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut compiled = compile(query);
    let mut attempt = 0;
    loop {
        attempt += 1;
        // Id range of the hot window at the start of this attempt. Absolute
        // ids stay on their content while output scrolls and the spool trims
        // the ring, so only a reset or a reflow invalidates them.
        let (evicted, end_id, cols, in_alt) = {
            let term = term.lock();
            let evicted = term.grid.lines_evicted() as i64;
            let hot = term.history_size() as i64;
            let rows = term.grid.screen_lines() as i64;
            (
                evicted,
                evicted + hot + rows,
                term.grid.columns(),
                term.mode().contains(RioMode::ALT_SCREEN),
            )
        };
        let snapshot = if in_alt {
            None
        } else {
            // A search must not sample the pre-reflow id space while a width
            // change is still pending; otherwise its hits can be obsolete
            // before the worker installs the new layout.
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                let mut spool = spool.lock();
                let Some(store) = spool.store.as_mut() else {
                    break None;
                };
                if store.reflow_pending() {
                    let _ = store.poll_reflow();
                    if store.reflow_pending() {
                        drop(spool);
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                }
                break store.search_snapshot().ok();
            }
        };
        let mut matches: Vec<TerminalMatch> = Vec::new();
        let mut scratch = compiled
            .regex
            .as_ref()
            .map(|_| crate::cold::scratch_terminal(cols));
        let mut restart = false;
        let mut next = evicted;
        while next < end_id && matches.len() < MAX_HITS {
            if cancel.load(Ordering::Relaxed) {
                return matches;
            }
            let chunk_end = (next + CHUNK_ROWS as i64).min(end_id);
            let rows = {
                let term = term.lock();
                if term.grid.lines_evicted() as i64 != evicted || term.grid.columns() != cols {
                    // A reset or reflow moved every row; ids collected so far
                    // no longer describe this grid.
                    restart = true;
                    Vec::new()
                } else {
                    copy_rows(&term, next, chunk_end, cols)
                }
            };
            if restart || rows.is_empty() {
                break;
            }
            for (id, cells) in rows {
                if cancel.load(Ordering::Relaxed) {
                    return matches;
                }
                if let Some(regex) = compiled.regex.as_mut() {
                    let scratch = scratch.as_mut().expect("scratch for regex scan");
                    for (col, len) in
                        crate::cold::regex_spans(&cells, scratch, regex, MAX_HITS - matches.len())
                    {
                        // Checked before every hit: cancelling a broad query
                        // must not wait for the rest of the history.
                        if cancel.load(Ordering::Relaxed) {
                            return matches;
                        }
                        matches.push(TerminalMatch {
                            line: match_line(id),
                            col,
                            len,
                        });
                        if matches.len() >= MAX_HITS {
                            break;
                        }
                    }
                } else {
                    let (text, columns) = crate::cold::row_text(&cells);
                    let mut spans = Vec::new();
                    crate::cold::find_matches(
                        &text,
                        &columns,
                        &compiled.folded,
                        MAX_HITS - matches.len(),
                        &mut spans,
                    );
                    for (col, len) in spans {
                        if cancel.load(Ordering::Relaxed) {
                            return matches;
                        }
                        matches.push(TerminalMatch {
                            line: match_line(id),
                            col,
                            len,
                        });
                        if matches.len() >= MAX_HITS {
                            break;
                        }
                    }
                }
                if matches.len() >= MAX_HITS {
                    break;
                }
            }
            next = chunk_end;
        }
        if !restart && !cancel.load(Ordering::Relaxed) && matches.len() < MAX_HITS {
            if let Some(snapshot) = &snapshot {
                let remaining = MAX_HITS - matches.len();
                let mut cold = Vec::new();
                snapshot.search(
                    &compiled.pattern,
                    remaining,
                    |id, col, len| {
                        // Ids at or past the eviction base belong to the hot
                        // grid; they were scanned above.
                        if cancel.load(Ordering::Relaxed) || id as i64 >= evicted {
                            return;
                        }
                        cold.push(TerminalMatch {
                            line: match_line(id as i64),
                            col,
                            len,
                        });
                    },
                    Some(cancel),
                );
                matches.extend(cold);
            }
        }
        let stable = {
            let grid_stable = {
                let term = term.lock();
                term.grid.lines_evicted() as i64 == evicted && term.grid.columns() == cols
            };
            let cold_stable = snapshot.as_ref().is_none_or(|snapshot| {
                let spool = spool.lock();
                spool.store.as_ref().is_some_and(|store| {
                    !store.reflow_pending() && store.generation() == snapshot.generation
                })
            });
            grid_stable && cold_stable
        };
        if stable && !cancel.load(Ordering::Relaxed) {
            matches.sort_by_key(|hit| (hit.line, hit.col));
            return matches;
        }
        if cancel.load(Ordering::Relaxed) {
            return matches;
        }
        if attempt >= MAX_RESTARTS {
            // Output kept resetting/reflowing the grid; stale ids must not be
            // applied to unrelated content.
            return Vec::new();
        }
    }
}

/// Copy rows `[first_id, end_id)` out of the hot grid. Callers hold the VT
/// lock, so the copy sees a coherent grid.
fn copy_rows(
    term: &Crosswords<Proxy>,
    first_id: i64,
    end_id: i64,
    cols: usize,
) -> Vec<(i64, Vec<CellData>)> {
    let styles = term.grid.styles();
    let extras = &term.grid.extras_table;
    let base = term.grid.lines_evicted() as i64 + term.history_size() as i64;
    let hot = term.history_size() as i64;
    let rows = term.grid.screen_lines() as i64;
    let mut cells = vec![CellData::default(); cols];
    let mut out = Vec::with_capacity((end_id - first_id).max(0) as usize);
    for id in first_id..end_id {
        let line = id - base;
        if line < -hot || line >= rows {
            continue;
        }
        fill_row(&term.grid[Line(line as i32)], styles, extras, &mut cells);
        out.push((id, cells.clone()));
    }
    out
}

/// Escape a literal for rio's regex-automata matcher. The terminal crate has
/// no direct `regex` dependency; this is the same fixed meta-character set
/// used by `regex::escape`.
fn escape_literal_pattern(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '.'
                | '+'
                | '*'
                | '?'
                | '('
                | ')'
                | '|'
                | '['
                | ']'
                | '{'
                | '}'
                | '^'
                | '$'
                | '#'
                | '&'
                | '-'
                | '~'
        ) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}
