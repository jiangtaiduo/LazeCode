use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{FsError, Result};

/// Default limit for an editable whole-file read (matches the previous product).
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Hard limit even with an explicit override.
pub const MAX_FORCE_FILE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Eol {
    #[default]
    Lf,
    CrLf,
}

impl Eol {
    pub fn detect(bytes: &[u8]) -> Self {
        let mut lf = 0usize;
        let mut crlf = 0usize;
        let mut idx = 0usize;
        while idx < bytes.len() {
            if bytes[idx] == b'\n' {
                if idx > 0 && bytes[idx - 1] == b'\r' {
                    crlf += 1;
                } else {
                    lf += 1;
                }
            }
            idx += 1;
        }
        if crlf > lf {
            Eol::CrLf
        } else {
            Eol::Lf
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::CrLf => "CRLF",
        }
    }
}

/// A text file decoded into memory, ready for the rope-backed editor.
#[derive(Clone, Debug)]
pub struct TextFile {
    pub text: String,
    /// Encoding used on disk. `None` means UTF-8 without BOM.
    pub encoding: Option<&'static encoding_rs::Encoding>,
    pub eol: Eol,
    pub had_bom: bool,
    pub size: u64,
    /// True when some byte sequences could not be decoded and were replaced.
    pub lossy: bool,
}

impl TextFile {
    pub fn encoding_label(&self) -> String {
        let name = self
            .encoding
            .map(|e| e.name().to_string())
            .unwrap_or_else(|| "UTF-8".to_string());
        if self.had_bom {
            format!("{name} BOM")
        } else {
            name
        }
    }
}

pub fn read_text_file(path: &Path) -> Result<TextFile> {
    read_text_file_with_limit(path, MAX_FILE_BYTES)
}

pub fn read_text_file_with_limit(path: &Path, limit: u64) -> Result<TextFile> {
    let metadata = std::fs::metadata(path).map_err(|source| FsError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    if !metadata.is_file() {
        return Err(FsError::NotAFile {
            path: path.to_path_buf(),
        });
    }
    if metadata.len() > limit {
        return Err(FsError::TooLarge {
            path: path.to_path_buf(),
            size: metadata.len(),
            limit,
        });
    }
    let bytes = std::fs::read(path).map_err(|source| FsError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    decode_text_bytes(path, &bytes)
}

/// Decode already-read file bytes into an editable [`TextFile`].
///
/// Search needs to inspect raw bytes (for rollback) while replacing decoded
/// text, so the byte-level detection lives here instead of only inside the
/// whole-file reader. The same binary and BOM rules apply.
pub(crate) fn decode_text_bytes(path: &Path, bytes: &[u8]) -> Result<TextFile> {
    let has_utf8_bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
    let has_utf32_bom = bytes.starts_with(&[0xFF, 0xFE, 0x00, 0x00])
        || bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF]);
    let has_utf16_bom =
        !has_utf32_bom && (bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]));
    if !has_utf8_bom && !has_utf16_bom {
        if let Some(index) = bytes.iter().position(|b| *b == 0) {
            // A NUL in the first 8 KiB is a solid binary signal; a stray NUL deep
            // in a huge file is still suspicious, so keep the check simple.
            if index < 8192 {
                return Err(FsError::Binary {
                    path: path.to_path_buf(),
                });
            }
        }
    }

    let size = bytes.len() as u64;

    // BOM handling first: encoding_rs wants the BOM left in place.
    let (had_bom, encoding, text, lossy) = if has_utf8_bom {
        let (cow, _, had_errors) = encoding_rs::UTF_8.decode(&bytes[3..]);
        (true, None, cow.into_owned(), had_errors)
    } else if has_utf16_bom && bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, had_errors) = encoding_rs::UTF_16LE.decode(bytes);
        (
            true,
            Some(encoding_rs::UTF_16LE),
            cow.into_owned(),
            had_errors,
        )
    } else if has_utf16_bom && bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, had_errors) = encoding_rs::UTF_16BE.decode(bytes);
        (
            true,
            Some(encoding_rs::UTF_16BE),
            cow.into_owned(),
            had_errors,
        )
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        (false, None, text.to_string(), false)
    } else {
        let mut detector = chardetng::EncodingDetector::new();
        detector.feed(bytes, true);
        let encoding = detector.guess(None, true);
        let (cow, _, had_errors) = encoding.decode(bytes);
        (false, Some(encoding), cow.into_owned(), had_errors)
    };

    // Detect EOL after decoding: raw UTF-16 CRLF is `0D 00 0A 00`, where the
    // byte-level scan cannot see a `0D 0A` pair.
    let eol = Eol::detect(text.as_bytes());

    // Normalise CRLF to LF inside the buffer (even on mixed-EOL files); the
    // remembered `eol` style is restored on save.
    let text = if text.contains("\r\n") {
        text.replace("\r\n", "\n")
    } else {
        text
    };

    Ok(TextFile {
        text,
        encoding,
        eol,
        had_bom,
        size,
        lossy,
    })
}

/// Read only a byte range, for large-file paged viewing.
pub fn read_range(path: &Path, offset: u64, length: u64) -> Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(|source| FsError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|source| FsError::Read {
            path: path.to_path_buf(),
            source,
        })?;
    let mut buffer = vec![0u8; length as usize];
    let mut read = 0usize;
    while read < buffer.len() {
        let n = file
            .read(&mut buffer[read..])
            .map_err(|source| FsError::Read {
                path: path.to_path_buf(),
                source,
            })?;
        if n == 0 {
            break;
        }
        read += n;
    }
    buffer.truncate(read);
    Ok(buffer)
}

/// Save text atomically, restoring the original encoding, BOM and line endings.
pub fn write_text_file(
    path: &Path,
    text: &str,
    encoding: Option<&'static encoding_rs::Encoding>,
    eol: Eol,
    had_bom: bool,
) -> Result<()> {
    let bytes = encode_text_file(text, encoding, eol, had_bom).map_err(|err| match err {
        FsError::Unmappable { encoding, .. } => FsError::Unmappable {
            path: path.to_path_buf(),
            encoding,
        },
        other => other,
    })?;
    write_atomic(path, &bytes)
}

/// Save text atomically like [`write_text_file`], but follow a leaf symlink so
/// user-initiated editor saves preserve symlinks instead of replacing them.
pub fn write_text_file_preserving_link(
    path: &Path,
    text: &str,
    encoding: Option<&'static encoding_rs::Encoding>,
    eol: Eol,
    had_bom: bool,
) -> Result<()> {
    let target = resolve_write_target(path)?;
    write_text_file(&target, text, encoding, eol, had_bom)
}

/// Atomically restore raw bytes while preserving a leaf symlink, used by
/// workspace undo rollback paths that must reproduce the exact prior file.
pub fn write_bytes_file_preserving_link(path: &Path, bytes: &[u8]) -> Result<()> {
    let target = resolve_write_target(path)?;
    write_atomic(&target, bytes)
}

/// Encode buffer text exactly as [`write_text_file`] would store it, without
/// touching disk. Used to snapshot dirty buffers in their on-disk format.
pub fn encode_text_file(
    text: &str,
    encoding: Option<&'static encoding_rs::Encoding>,
    eol: Eol,
    had_bom: bool,
) -> Result<Vec<u8>> {
    let mut text = text.to_string();
    if eol == Eol::CrLf {
        // Buffer text is LF-normalised; any '\r' left before '\n' is literal
        // content (e.g. the CR of an original CRCRLF sequence), so every LF
        // must emit its own CRLF pair.
        let mut converted = String::with_capacity(text.len() + text.len() / 16);
        for ch in text.chars() {
            if ch == '\n' {
                converted.push('\r');
            }
            converted.push(ch);
        }
        text = converted;
    }
    let encoding_name = encoding.map(|enc| enc.name());
    let mut bytes: Vec<u8> = Vec::with_capacity(text.len() + 3);
    if had_bom {
        match encoding_name {
            Some("UTF-16LE") => bytes.extend_from_slice(&[0xFF, 0xFE]),
            Some("UTF-16BE") => bytes.extend_from_slice(&[0xFE, 0xFF]),
            None => bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]),
            Some(_) => {}
        }
    }
    match encoding_name {
        // encoding_rs's encoder output encoding for UTF-16 is UTF-8. Encode
        // UTF-16 explicitly so a UTF-16 BOM is never followed by UTF-8 bytes.
        Some("UTF-16LE") => {
            for unit in text.encode_utf16() {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
        }
        Some("UTF-16BE") => {
            for unit in text.encode_utf16() {
                bytes.extend_from_slice(&unit.to_be_bytes());
            }
        }
        Some(name) => {
            let (encoded, _, had_errors) = encoding
                .expect("encoding name came from the encoding")
                .encode(&text);
            if had_errors {
                return Err(FsError::Unmappable {
                    path: PathBuf::new(),
                    encoding: name,
                });
            }
            bytes.extend_from_slice(&encoded);
        }
        None => bytes.extend_from_slice(text.as_bytes()),
    }
    Ok(bytes)
}

/// Rename a file or directory without replacing an existing entry. The
/// platform rename(2) silently replaces files on Unix; this guard makes a
/// collision an explicit error. A case-only rename (same inode) is allowed.
pub fn rename_no_overwrite(from: &Path, to: &Path) -> std::result::Result<(), RenameError> {
    if from == to {
        return Ok(());
    }
    match std::fs::symlink_metadata(to) {
        Ok(metadata) => {
            if !same_entry(from, to) {
                return Err(RenameError::TargetExists {
                    is_dir: metadata.is_dir(),
                });
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(RenameError::Io(err)),
    }
    std::fs::rename(from, to).map_err(RenameError::Io)
}

#[derive(Debug, thiserror::Error)]
pub enum RenameError {
    #[error("target already exists")]
    TargetExists { is_dir: bool },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub fn same_entry(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }
}

/// Flush the file to the device. On macOS `fsync(2)` only reaches the drive
/// cache; `F_FULLFSYNC` is what survives a power loss. Volumes that reject it
/// (some network filesystems) fall back to `fsync`.
fn sync_file(file: &std::fs::File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::io::AsRawFd;
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) } == -1 {
            return file.sync_all();
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        file.sync_all()
    }
}

/// Make a completed rename durable by flushing the directory entry. Without
/// this a crash shortly after "saved" can leave the old file (or none) after
/// a power loss.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    {
        match std::fs::File::open(dir) {
            Ok(handle) => {
                if let Err(err) = handle.sync_all() {
                    log::debug!("cannot fsync {}: {err}", dir.display());
                }
            }
            Err(err) => log::debug!("cannot open {} for fsync: {err}", dir.display()),
        }
    }
}

/// A sibling temporary file that is fully written and flushed but not yet
/// renamed over its target. Transactions prepare every write first, then
/// commit them in order, so a failure while preparing leaves the tree
/// untouched. Dropping an uncommitted write removes the temporary file.
pub(crate) struct PreparedWrite {
    tmp: PathBuf,
    target: PathBuf,
    committed: bool,
}

impl PreparedWrite {
    /// Rename the prepared bytes over the target and flush the directory.
    pub(crate) fn commit(mut self) -> Result<()> {
        let dir = self
            .target
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        std::fs::rename(&self.tmp, &self.target).map_err(|source| FsError::Write {
            path: self.target.clone(),
            source,
        })?;
        self.committed = true;
        sync_dir(&dir);
        Ok(())
    }
}

impl Drop for PreparedWrite {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

/// Resolve a final symlink chain so explicit editor saves preserve the link
/// instead of replacing it with a regular file. Fails on symlink loops.
fn resolve_write_target(path: &Path) -> Result<PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..40 {
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let target = std::fs::read_link(&current).map_err(|source| FsError::Write {
                    path: current.clone(),
                    source,
                })?;
                current = if target.is_absolute() {
                    target
                } else {
                    current
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(target)
                };
            }
            _ => return Ok(current),
        }
    }
    Err(FsError::Write {
        path: path.to_path_buf(),
        source: std::io::Error::other("too many levels of symbolic links"),
    })
}

/// Write bytes to a sibling temporary file and make them durable without
/// touching the target yet. Does not follow a leaf symlink at `path`.
pub(crate) fn prepare_write(path: &Path, bytes: &[u8]) -> Result<PreparedWrite> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    // `create_new` makes the temp file unpredictable and refuses to follow a
    // pre-created symlink. A crashed process can leave a temp behind, so retry
    // with a different suffix instead of truncating it.
    let (tmp, mut file) = loop {
        let suffix = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or(0);
        let candidate = dir.join(format!(
            ".{file_name}.laze-{}-{suffix}-{nanos}.tmp",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(FsError::Write {
                    path: candidate,
                    source: err,
                });
            }
        }
    };
    let result = (|| {
        file.write_all(bytes).map_err(|source| FsError::Write {
            path: tmp.clone(),
            source,
        })?;
        sync_file(&file).map_err(|source| FsError::Write {
            path: tmp.clone(),
            source,
        })?;
        drop(file);
        // Preserve the original mode when overwriting.
        if let Ok(metadata) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&tmp, metadata.permissions());
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(PreparedWrite {
            tmp,
            target: path.to_path_buf(),
            committed: false,
        }),
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            Err(err)
        }
    }
}

/// Write bytes through a sibling temporary file + fsync + rename so a crash
/// never leaves a partially written file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    prepare_write(path, bytes)?.commit()
}

/// Atomic write with git's lock-file protocol: create `<path>.lock`
/// exclusively, write, rename. Used where a concurrent writer must be refused
/// rather than silently overwritten.
pub fn write_atomic_locked(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let lock_path = dir.join(format!("{file_name}.lock"));
    let mut created = false;
    let lock_result = (|| -> Result<()> {
        let mut lock = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(file) => {
                created = true;
                file
            }
            Err(err) => {
                return Err(FsError::Write {
                    path: lock_path.clone(),
                    source: err,
                });
            }
        };
        lock.write_all(bytes).map_err(|source| FsError::Write {
            path: lock_path.clone(),
            source,
        })?;
        sync_file(&lock).map_err(|source| FsError::Write {
            path: lock_path.clone(),
            source,
        })?;
        drop(lock);
        // Preserve the original mode when overwriting.
        if let Ok(metadata) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&lock_path, metadata.permissions());
        }
        std::fs::rename(&lock_path, path).map_err(|source| FsError::Write {
            path: path.to_path_buf(),
            source,
        })?;
        sync_dir(dir);
        Ok(())
    })();
    // Only clean up when this call created the lock; removing a foreign
    // writer's lock would break git's exclusion protocol.
    if lock_result.is_err() && created {
        let _ = std::fs::remove_file(&lock_path);
    }
    lock_result
}

/// Trash backend used by the editor.
///
/// macOS defaults to driving Finder through AppleScript. That route can trigger
/// a Finder authorization/password prompt (or fail with "you do not have
/// permission to access some items") even though the editor itself can write
/// the files. `NSFileManager` trashes the same items in-process, without
/// involving Finder or its automation permissions.
fn trash_context() -> trash::TrashContext {
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = trash::TrashContext::new();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context
    }
    #[cfg(not(target_os = "macos"))]
    {
        trash::TrashContext::new()
    }
}

/// Move a file or directory to the system trash; failures surface verbatim.
pub fn move_to_trash(path: &Path) -> Result<()> {
    trash_context().delete(path).map_err(|err| FsError::Write {
        path: path.to_path_buf(),
        source: std::io::Error::other(err.to_string()),
    })
}

/// Move many files or directories to the system trash.
///
/// A batch can partially succeed; callers that record undo snapshots should
/// use [`move_all_to_trash_detailed`] so every path that actually reached the
/// trash is recorded. This wrapper keeps the historical all-or-error shape.
pub fn move_all_to_trash(paths: &[std::path::PathBuf]) -> Result<()> {
    for (_, outcome) in move_all_to_trash_detailed(paths) {
        outcome?;
    }
    Ok(())
}

/// Move each path to the system trash and report the outcome per path.
///
/// Paths are deleted one at a time so a failure on one item cannot hide the
/// fact that earlier items were already trashed. Callers can therefore record
/// a snapshot for exactly the successes.
pub fn move_all_to_trash_detailed(
    paths: &[std::path::PathBuf],
) -> Vec<(std::path::PathBuf, Result<()>)> {
    move_all_to_trash_with(paths, move_to_trash)
}

fn move_all_to_trash_with(
    paths: &[std::path::PathBuf],
    mut mover: impl FnMut(&Path) -> Result<()>,
) -> Vec<(std::path::PathBuf, Result<()>)> {
    paths
        .iter()
        .map(|path| (path.clone(), mover(path)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_trash_avoids_finder_authorization() {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        assert!(matches!(
            trash_context().delete_method(),
            DeleteMethod::NsFileManager
        ));
    }

    #[test]
    fn trash_reports_per_path_outcomes_when_one_fails() {
        let first = PathBuf::from("/tmp/lazecode-trash-first");
        let second = PathBuf::from("/tmp/lazecode-trash-second");
        let mut call = 0usize;
        let outcomes = move_all_to_trash_with(&[first.clone(), second.clone()], |path| {
            call += 1;
            if call == 2 {
                Err(FsError::Write {
                    path: path.to_path_buf(),
                    source: std::io::Error::other("simulated failure"),
                })
            } else {
                Ok(())
            }
        });
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes[0].1.is_ok(), "first path reached the trash");
        assert!(
            outcomes[1].1.is_err(),
            "second path must report its failure"
        );
        assert_eq!(outcomes[0].0, first);
        assert_eq!(outcomes[1].0, second);
    }

    #[test]
    fn dropping_a_prepared_write_leaves_the_target_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, b"old").unwrap();
        {
            let prepared = prepare_write(&path, b"new").unwrap();
            drop(prepared);
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        // No temporary sibling survives a dropped preparation.
        let leftovers = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".laze-"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn locked_write_honors_an_existing_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index");
        std::fs::write(&path, b"old").unwrap();
        write_atomic_locked(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(!dir.path().join("index.lock").exists());

        // A lock held by a concurrent writer must be refused, not overwritten.
        let lock = dir.path().join("index.lock");
        std::fs::write(&lock, b"held by another writer").unwrap();
        assert!(write_atomic_locked(&path, b"clobber").is_err());
        assert_eq!(std::fs::read(&lock).unwrap(), b"held by another writer");
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn round_trips_utf8_lf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "hello\nworld\n").unwrap();
        let file = read_text_file(&path).unwrap();
        assert_eq!(file.eol, Eol::Lf);
        assert_eq!(file.encoding, None);
        write_text_file(&path, &file.text, file.encoding, file.eol, file.had_bom).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello\nworld\n");
    }

    #[test]
    fn preserves_crlf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "a\r\nb\r\n").unwrap();
        let file = read_text_file(&path).unwrap();
        assert_eq!(file.eol, Eol::CrLf);
        assert_eq!(file.text, "a\nb\n");
        write_text_file(&path, &file.text, file.encoding, file.eol, file.had_bom).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"a\r\nb\r\n");
    }

    #[test]
    fn preserves_crcrlf_literal_carriage_return() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crlf.txt");
        let original = b"a\r\r\nb\r\n";
        std::fs::write(&path, original).unwrap();
        let file = read_text_file(&path).unwrap();
        assert_eq!(file.eol, Eol::CrLf);
        assert_eq!(file.text, "a\r\nb\n");
        write_text_file(&path, &file.text, file.encoding, file.eol, file.had_bom).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn rejects_binary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        std::fs::write(&path, b"abc\0def").unwrap();
        assert!(matches!(read_text_file(&path), Err(FsError::Binary { .. })));
    }

    #[test]
    fn rename_never_overwrites_an_existing_entry() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("a.txt");
        let existing = dir.path().join("b.txt");
        std::fs::write(&source, b"a").unwrap();
        std::fs::write(&existing, b"b").unwrap();

        let error = rename_no_overwrite(&source, &existing).unwrap_err();
        assert!(matches!(error, RenameError::TargetExists { is_dir: false }));
        assert_eq!(std::fs::read(&source).unwrap(), b"a");
        assert_eq!(std::fs::read(&existing).unwrap(), b"b");

        let target_dir = dir.path().join("target-dir");
        std::fs::create_dir(&target_dir).unwrap();
        let error = rename_no_overwrite(&source, &target_dir).unwrap_err();
        assert!(matches!(error, RenameError::TargetExists { is_dir: true }));
        assert_eq!(std::fs::read(&source).unwrap(), b"a");

        let renamed = dir.path().join("renamed.txt");
        rename_no_overwrite(&source, &renamed).unwrap();
        assert!(!source.exists());
        assert_eq!(std::fs::read(&renamed).unwrap(), b"a");
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_replaces_leaf_symlink_without_touching_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("secret.txt");
        let link = dir.path().join("link.txt");
        std::fs::write(&target, b"original").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        write_atomic(&link, b"replaced").unwrap();
        assert!(!std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&link).unwrap(), b"replaced");
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[test]
    fn write_text_file_preserving_link_follows_symlink_and_rejects_loops() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dotfile.txt");
        let link = dir.path().join("link.txt");
        std::fs::write(&target, "old\n").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        write_text_file_preserving_link(&link, "new\n", None, Eol::Lf, false).unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new\n");

        let loop_a = dir.path().join("loop_a");
        let loop_b = dir.path().join("loop_b");
        std::os::unix::fs::symlink(&loop_b, &loop_a).unwrap();
        std::os::unix::fs::symlink(&loop_a, &loop_b).unwrap();
        assert!(write_text_file_preserving_link(&loop_a, "x", None, Eol::Lf, false).is_err());
    }
}

#[cfg(test)]
mod encoding_tests {
    use super::*;

    fn utf16le_with_bom(text: &str) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn reads_and_preserves_utf16le_bom() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("utf16.txt");
        std::fs::write(&path, utf16le_with_bom("hello\r\nworld\r\n")).unwrap();
        let file = read_text_file(&path).unwrap();
        assert_eq!(file.text, "hello\nworld\n");
        assert_eq!(file.encoding.map(|enc| enc.name()), Some("UTF-16LE"));
        assert!(file.had_bom);
        assert!(!file.lossy);

        write_text_file(&path, &file.text, file.encoding, file.eol, file.had_bom).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes, utf16le_with_bom("hello\r\nworld\r\n"));
    }

    #[test]
    fn refuses_unmappable_characters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.txt");
        let error = write_text_file(
            &path,
            "ok 😀",
            Some(encoding_rs::WINDOWS_1252),
            Eol::Lf,
            false,
        )
        .unwrap_err();
        assert!(matches!(error, FsError::Unmappable { .. }), "{error}");
        assert!(!path.exists());
    }
}
