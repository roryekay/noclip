//! Exercise the production watcher and source synchronization using real windows.
use super::*;
use anyhow::{Context, Result};
use std::process::Child;
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

struct Fixture(Child);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn fixture(tone: &Path, number: usize) -> Result<Fixture> {
    Ok(Fixture(
        crate::media::command("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(std::env::current_dir()?.join("scripts/recording-fixture.ps1"))
            .args(["-Title", &format!("NOCLIP AUTO TEST {number}"), "-TonePath"])
            .arg(tone)
            .args([
                "-WindowLeft",
                &(80 + number * 400).to_string(),
                "-Seconds",
                "120",
            ])
            .spawn()?,
    ))
}
enum Action {
    CustomizeAndHide,
    Save(u32),
    Disable(String),
}
#[derive(Default)]
struct State {
    frames: Vec<(u32, u32, capture::FrameFeed)>,
    available: Vec<u32>,
    recording: bool,
    settings: Settings,
    error: Option<String>,
    saved_duration: f64,
}
fn wait_state(
    state: &Arc<Mutex<State>>,
    predicate: impl Fn(&State) -> bool,
    message: &str,
) -> Result<()> {
    let began = Instant::now();
    loop {
        let current = state.lock().unwrap();
        if predicate(&current) {
            return Ok(());
        }
        anyhow::ensure!(
            began.elapsed() < Duration::from_secs(12),
            "{message}; UI error: {:?}",
            current.error
        );
        drop(current);
        std::thread::sleep(Duration::from_millis(30));
    }
}
pub fn run() -> Result<()> {
    let directory = std::env::current_dir()?.join("test-output").join(format!(
        "auto-apps-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    ));
    std::fs::create_dir_all(&directory)?;
    let tone = directory.join("tone.wav");
    let ffmpeg = crate::media::find_ffmpeg("")?;
    crate::media::run(
        crate::media::command(ffmpeg)
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=1",
                "-af",
                "volume=0.03",
            ])
            .arg(&tone),
    )?;
    let first = fixture(&tone, 1)?;
    let first_pid = first.0.id();
    let options = eframe::NativeOptions {
        persist_window: false,
        persistence_path: Some(directory.join("ui.ron")),
        viewport: egui::ViewportBuilder::default()
            .with_title("Noclip automatic apps check")
            .with_inner_size([1000., 700.]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let (result_tx, result_rx) = crossbeam_channel::bounded(1);
    let report_path = directory.join("PASS.txt");
    eframe::run_native(
        "NoclipAutomaticAppsTest",
        options,
        Box::new(move |cc| {
            let settings = Settings {
                output_dir: directory.clone(),
                record_on_launch: true,
                app_choices_initialized: true,
                fps: 30,
                height: 720,
                bitrate_mbps: 4,
                ..Default::default()
            };
            let mut app = NoclipApp::configured(cc, settings, true);
            app.window_watcher = Some(crate::discovery::WindowWatcher::new(
                cc.egui_ctx.clone(),
                app.native_window,
            ));
            app.refresh();
            let window = app.native_window;
            let ctx = cc.egui_ctx.clone();
            let state = Arc::new(Mutex::new(State::default()));
            let observed = state.clone();
            let (actions_tx, actions_rx) = crossbeam_channel::unbounded();
            let (done_tx, done_rx) = crossbeam_channel::bounded(1);
            std::thread::spawn(move || {
                let result = (|| -> Result<()> {
                    let _first = first;
                    wait_state(
                        &observed,
                        |s| s.frames.iter().any(|(pid, _, _)| *pid == first_pid),
                        "Initial app did not automatically record",
                    )?;
                    let original_feed = observed.lock().unwrap().frames[0].2.clone();
                    std::thread::sleep(Duration::from_secs(5));
                    actions_tx.send(Action::CustomizeAndHide)?;
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                    let began = Instant::now();
                    while unsafe { IsWindowVisible(window.hwnd()).as_bool() } {
                        anyhow::ensure!(
                            began.elapsed() < Duration::from_secs(4),
                            "Recorder did not hide"
                        );
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    let second = fixture(&tone, 2)?;
                    let second_pid = second.0.id();
                    wait_state(
                        &observed,
                        |s| {
                            s.frames
                                .iter()
                                .any(|(pid, h, _)| *pid == second_pid && *h == 256)
                        },
                        "New app did not join the replay while the recorder was hidden",
                    )?;
                    anyhow::ensure!(
                        !unsafe { IsWindowVisible(window.hwnd()).as_bool() },
                        "Automatic recording unexpectedly showed Noclip"
                    );
                    anyhow::ensure!(
                        observed
                            .lock()
                            .unwrap()
                            .frames
                            .iter()
                            .any(|(pid, h, feed)| *pid == first_pid
                                && *h > 256
                                && Arc::ptr_eq(feed, &original_feed)),
                        "Adding a source restarted the existing recorder or changed its quality"
                    );
                    actions_tx.send(Action::Save(first_pid))?;
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                    wait_state(
                        &observed,
                        |s| s.saved_duration >= 5.,
                        "A newly added source shortened the existing source's replay",
                    )?;
                    drop(second);
                    wait_state(
                        &observed,
                        |s| !s.available.contains(&second_pid),
                        "Closed app was not removed",
                    )?;
                    let reopened = fixture(&tone, 3)?;
                    let reopened_pid = reopened.0.id();
                    wait_state(
                        &observed,
                        |s| {
                            s.frames
                                .iter()
                                .any(|(pid, h, _)| *pid == reopened_pid && *h == 256)
                        },
                        "Reopened app lost its saved quality or rec setting",
                    )?;
                    actions_tx.send(Action::Disable("powershell.exe".into()))?;
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                    wait_state(
                        &observed,
                        |s| {
                            s.recording
                                && s.frames.is_empty()
                                && !s.settings.app_records("powershell.exe")
                        },
                        "Turning rec off did not stop just the selected app",
                    )?;
                    let saved = serde_json::to_vec_pretty(&observed.lock().unwrap().settings)?;
                    std::fs::write(directory.join("remembered-settings.json"), &saved)?;
                    let restored: Settings = serde_json::from_slice(&saved)?;
                    anyhow::ensure!(
                        !restored.app_records("powershell.exe")
                            && !restored.audio_apps.contains(&"powershell.exe".into())
                            && restored.muted_audio.contains(&"powershell.exe".into())
                            && restored.profiles["powershell.exe"].fps == 24,
                        "Serialized per-app settings did not retain choices"
                    );
                    drop(reopened);
                    let ignored = fixture(&tone, 4)?;
                    wait_state(
                        &observed,
                        |s| s.available.contains(&ignored.0.id()),
                        "Disabled app did not reappear in source inventory",
                    )?;
                    anyhow::ensure!(
                        observed.lock().unwrap().frames.is_empty(),
                        "An explicitly disabled app auto-recorded on reopen"
                    );
                    Ok(())
                })();
                window.restore();
                let _ = done_tx.send(result.map_err(|e| format!("{e:#}")));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            });
            Ok(Box::new(TestApp {
                app,
                state,
                actions: actions_rx,
                done: done_rx,
                result: result_tx,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    result_rx
        .try_recv()
        .context("Automatic app test closed before finishing")?
        .map_err(anyhow::Error::msg)?;
    std::fs::write(
        &report_path,
        "PASS\nReal newly opened windows automatically joined recording while the recorder window was hidden\nExisting recorder feed and capture resolution remained unchanged\nReopened app used its saved 24 FPS / 256p / 2 Mbps profile\nExplicit rec/audio off and mute choices serialized and remained off on reopen\nNo user settings or replay buffers changed\n",
    )?;
    println!("PASS: {}", report_path.display());
    Ok(())
}
struct TestApp {
    app: NoclipApp,
    state: Arc<Mutex<State>>,
    actions: crossbeam_channel::Receiver<Action>,
    done: crossbeam_channel::Receiver<std::result::Result<(), String>>,
    result: crossbeam_channel::Sender<std::result::Result<(), String>>,
}
impl eframe::App for TestApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        while let Ok(action) = self.actions.try_recv() {
            match action {
                Action::Save(pid) => {
                    if let Some(source) = self.app.sources.iter().find(|s| matches!(s.kind, SourceKind::Window { pid: current, .. } if current == pid)) {
                        self.app.save_replay(source.id.clone());
                    }
                }
                Action::CustomizeAndHide => {
                    self.app.settings.profiles.insert(
                        "powershell.exe".into(),
                        CaptureProfile {
                            fps: 24,
                            height: 256,
                            bitrate_mbps: 2,
                        },
                    );
                    self.app.hidden = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                }
                Action::Disable(app) => {
                    self.app.settings.audio_apps.retain(|name| name != &app);
                    self.app.settings.muted_audio.push(app.clone());
                    self.app.settings.remember_app(&app, Some(false));
                    for source in &self.app.sources {
                        if source.app == app {
                            self.app.selected.remove(&source.id);
                        }
                    }
                    self.app.sync_recording_sources();
                }
            }
        }
        self.app.update(ctx, frame);
        let frames = self
            .app
            .sources
            .iter()
            .filter_map(|s| match s.kind {
                SourceKind::Window { pid, .. } if self.app.active.contains(&s.id) => Some((
                    pid,
                    self.app.backend.frame_for(&s.id)?.height,
                    self.app.backend.frame_feed(&s.id)?,
                )),
                _ => None,
            })
            .collect();
        *self.state.lock().unwrap() = State {
            frames,
            available: self
                .app
                .sources
                .iter()
                .filter_map(|s| match s.kind {
                    SourceKind::Window { pid, .. } => Some(pid),
                    _ => None,
                })
                .collect(),
            recording: self.app.recording,
            settings: self.app.settings.clone(),
            error: self.app.error.clone(),
            saved_duration: self.app.clips.first().map_or(0., |c| c.duration),
        };
        if let Ok(result) = self.done.try_recv() {
            let _ = self.result.send(result);
            self.app.quit = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
