use crate::{
    file_drag, media,
    model::{Canvas, Clip, EditProject, ExportOptions},
    playback::{self, Playback, PlaybackSpec, PreviewFrame, StillDecoder, StillRequest},
};
use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Color32, FontId, Pos2, Rect, RichText, Stroke, Vec2};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

const WHITE: Color32 = Color32::WHITE;
const BLACK: Color32 = Color32::BLACK;

enum JobEvent {
    Loaded(Vec<media::MediaInfo>, Vec<Vec<f32>>),
    Status(String),
    Saved(PathBuf),
    Error(String),
}
#[derive(Clone, Copy)]
enum TimelineDrag {
    In,
    Out,
    Range(f64),
}

pub struct ClipEditor {
    pub completed_output: Option<PathBuf>,
    ui_pacer: crate::runtime::FramePacer,
    pub return_to_recorder: bool,
    pub open: bool,
    pub busy: bool,
    pub clip: Clip,
    pub project: EditProject,
    ffmpeg: PathBuf,
    save_root: PathBuf,
    infos: Vec<media::MediaInfo>,
    wave_textures: Vec<Option<egui::TextureHandle>>,
    metadata_ready: bool,
    texture: Option<egui::TextureHandle>,
    source_thumbnails: Vec<Option<egui::TextureHandle>>,
    cursor: f64,
    token: u64,
    decoder: StillDecoder,
    player: Option<Playback>,
    last_frame: Option<Arc<Vec<u8>>>,
    last_seek: Instant,
    dirty_since: Option<Instant>,
    status: String,
    error: Option<String>,
    tx: Sender<JobEvent>,
    rx: Receiver<JobEvent>,
    timeline_drag: Option<TimelineDrag>,
    selected_audio: Option<usize>,
    solo_before: Option<(usize, Vec<f32>)>,
    preview_muted: bool,
    size_preset: usize,
    custom_mb: f64,
    capture_output: Option<PathBuf>,
    capture_requested: bool,
    capture_complete: bool,
    capture_started: Instant,
    rendered_frames: u64,
    audio_restart_at: Option<Instant>,
    last_still_token: u64,
}

impl ClipEditor {
    pub fn new(clip: Clip, settings: &crate::model::Settings, ctx: &egui::Context) -> Result<Self> {
        anyhow::ensure!(
            clip.duration.is_finite() && clip.duration > 0.,
            "This clip has an invalid duration"
        );
        let ffmpeg = media::find_ffmpeg(&settings.ffmpeg_path)?;
        let mut project = EditProject::for_clip(&clip);
        if !clip.manifest.with_file_name("edit.json").exists() {
            for (index, track) in clip.audio.iter().enumerate() {
                if settings.muted_audio.contains(&track.name) {
                    project.gains[index] = 0.;
                }
            }
        }
        let videos = clip.video_tracks();
        let (tx, rx) = unbounded();
        let jobs = tx.clone();
        let probe = ffmpeg.clone();
        let sources = videos.clone();
        let audio = clip.audio.clone();
        let audio_count = audio.len();
        thread::spawn(move || {
            let infos = sources
                .iter()
                .map(|video| media::info(&probe, &video.file).unwrap_or_default())
                .collect();
            let waves = audio
                .iter()
                .map(|track| playback::waveform(&track.file, 1000).unwrap_or_default())
                .collect();
            let _ = jobs.send(JobEvent::Loaded(infos, waves));
        });
        let texture = load_image(
            ctx,
            &videos[project.video_index].thumbnail,
            "editor-preview",
        );
        let source_thumbnails = videos
            .iter()
            .enumerate()
            .map(|(i, v)| load_image(ctx, &v.thumbnail, &format!("editor-source-{i}")))
            .collect();
        let size_preset = match project.max_mb {
            None => 0,
            Some(10.) => 1,
            Some(25.) => 2,
            Some(50.) => 3,
            Some(100.) => 4,
            _ => 5,
        };
        let custom_mb = project.max_mb.unwrap_or(10.);
        let cursor = project.start;
        let mut editor = Self {
            completed_output: None,
            ui_pacer: Default::default(),
            return_to_recorder: false,
            open: true,
            busy: false,
            clip,
            project,
            ffmpeg: ffmpeg.clone(),
            save_root: settings.output_dir.clone(),
            infos: vec![media::MediaInfo::default(); videos.len()],
            wave_textures: vec![None; audio_count],
            metadata_ready: false,
            texture,
            source_thumbnails,
            cursor,
            token: 0,
            decoder: StillDecoder::new(ffmpeg),
            player: None,
            last_frame: None,
            last_seek: Instant::now() - Duration::from_secs(1),
            dirty_since: None,
            status: "Original recordings are saved in your library. Edits are saved automatically."
                .into(),
            error: None,
            tx,
            rx,
            timeline_drag: None,
            selected_audio: None,
            solo_before: None,
            preview_muted: false,
            size_preset,
            custom_mb,
            capture_output: None,
            capture_requested: false,
            capture_complete: false,
            capture_started: Instant::now(),
            rendered_frames: 0,
            audio_restart_at: None,
            last_still_token: 0,
        };
        editor.request_frame(true);
        Ok(editor)
    }

    fn changed(&mut self) {
        self.dirty_since = Some(Instant::now());
    }
    fn frame_step(&self) -> f64 {
        1.0 / self
            .clip
            .video_track(self.project.video_index)
            .map_or(self.clip.fps, |video| video.fps)
            .max(1) as f64
    }
    pub fn save_project(&mut self) {
        match self.project.save(&self.clip) {
            Ok(()) => self.dirty_since = None,
            Err(e) => self.error = Some(format!("Could not save edits: {e:#}")),
        }
    }
    fn stop(&mut self) {
        self.audio_restart_at = None;
        if let Some(player) = self.player.take() {
            player.stop_background();
        }
        self.last_frame = None;
    }
    fn set_frame(&mut self, ctx: &egui::Context, frame: &PreviewFrame) {
        let image = frame.image.as_ref().clone();
        if let Some(texture) = &mut self.texture {
            texture.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.texture =
                Some(ctx.load_texture("editor-preview", image, egui::TextureOptions::LINEAR));
        }
    }
    fn request_frame(&mut self, force: bool) {
        if !force && self.last_seek.elapsed() < Duration::from_millis(80) {
            return;
        }
        self.last_seek = Instant::now();
        self.token += 1;
        if let Ok(video) = self.clip.video_track(self.project.video_index) {
            let _ = self.decoder.tx.send(Some(StillRequest {
                token: self.token,
                video,
                position: self.cursor.min((self.clip.duration - 0.035).max(0.)),
                quick: !force,
            }));
        }
    }
    fn seek(&mut self, position: f64, force: bool) {
        self.stop();
        self.cursor = position.clamp(0., self.clip.duration);
        self.request_frame(force);
    }
    fn toggle_play(&mut self) {
        if self.player.is_some() {
            self.stop();
            return;
        }
        if self.cursor < self.project.start || self.cursor >= self.project.end - 0.02 {
            self.cursor = self.project.start;
        }
        self.token += 1;
        let spec = PlaybackSpec {
            video: self.clip.video_track(self.project.video_index).unwrap(),
            info: self.infos[self.project.video_index].clone(),
            audio: self.clip.audio.clone(),
            gains: self.project.gains.clone(),
            position: self.cursor,
            end: self.project.end,
            muted: self.preview_muted,
        };
        match Playback::start(&self.ffmpeg, spec) {
            Ok(player) => self.player = Some(player),
            Err(e) => self.error = Some(format!("Preview: {e:#}")),
        }
    }
    fn audio_changed(&mut self) {
        self.changed();
        if self.player.is_some() {
            self.audio_restart_at = Some(Instant::now());
        }
    }
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                JobEvent::Loaded(infos, waves) => {
                    self.infos = infos;
                    self.wave_textures = waves
                        .iter()
                        .enumerate()
                        .map(|(i, wave)| {
                            (!wave.is_empty()).then(|| {
                                ctx.load_texture(
                                    format!("waveform-{i}"),
                                    waveform_image(wave),
                                    egui::TextureOptions::LINEAR,
                                )
                            })
                        })
                        .collect();
                    self.metadata_ready = true;
                }
                JobEvent::Status(status) => self.status = status,
                JobEvent::Saved(path) => {
                    self.completed_output = Some(path.clone());
                    self.project.last_output = Some(path);
                    self.busy = false;
                    self.status =
                        "File ready. Drag it to another app or show it in its folder.".into();
                    self.save_project();
                }
                JobEvent::Error(error) => {
                    self.error = Some(error);
                    self.busy = false;
                }
            }
        }
        while let Ok(result) = self.decoder.rx.try_recv() {
            if result.token > self.last_still_token
                && self.player.is_none()
                && self
                    .clip
                    .video_track(self.project.video_index)
                    .is_ok_and(|v| v.file == result.video)
            {
                self.last_still_token = result.token;
                match result.frame {
                    Ok(frame) => self.set_frame(ctx, &frame),
                    Err(e) => self.error = Some(format!("Frame preview: {e:#}")),
                }
            }
        }
        let latest = self
            .player
            .as_ref()
            .and_then(|player| player.latest.lock().unwrap().clone());
        if let Some(frame) = latest
            && self
                .last_frame
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &frame.rgba))
        {
            self.cursor = frame.position.min(self.project.end);
            self.set_frame(ctx, &frame);
            self.last_frame = Some(frame.rgba);
        }
        if let Some(player) = &self.player
            && let Some(error) = player.error.lock().unwrap().take()
        {
            self.error = Some(error);
        }
        if self
            .player
            .as_ref()
            .is_some_and(|player| player.finished.load(Ordering::Relaxed))
        {
            self.stop();
            self.cursor = self.project.end;
        }
        if self
            .audio_restart_at
            .is_some_and(|time| time.elapsed() > Duration::from_millis(150))
        {
            self.stop();
            if self.cursor < self.project.end - 0.03 {
                self.toggle_play();
            }
        }
        if self
            .dirty_since
            .is_some_and(|since| since.elapsed() > Duration::from_millis(600))
        {
            self.save_project();
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        if !self.open {
            return;
        }
        let id = egui::ViewportId::from_hash_of("noclip-clip-editor");
        ctx.show_viewport_immediate(
            id,
            egui::ViewportBuilder::default()
                .with_title(format!("NOCLIP / EDITOR / {}", self.clip.name))
                .with_icon(crate::branding::icon())
                .with_inner_size([1440., 920.])
                .with_min_inner_size([1060., 720.])
                .with_resizable(true),
            |ctx, _class| self.ui(ctx),
        );
    }

    pub fn ui(&mut self, ctx: &egui::Context) {
        self.rendered_frames += 1;
        self.poll(ctx);
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        self.ui_pacer.schedule(
            ctx,
            crate::runtime::ui_fps(ctx.input(|i| i.focused), minimized),
        );
        if ctx.input(|i| i.viewport().close_requested()) {
            self.open = false;
            self.stop();
            self.save_project();
        }
        if minimized {
            self.stop();
            return;
        }
        if !ctx.wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                self.toggle_play();
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                self.seek(self.cursor - self.frame_step(), true);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                self.seek(self.cursor + self.frame_step(), true);
            }
        }
        egui::TopBottomPanel::top("editor-header")
            .frame(frame().inner_margin(12.))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("N / editor")
                            .font(FontId::new(21., egui::FontFamily::Proportional)),
                    );
                    if ui.button("back to recorder").clicked() {
                        self.return_to_recorder = true;
                        self.open = false;
                        self.stop();
                        self.save_project();
                        if ctx.viewport_id()!=egui::ViewportId::ROOT{ctx.send_viewport_cmd_to(egui::ViewportId::ROOT,egui::ViewportCommand::Visible(true));ctx.send_viewport_cmd_to(egui::ViewportId::ROOT,egui::ViewportCommand::Minimized(false));ctx.send_viewport_cmd_to(egui::ViewportId::ROOT,egui::ViewportCommand::Focus);}
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("save edits").clicked() {
                            self.save_project();
                            self.status = "Edits saved. Original media is unchanged.".into();
                        }
                        if ui.add_enabled(!self.busy,primary("export trim")).clicked(){self.start_save(false);}
                        if ui.add_enabled(!self.busy,primary("save original")).on_hover_text("Save the full video at its recorded resolution, FPS and video quality.").clicked(){self.start_save(true);}
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    ui.small(&self.clip.name);
                    if let Some(info) = self.infos.get(self.project.video_index)
                        && info.width > 0
                    {
                        ui.small(format!(
                            "{} x {} / {:.0} fps / {} / {:.1} MB",
                            info.width,
                            info.height,
                            info.fps,
                            info.codec,
                            info.bytes as f64 / 1_000_000.
                        ));
                    }
                });
            });
        egui::TopBottomPanel::bottom("editor-status")
            .frame(egui::Frame::new().fill(BLACK).inner_margin(8.))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.busy {
                        ui.spinner();
                    }
                    ui.add(egui::Label::new(RichText::new(&self.status).size(12.)).truncate());
                });
            });
        if let Some(path) = self.project.last_output.clone() {
            egui::TopBottomPanel::bottom("editor-share-bar")
                .frame(frame().inner_margin(8.))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let drag = ui.add_enabled(
                            path.is_file(),
                            primary("drag saved file").sense(egui::Sense::click_and_drag()),
                        );
                        if drag.drag_started() {
                            self.stop();
                            if let Err(e) = file_drag::start(&path) {
                                self.error = Some(format!("File drag: {e:#}"));
                            }
                        }
                        if ui.button("show in folder").clicked() {
                            show_file(&path);
                        }
                        if ui.button("share window").clicked() {
                            self.completed_output = Some(path.clone());
                        }
                        let size = fs::metadata(&path).map_or(String::new(), |m| {
                            format!(" / {:.2} MB", m.len() as f64 / 1_000_000.)
                        });
                        ui.add(
                            egui::Label::new(format!(
                                "{}{}",
                                path.file_name().unwrap_or_default().to_string_lossy(),
                                size
                            ))
                            .truncate(),
                        );
                    });
                });
        }
        egui::TopBottomPanel::bottom("editor-timeline")
            .resizable(true)
            .default_height((175. + self.clip.audio.len().min(4) as f32 * 85.).clamp(260., 460.))
            .height_range(170.0..=500.0)
            .frame(frame().inner_margin(10.))
            .show(ctx, |ui| self.timeline(ui));
        egui::SidePanel::left("editor-sources")
            .resizable(true)
            .default_width(230.)
            .width_range(195.0..=360.0)
            .frame(frame().inner_margin(12.))
            .show(ctx, |ui| self.sources_ui(ui));
        egui::SidePanel::right("editor-properties")
            .resizable(true)
            .default_width(300.)
            .width_range(265.0..=420.0)
            .frame(frame().inner_margin(14.))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.properties(ui))
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BLACK).inner_margin(12.))
            .show(ctx, |ui| {
                if let Some(error) = self.error.clone() {
                    frame().inner_margin(8.).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(error).size(12.));
                            if ui.small_button("dismiss").clicked() {
                                self.error = None;
                            }
                        });
                    });
                }
                self.preview(ui);
            });
        if let Some(path) = self.capture_output.clone() {
            for event in ctx.input(|input| input.events.clone()) {
                if let egui::Event::Screenshot { image, .. } = event {
                    let bytes: Vec<u8> = image
                        .pixels
                        .iter()
                        .flat_map(|pixel| pixel.to_array())
                        .collect();
                    match image::save_buffer(
                        &path,
                        &bytes,
                        image.size[0] as u32,
                        image.size[1] as u32,
                        image::ColorType::Rgba8,
                    ) {
                        Ok(()) => self.capture_complete = true,
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
            }
            if !self.capture_requested
                && self.metadata_ready
                && self.capture_started.elapsed() > Duration::from_secs(2)
            {
                self.capture_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
        }
    }

    fn sources_ui(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 6.;
        ui.heading("video sources");
        ui.small("Choose the screen or application to save.");
        if !self.project.removed_videos.is_empty()
            && ui.small_button("undo source removals").clicked()
        {
            self.project.removed_videos.clear();
            self.changed();
        }
        ui.add_space(8.);
        let mut selected = None;
        let mut removed = None;
        let videos = self.clip.video_tracks();
        let remaining = videos.len() - self.project.removed_videos.len();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (index, video) in videos.iter().enumerate() {
                if self.project.removed_videos.contains(&index) { continue; }
                let chosen = index == self.project.video_index;
                frame().inner_margin(6.).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.small(if chosen { "selected for save" } else { "saved source" });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled(remaining > 1, egui::Button::new("x").min_size(Vec2::splat(24.)))
                                .on_hover_text(if remaining > 1 { "Remove this source from the edit. Original recording is kept; undo is available." } else { "Keep at least one screen to save." }).clicked() {
                                removed = Some(index);
                            }
                        });
                    });
                    if let Some(Some(texture)) = self.source_thumbnails.get(index) {
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 72.),
                            egui::Sense::click(),
                        );
                        let size = texture.size_vec2();
                        ui.painter().image(
                            texture.id(),
                            fit_rect(rect, size.x / size.y),
                            Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                            WHITE,
                        );
                        if response.clicked() {
                            selected = Some(index);
                        }
                    }
                    if ui
                        .add_sized(
                            [ui.available_width(), 32.],
                            egui::Button::new(
                                RichText::new(&video.name).size(12.).color(if chosen {
                                    BLACK
                                } else {
                                    WHITE
                                }),
                            )
                            .fill(if chosen { WHITE } else { BLACK }),
                        )
                        .clicked()
                    {
                        selected = Some(index);
                    }
                    if let Some(info) = self.infos.get(index)
                        && info.width > 0
                    {
                        ui.small(format!(
                            "{} x {} / {:.0} fps",
                            info.width, info.height, info.fps
                        ));
                    }
                });
                ui.add_space(8.);
            }
        });
        if let Some(index) = removed
            && self.project.remove_video(index, videos.len())
        {
            self.changed();
            self.seek(self.cursor, true);
            self.status = "Source removed from this edit. Undo source removals restores it.".into();
        }
        if let Some(index) = selected
            && index != self.project.video_index
            && !self.project.removed_videos.contains(&index)
        {
            self.project.video_index = index;
            self.changed();
            self.seek(self.cursor, true);
        }
        if videos.len() == 1 {
            ui.small("This clip contains one video source. New replays retain every armed source.");
        }
    }

    fn properties(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 8.;
        ui.heading("canvas");
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [
                (Canvas::Original, "original"),
                (Canvas::Portrait, "9:16"),
                (Canvas::Square, "1:1"),
            ] {
                if ui
                    .selectable_value(&mut self.project.canvas, mode, label)
                    .changed()
                {
                    self.changed();
                }
            }
        });
        ui.separator();
        egui::CollapsingHeader::new("clip details").show(ui, |ui| {
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.project.title)
                        .desired_width(ui.available_width()),
                )
                .changed()
            {
                self.changed();
            }
            if ui
                .add(
                    egui::TextEdit::multiline(&mut self.project.description)
                        .hint_text("description")
                        .desired_rows(2)
                        .desired_width(ui.available_width()),
                )
                .changed()
            {
                self.changed();
            }
            ui.small(format!(
                "{} video / {} audio tracks",
                self.clip.video_tracks().len(),
                self.clip.audio.len()
            ));
        });
        ui.separator();
        ui.heading("export");
        ui.horizontal_wrapped(|ui| {
            if choice(
                ui,
                "editor-height",
                &mut self.project.height,
                &[360, 480, 720, 1080, 1440, 2160],
                "p",
            ) {
                self.changed();
            }
            if choice(
                ui,
                "editor-fps",
                &mut self.project.fps,
                &[24, 30, 60, 120],
                "fps",
            ) {
                self.changed();
            }
        });
        let labels = [
            "no size limit",
            "10 MB",
            "25 MB",
            "50 MB",
            "100 MB",
            "custom size",
        ];
        let before = self.size_preset;
        egui::ComboBox::from_id_salt("editor-size")
            .selected_text(labels[self.size_preset])
            .show_ui(ui, |ui| {
                for (i, label) in labels.iter().enumerate() {
                    ui.selectable_value(&mut self.size_preset, i, *label);
                }
            });
        let custom_changed = self.size_preset == 5
            && ui
                .add(
                    egui::DragValue::new(&mut self.custom_mb)
                        .range(0.5..=10000.)
                        .speed(0.5)
                        .suffix(" MB"),
                )
                .changed();
        if before != self.size_preset || custom_changed {
            self.project.max_mb = match self.size_preset {
                0 => None,
                1 => Some(10.),
                2 => Some(25.),
                3 => Some(50.),
                4 => Some(100.),
                _ => Some(self.custom_mb),
            };
            self.changed();
        }
        if ui.checkbox(&mut self.project.separate_tracks,"separate audio tracks").on_hover_text("Leave off to mix selected tracks for sharing. Most chat players play only one audio stream.").changed(){self.changed();}
        let duration = self.project.end - self.project.start;
        let count = self.project.gains.iter().filter(|g| **g > 0.).count();
        let streams = if self.project.separate_tracks {
            count
        } else {
            usize::from(count > 0)
        };
        let budget = self
            .project
            .max_mb
            .map(|mb| media::video_budget(duration, mb, streams));
        let valid = !budget.as_ref().is_some_and(Result::is_err);
        ui.label(format!("selection / {}", timecode(duration)));
        if let Some(Err(error)) = budget {
            ui.small(error.to_string());
        } else if let Some(limit) = self.project.max_mb {
            ui.small(format!("Up to {limit:.1} MB. Final size is checked."));
        } else {
            ui.small("Export the trim at the chosen quality without a file-size cap.");
        }
        if ui
            .add_enabled(
                !self.busy && valid,
                primary("export selected range").min_size(Vec2::new(ui.available_width(), 38.)),
            )
            .clicked()
        {
            self.start_save(false);
        }
        ui.separator();
        ui.heading("original");
        if let Ok(video) = self.clip.video_track(self.project.video_index)
            && video.offset > 0.05
        {
            ui.small(format!(
                "The full original includes {:.2}s before the edit timeline.",
                video.offset
            ));
        }
        if let Some(info) = self.infos.get(self.project.video_index) {
            ui.small(format!(
                "Full source / {} / {:.1} MB",
                timecode(info.duration),
                info.bytes as f64 / 1_000_000.
            ));
        }
        ui.small(
            "All source media is already kept in your clip library, even if you never export.",
        );
        if ui.add_enabled(!self.busy,egui::Button::new("save original-quality MP4")).on_hover_text("Saves the full original video without re-encoding or resizing. Selected audio is muxed for MP4 playback; timeline trims and canvas changes are ignored.").clicked(){self.start_save(true);}
        if ui.small_button("open original files").clicked() {
            open_folder(self.clip.manifest.parent().unwrap_or(Path::new(".")));
        }
        if let Some(path) = self.project.last_output.clone() {
            ui.separator();
            ui.heading("ready to share");
            ui.add(
                egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate(),
            );
            if let Ok(metadata) = fs::metadata(&path) {
                ui.small(format!("{:.2} MB", metadata.len() as f64 / 1_000_000.));
            }
            let response = ui.add_enabled(
                path.is_file(),
                primary("drag file to another app").sense(egui::Sense::click_and_drag()),
            );
            if response.drag_started() {
                self.stop();
                if let Err(e) = file_drag::start(&path) {
                    self.error = Some(format!("File drag: {e:#}"));
                }
            }
            if ui.button("show in folder").clicked() {
                show_file(&path);
            }
        }
    }

    fn start_save(&mut self, original: bool) {
        if !original && let Some(max) = self.project.max_mb {
            let tracks = self.project.gains.iter().filter(|g| **g > 0.).count();
            if let Err(error) = media::video_budget(
                self.project.end - self.project.start,
                max,
                if self.project.separate_tracks {
                    tracks
                } else {
                    usize::from(tracks > 0)
                },
            ) {
                self.error = Some(error.to_string());
                return;
            }
        }
        let video = self.clip.video_track(self.project.video_index).unwrap();
        let stem = video
            .file
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| *s != "video")
            .unwrap_or(&self.clip.name);
        let folder = self
            .save_root
            .join(if original { "Originals" } else { "Exports" });
        let _ = fs::create_dir_all(&folder);
        let Some(path) = rfd::FileDialog::new()
            .set_directory(folder)
            .set_file_name(format!("{stem}.mp4"))
            .add_filter("MP4 video", &["mp4"])
            .save_file()
        else {
            return;
        };
        self.save_project();
        self.busy = true;
        self.error = None;
        self.status = if original {
            "Saving original video without re-encoding…"
        } else {
            "Preparing size-limited export…"
        }
        .into();
        let clip = self.clip.clone();
        let project = self.project.clone();
        let ffmpeg = self.ffmpeg.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = if original {
                media::save_original(
                    &ffmpeg,
                    &clip,
                    project.video_index,
                    &project.gains,
                    project.separate_tracks,
                    &path,
                )
            } else {
                media::export(
                    &ffmpeg,
                    &clip,
                    &ExportOptions {
                        start: project.start,
                        end: project.end,
                        max_mb: project.max_mb,
                        height: project.height,
                        fps: project.fps,
                        gains: project.gains,
                        separate_tracks: project.separate_tracks,
                        output: path,
                        video_index: project.video_index,
                        canvas: project.canvas,
                    },
                    |status| {
                        let _ = tx.send(JobEvent::Status(status));
                    },
                )
            };
            let _ = tx.send(match result {
                Ok(path) => JobEvent::Saved(path),
                Err(e) => JobEvent::Error(format!("Save: {e:#}")),
            });
        });
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(
                ui.available_width(),
                (ui.available_height() - 52.).max(100.),
            ),
            egui::Sense::hover(),
        );
        let painter = ui.painter();
        painter.rect_filled(rect, 0., BLACK);
        let source_ratio = self
            .texture
            .as_ref()
            .map_or(16. / 9., |t| t.size_vec2().x / t.size_vec2().y);
        let ratio = match self.project.canvas {
            Canvas::Original => source_ratio,
            Canvas::Portrait => 9. / 16.,
            Canvas::Square => 1.,
        };
        let canvas = fit_rect(rect.shrink(5.), ratio);
        painter.rect_stroke(
            canvas,
            0.,
            Stroke::new(1.0_f32, WHITE),
            egui::StrokeKind::Inside,
        );
        if let Some(texture) = &self.texture {
            painter.image(
                texture.id(),
                fit_rect(canvas, source_ratio),
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                WHITE,
            );
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "loading clip preview…",
                FontId::monospace(16.),
                WHITE,
            );
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("|<").on_hover_text("Go to trim start").clicked() {
                self.seek(self.project.start, true);
            }
            if ui.button("<").on_hover_text("Previous frame").clicked() {
                self.seek(self.cursor - self.frame_step(), true);
            }
            if ui
                .add_enabled(
                    self.metadata_ready,
                    primary(if self.player.is_some() {
                        "pause"
                    } else {
                        "play"
                    }),
                )
                .clicked()
            {
                self.toggle_play();
            }
            if ui.button(">").on_hover_text("Next frame").clicked() {
                self.seek(self.cursor + self.frame_step(), true);
            }
            if ui.button(">|").on_hover_text("Go to trim end").clicked() {
                self.seek(self.project.end, true);
            }
            ui.label(format!(
                "{} / {}",
                timecode(self.cursor),
                timecode(self.clip.duration)
            ));
            if ui
                .checkbox(&mut self.preview_muted, "mute preview")
                .changed()
                && self.player.is_some()
            {
                self.stop();
                self.toggle_play();
            }
        });
    }

    fn timeline(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("timeline").size(19.));
            ui.label("in");
            if ui
                .add(
                    egui::DragValue::new(&mut self.project.start)
                        .speed(0.05)
                        .range(0.0..=(self.project.end - 0.05).max(0.))
                        .suffix(" s"),
                )
                .changed()
            {
                self.stop();
                self.changed();
            }
            ui.label("out");
            if ui
                .add(
                    egui::DragValue::new(&mut self.project.end)
                        .speed(0.05)
                        .range(
                            (self.project.start + 0.05).min(self.clip.duration)
                                ..=self.clip.duration,
                        )
                        .suffix(" s"),
                )
                .changed()
            {
                self.stop();
                self.changed();
            }
            if ui.small_button("set in").clicked() {
                self.project.start = self.cursor.min(self.project.end - 0.05).max(0.);
                self.changed();
            }
            if ui.small_button("set out").clicked() {
                self.project.end = self
                    .cursor
                    .max(self.project.start + 0.05)
                    .min(self.clip.duration);
                self.changed();
            }
            if ui.small_button("reset trim").clicked() {
                self.project.start = 0.;
                self.project.end = self.clip.duration;
                self.changed();
            }
            ui.small(format!(
                "{} selected",
                timecode(self.project.end - self.project.start)
            ));
        });
        let label_width = 190.;
        ui.small("Drag [in] / [out] to cut the ends. Drag across video to select a range. Click the ruler to seek.");
        ui.horizontal(|ui| {
            ui.allocate_exact_size(Vec2::new(label_width, 24.), egui::Sense::hover());
            let (ruler, response) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), 24.),
                egui::Sense::click_and_drag(),
            );
            for i in 0..=10 {
                let x = ruler.left() + ruler.width() * i as f32 / 10.;
                ui.painter().line_segment(
                    [
                        egui::pos2(x, ruler.bottom() - 5.),
                        egui::pos2(x, ruler.bottom()),
                    ],
                    Stroke::new(1.0_f32, WHITE),
                );
                let align = if i == 10 {
                    egui::Align2::RIGHT_TOP
                } else {
                    egui::Align2::LEFT_TOP
                };
                ui.painter().text(
                    egui::pos2(x, ruler.top()),
                    align,
                    timecode(self.clip.duration * i as f64 / 10.),
                    FontId::monospace(10.),
                    WHITE,
                );
            }
            if (response.clicked() || response.dragged())
                && let Some(pointer) = response.interact_pointer_pos()
            {
                self.seek(self.time_at(ruler, pointer.x), response.drag_stopped());
            }
            if response.drag_stopped() {
                self.request_frame(true);
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("editor-track-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(label_width, 54.),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(label_width);
                            ui.set_min_height(54.);
                            ui.label("video");
                            ui.add(
                                egui::Label::new(
                                    RichText::new(
                                        self.clip
                                            .video_track(self.project.video_index)
                                            .unwrap()
                                            .name,
                                    )
                                    .size(12.),
                                )
                                .truncate(),
                            );
                        },
                    );
                    let (rect, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 54.),
                        egui::Sense::click_and_drag(),
                    );
                    let painter = ui.painter();
                    painter.rect_stroke(
                        rect,
                        0.,
                        Stroke::new(1.0_f32, WHITE),
                        egui::StrokeKind::Inside,
                    );
                    if let Some(Some(texture)) =
                        self.source_thumbnails.get(self.project.video_index)
                    {
                        painter.image(
                            texture.id(),
                            Rect::from_min_size(rect.min, Vec2::new(90., 54.)),
                            Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                            WHITE,
                        );
                    }
                    let start_x = rect.left()
                        + rect.width() * (self.project.start / self.clip.duration) as f32;
                    let end_x =
                        rect.left() + rect.width() * (self.project.end / self.clip.duration) as f32;
                    painter.rect_stroke(
                        Rect::from_min_max(
                            egui::pos2(start_x, rect.top()),
                            egui::pos2(end_x, rect.bottom()),
                        ),
                        0.,
                        Stroke::new(2.0_f32, WHITE),
                        egui::StrokeKind::Inside,
                    );
                    for masked in [
                        Rect::from_min_max(rect.min, egui::pos2(start_x, rect.bottom())),
                        Rect::from_min_max(egui::pos2(end_x, rect.top()), rect.max),
                    ] {
                        painter.rect_filled(masked, 0., Color32::from_black_alpha(190));
                    }
                    for (x, label) in [(start_x, "in"), (end_x - 30., "out")] {
                        let handle = Rect::from_min_size(
                            egui::pos2(x, rect.top()),
                            Vec2::new(30., rect.height()),
                        );
                        painter.rect_filled(handle, 0., WHITE);
                        painter.text(
                            handle.center(),
                            egui::Align2::CENTER_CENTER,
                            label,
                            FontId::monospace(12.),
                            BLACK,
                        );
                    }
                    self.playhead(ui, rect);
                    let trim = trim_interaction(
                        ui,
                        &response,
                        rect,
                        self.clip.duration,
                        &mut self.project.start,
                        &mut self.project.end,
                        &mut self.timeline_drag,
                    );
                    if trim.changed {
                        self.stop();
                        self.changed();
                    }
                    if let Some(time) = trim.seek {
                        self.seek(time, trim.finished);
                    }
                    if trim.finished && trim.seek.is_none() {
                        self.request_frame(true);
                    }
                });
                for index in 0..self.clip.audio.len() {
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(label_width, 63.),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(label_width);
                                ui.set_min_height(63.);
                                ui.horizontal(|ui| {
                                    let mut enabled = self.project.gains[index] > 0.;
                                    if ui
                                        .checkbox(&mut enabled, "")
                                        .on_hover_text("Include this audio track")
                                        .changed()
                                    {
                                        self.project.gains[index] = if enabled { 1. } else { 0. };
                                        self.audio_changed();
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&self.clip.audio[index].name).size(11.),
                                        )
                                        .truncate(),
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().slider_width = 80.;
                                    let slider = egui::Slider::new(
                                        &mut self.project.gains[index],
                                        0.0..=2.0,
                                    )
                                    .show_value(false);
                                    if ui.add_sized([80., 18.], slider).changed() {
                                        self.audio_changed();
                                    }
                                    ui.small(format!(
                                        "{}%",
                                        (self.project.gains[index] * 100.).round()
                                    ));
                                    if ui.small_button("solo").clicked() {
                                        if self
                                            .solo_before
                                            .as_ref()
                                            .is_some_and(|(solo, _)| *solo == index)
                                        {
                                            self.project.gains = self.solo_before.take().unwrap().1;
                                        } else {
                                            let previous = self.project.gains.clone();
                                            self.solo_before = Some((index, previous));
                                            self.project.gains.fill(0.);
                                            self.project.gains[index] = 1.;
                                        }
                                        self.audio_changed();
                                    }
                                });
                            },
                        );
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 63.),
                            egui::Sense::click_and_drag(),
                        );
                        let painter = ui.painter();
                        let color = if self.project.gains[index] > 0. {
                            WHITE
                        } else {
                            Color32::from_gray(90)
                        };
                        painter.rect_stroke(
                            rect,
                            0.,
                            Stroke::new(
                                if self.selected_audio == Some(index) {
                                    2.0_f32
                                } else {
                                    1.0_f32
                                },
                                color,
                            ),
                            egui::StrokeKind::Inside,
                        );
                        if let Some(Some(texture)) = self.wave_textures.get(index) {
                            let height = rect.height() * self.project.gains[index].max(0.3).sqrt();
                            painter.with_clip_rect(rect).image(
                                texture.id(),
                                Rect::from_center_size(
                                    rect.center(),
                                    Vec2::new(rect.width(), height),
                                ),
                                Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                                color,
                            );
                        } else {
                            painter.text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                if self.metadata_ready {
                                    "no waveform"
                                } else {
                                    "loading waveform…"
                                },
                                FontId::monospace(12.),
                                color,
                            );
                        }
                        self.playhead(ui, rect);
                        if response.clicked() || response.dragged() {
                            self.selected_audio = Some(index);
                            if let Some(pointer) = response.interact_pointer_pos() {
                                self.seek(self.time_at(rect, pointer.x), response.drag_stopped());
                            }
                        }
                        if response.drag_stopped() {
                            self.request_frame(true);
                        }
                    });
                }
                if self.clip.audio.is_empty() {
                    ui.small("No application audio was captured with this clip.");
                }
            });
    }
    fn time_at(&self, rect: Rect, x: f32) -> f64 {
        (((x - rect.left()) / rect.width()).clamp(0., 1.) as f64 * self.clip.duration)
            .clamp(0., self.clip.duration)
    }
    fn playhead(&self, ui: &egui::Ui, rect: Rect) {
        let x = rect.left() + rect.width() * (self.cursor / self.clip.duration) as f32;
        ui.painter().line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            Stroke::new(2.0_f32, WHITE),
        );
    }
}

impl Drop for ClipEditor {
    fn drop(&mut self) {
        self.stop();
        self.save_project();
    }
}

#[derive(Default)]
struct TrimInteraction {
    changed: bool,
    seek: Option<f64>,
    finished: bool,
}

fn trim_interaction(
    ui: &egui::Ui,
    response: &egui::Response,
    rect: Rect,
    duration: f64,
    start: &mut f64,
    end: &mut f64,
    drag: &mut Option<TimelineDrag>,
) -> TrimInteraction {
    let time_at = |x: f32| ((x - rect.left()) / rect.width()).clamp(0., 1.) as f64 * duration;
    let start_x = rect.left() + rect.width() * (*start / duration) as f32;
    let end_x = rect.left() + rect.width() * (*end / duration) as f32;
    let edge_at = |x: f32| {
        let left = (x - start_x).abs();
        let right = (x - end_x).abs();
        if left <= 32. && left <= right {
            Some(TimelineDrag::In)
        } else if right <= 32. {
            Some(TimelineDrag::Out)
        } else {
            None
        }
    };
    if response.hovered()
        && ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| edge_at(p.x).is_some())
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    // Use the initial press, not the position after egui's drag threshold. Fast
    // movements used to miss the edge and scrub instead of trimming.
    if response.drag_started()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        *drag = Some(edge_at(origin.x).unwrap_or(TimelineDrag::Range(time_at(origin.x))));
    }
    let mut result = TrimInteraction {
        finished: response.drag_stopped(),
        ..Default::default()
    };
    if response.dragged() || (result.finished && drag.is_some()) {
        if let Some(pointer) = response.interact_pointer_pos() {
            let time = time_at(pointer.x);
            let before = (*start, *end);
            let minimum = 0.05_f64.min(duration);
            match *drag {
                Some(TimelineDrag::In) => {
                    *start = time.min(*end - minimum).max(0.);
                    result.seek = Some(*start);
                }
                Some(TimelineDrag::Out) => {
                    *end = time.max(*start + minimum).min(duration);
                    result.seek = Some(*end);
                }
                Some(TimelineDrag::Range(anchor)) => {
                    *start = anchor.min(time).min(duration - minimum).max(0.);
                    *end = anchor.max(time).max(*start + minimum).min(duration);
                    result.seek = Some(time);
                }
                None => {}
            }
            result.changed = before != (*start, *end);
        }
    } else if response.clicked()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        result.seek = Some(time_at(pointer.x));
        result.finished = true;
    }
    if result.finished {
        *drag = None;
    }
    result
}

fn waveform_image(wave: &[f32]) -> egui::ColorImage {
    let width = wave.len().clamp(1, 1600);
    let height = 64;
    let mut image = egui::ColorImage::new([width, height], Color32::TRANSPARENT);
    for x in 0..width {
        let amplitude = wave[x * wave.len() / width].max(0.).sqrt().min(1.) * height as f32 * 0.43;
        let half = (amplitude.round() as usize).min(height / 2 - 1);
        for y in height / 2 - half..=height / 2 + half {
            image.pixels[y * width + x] = WHITE;
        }
    }
    image
}
fn frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BLACK)
        .stroke(Stroke::new(1.0_f32, WHITE))
}
fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(BLACK)).fill(WHITE)
}
fn choice(ui: &mut egui::Ui, id: &str, value: &mut u32, values: &[u32], suffix: &str) -> bool {
    let before = *value;
    egui::ComboBox::from_id_salt(id)
        .width(90.)
        .selected_text(format!("{value}{suffix}"))
        .show_ui(ui, |ui| {
            for &v in values {
                ui.selectable_value(value, v, format!("{v}{suffix}"));
            }
        });
    before != *value
}
fn load_image(ctx: &egui::Context, path: &Path, label: &str) -> Option<egui::TextureHandle> {
    let image = image::open(path).ok()?.into_rgba8();
    Some(ctx.load_texture(
        label,
        egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ),
        egui::TextureOptions::LINEAR,
    ))
}
fn fit_rect(rect: Rect, ratio: f32) -> Rect {
    let size = if rect.width() / rect.height() > ratio {
        Vec2::new(rect.height() * ratio, rect.height())
    } else {
        Vec2::new(rect.width(), rect.width() / ratio)
    };
    Rect::from_center_size(rect.center(), size)
}
pub fn timecode(seconds: f64) -> String {
    let millis = (seconds.max(0.) * 1000.).round() as u64;
    format!(
        "{:02}:{:02}.{:03}",
        millis / 60000,
        (millis / 1000) % 60,
        millis % 1000
    )
}
fn open_folder(path: &Path) {
    let _ = media::command("explorer.exe").arg(path).spawn();
}
fn show_file(path: &Path) {
    let _ = media::command("explorer.exe")
        .arg(format!("/select,{}", path.display()))
        .spawn();
}

/// Measure real layout and tessellation with generated media, excluding GPU presentation.
pub fn benchmark(clip: Clip, settings: &crate::model::Settings) -> Result<String> {
    let ctx = egui::Context::default();
    crate::ui::configure_style(&ctx);
    let mut editor = ClipEditor::new(clip, settings, &ctx)?;
    let began = Instant::now();
    while !editor.metadata_ready {
        editor.poll(&ctx);
        anyhow::ensure!(
            began.elapsed() < Duration::from_secs(10),
            "Benchmark metadata timed out"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let mut times = vec![];
    let mut vertices = 0;
    for frame in 0..260 {
        let began = Instant::now();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(2560., 1440.))),
                time: Some(frame as f64 / 60.),
                ..Default::default()
            },
            |ctx| editor.ui(ctx),
        );
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        if frame >= 20 {
            times.push(began.elapsed().as_secs_f64() * 1000.);
            vertices = primitives
                .iter()
                .map(|p| match &p.primitive {
                    egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                    _ => 0,
                })
                .sum::<usize>();
        }
    }
    times.sort_by(f64::total_cmp);
    Ok(format!(
        "2560x1440 editor: 240 frames; median {:.2}ms, p95 {:.2}ms CPU layout+tessellation; {vertices} vertices. GPU presentation/recording excluded.\n",
        times[times.len() / 2],
        times[times.len() * 95 / 100]
    ))
}

pub fn render_test(manifest: PathBuf, output: PathBuf) -> Result<()> {
    let mut clip: Clip = serde_json::from_slice(&fs::read(&manifest)?)?;
    clip.manifest = manifest;
    let settings = crate::model::Settings {
        output_dir: clip.manifest.parent().unwrap().to_path_buf(),
        ..Default::default()
    };
    let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let result = finished.clone();
    let options = eframe::NativeOptions {
        persist_window: false,
        persistence_path: Some(settings.output_dir.join(format!(
                ".ui-test-{}.ron",
                chrono::Local::now()
                    .timestamp_nanos_opt()
                    .unwrap_or_default()
            ))),
        viewport: egui::ViewportBuilder::default()
            .with_title("Noclip editor UI test")
            .with_inner_size([1440., 920.])
            .with_min_inner_size([1060., 720.]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "NoclipEditorTest",
        options,
        Box::new(move |cc| {
            cc.egui_ctx
                .memory_mut(|memory| *memory = egui::Memory::default());
            crate::ui::configure_style(&cc.egui_ctx);
            let mut editor = ClipEditor::new(clip, &settings, &cc.egui_ctx)
                .map_err(|e| Box::<dyn std::error::Error + Send + Sync>::from(e.to_string()))?;
            editor.capture_output = Some(output);
            Ok(Box::new(EditorTestApp {
                editor,
                finished,
                started: Instant::now(),
                last_log: None,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    anyhow::ensure!(
        result.load(Ordering::Relaxed),
        "Editor screenshot did not finish"
    );
    Ok(())
}

struct EditorTestApp {
    editor: ClipEditor,
    finished: Arc<std::sync::atomic::AtomicBool>,
    started: Instant,
    last_log: Option<Instant>,
}

impl eframe::App for EditorTestApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.editor.rendered_frames == 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(1060., 720.)));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(1440., 920.)));
        }
        self.editor.ui(ctx);
        if self
            .last_log
            .is_none_or(|time| time.elapsed() > Duration::from_secs(2))
        {
            println!(
                "Editor: {} frames, viewport={:?}, metadata={}, screenshot_requested={}, error={:?}",
                self.editor.rendered_frames,
                ctx.screen_rect().size(),
                self.editor.metadata_ready,
                self.editor.capture_requested,
                self.editor.error
            );
            self.last_log = Some(Instant::now());
        }
        ctx.request_repaint_after(Duration::from_millis(30));
        if self.editor.capture_complete {
            self.finished.store(true, Ordering::Relaxed);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.started.elapsed() > Duration::from_secs(20) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TrimHarness {
        ctx: egui::Context,
        start: f64,
        end: f64,
        drag: Option<TimelineDrag>,
        clock: f64,
    }
    impl TrimHarness {
        fn new() -> Self {
            Self {
                ctx: egui::Context::default(),
                start: 0.,
                end: 10.,
                drag: None,
                clock: 0.,
            }
        }
        fn frame(&mut self, events: Vec<egui::Event>) -> Rect {
            self.clock += 1. / 60.;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 200.))),
                time: Some(self.clock),
                events,
                ..Default::default()
            };
            let mut rect = Rect::NOTHING;
            let _ = self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let (r, response) =
                        ui.allocate_exact_size(Vec2::new(800., 54.), egui::Sense::click_and_drag());
                    rect = r;
                    trim_interaction(
                        ui,
                        &response,
                        r,
                        10.,
                        &mut self.start,
                        &mut self.end,
                        &mut self.drag,
                    );
                });
            });
            rect
        }
        fn drag(&mut self, from: Pos2, to: Pos2) {
            self.frame(vec![
                egui::Event::PointerMoved(from),
                egui::Event::PointerButton {
                    pos: from,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ]);
            self.frame(vec![egui::Event::PointerMoved(to)]);
            self.frame(vec![egui::Event::PointerButton {
                pos: to,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            }]);
        }
    }
    #[test]
    fn fast_edge_drags_trim_instead_of_scrubbing() {
        let mut h = TrimHarness::new();
        let rect = h.frame(vec![]);
        h.drag(
            egui::pos2(rect.left() + 8., rect.center().y),
            egui::pos2(rect.left() + 160., rect.center().y),
        );
        assert!((h.start - 2.).abs() < 0.01);
        assert_eq!(h.end, 10.);
        h.drag(
            egui::pos2(rect.right() - 8., rect.center().y),
            egui::pos2(rect.left() + 640., rect.center().y),
        );
        assert!((h.end - 8.).abs() < 0.01);
        assert!(h.drag.is_none());
    }
    #[test]
    fn reverse_drag_selects_a_range_and_edges_cannot_cross() {
        let mut h = TrimHarness::new();
        let rect = h.frame(vec![]);
        h.drag(
            egui::pos2(rect.left() + 640., rect.center().y),
            egui::pos2(rect.left() + 320., rect.center().y),
        );
        assert!((h.start - 4.).abs() < 0.01);
        assert!((h.end - 8.).abs() < 0.01);
        h.drag(
            egui::pos2(rect.left() + 320., rect.center().y),
            egui::pos2(rect.right() + 100., rect.center().y),
        );
        assert!(h.end > h.start && (h.end - h.start - 0.05).abs() < 0.001);
    }
}
