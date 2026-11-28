//! Optional end-to-end check against a real language server:
//! `cargo test -p lazecode-core --test lsp_e2e -- --ignored --nocapture`
//! (needs `rust-analyzer`; not part of CI).

use lazecode_core::lsp;
use lazecode_core::{LspManager, ServerKey};
use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

#[cfg(unix)]
static PATH_LOCK: Mutex<()> = Mutex::new(());

#[cfg(unix)]
struct PathGuard {
    previous: Option<OsString>,
    _lock: MutexGuard<'static, ()>,
}

#[cfg(unix)]
impl PathGuard {
    fn set(dir: &std::path::Path) -> Self {
        let lock = PATH_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var_os("PATH");
        std::env::set_var("PATH", dir);
        Self {
            previous,
            _lock: lock,
        }
    }
}

#[cfg(unix)]
impl Drop for PathGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var("PATH", value),
            None => std::env::remove_var("PATH"),
        }
    }
}

#[cfg(unix)]
#[test]
fn stdout_closed_while_server_alive_fails_requests_and_records_backoff() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Closes stdout immediately but stays alive: the reader sees EOF while
    // the process exists, so this must not leave the key permanently Ready.
    let script = bin.join("pyright-langserver");
    std::fs::write(&script, "#!/bin/sh\nexec 1>&-\nsleep 30\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _path_guard = PathGuard::set(&bin);

    let key = ServerKey::new(dir.path(), "python");
    let file = dir.path().join("sample.py");
    std::fs::write(&file, "print(1)\n").unwrap();
    let mut manager = LspManager::new(true, None);
    let signature = 123;
    assert!(manager.note_reconcile_signature(signature));
    assert!(manager.ensure_server(&key), "mock python server must start");
    manager.note_document(
        key.clone(),
        file.clone(),
        "python",
        1,
        "print(1)".to_string(),
    );

    let mut stopped = false;
    for _ in 0..200 {
        manager.poll();
        if manager.server_count() == 0 {
            stopped = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(stopped, "a closed stdout must stop the still-alive server");
    assert!(
        manager
            .take_response(1)
            .is_some_and(|response| response.is_err()),
        "pending initialize must be failed when the reader dies"
    );
    assert!(
        manager.document_needs_text(&key, &file, 1),
        "its document must be reopened on the replacement server"
    );
    assert!(
        manager.note_reconcile_signature(signature),
        "the next frame must reconcile even with unchanged buffers"
    );
    assert!(
        !manager.ensure_server(&key),
        "the lost server must record backoff instead of respawning immediately"
    );
    manager.shutdown_all();
}


#[test]
#[ignore = "requires rust-analyzer and cargo on PATH"]
fn rust_analyzer_initializes_and_answers_hover() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(dir.path().join("src")).expect("src dir");
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"lsp_e2e\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .expect("manifest");
    let file = dir.path().join("src/lib.rs");
    let text = "pub fn answer() -> i32 { 42 }\npub fn use_it() {\n    let value = answer();\n    let _ = value;\n}\npub fn broken() {\n    let bad: i32 = \"text\";\n    let _ = bad;\n}\n";
    std::fs::write(&file, text).expect("write source");

    let key = ServerKey::new(dir.path(), "rust");
    let mut manager = LspManager::new(true, None);
    assert!(
        manager.ensure_server(&key),
        "rust-analyzer must start; install it or skip this ignored test"
    );

    for _ in 0..400 {
        manager.poll();
        if manager.server_ready(&key) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(manager.server_ready(&key), "initialize must complete");

    manager.note_document(key.clone(), file.clone(), "rust", 1, text.to_string());
    for _ in 0..20 {
        manager.poll();
        std::thread::sleep(Duration::from_millis(50));
    }

    // Cargo metadata/indexing can take a few seconds; retry hover until the
    // server returns a real payload (null means "not analyzed yet").
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut hover = None;
    while Instant::now() < deadline && hover.is_none() {
        let id = manager.hover(&file, 2, 17).expect("hover request");
        let mut response = None;
        for _ in 0..40 {
            manager.poll();
            if let Some(result) = manager.take_response(id) {
                response = Some(result);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Some(value) = response.and_then(Result::ok) {
            hover = lsp::parse_hover(&value);
        }
        if hover.is_none() {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    let hover = hover.expect("rust-analyzer should answer hover after indexing");
    assert!(!hover.text.is_empty());
    assert!(
        hover.text.contains("fn answer") || hover.text.contains("i32"),
        "expected a function/type signature in hover: {}",
        hover.text
    );

    // Diagnostics: the `i32 = "text"` line must produce an error. Some
    // servers publish on their own cadence after didOpen.
    let mut diagnostics = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        manager.poll();
        diagnostics = manager.diagnostics(&file).to_vec();
        if diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == lsp::DiagnosticSeverity::Error)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == lsp::DiagnosticSeverity::Error),
        "expected a type error diagnostic, got {diagnostics:?}"
    );

    // Document symbols exercise a second provider path.
    let id = manager.document_symbols(&file).expect("symbol request");
    let mut symbols = None;
    for _ in 0..100 {
        manager.poll();
        if let Some(result) = manager.take_response(id) {
            symbols = Some(result);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let symbols = symbols.expect("symbol response").expect("symbol result");
    let symbols = lsp::parse_document_symbols(&symbols);
    assert!(
        symbols.iter().any(|symbol| symbol.name == "answer"),
        "expected function symbols, got {symbols:?}"
    );

    manager.shutdown_all();
}
