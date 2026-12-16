//! Session tests: PTY/spool/resize/selection/kitty behaviour.

use super::*;

#[test]
fn spawns_shell_and_renders_prompt() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 80,
        rows: 12,
        command: Some("printf 'hello-terminal\\n'".to_string()),
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let mut snap = Snapshot::default();
    let mut found = false;
    while std::time::Instant::now() < deadline {
        session.snapshot_into(&mut snap);
        let mut text = String::new();
        for row in 0..snap.rows {
            for col in 0..snap.cols {
                text.push(snap.cell(row, col).ch);
            }
            text.push('\n');
        }
        if text.contains("hello-terminal") {
            found = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(found, "terminal output not observed");
}

#[test]
fn synchronized_update_holds_presentation_until_esu() {
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 80,
        rows: 12,
        command: Some(
            "printf '\\033[?2026h\\033[2J\\033[HPARTIAL'; sleep 0.4; \
             printf 'DONE\\033[?2026l'"
                .to_string(),
        ),
        ..Default::default()
    })
    .expect("spawn");

    assert!(
        wait_until(
            || session.sync_update_hold().is_some(),
            std::time::Duration::from_secs(4)
        ),
        "BSU was never observed"
    );
    // The grid already holds the partial frame; a renderer that snapshots
    // here would paint it. The hold is what keeps the last full frame.
    let mut snap = Snapshot::default();
    session.snapshot_into(&mut snap);
    assert!(snapshot_text(&snap).contains("PARTIAL"));
    assert!(
        wait_until(
            || session.sync_update_hold().is_none(),
            std::time::Duration::from_secs(4)
        ),
        "ESU was never observed"
    );
    session.snapshot_into(&mut snap);
    assert!(snapshot_text(&snap).contains("DONE"));
}

#[test]
fn absurd_geometry_is_clamped_and_snapshot_capacity_reclaimed() {
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 80,
        rows: 12,
        command: Some("printf 'hi\\n'".to_string()),
        ..Default::default()
    })
    .expect("spawn");
    // 47,599 x 1,600 cells x 32-byte CellData is the 2.38 GB single
    // allocation observed in a long-running 0.4.5 process.
    session.resize(47_599, 1_600);
    let mut snap = Snapshot {
        // Simulate a stale oversized buffer from an earlier geometry.
        cells: Vec::with_capacity(1_000_000),
        ..Snapshot::default()
    };
    session.snapshot_into(&mut snap);
    assert!(snap.cols <= MAX_COLS as usize, "cols={}", snap.cols);
    assert!(snap.rows <= MAX_ROWS as usize, "rows={}", snap.rows);
    let needed = snap.cols * snap.rows;
    assert_eq!(snap.cells.len(), needed);
    assert!(
        snap.cells.capacity() <= needed * SNAPSHOT_SHRINK_FACTOR,
        "capacity {} for {needed} cells",
        snap.cells.capacity()
    );
}

#[test]
fn cjk_wide_character_attrs() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 80,
        rows: 12,
        command: Some("printf '这是一段测试\\n'".to_string()),
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let mut snap = Snapshot::default();
    let mut found = false;
    while std::time::Instant::now() < deadline {
        session.snapshot_into(&mut snap);
        for row in 0..snap.rows {
            if snap.cell(row, 0).ch == '这' {
                println!(
                    "cell(0, 0): ch='{}', attrs={:#b}",
                    snap.cell(row, 0).ch,
                    snap.cell(row, 0).attrs
                );
                println!(
                    "cell(0, 1): ch='{}', attrs={:#b}",
                    snap.cell(row, 1).ch,
                    snap.cell(row, 1).attrs
                );
                println!(
                    "cell(0, 2): ch='{}', attrs={:#b}",
                    snap.cell(row, 2).ch,
                    snap.cell(row, 2).attrs
                );
                found = true;
                break;
            }
        }
        if found {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(found);
}

#[test]
fn scrolls_into_history() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 60,
        rows: 5,
        command: Some("for i in $(seq 1 40); do echo row-$i; done".to_string()),
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        if !session.search("row-40").is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let mut snap = Snapshot::default();
    session.scroll_delta(20);
    session.snapshot_into(&mut snap);
    assert!(snap.display_offset > 0, "history should be scrolled");
    let mut text = String::new();
    for row in 0..snap.rows {
        for col in 0..snap.cols {
            text.push(snap.cell(row, col).ch);
        }
        text.push('\n');
    }
    assert!(
        text.contains("row-"),
        "scrolled viewport should show history: {text}"
    );
    session.scroll_bottom();
    session.snapshot_into(&mut snap);
    assert_eq!(snap.display_offset, 0);
}

#[test]
fn resize_keeps_scrolled_viewport_on_content() {
    // Each echo is 46-47 columns: it soft-wraps at 30 columns and fits on
    // one line at 60, so resizing rewrites how many grid lines the same
    // content occupies. A scroll offset that survives the resize as a raw
    // line count lands on different content — widening even shrinks
    // history until the offset clamps to the oldest line (the reported
    // "console jumps to the top" on window resize).
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 30,
        rows: 5,
        command: Some(
            "for i in $(seq 1 40); do echo row-$i-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; done; echo END-MARKER"
                .to_string(),
        ),
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        if !session.search("END-MARKER").is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // Drain the shell prompt that trails the marker so no reader-thread
    // output races the resizes below.
    std::thread::sleep(std::time::Duration::from_millis(200));

    let mut snap = Snapshot::default();
    let viewport = |session: &Session, snap: &mut Snapshot| {
        session.snapshot_into(snap);
        let mut text = String::new();
        for row in 0..snap.rows {
            for col in 0..snap.cols {
                text.push(snap.cell(row, col).ch);
            }
            text.push('\n');
        }
        text
    };

    let hits = session.search("row-20-");
    assert!(!hits.is_empty(), "row-20 should be in scrollback");
    session.scroll_to_absolute_line(hits[0].line as i64);
    assert!(
        viewport(&session, &mut snap).contains("row-20-"),
        "scrolled viewport should show row-20"
    );

    // Widen: the wrapped pairs unwrap and history shrinks. The line the
    // user was reading must stay at the top of the viewport.
    session.resize(60, 5);
    let text = viewport(&session, &mut snap);
    assert!(
        text.lines().next().unwrap_or_default().contains("row-20-"),
        "widening must keep the scrolled viewport on row-20: {text}"
    );

    // Narrow again: the lines re-wrap and history grows back.
    session.resize(30, 5);
    let text = viewport(&session, &mut snap);
    assert!(
        text.lines().next().unwrap_or_default().contains("row-20-"),
        "narrowing must keep the scrolled viewport on row-20: {text}"
    );
}

#[test]
fn search_regex_classes_match_in_scrollback() {
    // The search box feeds the rio DFA directly: character classes and
    // case-folding work without a lowercase round-trip.
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 60,
        rows: 6,
        command: Some(
            "for i in 1 2 3 4 5 6 7 8 9 10; do echo line-$i; done; echo done-marker".to_string(),
        ),
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        if !session.search("done-marker").is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let hits = session.search("line-[7-9]");
    assert!(!hits.is_empty(), "regex class should match line-7..9");
    // rio-vt smart-case (Alacritty/less convention): a lowercase query is
    // case-insensitive, an uppercase query matches case-sensitively.
    let folded = session.search("done-mark");
    assert!(!folded.is_empty(), "lowercase query should fold case");
    let sensitive = session.search("done-MARK");
    assert!(
        sensitive.is_empty(),
        "uppercase query is case-sensitive: must NOT hit lowercase text"
    );
}

#[test]
fn resize_keeps_anchor_when_viewport_top_is_a_wrap_continuation() {
    // Dragging the window wider merges soft-wrapped rows. When the
    // viewport top is the *continuation* row of a wrapped line, its text
    // moves into the middle of the merged row after the reflow — a
    // row-start signature can never match it again, and the merged rows
    // above the viewport shift it far past the old ±24 scan window. The
    // viewport must still land on that logical line after one widen.
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 30,
        rows: 6,
        command: Some(
            "for i in $(seq 1 300); do echo row-$i-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; done; echo END-MARKER"
                .to_string(),
        ),
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        if !session.search("END-MARKER").is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));

    let mut snap = Snapshot::default();
    let viewport = |session: &Session, snap: &mut Snapshot| {
        session.snapshot_into(snap);
        let mut text = String::new();
        for row in 0..snap.rows {
            for col in 0..snap.cols {
                text.push(snap.cell(row, col).ch);
            }
            text.push('\n');
        }
        text
    };

    // Put the continuation row of `row-220` at the very top of the
    // viewport: its first row wraps at 30 columns, so the next grid row
    // starts with the wrapped `aaaa…` fragment.
    let hits = session.search("row-220-");
    assert!(!hits.is_empty(), "row-220 should be in scrollback");
    session.scroll_to_absolute_line(hits[0].line as i64 + 1);
    let text = viewport(&session, &mut snap);
    assert!(
        text.lines()
            .next()
            .unwrap_or_default()
            .trim_start()
            .starts_with("aaaa"),
        "viewport top should be the wrap continuation of row-220: {text}"
    );

    // One widening step: every continuation merges into its first row and
    // history halves — hundreds of rows above the viewport shift.
    session.resize(60, 6);
    let text = viewport(&session, &mut snap);
    assert!(
        text.lines().next().unwrap_or_default().contains("row-220"),
        "widening must keep the viewport on the merged row-220: {text}"
    );
}

#[test]
fn resize_drag_sequence_keeps_scrolled_anchor() {
    // A drag fires a burst of small resizes. Each widening step merges
    // rows above the viewport; when one step shifts more than the scan
    // window, the old code kept rio's clamped position and the drift
    // compounded until the view pinned at the oldest line. Every step of
    // the sequence must keep the anchor line at the viewport top.
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 30,
        rows: 6,
        command: Some(
            "for i in $(seq 1 300); do echo row-$i-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; done; echo END-MARKER"
                .to_string(),
        ),
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        if !session.search("END-MARKER").is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));

    let mut snap = Snapshot::default();
    let viewport = |session: &Session, snap: &mut Snapshot| {
        session.snapshot_into(snap);
        let mut text = String::new();
        for row in 0..snap.rows {
            for col in 0..snap.cols {
                text.push(snap.cell(row, col).ch);
            }
            text.push('\n');
        }
        text
    };

    let hits = session.search("row-260-");
    assert!(!hits.is_empty(), "row-260 should be in scrollback");
    session.scroll_to_absolute_line(hits[0].line as i64);
    let text = viewport(&session, &mut snap);
    assert!(
        text.lines().next().unwrap_or_default().contains("row-260"),
        "scrolled viewport should show row-260 at the top: {text}"
    );

    for cols in [36u16, 42, 48, 54, 60] {
        session.resize(cols, 6);
        let text = viewport(&session, &mut snap);
        assert!(
            text.lines().next().unwrap_or_default().contains("row-260"),
            "widening to {cols} must keep row-260 at the viewport top: {text}"
        );
    }
}

#[test]
fn search_lowercase_length_change_does_not_panic() {
    // İ lowercases to i̇ (byte growth); the snapshot haystack path must
    // not slice by byte offsets that no longer align with chars.
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 6,
        command: Some("printf 'İ marker\n'".to_string()),
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        let hits = session.search("marker");
        if !hits.is_empty() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("marker not found");
}

#[test]
fn busy_parser_ignores_shell_and_dedupes_commands() {
    let info = parse_busy_output(
        "  100 /bin/zsh\n 101 /usr/local/bin/vite\n 102 vite\n 103 node\n",
        Some(100),
        "/bin/zsh",
    );
    assert!(info.busy);
    assert_eq!(info.commands, ["vite", "node"]);
    assert!(!parse_busy_output("  100 /bin/zsh\n", Some(100), "/bin/zsh").busy);
    let exec = parse_busy_output("  100 omp\n", Some(100), "/bin/zsh");
    assert!(exec.busy);
    assert_eq!(exec.commands, ["omp"]);
}

#[test]
fn busy_parser_distinguishes_login_shell_from_exec_d_shell() {
    // macOS reports the idle login shell with a dash (argv[0]); an exec'd
    // command over the same pid has no dash. `exec fish` previously read
    // as idle because any shell name matched.
    assert!(
        !parse_busy_output("  100 -zsh\n", Some(100), "/bin/zsh").busy,
        "dash-form login shell is idle"
    );
    assert!(
        !parse_busy_output("  100 -/bin/zsh\n", Some(100), "/bin/zsh").busy,
        "dash-path login shell is idle"
    );
    let exec_fish = parse_busy_output("  100 fish\n", Some(100), "/bin/zsh");
    assert!(exec_fish.busy, "exec'd fish over the shell pid is busy");
    assert_eq!(exec_fish.commands, ["fish"]);
    // A plain configured-shell name stays idle (non-login spawn forms).
    assert!(!parse_busy_output("  100 /bin/zsh\n", Some(100), "/bin/zsh").busy);
    // macOS 15 `ps` can report the shell as `(bash)`, sometimes under a
    // pid other than the one recorded at spawn.
    let paren = parse_busy_output("  100 (bash)\n", Some(100), "/bin/bash");
    assert!(!paren.busy, "parenthesised shell is idle: {paren:?}");
    let reexec = parse_busy_output("  200 (bash)\n", Some(100), "/bin/bash");
    assert!(!reexec.busy, "shell matches by name, not pid: {reexec:?}");
    // Documented residual: `exec zsh` over a zsh session is
    // indistinguishable from the idle prompt by `ps` alone.
    assert!(!parse_busy_output("  100 zsh\n", Some(100), "/bin/zsh").busy);
}

#[test]
fn busy_probe_batches_distinct_ttys() {
    let mut busy_options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 60,
        rows: 6,
        command: Some("sleep 30".to_string()),
        ..Default::default()
    };
    busy_options.scrollback = 32;
    let busy = spawn(busy_options).unwrap();
    let mut idle_options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 60,
        rows: 6,
        ..Default::default()
    };
    idle_options.scrollback = 32;
    let idle = spawn(idle_options).unwrap();
    let targets = [busy.busy_target(), idle.busy_target()];
    // Wait for the *exec'd command*, not merely "busy": a login shell can
    // spawn transient children while sourcing dotfiles, and any of those
    // legitimately counts as a command for one probe round.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let infos = loop {
        let probed = probe_busy_many(&targets);
        let saw_sleep = probed
            .first()
            .is_some_and(|info| info.commands.iter().any(|command| command == "sleep"));
        if saw_sleep {
            break probed;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "sleep was never reported on the busy tty: {probed:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(infos.len(), 2);
    assert!(infos[0].busy, "exec'd sleep must be busy: {infos:?}");
    // The idle pane's shell may still be sourcing dotfiles while the busy
    // one is checked; wait for it to settle.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let idle_info = probe_busy_many(&targets).swap_remove(1);
        if !idle_info.busy {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "idle shell never settled: {idle_info:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    busy.kill();
    idle.kill();
}

#[test]
fn search_finds_text_in_scrollback() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 60,
        rows: 6,
        command: Some(
            "for i in 1 2 3 4 5 6 7 8; do echo line-$i; done; echo marker-xyz".to_string(),
        ),
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        let hits = session.search("marker-xyz");
        if !hits.is_empty() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("marker not found");
}

fn test_image(bytes: usize, age_secs: u64) -> rio_vt::ansi::graphics::StoredImage {
    rio_vt::ansi::graphics::StoredImage {
        data: rio_graphics::GraphicData {
            id: rio_graphics::GraphicId(1),
            width: 1,
            height: 1,
            color_type: rio_graphics::ColorType::Rgba,
            pixels: vec![0; bytes],
            is_opaque: true,
            resize: None,
            display_width: None,
            display_height: None,
            transmit_time: rio_vt::time::Instant::now(),
        },
        transmission_time: rio_vt::time::Instant::now() - std::time::Duration::from_secs(age_secs),
    }
}

fn test_virtual_placement(image_id: u32) -> rio_vt::ansi::graphics::VirtualPlacement {
    rio_vt::ansi::graphics::VirtualPlacement {
        image_id,
        placement_id: 1,
        columns: 1,
        rows: 1,
        x: 0,
        y: 0,
        width: 0,
        height: 0,
    }
}

#[test]
fn graphics_trim_keeps_visible_and_recent_images() {
    let mut graphics = Graphics::default();
    graphics.kitty_images.insert(1, test_image(60_000, 10));
    graphics
        .kitty_virtual_placements
        .insert((1, 1), test_virtual_placement(1));
    graphics.kitty_images.insert(2, test_image(60_000, 10));
    graphics.total_bytes = 120_000;

    trim_graphics_to_soft(&mut graphics, 100_000);
    assert!(graphics.kitty_images.contains_key(&1));
    assert!(!graphics.kitty_images.contains_key(&2));
    assert!(graphics.total_bytes <= 100_000);

    // A just-transmitted image with no placement yet must survive a
    // snapshot between transmission and placement.
    graphics.kitty_images.insert(2, test_image(60_000, 0));
    graphics.total_bytes = 120_000;
    trim_graphics_to_soft(&mut graphics, 100_000);
    assert!(graphics.kitty_images.contains_key(&1));
    assert!(graphics.kitty_images.contains_key(&2));
}

#[test]
fn graphics_trim_does_not_overshoot_into_visible_images() {
    let mut graphics = Graphics::default();
    graphics.kitty_images.insert(1, test_image(100_000, 10));
    graphics
        .kitty_virtual_placements
        .insert((1, 1), test_virtual_placement(1));
    graphics.kitty_images.insert(2, test_image(30_000, 10));
    graphics.kitty_images.insert(3, test_image(30_000, 10));
    graphics.total_bytes = 160_000;

    trim_graphics_to_soft(&mut graphics, 110_000);
    assert!(
        graphics.kitty_images.contains_key(&1),
        "the visible image must survive trimming"
    );
    assert!(graphics.total_bytes <= 110_000);
}

#[test]
fn graphics_trim_leaves_visible_images_over_the_soft_target() {
    let mut graphics = Graphics::default();
    graphics.kitty_images.insert(1, test_image(120_000, 10));
    graphics
        .kitty_virtual_placements
        .insert((1, 1), test_virtual_placement(1));
    graphics.total_bytes = 120_000;

    trim_graphics_to_soft(&mut graphics, 100_000);
    assert!(graphics.kitty_images.contains_key(&1));
    assert_eq!(graphics.total_bytes, 120_000);
}

fn snapshot_text(snap: &Snapshot) -> String {
    let mut text = String::new();
    for row in 0..snap.rows {
        for col in 0..snap.cols {
            let ch = snap.cell(row, col).ch;
            text.push(if ch == '\0' { ' ' } else { ch });
        }
        text.push('\n');
    }
    text
}

/// Viewport-relative grid line of a search hit for the given snapshot.
fn hit_line(snap: &Snapshot, hit: &TerminalMatch) -> i64 {
    hit.line as i64 - snap.absolute_base
}

/// Whether a hit points into the cold tier (older than the oldest hot row).
fn hit_is_cold(snap: &Snapshot, hit: &TerminalMatch) -> bool {
    (hit.line as i64) < snap.absolute_base - snap.hot_history_size as i64
}

fn wait_until(mut predicate: impl FnMut() -> bool, duration: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + duration;
    while std::time::Instant::now() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    false
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let value = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for index in 0..4 {
            if index <= chunk.len() {
                let bits = (value >> (18 - 6 * index)) & 0x3f;
                out.push(ALPHABET[bits as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn kitty_apc(action: &str, id: u32, width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    kitty_apc_extra(action, id, width, height, pixels, "")
}

fn kitty_apc_extra(
    action: &str,
    id: u32,
    width: u32,
    height: u32,
    pixels: &[u8],
    extra: &str,
) -> Vec<u8> {
    let payload = base64(pixels);
    // `q=2` silences the terminal's reply so the echo session used by the
    // tests cannot bounce responses back and forth.
    format!("\x1b_Ga={action}{extra},q=2,f=32,s={width},v={height},i={id};{payload}\x1b\\")
        .into_bytes()
}

/// Wait until `cat` is actually echoing, so protocol sequences written by
/// the test are processed exactly once.
fn await_echo(session: &Session, snap: &mut Snapshot) {
    let ready = wait_until(
        || {
            session.write(b"LZREADY");
            session.snapshot_into(snap);
            snapshot_text(snap).contains("LZREADY")
        },
        std::time::Duration::from_secs(6),
    );
    assert!(ready, "echo session never became ready");
    // `LZREADY` has no newline: in canonical mode it can be echoed locally
    // before `stty raw -echo` runs. Give the shell a moment to apply the raw
    // line discipline so later writes are not echoed twice.
    std::thread::sleep(std::time::Duration::from_millis(100));
}

#[test]
fn cold_spool_extends_history_and_rehydrates() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 8,
        command: Some("for i in $(seq 1 2000); do echo row-$i; done".to_string()),
        // Small hot budget so most history has to live on disk.
        scrollback: 32,
        cold_lines: 10_000,
        cold_bytes: 8 << 20,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let mut snap = Snapshot::default();
    let done = wait_until(
        || {
            session.snapshot_into(&mut snap);
            snap.cold_lines > 1_500
                && session
                    .search("row-2000")
                    .iter()
                    .any(|m| hit_line(&snap, m) >= 0)
        },
        std::time::Duration::from_secs(15),
    );
    assert!(
        done,
        "spooled history did not fill: {:?}",
        session.history_stats()
    );

    let stats = session.history_stats();
    // Hot memory plateaus at the configured budget; the rest is on disk.
    assert!(stats.hot_lines <= 32, "hot lines grew: {stats:?}");
    assert!(
        snap.hot_history_size <= 32,
        "snapshot hot lines grew: {stats:?}"
    );
    assert!(stats.cold_lines > 1_500, "cold lines missing: {stats:?}");
    assert!(stats.cold_bytes > 0, "cold bytes missing: {stats:?}");
    assert!(stats.total_lines >= 1_990, "history lost: {stats:?}");
    assert!(session.cold_path().is_some_and(|path| path.exists()));

    // Search sees the cold rows: their absolute id is older than the hot
    // window's oldest row.
    let hits = session.search("row-1500");
    let cold_hit = hits
        .iter()
        .find(|hit| hit_is_cold(&snap, hit))
        .unwrap_or_else(|| {
            panic!(
                "expected a cold hit, got {hits:?} (base = {})",
                snap.absolute_base
            )
        })
        .to_owned();
    // Jumping to a cold hit places that row at the top of the viewport.
    session.scroll_to_absolute_line(cold_hit.line as i64);
    session.snapshot_into(&mut snap);
    let landed = snapshot_text(&snap);
    assert!(
        landed.starts_with("row-1500"),
        "cold hit navigation landed on: {landed:?}"
    );

    // Scrolling to the top rehydrates the oldest page from disk.
    session.scroll_top();
    session.snapshot_into(&mut snap);
    assert!(snap.display_offset > snap.hot_history_size);
    assert_eq!(snap.cold_lines, stats.cold_lines);
    let text = snapshot_text(&snap);
    assert!(
        text.starts_with("row-1"),
        "cold page not rehydrated: {text:?}"
    );
    session.scroll_bottom();
    session.snapshot_into(&mut snap);
    assert_eq!(snap.display_offset, 0);
    assert!(snapshot_text(&snap).contains("row-2000"));

    // Explicit clear drops both tiers.
    session.clear_scrollback();
    assert_eq!(session.history_stats().cold_lines, 0);
    let mut snap = Snapshot::default();
    session.snapshot_into(&mut snap);
    assert_eq!(snap.history_size, 0);
}

#[test]
fn cold_spool_file_is_removed_on_close() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 30,
        rows: 4,
        command: Some("for i in $(seq 1 400); do echo row-$i; done".to_string()),
        scrollback: 16,
        cold_lines: 10_000,
        cold_bytes: 8 << 20,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    assert!(
        wait_until(
            || session.history_stats().cold_lines > 0,
            std::time::Duration::from_secs(10)
        ),
        "nothing was spooled"
    );
    let path = session.cold_path().expect("spool enabled");
    assert!(path.exists());
    drop(session);
    // The reader thread owns a clone of the spool, so the file disappears
    // when that thread notices the cancel flag and exits, not when
    // `drop` returns. Wait for it instead of racing the teardown.
    assert!(
        wait_until(|| !path.exists(), std::time::Duration::from_secs(10)),
        "closing the session must delete the spool"
    );
}

fn echo_session(rows: u16) -> Session {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows,
        command: Some("stty raw -echo; cat".to_string()),
        ..Default::default()
    };
    spawn(options).expect("spawn")
}

#[test]
fn scrolled_viewport_stays_pinned_while_output_continues() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 8,
        command: Some("stty raw -echo; cat".to_string()),
        // Force most of the history onto disk so the pin spans tiers.
        scrollback: 32,
        cold_lines: 10_000,
        cold_bytes: 8 << 20,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let mut snap = Snapshot::default();
    await_echo(&session, &mut snap);

    let mut blob = String::new();
    for line in 1..=200 {
        blob.push_str(&format!("row-{line}\r\n"));
    }
    session.write(blob.as_bytes());
    let arrived = wait_until(
        || {
            session.snapshot_into(&mut snap);
            session
                .search("row-200")
                .iter()
                .any(|hit| hit_line(&snap, hit) >= -(snap.rows as i64))
        },
        std::time::Duration::from_secs(10),
    );
    assert!(
        arrived,
        "no row-200: hits={:?} text={:?} stats={:?}",
        session.search("row-200"),
        snapshot_text(&snap),
        session.history_stats()
    );

    session.scroll_delta(40);
    session.snapshot_into(&mut snap);
    assert_eq!(snap.display_offset, 40);
    let pinned = snapshot_text(&snap);
    let first_line = pinned.lines().next().unwrap_or("").to_string();
    assert!(first_line.starts_with("row-"), "pinned line: {pinned:?}");

    let mut more = String::new();
    for line in 201..=300 {
        more.push_str(&format!("row-{line}\r\n"));
    }
    session.write(more.as_bytes());
    assert!(wait_until(
        || {
            session.snapshot_into(&mut snap);
            session
                .search("row-300")
                .iter()
                .any(|hit| hit_line(&snap, hit) >= -(snap.rows as i64))
        },
        std::time::Duration::from_secs(10)
    ));
    // The predicate's snapshot may predate the reader that made the hit
    // visible; refresh before asserting on the mirrored offset.
    session.snapshot_into(&mut snap);
    assert!(
        snap.display_offset > 40,
        "the viewport must follow the history growth: {}",
        snap.display_offset
    );
    assert_eq!(
        snapshot_text(&snap).lines().next().unwrap_or(""),
        first_line,
        "a scrolled viewport must stay pinned to its content"
    );
    assert!(session.history_stats().cold_lines > 0);
}

#[test]
fn kitty_png_payload_decodes() {
    let session = echo_session(4);
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer
            .write_image_data(&[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ])
            .expect("png data");
    }
    let mut sequence = format!("\x1b_Ga=t,f=100,q=2,i=9;{}\x1b\\", base64(&png)).into_bytes();
    sequence.extend_from_slice(b"\x1b_Ga=p,U=1,i=9,p=1,c=2,r=1,q=2\x1b\\");
    sequence.extend_from_slice(b"\x1b[38;2;0;0;9m\x1b[58;2;0;0;1m");
    sequence
        .extend_from_slice(rio_vt::ansi::kitty_virtual::encode_placeholder(0, 0, None).as_bytes());
    sequence
        .extend_from_slice(rio_vt::ansi::kitty_virtual::encode_placeholder(0, 1, None).as_bytes());
    sequence.extend_from_slice(b"\x1b[0m");
    session.write(&sequence);
    let mut updates = Vec::new();
    let mut snap = Snapshot::default();
    let received = wait_until(
        || {
            updates.extend(session.take_graphics_updates());
            session.snapshot_into(&mut snap);
            updates.iter().any(|image| image.id == 9) && !snap.virtual_graphics.is_empty()
        },
        std::time::Duration::from_secs(6),
    );
    assert!(
        received,
        "png image / virtual run missing: images={:?} runs={} text={:?}",
        snap.graphics_images,
        snap.virtual_graphics.len(),
        snapshot_text(&snap)
    );
}

#[test]
fn kitty_virtual_placeholders_resolve_to_runs() {
    let session = echo_session(4);
    session.set_cell_size(8.0, 16.0);
    let pixels = vec![0xffu8; 16];
    let mut seq = kitty_apc("t", 7, 2, 2, &pixels);
    seq.extend_from_slice(b"\x1b_Ga=p,U=1,i=7,p=1,c=2,r=1,q=2\x1b\\");
    seq.extend_from_slice(b"\x1b[38;2;0;0;7m\x1b[58;2;0;0;1m");
    seq.extend_from_slice(rio_vt::ansi::kitty_virtual::encode_placeholder(0, 0, None).as_bytes());
    seq.extend_from_slice(rio_vt::ansi::kitty_virtual::encode_placeholder(0, 1, None).as_bytes());
    seq.extend_from_slice(b"\x1b[0m");
    session.write(&seq);
    let mut snap = Snapshot::default();
    let found = wait_until(
        || {
            session.snapshot_into(&mut snap);
            !snap.virtual_graphics.is_empty()
        },
        std::time::Duration::from_secs(6),
    );
    assert!(
        found,
        "no virtual runs: images={:?} text={:?}",
        snap.graphics_images,
        snapshot_text(&snap)
    );
    let run = &snap.virtual_graphics[0];
    assert_eq!(run.image_id, 7);
    assert!(run.columns > 0.0 && run.rows > 0.0);
    assert_eq!(run.source_uv, [0.0, 0.0, 1.0, 1.0]);
}

#[test]
fn kitty_graphics_are_parsed_placed_and_deleted() {
    let session = echo_session(10);
    session.set_cell_size(8.0, 16.0);
    let pixels = vec![
        0xff, 0x00, 0x00, 0xff, 0x00, 0xff, 0x00, 0xff, //
        0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    ];
    // An explicit placement id makes a retransmission replace the same
    // placement instead of stacking another one (rio allocates a fresh
    // internal id for `p=0`).
    let sequence = kitty_apc_extra("T", 7, 2, 2, &pixels, ",p=1");
    let mut updates = Vec::new();
    let received = wait_until(
        || {
            session.write(&sequence);
            updates.extend(session.take_graphics_updates());
            updates.iter().any(|image| image.id == 7)
        },
        std::time::Duration::from_secs(6),
    );
    assert!(received, "kitty image was not decoded");
    let image = updates.iter().find(|image| image.id == 7).expect("image 7");
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(image.rgba.len(), 16);
    assert_eq!(&image.rgba[..4], &pixels[..4]);

    let mut snap = Snapshot::default();
    session.snapshot_into(&mut snap);
    let placement = snap
        .graphics
        .iter()
        .find(|placement| placement.image_id == 7)
        .expect("placement for image 7");
    assert!(placement.columns >= 1 && placement.rows >= 1);
    assert_eq!(placement.source, (0, 0, 0, 0));
    assert!(snap.graphics_images.contains(&7));

    // A second image with a higher z-index is painted on top.
    let second = vec![0x40u8; 16];
    let received = wait_until(
        || {
            session.write(&kitty_apc_extra("T", 8, 2, 2, &second, ",p=2,z=5"));
            session.snapshot_into(&mut snap);
            snap.graphics_images.contains(&8)
        },
        std::time::Duration::from_secs(6),
    );
    assert!(received, "second image missing: {:?}", snap.graphics_images);
    let z_order: Vec<i32> = snap
        .graphics
        .iter()
        .map(|placement| placement.z_index)
        .collect();
    assert_eq!(z_order, vec![0, 5], "placements must be z-ordered");

    // `d=A` (uppercase) drops every placement *and* the image data.
    session.write(b"\x1b_Ga=d,d=A\x1b\\");
    let deleted = wait_until(
        || {
            session.snapshot_into(&mut snap);
            snap.graphics_images.is_empty() && snap.graphics.is_empty()
        },
        std::time::Duration::from_secs(6),
    );
    assert!(deleted, "images were not deleted");
}

#[test]
fn kitty_graphics_reject_undecodable_png_payloads_safely() {
    let session = echo_session(8);
    session.set_cell_size(8.0, 16.0);
    let mut snap = Snapshot::default();
    await_echo(&session, &mut snap);
    // `f=100` is the PNG format code; without the `graphics` feature this
    // payload cannot be decoded, so drop the request without wedging the
    // parser.
    let apc = format!(
        "\x1b_Ga=T,q=2,f=100,i=22;{}\x1b\\",
        base64(b"definitely not a png")
    );
    session.write(apc.as_bytes());

    // A raw image sent afterwards still decodes, proving the parser and
    // the graphics state survived.
    let pixels = vec![0x7fu8; 16];
    session.write(&kitty_apc_extra("T", 23, 2, 2, &pixels, ",p=1"));
    let mut images = Vec::new();
    let recovered = wait_until(
        || {
            images.extend(session.take_graphics_updates());
            images.iter().any(|image| image.id == 23)
        },
        std::time::Duration::from_secs(6),
    );
    assert!(recovered, "session stopped parsing after a bad png payload");
    session.snapshot_into(&mut snap);
    assert!(snap.graphics_images.contains(&23));
    assert!(!snap.graphics_images.contains(&22));
}

#[test]
fn kitty_graphics_chunked_transmission_is_reassembled() {
    let session = echo_session(8);
    session.set_cell_size(8.0, 16.0);
    let mut snap = Snapshot::default();
    await_echo(&session, &mut snap);

    let pixels: Vec<u8> = (0..16u8).map(|value| value.wrapping_mul(16)).collect();
    let payload = base64(&pixels);
    let (head, tail) = payload.split_at(payload.len() / 2);
    // First chunk: `m=1` keeps the accumulator open. The continuation
    // repeats the id and omits the transmission metadata.
    let first = format!("\x1b_Ga=T,m=1,q=2,f=32,s=2,v=2,i=11;{head}\x1b\\");
    let second = format!("\x1b_Gm=0,q=2,i=11;{tail}\x1b\\");
    session.write(first.as_bytes());
    session.write(second.as_bytes());

    let mut images = Vec::new();
    let received = wait_until(
        || {
            images.extend(session.take_graphics_updates());
            images.iter().any(|image| image.id == 11)
        },
        std::time::Duration::from_secs(6),
    );
    assert!(received, "chunked image was not reassembled");
    let image = images
        .iter()
        .find(|image| image.id == 11)
        .expect("image 11");
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(image.rgba.as_ref(), pixels.as_slice());
}

#[test]
fn kitty_graphics_ignore_oversized_images() {
    let session = echo_session(8);
    session.set_cell_size(8.0, 16.0);
    // 20000 columns exceeds the protocol's 10000 limit.
    let oversized = b"\x1b_Ga=T,f=32,s=20000,v=2,i=9;AAAA\x1b\\";
    let mut snap = Snapshot::default();
    let ignored = wait_until(
        || {
            session.write(oversized);
            session.snapshot_into(&mut snap);
            !snap.graphics_images.contains(&9)
        },
        std::time::Duration::from_secs(3),
    );
    assert!(ignored);
    // A malformed command must not wedge the parser either.
    session.write(b"\x1b_Gnot-a-command\x1b\\");
    assert!(wait_until(
        || {
            session.snapshot_into(&mut snap);
            snap.rows > 0 && !snap.graphics_images.contains(&9)
        },
        std::time::Duration::from_secs(2)
    ));
}

#[test]
fn kitty_graphics_cache_is_bounded_by_the_byte_cap() {
    let dir = tempfile::tempdir().expect("tempdir");
    let first_path = dir.path().join("first.apc");
    let second_path = dir.path().join("second.apc");
    // Two 200x200 RGBA images are 160 KB each, more than the 256 KB cap.
    std::fs::write(
        &first_path,
        kitty_apc("T", 1, 200, 200, &vec![0x10u8; 200 * 200 * 4]),
    )
    .expect("write");
    std::fs::write(
        &second_path,
        kitty_apc("T", 2, 200, 200, &vec![0x20u8; 200 * 200 * 4]),
    )
    .expect("write");
    let options = SpawnOptions {
        cwd: dir.path().to_path_buf(),
        cols: 40,
        rows: 8,
        command: Some(format!(
            "cat '{}' '{}'",
            first_path.display(),
            second_path.display()
        )),
        graphics_bytes: 256 * 1024,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    session.set_cell_size(8.0, 16.0);
    let mut snap = Snapshot::default();
    let bounded = wait_until(
        || {
            let _ = session.take_graphics_updates();
            session.snapshot_into(&mut snap);
            snap.graphics_images.contains(&2)
        },
        std::time::Duration::from_secs(10),
    );
    assert!(bounded, "second image missing: {:?}", snap.graphics_images);
    // Visible placements are protected above the soft target; both
    // images stay until the hard cap (4x the soft target) is reached.
    assert!(
        snap.graphics_images.contains(&1),
        "visible image should not be evicted: {:?}",
        snap.graphics_images
    );
    let total: usize = snap.graphics_images.len() * 200 * 200 * 4;
    assert!(total <= 4 * 256 * 1024);
}

#[test]
fn pending_graphics_queue_is_bounded_when_never_drained() {
    // A background console never drains `take_graphics_updates`, so the
    // pending queue caps itself at the session's graphics budget.
    let dir = tempfile::tempdir().expect("tempdir");
    let mut files = Vec::new();
    for index in 1..=10u32 {
        let path = dir.path().join(format!("img{index}.apc"));
        std::fs::write(
            &path,
            kitty_apc("T", index, 200, 200, &vec![index as u8; 200 * 200 * 4]),
        )
        .expect("write");
        files.push(path);
    }
    let mut command = String::from("cat");
    for path in &files {
        command.push_str(&format!(" '{}'", path.display()));
    }
    let options = SpawnOptions {
        cwd: dir.path().to_path_buf(),
        cols: 40,
        rows: 8,
        command: Some(command),
        graphics_bytes: 256 * 1024,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    session.set_cell_size(8.0, 16.0);
    let mut snap = Snapshot::default();
    let parsed = wait_until(
        || {
            session.snapshot_into(&mut snap);
            snap.graphics_images.contains(&10)
        },
        std::time::Duration::from_secs(10),
    );
    assert!(
        parsed,
        "tenth image never parsed: {:?}",
        snap.graphics_images
    );
    // The pending queue holds at most one budget of the newest payloads.
    let taken = session.take_graphics_updates();
    let total: usize = taken.iter().map(|image| image.rgba.len()).sum();
    assert!(
        total <= 256 * 1024,
        "pending queue exceeded the budget: {} bytes in {} images",
        total,
        taken.len()
    );
    assert!(
        !taken.is_empty(),
        "the newest image must still be delivered"
    );
}

#[test]
fn keyboard_protocol_stack_and_modify_other_keys_are_parsed() {
    let session = echo_session(8);
    let mut snap = Snapshot::default();
    await_echo(&session, &mut snap);
    session.write(b"\x1b[>1u");
    assert!(wait_until(
        || session.modes().kitty.bits() == 1,
        std::time::Duration::from_secs(5)
    ));
    let modes = session.modes();
    assert!(modes.kitty_keyboard);
    assert_eq!(
        crate::input::encode_key(
            crate::input::KeyStroke::plain(crate::input::TerminalKey::Char('a'))
                .with_event(crate::input::KeyEvent::Release),
            &modes
        ),
        None,
        "release needs the event-types flag"
    );

    session.write(b"\x1b[>3u");
    assert!(wait_until(
        || session.modes().kitty.bits() == 3,
        std::time::Duration::from_secs(5)
    ));
    let modes = session.modes();
    let release = crate::input::KeyStroke::plain(crate::input::TerminalKey::Char('a'))
        .with_event(crate::input::KeyEvent::Release);
    assert_eq!(
        crate::input::encode_key(release, &modes).expect("encoded"),
        b"\x1b[97;1:3u".to_vec()
    );

    session.write(b"\x1b[<u");
    assert!(wait_until(
        || session.modes().kitty.bits() == 1,
        std::time::Duration::from_secs(5)
    ));
    session.write(b"\x1b[<u");
    assert!(wait_until(
        || !session.modes().kitty.is_active(),
        std::time::Duration::from_secs(5)
    ));

    session.write(b"\x1b[>4;2m");
    assert!(wait_until(
        || session.modes().modify_other_keys == 2,
        std::time::Duration::from_secs(5)
    ));
    let modes = session.modes();
    let ctrl_enter = crate::input::KeyStroke {
        key: crate::input::TerminalKey::Enter,
        ctrl: true,
        alt: false,
        shift: false,
        event: crate::input::KeyEvent::Press,
    };
    assert_eq!(
        crate::input::encode_key(ctrl_enter, &modes).expect("encoded"),
        b"\x1b[27;5;13~".to_vec()
    );
    session.write(b"\x1b[>4m");
    assert!(wait_until(
        || session.modes().modify_other_keys == 0,
        std::time::Duration::from_secs(5)
    ));
}

#[test]
fn alt_screen_does_not_rewind_or_clear_cold_history() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 6,
        command: Some(
            "for i in $(seq 1 600); do echo pre-$i; done; \
             printf '\\033[?1049h'; for i in $(seq 1 300); do echo alt-$i; done; \
             printf '\\033[?1049l'; echo POST-MARKER; sleep 30"
                .to_string(),
        ),
        scrollback: 24,
        cold_lines: 10_000,
        cold_bytes: 8 << 20,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let mut snap = Snapshot::default();
    assert!(
        wait_until(
            || {
                session.snapshot_into(&mut snap);
                session
                    .search("POST-MARKER")
                    .iter()
                    .any(|hit| hit_line(&snap, hit) >= 0)
                    && snap.cold_lines > 100
            },
            std::time::Duration::from_secs(15)
        ),
        "alt screen round trip did not finish: {:?}",
        session.history_stats()
    );
    let before = session.history_stats();
    assert!(before.cold_lines > 100, "no cold history: {before:?}");
    let pre = session.search("pre-100");
    assert!(
        pre.iter().any(|hit| hit_is_cold(&snap, hit)),
        "pre-alt rows must survive the screen swap: {pre:?}"
    );
    assert!(
        !session
            .search("alt-250")
            .iter()
            .any(|hit| hit_is_cold(&snap, hit)),
        "alt-screen rows must not be archived into main-screen history"
    );
    assert!(
        session.history_stats().cold_lines >= before.cold_lines,
        "leaving alt screen must not clear the cold store"
    );
    session.clear_scrollback();
    assert_eq!(session.history_stats().cold_lines, 0);
}

#[test]
fn cold_search_matches_hot_smart_case_regex() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 60,
        rows: 6,
        command: Some(
            "printf 'COLD-CASE-MARKER\\n'; for i in $(seq 1 1200); do echo cold-row-$i; done; sleep 20"
                .to_string(),
        ),
        scrollback: 16,
        cold_lines: 10_000,
        cold_bytes: 8 << 20,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let mut snap = Snapshot::default();
    assert!(
        wait_until(
            || {
                session.snapshot_into(&mut snap);
                snap.cold_lines > 500 && !session.search("cold-row-1190").is_empty()
            },
            std::time::Duration::from_secs(15)
        ),
        "cold history did not fill: {:?}",
        session.history_stats()
    );
    let regex_hits = session.search("cold-row-1[0-9]{2}");
    assert!(
        regex_hits.iter().any(|hit| hit_is_cold(&snap, hit)),
        "regex classes must match in the cold tier: {regex_hits:?}"
    );
    let folded = session.search("cold-case-marker");
    assert!(
        folded.iter().any(|hit| hit_is_cold(&snap, hit)),
        "lowercase queries fold case in the cold tier: {folded:?}"
    );
    let sensitive = session.search("cold-case-MARKER");
    assert!(
        sensitive.is_empty(),
        "uppercase queries are case-sensitive in the cold tier: {sensitive:?}"
    );
}

#[test]
fn real_ris_clears_cold_history_but_not_a_csi_c_query() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 6,
        command: Some(
            "for i in $(seq 1 300); do echo before-$i; done; \
             printf '\\033[c'; echo CSI-QUERY-KEPT; sleep 1; \
             printf '\\033c'; echo AFTER-RIS; sleep 20"
                .to_string(),
        ),
        scrollback: 24,
        cold_lines: 10_000,
        cold_bytes: 8 << 20,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let mut snap = Snapshot::default();
    assert!(
        wait_until(
            || {
                session.snapshot_into(&mut snap);
                snap.cold_lines > 100 && !session.search("CSI-QUERY-KEPT").is_empty()
            },
            std::time::Duration::from_secs(15)
        ),
        "rows before the device query were not spooled: {:?}",
        session.history_stats()
    );
    assert!(
        wait_until(
            || !session.search("AFTER-RIS").is_empty(),
            std::time::Duration::from_secs(5)
        ),
        "real RIS output was not observed"
    );
    // The device query `CSI c` must not reset anything: rows before it stay
    // addressable, while the following real RIS drops the cold tier.
    assert_eq!(
        session.history_stats().cold_lines,
        0,
        "stats: {:?}",
        session.history_stats()
    );
    let mut snap = Snapshot::default();
    session.snapshot_into(&mut snap);
    assert_eq!(snap.cold_lines, 0);
}

#[test]
fn scrolled_viewport_keeps_its_distance_when_cold_rows_are_evicted() {
    // A hidden console keeps producing output. The bounded cold tier evicts
    // its oldest rows, so a viewport that keeps counting them outgrows the
    // addressable window and the next snapshot clamps it to the oldest
    // retained row — the console jumps to the top when its project is shown
    // again. The offset must follow the live window instead.
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 6,
        command: Some("stty raw -echo; cat".to_string()),
        scrollback: 16,
        cold_lines: 40,
        cold_bytes: 8 << 20,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let mut snap = Snapshot::default();
    await_echo(&session, &mut snap);

    let mut blob = String::new();
    for line in 1..=100 {
        blob.push_str(&format!("row-{line}\r\n"));
    }
    session.write(blob.as_bytes());
    assert!(wait_until(
        || !session.search("row-100").is_empty(),
        std::time::Duration::from_secs(15)
    ));

    session.scroll_delta(10);
    session.snapshot_into(&mut snap);
    assert_eq!(snap.display_offset, 10);

    // No snapshots in between: the pane belongs to another project.
    let mut more = String::new();
    for line in 101..=400 {
        more.push_str(&format!("row-{line}\r\n"));
    }
    session.write(more.as_bytes());
    assert!(wait_until(
        || !session.search("row-400").is_empty(),
        std::time::Duration::from_secs(15)
    ));

    session.snapshot_into(&mut snap);
    assert!(
        snap.display_offset <= 12,
        "viewport must keep its distance from live output: offset={} history={}",
        snap.display_offset,
        snap.history_size
    );
    let text = snapshot_text(&snap);
    let first = text.lines().next().unwrap_or("");
    assert!(
        first.contains("row-38") || first.contains("row-39"),
        "viewport should show recent history, not the oldest retained row: {first:?}"
    );
}
#[test]
fn grapheme_cells_keep_bold_and_inverse_attributes() {
    let session = echo_session(5);
    let mut snap = Snapshot::default();
    await_echo(&session, &mut snap);
    // `e` + combining acute is stored as a grapheme cell with style bits in
    // the style table; the grapheme branch must merge those bits into attrs.
    session.write(b"\x1b[1;7me\xcc\x81");
    // Wait for the complete cell state, not merely the base character: a
    // partial parse under load can expose the grapheme before its style bits
    // are merged, and the assertions below must see a settled cell.
    let mut found_cell = None;
    let found = wait_until(
        || {
            session.snapshot_into(&mut snap);
            found_cell = (0..snap.rows)
                .flat_map(|row| (0..snap.cols).map(move |col| (row, col)))
                .filter_map(|(row, col)| {
                    let cell = snap.cell(row, col);
                    (cell.ch == 'e'
                        && cell
                            .text
                            .as_deref()
                            .is_some_and(|text| text.contains('\u{301}'))
                        && cell.attrs & ATTR_BOLD != 0
                        && cell.attrs & ATTR_INVERSE != 0)
                        .then(|| cell.clone())
                })
                .next();
            found_cell.is_some()
        },
        std::time::Duration::from_secs(5),
    );
    assert!(
        found,
        "grapheme cell never appeared with its style attrs: {:?}",
        session.history_stats()
    );
    let cell = found_cell.expect("grapheme cell");
    assert!(
        cell.text
            .as_deref()
            .is_some_and(|text| text.contains('\u{301}')),
        "combining mark missing from cell text"
    );
    assert!(
        cell.attrs & ATTR_BOLD != 0 && cell.attrs & ATTR_INVERSE != 0,
        "grapheme lost style attrs: {:#b}",
        cell.attrs
    );
}

#[test]
fn invalid_regex_literal_fallback_keeps_smart_case_in_hot_and_cold() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 60,
        rows: 6,
        command: Some(
            "printf 'MIXED-LITERAL[\\n'; for i in $(seq 1 700); do echo cold-row-$i; done; \
             printf 'mixed-literal[\\nMIXED-LITERAL[\\n'; sleep 20"
                .to_string(),
        ),
        scrollback: 16,
        cold_lines: 10_000,
        cold_bytes: 8 << 20,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let mut snap = Snapshot::default();
    assert!(
        wait_until(
            || {
                session.snapshot_into(&mut snap);
                snap.cold_lines > 200 && session.search("MIXED-LITERAL[").len() >= 2
            },
            std::time::Duration::from_secs(15)
        ),
        "cold tier did not fill: {:?}",
        session.history_stats()
    );
    let sensitive = session.search("MIXED-LITERAL[");
    assert_eq!(
        sensitive.len(),
        2,
        "uppercase literal must stay case-sensitive: {sensitive:?}"
    );
    assert!(
        sensitive.iter().any(|hit| hit_is_cold(&snap, hit)),
        "uppercase literal must also match in cold history: {sensitive:?}"
    );
    let folded = session.search("mixed-literal[");
    assert_eq!(
        folded.len(),
        3,
        "lowercase literal must fold case in both tiers: {folded:?}"
    );
}

#[test]
fn clear_scrollback_in_alt_keeps_main_epoch_and_resumes_cold_archiving() {
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 6,
        command: Some("stty raw -echo; cat".to_string()),
        scrollback: 16,
        cold_bytes: 8 << 20,
        ..Default::default()
    })
    .expect("spawn");
    let mut snap = Snapshot::default();
    await_echo(&session, &mut snap);

    let mut main_rows = String::new();
    for line in 1..=300 {
        main_rows.push_str(&format!("pre-{line}\r\n"));
    }
    session.write(main_rows.as_bytes());
    assert!(
        wait_until(
            || {
                session.snapshot_into(&mut snap);
                session.history_stats().cold_lines > 100
            },
            std::time::Duration::from_secs(15)
        ),
        "main history never reached the cold tier: {:?}",
        session.history_stats()
    );

    session.write(b"\x1b[?1049h");
    assert!(
        wait_until(
            || session.modes().alt_screen,
            std::time::Duration::from_secs(5)
        ),
        "alt screen was not entered"
    );
    session.write(b"ALT-MARKER\r\n");
    assert!(
        wait_until(
            || !session.search("ALT-MARKER").is_empty(),
            std::time::Duration::from_secs(5)
        ),
        "alt screen output missing"
    );
    session.clear_scrollback();
    assert_eq!(session.history_stats().cold_lines, 0);

    session.write(b"\x1b[?1049l");
    assert!(
        wait_until(
            || !session.modes().alt_screen,
            std::time::Duration::from_secs(5)
        ),
        "alt screen was not left"
    );
    let mut fresh_rows = String::new();
    for line in 301..=800 {
        fresh_rows.push_str(&format!("post-{line}\r\n"));
    }
    session.write(fresh_rows.as_bytes());
    let mut cold_hit = None;
    assert!(
        wait_until(
            || {
                session.snapshot_into(&mut snap);
                cold_hit = session
                    .search("post-400")
                    .into_iter()
                    .find(|hit| hit_is_cold(&snap, hit));
                cold_hit.is_some()
            },
            std::time::Duration::from_secs(15)
        ),
        "main screen stopped archiving after the alt clear: {:?}",
        session.history_stats()
    );
    session.scroll_to_absolute_line(cold_hit.expect("cold hit").line as i64);
    session.snapshot_into(&mut snap);
    let landed = snapshot_text(&snap);
    assert!(
        landed.lines().next().unwrap_or("").starts_with("post-400"),
        "cold row ids must stay in the main grid's space: {landed:?}"
    );
    assert!(
        session.search("pre-100").is_empty(),
        "cleared cold rows must not reappear"
    );
}

#[test]
fn narrowing_reflow_spools_every_row_without_id_gaps() {
    // A narrowing reflow can produce far more rows than the ring's
    // `hot_cap + slack` budget. If rio truncates them before they are spooled,
    // `lines_evicted` jumps past `spooled_through` and the scrollback shows
    // blank id gaps; the viewport must also stay on its content.
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 200,
        rows: 10,
        command: Some(
            "awk 'BEGIN{for(i=1;i<=300;i++) printf \"L%03d-%0190d\\n\", i, 0; \
             print \"LAST-MARKER\"}'; sleep 20"
                .to_string(),
        ),
        scrollback: 200,
        cold_lines: 20_000,
        cold_bytes: 64 << 20,
        ..Default::default()
    })
    .expect("spawn");
    let mut snap = Snapshot::default();
    assert!(
        wait_until(
            || !session.search("L150-").is_empty(),
            std::time::Duration::from_secs(10)
        ),
        "output never arrived: {:?}",
        session.history_stats()
    );
    let hit = session
        .search("L150-")
        .into_iter()
        .next()
        .expect("row-150 marker");
    session.scroll_to_absolute_line(hit.line as i64);
    session.snapshot_into(&mut snap);
    assert!(
        snapshot_text(&snap)
            .lines()
            .next()
            .unwrap_or("")
            .starts_with("L150-"),
        "scroll landed on {:?}",
        snapshot_text(&snap)
    );
    let before = session.history_stats();

    session.resize(10, 10);

    {
        let term = session.term.lock();
        let mut spool = session.spool.lock();
        let evicted = term.grid.lines_evicted();
        assert_eq!(
            spool.main.spooled_through, evicted,
            "spool cursor must equal the eviction base"
        );
        let first = spool
            .store
            .as_ref()
            .and_then(|store| store.first_id())
            .unwrap_or(evicted);
        let store = spool.store.as_mut().expect("cold store");
        for id in first..evicted {
            assert!(
                store.get_by_id(id).is_some(),
                "cold row id {id} missing after the narrowing reflow"
            );
        }
    }
    let after = session.history_stats();
    assert!(
        after.total_lines >= before.total_lines,
        "reflow lost history: {before:?} -> {after:?}"
    );
    session.snapshot_into(&mut snap);
    assert!(
        snapshot_text(&snap)
            .lines()
            .next()
            .unwrap_or("")
            .starts_with("L150-"),
        "narrowing moved the viewport off its content: {:?}",
        snapshot_text(&snap)
    );
}

#[test]
fn search_hit_stays_on_content_when_output_arrives_later() {
    // The marker prints first; the rest arrives after the hit was collected,
    // simulating a slow scan racing live output.
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 6,
        command: Some(
            "echo STABLE-MARKER; sleep 0.3; \
             for i in $(seq 0 99); do echo later-$i; done; sleep 20"
                .to_string(),
        ),
        ..Default::default()
    })
    .expect("spawn");
    let mut snap = Snapshot::default();
    assert!(
        wait_until(
            || !session.search("STABLE-MARKER").is_empty(),
            std::time::Duration::from_secs(10)
        ),
        "marker never arrived: {:?}",
        session.history_stats()
    );
    let hit = session.search("STABLE-MARKER")[0];

    assert!(
        wait_until(
            || !session.search("later-99").is_empty(),
            std::time::Duration::from_secs(10)
        ),
        "later output never arrived: {:?}",
        session.history_stats()
    );

    // `hit.line` is a stable absolute id: scrolling to it after more output
    // must still land on the marker, not `output growth` rows away.
    session.scroll_to_absolute_line(hit.line as i64);
    session.snapshot_into(&mut snap);
    assert!(
        snapshot_text(&snap).contains("STABLE-MARKER"),
        "stale hit landed on: {:?}",
        snapshot_text(&snap)
    );
}

#[test]
fn selection_text_covers_rows_scrolled_out_of_view() {
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 30,
        rows: 6,
        command: Some(
            "awk 'BEGIN{for(i=1;i<=200;i++) \
             printf \"SEL-%03d-aaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n\", i}'; sleep 20"
                .to_string(),
        ),
        scrollback: 16,
        cold_lines: 20_000,
        cold_bytes: 32 << 20,
        ..Default::default()
    })
    .expect("spawn");
    assert!(
        wait_until(
            || !session.search("SEL-120").is_empty(),
            std::time::Duration::from_secs(10)
        ),
        "output never arrived: {:?}",
        session.history_stats()
    );
    let first = session.search("SEL-040")[0];
    let last = session.search("SEL-120")[0];
    let start = (first.line as i64, 0);
    let end = (last.line as i64, 10_000);
    let copy = session.selection_text(start, end);
    assert!(
        copy.contains("SEL-040-") && copy.contains("SEL-120-"),
        "selection must include both endpoints: {copy:?}"
    );
    assert!(
        copy.find("SEL-040-") < copy.find("SEL-120-"),
        "selection rows must stay ordered"
    );

    // Scrolling away must not change what the selection copies: it is read
    // from hot + cold history by absolute id, not from the viewport.
    session.scroll_top();
    assert_eq!(session.selection_text(start, end), copy);
    session.scroll_bottom();
}

#[test]
fn parse_slicer_batches_newlines_and_caps_scroll_escape_bursts() {
    let plain = b"line one\nline two\nline three\n".repeat(30); // 870 bytes
    assert_eq!(
        next_parse_slice(&plain, 40, MIN_SPOOL_SLACK),
        plain.len(),
        "plain multi-line text must batch up to PARSE_SLICE instead of splitting per newline"
    );

    let scroll_bomb = b"\x1b[99S".repeat(300); // 1500 bytes, 300 scroll escapes
    let first = next_parse_slice(&scroll_bomb, 40, MIN_SPOOL_SLACK);
    assert!(first < PARSE_SLICE);
    let esc_count = scroll_bomb[..first].iter().filter(|&&b| b == 0x1b).count();
    assert!(
        esc_count * 40 <= MIN_SPOOL_SLACK,
        "chunk escapes ({esc_count} * 40) must fit inside slack ({MIN_SPOOL_SLACK})"
    );
}

#[test]
fn terminate_after_child_is_reaped_does_not_signal_a_recycled_pid() {
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 6,
        command: Some("true".to_string()),
        ..Default::default()
    })
    .expect("spawn");
    assert!(
        wait_until(
            || !session.is_running() && session.shared.reaped.load(Ordering::SeqCst),
            std::time::Duration::from_secs(5)
        ),
        "child was never reaped: running={} stats={:?}",
        session.is_running(),
        session.history_stats()
    );
    // A second terminate must not address the reaped pid.
    session.kill();
    assert!(session.exit_code().is_some());
}

#[test]
fn kill_terminates_a_running_shell() {
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 6,
        command: Some("sleep 30".to_string()),
        ..Default::default()
    })
    .expect("spawn");
    session.kill();
    assert!(
        wait_until(|| !session.is_running(), std::time::Duration::from_secs(5)),
        "kill did not terminate the running shell"
    );
}

/// Build a parser grid with `lines` history rows, without a pty or threads.
fn synthetic_grid(
    lines: usize,
    cols: usize,
) -> (Arc<FairMutex<Crosswords<Proxy>>>, Arc<Mutex<SpoolState>>) {
    let (writer, _rx) = crossbeam_channel::unbounded::<Vec<u8>>();
    let shared = Arc::new(Shared {
        title: Mutex::new(None),
        bell: AtomicU32::new(0),
        running: AtomicBool::new(true),
        reaped: AtomicBool::new(false),
        exit_code: AtomicI32::new(i32::MIN),
        last_output_ms: AtomicU64::new(0),
        last_input_ms: AtomicU64::new(0),
        last_resize_ms: AtomicU64::new(0),
        last_notify_ms: AtomicU64::new(0),
        pending_notify: AtomicBool::new(false),
        wake: AtomicU64::new(0),
        size: Mutex::new((cols as u16, 8)),
        view_offset: AtomicUsize::new(0),
        graphics: Mutex::new(GraphicsQueue::default()),
        graphics_soft_limit: 1 << 20,
        graphics_queue_bytes: 1 << 20,
        notifier: None,
    });
    let proxy = Proxy { shared, writer };
    let hot_cap = lines + 64;
    let mut term = Crosswords::new(
        CrosswordsSize::new(cols, 8),
        RioCursorShape::Block,
        proxy,
        *WINDOW_ID,
        ROUTE_ID,
        hot_cap + PARSE_SLICE,
    );
    let mut processor = Processor::default();
    let view = AtomicUsize::new(0);
    let mut spool = SpoolState {
        store: None,
        main: ScreenEpoch::default(),
        alt: ScreenEpoch::default(),
        in_alt: false,
        hot_cap,
        slack: PARSE_SLICE,
    };
    for line in 0..lines {
        let total_before = term.grid.lines_evicted() + term.history_size() as u64;
        processor.advance(&mut term, format!("line-{line:06}-abcdefghij\n").as_bytes());
        spool_scrollback(&mut term, &mut spool, &view, Some(total_before));
    }
    (Arc::new(FairMutex::new(term)), Arc::new(Mutex::new(spool)))
}

#[test]
fn cancelled_no_match_search_stops_before_scanning_history() {
    let (term, spool) = synthetic_grid(100_000, 10);
    let cancel = Arc::new(AtomicBool::new(true));
    let started = std::time::Instant::now();
    let hits = super::search::search_all(&term, &spool, "no-such-needle", &cancel);
    assert!(hits.is_empty());
    assert!(
        started.elapsed() < std::time::Duration::from_millis(100),
        "cancelled scan kept running: {:?}",
        started.elapsed()
    );
}

#[test]
fn no_match_search_releases_the_grid_lock_between_chunks() {
    let (term, spool) = synthetic_grid(100_000, 10);
    let cancel = Arc::new(AtomicBool::new(false));
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let worker_term = term.clone();
    let worker_spool = spool.clone();
    let worker_cancel = cancel.clone();
    let handle = std::thread::spawn(move || {
        let _ = go_rx.recv();
        super::search::search_all(
            &worker_term,
            &worker_spool,
            "no-such-needle",
            &worker_cancel,
        )
    });
    go_tx.send(()).expect("start");
    let mut worst = std::time::Duration::ZERO;
    let mut samples = 0usize;
    while !handle.is_finished() {
        let wait_started = std::time::Instant::now();
        drop(term.lock());
        worst = worst.max(wait_started.elapsed());
        samples += 1;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let hits = handle.join().expect("search thread");
    assert!(hits.is_empty());
    assert!(samples > 0, "search finished before any snapshot could run");
    assert!(
        worst < std::time::Duration::from_millis(100),
        "snapshot waited {worst:?} for the search lock"
    );
}

#[test]
fn spawn_guard_kills_and_reaps_the_child_on_early_failure() {
    let pty_system = portable_pty::native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 4,
            cols: 20,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("openpty");
    let mut command = CommandBuilder::new("sleep");
    command.arg("30");
    let child = pair.slave.spawn_command(command).expect("spawn");
    drop(pair.slave);
    let pid = child.process_id().expect("pid");
    let reader_cancel = Arc::new(AtomicBool::new(false));
    let guard = SpawnGuard::new(child, pair.master, reader_cancel.clone());
    drop(guard);
    assert!(reader_cancel.load(Ordering::SeqCst));
    assert!(
        wait_until(
            || !group_is_alive(pid as i32),
            std::time::Duration::from_secs(3)
        ),
        "guard left child pid {pid} alive"
    );
}

#[test]
fn kitty_unresolved_placeholder_reports_pending_image() {
    let session = echo_session(8);
    let mut snap = Snapshot::default();
    await_echo(&session, &mut snap);
    session.set_cell_size(8.0, 16.0);

    // Cells land first; the transmit and the `a=p,U=1` placement follow a
    // frame later, exactly like a client that flushes image data after text.
    let mut cells = b"\x1b[38;2;0;0;7m\x1b[58;2;0;0;1m".to_vec();
    cells.extend_from_slice(rio_vt::ansi::kitty_virtual::encode_placeholder(0, 0, None).as_bytes());
    cells.extend_from_slice(rio_vt::ansi::kitty_virtual::encode_placeholder(0, 1, None).as_bytes());
    cells.extend_from_slice(b"\x1b[0m");
    session.write(&cells);

    let pending = wait_until(
        || {
            session.snapshot_into(&mut snap);
            snap.virtual_pending.contains(&7)
        },
        std::time::Duration::from_secs(6),
    );
    assert!(
        pending,
        "unresolved chip was not reported: pending={:?} runs={:?} images={:?}",
        snap.virtual_pending, snap.virtual_graphics, snap.graphics_images
    );
    assert!(
        snap.virtual_graphics.is_empty(),
        "no placement exists yet, so nothing can be painted: {:?}",
        snap.virtual_graphics
    );

    let pixels = vec![0xffu8; 16];
    let mut seq = kitty_apc("t", 7, 2, 2, &pixels);
    seq.extend_from_slice(b"\x1b_Ga=p,U=1,i=7,p=1,c=2,r=1,q=2\x1b\\");
    session.write(&seq);

    let resolved = wait_until(
        || {
            session.snapshot_into(&mut snap);
            snap.virtual_graphics.iter().any(|run| run.image_id == 7)
        },
        std::time::Duration::from_secs(6),
    );
    assert!(
        resolved,
        "chip never resolved after the pixels arrived: pending={:?} images={:?}",
        snap.virtual_pending, snap.graphics_images
    );
    assert!(!snap.virtual_pending.contains(&7));
}

#[test]
fn kitty_virtual_placeholders_survive_cold_spool() {
    let options = SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 8,
        command: Some("stty raw -echo; cat".to_string()),
        // Small hot budget so the chip row has to live on disk.
        scrollback: 16,
        cold_lines: 2_000,
        cold_bytes: 4 << 20,
        ..Default::default()
    };
    let session = spawn(options).expect("spawn");
    let mut snap = Snapshot::default();
    await_echo(&session, &mut snap);
    session.set_cell_size(8.0, 16.0);

    let pixels = vec![0xffu8; 16];
    let mut seq = kitty_apc("t", 7, 2, 2, &pixels);
    seq.extend_from_slice(b"\x1b_Ga=p,U=1,i=7,p=1,c=2,r=1,q=2\x1b\\");
    seq.extend_from_slice(b"\x1b[38;2;0;0;7m\x1b[58;2;0;0;1m");
    seq.extend_from_slice(rio_vt::ansi::kitty_virtual::encode_placeholder(0, 0, None).as_bytes());
    seq.extend_from_slice(rio_vt::ansi::kitty_virtual::encode_placeholder(0, 1, None).as_bytes());
    seq.extend_from_slice(b"\x1b[0m\r\n");
    session.write(&seq);

    let hot = wait_until(
        || {
            session.snapshot_into(&mut snap);
            snap.virtual_graphics.iter().any(|run| run.image_id == 7)
        },
        std::time::Duration::from_secs(6),
    );
    assert!(
        hot,
        "chip never rendered while hot: runs={:?} images={:?}",
        snap.virtual_graphics, snap.graphics_images
    );

    // Push the chip out of the VT grid into the cold spool.
    for _ in 0..48 {
        session.write(b"cold-row\r\n");
    }
    let spilled = wait_until(
        || {
            session.snapshot_into(&mut snap);
            snap.cold_lines > 0 && snap.virtual_graphics.is_empty()
        },
        std::time::Duration::from_secs(8),
    );
    assert!(
        spilled,
        "history never spilled: cold={} hot={} runs={:?}",
        snap.cold_lines, snap.hot_history_size, snap.virtual_graphics
    );

    session.scroll_top();
    let mut found = None;
    let rebuilt = wait_until(
        || {
            session.snapshot_into(&mut snap);
            found = snap
                .virtual_graphics
                .iter()
                .find(|run| run.image_id == 7 && run.columns > 0.0 && run.rows > 0.0)
                .cloned();
            found.is_some()
        },
        std::time::Duration::from_secs(6),
    );
    assert!(
        rebuilt,
        "cold-spooled chip produced no run: cold={} offset={} images={:?} runs={:?}",
        snap.cold_lines, snap.display_offset, snap.graphics_images, snap.virtual_graphics
    );
}

#[test]
fn widening_after_narrowing_cancels_pending_cold_reflow() {
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 40,
        rows: 4,
        scrollback: 16,
        // Leave enough line budget that an uncancelled narrow reflow would
        // measurably change cold_lines instead of being capped back to 200.
        cold_lines: 2000,
        cold_bytes: 1 << 20,
        command: Some("stty raw -echo; cat".to_string()),
        ..Default::default()
    })
    .expect("spawn");

    // Wait for `cat` before generating cold scrollback rows.
    let mut probe = Snapshot::default();
    assert!(wait_until(
        || {
            session.write(b"READY\r\n");
            session.snapshot_into(&mut probe);
            (0..probe.rows).any(|r| probe.cell(r, 0).ch == 'R')
        },
        std::time::Duration::from_secs(4)
    ));

    // Spill hundreds of wide cold rows so the narrowing reflow worker takes
    // longer than an immediate widen back out.
    let payload = "0123456789abcdefghij0123456789\r\n".repeat(40);
    for _ in 0..8 {
        session.write(payload.as_bytes());
    }
    // Leave short rows in the hot ring so narrowing the hot grid below does
    // not itself spill additional wrapped hot rows into the cold spool.
    session.write("x\r\n".repeat(24).as_bytes());
    // Wait for a trailing marker so every payload byte has reached the grid
    // before sampling cold_lines; otherwise output still in flight changes the
    // count during the resize and makes the assertion racy.
    session.write(b"PAYLOAD-END\r\n");
    assert!(
        wait_until(
            || {
                session.snapshot_into(&mut probe);
                snapshot_text(&probe).contains("PAYLOAD-END")
            },
            std::time::Duration::from_secs(8)
        ),
        "payload was not fully consumed: cold={}",
        probe.cold_lines
    );
    assert!(
        probe.cold_lines >= 120,
        "cold scrollback did not populate: cold={}",
        probe.cold_lines
    );
    let cold_before = probe.cold_lines;

    // Narrow then immediately widen back to 40 cols.
    session.resize(12, 4);
    session.resize(40, 4);

    // Give the reader loop >100ms to poll any uncancelled worker if the bug existed.
    std::thread::sleep(std::time::Duration::from_millis(250));
    session.snapshot_into(&mut probe);
    assert_eq!(
        probe.cold_lines, cold_before,
        "widening back to 40 cols must cancel narrow reflow instead of splitting cold rows"
    );
}

#[test]
fn partial_widen_after_narrowing_reflows_cold_rows_without_truncating() {
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 80,
        rows: 4,
        scrollback: 16,
        cold_lines: 200,
        cold_bytes: 1 << 20,
        command: Some("stty raw -echo; cat".to_string()),
        ..Default::default()
    })
    .expect("spawn");

    let mut probe = Snapshot::default();
    assert!(wait_until(
        || {
            session.write(b"READY\r\n");
            session.snapshot_into(&mut probe);
            (0..probe.rows).any(|r| probe.cell(r, 0).ch == 'R')
        },
        std::time::Duration::from_secs(4)
    ));

    // Write 60-col wide rows into cold storage (40x4 < 60).
    let line = format!("{}TAILMARKER\r\n", "x".repeat(50));
    for _ in 0..8 {
        session.write(line.repeat(20).as_bytes());
    }
    assert!(
        wait_until(
            || {
                session.snapshot_into(&mut probe);
                probe.cold_lines >= 100
            },
            std::time::Duration::from_secs(6)
        ),
        "cold scrollback did not populate: cold={}",
        probe.cold_lines
    );

    // Narrow deeply (80 -> 20) and immediately widen partially (20 -> 30):
    // 30 is wider than 20, yet still narrower than the 60-col cold lines.
    session.resize(20, 4);
    session.resize(30, 4);

    assert!(
        wait_until(
            || {
                session.scroll_top();
                session.snapshot_into(&mut probe);
                (0..probe.rows).any(|r| {
                    let row_str: String = (0..probe.cols).map(|c| probe.cell(r, c).ch).collect();
                    row_str.contains("TAILMARKER")
                })
            },
            std::time::Duration::from_secs(6)
        ),
        "TAILMARKER in cold history must be preserved after 80 -> 20 -> 30 reflow"
    );
}

#[test]
fn exited_session_reflow_notifies_and_adopts_on_snapshot() {
    use std::sync::atomic::AtomicUsize;

    struct FlagNotifier(Arc<AtomicUsize>);
    impl crate::Notifier for FlagNotifier {
        fn notify(&self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let notifications = Arc::new(AtomicUsize::new(0));
    let notifier: Arc<dyn crate::Notifier> = Arc::new(FlagNotifier(notifications.clone()));
    let payload = format!("{}EXITEDTAIL", "a".repeat(50));
    let session = spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 80,
        rows: 4,
        scrollback: 16,
        cold_lines: 200,
        cold_bytes: 1 << 20,
        command: Some(format!(
            "for i in $(seq 1 40); do printf '%s\\n' '{payload}'; done"
        )),
        notifier: Some(notifier),
        ..Default::default()
    })
    .expect("spawn");
    // Wait until exited and cold scrollback populated.
    let mut probe = Snapshot::default();
    assert!(
        wait_until(
            || {
                session.snapshot_into(&mut probe);
                !session.is_running() && probe.cold_lines >= 20
            },
            std::time::Duration::from_secs(5)
        ),
        "session did not exit with cold rows: running={} cold={}",
        session.is_running(),
        probe.cold_lines
    );

    let before_notes = notifications.load(Ordering::Relaxed);
    let cold_before = probe.cold_lines;
    session.resize(25, 4);

    // Wait for the reflow worker's completion notification and confirm snapshot
    // adopts the rewrapped cold rows without a running reader thread.
    assert!(
        wait_until(
            || notifications.load(Ordering::Relaxed) > before_notes + 1 && {
                session.snapshot_into(&mut probe);
                probe.cold_lines > cold_before
            },
            std::time::Duration::from_secs(5)
        ),
        "exited session reflow did not notify and adopt: cold_before={cold_before} now={}",
        probe.cold_lines
    );
}
