//! Unified SVG icon registry: crisp 16×16 geometric icons and language-aware
//! file badges rasterised at 3× Retina resolution via `resvg` and tinted with
//! runtime theme tokens.

use egui::{Color32, Context, Pos2, Rect, TextureHandle, TextureOptions};

/// Raster size for a 16×16 viewBox (3× for Retina crispness across 12–24pt).
const RASTER: f32 = 48.0;

macro_rules! mono {
    ($sw:expr, $body:expr) => {
        concat!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\">",
            "<g stroke=\"#fff\" stroke-width=\"",
            $sw,
            "\" stroke-linecap=\"round\" stroke-linejoin=\"round\" fill=\"none\">",
            $body,
            "</g></svg>"
        )
    };
}

/// Cached rasterized textures, keyed by icon name. The app has a single
/// egui context, so one process-wide map is enough.
fn texture_cache(
) -> std::sync::MutexGuard<'static, std::collections::HashMap<&'static str, TextureHandle>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<&'static str, TextureHandle>>,
    > = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// (name, svg source, multicolor). Multicolor sources carry their own
/// palette and must be drawn without tint.
static SVGS: &[(&str, &str, bool)] = &[
    // --- Core navigation & workspace icons ---
    (
        "project",
        mono!("1.4", "<path d=\"M1.9 4.35c0-.8.65-1.45 1.45-1.45h2.8c.42 0 .82.18 1.1.5l.74.85c.28.32.68.5 1.1.5h4.36c.8 0 1.45.65 1.45 1.45v6.6c0 .8-.65 1.45-1.45 1.45H3.35c-.8 0-1.45-.65-1.45-1.45V4.35z\"/><path d=\"M2.1 6.55h11.8\" stroke-width=\"1.2\" opacity=\"0.55\"/>"),
        false,
    ),
    (
        "branch",
        mono!("1.45", "<circle cx=\"4.5\" cy=\"3.5\" r=\"1.85\"/><circle cx=\"4.5\" cy=\"12.5\" r=\"1.85\"/><circle cx=\"11.5\" cy=\"5.5\" r=\"1.85\"/><path d=\"M4.5 5.4v5.2\"/><path d=\"M4.5 7.6c0 1.9 2.5 2.8 7 2.8V7.4\"/>"),
        false,
    ),
    (
        "commit",
        mono!("1.45", "<circle cx=\"8\" cy=\"8\" r=\"2.9\"/><path d=\"M1.8 8h3.3\"/><path d=\"M10.9 8h3.3\"/>"),
        false,
    ),
    (
        "gitlog",
        mono!("1.4", "<circle cx=\"4.8\" cy=\"3.4\" r=\"1.55\"/><circle cx=\"4.8\" cy=\"12.6\" r=\"1.55\"/><circle cx=\"11.6\" cy=\"8\" r=\"1.55\"/><path d=\"M4.8 5v6\"/><path d=\"M6.4 3.6h2.9c1.25 0 2.3 1.05 2.3 2.3v.55\"/>"),
        false,
    ),
    (
        "terminal",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\"><rect x=\"2\" y=\"2.8\" width=\"12\" height=\"10.4\" rx=\"2\" fill=\"#fff\" fill-opacity=\"0.08\" stroke=\"#fff\" stroke-width=\"1.4\" stroke-linejoin=\"round\"/><path d=\"M4.8 6.2L7.3 8.1 4.8 10M8.8 10.2h2.6\" stroke=\"#fff\" stroke-width=\"1.45\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>",
        false,
    ),
    (
        "consoles",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\"><path d=\"M7.1 1.7C7.65 5.15 8.85 6.35 12.3 6.9C8.85 7.45 7.65 8.65 7.1 12.1C6.55 8.65 5.35 7.45 1.9 6.9C5.35 6.35 6.55 5.15 7.1 1.7Z\" fill=\"#fff\" fill-opacity=\"0.16\" stroke=\"#fff\" stroke-width=\"1.35\" stroke-linejoin=\"round\"/><path d=\"M12.3 10.1C12.55 11.45 12.95 11.85 14.3 12.1C12.95 12.35 12.55 12.75 12.3 14.1C12.05 12.75 11.65 12.35 10.3 12.1C11.65 11.85 12.05 11.45 12.3 10.1Z\" fill=\"#fff\" stroke=\"#fff\" stroke-width=\"1.1\" stroke-linejoin=\"round\"/></svg>",
        false,
    ),
    (
        "gear",
        mono!("1.35", "<circle cx=\"8\" cy=\"8\" r=\"2.4\"/><path d=\"M6.8 1.9h2.4l.32 1.45c.38.13.73.32 1.04.55l1.36-.58 1.66 1.66-.58 1.36c.23.31.42.66.55 1.04l1.45.32v2.4l-1.45.32c-.13.38-.32.73-.55 1.04l.58 1.36-1.66 1.66-1.36-.58c-.31.23-.66.42-1.04.55l-.32 1.45H6.8l-.32-1.45c-.38-.13-.73-.32-1.04-.55l-1.36.58-1.66-1.66.58-1.36c-.23-.31-.42-.66-.55-1.04L1.0 8.9v-2.4l1.45-.32c.13-.38.32-.73.55-1.04l-.58-1.36L4.08 2.12l1.36.58c.31-.23.66-.42 1.04-.55l.32-1.45z\"/>"),
        false,
    ),
    (
        "refresh",
        mono!("1.4", "<path d=\"M13.8 8a5.8 5.8 0 1 1-5.8-5.8c1.62 0 3.17.64 4.32 1.76L13.8 5.4\"/><path d=\"M13.8 2.2v3.2h-3.2\"/>"),
        false,
    ),
    (
        "diff",
        mono!("1.4", "<rect x=\"2\" y=\"2.2\" width=\"5.1\" height=\"11.6\" rx=\"1.1\"/><rect x=\"8.9\" y=\"2.2\" width=\"5.1\" height=\"11.6\" rx=\"1.1\"/><path d=\"M3.6 5.6h1.9M3.6 8h1.9M3.6 10.4h1.9\"/><path d=\"M10.5 5.6h1.9M10.5 8h1.9M10.5 10.4h1.9\"/>"),
        false,
    ),
    (
        "eye",
        mono!("1.35", "<path d=\"M1.6 8s2.3-4.2 6.4-4.2S14.4 8 14.4 8s-2.3 4.2-6.4 4.2S1.6 8 1.6 8z\"/><circle cx=\"8\" cy=\"8\" r=\"1.8\"/>"),
        false,
    ),
    (
        "pencil",
        mono!("1.35", "<path d=\"M11.3 2.5a1.55 1.55 0 0 1 2.2 2.2L5.3 12.9l-2.8.7.7-2.8 8.1-8.3z\"/><path d=\"M9.9 3.9l2.2 2.2\"/>"),
        false,
    ),
    (
        "merge",
        mono!("1.4", "<circle cx=\"4.2\" cy=\"3.6\" r=\"1.65\"/><circle cx=\"4.2\" cy=\"12.4\" r=\"1.65\"/><circle cx=\"11.8\" cy=\"8\" r=\"1.65\"/><path d=\"M4.2 5.25v5.5\"/><path d=\"M5.6 4.3c1 .6 1.6 1.5 2.3 2.4.7.9 1.4 1.4 2.3 1.6\"/><path d=\"M5.6 11.7c1-.6 1.6-1.5 2.3-2.4.7-.9 1.4-1.4 2.3-1.6\"/>"),
        false,
    ),
    (
        "search",
        mono!("1.45", "<circle cx=\"7.1\" cy=\"7.1\" r=\"4.5\"/><path d=\"M10.4 10.4 13.8 13.8\"/>"),
        false,
    ),
    (
        "plus",
        mono!("1.45", "<path d=\"M8 3.1v9.8M3.1 8h9.8\"/>"),
        false,
    ),
    (
        "minus",
        mono!("1.45", "<path d=\"M3.1 8h9.8\"/>"),
        false,
    ),
    (
        "close_small",
        mono!("1.5", "<path d=\"M4.2 4.2l7.6 7.6M11.8 4.2l-7.6 7.6\"/>"),
        false,
    ),
    (
        "chevron_down",
        mono!("1.45", "<path d=\"M4.2 6.1L8 9.9l3.8-3.8\"/>"),
        false,
    ),
    (
        "chevron_up",
        mono!("1.45", "<path d=\"M4.2 9.9L8 6.1l3.8 3.8\"/>"),
        false,
    ),
    (
        "chevron_right",
        mono!("1.45", "<path d=\"M6.1 4.2L9.9 8l-3.8 3.8\"/>"),
        false,
    ),
    (
        "play",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\"><path d=\"M4.6 3v10L12.8 8 4.6 3z\" fill=\"#fff\" stroke=\"#fff\" stroke-width=\"1.1\" stroke-linejoin=\"round\"/></svg>",
        false,
    ),
    (
        "stop",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\"><rect x=\"4.2\" y=\"4.2\" width=\"7.6\" height=\"7.6\" rx=\"1.4\" fill=\"#fff\"/></svg>",
        false,
    ),
    (
        "check",
        mono!("1.6", "<path d=\"M3.4 8.3l3.1 3.1 6.1-6.5\"/>"),
        false,
    ),
    (
        "sun",
        mono!("1.4", "<circle cx=\"8\" cy=\"8\" r=\"3\"/><path d=\"M8 1.6v1.6M8 12.8v1.6M1.6 8h1.6M12.8 8h1.6M3.5 3.5l1.1 1.1M11.4 11.4l1.1 1.1M12.5 3.5l-1.1 1.1M4.6 11.4l-1.1 1.1\"/>"),
        false,
    ),
    (
        "moon",
        mono!("1.4", "<path d=\"M12.6 9.8A5.2 5.2 0 0 1 6.2 3.4a5.4 5.4 0 1 0 6.4 6.4z\"/>"),
        false,
    ),
    (
        "sidebar",
        mono!("1.4", "<rect x=\"2\" y=\"2.6\" width=\"12\" height=\"10.8\" rx=\"1.8\"/><path d=\"M6.2 2.6v10.8\"/>"),
        false,
    ),
    (
        "folder",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\"><path d=\"M2 4.4c0-.77.63-1.4 1.4-1.4h2.9l1.6 1.6h4.7c.77 0 1.4.63 1.4 1.4v6c0 .77-.63 1.4-1.4 1.4H3.4c-.77 0-1.4-.63-1.4-1.4V4.4Z\" fill=\"#fff\" fill-opacity=\"0.16\" stroke=\"#fff\" stroke-width=\"1.2\" stroke-linejoin=\"round\"/></svg>",
        false,
    ),
    (
        "folder_open",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\"><path d=\"M2 10.4V4.5c0-.72.58-1.3 1.3-1.3h2.8l1.6 1.6h4.9c.72 0 1.3.58 1.3 1.3v1.5H4.8c-.62 0-1.16.42-1.31 1.02L2 10.4Z\" fill=\"#fff\" fill-opacity=\"0.14\" stroke=\"#fff\" stroke-width=\"1.2\" stroke-linejoin=\"round\"/><path d=\"M4.9 8.3h8.9c.86 0 1.45.85 1.16 1.65l-1.05 2.85c-.19.5-.66.84-1.19.84H3.7c-.83 0-1.4-.83-1.13-1.61l.98-2.8c.18-.53.65-.93 1.35-.93Z\" fill=\"#fff\" fill-opacity=\"0.20\" stroke=\"#fff\" stroke-width=\"1.2\" stroke-linejoin=\"round\"/></svg>",
        false,
    ),
    (
        "text_file",
        mono!("1.3", "<path d=\"M3.6 2.4h5.7l3.1 3.1v8.1a1 1 0 0 1-1 1H3.6a1 1 0 0 1-1-1V3.4a1 1 0 0 1 1-1z\"/><path d=\"M9.3 2.4v3.1h3.1\"/><path d=\"M5.5 8h5M5.5 10.4h3.5\" stroke-width=\"1.1\"/>"),
        false,
    ),
    (
        "copy",
        mono!("1.35", "<rect x=\"5.5\" y=\"5.5\" width=\"8\" height=\"8\" rx=\"1.2\"/><path d=\"M10.5 5.5V3.6a1.1 1.1 0 0 0-1.1-1.1H3.6A1.1 1.1 0 0 0 2.5 3.6v5.8a1.1 1.1 0 0 0 1.1 1.1h1.9\"/>"),
        false,
    ),
    (
        "more_vert",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\"><g fill=\"#fff\"><circle cx=\"8\" cy=\"3.5\" r=\"1.2\"/><circle cx=\"8\" cy=\"8\" r=\"1.2\"/><circle cx=\"8\" cy=\"12.5\" r=\"1.2\"/></g></svg>",
        false,
    ),
    (
        "magic_wand",
        mono!("1.4", "<path d=\"M3 13L9.5 6.5\"/><path d=\"M9.5 6.5l1-1a1 1 0 0 1 1.4 0l.6.6a1 1 0 0 1 0 1.4l-1 1\" stroke-width=\"1.2\"/><path d=\"M12 2v2M11 3h2M5 2.5l.5.5M14 6.5l-.5.5\" stroke-width=\"1.2\"/>"),
        false,
    ),
    (
        "history",
        mono!("1.4", "<circle cx=\"8\" cy=\"8\" r=\"5.8\"/><path d=\"M8 4.6V8l2.5 1.4\"/>"),
        false,
    ),
    (
        "arrow_up",
        mono!("1.45", "<path d=\"M8 12.6V3.4M3.6 7.8L8 3.4l4.4 4.4\"/>"),
        false,
    ),
    (
        "arrow_down",
        mono!("1.45", "<path d=\"M8 3.4v9.2M3.6 8.2L8 12.6l4.4-4.4\"/>"),
        false,
    ),
    (
        "arrow_right",
        mono!("1.45", "<path d=\"M3.4 8h9.2M8.2 3.6L12.6 8l-4.4 4.4\"/>"),
        false,
    ),
    (
        "arrow_left",
        mono!("1.45", "<path d=\"M12.6 8H3.4M7.8 3.6L3.4 8l4.4 4.4\"/>"),
        false,
    ),
    (
        "tag",
        mono!("1.4", "<path d=\"M2.5 7V3a.5.5 0 0 1 .5-.5h4a1 1 0 0 1 .71.29l5.79 5.8a1 1 0 0 1 0 1.41l-4 4a1 1 0 0 1-1.41 0l-5.8-5.8a1 1 0 0 1-.29-.7z\"/><circle cx=\"5.5\" cy=\"5.5\" r=\"1.05\" fill=\"#fff\" stroke=\"none\"/>"),
        false,
    ),
    (
        "cloud",
        mono!("1.4", "<path d=\"M11.5 12.4a3.1 3.1 0 0 0 .3-6.2 4.8 4.8 0 0 0-9.15 1.3A3.1 3.1 0 0 0 3.7 12.4h7.8z\"/>"),
        false,
    ),
    (
        "star_filled",
        "<svg viewBox=\"0 0 16 16\" fill=\"none\" xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M8 1.9l1.85 3.75 4.15.6-3 2.93.71 4.12L8 11.35l-3.71 1.95.71-4.12-3-2.93 4.15-.6L8 1.9z\" fill=\"#ffffff\"/></svg>",
        false,
    ),
    (
        "star_outline",
        mono!("1.3", "<path d=\"M8 1.9l1.85 3.75 4.15.6-3 2.93.71 4.12L8 11.35l-3.71 1.95.71-4.12-3-2.93 4.15-.6L8 1.9z\"/>"),
        false,
    ),
    (
        "trash",
        mono!("1.4", "<path d=\"M2.9 4.5h10.2\"/><path d=\"M6.2 4.5V3.3a1.1 1.1 0 0 1 1.1-1.1h1.4a1.1 1.1 0 0 1 1.1 1.1v1.2\"/><path d=\"M4.2 4.5l.55 8a1.25 1.25 0 0 0 1.25 1.15h4a1.25 1.25 0 0 0 1.25-1.15l.55-8\"/><path d=\"M6.6 7v3.8M9.4 7v3.8\"/>"),
        false,
    ),
    (
        "window_min",
        mono!("1.45", "<path d=\"M3.5 11h9\"/>"),
        false,
    ),
    (
        "window_max",
        mono!("1.4", "<rect x=\"3.4\" y=\"3.4\" width=\"9.2\" height=\"9.2\" rx=\"1.2\"/>"),
        false,
    ),
    (
        "new_window",
        mono!("1.4", "<rect x=\"2.2\" y=\"5.4\" width=\"8.4\" height=\"8.4\" rx=\"1.2\"/><path d=\"M5.6 5.4V4a1.1 1.1 0 0 1 1.1-1.1h5.8A1.1 1.1 0 0 1 13.6 4v5.8a1.1 1.1 0 0 1-1.1 1.1h-1.5\"/>"),
        false,
    ),
    (
        "expand_all",
        mono!("1.35", "<path d=\"M3.6 6L8 2.6 12.4 6\"/><path d=\"M3.6 10L8 13.4 12.4 10\"/>"),
        false,
    ),
    (
        "collapse_all",
        mono!("1.35", "<path d=\"M3.6 3.3L8 6.6l4.4-3.3\"/><path d=\"M3.6 12.7L8 9.4l4.4 3.3\"/>"),
        false,
    ),
    (
        "double_chevron_left",
        mono!("1.75", "<path d=\"M7.6 3.8L3.4 8l4.2 4.2\"/><path d=\"M12.2 3.8L8 8l4.2 4.2\"/>"),
        false,
    ),
    (
        "double_chevron_right",
        mono!("1.75", "<path d=\"M3.8 3.8L8 8l-4.2 4.2\"/><path d=\"M8.4 3.8L12.6 8l-4.2 4.2\"/>"),
        false,
    ),
    (
        "warning",
        mono!("1.4", "<path d=\"M8 2.2L14.2 13.2H1.8L8 2.2z\"/><path d=\"M8 6.2v3.6\"/><circle cx=\"8\" cy=\"11.4\" r=\"0.7\" fill=\"#fff\" stroke=\"none\"/>"),
        false,
    ),
    (
        "info",
        mono!("1.4", "<circle cx=\"8\" cy=\"8\" r=\"5.8\"/><path d=\"M8 7.3v3.8\"/><circle cx=\"8\" cy=\"5\" r=\"0.75\" fill=\"#fff\" stroke=\"none\"/>"),
        false,
    ),
    (
        "error",
        mono!("1.4", "<circle cx=\"8\" cy=\"8\" r=\"5.8\"/><path d=\"M5.8 5.8l4.4 4.4M10.2 5.8l-4.4 4.4\"/>"),
        false,
    ),
    (
        "layers",
        mono!("1.35", "<path d=\"M8 2.1l5.8 2.9L8 7.9 2.2 5 8 2.1z\"/><path d=\"M2.2 8l5.8 2.9L13.8 8\"/><path d=\"M2.2 11l5.8 2.9L13.8 11\"/>"),
        false,
    ),
    (
        "book",
        mono!("1.35", "<path d=\"M2.2 3.2h4c.7 0 1.4.4 1.8 1 .4-.6 1.1-1 1.8-1h4v9.4h-4c-.7 0-1.4.3-1.8.8-.4-.5-1.1-.8-1.8-.8h-4V3.2z\"/><path d=\"M8 4.2v9.1\"/>"),
        false,
    ),
    (
        "worktree",
        mono!("1.4", "<rect x=\"2\" y=\"2\" width=\"5\" height=\"5\" rx=\"1.2\"/><rect x=\"9\" y=\"9\" width=\"5\" height=\"5\" rx=\"1.2\"/><path d=\"M4.5 7v2.4a1.6 1.6 0 0 0 1.6 1.6H9\"/>"),
        false,
    ),
    (
        "filter",
        mono!("1.4", "<path d=\"M2.2 3.2h11.6L9.4 8.3v4.4l-2.8-1.3V8.3L2.2 3.2z\"/>"),
        false,
    ),
    (
        "dot",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" fill=\"none\"><circle cx=\"8\" cy=\"8\" r=\"3.1\" fill=\"#fff\"/></svg>",
        false,
    ),
    (
        "save",
        mono!("1.35", "<path d=\"M2.6 2.6h8.4l2.4 2.4v8.4a1 1 0 0 1-1 1H3.6a1 1 0 0 1-1-1V2.6z\"/><path d=\"M5.2 2.6v3.6h5V2.6\"/><rect x=\"4.6\" y=\"9.2\" width=\"6.8\" height=\"4.2\" rx=\"0.6\"/>"),
        false,
    ),
    (
        "redo",
        mono!("1.4", "<path d=\"M10.5 3.5L14 7l-3.5 3.5\"/><path d=\"M14 7H6.8A3.8 3.8 0 0 0 3 10.8v0A3.8 3.8 0 0 0 6.8 14.6h2.7\"/>"),
        false,
    ),
    (
        "locate",
        mono!("1.4", "<circle cx=\"8\" cy=\"8\" r=\"4.3\"/><circle cx=\"8\" cy=\"8\" r=\"1.2\" fill=\"#fff\" stroke=\"none\"/><path d=\"M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2\"/>"),
        false,
    ),
    (
        "auto_locate",
        mono!("1.4", "<circle cx=\"7.1\" cy=\"7.1\" r=\"4.1\"/><circle cx=\"7.1\" cy=\"7.1\" r=\"1.15\" fill=\"#fff\" stroke=\"none\"/><path d=\"M10.2 10.2l3.4 3.4\"/><path d=\"M11.3 13.6h2.3v-2.3\"/>"),
        false,
    ),
    (
        "compare",
        mono!("1.35", "<path d=\"M2.4 4.5h5.2M2.4 8h3.4M2.4 11.5h5.2\"/><path d=\"M6.6 8h6.8M10.8 5.4L13.4 8l-2.6 2.6\"/>"),
        false,
    ),
    (
        "swap",
        mono!("1.4", "<path d=\"M2.8 5.6h10.4M10.4 3l2.8 2.6-2.8 2.6\"/><path d=\"M13.2 10.4H2.8M5.6 7.8L2.8 10.4 5.6 13\"/>"),
        false,
    ),
    (
        "shelve_in",
        mono!("1.4", "<path d=\"M2.6 9.3v3.1a1 1 0 0 0 1 1h8.8a1 1 0 0 0 1-1V9.3\"/><path d=\"M8 2v7.2\"/><path d=\"M5.2 6.5L8 9.3l2.8-2.8\"/>"),
        false,
    ),
    (
        "view_options",
        mono!("1.35", "<path d=\"M1.7 8s2.4-4.2 6.3-4.2S14.3 8 14.3 8s-2.4 4.2-6.3 4.2S1.7 8 1.7 8z\"/><circle cx=\"8\" cy=\"8\" r=\"1.9\"/>"),
        false,
    ),
    (
        "blame",
        mono!("1.35", "<path d=\"M2.6 4.2h4.6M2.6 8h4.6M2.6 11.8h4.6\"/><path d=\"M9.4 4.2h4M9.4 8h4M9.4 11.8h2.6\" opacity=\"0.6\"/>"),
        false,
    ),
    (
        "rollback",
        mono!("1.4", "<path d=\"M5.5 3.5L2 7l3.5 3.5\"/><path d=\"M2 7h7.2a3.8 3.8 0 0 1 3.8 3.8v0a3.8 3.8 0 0 1-3.8 3.8H6.5\"/>"),
        false,
    ),
    (
        "dock_bottom",
        mono!("1.4", "<rect x=\"2\" y=\"3\" width=\"12\" height=\"10\" rx=\"1.4\"/><path d=\"M2 9.6h12\"/><rect x=\"3.2\" y=\"10.7\" width=\"9.6\" height=\"1.5\" rx=\"0.5\" fill=\"#fff\" stroke=\"none\"/>"),
        false,
    ),
    (
        "dock_right",
        mono!("1.4", "<rect x=\"2\" y=\"3\" width=\"12\" height=\"10\" rx=\"1.4\"/><path d=\"M9.6 3v10\"/><rect x=\"10.7\" y=\"4.2\" width=\"2.1\" height=\"7.6\" rx=\"0.5\" fill=\"#fff\" stroke=\"none\"/>"),
        false,
    ),
    (
        "sort_commits",
        mono!("1.35", "<path d=\"M3.5 2.6v9.1M1.8 9.2l1.7 2.5 1.7-2.5\"/><path d=\"M7.5 4.2h6M7.5 7.6h4.5M7.5 11h3\"/>"),
        false,
    ),
    (
        "commit_graph",
        mono!("1.3", "<path d=\"M4.5 2v12\"/><circle cx=\"4.5\" cy=\"4\" r=\"1.7\" fill=\"#fff\" stroke=\"none\"/><circle cx=\"4.5\" cy=\"12\" r=\"1.7\" fill=\"#fff\" stroke=\"none\"/><path d=\"M4.5 5.6c3 0 7 1.4 7 3.4v5\"/><circle cx=\"11.5\" cy=\"9\" r=\"1.7\" fill=\"#fff\" stroke=\"none\"/>"),
        false,
    ),
    (
        "update_arrow",
        mono!("1.4", "<path d=\"M12.4 3.6L4.3 11.7\"/><path d=\"M4.3 6.8v4.9h4.9\"/>"),
        false,
    ),
    (
        "zen",
        mono!("1.35", "<rect x=\"2.2\" y=\"2.8\" width=\"11.6\" height=\"10.4\" rx=\"2.2\"/><circle cx=\"8\" cy=\"8\" r=\"2.1\"/>"),
        false,
    ),
    (
        "palette",
        mono!("1.35", "<path d=\"M8 2.2a5.8 5.8 0 1 0 0 11.6c.9 0 1.4-.6 1.4-1.3 0-.4-.2-.8-.5-1.1-.3-.3-.1-.9.4-.9h1.2A3.3 3.3 0 0 0 13.8 7.2 5.4 5.4 0 0 0 8 2.2z\"/><circle cx=\"5.5\" cy=\"6.5\" r=\"0.7\" fill=\"#fff\" stroke=\"none\"/><circle cx=\"8\" cy=\"5\" r=\"0.7\" fill=\"#fff\" stroke=\"none\"/><circle cx=\"10.6\" cy=\"6.5\" r=\"0.7\" fill=\"#fff\" stroke=\"none\"/>"),
        false,
    ),
    (
        "bolt",
        mono!("1.4", "<path d=\"M8.8 1.8L3.4 9h4.3l-.5 5.2L12.6 7H8.3l.5-5.2z\"/>"),
        false,
    ),
    // --- Cohesive file-type icons (theme-tinted via paint_file_icon) ---
    (
        "file_ignore",
        mono!("1.35", "<circle cx=\"8\" cy=\"8\" r=\"5.3\"/><path d=\"M4.3 4.3l7.4 7.4\"/>"),
        false,
    ),
    (
        "file_rust",
        mono!("1.35", "<circle cx=\"8\" cy=\"8\" r=\"3.2\"/><path d=\"M8 2v1.6M8 12.4V14M2 8h1.6M12.4 8H14M3.8 3.8l1.1 1.1M11.1 11.1l1.1 1.1M12.2 3.8l-1.1 1.1M4.9 11.1l-1.1 1.1\"/><circle cx=\"8\" cy=\"8\" r=\"1.1\" fill=\"#fff\" stroke=\"none\"/>"),
        false,
    ),
    (
        "file_ts",
        mono!("1.3", "<rect x=\"2.3\" y=\"2.3\" width=\"11.4\" height=\"11.4\" rx=\"2.1\"/><path d=\"M4.6 6.2h3.4M6.3 6.2v4.6\"/><path d=\"M11.4 6.5c-.4-.3-.9-.4-1.3-.3-.6.1-.9.5-.8 1 .1.5.6.7 1.2.9.7.2 1.1.5 1.1 1.2 0 .8-.7 1.3-1.5 1.3-.6 0-1.1-.2-1.4-.5\"/>"),
        false,
    ),
    (
        "file_js",
        mono!("1.3", "<rect x=\"2.3\" y=\"2.3\" width=\"11.4\" height=\"11.4\" rx=\"2.1\"/><path d=\"M6.9 6.1v3.7c0 .8-.5 1.2-1.2 1.2-.5 0-.9-.2-1.1-.5\"/><path d=\"M11.5 6.5c-.4-.3-.9-.4-1.3-.3-.6.1-.9.5-.8 1 .1.5.6.7 1.2.9.7.2 1.1.5 1.1 1.2 0 .8-.7 1.3-1.5 1.3-.6 0-1.1-.2-1.4-.5\"/>"),
        false,
    ),
    (
        "file_py",
        mono!("1.35", "<path d=\"M8 2.5c-2.2 0-2.5.9-2.5 2v1.2h4.2v.8H4.5c-1.1 0-2 .8-2 2.4s.8 2.4 2 2.4h1.1v-1.5c0-1 .8-1.8 1.9-1.8h3.1c.9 0 1.6-.7 1.6-1.6V4.5c0-1.1-.9-2-2.6-2H8z\"/><path d=\"M8 13.5c2.2 0 2.5-.9 2.5-2v-1.2H6.3v-.8h5.2c1.1 0 2-.8 2-2.4\" opacity=\"0.65\"/>"),
        false,
    ),
    (
        "file_go",
        mono!("1.35", "<path d=\"M7.4 5.2a3.3 3.3 0 1 0 1 5.8V8.6H6.2\"/><path d=\"M11.3 6.2a2.2 2.2 0 1 1 0 4.4 2.2 2.2 0 0 1 0-4.4z\"/><path d=\"M2 6.8h2M2.5 8.8h1.5\" stroke-width=\"1.1\"/>"),
        false,
    ),
    (
        "file_json",
        mono!("1.4", "<path d=\"M5.8 3.2c-1.1 0-1.5.6-1.5 1.5v2.1c0 .7-.5 1.2-1.2 1.2.7 0 1.2.5 1.2 1.2v2.1c0 .9.4 1.5 1.5 1.5\"/><path d=\"M10.2 3.2c1.1 0 1.5.6 1.5 1.5v2.1c0 .7.5 1.2 1.2 1.2-.7 0-1.2.5-1.2 1.2v2.1c0 .9-.4 1.5-1.5 1.5\"/>"),
        false,
    ),
    (
        "file_toml",
        mono!("1.35", "<path d=\"M5.2 3.2H3.4v9.6h1.8M10.8 3.2h1.8v9.6h-1.8\"/><path d=\"M6.2 6h3.6M8 6v4.6\"/>"),
        false,
    ),
    (
        "file_yaml",
        mono!("1.35", "<circle cx=\"3.8\" cy=\"4.5\" r=\"0.85\" fill=\"#fff\" stroke=\"none\"/><circle cx=\"3.8\" cy=\"8\" r=\"0.85\" fill=\"#fff\" stroke=\"none\"/><circle cx=\"3.8\" cy=\"11.5\" r=\"0.85\" fill=\"#fff\" stroke=\"none\"/><path d=\"M6.4 4.5h6.8M6.4 8h5.2M6.4 11.5h6.8\"/>"),
        false,
    ),
    (
        "file_md",
        mono!("1.35", "<path d=\"M2.4 11V5.2l2.3 2.7 2.3-2.7V11\"/><path d=\"M11.6 5v6M9.6 9l2 2 2-2\"/>"),
        false,
    ),
    (
        "file_html",
        mono!("1.4", "<path d=\"M5.2 4.6L2 8l3.2 3.4M10.8 4.6L14 8l-3.2 3.4M9 3.6L7 12.4\"/>"),
        false,
    ),
    (
        "file_css",
        mono!("1.4", "<path d=\"M5.5 3.2L4.3 12.8M11.7 3.2l-1.2 9.6M3 6h10.4M2.6 10H13\"/>"),
        false,
    ),
    (
        "file_shell",
        mono!("1.4", "<rect x=\"2\" y=\"2.8\" width=\"12\" height=\"10.4\" rx=\"1.8\"/><path d=\"M4.8 6l2.2 2-2.2 2M8.8 10h2.6\"/>"),
        false,
    ),
    (
        "file_lock",
        mono!("1.35", "<rect x=\"3.5\" y=\"7\" width=\"9\" height=\"6.4\" rx=\"1.4\"/><path d=\"M5.5 7V5.1a2.5 2.5 0 0 1 5 0V7\"/><circle cx=\"8\" cy=\"10.1\" r=\"0.8\" fill=\"#fff\" stroke=\"none\"/>"),
        false,
    ),
    (
        "file_image",
        mono!("1.35", "<rect x=\"2.3\" y=\"2.8\" width=\"11.4\" height=\"10.4\" rx=\"1.7\"/><circle cx=\"5.6\" cy=\"6\" r=\"1\" fill=\"#fff\" stroke=\"none\"/><path d=\"M3 11.6l3.3-3.3 2.4 2.3 2-1.9 2.4 2.9\"/>"),
        false,
    ),
];

fn find(name: &str) -> Option<(&'static str, bool)> {
    SVGS.iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, s, m)| (*s, *m))
}

fn blank(ctx: &Context, name: &str) -> TextureHandle {
    log::warn!("svg icon missing or unparsable: {name}");
    ctx.load_texture(
        format!("icon-{name}"),
        egui::ColorImage::new([1, 1], vec![Color32::TRANSPARENT]),
        TextureOptions::LINEAR,
    )
}

/// Rasterize an icon at 3× and upload it as an egui texture.
pub fn rasterize(ctx: &Context, name: &str) -> TextureHandle {
    let Some((svg, _)) = find(name) else {
        return blank(ctx, name);
    };
    let opts = resvg::usvg::Options::default();
    let tree = match resvg::usvg::Tree::from_str(svg, &opts) {
        Ok(tree) => tree,
        Err(err) => {
            log::warn!("svg icon {name} failed to parse: {err}");
            return blank(ctx, name);
        }
    };
    let (w, h) = (RASTER as u32, RASTER as u32);
    let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(w, h) else {
        return blank(ctx, name);
    };
    let sx = RASTER / tree.size().width();
    let sy = RASTER / tree.size().height();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );
    // tiny-skia stores premultiplied RGBA; egui wants unmultiplied.
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for px in pixmap.data().as_chunks::<4>().0 {
        let a = px[3];
        let (r, g, b) = if a == 0 {
            (0, 0, 0)
        } else {
            let un = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32) as u8;
            (un(px[0]), un(px[1]), un(px[2]))
        };
        pixels.extend_from_slice(&[r, g, b, a]);
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &pixels);
    ctx.load_texture(format!("icon-{name}"), image, TextureOptions::LINEAR)
}

/// Blit an icon into `rect`, tinting monochrome sources with `tint`.
pub fn paint_svg(painter: &egui::Painter, rect: Rect, name: &'static str, tint: Color32) {
    let multicolor = find(name).map(|(_, m)| m).unwrap_or(false);
    let tint = if multicolor { Color32::WHITE } else { tint };
    let texture = {
        let mut cache = texture_cache();
        if let Some(texture) = cache.get(name) {
            texture.clone()
        } else {
            let texture = rasterize(painter.ctx(), name);
            cache.insert(name, texture.clone());
            texture
        }
    };
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        tint,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_svg_parses_cleanly() {
        let opts = resvg::usvg::Options::default();
        for (name, svg, _) in SVGS {
            resvg::usvg::Tree::from_str(svg, &opts)
                .unwrap_or_else(|err| panic!("SVG '{name}' failed to parse: {err}"));
        }
    }
}
