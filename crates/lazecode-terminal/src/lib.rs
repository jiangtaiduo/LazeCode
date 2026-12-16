//! PTY-backed terminal sessions: VT grid and hot scrollback (`rio-vt`), PTY
//! lifecycle, screen snapshots, input encoding, search, cold spool and kitty
//! graphics/keyboard state.

pub mod cold;
pub mod input;
pub mod session;

pub use cold::ColdStore;
pub use input::{encode_key, encode_paste, KeyEvent, KeyStroke, TerminalKey};
pub use rio_vt::ansi::CursorShape;
pub use session::{
    probe_busy, probe_busy_many, spawn, BusyInfo, BusyTarget, CellData, ColorSpec, CursorView,
    HistoryStats, ImagePlacement, KittyImage, KittyKeyboard, Modes, Notifier, Session, SessionKind,
    Snapshot, SpawnOptions, TerminalMatch, VirtualImageRun, ATTR_BOLD, ATTR_DIM, ATTR_HIDDEN,
    ATTR_INVERSE, ATTR_ITALIC, ATTR_LEADING_SPACER, ATTR_SPACER, ATTR_STRIKEOUT, ATTR_UNDERLINE,
    ATTR_WIDE, MAX_COLS, MAX_ROWS, MIN_COLS, MIN_ROWS,
};

use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}
