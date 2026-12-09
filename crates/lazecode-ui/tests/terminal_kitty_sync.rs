//! Regression tests for Kitty graphics upload / pruning / sync interaction.
//!
//! Specifically targets the case where an initial image is already cached in
//! `GraphicsCache` and subsequent images arrive while a synchronized update
//! (DEC 2026 BSU/ESU) or an unrefreshed frame holds `Snapshot::graphics_images`
//! behind `Session::take_graphics_updates()`.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use egui::{Pos2, RawInput, Rect, Vec2, ViewportInfo};
use lazecode_core::ThemeMode;
use lazecode_terminal::{Session, Snapshot, SpawnOptions};
use lazecode_ui::runtime::{TermResizeGate, TermSearchState, TermSelection};
use lazecode_ui::terminal::GraphicsCache;
use lazecode_ui::theme::Theme;

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[b2 & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

fn kitty_virtual_image_seq(id: u32) -> Vec<u8> {
    let rgba = vec![(id * 40) as u8; 16]; // 2x2 RGBA
    let b64 = base64(&rgba);
    let mut seq = format!(
        "\x1b_Ga=t,f=32,s=2,v=2,i={id},q=2;{b64}\x1b\\\
         \x1b_Ga=p,U=1,i={id},p=1,c=2,r=1,q=2\x1b\\"
    )
    .into_bytes();
    seq.extend_from_slice(format!("\x1b[38;2;0;0;{id}m\x1b[58;2;0;0;1m").as_bytes());
    seq.extend_from_slice("\u{10EEEE}\u{0305}\u{0305}".as_bytes());
    seq.extend_from_slice("\u{10EEEE}\u{0305}\u{030D}".as_bytes());
    seq.extend_from_slice(b"\x1b[0m");
    seq
}

fn wait_until(mut predicate: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    predicate()
}

fn draw_frame(
    ctx: &egui::Context,
    session: &Session,
    snapshot: &mut Snapshot,
    graphics: &mut GraphicsCache,
    theme: &Theme,
    rect: Rect,
    refresh: bool,
) -> (HashSet<egui::TextureId>, bool) {
    let mut selection: Option<TermSelection> = None;
    let mut search = TermSearchState::default();
    let mut resize = TermResizeGate::default();
    let mut preedit = String::new();
    let mut wheel = 0.0f32;
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(
        egui::ViewportId::ROOT,
        ViewportInfo {
            native_pixels_per_point: Some(2.0),
            inner_rect: Some(rect),
            outer_rect: Some(rect),
            focused: Some(true),
            ..Default::default()
        },
    );
    let raw = RawInput {
        screen_rect: Some(rect),
        viewports,
        ..Default::default()
    };
    let mut refresh_pending = false;
    let mut output = ctx.run_ui(raw, |ui| {
        let out = lazecode_ui::terminal::draw(
            ui,
            session,
            snapshot,
            &mut selection,
            &mut search,
            &mut resize,
            false,
            &mut preedit,
            &mut wheel,
            graphics,
            refresh,
            theme,
            rect,
            1,
            13.0,
            false,
        );
        refresh_pending = out.refresh_pending;
    });
    output.textures_delta.clear();
    let textures = output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                Some(mesh.texture_id)
            }
            _ => None,
        })
        .collect();
    (textures, refresh_pending)
}

#[test]
fn kitty_images_sent_inside_sync_update_survive_held_draw() {
    let dir = std::env::temp_dir().join(format!("lazecode-kitty-sync-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let step2_trigger = dir.join("send_rest");
    let step2_done = dir.join("rest_sent");
    let release_esu = dir.join("release_esu");

    let mut img1_bytes = kitty_virtual_image_seq(1);
    img1_bytes.extend_from_slice(b" ");
    let mut rest_bytes = Vec::new();
    for id in 2..=5 {
        rest_bytes.extend_from_slice(&kitty_virtual_image_seq(id));
        rest_bytes.push(b' ');
    }
    let img1_path = dir.join("img1.bin");
    let rest_path = dir.join("rest.bin");
    std::fs::write(&img1_path, &img1_bytes).expect("write img1");
    std::fs::write(&rest_path, &rest_bytes).expect("write rest");

    let script = dir.join("run.sh");
    std::fs::write(
        &script,
        format!(
            "cat '{}'\n\
             while [ ! -f '{}' ]; do sleep 0.01; done\n\
             printf '\\033[?2026h'\n\
             cat '{}'\n\
             touch '{}'\n\
             while [ ! -f '{}' ]; do sleep 0.01; done\n\
             printf '\\033[?2026l'\n\
             sleep 10\n",
            img1_path.display(),
            step2_trigger.display(),
            rest_path.display(),
            step2_done.display(),
            release_esu.display(),
        ),
    )
    .expect("write script");

    let session = lazecode_terminal::spawn(SpawnOptions {
        cwd: dir.clone(),
        cols: 80,
        rows: 10,
        command: Some(format!("sh '{}'", script.display())),
        ..Default::default()
    })
    .expect("spawn");

    let ctx = egui::Context::default();
    let theme = Theme::for_mode(ThemeMode::Dark);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 300.0));
    let mut snapshot = Snapshot::default();
    let mut graphics = GraphicsCache::default();

    // Establish an initial frame containing image #1 cleanly (cell size set first).
    let mut textures = HashSet::new();
    let got_first = wait_until(
        || {
            let (t, _) = draw_frame(
                &ctx,
                &session,
                &mut snapshot,
                &mut graphics,
                &theme,
                rect,
                true,
            );
            textures = t;
            textures.len() == 1 && snapshot.virtual_graphics.len() == 1
        },
        Duration::from_secs(4),
    );
    assert!(got_first, "image #1 never rendered: textures={textures:?}");

    // Enter DEC 2026 BSU and transmit images #2..#5 while held.
    let wake_before_bsu = session.wake_counter();
    std::fs::write(&step2_trigger, b"go").expect("trigger step2");
    assert!(
        wait_until(
            || step2_done.exists() && session.sync_update_hold().is_some(),
            Duration::from_secs(4)
        ),
        "BSU + images #2..#5 did not land"
    );
    // Wait briefly so the reader thread finishes parsing rest.bin into shared.graphics.
    assert!(
        wait_until(
            || session.wake_counter() > wake_before_bsu,
            Duration::from_secs(2)
        ),
        "wake counter did not advance for step2"
    );
    std::thread::sleep(Duration::from_millis(30));

    // A frame draws while `hold` is true (existing frame held at image #1).
    let (held_textures, refresh_pending) = draw_frame(
        &ctx,
        &session,
        &mut snapshot,
        &mut graphics,
        &theme,
        rect,
        true,
    );
    assert!(refresh_pending, "refresh must stay pending during hold");
    assert_eq!(held_textures.len(), 1, "held frame must keep image #1");

    // Close ESU and render subsequent frames cleanly.
    std::fs::write(&release_esu, b"go").expect("release esu");
    assert!(
        wait_until(
            || session.sync_update_hold().is_none(),
            Duration::from_secs(4)
        ),
        "ESU never arrived"
    );

    let mut final_textures = HashSet::new();
    let all_five = wait_until(
        || {
            let (t, _) = draw_frame(
                &ctx,
                &session,
                &mut snapshot,
                &mut graphics,
                &theme,
                rect,
                true,
            );
            final_textures = t;
            snapshot.virtual_graphics.len() == 5 && final_textures.len() == 5
        },
        Duration::from_secs(4),
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        all_five,
        "images #2..#5 disappeared after held sync draw! virtual_graphics={}, rendered textures={}",
        snapshot.virtual_graphics.len(),
        final_textures.len(),
    );
}

#[test]
fn stale_snapshot_frame_does_not_drop_newly_decoded_kitty_images() {
    let session = lazecode_terminal::spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 80,
        rows: 10,
        command: Some("cat".to_string()),
        ..Default::default()
    })
    .expect("spawn");

    let ctx = egui::Context::default();
    let theme = Theme::for_mode(ThemeMode::Dark);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 300.0));
    let mut snapshot = Snapshot::default();
    let mut graphics = GraphicsCache::default();

    // Frame 1: draw image #1 cleanly (trailing newline flushes canonical `cat` PTY).
    session.write(&kitty_virtual_image_seq(1));
    session.write(b" \n");
    assert!(wait_until(
        || {
            let (t, _) = draw_frame(
                &ctx,
                &session,
                &mut snapshot,
                &mut graphics,
                &theme,
                rect,
                true,
            );
            t.len() == 1 && snapshot.virtual_graphics.len() == 1
        },
        Duration::from_secs(4)
    ));

    // Send image #2, wait for reader to parse it into shared.graphics, then draw
    // one frame with `refresh = false` (simulating pointer/blink frame whose
    // `snapshot` did not re-snapshot before `graphics.sync()` ran).
    let wake_before = session.wake_counter();
    session.write(&kitty_virtual_image_seq(2));
    session.write(b"\n");
    assert!(wait_until(
        || session.wake_counter() > wake_before,
        Duration::from_secs(4)
    ));
    std::thread::sleep(Duration::from_millis(30));

    let _ = draw_frame(
        &ctx,
        &session,
        &mut snapshot,
        &mut graphics,
        &theme,
        rect,
        false,
    );

    // Now draw with `refresh = true`: BOTH images #1 and #2 must render.
    let mut final_textures = HashSet::new();
    let both = wait_until(
        || {
            let (t, _) = draw_frame(
                &ctx,
                &session,
                &mut snapshot,
                &mut graphics,
                &theme,
                rect,
                true,
            );
            final_textures = t;
            snapshot.virtual_graphics.len() == 2 && final_textures.len() == 2
        },
        Duration::from_secs(4),
    );
    assert!(
        both,
        "image #2 was dropped on stale snapshot draw! virtual_graphics={}, rendered textures={}",
        snapshot.virtual_graphics.len(),
        final_textures.len(),
    );
}

#[test]
fn partial_missing_placed_images_recover_while_other_images_remain_cached() {
    let session = lazecode_terminal::spawn(SpawnOptions {
        cwd: std::env::temp_dir(),
        cols: 80,
        rows: 10,
        command: Some("cat".to_string()),
        ..Default::default()
    })
    .expect("spawn");

    let ctx = egui::Context::default();
    let theme = Theme::for_mode(ThemeMode::Dark);
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 300.0));
    let mut snapshot = Snapshot::default();
    let mut graphics = GraphicsCache::default();

    // Frame 1: draw image #1 cleanly (`graphics` cache is now non-empty).
    session.write(&kitty_virtual_image_seq(1));
    session.write(b" \n");
    assert!(wait_until(
        || {
            let (t, _) = draw_frame(
                &ctx,
                &session,
                &mut snapshot,
                &mut graphics,
                &theme,
                rect,
                true,
            );
            t.len() == 1 && snapshot.virtual_graphics.len() == 1
        },
        Duration::from_secs(4)
    ));

    // Transmit image #2 and drain/discard `take_graphics_updates()` directly
    // (simulating a queue budget drop or previously lost upload while #1 stayed
    // cached in `GraphicsCache`).
    session.write(&kitty_virtual_image_seq(2));
    session.write(b"\n");
    let mut scratch = Snapshot::default();
    assert!(wait_until(
        || {
            let _ = session.take_graphics_updates();
            session.snapshot_into(&mut scratch);
            scratch.virtual_graphics.len() == 2
        },
        Duration::from_secs(4)
    ));

    // Even with `graphics` non-empty (image #1 cached) and `shared.graphics`
    // empty, drawing must recover image #2 automatically without clearing cache.
    let (textures, _) = draw_frame(
        &ctx,
        &session,
        &mut snapshot,
        &mut graphics,
        &theme,
        rect,
        true,
    );
    assert_eq!(snapshot.virtual_graphics.len(), 2);
    assert_eq!(
        textures.len(),
        2,
        "partial miss must recover image #2 alongside cached image #1"
    );
}
