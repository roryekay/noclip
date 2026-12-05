use crate::{
    audio, capture,
    engine::{Backend, Event, Request},
    hotkey::{CaptureResult, Hotkey, KeyCapture},
    model::{
        self, CaptureProfile, Clip, ClipBinding, ClipTracks, GroupSource, Settings, Source,
        SourceKind, VideoTarget,
    },
    runtime,
};
use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Stroke, Vec2};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const WHITE: Color32 = Color32::WHITE;
const BLACK: Color32 = Color32::BLACK;
type InventoryResult = Result<(Vec<Source>, Vec<audio::Microphone>), String>;
type PreviewSlot = Arc<Mutex<Option<(u64, Arc<egui::ColorImage>)>>>;
#[path = "tray_test.rs"]
mod tray_test;
pub use tray_test::run as tray_test;
#[path = "auto_apps_test.rs"]
mod auto_apps_test;
pub use auto_apps_test::run as auto_apps_test;
#[path = "group_ui.rs"]
mod group_ui;
#[path = "monitor_clip_test.rs"]
mod monitor_clip_test;
pub use monitor_clip_test::run as monitor_clip_test;

/// Only one pending frame and one converted frame; scaling never blocks mouse input.
struct PreviewConverter {
    tx: crossbeam_channel::Sender<(u64, capture::Pixels)>,
    latest: PreviewSlot,
}
impl PreviewConverter {
    fn new() -> Self {
        let (tx, requests) = crossbeam_channel::bounded::<(u64, capture::Pixels)>(1);
        let latest = Arc::new(Mutex::new(None));
        let output = latest.clone();
        std::thread::spawn(move || {
            let mut pool: Vec<Arc<egui::ColorImage>> = vec![];
            while let Ok((epoch, frame)) = requests.recv() {
                let index = if let Some(index) =
                    pool.iter().position(|image| Arc::strong_count(image) == 1)
                {
                    index
                } else {
                    if pool.len() >= 4 {
                        continue;
                    }
                    pool.push(Arc::new(egui::ColorImage::new(
                        [0, 0],
                        Color32::TRANSPARENT,
                    )));
                    pool.len() - 1
                };
                capture::fill_preview_image(&frame, Arc::get_mut(&mut pool[index]).unwrap());
                *output.lock().unwrap() = Some((epoch, pool[index].clone()));
            }
        });
        Self { tx, latest }
    }
}

pub struct NoclipApp {
    test_mode: bool,
    visual_fixture: bool,
    settings: Settings,
    editor: Option<crate::editor::ClipEditor>,
    share_window: Option<crate::share::ExportWindow>,
    group_outputs: Vec<(std::path::PathBuf, std::path::PathBuf)>,
    group_notice: Option<String>,
    notifications: crate::notification::Notifications,
    instance_requests: Option<crossbeam_channel::Receiver<()>>,
    backend: Backend,
    sources: Vec<Source>,
    microphones: Vec<audio::Microphone>,
    microphone_status: HashMap<String, audio::MicrophoneStatus>,
    inventory_rx: Option<crossbeam_channel::Receiver<InventoryResult>>,
    inventory_loaded: bool,
    window_watcher: Option<crate::discovery::WindowWatcher>,
    last_inventory_refresh: Instant,
    startup_pending: bool,
    hidden: bool,
    native_window: runtime::NativeWindow,
    tray_events: crossbeam_channel::Receiver<tray_icon::menu::MenuEvent>,
    last_foreground: isize,
    last_focus_poll: Instant,
    last_preview_update: Instant,
    preview_resize_origin: Option<Vec2>,
    ui_pacer: runtime::FramePacer,
    selected: HashSet<String>,
    active: Vec<String>,
    default_id: String,
    live_id: String,
    settings_open: bool,
    groups_open: bool,
    clips_open: bool,
    source_options: Option<String>,
    search: String,
    recording: bool,
    transitioning: bool,
    busy: bool,
    status: String,
    error: Option<String>,
    encoder: String,
    started: Option<Instant>,
    hotkey: Option<Hotkey>,
    binding_hotkeys: HashMap<String, Hotkey>,
    binding_errors: HashMap<String, String>,
    key_capture_target: Option<String>,
    key_capture: Option<KeyCapture>,
    key_capture_error: Option<String>,
    picker: bool,
    clips: Vec<Clip>,
    thumbnails: HashMap<String, Option<egui::TextureHandle>>,
    texture: Option<egui::TextureHandle>,
    preview_worker: Option<capture::PreviewWorker>,
    preview_key: String,
    last_pixels: Option<Arc<Vec<u8>>>,
    preview_converter: PreviewConverter,
    preview_epoch: u64,
    preview_note: Option<String>,
    tray: Option<tray_icon::TrayIcon>,
    tray_show: tray_icon::menu::MenuId,
    tray_clip: tray_icon::menu::MenuId,
    tray_quit: tray_icon::menu::MenuId,
    quit: bool,
}

impl NoclipApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::configured(cc, model::load_settings(), false)
    }
    fn configured(
        cc: &eframe::CreationContext<'_>,
        mut settings: Settings,
        test_mode: bool,
    ) -> Self {
        configure_style(&cc.egui_ctx);
        if !test_mode {
            settings.launch_at_login = crate::startup::registered_command().is_some();
            if settings.launch_at_login
                && let Ok(exe) = std::env::current_exe()
            {
                let _ = crate::startup::set_enabled(&exe, true);
            }
        }
        let startup_pending = settings.record_on_launch;
        let clips = model::load_clips(&settings.output_dir);
        let (tray, tray_show, tray_clip, tray_quit, _) = if test_mode {
            (
                None,
                tray_icon::menu::MenuId::new("test-show"),
                tray_icon::menu::MenuId::new("test-clip"),
                tray_icon::menu::MenuId::new("test-quit"),
                0,
            )
        } else {
            create_tray()
        };
        let mut app = Self {
            test_mode,
            visual_fixture: false,
            settings,
            editor: None,
            share_window: None,
            group_outputs: vec![],
            group_notice: None,
            notifications: crate::notification::Notifications::new(),
            instance_requests: None,
            backend: Backend::new(),
            sources: vec![],
            microphones: vec![],
            microphone_status: HashMap::new(),
            inventory_rx: None,
            inventory_loaded: false,
            window_watcher: None,
            last_inventory_refresh: Instant::now() - Duration::from_secs(3),
            startup_pending,
            hidden: false,
            native_window: runtime::NativeWindow::from_creation(cc),
            tray_events: crossbeam_channel::never(),
            last_foreground: 0,
            last_focus_poll: Instant::now() - Duration::from_secs(1),
            last_preview_update: Instant::now() - Duration::from_secs(1),
            preview_resize_origin: None,
            ui_pacer: Default::default(),
            selected: HashSet::new(),
            active: vec![],
            default_id: String::new(),
            live_id: String::new(),
            settings_open: false,
            groups_open: true,
            clips_open: false,
            source_options: None,
            search: String::new(),
            recording: false,
            transitioning: false,
            busy: false,
            status:
                "Choose a screen or app to preview. Check rec to include it in your replay buffer."
                    .into(),
            error: None,
            encoder: String::new(),
            started: None,
            hotkey: None,
            binding_hotkeys: HashMap::new(),
            binding_errors: HashMap::new(),
            key_capture_target: None,
            key_capture: None,
            key_capture_error: None,
            picker: false,
            clips,
            thumbnails: HashMap::new(),
            texture: None,
            preview_worker: None,
            preview_key: String::new(),
            last_pixels: None,
            preview_converter: PreviewConverter::new(),
            preview_epoch: 0,
            preview_note: None,
            tray,
            tray_show,
            tray_clip,
            tray_quit,
            quit: false,
        };
        if !test_mode {
            app.connect_tray(&cc.egui_ctx);
            app.window_watcher = Some(crate::discovery::WindowWatcher::new(
                cc.egui_ctx.clone(),
                app.native_window,
            ));
            if std::env::args().any(|a| a == "--startup") && app.tray.is_some() {
                app.hidden = true;
                cc.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            app.refresh();
            app.register_hotkey();
        }
        app
    }

    fn register_hotkey(&mut self) {
        self.hotkey.take();
        self.binding_hotkeys.clear();
        self.binding_errors.clear();
        if self.test_mode {
            return;
        }
        match Hotkey::register(&self.settings.hotkey) {
            Ok(h) => self.hotkey = Some(h),
            Err(e) => self.error = Some(e.to_string()),
        }
        for binding in &self.settings.clip_bindings {
            if !binding.enabled {
                continue;
            }
            match Hotkey::register(&binding.hotkey) {
                Ok(key) => {
                    self.binding_hotkeys.insert(binding.id.clone(), key);
                }
                Err(error) => {
                    self.binding_errors
                        .insert(binding.id.clone(), error.to_string());
                }
            }
        }
    }
    pub fn attach_instance(&mut self, requests: crossbeam_channel::Receiver<()>) {
        self.instance_requests = Some(requests);
    }
    fn begin_key_capture(&mut self, ctx: &egui::Context) {
        self.begin_binding_capture(ctx, None);
    }
    fn begin_binding_capture(&mut self, ctx: &egui::Context, target: Option<String>) {
        self.hotkey.take();
        self.binding_hotkeys.clear();
        self.key_capture_target = target;
        self.key_capture = Some(KeyCapture::default());
        self.key_capture_error = None;
        if let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
    }
    fn cancel_key_capture(&mut self) {
        self.key_capture = None;
        self.key_capture_target = None;
        self.key_capture_error = None;
        self.register_hotkey();
    }
    fn capture_keys(&mut self, ctx: &egui::Context) {
        let Some(capture) = self.key_capture.as_mut() else {
            return;
        };
        let result = ctx.input(|i| capture.update(&i.events, |key| i.key_down(key)));
        match result {
            CaptureResult::Waiting => {}
            CaptureResult::Cancelled => self.cancel_key_capture(),
            CaptureResult::Ready(binding) => {
                let parsed = crate::hotkey::parse(&binding).ok();
                let duplicate = (self.key_capture_target.is_some()
                    && crate::hotkey::parse(&self.settings.hotkey).ok() == parsed)
                    || self.settings.clip_bindings.iter().any(|b| {
                        b.enabled
                            && Some(&b.id) != self.key_capture_target.as_ref()
                            && crate::hotkey::parse(&b.hotkey).ok() == parsed
                    });
                if duplicate {
                    self.key_capture_error = Some(
                        "That shortcut belongs to another clip bind. Choose another key.".into(),
                    );
                    return;
                }
                match Hotkey::register(&binding) {
                    Ok(probe) => {
                        drop(probe);
                        if let Some(target) = self.key_capture_target.take() {
                            if let Some(preset) = self
                                .settings
                                .clip_bindings
                                .iter_mut()
                                .find(|b| b.id == target)
                            {
                                preset.hotkey = binding;
                            }
                        } else {
                            self.settings.hotkey = binding;
                        }
                        self.key_capture = None;
                        self.key_capture_error = None;
                        self.register_hotkey();
                        self.persist();
                        self.status = "Clip keybind saved.".into();
                    }
                    Err(_) => {
                        self.key_capture_error = Some(
                            "That shortcut is in use. Press another key, or Esc to cancel.".into(),
                        )
                    }
                }
            }
        }
    }
    fn keybind_button(&mut self, ui: &mut egui::Ui) {
        let label = if let Some(capture) = &self.key_capture
            && self.key_capture_target.is_none()
        {
            capture
                .pending_label()
                .map(|key| format!("release {key} to save"))
                .unwrap_or_else(|| "press a key…".into())
        } else {
            self.settings.hotkey.clone()
        };
        if ui
            .button(label)
            .on_hover_text("Click, then press a key or combination. Esc cancels.")
            .clicked()
        {
            if self.key_capture.is_some() {
                self.cancel_key_capture();
            } else {
                self.begin_key_capture(ui.ctx());
            }
        }
    }
    fn refresh(&mut self) {
        if self.inventory_rx.is_some() {
            return;
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.inventory_rx = Some(rx);
        self.last_inventory_refresh = Instant::now();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<_> {
                let mut sources = capture::enumerate()?;
                if std::env::args().any(|a| a == "--auto-apps-test") {
                    sources.retain(|s| s.name.starts_with("NOCLIP AUTO TEST"));
                }
                Ok((sources, audio::microphones()?))
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
        });
    }
    fn poll_inventory(&mut self) {
        let Some(result) = self.inventory_rx.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return;
        };
        self.inventory_rx = None;
        match result {
            Ok((sources, microphones)) => {
                let first = !self.inventory_loaded;
                self.inventory_loaded = true;
                let previous: HashSet<_> = self.sources.iter().map(|s| s.id.clone()).collect();
                let changed_choices = self.settings.discover_apps(&sources);
                self.settings.remap_displays(&sources);
                self.sources = sources;
                self.microphones = microphones;
                if self.settings.capture_all_mics {
                    self.settings.microphones =
                        self.microphones.iter().map(|m| m.id.clone()).collect();
                }
                for mic in &self.microphones {
                    self.settings
                        .microphone_names
                        .insert(mic.id.clone(), mic.name.clone());
                }
                for s in &self.sources {
                    if (first || !previous.contains(&s.id))
                        && !matches!(s.kind, SourceKind::Audio { .. })
                        && self.settings.source_records(s)
                    {
                        self.selected.insert(s.id.clone());
                    }
                }
                self.selected
                    .retain(|id| self.sources.iter().any(|s| &s.id == id));
                self.apply_all_options();
                if first {
                    self.arm_binding_sources();
                }
                if !self.sources.iter().any(|s| s.id == self.default_id) {
                    self.default_id = self
                        .sources
                        .iter()
                        .find(|s| {
                            s.app == self.settings.default_app
                                && !matches!(s.kind, SourceKind::Audio { .. })
                        })
                        .or_else(|| {
                            self.sources.iter().find(|s| {
                                self.settings.default_app.is_empty()
                                    && self.selected.contains(&s.id)
                            })
                        })
                        .map(|s| s.id.clone())
                        .unwrap_or_default();
                }
                if self.live_id.is_empty() || !self.sources.iter().any(|s| s.id == self.live_id) {
                    self.live_id = self.default_id.clone();
                }
                self.last_foreground = 0;
                if changed_choices {
                    self.persist();
                }
                if self.recording {
                    self.sync_recording_sources();
                }
                if self.recording && self.settings.capture_all_mics {
                    self.update_microphones();
                }
                if first && self.startup_pending {
                    self.startup_pending = false;
                    if self.selected.is_empty() && !self.settings.waits_for_apps() {
                        self.status = "Recording on launch is enabled. Select a screen/application and start recording once to remember it.".into();
                    } else {
                        self.start_stop();
                    }
                }
            }
            Err(error) => self.error = Some(format!("Could not refresh sources: {error}")),
        }
    }
    fn watch_applications(&mut self) {
        if self.test_mode && std::env::args().any(|a| a == "--performance-ui-test") {
            return;
        }
        if self.inventory_rx.is_none()
            && self.last_inventory_refresh.elapsed() >= Duration::from_secs(1)
            && self
                .window_watcher
                .as_ref()
                .is_some_and(|watch| watch.events.try_recv().is_ok())
        {
            self.refresh();
        }
    }
    fn sync_recording_sources(&mut self) {
        if self.recording && !self.transitioning {
            let _ = self.backend.tx.send(Request::Sources {
                sources: self.sources.clone(),
                selected: self.selected.iter().cloned().collect(),
                settings: Box::new(self.settings.clone()),
            });
        }
    }
    fn update_microphones(&mut self) {
        self.persist();
        if self.recording {
            let _ = self.backend.tx.send(Request::Microphones {
                selected: self.settings.microphones.clone(),
                all: self.settings.capture_all_mics,
            });
        }
    }
    fn follow_foreground(&mut self) {
        if self.test_mode
            || !self.settings.follow_recorded_app
            || !self.recording
            || self.last_focus_poll.elapsed() < Duration::from_millis(60)
        {
            return;
        }
        self.last_focus_poll = Instant::now();
        let (hwnd, pid, monitor) = runtime::foreground();
        if hwnd == 0 || hwnd == self.last_foreground {
            return;
        }
        self.last_foreground = hwnd;
        if pid == std::process::id() {
            return;
        }
        if let Some(id) = runtime::focused_source(&self.sources, &self.active, hwnd, pid, &monitor)
        {
            self.select_source(id.to_owned());
        }
    }
    fn apply_all_options(&mut self) {
        for s in &self.sources {
            if self.settings.capture_all_displays && matches!(s.kind, SourceKind::Monitor { .. }) {
                self.selected.insert(s.id.clone());
            }
            if self.settings.capture_all_audio
                && !matches!(s.kind, SourceKind::Monitor { .. })
                && !self.settings.audio_apps.contains(&s.app)
            {
                self.settings.audio_apps.push(s.app.clone());
            }
        }
    }
    fn persist(&mut self) {
        if self.test_mode {
            return;
        }
        let remembered_closed = self
            .settings
            .armed_apps
            .iter()
            .filter(|app| !self.sources.iter().any(|s| &s.app == *app))
            .cloned();
        self.settings.armed_apps = remembered_closed
            .chain(
                self.sources
                    .iter()
                    .filter(|s| self.selected.contains(&s.id))
                    .map(|s| s.app.clone()),
            )
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if let Some(source) = self.sources.iter().find(|s| s.id == self.default_id) {
            self.settings.default_app = source.app.clone();
        }
        if let Err(e) = model::save_settings(&self.settings) {
            self.error = Some(e.to_string());
        }
    }
    fn select_source(&mut self, id: String) {
        self.live_id = id;
        self.texture = None;
        self.last_pixels = None;
    }
    fn select_clip(&mut self, index: usize, ctx: &egui::Context) {
        if let Some(editor) = &mut self.editor {
            if editor.clip.id == self.clips[index].id {
                editor.open = true;
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::from_hash_of("noclip-clip-editor"),
                    egui::ViewportCommand::Focus,
                );
                return;
            }
            if editor.busy {
                self.error = Some("Finish the current export before opening another clip.".into());
                return;
            }
        }
        self.editor.take();
        match crate::editor::ClipEditor::new(self.clips[index].clone(), &self.settings, ctx) {
            Ok(editor) => {
                self.preview_worker.take();
                self.preview_key.clear();
                self.editor = Some(editor);
            }
            Err(e) => self.error = Some(format!("Could not open the editor: {e:#}")),
        }
    }
    fn sync_preview(&mut self, ctx: &egui::Context, fps: u32) {
        if self.visual_fixture {
            return;
        }
        if fps == 0 || self.editor.as_ref().is_some_and(|editor| editor.open) {
            if let Some(worker) = self.preview_worker.take() {
                worker.stop_background();
            }
            self.preview_key.clear();
            return;
        }
        if self.last_preview_update.elapsed() < runtime::repaint_interval(fps) {
            return;
        }
        self.last_preview_update = Instant::now();
        if self.live_id.is_empty() {
            self.live_id = self.default_id.clone();
        }
        let source = self
            .sources
            .iter()
            .find(|s| s.id == self.live_id && !matches!(s.kind, SourceKind::Audio { .. }))
            .cloned();
        let shared = self.recording && self.active.contains(&self.live_id);
        let key = format!(
            "{}:{}",
            if shared { "recording" } else { "preview" },
            self.live_id
        );
        if self.preview_key != key {
            if let Some(worker) = self.preview_worker.take() {
                worker.stop_background();
            }
            self.preview_epoch += 1;
            self.last_pixels = None;
            self.texture = None;
            self.preview_note = None;
            self.preview_key = key;
            if !shared && let Some(s) = source {
                self.preview_worker = Some(capture::PreviewWorker::start(s, self.settings.cursor));
            }
        }
        if let Some(worker) = &self.preview_worker
            && let Some(e) = worker.take_error()
        {
            self.preview_note = Some(e);
        }
        if let Some(worker) = &self.preview_worker {
            worker.set_fps(fps);
        }
        let frame = if shared {
            self.backend.frame_for(&self.live_id)
        } else {
            self.preview_worker.as_ref().and_then(|w| w.frame())
        };
        if let Some(frame) = frame
            && self
                .last_pixels
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &frame.bytes))
            && self
                .preview_converter
                .tx
                .try_send((self.preview_epoch, frame.clone()))
                .is_ok()
        {
            self.last_pixels = Some(frame.bytes);
        }
        if let Some((epoch, image)) = self.preview_converter.latest.lock().unwrap().take() {
            if epoch != self.preview_epoch {
                return;
            }
            if let Some(texture) = &mut self.texture {
                texture.set(egui::ImageData::Color(image), egui::TextureOptions::LINEAR);
            } else {
                self.texture = Some(ctx.load_texture(
                    "live-application",
                    egui::ImageData::Color(image),
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
    }
    fn start_stop(&mut self) {
        if self.transitioning {
            return;
        }
        if self.recording {
            let _ = self.backend.tx.send(Request::Stop);
            self.transitioning = true;
            self.status = "Stopping recording…".into();
        } else {
            self.arm_binding_sources();
            if self.selected.is_empty()
                && self.sources.iter().any(|s| {
                    s.id == self.live_id
                        && (matches!(s.kind, SourceKind::Monitor { .. })
                            || self.settings.source_records(s))
                })
            {
                self.selected.insert(self.live_id.clone());
            }
            if self.selected.is_empty() && !self.settings.waits_for_apps() {
                self.error = Some("Choose an application or display, then check rec.".into());
                return;
            }
            if !self.selected.contains(&self.default_id) {
                self.default_id = if self.selected.contains(&self.live_id) {
                    self.live_id.clone()
                } else {
                    self.sources
                        .iter()
                        .find(|s| self.selected.contains(&s.id))
                        .map(|s| s.id.clone())
                        .unwrap_or_default()
                };
            }
            self.persist();
            self.error = None;
            self.transitioning = true;
            let _ = self.backend.tx.send(Request::Start {
                sources: self.sources.clone(),
                selected: self.selected.iter().cloned().collect(),
                settings: Box::new(self.settings.clone()),
            });
        }
    }
    fn save_replay(&mut self, id: String) {
        if !self.recording || self.transitioning {
            self.error = Some("Start recording first, then use clip or your hotkey.".into());
            return;
        }
        if !self.active.contains(&id) {
            self.error = Some(
                "That screen or app is not ready yet. Capture is reconnecting; wait a few seconds and try again."
                    .into(),
            );
            return;
        }
        self.busy = true;
        self.error = None;
        crate::diagnostics::record("clip", &format!("Saving replay from {id}"));
        self.picker = false;
        let _ = self.backend.tx.send(Request::Save {
            source_id: id,
            selection: None,
        });
    }
    fn save_default_replay(&mut self) {
        if let Some(source) = runtime::default_clip_source(
            &self.sources,
            &self.active,
            &self.default_id,
            &self.live_id,
        ) {
            self.save_replay(source.id.clone());
        } else {
            self.error = Some("No screen or app is producing a replay yet. Selected captures are reconnecting; try again after the buffer warms up.".into());
            self.notify_clip_error();
        }
    }
    fn notify_clip_error(&self) {
        if let Some(error) = &self.error {
            crate::diagnostics::record("clip-error", error);
            self.notifications.failed(error);
        }
    }
    fn show(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        self.native_window.restore();
        for command in [
            egui::ViewportCommand::Visible(true),
            egui::ViewportCommand::Minimized(false),
            egui::ViewportCommand::Focus,
        ] {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, command);
        }
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    fn connect_tray(&mut self, ctx: &egui::Context) {
        let (tx, rx) = crossbeam_channel::unbounded();
        self.tray_events = rx;
        let ctx = ctx.clone();
        let show = self.tray_show.clone();
        let window = self.native_window;
        tray_icon::menu::MenuEvent::set_event_handler(Some(
            move |event: tray_icon::menu::MenuEvent| {
                // Windows can stop redrawing a hidden/minimized viewport. Restore
                // the native root before asking the UI to consume its menu action.
                if event.id == show {
                    window.restore();
                }
                let _ = tx.send(event);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            },
        ));
    }
    fn hotkey_pressed(&mut self, _ctx: &egui::Context) {
        if !self.recording {
            self.error = Some("The replay buffer is off. Start recording before clipping.".into());
            self.notify_clip_error();
            return;
        }
        if self.busy {
            return;
        }
        self.save_default_replay();
    }
    fn save_binding(&mut self, id: &str) {
        if self.busy || self.transitioning {
            return;
        }
        self.error = None;
        let Some(binding) = self
            .settings
            .clip_bindings
            .iter()
            .find(|b| b.id == id)
            .cloned()
        else {
            return;
        };
        if !self.recording {
            self.error = Some("Start recording before using this clip bind.".into());
            return;
        }
        if binding.group {
            let targets = binding.video_targets();
            if targets.is_empty() {
                self.error = Some("Add a screen or application to this group first.".into());
                return;
            }
            let mut ids = vec![];
            for target in targets {
                let Some(source) = target.resolve(&self.sources, &self.active, &self.live_id)
                else {
                    self.error = Some(format!(
                        "{}: {} is not ready yet. Its capture is reconnecting; try again after the buffer warms up.",
                        binding.name,
                        target.label()
                    ));
                    return;
                };
                if ids.contains(&source.id) {
                    self.error = Some("Two group entries currently refer to the same app window. Update those entries before clipping.".into());
                    return;
                }
                ids.push(source.id.clone());
            }
            self.busy = true;
            self.status = format!("Saving group {} without opening the editor…", binding.name);
            let _ = self.backend.tx.send(Request::SaveGroup {
                source_ids: ids,
                tracks: binding.selected_tracks(),
                name: binding.name,
                max_mb: binding.max_mb,
            });
            return;
        }
        let Some(source) = binding
            .video
            .as_ref()
            .and_then(|v| v.resolve(&self.sources, &self.active, &self.live_id))
        else {
            self.error = Some(format!(
                "{}: its selected screen/application is not recording. Enable rec for that source first.",
                binding.name
            ));
            return;
        };
        self.busy = true;
        self.status = format!("Saving {} with only its selected tracks…", binding.name);
        let _ = self.backend.tx.send(Request::Save {
            source_id: source.id.clone(),
            selection: Some(binding.tracks),
        });
    }
    fn events(&mut self, ctx: &egui::Context) {
        if self
            .instance_requests
            .as_ref()
            .is_some_and(|rx| rx.try_iter().count() > 0)
        {
            self.show(ctx);
        }
        while let Ok(event) = self.backend.rx.try_recv() {
            match event {
                Event::Status(s) => self.status = s,
                Event::Error(e) => {
                    crate::diagnostics::record("error", &e);
                    let saving = self.busy;
                    self.error = Some(e);
                    self.transitioning = false;
                    self.busy = false;
                    if saving {
                        self.notify_clip_error();
                    }
                }
                Event::Started { encoder, sources } => {
                    self.last_foreground = 0;
                    self.encoder = encoder;
                    self.active = sources;
                    self.recording = true;
                    self.transitioning = false;
                    self.started = Some(Instant::now());
                    self.status = "Recording selected screens/apps. No application selection is required for monitor clips.".into();
                }
                Event::Stopped => {
                    self.microphone_status.clear();
                    self.active.clear();
                    self.recording = false;
                    self.transitioning = false;
                    self.status = "Recording stopped. Saved clips are kept below.".into();
                }
                Event::ActiveSources(sources) => {
                    self.active = sources;
                    if self.recording && self.active.is_empty() && !self.busy {
                        self.status =
                            "Captures are reconnecting. No replay video is ready yet.".into();
                    } else if self.recording && !self.busy {
                        self.status = format!(
                            "{} video sources recording. Monitor-only clipping is ready.",
                            self.active.len()
                        );
                    }
                }
                Event::Saved(clip) => {
                    self.error = None;
                    let video_count = clip.video_tracks().len();
                    let audio_count = clip.audio.len();
                    self.clips.insert(0, *clip);
                    self.busy = false;
                    self.status = format!(
                        "Clip saved: {video_count} video / {audio_count} audio tracks. Click its thumbnail to edit."
                    );
                    self.clips_open = true;
                    self.notifications.captured("saved to your clip library");
                }
                Event::GroupLibrary(clip) => {
                    self.clips.insert(0, *clip);
                    self.clips_open = true;
                }
                Event::GroupReady { outputs, omitted } => {
                    self.error = None;
                    self.status = format!(
                        "Group saved: {} ready-to-share MP4 files. Open clips, then share last group.",
                        outputs.len()
                    );
                    let count = outputs.len();
                    self.group_outputs = outputs;
                    self.group_notice = None;
                    if !omitted.is_empty() {
                        let notice = format!("Saved without unavailable {}.", omitted.join(", "));
                        crate::diagnostics::record("clip-warning", &notice);
                        self.status.push_str(&format!(" {notice}"));
                        self.group_notice = Some(notice);
                    }
                    self.busy = false;
                    self.notifications.captured(&format!(
                        "{count} files saved{}",
                        if self.group_notice.is_some() {
                            " / some audio unavailable"
                        } else {
                            ""
                        }
                    ));
                }
                Event::JobDone => self.busy = false,
                Event::Microphones(values) => {
                    self.microphone_status = values
                        .into_iter()
                        .map(|value| (value.id.clone(), value))
                        .collect()
                }
            }
        }
        if self.key_capture.is_none()
            && self
                .hotkey
                .as_ref()
                .is_some_and(|h| h.events.try_iter().count() > 0)
        {
            self.hotkey_pressed(ctx);
        }
        if self.key_capture.is_none() {
            let pressed: Vec<_> = self
                .binding_hotkeys
                .iter()
                .filter(|(_, key)| key.events.try_iter().count() > 0)
                .map(|(id, _)| id.clone())
                .collect();
            for id in pressed {
                self.save_binding(&id);
                if self.error.is_some() && !self.busy {
                    self.notify_clip_error();
                }
            }
        }
        while let Ok(event) = self.tray_events.try_recv() {
            if event.id == self.tray_show {
                self.show(ctx);
            }
            if event.id == self.tray_clip {
                self.hotkey_pressed(ctx);
            }
            if event.id == self.tray_quit {
                self.quit = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        compact_logo(ui);
        ui.add_space(8.);
        if section_button(ui, "settings", self.settings_open).clicked() {
            self.settings_open = !self.settings_open;
        }
        if self.settings_open {
            outlined()
                .inner_margin(12.)
                .show(ui, |ui| self.settings_controls(ui));
        }
        let locked = self.transitioning;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.inventory_rx.is_none(),
                    egui::Button::new("refresh sources"),
                )
                .clicked()
            {
                self.refresh();
            }
            if self.inventory_rx.is_some() {
                ui.spinner();
            }
        });
        ui.add_enabled_ui(!locked, |ui| {
            if ui
                .checkbox(
                    &mut self.settings.capture_all_displays,
                    "capture all displays",
                )
                .changed()
            {
                if !self.settings.capture_all_displays {
                    for s in &self.sources {
                        if matches!(s.kind, SourceKind::Monitor { .. }) {
                            self.selected.remove(&s.id);
                        }
                    }
                }
                self.apply_all_options();
                self.persist();
                self.sync_recording_sources();
            }
            if ui
                .checkbox(
                    &mut self.settings.capture_all_audio,
                    "capture all application audio",
                )
                .changed()
            {
                if !self.settings.capture_all_audio {
                    self.settings.audio_apps.clear();
                }
                self.apply_all_options();
                for source in &self.sources {
                    if !matches!(source.kind, SourceKind::Monitor { .. }) {
                        self.settings.remember_app(&source.app, None);
                    }
                }
                self.persist();
                self.sync_recording_sources();
            }
        });
        ui.separator();
        self.groups_ui(ui);
        ui.separator();
        ui.heading("microphone inputs");
        ui.small(
            "Select several inputs to keep separate tracks. Mic switches apply while recording.",
        );
        if ui
            .add_enabled(
                !self.transitioning,
                egui::Checkbox::new(
                    &mut self.settings.capture_all_mics,
                    "record all microphone inputs",
                ),
            )
            .changed()
        {
            self.settings.microphones = if self.settings.capture_all_mics {
                self.microphones.iter().map(|m| m.id.clone()).collect()
            } else {
                vec![]
            };
            self.update_microphones();
        }
        let microphones = self.microphones.clone();
        if microphones.is_empty() {
            ui.small(
                "No active inputs found. Connect or enable a microphone, then refresh sources.",
            );
        }
        for mic in &microphones {
            outlined().inner_margin(6.).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    group_ui::drag_handle(
                        ui,
                        GroupSource::Microphone {
                            id: mic.id.clone(),
                            name: mic.name.clone(),
                        },
                    );
                    ui.add(egui::Label::new(RichText::new(&mic.name).size(13.)).wrap());
                });
                ui.horizontal(|ui| {
                    let mut armed = self.settings.capture_all_mics
                        || self.settings.microphones.contains(&mic.id);
                    if ui
                        .add_enabled(!self.transitioning, egui::Checkbox::new(&mut armed, "rec"))
                        .changed()
                    {
                        toggle(&mut self.settings.microphones, &mic.id, armed);
                        self.settings.capture_all_mics = false;
                        self.update_microphones();
                    }
                    if mic.is_default {
                        ui.small("Windows default");
                    }
                    if let Some(status) = self.microphone_status.get(&mic.id) {
                        ui.small(if status.live {
                            "live"
                        } else {
                            "waiting / unavailable"
                        });
                    }
                });
                if let Some(status) = self.microphone_status.get(&mic.id) {
                    ui.add(
                        egui::ProgressBar::new(status.level.sqrt().clamp(0., 1.))
                            .desired_height(6.)
                            .fill(WHITE),
                    );
                }
            });
        }
        let unavailable: Vec<_> = self
            .settings
            .microphones
            .iter()
            .filter(|id| !microphones.iter().any(|m| &m.id == *id))
            .cloned()
            .collect();
        for id in unavailable {
            let name = self
                .settings
                .microphone_names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| id.clone());
            ui.add(egui::Label::new(format!("{name} / disconnected")).wrap());
            if ui.small_button("remove unavailable input").clicked() {
                self.settings.microphones.retain(|i| i != &id);
                self.update_microphones();
            }
        }
        ui.separator();
        ui.heading("displays");
        let displays: Vec<_> = self
            .sources
            .iter()
            .filter(|s| matches!(s.kind, SourceKind::Monitor { .. }))
            .cloned()
            .collect();
        for source in displays {
            self.source_row(ui, &source);
        }
        ui.separator();
        ui.heading("applications");
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("find application")
                .desired_width(f32::INFINITY),
        );
        let search = self.search.to_lowercase();
        let windows: Vec<_> = self
            .sources
            .iter()
            .filter(|s| {
                matches!(s.kind, SourceKind::Window { .. })
                    && format!("{} {}", s.app, s.name)
                        .to_lowercase()
                        .contains(&search)
            })
            .cloned()
            .collect();
        if windows.is_empty() {
            ui.small("Open an application, then refresh sources.");
        }
        for source in windows {
            self.source_row(ui, &source);
        }
        if let Some(source) = self.sources.iter().find(|s| s.id == self.default_id) {
            ui.label(format!("hotkey app: {}", source.app));
        }
        ui.separator();
        ui.heading("application audio tracks");
        let mut seen = HashSet::new();
        let apps: Vec<_> = self
            .sources
            .iter()
            .filter(|s| !matches!(s.kind, SourceKind::Monitor { .. }) && seen.insert(s.app.clone()))
            .map(|s| s.app.clone())
            .collect();
        for app in apps {
            outlined().inner_margin(6.).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    group_ui::drag_handle(ui, GroupSource::Audio { app: app.clone() });
                    ui.add(egui::Label::new(RichText::new(&app).size(13.)).wrap());
                });
                ui.horizontal(|ui| {
                    let mut armed = self.settings.audio_apps.contains(&app);
                    if ui
                        .add_enabled(!locked, egui::Checkbox::new(&mut armed, "rec"))
                        .changed()
                    {
                        toggle(&mut self.settings.audio_apps, &app, armed);
                        self.settings.capture_all_audio = false;
                        self.settings.remember_app(&app, None);
                        self.persist();
                        self.sync_recording_sources();
                    }
                    let mut muted = self.settings.muted_audio.contains(&app);
                    if ui.checkbox(&mut muted, "mute in new clips").changed() {
                        toggle(&mut self.settings.muted_audio, &app, muted);
                        self.settings.remember_app(&app, None);
                        self.persist();
                    }
                });
            });
        }
    }
    fn source_row(&mut self, ui: &mut egui::Ui, source: &Source) {
        let viewing = self.live_id == source.id;
        outlined().inner_margin(6.).show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(target) = VideoTarget::for_source(source) {
                    group_ui::drag_handle(ui, GroupSource::Video(target));
                }
                let label = if matches!(source.kind, SourceKind::Monitor { .. }) {
                    source.app.clone()
                } else {
                    source.app.trim_end_matches(".exe").to_owned()
                };
                let name = ui.add_sized(
                    [ui.available_width() - 74., 30.],
                    egui::Button::new(RichText::new(label).color(if viewing {
                        BLACK
                    } else {
                        WHITE
                    }))
                    .fill(if viewing { WHITE } else { BLACK }),
                );
                if name.on_hover_text(&source.name).clicked() {
                    self.select_source(source.id.clone());
                }
                let mut armed = self.selected.contains(&source.id);
                if ui
                    .add_enabled(!self.transitioning, egui::Checkbox::new(&mut armed, "rec"))
                    .changed()
                {
                    if armed {
                        self.selected.insert(source.id.clone());
                        if self.default_id.is_empty() {
                            self.default_id = source.id.clone();
                        }
                        if matches!(source.kind, SourceKind::Window { .. })
                            && self
                                .settings
                                .app_choices
                                .get(&Settings::app_key(&source.app))
                                .is_none_or(|c| c.audio)
                            && !self.settings.audio_apps.contains(&source.app)
                        {
                            self.settings.audio_apps.push(source.app.clone());
                        }
                    } else {
                        self.selected.remove(&source.id);
                    }
                    if matches!(source.kind, SourceKind::Window { .. }) {
                        self.settings.remember_app(&source.app, Some(armed));
                    }
                    self.persist();
                    self.sync_recording_sources();
                }
            });
            ui.add(egui::Label::new(RichText::new(&source.name).size(12.)).wrap());
            if self.recording && self.selected.contains(&source.id) {
                ui.small(if !self.active.contains(&source.id) {
                    "reconnecting / not ready"
                } else if self.backend.frame_for(&source.id).is_none() {
                    "warming up"
                } else {
                    "recording"
                });
            }
            if viewing {
                ui.horizontal(|ui| {
                    if source.id == self.default_id {
                        ui.small("default clip app");
                    } else if ui.small_button("use as default").clicked() {
                        self.default_id = source.id.clone();
                        self.persist();
                    }
                    if ui.small_button("quality").clicked() {
                        self.source_options = if self.source_options.as_deref() == Some(&source.id)
                        {
                            None
                        } else {
                            Some(source.id.clone())
                        };
                    }
                });
            }
            if self.source_options.as_deref() == Some(&source.id) {
                let before = self.settings.profiles.get(&source.app).cloned();
                ui.add_enabled_ui(!self.transitioning, |ui| {
                    let mut custom = self.settings.profiles.contains_key(&source.app);
                    if ui.checkbox(&mut custom, "custom quality").changed() {
                        if custom {
                            self.settings.profiles.insert(
                                source.app.clone(),
                                CaptureProfile {
                                    fps: self.settings.fps,
                                    height: self.settings.height,
                                    bitrate_mbps: self.settings.bitrate_mbps,
                                },
                            );
                        } else {
                            self.settings.profiles.remove(&source.app);
                        }
                        self.persist();
                    }
                    if let Some(profile) = self.settings.profiles.get_mut(&source.app) {
                        choice(
                            ui,
                            ("height", &source.id),
                            &mut profile.height,
                            &[480, 720, 1080, 1440, 2160],
                            "p",
                        );
                        choice(
                            ui,
                            ("fps", &source.id),
                            &mut profile.fps,
                            &[24, 30, 60, 120],
                            "fps",
                        );
                        ui.add(
                            egui::DragValue::new(&mut profile.bitrate_mbps)
                                .range(2..=100)
                                .suffix(" Mbps"),
                        );
                    }
                });
                if before != self.settings.profiles.get(&source.app).cloned() {
                    self.persist();
                }
                if self.recording {
                    ui.small(
                        "Quality changes apply when this app is reopened or recording restarts.",
                    );
                }
            }
        });
    }

    fn arm_binding_sources(&mut self) {
        let available: Vec<_> = self.sources.iter().map(|s| s.id.clone()).collect();
        for bind in self.settings.clip_bindings.iter().filter(|b| b.enabled) {
            for target in bind.video_targets() {
                if let Some(source) = target.resolve(&self.sources, &available, &self.live_id) {
                    self.selected.insert(source.id.clone());
                }
            }
            let tracks = bind.selected_tracks();
            for app in &tracks.audio_apps {
                if !self.settings.audio_apps.contains(app) {
                    self.settings.audio_apps.push(app.clone());
                }
            }
            for mic in &tracks.microphones {
                if !self.settings.microphones.contains(mic) {
                    self.settings.microphones.push(mic.clone());
                }
            }
        }
    }
    fn clip_bindings_ui(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.heading("specific clip binds");
        ui.small("Each bind saves one screen/application and only the audio and mics checked below. Enabled binds arm their inputs when recording starts.");
        let videos: Vec<_> = self
            .sources
            .iter()
            .filter_map(VideoTarget::for_source)
            .collect();
        let mut seen = HashSet::new();
        let audio: Vec<_> = self
            .sources
            .iter()
            .filter(|s| !matches!(s.kind, SourceKind::Monitor { .. }) && seen.insert(s.app.clone()))
            .map(|s| s.app.clone())
            .collect();
        let microphones = self.microphones.clone();
        let mut binds = self.settings.clip_bindings.clone();
        let mut changed = false;
        let mut registration_changed = false;
        let mut capture = None;
        let mut removed = None;
        for bind in binds.iter_mut().filter(|b| !b.group) {
            ui.push_id(&bind.id,|ui| {
                outlined().inner_margin(8.).show(ui,|ui| {
                    changed |= ui.add(egui::TextEdit::singleline(&mut bind.name).hint_text("clip bind name").desired_width(ui.available_width())).changed();
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut bind.enabled,"enabled").changed() { changed=true; registration_changed=true; }
                        let label = if self.key_capture_target.as_deref()==Some(&bind.id) && self.key_capture.is_some() { "press a key…" } else { &bind.hotkey };
                        if ui.button(label).on_hover_text("Press a key or combination, then release it to save.").clicked() { capture=Some(bind.id.clone()); }
                        if ui.small_button("x").on_hover_text("Remove this clip bind").clicked() { removed=Some(bind.id.clone()); }
                    });
                    if let Some(error)=self.binding_errors.get(&bind.id) { ui.small(error); }
                    if self.key_capture_target.as_deref()==Some(&bind.id) && let Some(error)=&self.key_capture_error { ui.small(error); }
                    egui::ComboBox::from_id_salt("clip-bind-video").width(ui.available_width()-16.).selected_text(bind.video.as_ref().map(VideoTarget::label).unwrap_or_else(|| "choose screen/application".into())).show_ui(ui,|ui| {
                        for target in &videos { changed |= ui.selectable_value(&mut bind.video,Some(target.clone()),target.label()).changed(); }
                    });
                    ui.horizontal(|ui| {
                        ui.label("save last");
                        changed |= ui.add(egui::DragValue::new(&mut bind.tracks.seconds).range(1..=self.settings.replay_seconds.max(1)).suffix(" sec")).changed();
                    });
                    egui::CollapsingHeader::new("audio + microphone selection").default_open(false).show(ui,|ui| {
                        ui.label("application audio");
                        let mut choices=audio.clone(); for selected in &bind.tracks.audio_apps { if !choices.contains(selected) { choices.push(selected.clone()); } }
                        for app in choices {
                            let mut selected=bind.tracks.audio_apps.contains(&app);
                            if ui.checkbox(&mut selected,&app).changed() { toggle(&mut bind.tracks.audio_apps,&app,selected); changed=true; }
                        }
                        ui.separator(); ui.label("microphones");
                        let mut choices: Vec<_> = microphones.iter().map(|m|(m.id.clone(),m.name.clone())).collect();
                        for id in &bind.tracks.microphones { if !choices.iter().any(|(i,_)|i==id) { choices.push((id.clone(),format!("{} / disconnected",self.settings.microphone_names.get(id).unwrap_or(id)))); } }
                        for (id,name) in choices {
                            let mut selected=bind.tracks.microphones.contains(&id);
                            if ui.checkbox(&mut selected,name).changed() { toggle(&mut bind.tracks.microphones,&id,selected); changed=true; }
                        }
                    });
                    ui.small(format!("1 video / {} app audio / {} mic tracks",bind.tracks.audio_apps.len(),bind.tracks.microphones.len()));
                    if self.recording && ui.add_enabled(!self.busy,egui::Button::new("save this clip now")).clicked() { self.save_binding(&bind.id); }
                    if self.recording { ui.small("Restart recording after changing the video or app audio inputs. Mics can be enabled live."); }
                });
            });
        }
        if let Some(id) = removed {
            binds.retain(|b| b.id != id);
            changed = true;
            registration_changed = true;
            if self.key_capture_target.as_ref() == Some(&id) {
                self.key_capture = None;
                self.key_capture_target = None;
            }
        }
        if ui.button("+ add clip bind").clicked() {
            let used: Vec<_> = std::iter::once(&self.settings.hotkey)
                .chain(binds.iter().map(|b| &b.hotkey))
                .filter_map(|key| crate::hotkey::parse(key).ok())
                .collect();
            let key = (1..=24)
                .map(|n| format!("Ctrl+Shift+F{n}"))
                .find(|key| crate::hotkey::parse(key).is_ok_and(|key| !used.contains(&key)))
                .unwrap_or_else(|| "Ctrl+Alt+F8".into());
            let video = self
                .sources
                .iter()
                .find(|s| s.id == self.live_id || s.id == self.default_id)
                .and_then(VideoTarget::for_source)
                .or_else(|| videos.first().cloned());
            binds.push(ClipBinding {
                id: format!(
                    "bind-{}",
                    chrono::Local::now()
                        .timestamp_nanos_opt()
                        .unwrap_or_default()
                ),
                name: format!("clip bind {}", binds.len() + 1),
                enabled: true,
                hotkey: key,
                video,
                tracks: ClipTracks {
                    seconds: self.settings.replay_seconds.min(30),
                    ..Default::default()
                },
                group: false,
                sources: vec![],
                max_mb: None,
            });
            changed = true;
            registration_changed = true;
        }
        if changed {
            self.settings.clip_bindings = binds;
            self.persist();
            if registration_changed && self.key_capture.is_none() {
                self.register_hotkey();
            }
        }
        if let Some(id) = capture {
            self.begin_binding_capture(ui.ctx(), Some(id));
        }
    }
    fn settings_controls(&mut self, ui: &mut egui::Ui) {
        if ui
            .checkbox(
                &mut self.settings.auto_record_new_apps,
                "automatically record newly opened apps",
            )
            .changed()
        {
            self.persist();
            self.sync_recording_sources();
        }
        ui.small("Recording must be on. Each app remembers rec, app audio, mute, and custom quality when reopened.");
        if ui
            .checkbox(
                &mut self.settings.launch_at_login,
                "launch with Windows (sign-in)",
            )
            .changed()
        {
            let result = if self.test_mode {
                Ok(())
            } else {
                std::env::current_exe()
                    .map_err(anyhow::Error::from)
                    .and_then(|exe| {
                        crate::startup::set_enabled(&exe, self.settings.launch_at_login)
                    })
            };
            if let Err(error) = result {
                self.settings.launch_at_login = !self.settings.launch_at_login;
                self.error = Some(error.to_string());
            } else {
                self.persist();
            }
        }
        if ui
            .checkbox(
                &mut self.settings.record_on_launch,
                "start recording when Noclip opens",
            )
            .changed()
        {
            self.persist();
        }
        if ui
            .checkbox(
                &mut self.settings.follow_recorded_app,
                "preview follows last recorded app",
            )
            .changed()
        {
            self.last_foreground = 0;
            self.persist();
        }
        ui.small("UI / preview: 60 FPS focused, 15 FPS in background; paused when minimized. Recording FPS stays below.");
        ui.add_enabled_ui(!self.recording && !self.transitioning, |ui| {
            ui.label("recording defaults");
            ui.horizontal(|ui| {
                choice(
                    ui,
                    "settings-height",
                    &mut self.settings.height,
                    &[480, 720, 1080, 1440, 2160],
                    "p",
                );
                choice(
                    ui,
                    "settings-fps",
                    &mut self.settings.fps,
                    &[24, 30, 60, 120],
                    "fps",
                );
            });
            ui.horizontal(|ui| {
                ui.label("clip length");
                ui.add(
                    egui::DragValue::new(&mut self.settings.replay_seconds)
                        .range(10..=300)
                        .suffix(" sec"),
                );
            });
            ui.horizontal(|ui| {
                ui.label("bitrate");
                ui.add(
                    egui::DragValue::new(&mut self.settings.bitrate_mbps)
                        .range(2..=100)
                        .suffix(" Mbps"),
                );
            });
            egui::ComboBox::from_id_salt("encoder")
                .selected_text(format!("encoder: {}", self.settings.encoder))
                .show_ui(ui, |ui| {
                    for value in ["Auto", "NVIDIA", "AMD", "Intel", "CPU"] {
                        ui.selectable_value(&mut self.settings.encoder, value.into(), value);
                    }
                });
            ui.checkbox(&mut self.settings.cursor, "record cursor");
        });
        ui.separator();
        ui.label("clip keybind");
        self.keybind_button(ui);
        if self.key_capture.is_some() {
            ui.small("Press a key or combination. Esc cancels.");
        }
        ui.small("Clip hotkeys save quietly. Use clip another app to choose a source.");
        self.clip_bindings_ui(ui);
        egui::CollapsingHeader::new("files + advanced").show(ui,|ui|{
            ui.add_enabled_ui(!self.recording&&!self.transitioning,|ui|{
                ui.label(RichText::new(self.settings.output_dir.display().to_string()).size(11.));
                if ui.button("change save folder").clicked()&&let Some(path)=rfd::FileDialog::new().pick_folder(){
                    self.settings.output_dir=path;self.clips=model::load_clips(&self.settings.output_dir);self.select_source(self.live_id.clone());self.persist();
                }
                ui.label("FFmpeg (empty = automatic)");
                ui.add(egui::TextEdit::singleline(&mut self.settings.ffmpeg_path).desired_width(ui.available_width()));
                if ui.button("locate FFmpeg").clicked()&&let Some(path)=rfd::FileDialog::new().add_filter("FFmpeg",&["exe"]).pick_file(){self.settings.ffmpeg_path=path.display().to_string();self.persist();}
            });
            ui.small("Minimized or protected windows may stop updating. Use display capture for incompatible games.");
        });
        if ui.button("save settings").clicked() {
            self.persist();
            self.status = "Settings saved.".into();
        }
    }

    fn top_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            outlined().inner_margin(7.).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!self.recording && !self.transitioning, |ui| {
                        let app = self
                            .sources
                            .iter()
                            .find(|s| s.id == self.live_id)
                            .map(|s| s.app.clone());
                        let profile = app
                            .as_ref()
                            .and_then(|a| self.settings.profiles.get(a))
                            .cloned()
                            .unwrap_or(CaptureProfile {
                                height: self.settings.height,
                                fps: self.settings.fps,
                                bitrate_mbps: self.settings.bitrate_mbps,
                            });
                        let mut height = profile.height;
                        let mut fps = profile.fps;
                        choice(
                            ui,
                            "quick-height",
                            &mut height,
                            &[480, 720, 1080, 1440, 2160],
                            "p",
                        );
                        choice(ui, "quick-fps", &mut fps, &[24, 30, 60, 120], "fps");
                        if height != profile.height || fps != profile.fps {
                            if let Some(app) = app {
                                self.settings.profiles.insert(
                                    app,
                                    CaptureProfile {
                                        height,
                                        fps,
                                        ..profile
                                    },
                                );
                            } else {
                                self.settings.height = height;
                                self.settings.fps = fps;
                            }
                            self.persist();
                        }
                        let previous_length = self.settings.replay_seconds;
                        ui.add(
                            egui::DragValue::new(&mut self.settings.replay_seconds)
                                .range(10..=300)
                                .suffix(" sec clips"),
                        );
                        if previous_length != self.settings.replay_seconds {
                            self.persist();
                        }
                    });
                });
            });
            if ui
                .add_enabled(
                    self.recording && !self.busy && !self.transitioning,
                    primary("clip"),
                )
                .on_hover_text("Save a synchronized replay with every armed video source")
                .clicked()
            {
                self.save_default_replay();
            }
            self.keybind_button(ui);
        });
        ui.horizontal(|ui| {
            let title = self
                .sources
                .iter()
                .find(|s| s.id == self.live_id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "screen / app preview".into());
            ui.add_sized(
                [(ui.available_width() - 190.).max(60.), 32.],
                egui::Label::new(title).truncate(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.transitioning,
                        egui::Button::new(if self.recording {
                            "stop recording"
                        } else {
                            "start recording"
                        }),
                    )
                    .clicked()
                {
                    self.start_stop();
                }
            });
        });
    }

    fn preview_canvas(&mut self, ui: &mut egui::Ui, available: Vec2) {
        let (rect, _) = ui.allocate_exact_size(available, egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 0., if self.texture.is_some() { BLACK } else { WHITE });
        if let Some(texture) = &self.texture {
            let size = texture.size_vec2();
            let scale = (rect.width() / size.x).min(rect.height() / size.y);
            let image_rect = egui::Rect::from_center_size(rect.center(), size * scale);
            painter.image(
                texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                WHITE,
            );
        } else {
            let text = if let Some(note) = &self.preview_note {
                format!("preview unavailable\n{note}")
            } else if self.live_id.is_empty() {
                "select a screen or app\nto preview what is being clipped".into()
            } else {
                "opening screen / app preview…".into()
            };
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                text,
                FontId::monospace(20.),
                BLACK,
            );
        }
        painter.rect_stroke(
            rect,
            0.,
            Stroke::new(2.0_f32, WHITE),
            egui::StrokeKind::Inside,
        );
        if self.texture.is_some() {
            let label = if self.active.contains(&self.live_id) {
                "live / recording"
            } else {
                "live preview / not recording"
            };
            let badge = egui::Rect::from_min_size(
                rect.left_top() + Vec2::splat(10.),
                Vec2::new(label.len() as f32 * 7.8 + 16., 26.),
            );
            painter.rect_filled(badge, 0., BLACK);
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                label,
                FontId::monospace(13.),
                WHITE,
            );
        }
        let handle =
            egui::Rect::from_min_size(rect.right_bottom() - Vec2::splat(24.), Vec2::splat(24.));
        let resize = ui
            .interact(
                handle,
                ui.id().with("live-preview-corner"),
                egui::Sense::drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeNwSe)
            .on_hover_text("Drag to resize the live preview");
        for offset in [5., 11., 17.] {
            painter.line_segment(
                [
                    rect.right_bottom() - Vec2::new(offset, 2.),
                    rect.right_bottom() - Vec2::new(2., offset),
                ],
                Stroke::new(2.0_f32, WHITE),
            );
        }
        if let Some(size) =
            preview_resize(ui, &resize, rect.size(), &mut self.preview_resize_origin)
        {
            self.settings.preview_width = size.x;
            self.settings.preview_height = size.y;
        }
        if resize.drag_stopped() {
            self.persist();
        }
    }

    fn clip_drawer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let title = format!(
            "clips {}  /  {} saved",
            if self.clips_open { "^" } else { "v" },
            self.clips.len()
        );
        if ui
            .add_sized(
                [
                    ui.available_width(),
                    if self.clips_open { 44. } else { 76. },
                ],
                egui::Button::new(RichText::new(title).size(20.)),
            )
            .clicked()
        {
            self.clips_open = !self.clips_open;
        }
        if self.clips_open {
            outlined().inner_margin(10.).show(ui, |ui| {
                if self.clips.is_empty() {
                    ui.label("Your saved clips will appear here.");
                    ui.small("Start recording, then press clip or your hotkey.");
                }
                let mut selected = None;
                let mut visible_thumbnails = HashSet::new();
                egui::ScrollArea::horizontal()
                    .id_salt("clip-drawer")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (index, clip) in self.clips.iter().enumerate() {
                                let chosen = self
                                    .editor
                                    .as_ref()
                                    .is_some_and(|editor| editor.clip.id == clip.id);
                                let (rect, response) = ui.allocate_exact_size(
                                    Vec2::new(220., 174.),
                                    egui::Sense::click(),
                                );
                                if ui.is_rect_visible(rect) {
                                    visible_thumbnails.insert(clip.id.clone());
                                    let thumbnail =
                                        self.thumbnails.entry(clip.id.clone()).or_insert_with(
                                            || load_thumbnail_texture(ctx, &clip.thumbnail),
                                        );
                                    let painter = ui.painter().with_clip_rect(rect);
                                    let text = if chosen { BLACK } else { WHITE };
                                    painter.rect_filled(
                                        rect,
                                        0.,
                                        if chosen { WHITE } else { BLACK },
                                    );
                                    painter.rect_stroke(
                                        rect,
                                        0.,
                                        Stroke::new(
                                            if response.hovered() { 2.0_f32 } else { 1.0_f32 },
                                            WHITE,
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                    let image_rect = egui::Rect::from_min_size(
                                        rect.min + Vec2::new(6., 6.),
                                        Vec2::new(208., 104.),
                                    );
                                    painter.rect_filled(image_rect, 0., BLACK);
                                    if let Some(texture) = thumbnail {
                                        let size = texture.size_vec2();
                                        let scale = (image_rect.width() / size.x)
                                            .min(image_rect.height() / size.y);
                                        painter.image(
                                            texture.id(),
                                            egui::Rect::from_center_size(
                                                image_rect.center(),
                                                size * scale,
                                            ),
                                            egui::Rect::from_min_max(
                                                egui::Pos2::ZERO,
                                                egui::pos2(1., 1.),
                                            ),
                                            WHITE,
                                        );
                                    } else {
                                        painter.text(
                                            image_rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "no thumbnail",
                                            FontId::monospace(12.),
                                            WHITE,
                                        );
                                    }
                                    let title = painter.layout(
                                        clip.name.clone(),
                                        FontId::monospace(11.),
                                        text,
                                        208.,
                                    );
                                    painter.galley(rect.min + Vec2::new(6., 116.), title, text);
                                    painter.text(
                                        rect.min + Vec2::new(6., 154.),
                                        egui::Align2::LEFT_TOP,
                                        format!(
                                            "{:.1}s / {} audio tracks",
                                            clip.duration,
                                            clip.audio.len()
                                        ),
                                        FontId::monospace(11.),
                                        text,
                                    );
                                }
                                if response
                                    .on_hover_text(format!("Open in editor\n{}", clip.name))
                                    .clicked()
                                {
                                    selected = Some(index);
                                }
                            }
                        });
                    });
                if self.thumbnails.len() > 64 {
                    self.thumbnails
                        .retain(|id, _| visible_thumbnails.contains(id));
                }
                if let Some(index) = selected {
                    self.select_clip(index, ctx);
                }
                if ui.small_button("open clips folder").clicked() {
                    open_folder(&self.settings.output_dir.join("Clips"));
                }
                if !self.group_outputs.is_empty() && ui.button("share last group").clicked() {
                    self.share_window =
                        crate::share::ExportWindow::from_outputs(self.group_outputs.clone(), ctx);
                    if let (Some(window), Some(notice)) =
                        (&mut self.share_window, &self.group_notice)
                    {
                        window.set_notice(notice.clone());
                    }
                }
            });
        }
    }

    fn show_editor_and_share(&mut self, ctx: &egui::Context) {
        if let Some(editor) = &mut self.editor {
            editor.show(ctx);
            if editor.return_to_recorder {
                self.hidden = false;
            }
            if let Some(path) = editor.completed_output.take() {
                let thumbnail = editor
                    .clip
                    .video_track(editor.project.video_index)
                    .map_or_else(|_| editor.clip.thumbnail.clone(), |v| v.thumbnail);
                self.share_window = Some(crate::share::ExportWindow::new(path, &thumbnail, ctx));
            }
        }
        if self.editor.as_ref().is_some_and(|e| !e.open && !e.busy) {
            self.editor.take();
        }
        if let Some(share) = &mut self.share_window {
            share.show(ctx);
        }
        if self.share_window.as_ref().is_some_and(|share| !share.open) {
            self.share_window.take();
        }
    }
    fn canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.top_controls(ui);
        ui.add_space(8.);
        ui.horizontal(|ui| {
            if ui.small_button("fit preview").clicked() {
                self.settings.preview_width = 0.;
                self.settings.preview_height = 0.;
                self.persist();
            }
            ui.small("Drag the preview's bottom-right corner to resize.");
        });
        let reserved = if self.clips_open { 300. } else { 90. };
        let size = Vec2::new(
            if self.settings.preview_width > 0. {
                self.settings.preview_width.clamp(240., 16384.)
            } else {
                ui.available_width().max(240.)
            },
            if self.settings.preview_height > 0. {
                self.settings.preview_height.clamp(135., 16384.)
            } else {
                (ui.available_height() - reserved).max(220.)
            },
        );
        self.preview_canvas(ui, size);
        ui.horizontal_wrapped(|ui| {
            if self.recording {
                ui.small(format!("{} sources recording", self.active.len()));
            } else {
                ui.small("Preview only. Start recording to enable your replay buffer.");
            }
            if self.recording
                && ui
                    .add_enabled(!self.busy, egui::Button::new("clip another app"))
                    .clicked()
            {
                self.picker = true;
            }
        });
        ui.add_space(8.);
        self.clip_drawer(ui, ctx);
    }
}

impl eframe::App for NoclipApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.capture_keys(ctx);
        self.events(ctx);
        self.watch_applications();
        self.poll_inventory();
        self.follow_foreground();
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quit
            && (self.recording
                || self.busy
                || self
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.open || editor.busy)
                || self.share_window.as_ref().is_some_and(|share| share.open))
            && self.tray.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.hidden = true;
        }
        let suspended = self.hidden || ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let fps = runtime::ui_fps(ctx.input(|i| i.focused), suspended);
        self.ui_pacer.schedule(ctx, fps);
        self.sync_preview(ctx, fps);
        if suspended {
            self.show_editor_and_share(ctx);
            return;
        }
        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::new().fill(BLACK).inner_margin(10.))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.busy || self.transitioning {
                        ui.spinner();
                    }
                    ui.add(egui::Label::new(RichText::new(&self.status).size(12.)).truncate());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.tray.is_some() && ui.small_button("hide").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                            self.hidden = true;
                        }
                        if self.recording {
                            ui.small("REC");
                        }
                    });
                });
            });
        egui::SidePanel::left("controls-resizable-v2")
            .default_width(330.)
            .width_range(240.0..=(ctx.screen_rect().width() * 0.48).clamp(280., 680.))
            .resizable(true)
            .frame(egui::Frame::new().fill(BLACK).inner_margin(18.))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("left-controls")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.sidebar(ui, ctx);
                        if egui::DragAndDrop::has_payload_of_type::<GroupSource>(ctx)
                            && let Some(pointer) = ctx.pointer_interact_pos()
                        {
                            let clip = ui.clip_rect();
                            if clip.contains(pointer) {
                                let direction = if pointer.y < clip.top() + 36. {
                                    1.
                                } else if pointer.y > clip.bottom() - 36. {
                                    -1.
                                } else {
                                    0.
                                };
                                let distance =
                                    ctx.input(|i| i.stable_dt.min(0.05)) * 500. * direction;
                                ui.scroll_with_delta(Vec2::new(0., distance));
                            }
                        }
                    });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BLACK).inner_margin(20.))
            .show(ctx, |ui| {
                if let Some(capture) = &self.key_capture {
                    outlined().inner_margin(10.).show(ui, |ui| {
                        ui.label(
                            capture
                                .pending_label()
                                .map(|s| format!("Release {s} to save. Esc cancels."))
                                .unwrap_or_else(|| {
                                    "Press your new clip key or key combination. Esc cancels."
                                        .into()
                                }),
                        );
                        if let Some(error) = &self.key_capture_error {
                            ui.small(error);
                        }
                    });
                }
                if let Some(error) = self.error.clone() {
                    outlined().inner_margin(10.).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(error).size(12.));
                            if ui.small_button("dismiss").clicked() {
                                self.error = None;
                            }
                        });
                    });
                }
                egui::ScrollArea::both()
                    .id_salt("single-page")
                    .show(ui, |ui| self.canvas(ui, ctx));
            });
        if self.picker {
            let mut open = true;
            let mut chosen = None;
            egui::Window::new("clip an application")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(460.)
                .show(ctx, |ui| {
                    for source in self.sources.iter().filter(|s| self.active.contains(&s.id)) {
                        if ui
                            .add_sized([430., 40.], egui::Button::new(&source.name))
                            .clicked()
                        {
                            chosen = Some(source.id.clone());
                        }
                    }
                });
            self.picker = open;
            if let Some(id) = chosen {
                self.save_replay(id);
            }
        }
        self.show_editor_and_share(ctx);
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.editor.take();
        self.preview_worker.take();
        self.persist();
        let _ = self.backend.tx.send(Request::Shutdown);
    }
}

pub(crate) fn configure_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "pixel".into(),
        egui::FontData::from_static(include_bytes!("../assets/Silkscreen-Regular.ttf")).into(),
    );
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, "pixel".into());
    ctx.set_fonts(fonts);
    let mut style = egui::Style {
        visuals: egui::Visuals::dark(),
        ..Default::default()
    };
    style.visuals.panel_fill = BLACK;
    style.visuals.window_fill = BLACK;
    style.visuals.extreme_bg_color = BLACK;
    style.visuals.faint_bg_color = BLACK;
    style.visuals.override_text_color = Some(WHITE);
    style.visuals.selection.bg_fill = BLACK;
    style.visuals.selection.stroke = Stroke::new(1.0_f32, WHITE);
    style.visuals.window_corner_radius = 0.into();
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.noninteractive,
        &mut style.visuals.widgets.open,
    ] {
        widget.bg_fill = BLACK;
        widget.weak_bg_fill = BLACK;
        widget.bg_stroke = Stroke::new(1.0_f32, WHITE);
        widget.fg_stroke = Stroke::new(1.0_f32, WHITE);
        widget.corner_radius = 0.into();
    }
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(2.0_f32, WHITE);
    style.spacing.item_spacing = Vec2::new(8., 10.);
    style.spacing.button_padding = Vec2::new(9., 7.);
    style.spacing.interact_size.y = 30.;
    style.interaction.resize_grab_radius_side = 10.;
    for text in [egui::TextStyle::Body, egui::TextStyle::Button] {
        style.text_styles.insert(text, FontId::monospace(15.));
    }
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::monospace(12.));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, FontId::monospace(22.));
    ctx.set_style(style);
}

fn preview_resize(
    ui: &egui::Ui,
    response: &egui::Response,
    size: Vec2,
    origin_size: &mut Option<Vec2>,
) -> Option<Vec2> {
    if response.drag_started() {
        *origin_size = Some(size);
    }
    let resized = if response.dragged() || response.drag_stopped() {
        origin_size.and_then(|size| {
            ui.input(|i| i.pointer.press_origin().zip(i.pointer.interact_pos()))
                .map(|(origin, pointer)| {
                    (size + (pointer - origin)).clamp(Vec2::new(240., 135.), Vec2::splat(16384.))
                })
        })
    } else {
        None
    };
    if response.drag_stopped() {
        *origin_size = None;
    }
    resized
}

fn compact_logo(ui: &mut egui::Ui) -> egui::Response {
    ui.add(egui::Label::new(
        RichText::new("N").font(FontId::new(24., FontFamily::Proportional)),
    ))
}

fn load_thumbnail_texture(ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
    let image = image::open(path).ok()?.thumbnail(416, 208).into_rgba8();
    Some(ctx.load_texture(
        path.to_string_lossy(),
        egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ),
        egui::TextureOptions::LINEAR,
    ))
}
fn outlined() -> egui::Frame {
    egui::Frame::new()
        .fill(BLACK)
        .stroke(Stroke::new(1.0_f32, WHITE))
}
fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(BLACK)).fill(WHITE)
}
fn section_button(ui: &mut egui::Ui, label: &str, open: bool) -> egui::Response {
    ui.add_sized(
        [ui.available_width(), 36.],
        egui::Button::new(format!("{label} {}", if open { "^" } else { "v" })),
    )
}
fn toggle(values: &mut Vec<String>, value: &str, enabled: bool) {
    if enabled && !values.iter().any(|v| v == value) {
        values.push(value.into());
    } else if !enabled {
        values.retain(|v| v != value);
    }
}
fn choice(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    value: &mut u32,
    values: &[u32],
    suffix: &str,
) {
    egui::ComboBox::from_id_salt(id)
        .width(84.)
        .selected_text(format!("{value}{suffix}"))
        .show_ui(ui, |ui| {
            for &v in values {
                ui.selectable_value(value, v, format!("{v}{suffix}"));
            }
        });
}

fn open_folder(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    let _ = crate::media::command("explorer.exe").arg(path).spawn();
}
fn create_tray() -> (
    Option<tray_icon::TrayIcon>,
    tray_icon::menu::MenuId,
    tray_icon::menu::MenuId,
    tray_icon::menu::MenuId,
    u32,
) {
    use tray_icon::{
        Icon, TrayIconBuilder,
        menu::{ContextMenu, Menu, MenuItem},
    };
    let menu = Menu::new();
    let show = MenuItem::new("Show Noclip", true, None);
    let clip = MenuItem::new("Save replay", true, None);
    let quit = MenuItem::new("Quit", true, None);
    let ids = (show.id().clone(), clip.id().clone(), quit.id().clone());
    let _ = menu.append_items(&[&show, &clip, &quit]);
    let show_command = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetMenuItemID(
            windows::Win32::UI::WindowsAndMessaging::HMENU(menu.hpopupmenu() as *mut _),
            0,
        )
    };
    let rgba = crate::branding::rgba(32);
    let tray = Icon::from_rgba(rgba, 32, 32).ok().and_then(|icon| {
        TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("Noclip")
            .with_menu(Box::new(menu))
            .build()
            .ok()
    });
    (tray, ids.0, ids.1, ids.2, show_command)
}

pub fn render_test(output: std::path::PathBuf) -> anyhow::Result<()> {
    let directory = output.parent().unwrap_or(Path::new(".")).to_path_buf();
    std::fs::create_dir_all(&directory)?;
    dashboard_test(
        Some(output),
        Settings {
            output_dir: directory,
            ..Default::default()
        },
        None,
    )
}

pub fn startup_test(settings: Settings, sources: Vec<Source>) -> anyhow::Result<()> {
    dashboard_test(
        None,
        Settings {
            record_on_launch: true,
            armed_apps: sources.iter().map(|s| s.app.clone()).collect(),
            ..settings
        },
        Some(sources),
    )
}

fn dashboard_test(
    output: Option<std::path::PathBuf>,
    settings: Settings,
    sources: Option<Vec<Source>>,
) -> anyhow::Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let finished = Arc::new(AtomicBool::new(false));
    let result = finished.clone();
    let options = eframe::NativeOptions {
        persist_window: false,
        persistence_path: Some(settings.output_dir.join(format!(
                ".dashboard-test-{}.ron",
                chrono::Local::now()
                    .timestamp_nanos_opt()
                    .unwrap_or_default()
            ))),
        viewport: egui::ViewportBuilder::default()
            .with_title("Noclip UI check")
            .with_inner_size([1440., 1000.]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native("NoclipDashboardTest", options, Box::new(move |cc| {
        cc.egui_ctx.memory_mut(|memory| *memory = egui::Memory::default());
        let mut app = NoclipApp::configured(cc, settings, true);
        if std::env::args().any(|a| a == "--performance-ui-test") { app.window_watcher = Some(crate::discovery::WindowWatcher::new(cc.egui_ctx.clone(), app.native_window)); }
        if let Some(sources) = sources {
            let (tx, rx) = crossbeam_channel::bounded(1);
            let _ = tx.send(Ok((sources, vec![])));
            app.inventory_rx = Some(rx);
        } else {
            app.visual_fixture = true;
            app.inventory_loaded = true;
            app.microphones = vec![audio::Microphone { id: "usb-headset".into(), name: "Microphone / USB headset input with a complete device name".into(), is_default: true }, audio::Microphone { id: "desk-mic".into(), name: "Microphone / desktop microphone".into(), is_default: false }];
            app.settings.microphones = app.microphones.iter().map(|m| m.id.clone()).collect();
            app.microphone_status = app.microphones.iter().map(|m| (m.id.clone(), audio::MicrophoneStatus { id: m.id.clone(), level: 0.15, live: true })).collect();
            app.sources = (1..=3).map(|index| Source { id: format!("monitor-{index}"), name: format!("Display {index} / full monitor name"), app: format!("Display {index}"), kind: SourceKind::Monitor { index, device: format!("DISPLAY{index}") }, width: 1920, height: 1080 }).chain((1..=3).map(|index| Source { id: format!("window-{index}"), name: format!("Application {index} / full window title without a nested application scrollbar"), app: format!("application{index}.exe"), kind: SourceKind::Window { hwnd: index, pid: index as u32 }, width: 1920, height: 1080 })).collect();
            let mut image = egui::ColorImage::new([960, 540], BLACK);
            for y in 0..540 { for x in 0..960 { if x % 120 < 2 || y % 90 < 2 { image.pixels[y*960+x] = Color32::from_gray(50); } } }
            app.texture = Some(cc.egui_ctx.load_texture("test-pattern", image, egui::TextureOptions::LINEAR));
            app.status = "Layout test with generated sources. No user settings or recordings are changed.".into();
            if std::env::args().any(|a| a == "--groups-ui-test") {
                app.settings.clip_bindings.push(ClipBinding { id: "fixture-group".into(), name: "game + microphone".into(), enabled: true, hotkey: "Ctrl+Shift+F9".into(), video: None, tracks: ClipTracks { seconds: 30, ..Default::default() }, group: true,
                    sources: vec![GroupSource::Video(VideoTarget::for_source(&app.sources[0]).unwrap()), GroupSource::Audio { app: "application1.exe".into() }, GroupSource::Microphone { id: "usb-headset".into(), name: "USB headset microphone".into() }], max_mb: Some(10.) });
            }
            if std::env::args().any(|a| a == "--bindings-ui-test") {
                app.settings_open = true;
                app.settings.clip_bindings.push(ClipBinding {
                    id: "fixture-bind".into(), name: "game only".into(), enabled: true,
                    hotkey: "Ctrl+Shift+F9".into(), video: VideoTarget::for_source(&app.sources[0]),
                    tracks: ClipTracks { audio_apps: vec!["application1.exe".into()], microphones: vec!["usb-headset".into()], seconds: 15 },
                    group: false, sources: vec![], max_mb: None,
                });
            }
        }
        Ok(Box::new(DashboardTestApp { app, output, finished, started: Instant::now(), requested: false, recording_seen: None, hidden_preview_tick: None, hidden_frames: vec![], stop_sent: false, performance: None }))
    })).map_err(|e| anyhow::anyhow!(e.to_string()))?;
    anyhow::ensure!(
        result.load(Ordering::Relaxed),
        "Dashboard check did not finish"
    );
    Ok(())
}

struct DashboardTestApp {
    app: NoclipApp,
    output: Option<std::path::PathBuf>,
    finished: Arc<std::sync::atomic::AtomicBool>,
    started: Instant,
    requested: bool,
    recording_seen: Option<Instant>,
    hidden_preview_tick: Option<Instant>,
    hidden_frames: Vec<Arc<Vec<u8>>>,
    stop_sent: bool,
    performance: Option<UiPerformance>,
}
struct UiPerformance {
    began: Instant,
    before: Vec<(u32, f64)>,
    frames: u64,
    focused_frames: u64,
}
impl eframe::App for DashboardTestApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        use std::sync::atomic::Ordering;
        self.app.update(ctx, frame);
        if let Some(path) = &self.output {
            for event in ctx.input(|i| i.events.clone()) {
                if let egui::Event::Screenshot { image, .. } = event {
                    let rgba: Vec<_> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
                    if image::save_buffer(
                        path,
                        &rgba,
                        image.size[0] as u32,
                        image.size[1] as u32,
                        image::ColorType::Rgba8,
                    )
                    .is_ok()
                    {
                        self.finished.store(true, Ordering::Relaxed);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            if !self.requested && self.started.elapsed() > Duration::from_secs(2) {
                self.requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
        } else {
            if let Some(error) = &self.app.error {
                eprintln!("Startup check: {error}");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if self.app.recording
                && self
                    .app
                    .active
                    .iter()
                    .all(|id| self.app.backend.frame_for(id).is_some())
            {
                if self.recording_seen.is_none() {
                    self.recording_seen = Some(Instant::now());
                    self.hidden_preview_tick = Some(self.app.last_preview_update);
                    self.hidden_frames = self
                        .app
                        .active
                        .iter()
                        .filter_map(|id| self.app.backend.frame_for(id).map(|frame| frame.bytes))
                        .collect();
                    if !std::env::args().any(|a| a == "--performance-ui-test") {
                        self.app.hidden = true;
                    }
                }
                if std::env::args().any(|a| a == "--performance-ui-test") {
                    self.measure_ui_performance(ctx);
                    return;
                }
                if !self.stop_sent
                    && self
                        .recording_seen
                        .is_some_and(|t| t.elapsed() > Duration::from_millis(600))
                {
                    let hidden_ok =
                        self.hidden_preview_tick == Some(self.app.last_preview_update)
                            && self.app.preview_worker.is_none()
                            && self.app.active.iter().zip(&self.hidden_frames).all(
                                |(id, before)| {
                                    self.app
                                        .backend
                                        .frame_for(id)
                                        .is_some_and(|frame| !Arc::ptr_eq(before, &frame.bytes))
                                },
                            );
                    if !hidden_ok {
                        eprintln!(
                            "Hidden-window preview work did not stop or the replay buffer stopped advancing"
                        );
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        return;
                    }
                    self.app.start_stop();
                    self.stop_sent = true;
                }
            }
            if self.stop_sent && !self.app.recording && !self.app.transitioning {
                self.finished.store(true, Ordering::Relaxed);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if self.started.elapsed() > Duration::from_secs(40) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
impl DashboardTestApp {
    fn measure_ui_performance(&mut self, ctx: &egui::Context) {
        if self.stop_sent {
            return;
        }
        if self
            .recording_seen
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        if self.performance.is_none() {
            let system = sysinfo::System::new_all();
            let current = sysinfo::Pid::from_u32(std::process::id());
            let pids = std::iter::once(current).chain(
                system
                    .processes()
                    .values()
                    .filter(|p| p.parent() == Some(current))
                    .map(|p| p.pid()),
            );
            let before = pids
                .filter_map(|p| {
                    crate::validation::process_cpu_seconds(p.as_u32())
                        .ok()
                        .map(|cpu| (p.as_u32(), cpu))
                })
                .collect();
            self.performance = Some(UiPerformance {
                began: Instant::now(),
                before,
                frames: 0,
                focused_frames: 0,
            });
            if std::env::args().any(|a| a == "--hidden-window") {
                self.app.hidden = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        let performance = self.performance.as_mut().unwrap();
        performance.frames += 1;
        performance.focused_frames += u64::from(ctx.input(|i| i.focused));
        if performance.began.elapsed() < Duration::from_secs(8) {
            return;
        }
        let elapsed = performance.began.elapsed().as_secs_f64();
        let cores = std::thread::available_parallelism().unwrap().get() as f64;
        let cpu: f64 = performance
            .before
            .iter()
            .filter_map(|(pid, before)| {
                crate::validation::process_cpu_seconds(*pid)
                    .ok()
                    .map(|after| after - before)
            })
            .sum();
        let report = format!(
            "{} recorded displays / 1080p60 / 16 Mbps per source\nRecorder UI + capture + application audio + encoders: {:.2}% CPU\nUI updates: {:.2}/second; {:.1}% focused\nIncludes the window watcher and background control wake-ups, native UI drawing and driver CPU during presentation; GPU utilization is separate. Other running versions were left alone.\n",
            self.app.active.len(),
            cpu / elapsed / cores * 100.,
            performance.frames as f64 / elapsed,
            performance.focused_frames as f64 / performance.frames as f64 * 100.
        );
        let _ = std::fs::write(
            self.app.settings.output_dir.join("performance-ui.txt"),
            &report,
        );
        println!("{report}{}", self.app.settings.output_dir.display());
        self.app.start_stop();
        self.stop_sent = true;
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    #[test]
    fn preview_corner_drag_expands_and_shrinks_without_the_old_height_cap() {
        let ctx = egui::Context::default();
        let mut size = Vec2::new(400., 225.);
        let mut origin = None;
        let mut tick = 0.;
        let mut frame = |events: Vec<egui::Event>| {
            tick += 1. / 60.;
            let mut rect = egui::Rect::NOTHING;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(1600., 1200.),
                    )),
                    time: Some(tick),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        rect = area;
                        let handle = egui::Rect::from_min_size(
                            area.right_bottom() - Vec2::splat(24.),
                            Vec2::splat(24.),
                        );
                        let response = ui.interact(
                            handle,
                            ui.id().with("live-preview-corner"),
                            egui::Sense::drag(),
                        );
                        if let Some(resized) = preview_resize(ui, &response, size, &mut origin) {
                            size = resized;
                        }
                    });
                },
            );
            rect
        };
        let rect = frame(vec![]);
        let from = rect.right_bottom() - Vec2::splat(5.);
        let to = from + Vec2::new(500., 600.);
        frame(vec![
            egui::Event::PointerMoved(from),
            egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
        ]);
        frame(vec![egui::Event::PointerMoved(to)]);
        let expanded = frame(vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }]);
        assert!(expanded.width() >= 899. && expanded.height() >= 824.);
        let from = expanded.right_bottom() - Vec2::splat(5.);
        let to = from - Vec2::splat(1500.);
        frame(vec![
            egui::Event::PointerMoved(from),
            egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
        ]);
        frame(vec![egui::Event::PointerMoved(to)]);
        frame(vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }]);
        assert_eq!(size, Vec2::new(240., 135.));
        assert!(origin.is_none());
    }
    #[test]
    fn logo_stays_small_and_controls_remain_at_the_top() {
        let ctx = egui::Context::default();
        configure_style(&ctx);
        let mut logo = egui::Rect::NOTHING;
        let mut next = egui::Rect::NOTHING;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1600., 900.),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::SidePanel::left("test-controls")
                .default_width(330.)
                .show(ctx, |ui| {
                    logo = compact_logo(ui).rect;
                    next = section_button(ui, "settings", false).rect;
                });
        });
        assert!(
            logo.height() < 40.,
            "Logo consumed {} points of height",
            logo.height()
        );
        assert!(logo.width() < 200., "Logo expanded across the sidebar");
        assert!(
            next.top() < 70.,
            "Settings were pushed below the visible top of the sidebar"
        );
    }
}
