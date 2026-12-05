//! Native UI regression for all three user-facing save routes, with no app target.
use super::*;
use anyhow::{Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible, IsZoomed};

pub fn run() -> Result<()> {
    let root = std::env::current_dir()?.join("test-output").join(format!(
        "monitor-ui-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    ));
    std::fs::create_dir_all(&root)?;
    let monitor = capture::enumerate()?
        .into_iter()
        .find(|s| matches!(s.kind, SourceKind::Monitor { .. }))
        .context("No monitor available")?;
    let finished = Arc::new(AtomicBool::new(false));
    let passed = finished.clone();
    let report = root.join("PASS.txt");
    let options = eframe::NativeOptions {
        persist_window: false,
        persistence_path: Some(root.join("ui.ron")),
        viewport: egui::ViewportBuilder::default()
            .with_title("Noclip monitor-only clipping check")
            .with_inner_size([1000., 700.]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "NoclipMonitorClipTest",
        options,
        Box::new(move |cc| {
            let settings = Settings {
                output_dir: root,
                record_on_launch: true,
                auto_record_new_apps: false,
                fps: 30,
                height: 480,
                bitrate_mbps: 4,
                replay_seconds: 10,
                armed_apps: vec![monitor.app.clone()],
                ..Default::default()
            };
            let mut app = NoclipApp::configured(cc, settings, true);
            let (tx, rx) = crossbeam_channel::bounded(1);
            let _ = tx.send(Ok((vec![monitor.clone()], vec![])));
            app.inventory_rx = Some(rx);
            app.settings.clip_bindings.push(ClipBinding {
                id: "monitor-group-test".into(),
                name: "monitor with absent game".into(),
                enabled: true,
                hotkey: "F9".into(),
                video: None,
                tracks: ClipTracks {
                    seconds: 3,
                    ..Default::default()
                },
                group: true,
                sources: vec![
                    GroupSource::Video(VideoTarget::for_source(&monitor).unwrap()),
                    GroupSource::Audio {
                        app: "not-running-game.exe".into(),
                    },
                ],
                max_mb: None,
            });
            Ok(Box::new(TestApp {
                _wake: crate::discovery::WindowWatcher::new(cc.egui_ctx.clone(), app.native_window),
                app,
                finished,
                began: Instant::now(),
                ready: None,
                stage: 0,
                state: 0,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    anyhow::ensure!(
        passed.load(Ordering::Relaxed),
        "Monitor-only UI save routes did not all finish"
    );
    std::fs::write(
        &report,
        "PASS\nRegular hotkey saved a monitor while hidden in the tray\nOn-screen clip handler saved without restoring the minimized recorder\nGroup saved a shareable monitor MP4 while recorder stayed maximized\nGroup did not open a share/editor window or take focus\nUnavailable audio notice retained for manual sharing\n",
    )?;
    println!("PASS: {}", report.display());
    Ok(())
}
struct TestApp {
    _wake: crate::discovery::WindowWatcher,
    app: NoclipApp,
    finished: Arc<AtomicBool>,
    began: Instant,
    ready: Option<Instant>,
    stage: u8,
    state: u8,
}
impl eframe::App for TestApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.app.update(ctx, frame);
        let window = self.app.native_window.hwnd();
        let state_preserved = unsafe {
            match self.state {
                1 => self.app.hidden && !IsWindowVisible(window).as_bool(),
                2 => IsIconic(window).as_bool(),
                3 => IsZoomed(window).as_bool() && !self.app.hidden,
                _ => true,
            }
        };
        if !state_preserved {
            eprintln!(
                "Clip changed the recorder's hidden/minimized/maximized state at stage {}",
                self.stage
            );
            self.app.quit = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.app.recording
            && self
                .app
                .active
                .iter()
                .any(|id| self.app.backend.frame_for(id).is_some())
            && self.ready.is_none()
        {
            self.ready = Some(Instant::now());
        }
        if let Some(error) = &self.app.error {
            eprintln!("Monitor UI regression: {error}");
            self.app.quit = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self
            .ready
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(11))
            && !self.app.busy
        {
            match self.stage {
                0 => {
                    self.app.hidden = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    self.stage = 10;
                }
                10 if unsafe { !IsWindowVisible(window).as_bool() } => {
                    self.state = 1;
                    self.app.default_id = "unrecorded-application".into();
                    self.app.live_id = "unrecorded-preview".into();
                    self.app.hotkey_pressed(ctx);
                    self.stage = 1;
                }
                1 if self.app.clips.len() == 1 => {
                    self.state = 0;
                    self.app.hidden = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    self.stage = 11;
                }
                11 if unsafe { IsIconic(window).as_bool() } => {
                    self.state = 2;
                    self.app.save_default_replay();
                    self.stage = 2;
                }
                2 if self.app.clips.len() == 2 => {
                    self.state = 0;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                    self.stage = 12;
                }
                12 if unsafe { IsZoomed(window).as_bool() } => {
                    self.state = 3;
                    self.app.save_binding("monitor-group-test");
                    self.stage = 3;
                }
                3 if self.app.clips.len() == 3
                    && self
                        .app
                        .group_outputs
                        .first()
                        .is_some_and(|(path, _)| path.is_file()) =>
                {
                    if self.app.editor.is_none()
                        && self.app.share_window.is_none()
                        && self.app.status.contains("Saved without")
                    {
                        self.finished.store(true, Ordering::Relaxed);
                    }
                    self.app.quit = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                _ => {}
            }
        }
        if self.began.elapsed() > Duration::from_secs(45) {
            eprintln!(
                "Monitor UI test timed out at stage {}: {}",
                self.stage, self.app.status
            );
            self.app.quit = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
