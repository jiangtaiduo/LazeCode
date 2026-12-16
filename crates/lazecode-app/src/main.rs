mod clipboard;
mod jobs;

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use crossbeam_channel::{Receiver, Sender};
use egui_wgpu::winit::Painter;
use egui_wgpu::{RendererOptions, WgpuConfiguration};
use lazecode_core::{AppModel, Settings, TabKind, WorkspaceFile};
use lazecode_terminal::{probe_busy_many, BusyTarget, Notifier};
use lazecode_ui::UiRuntime;
use parking_lot::Mutex;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::platform::macos::{OptionAsAlt, WindowAttributesExtMacOS};
use winit::window::{Window, WindowId};

use block2::RcBlock;
#[cfg(target_os = "macos")]
use muda::accelerator::{Accelerator, Code, Modifiers as MenuModifiers, CMD_OR_CTRL};
#[cfg(target_os = "macos")]
use muda::{Menu, MenuItem, PredefinedMenuItem, Submenu};
#[cfg(target_os = "macos")]
use objc2::runtime::{AnyClass, AnyObject, Sel};
#[cfg(target_os = "macos")]
use objc2::{class, msg_send};
use objc2_app_kit::{NSEvent, NSEventMask};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSPoint, NSRect, NSString};
use std::ptr::NonNull;
#[cfg(target_os = "macos")]
use std::sync::OnceLock;

use jobs::JobQueue;

type GitFingerprint = Option<Vec<(std::path::PathBuf, u64, u64)>>;

/// Cheap fingerprint of the `.git` files that determine status: top-level
/// metadata files, `refs/`, and the sequencer dirs. `objects/`, `logs/` and
/// `hooks/` are excluded because they never change a status result.
/// `None` = missing `.git` or an unreadable linked-worktree pointer.
fn git_fingerprint(root: &std::path::Path) -> Option<Vec<(std::path::PathBuf, u64, u64)>> {
    const BUDGET: usize = 800;
    let dot_git = root.join(".git");
    let meta = std::fs::symlink_metadata(&dot_git).ok()?;
    let (git_dir, common_dir) = if meta.is_dir() {
        (dot_git.clone(), dot_git)
    } else if meta.is_file() {
        // Linked worktree: `.git` is `gitdir: /repo/.git/worktrees/<name>`.
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let raw = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("gitdir:").map(str::trim))?;
        let pointer = std::path::PathBuf::from(raw);
        let git_dir = if pointer.is_absolute() {
            pointer
        } else {
            root.join(pointer)
        };
        let git_dir = std::fs::canonicalize(git_dir).ok()?;
        // Status also depends on shared refs in the common git dir.
        let common_dir = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|text| {
                let path = std::path::PathBuf::from(text.trim());
                if path.is_absolute() {
                    path
                } else {
                    git_dir.join(path)
                }
            })
            .and_then(|path| std::fs::canonicalize(path).ok())
            .unwrap_or_else(|| git_dir.clone());
        (git_dir, common_dir)
    } else {
        return None;
    };
    let mut entries: Vec<(std::path::PathBuf, u64, u64)> = Vec::new();
    fn push_file(
        path: &std::path::Path,
        rel: &std::path::Path,
        entries: &mut Vec<(std::path::PathBuf, u64, u64)>,
    ) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.is_dir() {
            return;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        entries.push((rel.to_path_buf(), mtime, meta.len()));
    }
    fn walk_dir(
        dir: &std::path::Path,
        rel: &std::path::Path,
        entries: &mut Vec<(std::path::PathBuf, u64, u64)>,
        budget: &mut usize,
    ) {
        if *budget == 0 {
            return;
        }
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read_dir.flatten() {
            if *budget == 0 {
                return;
            }
            let child_rel = rel.join(entry.file_name());
            let child = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                walk_dir(&child, &child_rel, entries, budget);
            } else {
                *budget -= 1;
                push_file(&child, &child_rel, entries);
            }
        }
    }
    fn collect_dir(
        dir: &std::path::Path,
        prefix: &std::path::Path,
        entries: &mut Vec<(std::path::PathBuf, u64, u64)>,
        budget: &mut usize,
    ) {
        // Top-level files only; directories (objects/, logs/, hooks/, ...) are
        // walked below only when they carry state the status depends on.
        if let Ok(read_dir) = std::fs::read_dir(dir) {
            for entry in read_dir.flatten() {
                if *budget == 0 {
                    break;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    continue;
                }
                *budget -= 1;
                push_file(&entry.path(), &prefix.join(entry.file_name()), entries);
            }
        }
        for tracked in ["refs", "rebase-merge", "rebase-apply", "sequencer"] {
            walk_dir(&dir.join(tracked), &prefix.join(tracked), entries, budget);
        }
    }

    let mut budget = BUDGET;
    let linked = common_dir != git_dir;
    collect_dir(
        &git_dir,
        if linked {
            std::path::Path::new("worktree")
        } else {
            std::path::Path::new("")
        },
        &mut entries,
        &mut budget,
    );
    if linked {
        collect_dir(
            &common_dir,
            std::path::Path::new("common"),
            &mut entries,
            &mut budget,
        );
    }
    entries.sort();
    Some(entries)
}

fn install_repaint_callback(egui_ctx: &egui::Context, notifier: Arc<dyn Notifier>) {
    // Background workers (e.g. async image decoding) only call
    // `Context::request_repaint()`; forward immediate repaints to winit.
    egui_ctx.set_request_repaint_callback(move |info| {
        if info.delay.is_zero() {
            notifier.notify();
        }
    });
}

#[derive(Clone, Copy, Debug)]
pub enum AppEvent {
    Wake,
}

// Set while a winit callback runs on this thread.
thread_local! {
    static HANDLER_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Keeps winit callbacks from nesting.
///
/// AppKit can dispatch a runloop block (or an event) re-entrantly while a
/// modal panel spins its own nested runloop — `pick_open_paths` calls
/// `NSOpenPanel.runModal`, and `rfd`'s `save_file`/`pick_folder` do the same —
/// so winit hands us another frame while the previous one still holds
/// `&mut LazeApp`. That frame panics, the panic cannot unwind out of the
/// `extern "C"` entry point, and the process aborts inside the callback.
/// Nested dispatches are dropped instead: the modal owns the runloop until it
/// closes, and the outer frame resumes afterwards.
struct HandlerGuard;

impl HandlerGuard {
    fn acquire() -> Option<Self> {
        HANDLER_ACTIVE.with(|active| {
            if active.get() {
                None
            } else {
                active.set(true);
                Some(Self)
            }
        })
    }
}

impl Drop for HandlerGuard {
    fn drop(&mut self) {
        HANDLER_ACTIVE.with(|active| active.set(false));
    }
}

struct ProxyNotifier(Mutex<EventLoopProxy<AppEvent>>);

impl Notifier for ProxyNotifier {
    fn notify(&self) {
        let _ = self.0.lock().send_event(AppEvent::Wake);
    }
}

struct TerminalBusyRow {
    session_id: u64,
    busy: bool,
    outputting: bool,
    commands: Vec<String>,
    last_output_ms: Option<u64>,
}

#[derive(Clone)]
struct BusyProbeTarget {
    session_id: u64,
    target: BusyTarget,
    last_output_ms: Option<u64>,
    last_input_ms: Option<u64>,
    last_resize_ms: Option<u64>,
    was_outputting: bool,
}

struct Gfx {
    window: Arc<Window>,
    painter: Painter,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
}

#[cfg(target_os = "macos")]
type ZoomImp = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);

/// AppKit calls `zoom:` before the content view can reject it; discard it when
/// the double-click lands on a titlebar control.
#[cfg(target_os = "macos")]
static ORIGINAL_ZOOM: OnceLock<ZoomImp> = OnceLock::new();
#[cfg(target_os = "macos")]
static ZOOM_GUARD_INSTALLED: OnceLock<()> = OnceLock::new();
#[cfg(target_os = "macos")]
static TITLEBAR_CONTROLS: std::sync::Mutex<Vec<(f32, f32, f32, f32)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(target_os = "macos")]
unsafe extern "C-unwind" fn titlebar_zoom_guard(
    window: *mut AnyObject,
    command: Sel,
    sender: *mut AnyObject,
) {
    if suppress_control_zoom(window) {
        return;
    }
    if let Some(original) = ORIGINAL_ZOOM.get() {
        unsafe { original(window, command, sender) };
    }
}

#[cfg(target_os = "macos")]
unsafe fn suppress_control_zoom(window: *mut AnyObject) -> bool {
    if window.is_null() {
        return false;
    }
    let Some(app_class) = AnyClass::get(c"NSApplication") else {
        return false;
    };
    let app: *mut AnyObject = unsafe { msg_send![app_class, sharedApplication] };
    if app.is_null() {
        return false;
    }
    let event: *mut AnyObject = unsafe { msg_send![app, currentEvent] };
    if event.is_null() {
        return false;
    }
    let event_type: isize = unsafe { msg_send![event, type] };
    // 1/2/6 = leftMouseDown/leftMouseUp/leftMouseDragged. Native zoom is
    // driven by mouse gestures; menu/keyboard Zoom must keep working.
    if !matches!(event_type, 1 | 2 | 6) {
        return false;
    }
    let point: NSPoint = unsafe { msg_send![event, locationInWindow] };
    let frame: NSRect = unsafe { msg_send![window, frame] };
    // AppKit window coordinates have their origin at the bottom-left; the
    // egui titlebar rects are top-left based.
    let top_y = (frame.size.height - point.y) as f32;
    // Full-size content view with a custom titlebar: suppress AppKit's
    // whole-titlebar double-click zoom and let the egui titlebar handle it.
    if top_y <= lazecode_ui::app_ui::TITLEBAR_H * 2.0 {
        return true;
    }
    let x = point.x as f32;
    let controls = match TITLEBAR_CONTROLS.lock() {
        Ok(controls) => controls,
        Err(poisoned) => poisoned.into_inner(),
    };
    controls.iter().any(|(left, top, right, bottom)| {
        x >= *left && x <= *right && top_y >= *top && top_y <= *bottom
    })
}

#[cfg(target_os = "macos")]
fn install_titlebar_zoom_guard(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    if ZOOM_GUARD_INSTALLED.set(()).is_err() {
        return;
    }
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let ns_view = handle.ns_view.as_ptr() as *mut AnyObject;
    let ns_window: *mut AnyObject = unsafe { msg_send![ns_view, window] };
    if ns_window.is_null() {
        return;
    }
    let class: *const AnyClass = unsafe { msg_send![ns_window, class] };
    let Some(class) = (unsafe { class.as_ref() }) else {
        return;
    };
    let selector = Sel::register(c"zoom:");
    let Some(method) = class.instance_method(selector) else {
        return;
    };
    let original: ZoomImp = unsafe { std::mem::transmute(method.implementation()) };
    if ORIGINAL_ZOOM.set(original).is_err() {
        return;
    }
    let guard: objc2::runtime::Imp = unsafe {
        std::mem::transmute::<*const (), objc2::runtime::Imp>(titlebar_zoom_guard as *const ())
    };
    unsafe { method.set_implementation(guard) };
}

#[cfg(target_os = "macos")]
static DOUBLE_CLICK_MONITOR_INSTALLED: OnceLock<()> = OnceLock::new();

/// Native double-click action for the custom titlebar; AppKit's own gesture
/// never reaches a full-size content view.
#[cfg(target_os = "macos")]
unsafe fn perform_standard_titlebar_double_click(ns_window: *mut AnyObject) {
    let defaults: *mut AnyObject =
        unsafe { msg_send![class!(NSUserDefaults), standardUserDefaults] };
    let domain_name = NSString::from_str("NSGlobalDomain");
    let domain: *mut AnyObject =
        unsafe { msg_send![defaults, persistentDomainForName: &*domain_name] };
    let key = NSString::from_str("AppleActionOnDoubleClick");
    let mut action = "zoom";
    if !domain.is_null() {
        let value: *mut AnyObject = unsafe { msg_send![domain, objectForKey: &*key] };
        // objc2 panics on messaging nil; the key may simply be unset.
        let is_string: bool =
            !value.is_null() && unsafe { msg_send![value, isKindOfClass: class!(NSString)] };
        if is_string {
            let utf8: *const std::ffi::c_char = unsafe { msg_send![value, UTF8String] };
            if !utf8.is_null() {
                let text = unsafe { std::ffi::CStr::from_ptr(utf8) }
                    .to_string_lossy()
                    .to_ascii_lowercase();
                match text.as_str() {
                    "minimize" | "miniaturize" => action = "minimize",
                    "none" | "no action" => action = "none",
                    _ => {}
                }
            }
        }
    }
    if action == "zoom" && !domain.is_null() {
        let legacy_key = NSString::from_str("AppleMiniaturizeOnDoubleClick");
        let legacy: bool = unsafe { msg_send![defaults, boolForKey: &*legacy_key] };
        if legacy {
            action = "minimize";
        }
    }
    match action {
        "minimize" => {
            let _: () =
                unsafe { msg_send![ns_window, miniaturize: std::ptr::null_mut::<AnyObject>()] };
        }
        "none" => {}
        _ => {
            if let Some(original) = ORIGINAL_ZOOM.get() {
                unsafe { original(ns_window, Sel::register(c"zoom:"), std::ptr::null_mut()) };
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn titlebar_point_is_control(x: f32, y: f32) -> bool {
    let controls = match TITLEBAR_CONTROLS.lock() {
        Ok(controls) => controls,
        Err(poisoned) => poisoned.into_inner(),
    };
    controls
        .iter()
        .any(|(left, top, right, bottom)| x >= *left && x <= *right && y >= *top && y <= *bottom)
}

#[cfg(target_os = "macos")]
fn install_titlebar_double_click_monitor(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    if DOUBLE_CLICK_MONITOR_INSTALLED.set(()).is_err() {
        return;
    }
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let ns_view = handle.ns_view.as_ptr() as *mut AnyObject;
    let ns_window: *mut AnyObject = unsafe { msg_send![ns_view, window] };
    if ns_window.is_null() {
        return;
    }
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        let event_ref = unsafe { event.as_ref() };
        let event_ptr = event.as_ptr();
        let event_window: *mut AnyObject = unsafe { msg_send![event_ref, window] };
        if event_window.is_null() || event_window != ns_window {
            return event_ptr;
        }
        if event_ref.clickCount() != 2 {
            return event_ptr;
        }
        let point = event_ref.locationInWindow();
        let frame: NSRect = unsafe { msg_send![ns_window, frame] };
        let top_y = frame.size.height - point.y;
        if point.x < 78.0
            || top_y < 0.0
            || top_y > lazecode_ui::app_ui::TITLEBAR_H as f64
            || titlebar_point_is_control(point.x as f32, top_y as f32)
        {
            return event_ptr;
        }
        unsafe { perform_standard_titlebar_double_click(ns_window) };
        std::ptr::null_mut()
    });
    let mask = NSEventMask::LeftMouseDown;
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) };
    if monitor.is_some() {
        // AppKit retains the monitor and its block for the app lifetime.
        std::mem::forget(handler);
    }
}

/// Coalesces paint requests into one bounded frame budget; background and
/// occluded windows get fewer (or no) frames.
struct FramePacer {
    next: Instant,
    focused: bool,
    occluded: bool,
}

impl FramePacer {
    const ACTIVE_INTERVAL: Duration = Duration::from_micros(16_667);
    const BACKGROUND_INTERVAL: Duration = Duration::from_millis(100);

    fn new() -> Self {
        Self {
            next: Instant::now(),
            focused: true,
            occluded: false,
        }
    }

    fn interval(&self) -> Duration {
        if self.focused {
            Self::ACTIVE_INTERVAL
        } else {
            Self::BACKGROUND_INTERVAL
        }
    }

    fn due(&self, now: Instant) -> bool {
        !self.occluded && now >= self.next
    }

    fn note_frame(&mut self, now: Instant) {
        self.next = now + self.interval();
    }

    fn set_focused(&mut self, focused: bool, now: Instant) {
        self.focused = focused;
        // Re-evaluate immediately on focus gain so the first frame is not
        // delayed by a background-length interval.
        self.next = self.next.min(now);
    }

    fn set_occluded(&mut self, occluded: bool, now: Instant) {
        self.occluded = occluded;
        if !occluded {
            self.next = self.next.min(now);
        }
    }
}

const DROP_BATCH_DELAY: Duration = Duration::from_millis(50);

/// What a batch of dropped paths should do. Files and folders are intentionally
/// never mixed: a folder means "open project", a file means "single-file mode".
#[derive(Debug, PartialEq, Eq)]
enum DroppedPaths {
    Files(Vec<std::path::PathBuf>),
    Projects(Vec<std::path::PathBuf>),
    Mixed,
    Empty,
}

fn classify_dropped_paths(paths: Vec<std::path::PathBuf>) -> DroppedPaths {
    let mut files = Vec::new();
    let mut projects = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        if !seen.insert(path.clone()) {
            continue;
        }
        if path.is_dir() {
            projects.push(path);
        } else if path.is_file() {
            files.push(path);
        }
    }
    if !files.is_empty() && !projects.is_empty() {
        DroppedPaths::Mixed
    } else if !projects.is_empty() {
        DroppedPaths::Projects(projects)
    } else if !files.is_empty() {
        DroppedPaths::Files(files)
    } else {
        DroppedPaths::Empty
    }
}

/// Quit is blocked by queued jobs *and* by the separately threaded updater,
/// but only while it is installing (renaming the bundle). A check or download
/// can be abandoned safely.
fn quit_waits_for(jobs: &JobQueue, update_installing: impl Fn() -> bool) -> bool {
    jobs.has_pending_work() || update_installing()
}

/// Cmd+V belongs to a focused egui text field (find bar, dialogs, rename…)
/// even while the terminal dock is visible and focused.
fn attachment_paste_allowed(
    model: &AppModel,
    runtime: &UiRuntime,
    text_edit_focused: bool,
) -> bool {
    model.ui.terminal_visible
        && runtime.editor_focus.is_none()
        && !runtime.blocks_input(model)
        && !text_edit_focused
}

/// Remove and return the root viewport's queued commands. egui emits these
/// for the custom titlebar (StartDrag) and window actions (Close/Fullscreen);
/// they must be applied every frame or the controls appear dead.
fn take_root_viewport_commands(output: &mut egui::FullOutput) -> Vec<egui::ViewportCommand> {
    output
        .viewport_output
        .get_mut(&egui::ViewportId::ROOT)
        .map(|viewport| std::mem::take(&mut viewport.commands))
        .unwrap_or_default()
}

fn viewport_close_requested(info: &egui::ViewportInfo) -> bool {
    info.events
        .iter()
        .any(|event| matches!(event, egui::ViewportEvent::Close))
}

/// A fresh, per-window config directory under the current one. Keeping each
/// window's settings/workspace files apart stops last-writer-wins clobbering.
fn new_window_config_dir(
    source: &std::path::Path,
    stamp: std::time::SystemTime,
) -> std::path::PathBuf {
    let nanos = stamp
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    source
        .join("windows")
        .join(format!("{}-{nanos}", std::process::id()))
}

/// Seed a new window's isolated config with the current window's settings and
/// workspace snapshot. The files are copies; later writes do not propagate.
fn seed_window_config(
    settings: &Settings,
    workspace: &WorkspaceFile,
    dest: &std::path::Path,
) -> anyhow::Result<()> {
    settings.save_to_dir(dest)?;
    workspace.save_to_dir(dest)?;
    Ok(())
}

/// Spawn command for a new window pointed at its isolated config directory.
fn new_window_command(
    exe: &std::path::Path,
    config_dir: &std::path::Path,
) -> std::process::Command {
    let mut command = std::process::Command::new(exe);
    command.env("LAZECODE_CONFIG_DIR", config_dir);
    command
}

struct LazeApp {
    model: AppModel,
    runtime: UiRuntime,
    gfx: Option<Gfx>,
    jobs: JobQueue,
    /// Native drop events arrive one path at a time; collect them briefly so
    /// mixed file/folder batches can be rejected before anything opens.
    pending_drops: Vec<std::path::PathBuf>,
    drop_deadline: Option<Instant>,
    last_watch_poll: std::time::Instant,
    last_vcs_poll: std::time::Instant,
    last_full_vcs_poll: std::time::Instant,
    git_fingerprint: GitFingerprint,
    fingerprint_tx: Sender<(std::path::PathBuf, GitFingerprint)>,
    fingerprint_rx: Receiver<(std::path::PathBuf, GitFingerprint)>,
    fingerprint_in_flight: bool,
    last_busy_poll: std::time::Instant,
    early_busy_probe_at: Option<Instant>,
    busy_tx: Sender<Vec<TerminalBusyRow>>,
    busy_rx: Receiver<Vec<TerminalBusyRow>>,
    busy_in_flight: bool,
    started: std::time::Instant,
    modifiers: ModifiersState,
    last_workspace_save: std::time::Instant,
    last_autosave: std::time::Instant,
    repaint_at: Option<Instant>,
    pacer: FramePacer,
    wants_frame: bool,
    last_shift_press: Option<Instant>,
    pending_menu_events: Vec<egui::Event>,
    #[cfg(target_os = "macos")]
    menu: Option<Menu>,
    #[cfg(target_os = "macos")]
    menu_locale_zh: bool,
    /// Saved workspace loaded before the window existed; opened after the
    /// first frame so project/tree/Git scans cannot delay window creation.
    pending_restore: Option<(WorkspaceFile, bool)>,
    /// A `ViewportCommand::Close` arrived from egui (custom titlebar). The
    /// confirmation probe must run outside `render`'s mutable borrow.
    viewport_close_requested: bool,
    /// Set after the first successful paint; deferred workspace restore waits
    /// for it so startup always shows the window immediately.
    first_frame_painted: bool,
    /// Path from the command line, opened after the deferred restore so the
    /// first-run layout cannot discard it.
    pending_open: Option<std::path::PathBuf>,
}

impl LazeApp {
    fn new(model: AppModel, jobs: JobQueue) -> Self {
        let (busy_tx, busy_rx) = crossbeam_channel::bounded(64);
        let (fingerprint_tx, fingerprint_rx) = crossbeam_channel::bounded(8);
        let mut runtime = UiRuntime::default();
        // Close/quit probes notify this when they finish so the confirmation
        // dialog is not delayed until the next poll deadline.
        runtime.wake_notifier = model.notifier.clone();
        Self {
            model,
            runtime,
            gfx: None,
            jobs,
            pending_drops: Vec::new(),
            drop_deadline: None,
            last_watch_poll: std::time::Instant::now(),
            // The first VCS poll runs on the first idle turn; native file
            // watchers are best effort and can miss .git ref/index rewrites.
            last_vcs_poll: std::time::Instant::now()
                .checked_sub(Duration::from_secs(3))
                .unwrap_or_else(std::time::Instant::now),
            last_full_vcs_poll: std::time::Instant::now()
                .checked_sub(Duration::from_secs(31))
                .unwrap_or_else(std::time::Instant::now),
            git_fingerprint: None,
            fingerprint_tx,
            fingerprint_rx,
            fingerprint_in_flight: false,
            last_busy_poll: std::time::Instant::now()
                .checked_sub(Duration::from_secs(3))
                .unwrap_or_else(std::time::Instant::now),
            early_busy_probe_at: None,
            busy_tx,
            busy_rx,
            busy_in_flight: false,
            started: std::time::Instant::now(),
            modifiers: ModifiersState::empty(),
            last_workspace_save: std::time::Instant::now(),
            last_autosave: std::time::Instant::now(),
            repaint_at: None,
            pacer: FramePacer::new(),
            wants_frame: false,
            last_shift_press: None,
            pending_menu_events: Vec::new(),
            #[cfg(target_os = "macos")]
            menu: None,
            #[cfg(target_os = "macos")]
            menu_locale_zh: false,
            pending_restore: None,
            viewport_close_requested: false,
            first_frame_painted: false,
            pending_open: None,
        }
    }

    fn init(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<()> {
        if self.gfx.is_some() {
            return Ok(());
        }
        let attributes = Window::default_attributes()
            .with_title("LazeCode")
            .with_inner_size(winit::dpi::LogicalSize::new(1440.0, 920.0))
            .with_min_inner_size(winit::dpi::LogicalSize::new(980.0, 620.0))
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
            .with_transparent(false)
            .with_option_as_alt(OptionAsAlt::OnlyLeft);
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .context("create window")?,
        );
        window.set_visible(true);
        #[cfg(target_os = "macos")]
        install_titlebar_zoom_guard(window.as_ref());
        #[cfg(target_os = "macos")]
        install_titlebar_double_click_monitor(window.as_ref());

        let egui_ctx = egui::Context::default();
        #[cfg(target_os = "macos")]
        {
            // egui defaults to 300 ms, but macOS often reports a slower
            // system double-click interval (500 ms by default here). Without
            // this, a double-click that AppKit accepts is split into two
            // single clicks by egui, so file rows never open.
            let system_delay = NSEvent::doubleClickInterval();
            lazecode_ui::set_max_double_click_delay(&egui_ctx, system_delay);
        }
        lazecode_ui::install_fonts(&egui_ctx, &self.model.settings);
        if let Some(notifier) = self.model.notifier.clone() {
            install_repaint_callback(&egui_ctx, notifier);
        }
        egui_ctx.style_mut_of(egui::Theme::Dark, |style| {
            style.animation_time = 0.08;
        });

        let mut painter = pollster::block_on(Painter::new(
            egui_ctx.clone(),
            WgpuConfiguration::default(),
            false,
            RendererOptions::default(),
        ));
        pollster::block_on(painter.set_window(egui::ViewportId::ROOT, Some(window.clone())))
            .context("initialise wgpu surface")?;
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );

        self.gfx = Some(Gfx {
            window,
            painter,
            egui_ctx,
            egui_state,
        });
        #[cfg(target_os = "macos")]
        {
            self.install_menu();
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn publish_titlebar_controls(&self) {
        let mut controls = match TITLEBAR_CONTROLS.lock() {
            Ok(controls) => controls,
            Err(poisoned) => poisoned.into_inner(),
        };
        controls.clear();
        controls.extend(
            self.runtime
                .titlebar_controls
                .iter()
                .map(|rect| (rect.min.x, rect.min.y, rect.max.x, rect.max.y)),
        );
    }

    #[cfg(target_os = "macos")]
    fn install_menu(&mut self) {
        let zh = self.model.settings.language.is_zh();
        if let Some(menu) = build_menu(zh) {
            menu.init_for_nsapp();
            self.menu = Some(menu);
            self.menu_locale_zh = zh;
        }
    }

    #[cfg(target_os = "macos")]
    fn poll_menu(&mut self, event_loop: &ActiveEventLoop) {
        if self.menu_locale_zh != self.model.settings.language.is_zh() {
            self.install_menu();
        }
        while let Ok(event) = muda::MenuEvent::receiver().try_recv() {
            let action = event.id().0.as_str();
            log::info!("menu action: {action}");
            let blocked = self.runtime.blocks_input(&self.model);
            if blocked && action == "close-tab" {
                self.runtime.close_overlay(&mut self.model);
            }
            // Native menu accelerators bypass egui's shortcut handler. While
            // a modal owns input, only global surfaces and Cmd+W (close the
            // modal) may run; never toggle the shell or close a hidden tab.
            let allowed = matches!(
                action,
                "settings"
                    | "about"
                    | "check-updates"
                    | "quit"
                    | "new-window"
                    | "palette"
                    | "find"
                    | "save"
                    | "save-all"
            );
            if !blocked || allowed {
                match action {
                    "about" => {
                        self.runtime.settings_open = true;
                        self.model.ui.settings_section = 3;
                        self.model.ui.command_palette_open = false;
                        self.runtime.search.open = false;
                    }
                    "check-updates" => {
                        self.runtime.update_open = true;
                        self.runtime.settings_open = false;
                        self.runtime.about_open = false;
                        self.model.ui.command_palette_open = false;
                        let version = self.model.version;
                        if self
                            .runtime
                            .update
                            .begin_check(&mut self.model.settings, version, false)
                        {
                            self.model.save_settings();
                        }
                    }
                    "settings" => {
                        self.runtime.settings_open = true;
                        self.runtime.about_open = false;
                        self.model.ui.command_palette_open = false;
                        self.runtime.search.open = false;
                    }
                    "quit" => self.request_quit(event_loop),
                    "open-project" => self.model.queue(lazecode_core::Command::OpenProjectDialog),
                    "new-window" => {
                        // Each window gets its own config directory seeded
                        // with this window's settings/workspace. Sharing the
                        // default files made the last window to quit win.
                        let spawned = std::env::current_exe().and_then(|exe| {
                            if self.pending_restore.is_none() {
                                self.model.save_workspace();
                            }
                            let workspace = WorkspaceFile::load();
                            let dest = new_window_config_dir(
                                &Settings::config_dir(),
                                std::time::SystemTime::now(),
                            );
                            seed_window_config(&self.model.settings, &workspace, &dest)
                                .map_err(|err| std::io::Error::other(err.to_string()))?;
                            new_window_command(&exe, &dest).spawn().map(|_| ())
                        });
                        if let Err(error) = spawned {
                            self.model.toast(
                                format!("Cannot open a new window: {error}"),
                                lazecode_core::ToastKind::Error,
                            );
                        }
                    }
                    "new-file" => {
                        if let Some(project) = self.model.active_project() {
                            self.runtime.dialog = lazecode_ui::runtime::DialogState::NewFile {
                                dir: project.root.clone(),
                                value: String::new(),
                                error: None,
                            };
                        }
                    }
                    "clone-repo" => {
                        self.runtime.dialog = lazecode_ui::runtime::DialogState::CloneRepo {
                            url: String::new(),
                            dest: String::new(),
                            error: None,
                        };
                    }
                    "close-project" => {
                        if let Some(active) = self.model.active_project {
                            self.model
                                .queue(lazecode_core::Command::CloseProject(active));
                        }
                    }
                    "new-console" => self.model.queue(lazecode_core::Command::NewTerminal),
                    "undo" => {
                        if self.runtime.terminal_focus.is_some() {
                            // Terminal focus owns input; Cmd+Z must not undo a background file tab.
                        } else if self
                            .gfx
                            .as_ref()
                            .is_some_and(|gfx| gfx.egui_ctx.text_edit_focused())
                        {
                            self.pending_menu_events.push(egui::Event::Key {
                                key: egui::Key::Z,
                                physical_key: Some(egui::Key::Z),
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers {
                                    command: true,
                                    mac_cmd: true,
                                    ..Default::default()
                                },
                            });
                        } else if !self.runtime.blocks_input(&self.model) {
                            let mut handled_editor = false;
                            if let Some(focused_id) = self.runtime.editor_focus {
                                if let Some(project) = self.model.active_project_mut() {
                                    if project.active_tab == Some(focused_id) {
                                        if let Some(tab) = project.tab_mut_by_id(focused_id) {
                                            if let lazecode_core::TabKind::File(file_tab) =
                                                &mut tab.kind
                                            {
                                                file_tab.doc.undo();
                                                handled_editor = true;
                                            }
                                        }
                                    }
                                }
                            }
                            if !handled_editor {
                                self.runtime
                                    .request_workspace_undo_dialog(&self.model, false);
                            }
                        }
                    }
                    "redo" => {
                        if self.runtime.terminal_focus.is_some() {
                            // Terminal focus owns input; Cmd+Shift+Z must not redo a background file tab.
                        } else if self
                            .gfx
                            .as_ref()
                            .is_some_and(|gfx| gfx.egui_ctx.text_edit_focused())
                        {
                            self.pending_menu_events.push(egui::Event::Key {
                                key: egui::Key::Z,
                                physical_key: Some(egui::Key::Z),
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers {
                                    command: true,
                                    mac_cmd: true,
                                    shift: true,
                                    ..Default::default()
                                },
                            });
                        } else if !self.runtime.blocks_input(&self.model) {
                            let mut handled_editor = false;
                            if let Some(focused_id) = self.runtime.editor_focus {
                                if let Some(project) = self.model.active_project_mut() {
                                    if project.active_tab == Some(focused_id) {
                                        if let Some(tab) = project.tab_mut_by_id(focused_id) {
                                            if let lazecode_core::TabKind::File(file_tab) =
                                                &mut tab.kind
                                            {
                                                file_tab.doc.redo();
                                                handled_editor = true;
                                            }
                                        }
                                    }
                                }
                            }
                            if !handled_editor {
                                self.runtime
                                    .request_workspace_undo_dialog(&self.model, true);
                            }
                        }
                    }
                    "save-all" => self.model.queue(lazecode_core::Command::SaveAll),
                    "goto-line" => {
                        if !self.runtime.blocks_input(&self.model)
                            && self.model.active_project().is_some()
                        {
                            self.runtime.dialog = lazecode_ui::runtime::DialogState::GoToLine {
                                value: String::new(),
                                error: None,
                            };
                        }
                    }
                    "git-commit" => {
                        self.model.ui.sidebar_visible = true;
                        self.model.ui.sidebar_view = lazecode_core::SidebarView::Git;
                    }
                    "git-push" => {
                        if let Some(project) = self.model.active_project() {
                            let remote = project
                                .remotes
                                .first()
                                .map(|r| r.name.clone())
                                .unwrap_or_else(|| "origin".into());
                            self.runtime.dialog = lazecode_ui::overlays::push_dialog_state(
                                project,
                                remote,
                                project.branch(),
                            );
                        }
                    }
                    "git-pull" => {
                        self.runtime.dialog = lazecode_ui::runtime::DialogState::Pull {
                            mode: lazecode_git::PullMode::Merge,
                            status: None,
                        };
                    }
                    "git-fetch" => {
                        self.model.queue(lazecode_core::Command::FetchAll);
                    }
                    "git-remotes" => {
                        let remotes = self
                            .model
                            .active_project()
                            .map(|p| p.remotes.clone())
                            .unwrap_or_default();
                        self.runtime.dialog = lazecode_ui::runtime::DialogState::Remotes {
                            remotes,
                            new_name: String::new(),
                            new_url: String::new(),
                            editing: None,
                            error: None,
                        };
                    }
                    "git-stashes" => {
                        self.runtime.dialog = lazecode_ui::runtime::DialogState::StashManager {
                            stashes: Vec::new(),
                            selected: 0,
                            error: None,
                            loaded: false,
                        };
                    }
                    "git-shelves" => {
                        self.runtime.dialog = lazecode_ui::runtime::DialogState::ShelfManager {
                            shelves: Vec::new(),
                            selected: 0,
                            error: None,
                            loaded: false,
                        };
                    }
                    "git-tools" => {
                        self.runtime.dialog = lazecode_ui::runtime::DialogState::GitTools {
                            tab: lazecode_ui::runtime::GitToolsTab::Submodules,
                            submodules: Vec::new(),
                            lfs_status: None,
                            loaded: (false, false),
                        };
                    }
                    "git-refresh" => {
                        self.model.queue(lazecode_core::Command::ReloadGit);
                        self.model.queue(lazecode_core::Command::ReloadTree);
                    }
                    "save" => {
                        if let Some(project) = self.model.active_project() {
                            let command = match project.active_tab {
                                Some(id) => lazecode_core::Command::SaveTab(id),
                                None => lazecode_core::Command::SaveAll,
                            };
                            self.model.queue(command);
                        }
                    }
                    "close-tab" => {
                        if let Some(index) = self.model.active_project {
                            if let Some(id) = self.model.projects[index].active_tab {
                                if let Some(tab) = self.model.projects[index].tab_by_id(id) {
                                    if tab.is_dirty() {
                                        self.runtime.dialog =
                                            lazecode_ui::runtime::DialogState::CloseDirtyTab {
                                                tab_id: id,
                                                name: tab.title(),
                                            };
                                    } else {
                                        self.model.close_tab(index, id);
                                        self.runtime.editor_focus = None;
                                    }
                                }
                            }
                        }
                    }
                    "tool-backtick"
                    | "tool-backtick-shift"
                    | "tool-1"
                    | "tool-2"
                    | "tool-3"
                    | "tool-4" => {
                        // 录入态下组合键被原生菜单消费，egui 收不到：直接结束
                        // 录入，避免卡在等待。
                        if self.runtime.keybind_capture.take().is_some() {
                            continue;
                        }
                        // 按当前键位表把该组合键派发给拥有它的动作；设置页改键
                        // 后原生层无需重建菜单即可保持正确。
                        let binding = lazecode_ui::keybindings::Binding {
                            modifiers: egui::Modifiers {
                                command: true,
                                shift: action == "tool-backtick-shift",
                                ..Default::default()
                            },
                            key: match action {
                                "tool-1" => egui::Key::Num1,
                                "tool-2" => egui::Key::Num2,
                                "tool-3" => egui::Key::Num3,
                                "tool-4" => egui::Key::Num4,
                                _ => egui::Key::Backtick,
                            },
                        };
                        if let Some(tool) =
                            lazecode_ui::keybindings::action_for_binding(&self.model, binding)
                        {
                            let ctx = self.gfx.as_ref().map(|gfx| gfx.egui_ctx.clone());
                            lazecode_ui::keybindings::run_tool(
                                ctx.as_ref(),
                                &mut self.model,
                                &mut self.runtime,
                                tool,
                            );
                        }
                    }
                    "palette" => {
                        self.runtime.open_palette();
                        self.runtime.settings_open = false;
                        self.runtime.search.open = false;
                        self.model.ui.command_palette_open = true;
                    }
                    "find" => {
                        self.runtime.search.open = true;
                        self.runtime.search.focus_requested = true;
                        self.runtime.search.searched = false;
                        self.runtime.settings_open = false;
                        self.model.ui.command_palette_open = false;
                    }
                    _ => {}
                }
            }
            if let Some(gfx) = &self.gfx {
                gfx.window.request_redraw();
            }
        }
    }

    fn poll_jobs(&mut self) -> bool {
        let mut changed = false;
        while let Ok(completion) = self.jobs.rx.try_recv() {
            self.jobs
                .apply(&mut self.model, &mut self.runtime, completion);
            changed = true;
        }
        changed |= self.jobs.retry_deferred();
        changed |= self.jobs.apply_failures(&mut self.model, &mut self.runtime);
        self.jobs.ensure_selected_details(&mut self.model);
        changed
    }

    fn poll_watchers(&mut self) -> bool {
        if self.last_watch_poll.elapsed() < std::time::Duration::from_millis(600) {
            return false;
        }
        self.last_watch_poll = std::time::Instant::now();
        let mut changed: Vec<(
            std::path::PathBuf,
            Vec<std::path::PathBuf>,
            bool,
            bool,
            bool,
        )> = Vec::new();
        for project in &mut self.model.projects {
            // The main worktree watcher lives on the project itself; linked
            // worktrees carry their own.
            if let Some(watcher) = project.watcher.as_ref() {
                if let Some(batch) = watcher.poll() {
                    if batch.ignored_touched || batch.structure_changed {
                        lazecode_git::invalidate_ignored_cache(&project.root);
                    }
                    changed.push((
                        project.root.clone(),
                        batch.changed,
                        batch.git_changed,
                        batch.structure_changed,
                        batch.ignored_touched,
                    ));
                }
            }
            for worktree in project.worktrees.iter().skip(1) {
                if let Some(watcher) = worktree.watcher.as_ref() {
                    if let Some(batch) = watcher.poll() {
                        if batch.ignored_touched || batch.structure_changed {
                            lazecode_git::invalidate_ignored_cache(&worktree.path);
                        }
                        changed.push((
                            worktree.path.clone(),
                            batch.changed,
                            batch.git_changed,
                            batch.structure_changed,
                            batch.ignored_touched,
                        ));
                    }
                }
            }
        }
        let mut had_changes = !changed.is_empty();
        let mut warnings = Vec::new();
        let zh = self.model.settings.language.is_zh();
        for (root, paths, git_changed, structure_changed, _ignored_touched) in changed {
            // Find the worktree (its path) whose watcher fired.
            let Some((position, wt_index)) =
                self.model
                    .projects
                    .iter()
                    .enumerate()
                    .find_map(|(project_index, project)| {
                        let path_match = project.root == root;
                        if path_match {
                            return Some((
                                project_index,
                                project
                                    .worktrees
                                    .iter()
                                    .position(|worktree| worktree.is_main)?,
                            )); // index 0
                        }
                        project
                            .worktrees
                            .iter()
                            .position(|worktree| worktree.path == root)
                            .map(|worktree_index| (project_index, worktree_index))
                    })
            else {
                continue;
            };
            let had_paths = !paths.is_empty();
            if structure_changed {
                // Tree scans run as a background job; custom ignore patterns
                // must match the ones the tree was loaded with.
                let worktree_path = self.model.projects[position].worktrees[wt_index]
                    .path
                    .clone();
                self.jobs.refresh_tree(
                    worktree_path,
                    Arc::new(self.model.settings.ignored_patterns.clone()),
                );
            }
            let canonical_paths: std::collections::HashSet<std::path::PathBuf> = paths
                .into_iter()
                .map(|path| path.canonicalize().unwrap_or(path))
                .collect();
            let store = self.model.local_history_for(&root);
            let project = &mut self.model.projects[position];
            for tab in &mut project.tabs {
                let lazecode_core::TabKind::File(file) = &mut tab.kind else {
                    continue;
                };
                if !canonical_paths.contains(&file.doc.path) {
                    continue;
                }
                let is_saving = self.jobs.is_saving(&file.doc.path);
                if let Some(warning) =
                    reconcile_open_file(file, is_saving, &store, &mut self.jobs, zh)
                {
                    warnings.push(warning);
                }
            }
            if git_changed || had_paths {
                self.jobs.refresh_git(root, self.model.notifier.clone());
            }
        }
        // Watcher events are best effort (FSEvents can coalesce or miss an
        // atomic replace). A cheap metadata poll guarantees that an open file
        // edited by another tool is reloaded even when no event arrived.
        let mut reload_targets: Vec<(usize, usize)> = Vec::new();
        for (p_idx, project) in self.model.projects.iter().enumerate() {
            for (t_idx, tab) in project.tabs.iter().enumerate() {
                let lazecode_core::TabKind::File(file) = &tab.kind else {
                    continue;
                };
                if !file.disk_changed() {
                    continue;
                }
                had_changes = true;
                reload_targets.push((p_idx, t_idx));
            }
        }
        if !reload_targets.is_empty() {
            let mut stores: std::collections::HashMap<
                std::path::PathBuf,
                lazecode_core::LocalHistoryStore,
            > = std::collections::HashMap::new();
            for &(p_idx, t_idx) in &reload_targets {
                let worktree = &self.model.projects[p_idx].tabs[t_idx].worktree;
                if !stores.contains_key(worktree) {
                    stores.insert(worktree.clone(), self.model.local_history_for(worktree));
                }
            }
            for (p_idx, t_idx) in reload_targets {
                let tab = &mut self.model.projects[p_idx].tabs[t_idx];
                let Some(store) = stores.get(&tab.worktree) else {
                    continue;
                };
                let lazecode_core::TabKind::File(file) = &mut tab.kind else {
                    continue;
                };
                let is_saving = self.jobs.is_saving(&file.doc.path);
                if let Some(warning) =
                    reconcile_open_file(file, is_saving, store, &mut self.jobs, zh)
                {
                    warnings.push(warning);
                }
            }
        }
        for warning in warnings {
            self.model.toast(warning, lazecode_core::ToastKind::Warning);
        }
        had_changes
    }

    /// PyCharm-style VCS fallback: watchers are best effort, so poll the
    /// active checkout. A cheap `.git` fingerprint gates the expensive full
    /// `snapshot()`; a slow unconditional backstop covers missed cases.
    fn poll_vcs(&mut self) -> bool {
        let mut changed = false;
        while let Ok((root, fingerprint)) = self.fingerprint_rx.try_recv() {
            self.fingerprint_in_flight = false;
            self.wants_frame = true;
            if !self
                .model
                .projects
                .iter()
                .any(|project| project.worktrees.iter().any(|wt| wt.path == root))
            {
                continue;
            }
            let slow_due = self.last_full_vcs_poll.elapsed() >= Duration::from_secs(30);
            match fingerprint {
                // No cheap signature (linked worktree pointer): rely on the
                // unconditional backstop alone.
                None => {
                    if slow_due {
                        self.last_full_vcs_poll = Instant::now();
                        self.jobs.refresh_git(root, self.model.notifier.clone());
                        changed = true;
                    }
                }
                Some(signature) => {
                    let fingerprint_changed = self.git_fingerprint.as_ref() != Some(&signature);
                    self.git_fingerprint = Some(signature);
                    if fingerprint_changed || slow_due {
                        if slow_due {
                            self.last_full_vcs_poll = Instant::now();
                        }
                        self.jobs.refresh_git(root, self.model.notifier.clone());
                        changed = true;
                    }
                }
            }
        }
        if self.last_vcs_poll.elapsed() < Duration::from_secs(2) {
            return changed;
        }
        // Advance the schedule even when there is nothing to poll; otherwise
        // the next idle deadline stays in the past and turns WaitUntil into a
        // 1 ms wake loop.
        self.last_vcs_poll = Instant::now();
        let Some(project) = self.model.active_project() else {
            return changed;
        };
        if project.is_single_file {
            return changed;
        }
        let root = project.active_root().to_path_buf();
        if !self.fingerprint_in_flight {
            self.fingerprint_in_flight = true;
            let tx = self.fingerprint_tx.clone();
            match std::thread::Builder::new()
                .name("lazecode-git-fingerprint".into())
                .spawn(move || {
                    let fingerprint = git_fingerprint(&root);
                    let _ = tx.send((root, fingerprint));
                }) {
                Ok(_) => {}
                Err(err) => {
                    self.fingerprint_in_flight = false;
                    log::warn!("cannot start Git fingerprint probe: {err}");
                }
            }
        }
        changed
    }

    /// Queue dirty buffer saves when auto-save is due. Returns how many
    /// buffers were handed to the worker pool.
    fn autosave(&mut self) -> usize {
        if !self.model.settings.editor.auto_save
            || self.last_autosave.elapsed() < Duration::from_secs(2)
        {
            return 0;
        }
        self.last_autosave = Instant::now();
        // Snapshot buffers on the UI thread, but do the fsync/rename in the
        // bounded job pool so a slow disk cannot stall input or painting.
        let mut saves = Vec::new();
        for project in &self.model.projects {
            for tab in &project.tabs {
                let TabKind::File(file) = &tab.kind else {
                    continue;
                };
                let root = tab.worktree.clone();
                if !file.doc.dirty || file.doc.read_only || file.doc.lossy {
                    continue;
                }
                if self.jobs.saving_revision(&file.doc.path) == Some(file.doc.revision) {
                    continue;
                }
                // Auto-save must never overwrite a write made by another
                // tool, and never silently recreate a file that was deleted
                // or moved on disk: only an explicit save does that. The
                // worker also rejects the save when the recorded baseline no
                // longer matches the disk.
                if file.disk_state != lazecode_core::DiskState::Synced
                    || file.disk_changed()
                    || self.jobs.is_conflicted(&file.doc.path)
                {
                    continue;
                }
                saves.push((
                    root.clone(),
                    file.doc.path.clone(),
                    file.doc.text(),
                    file.doc.encoding,
                    file.doc.eol,
                    file.doc.had_bom,
                    file.doc.revision,
                    file.disk_stamp,
                ));
            }
        }
        let queued = saves.len();
        for (root, path, text, encoding, eol, bom, revision, stamp) in saves {
            let store = self.model.local_history_for(&root);
            self.jobs.queue_save_with_history(
                root,
                path,
                text,
                encoding,
                eol,
                bom,
                revision,
                stamp,
                Some(store),
            );
        }
        queued
    }

    /// Finder files and screenshot/image clipboards have no usable text
    /// event. Intercept Cmd+V before egui-winit consumes it when the terminal
    /// owns focus, then hand absolute paths to the PTY as a bracketed paste.
    fn try_terminal_attachment_paste(&mut self) -> bool {
        let text_edit_focused = self
            .gfx
            .as_ref()
            .is_some_and(|gfx| gfx.egui_ctx.text_edit_focused());
        if !attachment_paste_allowed(&self.model, &self.runtime, text_edit_focused) {
            return false;
        }
        let Some(pane_id) = self.runtime.terminal_focus else {
            return false;
        };
        let Some(project) = self.model.active_project() else {
            return false;
        };
        let Some(pane) = project.active_worktree().pane(pane_id) else {
            return false;
        };
        let paths = clipboard::file_paths();
        let Some(text) = clipboard::attachment_text(&paths) else {
            return false;
        };
        pane.session.send_text(&text);
        true
    }

    fn schedule_early_busy_probe(&mut self) {
        let target = Instant::now() + Duration::from_millis(160);
        self.early_busy_probe_at = Some(match self.early_busy_probe_at {
            Some(existing) => existing.min(target),
            None => target,
        });
    }

    fn poll_terminal_busy(&mut self) -> bool {
        let mut changed = false;
        while let Ok(rows) = self.busy_rx.try_recv() {
            self.busy_in_flight = false;
            let next: std::collections::HashMap<u64, lazecode_ui::runtime::TerminalBusyState> =
                rows.into_iter()
                    .map(|row| {
                        (
                            row.session_id,
                            lazecode_ui::runtime::TerminalBusyState {
                                busy: row.busy,
                                outputting: row.outputting,
                                commands: row.commands,
                                last_output_ms: row.last_output_ms,
                            },
                        )
                    })
                    .collect();
            let active_idx = self.model.active_project;
            for (proj_idx, project) in self.model.projects.iter().enumerate() {
                if active_idx == Some(proj_idx) {
                    continue;
                }
                for pane in project
                    .worktrees
                    .iter()
                    .flat_map(|worktree| worktree.terminals.iter())
                    .flat_map(|tab| tab.panes.iter())
                {
                    let Some(prev) = self.runtime.terminal_busy.get(&pane.id) else {
                        continue;
                    };
                    if prev.busy && next.get(&pane.id).is_none_or(|state| !state.busy) {
                        let was_substantive = prev.outputting || !prev.commands.is_empty();
                        self.runtime.note_background_terminal_exit(
                            &project.root,
                            pane.session.exit_code(),
                            was_substantive,
                        );
                    }
                }
            }
            if let Some(root) = active_idx
                .and_then(|idx| self.model.projects.get(idx))
                .map(|project| project.root.clone())
            {
                self.runtime.clear_project_attention(&root);
            }
            self.runtime.terminal_busy = next;
            changed = true;
        }
        changed
    }

    fn start_terminal_busy_poll(&mut self) {
        if self.busy_in_flight {
            return;
        }
        let now = Instant::now();
        let periodic_due = now.duration_since(self.last_busy_poll) >= Duration::from_secs(2);
        let early_due = self.early_busy_probe_at.is_some_and(|at| now >= at)
            && now.duration_since(self.last_busy_poll) >= Duration::from_millis(150);
        if !periodic_due && !early_due {
            return;
        }
        self.early_busy_probe_at = None;
        // The dots only exist on screen; an occluded window must not keep
        // walking the process table every two seconds.
        if self.pacer.occluded {
            // Advance the schedule here too, or the stale timestamp keeps
            // pulling the idle deadline into the past (1 ms wake loop).
            self.last_busy_poll = now;
            return;
        }
        self.last_busy_poll = now;

        let mut targets: Vec<BusyProbeTarget> = Vec::new();
        for project in &self.model.projects {
            for pane in project
                .worktrees
                .iter()
                .flat_map(|worktree| worktree.terminals.iter())
                .flat_map(|tab| tab.panes.iter())
            {
                let was_outputting = self
                    .runtime
                    .terminal_busy
                    .get(&pane.id)
                    .is_some_and(|state| state.outputting);
                targets.push(BusyProbeTarget {
                    session_id: pane.id,
                    target: pane.session.busy_target(),
                    last_output_ms: pane.session.last_output_ms(),
                    last_input_ms: pane.session.last_input_ms(),
                    last_resize_ms: pane.session.last_resize_ms(),
                    was_outputting,
                });
            }
        }
        if targets.is_empty() {
            self.runtime.terminal_busy.clear();
            return;
        }

        self.busy_in_flight = true;
        let tx = self.busy_tx.clone();
        let wake = self.model.notifier.clone();
        std::thread::spawn(move || {
            // One `ps` snapshot for all panes; the completion send must run
            // even on panic or the in-flight gate never clears.
            let rows = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let probes: Vec<BusyTarget> =
                    targets.iter().map(|target| target.target.clone()).collect();
                let infos = probe_busy_many(&probes);
                let rows: Vec<TerminalBusyRow> = targets
                    .into_iter()
                    .zip(infos)
                    .map(|(target, info)| TerminalBusyRow {
                        session_id: target.session_id,
                        busy: info.busy,
                        outputting: lazecode_ui::runtime::console_outputting(
                            info.busy,
                            target.last_output_ms,
                            target.last_input_ms,
                            target.last_resize_ms,
                            target.was_outputting,
                        ),
                        commands: info.commands,
                        last_output_ms: target.last_output_ms,
                    })
                    .collect();
                rows
            }))
            .unwrap_or_default();
            let _ = tx.send(rows);
            if let Some(notifier) = &wake {
                notifier.notify();
            }
        });
    }

    fn finish_drop_batch(&mut self, now: Instant) -> bool {
        if self.pending_drops.is_empty() {
            self.drop_deadline = None;
            return false;
        }
        if self.drop_deadline.is_some_and(|deadline| now < deadline) {
            return false;
        }
        self.drop_deadline = None;
        let paths = std::mem::take(&mut self.pending_drops);
        self.open_dropped_paths(paths);
        true
    }

    fn open_dropped_paths(&mut self, paths: Vec<std::path::PathBuf>) {
        let zh = self.model.settings.language.is_zh();
        match classify_dropped_paths(paths) {
            DroppedPaths::Mixed => {
                self.model.toast(
                    if zh {
                        "不能同时拖入文件和目录，请分次打开"
                    } else {
                        "Drop files and folders separately"
                    },
                    lazecode_core::ToastKind::Warning,
                );
            }
            DroppedPaths::Projects(projects) => {
                let settings = self.model.settings.clone();
                let notifier = self.model.notifier.clone();
                let mut opened = false;
                for project in projects {
                    let canonical = project.canonicalize().unwrap_or_else(|_| project.clone());
                    if let Some(index) =
                        self.model.projects.iter().position(|existing| {
                            existing.root == canonical && !existing.is_single_file
                        })
                    {
                        self.model.active_project = Some(index);
                        opened = true;
                        continue;
                    }
                    // The tree scan, Git snapshot and log walk run in the
                    // bounded job pool; only the finished project is applied.
                    self.jobs
                        .load_project(project, settings.clone(), notifier.clone());
                    opened = true;
                }
                if opened {
                    self.runtime.clear_terminal_cache();
                }
            }
            DroppedPaths::Files(files) => match self.model.open_files(files) {
                Ok(_) => self.runtime.clear_terminal_cache(),
                Err(err) => self.model.toast(err, lazecode_core::ToastKind::Error),
            },
            DroppedPaths::Empty => {
                self.model.toast(
                    if zh {
                        "只能打开文件或目录"
                    } else {
                        "Only files and folders can be opened"
                    },
                    lazecode_core::ToastKind::Warning,
                );
            }
        }
    }

    fn request_quit(&mut self, _event_loop: &ActiveEventLoop) {
        // The probe runs off-thread; `poll_quit_probe` resolves it, and exit
        // happens where `model.should_quit` is consumed.
        self.runtime.request_quit_probe(&self.model);
        if let Some(gfx) = &self.gfx {
            gfx.window.request_redraw();
        }
    }

    fn process_commands(&mut self) -> bool {
        let commands = self.model.drain_commands();
        let had_commands = !commands.is_empty();
        let probe_soon = commands.iter().any(|command| {
            matches!(
                command,
                lazecode_core::Command::NewTerminal
                    | lazecode_core::Command::NewTerminalCommand { .. }
            )
        });
        for command in commands {
            self.jobs
                .execute(&mut self.model, &mut self.runtime, command);
        }
        if probe_soon {
            self.schedule_early_busy_probe();
        }
        had_commands
    }

    fn render(&mut self) -> bool {
        let now = Instant::now();
        if !self.pacer.due(now) {
            return false;
        }
        self.pacer.note_frame(now);
        let Some(gfx) = self.gfx.as_mut() else {
            return false;
        };
        let window = gfx.window.clone();
        let mut raw_input = gfx.egui_state.take_egui_input(&window);
        // `take_egui_input` only refreshes the scale factor. The titlebar needs
        // the live fullscreen flag to drop the traffic-light inset, and the rest
        // of the UI reads focus/rects from the same viewport info.
        if let Some(info) = raw_input.viewports.get_mut(&egui::ViewportId::ROOT) {
            egui_winit::update_viewport_info(info, &gfx.egui_ctx, &window, false);
        }
        // Keep a mutable copy so viewport commands emitted by this frame can
        // be applied below (drag/close/fullscreen from the custom titlebar).
        let mut root_viewport_info = raw_input
            .viewports
            .get(&egui::ViewportId::ROOT)
            .cloned()
            .unwrap_or_default();
        if !self.pending_menu_events.is_empty() {
            raw_input.events.append(&mut self.pending_menu_events);
        }
        let ctx = gfx.egui_ctx.clone();
        if self.runtime.fonts_dirty {
            lazecode_ui::install_fonts(&ctx, &self.model.settings);
            self.runtime.fonts_dirty = false;
        }
        let mut output = ctx.run_ui(raw_input, |ui| {
            lazecode_ui::draw(ui, &mut self.model, &mut self.runtime);
        });
        // `filter_ime_enter` needs to know whether the frame that just ran had
        // an IME-enabled text surface: losing it ends the composition without
        // any event egui can observe.
        self.runtime.ime_focus_seen = output.platform_output.ime.is_some();
        // Route every root-viewport command through egui-winit. Without this
        // a custom-titlebar StartDrag (and Close/Fullscreen/…) is silently
        // dropped: only `repaint_delay` used to be read.
        let mut viewport_actions = Vec::new();
        let viewport_commands = take_root_viewport_commands(&mut output);
        egui_winit::process_viewport_commands(
            &ctx,
            &mut root_viewport_info,
            viewport_commands,
            &window,
            &mut viewport_actions,
        );
        for action in viewport_actions {
            match action {
                egui_winit::ActionRequested::Screenshot(callback) => {
                    // No offscreen capture pipeline; drop the callback rather
                    // than leaving it pending forever.
                    let _ = callback;
                }
                egui_winit::ActionRequested::PaintWhileHidden => {
                    self.wants_frame = true;
                }
                egui_winit::ActionRequested::Cut
                | egui_winit::ActionRequested::Copy
                | egui_winit::ActionRequested::Paste => {
                    log::debug!("viewport clipboard command is handled by egui-winit");
                }
            }
        }
        if viewport_close_requested(&root_viewport_info) {
            self.viewport_close_requested = true;
        }
        let repaint_delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.repaint_delay)
            .unwrap_or(std::time::Duration::MAX);
        self.repaint_at = if repaint_delay.is_zero() {
            Some(std::time::Instant::now())
        } else if repaint_delay >= std::time::Duration::from_secs(3600) {
            None
        } else {
            std::time::Instant::now().checked_add(repaint_delay)
        };
        gfx.egui_state
            .handle_platform_output(&window, output.platform_output.clone());
        if output.platform_output.cursor_icon == egui::CursorIcon::Text {
            window.set_cursor(winit::window::CursorIcon::Text);
        }
        let pixels = output.pixels_per_point;
        let primitives = ctx.tessellate(output.shapes, pixels);
        let mut textures = output.textures_delta;
        let active_theme = lazecode_ui::theme::Theme::for_settings(&self.model.settings);
        let shell_bg = active_theme.palette.shell_bg;
        let clear = [
            shell_bg.r() as f32 / 255.0,
            shell_bg.g() as f32 / 255.0,
            shell_bg.b() as f32 / 255.0,
            1.0,
        ];
        let title = self
            .model
            .active_project()
            .map(|project| {
                if project.is_single_file && project.tabs.is_empty() {
                    "LazeCode".to_string()
                } else {
                    format!("LazeCode — {}", project.name)
                }
            })
            .unwrap_or_else(|| "LazeCode".to_string());
        window.set_title(&title);
        gfx.painter.paint_and_update_textures(
            egui::ViewportId::ROOT,
            pixels,
            clear,
            &primitives,
            &mut textures,
            vec![],
            &window,
        );
        self.first_frame_painted = true;
        true
    }
    /// Open the saved workspace once the first frame is on screen. Returns
    /// true when it ran so the shell requests a repaint.
    fn apply_pending_restore(&mut self) -> bool {
        if !self.first_frame_painted {
            return false;
        }
        let Some((workspace, first_run)) = self.pending_restore.take() else {
            return false;
        };
        self.model.finish_restore(workspace, first_run);
        if let Some(path) = self.pending_open.take() {
            if let Err(err) = self.model.open_project(path) {
                self.model.toast(err, lazecode_core::ToastKind::Error);
            }
        }
        self.runtime.clear_terminal_cache();
        true
    }

    /// Compute the idle wake deadline, running auto-save when it is due.
    /// Keeping auto-save here (instead of only on a redraw) is what prevents
    /// an idle `auto_save = true` app from spinning on a stale 1 ms deadline.
    fn next_wake(&mut self, now: Instant, frame_pending: bool) -> Instant {
        self.autosave();
        let mut deadline = now + std::time::Duration::from_secs(1);
        if let Some(at) = self.repaint_at {
            deadline = deadline.min(at);
        }
        if frame_pending && !self.pacer.occluded {
            deadline = deadline.min(self.pacer.next);
        } else if frame_pending {
            // Do not turn an occluded window's pending frame into a zero-delay
            // wait loop: just poll its state at a low cadence until visible.
            deadline = deadline.max(now + std::time::Duration::from_millis(100));
        }
        deadline = deadline.min(self.last_watch_poll + std::time::Duration::from_millis(600));
        deadline = deadline.min(self.last_vcs_poll + std::time::Duration::from_secs(2));
        if !self.busy_in_flight {
            deadline = deadline.min(self.last_busy_poll + std::time::Duration::from_secs(2));
            if let Some(at) = self.early_busy_probe_at {
                deadline = deadline
                    .min(at.max(self.last_busy_poll + std::time::Duration::from_millis(150)));
            }
        }
        if let Some(at) = self.drop_deadline {
            deadline = deadline.min(at);
        }
        deadline = deadline.min(self.last_workspace_save + std::time::Duration::from_secs(30));
        if self.model.settings.editor.auto_save {
            deadline = deadline.min(self.last_autosave + std::time::Duration::from_secs(2));
        }
        // Every contributor above advances when its poll runs, so a past
        // deadline now means a deliberately idle poll. Keep the wake bounded
        // but never collapse it to an immediate 1 ms retry loop.
        if deadline <= now {
            log::debug!("idle deadline already passed; retrying shortly");
            deadline = now + std::time::Duration::from_millis(16);
        }
        deadline
    }
}

impl ApplicationHandler<AppEvent> for LazeApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Err(err) = self.init(event_loop) {
            log::error!("cannot initialise window: {err:#}");
            event_loop.exit();
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: AppEvent) {
        let Some(_guard) = HandlerGuard::acquire() else {
            return;
        };
        if let Some(gfx) = &self.gfx {
            if self.pacer.due(Instant::now()) {
                gfx.window.request_redraw();
            } else {
                self.wants_frame = true;
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(_guard) = HandlerGuard::acquire() else {
            return;
        };
        if self.gfx.is_none() {
            return;
        }
        if let WindowEvent::KeyboardInput { event, .. } = &event {
            let plain_command = self.modifiers.super_key()
                && !self.modifiers.control_key()
                && !self.modifiers.alt_key();
            let paste_key = event.logical_key == winit::keyboard::Key::Character("v".into())
                || event.physical_key == PhysicalKey::Code(KeyCode::KeyV);
            if event.state == ElementState::Pressed
                && !event.repeat
                && plain_command
                && paste_key
                && self.try_terminal_attachment_paste()
            {
                if let Some(gfx) = &self.gfx {
                    gfx.window.request_redraw();
                }
                return;
            }
        }
        let gfx = self.gfx.as_mut().expect("gfx checked above");
        let window = Arc::clone(&gfx.window);
        // egui-winit reports `repaint: true` for RedrawRequested. Feeding that
        // response back into request_redraw makes every rendered frame queue
        // another frame forever (a 60 fps busy loop even on the welcome
        // screen). The redraw branch below already owns frame pacing.
        let response = if matches!(&event, WindowEvent::RedrawRequested) {
            egui_winit::EventResponse::default()
        } else {
            gfx.egui_state.on_window_event(&gfx.window, &event)
        };
        if response.repaint {
            if self.pacer.due(Instant::now()) {
                gfx.window.request_redraw();
            } else {
                self.wants_frame = true;
            }
        }
        match event {
            WindowEvent::Focused(focused) => {
                let now = Instant::now();
                self.pacer.set_focused(focused, now);
                if focused || !self.pacer.occluded {
                    window.request_redraw();
                }
            }
            WindowEvent::Occluded(occluded) => {
                let now = Instant::now();
                self.pacer.set_occluded(occluded, now);
                if !occluded {
                    window.request_redraw();
                }
            }
            WindowEvent::CloseRequested => {
                self.request_quit(event_loop);
            }
            WindowEvent::Resized(size) => {
                if let (Some(width), Some(height)) =
                    (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                {
                    gfx.painter
                        .on_window_resized(egui::ViewportId::ROOT, width, height);
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                let size = gfx.window.inner_size();
                if let (Some(width), Some(height)) =
                    (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                {
                    gfx.painter
                        .on_window_resized(egui::ViewportId::ROOT, width, height);
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    if self.modifiers.super_key()
                        && event.logical_key == winit::keyboard::Key::Character("q".into())
                    {
                        self.request_quit(event_loop);
                    } else if event.logical_key
                        == winit::keyboard::Key::Named(winit::keyboard::NamedKey::Shift)
                        && !event.repeat
                        && !self.modifiers.super_key()
                        && !self.modifiers.control_key()
                        && !self.modifiers.alt_key()
                    {
                        let now = std::time::Instant::now();
                        if let Some(last) = self.last_shift_press {
                            if now.duration_since(last) < std::time::Duration::from_millis(450) {
                                self.runtime.open_palette();
                                self.model.ui.command_palette_open = true;
                                self.last_shift_press = None;
                                gfx.window.request_redraw();
                            } else {
                                self.last_shift_press = Some(now);
                            }
                        } else {
                            self.last_shift_press = Some(now);
                        }
                    } else if event.logical_key
                        != winit::keyboard::Key::Named(winit::keyboard::NamedKey::Shift)
                    {
                        self.last_shift_press = None;
                    }
                    if !event.repeat && self.runtime.terminal_focus.is_some() {
                        let enter_key = event.logical_key
                            == winit::keyboard::Key::Named(winit::keyboard::NamedKey::Enter)
                            || matches!(
                                event.physical_key,
                                PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter)
                            );
                        let ctrl_signal = self.modifiers.control_key()
                            && !self.modifiers.super_key()
                            && !self.modifiers.alt_key()
                            && matches!(
                                event.physical_key,
                                PhysicalKey::Code(KeyCode::KeyC | KeyCode::KeyD)
                            );
                        if enter_key || ctrl_signal {
                            self.schedule_early_busy_probe();
                        }
                    }
                }
            }
            WindowEvent::DroppedFile(path) => {
                self.pending_drops.push(path);
                self.drop_deadline
                    .get_or_insert_with(|| Instant::now() + DROP_BATCH_DELAY);
            }
            WindowEvent::RedrawRequested => {
                self.poll_jobs();
                self.poll_watchers();
                self.poll_vcs();
                let had_busy = self.poll_terminal_busy();
                self.start_terminal_busy_poll();
                if had_busy {
                    window.request_redraw();
                }
                self.model.tick();
                let _ = self.autosave();
                let rendered = self.render();
                #[cfg(target_os = "macos")]
                if rendered {
                    self.publish_titlebar_controls();
                }
                let had_commands = self.process_commands();
                self.poll_jobs();
                if self.viewport_close_requested {
                    self.viewport_close_requested = false;
                    self.request_quit(event_loop);
                }
                if self.model.should_quit {
                    // A cloned repository can be gigabytes; do not make window
                    // close wait for the whole network copy. The worker kills
                    // its git process group, then the normal quit guard applies.
                    lazecode_git::cancel_clone();
                    // The updater runs on its own thread, outside the job
                    // queue. Only the install/rename phase is unsafe to
                    // interrupt; checks and downloads can be abandoned.
                    if quit_waits_for(&self.jobs, || self.runtime.update.install_in_progress()) {
                        // Poll periodically instead of requesting an immediate
                        // redraw in a tight loop while waiting on long jobs.
                        self.repaint_at = Some(Instant::now() + Duration::from_millis(100));
                    } else {
                        if self.pending_restore.is_none() {
                            self.model.save_workspace();
                        }
                        self.model.save_settings();
                        self.model.shutdown_lsp();
                        event_loop.exit();
                    }
                }
                let now = Instant::now();
                let timer_due = self.repaint_at.is_some_and(|at| at <= now);
                if had_commands || timer_due {
                    if self.pacer.due(now) {
                        if timer_due {
                            self.repaint_at = None;
                        }
                        window.request_redraw();
                    } else {
                        self.wants_frame = true;
                    }
                }
            }
            _ => {}
        }
        if self.started.elapsed().as_millis() < 1500 {
            if let Some(gfx) = &self.gfx {
                gfx.window.request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(_guard) = HandlerGuard::acquire() else {
            return;
        };
        #[cfg(target_os = "macos")]
        self.poll_menu(event_loop);
        let had_restore = self.apply_pending_restore();
        let had_drops = self.finish_drop_batch(Instant::now());
        let had_jobs = self.poll_jobs();
        let had_watcher_changes = self.poll_watchers();
        let had_vcs_poll = self.poll_vcs();
        let had_busy = self.poll_terminal_busy();
        let had_close_probe = self.runtime.poll_pending_close_probe(&mut self.model);
        let had_quit_probe = self.runtime.poll_quit_probe(&mut self.model);
        self.start_terminal_busy_poll();
        // Never overwrite the saved workspace with the empty pre-restore
        // model; deferred restore runs on the first idle turn.
        if self.pending_restore.is_none()
            && self.last_workspace_save.elapsed() > std::time::Duration::from_secs(30)
        {
            self.last_workspace_save = std::time::Instant::now();
            self.model.save_workspace();
        }

        let now = std::time::Instant::now();
        let timer_due = self.repaint_at.is_some_and(|at| at <= now);
        let frame_pending = had_restore
            || self.wants_frame
            || had_drops
            || had_jobs
            || had_watcher_changes
            || had_vcs_poll
            || had_busy
            || had_close_probe
            || had_quit_probe
            || timer_due;
        let deadline = self.next_wake(now, frame_pending);
        event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
        if frame_pending && self.pacer.due(now) {
            self.wants_frame = false;
            self.repaint_at = None;
            if let Some(gfx) = &self.gfx {
                gfx.window.request_redraw();
            }
        } else if frame_pending {
            // The budget deadline above will wake us for the next frame.
            self.wants_frame = true;
        }
    }
}

/// Remove spool files of dead processes; each embeds its owner pid, and files
/// of live processes (other LazeCode windows) are kept.
fn cleanup_stale_cold_spools() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(rest) = name.strip_prefix("lazecode-cold-") else {
            continue;
        };
        let Some(pid_text) = rest.split('-').next() else {
            continue;
        };
        let Ok(pid) = pid_text.parse::<i32>() else {
            continue;
        };
        if process_alive(pid) {
            continue;
        }
        let _ = std::fs::remove_file(entry.path());
    }
}

/// Signal 0 probes existence without side effects.
fn process_alive(pid: i32) -> bool {
    // SAFETY: `kill` with signal 0 performs a permission/existence check only.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Append every panic to `~/Library/Logs/LazeCode/panic.log` before the
/// default hook prints it.
///
/// A panic raised inside a winit/AppKit callback cannot unwind out of the
/// `extern "C"` boundary: the process aborts, and a Finder-launched app has no
/// stderr left behind, so the crash report shows only `abort()` and stripped
/// frames. The log file is the record of what actually went wrong.
fn install_panic_log() {
    let path = panic_log_path();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(path) = &path {
            use std::io::Write as _;
            let payload = info.payload();
            let message = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("<non-string panic payload>");
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
                .unwrap_or_else(|| "<unknown>".into());
            let thread = std::thread::current();
            let name = thread.name().unwrap_or("<unnamed>");
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|spent| spent.as_secs())
                .unwrap_or(0);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(
                    file,
                    "[{secs}] LazeCode {} thread '{name}' panicked at {location}: {message}\n{}",
                    env!("CARGO_PKG_VERSION"),
                    std::backtrace::Backtrace::force_capture(),
                );
            }
        }
        previous(info);
    }));
}

fn panic_log_path() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir().map(|home| home.join("Library/Logs/LazeCode/panic.log"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        dirs::data_local_dir().map(|dir| dir.join("LazeCode/panic.log"))
    }
}

#[cfg(test)]
mod handler_guard_tests {
    use super::*;

    #[test]
    fn nested_dispatch_is_dropped_until_the_outer_handler_returns() {
        let outer = HandlerGuard::acquire().expect("first handler acquires the guard");
        assert!(
            HandlerGuard::acquire().is_none(),
            "a re-entrant dispatch must be dropped"
        );
        drop(outer);
        assert!(
            HandlerGuard::acquire().is_some(),
            "the guard must reset after the outer handler"
        );
    }

    #[test]
    fn repaint_callback_forwards_immediate_background_wakes_only() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountNotifier(Arc<AtomicUsize>);
        impl Notifier for CountNotifier {
            fn notify(&self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let wakes = Arc::new(AtomicUsize::new(0));
        let ctx = egui::Context::default();
        install_repaint_callback(&ctx, Arc::new(CountNotifier(wakes.clone())));

        ctx.request_repaint_after(Duration::from_millis(500));
        assert_eq!(wakes.load(Ordering::Relaxed), 0);

        let wake_ctx = ctx.clone();
        std::thread::spawn(move || wake_ctx.request_repaint())
            .join()
            .expect("join wake thread");
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
    }
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    install_panic_log();
    cleanup_stale_cold_spools();
    let event_loop = EventLoop::<AppEvent>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let notifier: Arc<dyn Notifier> = Arc::new(ProxyNotifier(Mutex::new(proxy.clone())));
    let (settings, warning) = Settings::load();
    // Load the layout/recent lists now, but defer opening saved projects
    // until after the first frame: tree/Git scans must not delay the window.
    let first_run = !WorkspaceFile::exists();
    let workspace = WorkspaceFile::load();
    let mut model = AppModel::new_deferred(settings, Some(notifier.clone()), &workspace);
    if let Some(warning) = warning {
        model.toast(warning, lazecode_core::ToastKind::Warning);
    }
    let jobs = JobQueue::new(notifier.clone());
    let mut app = LazeApp::new(model, jobs);
    app.pending_restore = Some((workspace, first_run));
    for arg in std::env::args().skip(1) {
        if !arg.starts_with('-') {
            let path = std::path::PathBuf::from(&arg);
            if path.exists() {
                app.pending_open = Some(path);
                break;
            }
        }
    }
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn pick<'a>(zh: bool, en: &'a str, cn: &'a str) -> &'a str {
    if zh {
        cn
    } else {
        en
    }
}

#[cfg(target_os = "macos")]
fn build_menu(zh: bool) -> Option<Menu> {
    let accel = |key: Code| Some(Accelerator::new(CMD_OR_CTRL, key));
    let accel_shift = |key: Code| Some(Accelerator::new(CMD_OR_CTRL | MenuModifiers::SHIFT, key));
    let menu = Menu::new();

    let app = Submenu::with_items(
        "LazeCode",
        true,
        &[
            &MenuItem::with_id(
                "about",
                pick(zh, "About LazeCode", "关于 LazeCode"),
                true,
                None,
            ),
            &MenuItem::with_id(
                "check-updates",
                pick(zh, "Check for Updates…", "检查更新…"),
                true,
                None,
            ),
            &MenuItem::with_id(
                "settings",
                pick(zh, "Settings…", "设置…"),
                true,
                accel(Code::Comma),
            ),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::services(Some(pick(zh, "Services", "服务"))),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(Some(pick(zh, "Hide LazeCode", "隐藏 LazeCode"))),
            &PredefinedMenuItem::hide_others(Some(pick(zh, "Hide Others", "隐藏其他"))),
            &PredefinedMenuItem::show_all(Some(pick(zh, "Show All", "显示全部"))),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id(
                "quit",
                pick(zh, "Quit LazeCode", "退出 LazeCode"),
                true,
                accel(Code::KeyQ),
            ),
        ],
    )
    .ok()?;
    menu.append(&app).ok()?;

    let file = Submenu::with_items(
        pick(zh, "File", "文件"),
        true,
        &[
            &MenuItem::with_id(
                "new-window",
                pick(zh, "New Window", "新建窗口"),
                true,
                accel_shift(Code::KeyN),
            ),
            &MenuItem::with_id(
                "open-project",
                pick(zh, "Open Project…", "打开项目…"),
                true,
                accel(Code::KeyO),
            ),
            &MenuItem::with_id(
                "new-file",
                pick(zh, "New File…", "新建文件…"),
                true,
                accel(Code::KeyN),
            ),
            &MenuItem::with_id(
                "clone-repo",
                pick(zh, "Clone Repository…", "克隆仓库…"),
                true,
                None,
            ),
            &MenuItem::with_id(
                "close-project",
                pick(zh, "Close Project", "关闭项目"),
                true,
                None,
            ),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id(
                "new-console",
                pick(zh, "New Console", "新建控制台"),
                true,
                accel_shift(Code::KeyT),
            ),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("save", pick(zh, "Save", "保存"), true, accel(Code::KeyS)),
            &MenuItem::with_id(
                "save-all",
                pick(zh, "Save All", "保存全部"),
                true,
                accel_shift(Code::KeyS),
            ),
            &MenuItem::with_id(
                "close-tab",
                pick(zh, "Close Tab", "关闭标签页"),
                true,
                accel(Code::KeyW),
            ),
        ],
    )
    .ok()?;
    menu.append(&file).ok()?;

    let edit = Submenu::with_items(
        pick(zh, "Edit", "编辑"),
        true,
        &[
            &MenuItem::with_id("undo", pick(zh, "Undo", "撤销"), true, accel(Code::KeyZ)),
            &MenuItem::with_id(
                "redo",
                pick(zh, "Redo", "重做"),
                true,
                accel_shift(Code::KeyZ),
            ),
            // Clipboard stays with egui-winit's Copy/Paste: predefined AppKit
            // items consume the key before the terminal/editor sees it.
        ],
    )
    .ok()?;
    menu.append(&edit).ok()?;

    let view = Submenu::with_items(
        pick(zh, "View", "视图"),
        true,
        &[
            // 顶栏工具的原生键等价：AppKit 在系统/egui 之前消费这些组合键
            // （⌘`/⌘~ 不进菜单就会被系统的窗口切换吃掉）。派发在 poll_menu
            // 里按当前键位表动态解析，设置页改键后依然正确。
            &MenuItem::with_id(
                "tool-backtick",
                pick(zh, "Files", "文件"),
                true,
                accel(Code::Backquote),
            ),
            &MenuItem::with_id(
                "tool-backtick-shift",
                pick(zh, "Files", "文件"),
                true,
                accel_shift(Code::Backquote),
            ),
            &MenuItem::with_id(
                "tool-1",
                pick(zh, "Changes", "变更清单"),
                true,
                accel(Code::Digit1),
            ),
            &MenuItem::with_id(
                "tool-2",
                pick(zh, "Git Log", "Git 日志"),
                true,
                accel(Code::Digit2),
            ),
            &MenuItem::with_id(
                "tool-3",
                pick(zh, "Terminal", "终端"),
                true,
                accel(Code::Digit3),
            ),
            &MenuItem::with_id(
                "tool-4",
                pick(zh, "Consoles", "控制台"),
                true,
                accel(Code::Digit4),
            ),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id(
                "settings",
                pick(zh, "Settings", "设置"),
                true,
                accel(Code::Comma),
            ),
        ],
    )
    .ok()?;
    menu.append(&view).ok()?;

    let navigate = Submenu::with_items(
        pick(zh, "Navigate", "导航"),
        true,
        &[
            &MenuItem::with_id(
                "palette",
                pick(zh, "Command Palette…", "命令面板…"),
                true,
                accel_shift(Code::KeyA),
            ),
            &MenuItem::with_id(
                "find",
                pick(zh, "Find in Files…", "在文件中查找…"),
                true,
                accel_shift(Code::KeyF),
            ),
            &MenuItem::with_id(
                "goto-line",
                pick(zh, "Go to Line…", "跳转到行…"),
                true,
                accel(Code::KeyL),
            ),
        ],
    )
    .ok()?;
    menu.append(&navigate).ok()?;

    let git = Submenu::with_items(
        "Git",
        true,
        &[
            &MenuItem::with_id(
                "git-commit",
                pick(zh, "Commit…", "提交…"),
                true,
                accel(Code::KeyK),
            ),
            &MenuItem::with_id(
                "git-push",
                pick(zh, "Push…", "推送…"),
                true,
                accel_shift(Code::KeyK),
            ),
            &MenuItem::with_id(
                "git-pull",
                pick(zh, "Pull…", "拉取…"),
                true,
                accel(Code::KeyT),
            ),
            &MenuItem::with_id("git-fetch", pick(zh, "Fetch", "获取远程更新"), true, None),
            &MenuItem::with_id(
                "git-remotes",
                pick(zh, "Manage Remotes…", "管理远程仓库…"),
                true,
                None,
            ),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("git-stashes", pick(zh, "Stashes…", "贮藏管理…"), true, None),
            &MenuItem::with_id("git-shelves", pick(zh, "Shelves…", "架藏管理…"), true, None),
            &MenuItem::with_id(
                "git-tools",
                pick(zh, "Git Tools (Submodules/LFS)…", "Git 工具 (子模块/LFS)…"),
                true,
                None,
            ),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id(
                "git-refresh",
                pick(zh, "Refresh", "刷新"),
                true,
                accel(Code::F5),
            ),
        ],
    )
    .ok()?;
    menu.append(&git).ok()?;
    let window = Submenu::with_items(
        pick(zh, "Window", "窗口"),
        true,
        &[
            &PredefinedMenuItem::minimize(Some(pick(zh, "Minimize", "最小化"))),
            &PredefinedMenuItem::zoom(Some(pick(zh, "Zoom", "缩放"))),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::fullscreen(Some(pick(zh, "Enter Full Screen", "进入全屏"))),
        ],
    )
    .ok()?;
    menu.append(&window).ok()?;
    Some(menu)
}

/// Reconcile one open file tab with the disk after a watcher event or a
/// metadata change. Returns at most one warning worth toasting.
///
/// Mature editors keep the buffer open when the file disappears (VS Code,
/// JetBrains, Zed): the tab shows a deleted state, the user is told once,
/// repeated polls stay silent, and an explicit save recreates the file.
/// A clean reload failure is likewise reported once per disk metadata
/// snapshot instead of on every 600 ms poll.
fn reconcile_open_file(
    file: &mut lazecode_core::FileTab,
    is_saving: bool,
    store: &lazecode_core::LocalHistoryStore,
    jobs: &mut JobQueue,
    zh: bool,
) -> Option<String> {
    use lazecode_core::{model::DiskStamp, DiskState};
    let path = file.doc.path.clone();
    let title = file.doc.title();
    let deleted_warning = |zh: bool| {
        if zh {
            format!("{title} 已在磁盘上被删除或移动；内容仍保留在标签页中，保存将重新创建该文件")
        } else {
            format!(
                "{title} was deleted or moved on disk; its contents stay in the tab and saving recreates it"
            )
        }
    };
    match DiskStamp::read(&path) {
        None => {
            // Our own atomic save briefly removes the target name between the
            // temp-file rename and the directory entry swap.
            if is_saving {
                return None;
            }
            if file.doc.dirty {
                // Deleted under a dirty buffer: keep the edits, hold auto-save
                // (so the file is not resurrected behind the user's back), and
                // let an explicit save recreate it.
                let first = !file.deleted_on_disk();
                file.note_disk_missing();
                jobs.mark_conflict(&path);
                return first.then(|| {
                    if zh {
                        format!("{title} 已在磁盘上被删除或移动；保存可重新创建该文件")
                    } else {
                        format!("{title} was deleted or moved on disk; save to recreate it")
                    }
                });
            }
            if file.deleted_on_disk() {
                return None;
            }
            file.note_disk_missing();
            Some(deleted_warning(zh))
        }
        Some(stamp) => {
            if file.doc.dirty {
                if is_saving {
                    return None;
                }
                if file.disk_state == DiskState::Synced && file.disk_stamp == Some(stamp) {
                    return None;
                }
                if file.disk_state == DiskState::Conflict(Some(stamp)) {
                    return None;
                }
                // Keep the load-time baseline so saving cannot overwrite the
                // external write, and warn only once per conflict.
                let first_report = !jobs.is_conflicted(&path);
                file.note_disk_conflict(Some(stamp));
                jobs.mark_conflict(&path);
                return first_report.then(|| {
                    if zh {
                        format!("{title} 已在磁盘上被修改；请保存或重新加载")
                    } else {
                        format!("{title} changed on disk; save or reload it")
                    }
                });
            }
            match reload_file_with_history(file, is_saving, store) {
                Ok(()) => {
                    file.stamp_disk();
                    jobs.clear_conflict(&path);
                    None
                }
                Err(err) => {
                    // Vanished between the metadata check and the read.
                    if !is_saving && DiskStamp::read(&path).is_none() {
                        let first = !file.deleted_on_disk();
                        file.note_disk_missing();
                        return first.then(|| deleted_warning(zh));
                    }
                    let first = file.disk_state != DiskState::Failed(Some(stamp));
                    file.note_disk_failure(Some(stamp));
                    first.then(|| {
                        if zh {
                            format!("无法重新加载 {title}：{err}")
                        } else {
                            format!("Cannot reload {title}: {err}")
                        }
                    })
                }
            }
        }
    }
}

fn reload_file_with_history(
    file: &mut lazecode_core::FileTab,
    is_saving: bool,
    store: &lazecode_core::LocalHistoryStore,
) -> Result<(), String> {
    let old_bytes = if !is_saving {
        Some(file.doc.text().into_bytes())
    } else {
        None
    };
    file.doc.reload().map_err(|err| err.to_string())?;
    if let Some(before) = old_bytes {
        let after = std::fs::read(&file.doc.path).ok();
        let rel = store.rel_path(&file.doc.path);
        let _ = store.record(
            lazecode_core::HistoryActionKind::ExternalReload,
            rel.clone(),
            vec![
                lazecode_core::local_history::PendingHistoryChange::for_bytes(
                    rel,
                    None,
                    Some(before),
                    after,
                ),
            ],
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestNotifier;
    impl Notifier for TestNotifier {
        fn notify(&self) {}
    }

    fn empty_model() -> AppModel {
        AppModel {
            settings: Settings::default(),
            projects: Vec::new(),
            active_project: None,
            ui: Default::default(),
            toasts: Vec::new(),
            recent: Vec::new(),
            recent_files: Vec::new(),
            commands: Vec::new(),
            notifier: None,
            lsp: lazecode_core::LspManager::new(false, None),
            should_quit: false,
            version: "test",
            favorite_branches: std::collections::HashSet::new(),
            git_cmd_log: Vec::new(),
        }
    }

    fn app_for_file(path: &std::path::Path) -> LazeApp {
        let mut model = empty_model();
        model.open_files(vec![path.to_path_buf()]).unwrap();
        LazeApp::new(model, JobQueue::new(Arc::new(TestNotifier)))
    }

    fn make_active_buffer_dirty(app: &mut LazeApp) -> std::path::PathBuf {
        let project = app.model.active_project_mut().expect("single-file project");
        let tab = project.tabs.first_mut().expect("file tab");
        let TabKind::File(file) = &mut tab.kind else {
            panic!("expected a file tab");
        };
        file.doc.select_all();
        file.doc.insert_text("autosaved\n");
        assert!(file.doc.dirty);
        file.doc.path.clone()
    }

    fn fake_dot_git(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "lazecode-fingerprint-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git/refs/heads")).unwrap();
        std::fs::create_dir_all(root.join(".git/objects/ab")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(root.join(".git/index"), "index").unwrap();
        std::fs::write(root.join(".git/refs/heads/main"), "aaa\n").unwrap();
        std::fs::write(root.join(".git/objects/ab/cd"), "blob").unwrap();
        root
    }

    #[test]
    fn fingerprint_tracks_refs_and_index_but_not_objects() {
        let root = fake_dot_git("track");
        let before = git_fingerprint(&root).expect("dir .git has a signature");
        assert_eq!(before.len(), 3, "HEAD + index + refs/heads/main");

        // A ref update is detected.
        std::fs::write(root.join(".git/refs/heads/main"), "bbb\n").unwrap();
        let after = git_fingerprint(&root).unwrap();
        assert_ne!(before, after);

        // Object-store churn is invisible to the signature.
        std::fs::write(root.join(".git/objects/ab/cd"), "blob2").unwrap();
        std::fs::write(root.join(".git/objects/ab/ef"), "blob3").unwrap();
        let objects_only = git_fingerprint(&root).unwrap();
        assert_eq!(after, objects_only);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fingerprint_follows_linked_worktree_pointer_and_common_refs() {
        let root = fake_dot_git("linked");
        let worktree_git = root.join(".git/worktrees/feature");
        std::fs::create_dir_all(&worktree_git).unwrap();
        std::fs::write(worktree_git.join("commondir"), "../..\n").unwrap();
        std::fs::write(worktree_git.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
        std::fs::write(worktree_git.join("index"), "index").unwrap();

        let linked = root.join("feature");
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", worktree_git.display()),
        )
        .unwrap();

        let before = git_fingerprint(&linked).expect("linked worktree has a signature");
        assert!(before.iter().any(|(rel, _, _)| rel == "worktree/HEAD"));
        assert!(before
            .iter()
            .any(|(rel, _, _)| rel == "common/refs/heads/main"));

        let fp = root.join(".git/refs/heads/main");
        std::fs::write(&fp, "bbb\n").unwrap();
        let after = git_fingerprint(&linked).unwrap();
        assert_ne!(
            before, after,
            "shared refs must invalidate the linked checkout"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Dropped folders are opened in the bounded job pool; wait for the
    /// background tree/Git/log work before asserting on the model.
    fn wait_for_dropped_project(app: &mut LazeApp, expected: &std::path::Path) {
        // A cold first scan can take well over 20s on a busy CI machine;
        // wait generously, but fail fast on a real load error and report why.
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut next_report = Instant::now();
        let mut idle_since: Option<Instant> = None;
        let diagnostics = |app: &LazeApp| {
            let projects: Vec<String> = app
                .model
                .projects
                .iter()
                .map(|project| {
                    format!(
                        "{} (single={}, worktrees={})",
                        project.root.display(),
                        project.is_single_file,
                        project.worktrees.len()
                    )
                })
                .collect();
            let toasts: Vec<String> = app
                .model
                .toasts
                .iter()
                .map(|toast| format!("{:?}: {}", toast.kind, toast.message))
                .collect();
            format!(
                "expected {}, active {:?}, projects [{}], toasts [{}], jobs in flight: {}",
                expected.display(),
                app.model.active_project,
                projects.join(", "),
                toasts.join(", "),
                app.jobs.has_pending_work()
            )
        };
        loop {
            app.poll_jobs();
            if app.model.active_project().is_some_and(|project| {
                !project.is_single_file && project.root.as_path() == expected
            }) {
                return;
            }
            let now = Instant::now();
            if let Some(err) = app.model.toasts.iter().find(|toast| {
                matches!(toast.kind, lazecode_core::ToastKind::Error)
                    && (toast.message.contains("Cannot open") || toast.message.contains("无法打开"))
            }) {
                panic!(
                    "dropped project failed to load: {} ({})",
                    err.message,
                    diagnostics(app)
                );
            }
            if app.jobs.has_pending_work() {
                idle_since = None;
            } else if now.duration_since(*idle_since.get_or_insert(now)) > Duration::from_secs(3) {
                panic!("no load job is in flight; {}", diagnostics(app));
            }
            if now >= deadline {
                panic!(
                    "timed out waiting for dropped project; {}",
                    diagnostics(app)
                );
            }
            if now >= next_report {
                eprintln!("waiting for dropped project: {}", diagnostics(app));
                next_report = now + Duration::from_secs(2);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    #[test]
    fn dropped_paths_open_files_and_projects_by_batch_type() {
        struct NoopNotifier;
        impl Notifier for NoopNotifier {
            fn notify(&self) {}
        }

        let root = std::env::temp_dir().join(format!("lazecode-drop-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("one")).unwrap();
        std::fs::create_dir_all(root.join("two")).unwrap();
        let file_a = root.join("a.txt");
        std::fs::write(&file_a, "a\n").unwrap();
        let file_b = root.join("b.txt");
        std::fs::write(&file_b, "b\n").unwrap();
        let project_one = root.join("one").canonicalize().unwrap();
        let project_two = root.join("two").canonicalize().unwrap();

        let model = AppModel {
            settings: Settings::default(),
            projects: Vec::new(),
            active_project: None,
            ui: Default::default(),
            toasts: Vec::new(),
            recent: Vec::new(),
            recent_files: Vec::new(),
            commands: Vec::new(),
            notifier: None,
            lsp: lazecode_core::LspManager::new(false, None),
            should_quit: false,
            version: "test",
            favorite_branches: std::collections::HashSet::new(),
            git_cmd_log: Vec::new(),
        };
        let mut app = LazeApp::new(model, JobQueue::new(Arc::new(NoopNotifier)));

        app.open_dropped_paths(vec![file_a.clone(), file_b.clone()]);
        let files = app.model.active_project().unwrap();
        assert!(files.is_single_file);
        assert_eq!(files.tabs.len(), 2);

        app.open_dropped_paths(vec![project_one.clone()]);
        wait_for_dropped_project(&mut app, &project_one);
        assert!(!app.model.active_project().unwrap().is_single_file);
        assert_eq!(app.model.active_project().unwrap().root, project_one);

        app.open_dropped_paths(vec![project_two.clone()]);
        wait_for_dropped_project(&mut app, &project_two);
        assert_eq!(app.model.active_project().unwrap().root, project_two);
        let project_count = app.model.projects.len();

        // Dropping an already-open project focuses it instead of duplicating.
        app.open_dropped_paths(vec![project_one.clone()]);
        assert_eq!(app.model.active_project().unwrap().root, project_one);
        assert_eq!(app.model.projects.len(), project_count);

        // Mixed batches are rejected before anything opens or switches.
        app.open_dropped_paths(vec![file_a, project_two]);
        assert_eq!(app.model.active_project().unwrap().root, project_one);
        assert_eq!(app.model.projects.len(), project_count);

        drop(app);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dropped_paths_classify_files_projects_and_mixed_batches() {
        let root =
            std::env::temp_dir().join(format!("lazecode-drop-classify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("project")).unwrap();
        let file = root.join("a.txt");
        std::fs::write(&file, "a\n").unwrap();
        let file_two = root.join("b.txt");
        std::fs::write(&file_two, "b\n").unwrap();
        let project = root.join("project");

        assert_eq!(
            classify_dropped_paths(vec![file.clone(), file.clone()]),
            DroppedPaths::Files(vec![file.clone()])
        );
        assert_eq!(
            classify_dropped_paths(vec![project.clone(), project.clone()]),
            DroppedPaths::Projects(vec![project.clone()])
        );
        assert_eq!(
            classify_dropped_paths(vec![file.clone(), project.clone()]),
            DroppedPaths::Mixed
        );
        assert_eq!(
            classify_dropped_paths(vec![root.join("missing")]),
            DroppedPaths::Empty
        );
        assert_eq!(
            classify_dropped_paths(vec![file_two.clone(), project.clone()]),
            DroppedPaths::Mixed
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fingerprint_none_for_bad_pointer_or_missing_git() {
        let root = fake_dot_git("pointer");
        std::fs::remove_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git"), "gitdir: /elsewhere/.git\n").unwrap();
        assert_eq!(git_fingerprint(&root), None);

        let plain =
            std::env::temp_dir().join(format!("lazecode-fingerprint-{}-plain", std::process::id()));
        let _ = std::fs::remove_dir_all(&plain);
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(git_fingerprint(&plain), None);
        let _ = std::fs::remove_dir_all(&plain);
    }

    #[test]
    fn quit_waits_for_jobs_and_the_separate_updater_thread() {
        struct NoopNotifier;
        impl Notifier for NoopNotifier {
            fn notify(&self) {}
        }
        let mut queue = JobQueue::new(Arc::new(NoopNotifier));
        assert!(
            !quit_waits_for(&queue, || false),
            "an idle app may quit normally"
        );
        assert!(
            quit_waits_for(&queue, || true),
            "a busy updater must hold the quit guard even with no job in flight"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quit.txt");
        std::fs::write(&path, "old\n").unwrap();
        let stamp = JobQueue::disk_stamp(&path);
        queue.queue_save(
            dir.path().to_path_buf(),
            path,
            "new\n".into(),
            None,
            lazecode_fs::Eol::Lf,
            false,
            1,
            stamp,
        );
        assert!(
            quit_waits_for(&queue, || false),
            "an in-flight save must still hold the quit guard"
        );
    }

    #[test]
    fn root_viewport_commands_are_drained_every_frame() {
        let mut output = egui::FullOutput::default();
        output.viewport_output.insert(
            egui::ViewportId::ROOT,
            egui::ViewportOutput {
                parent: egui::ViewportId::ROOT,
                class: egui::ViewportClass::Root,
                builder: Default::default(),
                viewport_ui_cb: None,
                commands: vec![
                    egui::ViewportCommand::StartDrag,
                    egui::ViewportCommand::Fullscreen(true),
                ],
                repaint_delay: Duration::MAX,
            },
        );
        let commands = take_root_viewport_commands(&mut output);
        assert_eq!(
            commands,
            vec![
                egui::ViewportCommand::StartDrag,
                egui::ViewportCommand::Fullscreen(true)
            ]
        );
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .is_empty(),
            "drained commands must not run twice on the next frame"
        );
        let mut empty = egui::FullOutput::default();
        assert!(take_root_viewport_commands(&mut empty).is_empty());
    }

    #[test]
    fn close_viewport_event_requests_quit() {
        let mut info = egui::ViewportInfo::default();
        assert!(!viewport_close_requested(&info));
        info.events.push(egui::ViewportEvent::Close);
        assert!(viewport_close_requested(&info));
    }

    #[test]
    fn auto_save_with_no_input_saves_and_wakes_later_than_one_ms() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "start\n").unwrap();
        let mut app = app_for_file(&path);
        app.model.settings.editor.auto_save = true;
        make_active_buffer_dirty(&mut app);
        // Post-first-idle-turn state: every other poll is scheduled in the
        // future; only the auto-save deadline is stale.
        let now = Instant::now();
        app.last_watch_poll = now;
        app.last_vcs_poll = now;
        app.last_busy_poll = now;
        app.last_workspace_save = now;
        app.last_autosave = now - Duration::from_secs(5);

        let deadline = app.next_wake(now, false);
        assert!(
            deadline > now + Duration::from_millis(500),
            "a due auto-save must advance its deadline, not schedule a 1 ms wake: {deadline:?}"
        );

        let wait_until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < wait_until {
            app.poll_jobs();
            if !app.jobs.has_pending_work()
                && std::fs::read_to_string(&path).unwrap() == "autosaved\n"
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "autosaved\n");
        let project = app.model.active_project().unwrap();
        let TabKind::File(file) = &project.tabs[0].kind else {
            panic!("expected a file tab");
        };
        assert!(
            !file.doc.dirty,
            "the completed save must clear the dirty flag"
        );
    }

    #[test]
    fn auto_save_skips_a_buffer_with_an_external_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "start\n").unwrap();
        let mut app = app_for_file(&path);
        app.model.settings.editor.auto_save = true;
        make_active_buffer_dirty(&mut app);
        // Another tool writes after the tab was loaded.
        std::fs::write(&path, "external\n").unwrap();
        app.last_autosave = Instant::now() - Duration::from_secs(5);

        assert_eq!(app.autosave(), 0, "conflicted buffers must not auto-save");
        assert!(!app.jobs.has_pending_work());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external\n");

        // An explicit save keeps the load-time baseline and is refused too.
        app.model.queue(lazecode_core::Command::SaveAll);
        app.process_commands();
        while app.jobs.has_pending_work() {
            app.poll_jobs();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "external\n",
            "a stale baseline must never overwrite the external write"
        );
        assert!(app
            .model
            .toasts
            .iter()
            .any(|toast| toast.message.contains("changed on disk")));
    }

    #[test]
    fn terminal_attachment_paste_yields_to_a_focused_text_editor() {
        let mut model = empty_model();
        model.ui.terminal_visible = true;
        let runtime = UiRuntime::default();
        assert!(attachment_paste_allowed(&model, &runtime, false));
        assert!(
            !attachment_paste_allowed(&model, &runtime, true),
            "Cmd+V belongs to the focused egui text field"
        );
    }

    #[test]
    fn isolated_window_config_is_seeded_and_kept_apart() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("config");
        let first = new_window_config_dir(&source, std::time::UNIX_EPOCH);
        let second = new_window_config_dir(&source, std::time::UNIX_EPOCH + Duration::from_secs(1));
        assert!(first.starts_with(source.join("windows")));
        assert_ne!(first, second, "each window gets a unique config dir");

        let settings = Settings {
            language: lazecode_core::Language::Chinese,
            update_endpoint: String::new(),
            ..Settings::default()
        };
        let workspace = WorkspaceFile {
            recent: vec![std::path::PathBuf::from("/tmp/lazecode-project")],
            ..Default::default()
        };
        seed_window_config(&settings, &workspace, &first).unwrap();
        assert!(!source.join("settings.toml").exists());
        assert!(first.join("workspace.toml").is_file());

        let (loaded, warning) = Settings::load_from_dir(&first);
        assert!(warning.is_none());
        assert_eq!(loaded.language, lazecode_core::Language::Chinese);
        assert!(
            loaded.update_endpoint.is_empty(),
            "an explicitly cleared endpoint must stay cleared in the new window"
        );

        let command = new_window_command(std::path::Path::new("/bin/true"), &first);
        let env = command
            .get_envs()
            .find(|(key, _)| *key == "LAZECODE_CONFIG_DIR")
            .and_then(|(_, value)| value)
            .map(|value| value.to_owned());
        assert_eq!(env.as_deref(), Some(first.as_os_str()));
    }

    #[test]
    fn deferred_restore_waits_for_an_explicit_finish() {
        let root = tempfile::tempdir().unwrap();
        let workspace = WorkspaceFile {
            projects: vec![root.path().to_path_buf()],
            ..Default::default()
        };
        let mut model = AppModel::new_deferred(Settings::default(), None, &workspace);
        assert!(
            model.projects.is_empty(),
            "constructing the shell must not scan saved projects"
        );
        model.finish_restore(workspace, false);
        assert_eq!(model.projects.len(), 1);
        assert_eq!(model.projects[0].root, root.path().canonicalize().unwrap());
    }

    fn poll_after_disk_change(app: &mut LazeApp) -> bool {
        app.last_watch_poll = Instant::now() - Duration::from_secs(1);
        app.poll_watchers()
    }

    #[test]
    fn deleted_open_file_warns_once_and_explicit_save_recreates_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "start\n").unwrap();
        let mut app = app_for_file(&path);
        let tab_id = app.model.active_project().unwrap().tabs[0].id;
        app.model.toasts.clear();
        std::fs::remove_file(&path).unwrap();

        assert!(poll_after_disk_change(&mut app));
        let deletion_toasts = |app: &LazeApp| {
            app.model
                .toasts
                .iter()
                .filter(|toast| toast.message.contains("deleted or moved on disk"))
                .count()
        };
        assert_eq!(deletion_toasts(&app), 1, "toasts: {:?}", app.model.toasts);
        assert!(
            !app.model
                .toasts
                .iter()
                .any(|toast| toast.message.contains("Cannot reload")),
            "a deleted file is a state, not a reload error: {:?}",
            app.model.toasts
        );
        {
            let lazecode_core::TabKind::File(file) =
                &app.model.active_project().unwrap().tabs[0].kind
            else {
                panic!("expected a file tab");
            };
            assert!(file.deleted_on_disk());
            assert_eq!(file.doc.text(), "start\n", "buffer contents stay intact");
            assert!(file.disk_stamp.is_none());
            assert!(!file.doc.dirty);
        }

        // Repeated 600ms polls must stay silent instead of toasting every time.
        for _ in 0..6 {
            assert!(!poll_after_disk_change(&mut app));
        }
        assert_eq!(deletion_toasts(&app), 1);
        assert_eq!(app.model.toasts.len(), 1);

        // Editing a deleted file is fine, but auto-save must not resurrect it
        // behind the user's back; an explicit save recreates the file.
        app.model.settings.editor.auto_save = true;
        app.last_autosave = Instant::now() - Duration::from_secs(5);
        {
            let lazecode_core::TabKind::File(file) =
                &mut app.model.active_project_mut().unwrap().tabs[0].kind
            else {
                panic!("expected a file tab");
            };
            file.doc.select_all();
            file.doc.insert_text("recreated\n");
            assert!(file.doc.dirty);
        }
        assert_eq!(app.autosave(), 0, "auto-save must skip deleted files");
        assert!(!path.exists());
        assert!(!poll_after_disk_change(&mut app));
        assert_eq!(deletion_toasts(&app), 1, "editing must not re-toast");

        app.model.queue(lazecode_core::Command::SaveTab(tab_id));
        app.process_commands();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.jobs.has_pending_work() && Instant::now() < deadline {
            app.poll_jobs();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.jobs.has_pending_work());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "recreated\n");
        let lazecode_core::TabKind::File(file) = &app.model.active_project().unwrap().tabs[0].kind
        else {
            panic!("expected a file tab");
        };
        assert!(!file.deleted_on_disk());
        assert!(!file.doc.dirty);
        assert!(file.disk_stamp.is_some());
    }

    #[test]
    fn recreated_deleted_file_reloads_without_extra_toasts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "old\n").unwrap();
        let mut app = app_for_file(&path);
        app.model.toasts.clear();
        std::fs::remove_file(&path).unwrap();
        assert!(poll_after_disk_change(&mut app));
        assert_eq!(app.model.toasts.len(), 1);
        for _ in 0..4 {
            assert!(!poll_after_disk_change(&mut app));
        }
        assert_eq!(app.model.toasts.len(), 1);

        // Moving/restoring the file brings the buffer back in sync silently.
        std::fs::write(&path, "restored\n").unwrap();
        assert!(poll_after_disk_change(&mut app));
        let lazecode_core::TabKind::File(file) = &app.model.active_project().unwrap().tabs[0].kind
        else {
            panic!("expected a file tab");
        };
        assert_eq!(file.doc.text(), "restored\n");
        assert!(!file.deleted_on_disk());
        assert_eq!(app.model.toasts.len(), 1, "recovery does not add a toast");
    }

    #[test]
    fn repeated_reload_failure_reports_once_until_disk_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "start\n").unwrap();
        let mut app = app_for_file(&path);
        // Same path, now a directory: metadata exists but reading it fails.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(poll_after_disk_change(&mut app));
        let failures = |app: &LazeApp| {
            app.model
                .toasts
                .iter()
                .filter(|toast| toast.message.contains("Cannot reload"))
                .count()
        };
        assert_eq!(failures(&app), 1);
        for _ in 0..5 {
            assert!(!poll_after_disk_change(&mut app));
        }
        assert_eq!(failures(&app), 1, "unchanged failure must not re-toast");

        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "back\n").unwrap();
        assert!(poll_after_disk_change(&mut app));
        let lazecode_core::TabKind::File(file) = &app.model.active_project().unwrap().tabs[0].kind
        else {
            panic!("expected a file tab");
        };
        assert_eq!(file.doc.text(), "back\n");
        assert!(!file.deleted_on_disk());
    }

    #[test]
    fn toast_dedupes_identical_live_messages() {
        let mut model = empty_model();
        model.toast("same", lazecode_core::ToastKind::Warning);
        model.toast("same", lazecode_core::ToastKind::Warning);
        assert_eq!(model.toasts.len(), 1);
        model.toast("same", lazecode_core::ToastKind::Error);
        assert_eq!(model.toasts.len(), 2, "different kinds stay distinct");
    }

    #[test]
    fn reload_file_with_history_records_external_reload_unless_saving() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("ext.txt");
        std::fs::write(&file_path, "before_ext\n").unwrap();
        let mut doc = lazecode_text::Document::open(&file_path, 4, true).unwrap();
        doc.path = file_path.clone();
        let mut file_tab = lazecode_core::FileTab {
            doc,
            external: false,
            title_override: None,
            md_mode: lazecode_core::MarkdownViewMode::default(),
            annotate: false,
            blame: None,
            disk_stamp: None,
            disk_state: lazecode_core::DiskState::Synced,
        };
        let hist_base = tempfile::tempdir().unwrap();
        let store =
            lazecode_core::LocalHistoryStore::open_at(hist_base.path().to_path_buf(), dir.path());

        std::fs::write(&file_path, "after_ext\n").unwrap();
        reload_file_with_history(&mut file_tab, false, &store).unwrap();
        assert_eq!(file_tab.doc.text(), "after_ext\n");
        let entries = store.list_entries_for_path("ext.txt", false);
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].0.kind,
            lazecode_core::HistoryActionKind::ExternalReload
        );

        std::fs::write(&file_path, "from_our_save\n").unwrap();
        reload_file_with_history(&mut file_tab, true, &store).unwrap();
        assert_eq!(file_tab.doc.text(), "from_our_save\n");
        assert_eq!(store.list_entries_for_path("ext.txt", false).len(), 1);
    }

    #[test]
    fn clean_conflict_tab_reconciles_to_disk_and_clears_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conflict.txt");
        std::fs::write(&path, "external\n").unwrap();
        let doc = lazecode_text::Document::open(&path, 4, true).unwrap();
        let stamp = lazecode_core::model::DiskStamp::read(&path);
        assert!(stamp.is_some());
        let mut file = lazecode_core::FileTab {
            doc,
            external: false,
            title_override: None,
            md_mode: lazecode_core::MarkdownViewMode::default(),
            annotate: false,
            blame: None,
            disk_stamp: stamp,
            disk_state: lazecode_core::DiskState::Conflict(stamp),
        };
        let hist_base = tempfile::tempdir().unwrap();
        let store =
            lazecode_core::LocalHistoryStore::open_at(hist_base.path().to_path_buf(), dir.path());
        let mut jobs = JobQueue::new(Arc::new(TestNotifier));
        jobs.mark_conflict(&path);
        assert!(
            file.disk_changed(),
            "a clean conflict tab must request reconciliation"
        );
        let warning = reconcile_open_file(&mut file, false, &store, &mut jobs, false);
        assert!(warning.is_none());
        assert_eq!(file.doc.text(), "external\n");
        assert_eq!(file.disk_state, lazecode_core::DiskState::Synced);
        assert!(!jobs.is_conflicted(&path));
    }
}
