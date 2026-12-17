use egui::{Color32, Painter, Pos2, Rect, Vec2};

use crate::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Files,
    Git,
    Changes,
    Terminal,
    Consoles,
    Search,
    Plus,
    Minus,
    X,
    ChevronDown,
    ChevronRight,
    ChevronUp,
    Sun,
    Moon,
    Sidebar,
    Panel,
    Check,
    Stop,
    Play,
    Refresh,
    Folder,
    FolderOpen,
    File,
    Copy,
    More,
    Spark,
    GitLog,
    Commit,
    Clock,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Tag,
    Layers,
    Book,
    Info,
    Alert,
    Error,
    Maximize,
    Minimize,
    Worktree,
    Cloud,
    External,
    Settings,
    Trash,
    Filter,
    Dot,
    Branch,
    History,
    Save,
    Undo,
    Redo,
    Star,
    StarOutline,
    Diff,
    ExpandAll,
    CollapseAll,
    DoubleChevronLeft,
    DoubleChevronRight,
    Merge,
    Compare,
    Swap,
    ShelveIn,
    ViewOptions,
    Blame,
    Locate,
    AutoLocate,
    DockBottom,
    DockRight,
    Sort,
    Graph,
    UpdateArrow,
    Zen,
    Palette,
    Bolt,
    Eye,
    Pencil,
}

/// Maps every [`Icon`] variant to its unified SVG source name.
fn svg_name(icon: Icon) -> &'static str {
    match icon {
        Icon::Files => "project",
        Icon::Git | Icon::Branch => "branch",
        Icon::Changes | Icon::Commit => "commit",
        Icon::Terminal => "terminal",
        Icon::Consoles => "consoles",
        Icon::Search => "search",
        Icon::Plus => "plus",
        Icon::Minus => "minus",
        Icon::X => "close_small",
        Icon::ChevronDown => "chevron_down",
        Icon::ChevronRight => "chevron_right",
        Icon::ChevronUp => "chevron_up",
        Icon::Sun => "sun",
        Icon::Moon => "moon",
        Icon::Sidebar => "sidebar",
        Icon::Panel | Icon::DockBottom => "dock_bottom",
        Icon::DockRight => "dock_right",
        Icon::Check => "check",
        Icon::Stop => "stop",
        Icon::Play => "play",
        Icon::Refresh => "refresh",
        Icon::Folder => "folder",
        Icon::FolderOpen => "folder_open",
        Icon::File => "text_file",
        Icon::Copy => "copy",
        Icon::More => "more_vert",
        Icon::Spark => "magic_wand",
        Icon::GitLog => "gitlog",
        Icon::Clock | Icon::History => "history",
        Icon::ArrowUp => "arrow_up",
        Icon::ArrowDown => "arrow_down",
        Icon::ArrowLeft => "arrow_left",
        Icon::ArrowRight => "arrow_right",
        Icon::Tag => "tag",
        Icon::Layers => "layers",
        Icon::Book => "book",
        Icon::Info => "info",
        Icon::Alert => "warning",
        Icon::Error => "error",
        Icon::Maximize => "window_max",
        Icon::Minimize => "window_min",
        Icon::Worktree => "worktree",
        Icon::Cloud => "cloud",
        Icon::External => "new_window",
        Icon::Settings => "gear",
        Icon::Trash => "trash",
        Icon::Filter => "filter",
        Icon::Dot => "dot",
        Icon::Save => "save",
        Icon::Undo => "rollback",
        Icon::Redo => "redo",
        Icon::Star => "star_filled",
        Icon::StarOutline => "star_outline",
        Icon::Diff => "diff",
        Icon::ExpandAll => "expand_all",
        Icon::CollapseAll => "collapse_all",
        Icon::DoubleChevronLeft => "double_chevron_left",
        Icon::DoubleChevronRight => "double_chevron_right",
        Icon::Merge => "merge",
        Icon::Compare => "compare",
        Icon::Swap => "swap",
        Icon::ShelveIn => "shelve_in",
        Icon::ViewOptions => "view_options",
        Icon::Blame => "blame",
        Icon::Locate => "locate",
        Icon::AutoLocate => "auto_locate",
        Icon::Sort => "sort_commits",
        Icon::Graph => "commit_graph",
        Icon::UpdateArrow => "update_arrow",
        Icon::Zen => "zen",
        Icon::Palette => "palette",
        Icon::Bolt => "bolt",
        Icon::Eye => "eye",
        Icon::Pencil => "pencil",
    }
}

/// Draw any icon scaled cleanly into `rect`. All icons share the unified SVG
/// pipeline so strokes, caps and @2x/@3x Retina edges stay cohesive.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    crate::icons_svg::paint_svg(painter, rect, svg_name(icon), color);
}

/// Paint an icon with optional duotone soft halo when the active scheme enables
/// duotone icons and the control is active.
pub fn paint_themed(
    painter: &Painter,
    rect: Rect,
    icon: Icon,
    color: Color32,
    active: bool,
    theme: &Theme,
) {
    if active && theme.style.duotone_icons {
        painter.circle_filled(
            rect.center(),
            rect.width().max(rect.height()) * 0.54,
            theme.palette.accent_soft.gamma_multiply(0.55),
        );
    }
    paint(painter, rect, icon, color);
}

/// Paint an icon into a square of `size` at `center`.
pub fn paint_centered(painter: &Painter, center: Pos2, size: f32, icon: Icon, color: Color32) {
    paint(
        painter,
        Rect::from_center_size(center, Vec2::splat(size)),
        icon,
        color,
    );
}

/// Resolve the cohesive SVG badge name and semantic palette tint for a file path.
pub fn file_icon_spec(path: &str, theme: &Theme) -> (&'static str, Color32) {
    let p = theme.palette;
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let lower = file_name.to_ascii_lowercase();
    if lower == ".gitignore" || lower == ".gitattributes" || lower.ends_with(".ignore") {
        return ("file_ignore", p.text3);
    }
    if lower == "cargo.lock" || lower == "package-lock.json" || lower.ends_with(".lock") {
        return ("file_lock", p.text3);
    }
    match lower.rsplit('.').next().unwrap_or_default() {
        "rs" => ("file_rust", p.orange),
        "ts" | "tsx" | "mts" | "cts" => ("file_ts", p.blue),
        "js" | "jsx" | "mjs" | "cjs" => ("file_js", p.amber),
        "py" | "pyi" => ("file_py", p.blue),
        "go" => ("file_go", p.green),
        "json" | "jsonc" => ("file_json", p.amber),
        "toml" => ("file_toml", p.orange),
        "yaml" | "yml" => ("file_yaml", p.pink),
        "md" | "markdown" => ("file_md", p.accent),
        "html" | "htm" => ("file_html", p.orange),
        "css" | "scss" | "less" | "sass" => ("file_css", p.violet),
        "sh" | "zsh" | "bash" | "fish" => ("file_shell", p.green),
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "icns" | "ico" => ("file_image", p.pink),
        _ => ("text_file", p.text3),
    }
}

/// Paint a language-aware file icon into `rect`.
pub fn paint_file(painter: &Painter, rect: Rect, path: &str, theme: &Theme, muted: bool) {
    let (svg, color) = file_icon_spec(path, theme);
    let tint = if muted {
        theme.palette.git_ignored
    } else {
        color
    };
    crate::icons_svg::paint_svg(painter, rect, svg, tint);
}
