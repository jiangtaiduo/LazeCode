//! Regression tests for terminal dock tab status indicators across
//! outputting, running, idle, cleanly ended, and non-zero exited tabs.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Event, Pos2, RawInput, Rect, Vec2, ViewportId, ViewportInfo};
use lazecode_core::{AppModel, Language, ProjectState, Settings, UiState};
use lazecode_terminal::SessionKind;
use lazecode_ui::runtime::TerminalBusyState;
use lazecode_ui::widgets::output_stream_color;
use lazecode_ui::{app_ui, install_fonts, UiRuntime};

const W: f32 = 1440.0;
const H: f32 = 900.0;
const SCALE: f32 = 2.0;

fn temp_repo(tag: &str, language: Language) -> (Settings, PathBuf, AppModel) {
    static CONFIG: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let path = std::env::temp_dir().join(format!(
            "lazecode-term-tab-status-config-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&path);
        std::env::set_var("LAZECODE_CONFIG_DIR", &path);
        path
    });
    let _ = &*CONFIG;
    let dir = std::env::temp_dir().join(format!(
        "lazecode-term-tab-status-{tag}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let settings = Settings {
        lsp_enabled: false,
        language,
        ..Settings::default()
    };
    let mut model = AppModel {
        settings: settings.clone(),
        projects: Vec::new(),
        active_project: None,
        ui: UiState::default(),
        toasts: Vec::new(),
        recent: Vec::new(),
        recent_files: Vec::new(),
        commands: Vec::new(),
        notifier: None,
        lsp: lazecode_core::LspManager::new(false, None),
        should_quit: false,
        version: "test",
        favorite_branches: HashSet::new(),
        git_cmd_log: Vec::new(),
    };
    let project = ProjectState::open(dir.clone(), &settings, None).expect("open project");
    model.projects.push(project);
    model.active_project = Some(0);
    model.ui.terminal_visible = true;
    model.ui.panel_visible = false;
    (settings, dir, model)
}

fn draw_frame(
    ctx: &egui::Context,
    model: &mut AppModel,
    rt: &mut UiRuntime,
    events: Vec<Event>,
    t: f64,
) -> egui::FullOutput {
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H));
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(
        ViewportId::ROOT,
        ViewportInfo {
            native_pixels_per_point: Some(SCALE),
            inner_rect: Some(rect),
            outer_rect: Some(rect),
            focused: Some(true),
            ..Default::default()
        },
    );
    let mut output = ctx.run_ui(
        RawInput {
            screen_rect: Some(rect),
            viewports,
            time: Some(t),
            events,
            ..Default::default()
        },
        |ui| {
            app_ui::draw(ui, model, rt);
        },
    );
    output.textures_delta.clear();
    output
}

fn wait_until(cond: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("timed out waiting for terminal session exit");
}

fn texts_in_rect(output: &egui::FullOutput, bounds: Rect) -> Vec<(String, Rect, egui::Color32)> {
    fn walk(shape: &egui::Shape, bounds: Rect, out: &mut Vec<(String, Rect, egui::Color32)>) {
        match shape {
            egui::Shape::Text(text) => {
                let rect = text.visual_bounding_rect();
                if bounds.intersects(rect) {
                    let color = text
                        .override_text_color
                        .or_else(|| text.galley.job.sections.first().map(|s| s.format.color))
                        .unwrap_or(egui::Color32::TRANSPARENT);
                    out.push((text.galley.text().to_string(), rect, color));
                }
            }
            egui::Shape::Vec(list) => {
                for s in list {
                    walk(s, bounds, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &output.shapes {
        walk(&clipped.shape, bounds, &mut out);
    }
    out
}

#[derive(Default)]
struct ShapesInRect {
    filled_circles: Vec<(Pos2, f32, egui::Color32)>,
    meshes: Vec<(Rect, egui::Color32)>,
    lines: Vec<(Vec<Pos2>, egui::Color32)>,
}

fn collect_shapes_in_rect(output: &egui::FullOutput, bounds: Rect) -> ShapesInRect {
    fn walk(shape: &egui::Shape, bounds: Rect, out: &mut ShapesInRect) {
        match shape {
            egui::Shape::Circle(circle) if bounds.contains(circle.center) => {
                if circle.fill != egui::Color32::TRANSPARENT {
                    out.filled_circles
                        .push((circle.center, circle.radius, circle.fill));
                }
            }
            egui::Shape::Mesh(mesh) => {
                let rect = mesh.calc_bounds();
                if bounds.intersects(rect) {
                    if let Some(v) = mesh.vertices.first() {
                        out.meshes.push((rect, v.color));
                    }
                }
            }
            egui::Shape::Path(path) => {
                if let egui::epaint::ColorMode::Solid(col) = path.stroke.color {
                    if path.points.first().is_some_and(|p| bounds.contains(*p))
                        && col != egui::Color32::TRANSPARENT
                    {
                        out.lines.push((path.points.clone(), col));
                    }
                }
            }
            egui::Shape::LineSegment { points, stroke } => {
                if bounds.contains(points[0]) && stroke.color != egui::Color32::TRANSPARENT {
                    out.lines.push((points.to_vec(), stroke.color));
                }
            }
            egui::Shape::Vec(list) => {
                for s in list {
                    walk(s, bounds, out);
                }
            }
            _ => {}
        }
    }
    let mut out = ShapesInRect::default();
    for clipped in &output.shapes {
        walk(&clipped.shape, bounds, &mut out);
    }
    out
}

#[test]
fn terminal_tabs_distinguish_outputting_running_idle_ended_and_failed_en() {
    let (settings, dir, mut model) = temp_repo("states-en", Language::English);
    let pane_stream = model.projects[0]
        .open_terminal(None, None, SessionKind::Shell, &settings, None)
        .expect("stream tab");
    let pane_busy = model.projects[0]
        .open_terminal(
            None,
            Some("worker".to_string()),
            SessionKind::Shell,
            &settings,
            None,
        )
        .expect("busy tab");
    let _pane_idle = model.projects[0]
        .open_terminal(
            None,
            Some("idle-shell".to_string()),
            SessionKind::Shell,
            &settings,
            None,
        )
        .expect("idle tab");
    let pane_done = model.projects[0]
        .open_terminal(
            Some("true".to_string()),
            Some("ok-task".to_string()),
            SessionKind::Shell,
            &settings,
            None,
        )
        .expect("done tab");
    let pane_failed = model.projects[0]
        .open_terminal(
            Some("sh -c 'exit 3'".to_string()),
            Some("bad-task".to_string()),
            SessionKind::Shell,
            &settings,
            None,
        )
        .expect("failed tab");

    wait_until(|| {
        let wt = model.projects[0].active_worktree();
        wt.terminals
            .iter()
            .flat_map(|t| t.panes.iter())
            .filter(|p| p.id == pane_done || p.id == pane_failed)
            .all(|p| !p.session.is_running() && p.session.exit_code().is_some())
    });

    let mut rt = UiRuntime::default();
    rt.terminal_busy.insert(
        pane_stream,
        TerminalBusyState {
            busy: true,
            outputting: true,
            commands: vec!["cargo".to_string()],
            last_output_ms: Some(50),
        },
    );
    rt.terminal_busy.insert(
        pane_busy,
        TerminalBusyState {
            busy: true,
            outputting: false,
            commands: vec!["sleep".to_string()],
            last_output_ms: Some(4_000),
        },
    );

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5);
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6);

    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let dock = layout.terminal_dock.expect("terminal dock");
    let tabbar = Rect::from_min_max(dock.min, Pos2::new(dock.max.x, dock.top() + 34.0));
    let texts = texts_in_rect(&out, tabbar);

    // Live un-renamed shell tab displays active command; explicit titles stay intact.
    let cargo_entry = texts
        .iter()
        .find(|(t, _, _)| t == "cargo")
        .expect("expected outputting un-renamed tab to show command 'cargo'");
    let worker_entry = texts
        .iter()
        .find(|(t, _, _)| t == "worker")
        .expect("worker tab");
    let ok_entry = texts
        .iter()
        .find(|(t, _, _)| t == "ok-task")
        .expect("ok-task tab");
    let bad_entry = texts
        .iter()
        .find(|(t, _, _)| t == "bad-task")
        .expect("bad-task tab");
    assert!(texts.iter().any(|(t, _, _)| t == "idle-shell"));

    // Tabs render icon-only status with no extra word badges.
    for word in ["Live", "Running", "Idle", "Ended", "Exit 3"] {
        assert_eq!(
            texts.iter().filter(|(t, _, _)| t == word).count(),
            0,
            "did not expect text badge '{word}' on icon-only tabs"
        );
    }

    let theme = lazecode_ui::theme::Theme::for_settings(&settings);
    let stream_col = output_stream_color(&theme.palette);
    // Ended tab dims its label when inactive; active failed tab keeps muted text2.
    assert_eq!(ok_entry.2, theme.palette.text3);
    assert_eq!(worker_entry.2, theme.palette.text);
    assert_eq!(cargo_entry.2, theme.palette.text);

    // Distinct leading icons left of each tab title:
    // - Outputting -> theme/stream spinner arc (`Shape::Path` in `stream_col`)
    // - Running -> glowing `p.running` dot (`live_dot`)
    // - Ended -> muted `Icon::Stop` mesh (`p.text3`)
    // - Failed -> `Icon::Error` mesh (`p.rose`)
    let shapes = collect_shapes_in_rect(&out, tabbar);
    assert!(
        shapes.lines.iter().any(|(pts, col)| pts.len() >= 10
            && *col == stream_col
            && pts[0].x < cargo_entry.1.left()),
        "expected output spinner arc in stream color left of 'cargo'"
    );
    assert!(
        shapes.filled_circles.iter().any(|(pos, r, col)| {
            (*r - 2.6).abs() < 0.2
                && *col == theme.palette.running
                && pos.x > cargo_entry.1.right()
                && pos.x < worker_entry.1.left()
        }),
        "expected p.running live_dot left of 'worker'"
    );
    assert!(
        shapes.meshes.iter().any(|(rect, col)| {
            *col == theme.palette.text3 && rect.right() <= ok_entry.1.left()
        }),
        "expected muted Icon::Stop glyph left of 'ok-task'"
    );
    assert!(
        shapes.meshes.iter().any(|(rect, col)| {
            *col == theme.palette.rose
                && rect.left() > ok_entry.1.right()
                && rect.right() <= bad_entry.1.left()
        }),
        "expected p.rose Icon::Error glyph left of 'bad-task'"
    );

    // Hovering an exited tab still reveals detailed status tooltip after hover delay.
    let _ = draw_frame(
        &ctx,
        &mut model,
        &mut rt,
        vec![Event::PointerMoved(bad_entry.1.center())],
        0.7,
    );
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 1.3);
    let bad_hover_out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 1.4);
    let full_texts = texts_in_rect(
        &bad_hover_out,
        Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)),
    );
    assert!(
        full_texts.iter().any(|(t, _, _)| t.contains("exit code 3")),
        "expected hover tooltip with exit code details near {:?}; all_statuses={:?}",
        bad_entry.1,
        full_texts
            .iter()
            .filter(|(_, r, _)| r.top() > 500.0 && r.bottom() < 620.0)
            .collect::<Vec<_>>()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn terminal_tabs_render_chinese_status_labels_and_preserve_custom_renames() {
    let (settings, dir, mut model) = temp_repo("states-zh", Language::Chinese);
    let pane_stream = model.projects[0]
        .open_terminal(None, None, SessionKind::Shell, &settings, None)
        .expect("stream tab");
    model.projects[0].rename_terminal_tab(pane_stream, "构建服务".to_string());
    let pane_busy = model.projects[0]
        .open_terminal(None, None, SessionKind::Shell, &settings, None)
        .expect("busy tab");
    let pane_done = model.projects[0]
        .open_terminal(
            Some("true".to_string()),
            Some("检查".to_string()),
            SessionKind::Shell,
            &settings,
            None,
        )
        .expect("done tab");
    let pane_failed = model.projects[0]
        .open_terminal(
            Some("sh -c 'exit 2'".to_string()),
            Some("部署".to_string()),
            SessionKind::Shell,
            &settings,
            None,
        )
        .expect("failed tab");

    wait_until(|| {
        let wt = model.projects[0].active_worktree();
        wt.terminals
            .iter()
            .flat_map(|t| t.panes.iter())
            .filter(|p| p.id == pane_done || p.id == pane_failed)
            .all(|p| !p.session.is_running() && p.session.exit_code().is_some())
    });

    let mut rt = UiRuntime::default();
    rt.terminal_busy.insert(
        pane_stream,
        TerminalBusyState {
            busy: true,
            outputting: true,
            commands: vec!["cargo".to_string()],
            last_output_ms: Some(40),
        },
    );
    rt.terminal_busy.insert(
        pane_busy,
        TerminalBusyState {
            busy: true,
            outputting: false,
            commands: vec!["python".to_string()],
            last_output_ms: Some(2_500),
        },
    );

    let ctx = egui::Context::default();
    install_fonts(&ctx, &settings);
    let _ = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.5);
    let out = draw_frame(&ctx, &mut model, &mut rt, Vec::new(), 0.6);

    let layout = app_ui::compute_layout(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)), &model);
    let dock = layout.terminal_dock.expect("terminal dock");
    let tabbar = Rect::from_min_max(dock.min, Pos2::new(dock.max.x, dock.top() + 34.0));
    let texts = texts_in_rect(&out, tabbar);

    assert!(
        texts.iter().any(|(t, _, _)| t == "构建服务"),
        "custom-renamed terminal tab must keep custom title even while running a command; got {texts:?}"
    );
    assert!(texts.iter().any(|(t, _, _)| t == "python"));
    for word in ["输出中", "运行中", "已结束", "退出 2"] {
        assert_eq!(texts.iter().filter(|(t, _, _)| t == word).count(), 0);
    }

    let _ = std::fs::remove_dir_all(&dir);
}
