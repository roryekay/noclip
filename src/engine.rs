use crate::{
    audio,
    capture::{self, Ring},
    media,
    model::{Clip, Settings, Source, safe_name},
};
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

pub enum Request {
    Start {
        sources: Vec<Source>,
        selected: Vec<String>,
        settings: Box<Settings>,
    },
    Stop,
    Sources {
        sources: Vec<Source>,
        selected: Vec<String>,
        settings: Box<Settings>,
    },
    Save {
        source_id: String,
        selection: Option<crate::model::ClipTracks>,
    },
    SaveGroup {
        source_ids: Vec<String>,
        tracks: crate::model::ClipTracks,
        name: String,
        max_mb: Option<f64>,
    },
    Microphones {
        selected: Vec<String>,
        all: bool,
    },
    Shutdown,
}
pub enum Event {
    Status(String),
    Error(String),
    Started {
        encoder: String,
        sources: Vec<String>,
    },
    Stopped,
    ActiveSources(Vec<String>),
    Saved(Box<Clip>),
    GroupLibrary(Box<Clip>),
    GroupReady {
        outputs: Vec<(PathBuf, PathBuf)>,
        omitted: Vec<String>,
    },
    JobDone,
    Microphones(Vec<audio::MicrophoneStatus>),
}

pub struct Backend {
    pub tx: Sender<Request>,
    pub rx: Receiver<Event>,
    handle: Option<thread::JoinHandle<()>>,
    frames: Arc<Mutex<HashMap<String, capture::FrameFeed>>>,
}
impl Backend {
    pub fn new() -> Self {
        let (tx, requests) = unbounded();
        let (events, rx) = unbounded();
        let frames = Arc::new(Mutex::new(HashMap::new()));
        let feeds = frames.clone();
        let handle = thread::spawn(move || backend(requests, events, feeds));
        Self {
            tx,
            rx,
            handle: Some(handle),
            frames,
        }
    }
    pub fn frame_for(&self, id: &str) -> Option<capture::Pixels> {
        let feed = self.frame_feed(id)?;
        feed.lock().unwrap().as_ref().cloned()
    }
    pub fn frame_feed(&self, id: &str) -> Option<capture::FrameFeed> {
        self.frames.lock().unwrap().get(id).cloned()
    }
}
impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.tx.send(Request::Shutdown);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

pub struct RecordedSource {
    pub source: Source,
    pub ring: Ring,
    pub profile: crate::model::CaptureProfile,
    pub(crate) _worker: capture::VideoWorker,
}
pub struct RecordedAudio {
    pub name: String,
    pub device_id: Option<String>,
    pub pid: Option<u32>,
    pub ring: Ring,
    _worker: audio::AudioWorker,
}
impl RecordedAudio {
    pub fn is_live(&self) -> bool {
        !self._worker.is_finished()
    }
}
pub struct Session {
    pub sources: Vec<RecordedSource>,
    pub audio: Vec<RecordedAudio>,
    pub settings: Settings,
    pub ffmpeg: PathBuf,
    pub directory: PathBuf,
    encoder: String,
    available: Vec<Source>,
    selected: Vec<String>,
    progress: HashMap<String, (u64, Instant)>,
    retries: HashMap<String, (u32, Instant)>,
    restarting: std::collections::HashSet<String>,
    flash_pending: HashMap<String, Arc<std::sync::atomic::AtomicBool>>,
}

impl Session {
    pub fn start(
        sources: Vec<Source>,
        selected: Vec<String>,
        settings: Settings,
        report: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<(Self, String)> {
        anyhow::ensure!(
            (1..=240).contains(&settings.fps)
                && (128..=4320).contains(&settings.height)
                && (1..=200).contains(&settings.bitrate_mbps)
                && (10..=3600).contains(&settings.replay_seconds),
            "Capture settings are outside the supported range"
        );
        for profile in settings.profiles.values() {
            anyhow::ensure!(
                (1..=240).contains(&profile.fps)
                    && (128..=4320).contains(&profile.height)
                    && (1..=200).contains(&profile.bitrate_mbps),
                "Source quality settings are outside the supported range"
            );
        }
        anyhow::ensure!(
            !selected.is_empty() || settings.waits_for_apps(),
            "Choose at least one application or display to record"
        );
        let ffmpeg = media::find_ffmpeg(&settings.ffmpeg_path)?;
        let encoder = media::choose_encoder(&ffmpeg, &settings.encoder)?;
        let directory = settings.output_dir.join("Buffer").join(format!(
            "{}-{}",
            chrono::Local::now().format("%Y%m%d-%H%M%S-%3f"),
            std::process::id()
        ));
        fs::create_dir_all(&directory)?;
        let mut video = vec![];
        for source in sources.iter().filter(|s| selected.contains(&s.id)) {
            let ring = Ring::new(
                directory.join(safe_name(&source.id)),
                "ts",
                settings.replay_seconds,
            )?;
            let mut source_settings = settings.clone();
            if let Some(profile) = settings.profiles.get(&source.app) {
                source_settings.fps = profile.fps;
                source_settings.height = profile.height;
                source_settings.bitrate_mbps = profile.bitrate_mbps;
            }
            let worker = capture::start(
                source.clone(),
                source_settings.clone(),
                ffmpeg.clone(),
                encoder.clone(),
                ring.clone(),
                report.clone(),
            );
            video.push(RecordedSource {
                source: source.clone(),
                ring,
                profile: crate::model::CaptureProfile {
                    fps: source_settings.fps,
                    height: source_settings.height,
                    bitrate_mbps: source_settings.bitrate_mbps,
                },
                _worker: worker,
            });
        }
        anyhow::ensure!(
            !video.is_empty() || settings.waits_for_apps(),
            "Selected sources are no longer available. Refresh the source list."
        );
        let mut tracks = vec![];
        for (pid, name) in audio::app_audio_sources(&sources, &settings.audio_apps) {
            let ring = Ring::new(
                directory.join(format!("audio-{pid}")),
                "wav",
                settings.replay_seconds,
            )?;
            let worker = audio::start(pid, name.clone(), ring.clone(), report.clone());
            tracks.push(RecordedAudio {
                name,
                device_id: None,
                pid: Some(pid),
                ring,
                _worker: worker,
            });
        }
        let mut session = Self {
            flash_pending: video
                .iter()
                .map(|s| (s.source.id.clone(), s.ring.flash_pending.clone()))
                .collect(),
            sources: video,
            audio: tracks,
            settings,
            ffmpeg,
            directory,
            encoder: encoder.clone(),
            available: sources,
            selected,
            progress: HashMap::new(),
            retries: HashMap::new(),
            restarting: Default::default(),
        };
        session.sync_microphones(report)?;
        Ok((session, encoder))
    }

    pub fn sync_sources(
        &mut self,
        sources: &[Source],
        selected: &[String],
        settings: Settings,
        report: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<()> {
        self.available = sources.to_vec();
        self.selected = selected.to_vec();
        self.flash_pending.retain(|id, _| selected.contains(id));
        self.settings = settings;
        let desired: Vec<_> = sources
            .iter()
            .filter(|s| {
                selected.contains(&s.id)
                    && !matches!(s.kind, crate::model::SourceKind::Audio { .. })
            })
            .collect();
        let previous = std::mem::take(&mut self.sources);
        for source in previous {
            if desired
                .iter()
                .any(|s| s.id == source.source.id && s.kind == source.source.kind)
                && !self.restarting.contains(&source.source.id)
            {
                self.sources.push(source);
            } else {
                let ring = source.ring.clone();
                drop(source);
                clean_segments(&ring);
            }
        }
        for source in desired {
            if self
                .sources
                .iter()
                .any(|s| s.source.id == source.id && s.source.kind == source.kind)
            {
                continue;
            }
            let profile = self.settings.profiles.get(&source.app).cloned().unwrap_or(
                crate::model::CaptureProfile {
                    fps: self.settings.fps,
                    height: self.settings.height,
                    bitrate_mbps: self.settings.bitrate_mbps,
                },
            );
            anyhow::ensure!(
                (1..=240).contains(&profile.fps)
                    && (128..=4320).contains(&profile.height)
                    && (1..=200).contains(&profile.bitrate_mbps),
                "Source quality settings are outside the supported range"
            );
            let mut ring = Ring::new(
                self.directory.join(format!(
                    "{}-{}",
                    safe_name(&source.id),
                    chrono::Local::now()
                        .timestamp_nanos_opt()
                        .unwrap_or_default()
                )),
                "ts",
                self.settings.replay_seconds,
            )?;
            let mut capture_settings = self.settings.clone();
            ring.flash_pending = self
                .flash_pending
                .entry(source.id.clone())
                .or_insert_with(|| ring.flash_pending.clone())
                .clone();
            capture_settings.fps = profile.fps;
            capture_settings.height = profile.height;
            capture_settings.bitrate_mbps = profile.bitrate_mbps;
            let worker = capture::start(
                source.clone(),
                capture_settings,
                self.ffmpeg.clone(),
                self.encoder.clone(),
                ring.clone(),
                report.clone(),
            );
            self.sources.push(RecordedSource {
                source: source.clone(),
                ring,
                profile,
                _worker: worker,
            });
        }
        let audio = audio::app_audio_sources(sources, &self.settings.audio_apps);
        let previous = std::mem::take(&mut self.audio);
        for track in previous {
            if track.pid.is_none_or(|pid| {
                audio
                    .iter()
                    .any(|(id, name)| *id == pid && name == &track.name)
            }) {
                self.audio.push(track);
            } else {
                let ring = track.ring.clone();
                drop(track);
                clean_segments(&ring);
            }
        }
        for (pid, name) in audio {
            if self.audio.iter().any(|t| t.pid == Some(pid)) {
                continue;
            }
            let ring = Ring::new(
                self.directory.join(format!(
                    "audio-{pid}-{}",
                    chrono::Local::now()
                        .timestamp_nanos_opt()
                        .unwrap_or_default()
                )),
                "wav",
                self.settings.replay_seconds,
            )?;
            let worker = audio::start(pid, name.clone(), ring.clone(), report.clone());
            self.audio.push(RecordedAudio {
                name,
                device_id: None,
                pid: Some(pid),
                ring,
                _worker: worker,
            });
        }
        self.restarting.clear();
        Ok(())
    }

    pub fn maintain(&mut self, report: Arc<dyn Fn(String) + Send + Sync>) -> Result<bool> {
        use std::sync::atomic::Ordering;
        let now = Instant::now();
        for source in &self.sources {
            let id = &source.source.id;
            let written = source.ring.frames_written.load(Ordering::Relaxed);
            let progress = self.progress.entry(id.clone()).or_insert((written, now));
            if progress.0 != written {
                *progress = (written, now);
                if written > source.profile.fps as u64 * 2 {
                    self.retries.remove(id);
                }
            } else if source._worker.is_running()
                && source.ring.encoder_started()
                && now.duration_since(progress.1) > Duration::from_secs(8)
            {
                source._worker.stop.store(true, Ordering::Relaxed);
                source.ring.terminate_encoder();
                crate::diagnostics::record(
                    "recovery",
                    &format!(
                        "{}: encoder stopped advancing; restarting its capture",
                        source.source.app
                    ),
                );
            }
            if source._worker.is_finished()
                && self.selected.contains(id)
                && self
                    .available
                    .iter()
                    .any(|s| &s.id == id && s.kind == source.source.kind)
                && self.retries.get(id).is_none_or(|(_, next)| now >= *next)
            {
                let count = self
                    .retries
                    .get(id)
                    .map_or(1, |(count, _)| count.saturating_add(1));
                let delay = (2u64.saturating_pow(count.min(5))).min(30);
                self.retries
                    .insert(id.clone(), (count, now + Duration::from_secs(delay)));
                self.restarting.insert(id.clone());
                self.progress.remove(id);
                crate::diagnostics::record(
                    "recovery",
                    &format!("Reconnecting {} (attempt {count})", source.source.app),
                );
            }
        }
        if self.restarting.is_empty() {
            return Ok(false);
        }
        self.sync_sources(
            &self.available.clone(),
            &self.selected.clone(),
            self.settings.clone(),
            report,
        )?;
        Ok(true)
    }

    pub fn sync_microphones(&mut self, report: Arc<dyn Fn(String) + Send + Sync>) -> Result<()> {
        use std::hash::{Hash, Hasher};
        if !self.settings.capture_all_mics && self.settings.microphones.is_empty() {
            self.audio.retain(|track| track.device_id.is_none());
            return Ok(());
        }
        let available = audio::microphones()?;
        let selected = audio::selected_microphones(
            available,
            &self.settings.microphones,
            self.settings.capture_all_mics,
        );
        self.audio.retain(|track| {
            track
                .device_id
                .as_ref()
                .is_none_or(|id| selected.iter().any(|d| &d.id == id))
        });
        for device in selected {
            if self
                .audio
                .iter()
                .any(|t| t.device_id.as_ref() == Some(&device.id))
            {
                continue;
            }
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            device.id.hash(&mut hash);
            let ring = Ring::new(
                self.directory.join(format!(
                    "mic-{:016x}-{}",
                    hash.finish(),
                    chrono::Local::now()
                        .timestamp_nanos_opt()
                        .unwrap_or_default()
                )),
                "wav",
                self.settings.replay_seconds,
            )?;
            let name = format!("Microphone · {}", device.name);
            let worker = audio::start_microphone(
                device.id.clone(),
                name.clone(),
                ring.clone(),
                report.clone(),
            );
            self.audio.push(RecordedAudio {
                name,
                device_id: Some(device.id),
                pid: None,
                ring,
                _worker: worker,
            });
        }
        Ok(())
    }

    pub fn microphone_status(&self) -> Vec<audio::MicrophoneStatus> {
        use std::sync::atomic::Ordering;
        self.audio
            .iter()
            .filter_map(|t| {
                t.device_id.as_ref().map(|id| audio::MicrophoneStatus {
                    id: id.clone(),
                    level: f32::from_bits(t._worker.level.load(Ordering::Relaxed)),
                    live: !t._worker.is_finished()
                        && t._worker.received_frames.load(Ordering::Relaxed) > 0,
                })
            })
            .collect()
    }

    pub fn snapshot(&self, source_id: &str) -> Result<Clip> {
        crate::replay::snapshot(self, source_id)
    }
}
fn clean_segments(ring: &Ring) {
    for (_, file) in ring.files() {
        let _ = fs::remove_file(file);
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        // Stop all captures before joining any of them.
        for source in &self.sources {
            source
                ._worker
                .stop
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.sources.clear();
        for track in &self.audio {
            track
                ._worker
                .stop
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.audio.clear();
        // Session directory is generated beneath the configured Buffer directory.
        // Keep encoder logs, remove only our known replay segment files.
        if let Ok(entries) = fs::read_dir(&self.directory) {
            for entry in entries.flatten() {
                if let Ok(files) = fs::read_dir(entry.path()) {
                    for file in files.flatten() {
                        let name = file.file_name().to_string_lossy().to_string();
                        if name.starts_with("seg-") {
                            let _ = fs::remove_file(file.path());
                        }
                    }
                }
            }
        }
    }
}

fn backend(
    requests: Receiver<Request>,
    events: Sender<Event>,
    frames: Arc<Mutex<HashMap<String, capture::FrameFeed>>>,
) {
    let mut session: Option<Session> = None;
    let mut last_active = Vec::<String>::new();
    loop {
        if let Some(current) = session.as_mut() {
            let sender = events.clone();
            match current.maintain(Arc::new(move |error| {
                crate::diagnostics::record("capture-error", &error);
                let _ = sender.send(Event::Error(error));
            })) {
                Ok(true) => {
                    *frames.lock().unwrap() = current
                        .sources
                        .iter()
                        .map(|s| (s.source.id.clone(), s.ring.frames.clone()))
                        .collect();
                }
                Ok(false) => {}
                Err(error) => {
                    crate::diagnostics::record("recovery-error", &format!("{error:#}"));
                }
            }
        }
        let request = match requests.recv_timeout(Duration::from_millis(250)) {
            Ok(request) => request,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                if let Some(current) = session.as_ref() {
                    let _ = events.send(Event::Microphones(current.microphone_status()));
                    let active: Vec<_> = current
                        .sources
                        .iter()
                        .filter(|s| s._worker.is_running())
                        .map(|s| s.source.id.clone())
                        .collect();
                    if active != last_active {
                        let _ = events.send(Event::ActiveSources(active.clone()));
                        last_active = active.clone();
                    }
                    // Selected captures can temporarily close during a display
                    // reset. Keep the session so maintenance can reconnect them.
                }
                continue;
            }
        };
        let outcome = match request {
            Request::Start {
                sources,
                selected,
                settings,
            } => {
                session.take();
                frames.lock().unwrap().clear();
                let _ = events.send(Event::Status("Checking hardware encoders…".into()));
                let sender = events.clone();
                let report = Arc::new(move |error| {
                    let _ = sender.send(Event::Error(error));
                });
                match Session::start(sources, selected, *settings, report) {
                    Ok((new, encoder)) => {
                        let ids: Vec<_> = new.sources.iter().map(|s| s.source.id.clone()).collect();
                        *frames.lock().unwrap() = new
                            .sources
                            .iter()
                            .map(|s| (s.source.id.clone(), s.ring.frames.clone()))
                            .collect();
                        last_active = ids.clone();
                        session = Some(new);
                        let _ = events.send(Event::Started {
                            encoder,
                            sources: ids,
                        });
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            Request::Stop => {
                session.take();
                frames.lock().unwrap().clear();
                last_active.clear();
                let _ = events.send(Event::Stopped);
                Ok(())
            }
            Request::Microphones { selected, all } => {
                if let Some(current) = session.as_mut() {
                    current.settings.microphones = selected;
                    current.settings.capture_all_mics = all;
                    let sender = events.clone();
                    let result = current.sync_microphones(Arc::new(move |error| {
                        let _ = sender.send(Event::Error(error));
                    }));
                    let _ = events.send(Event::Microphones(current.microphone_status()));
                    result
                } else {
                    Ok(())
                }
            }
            Request::Sources {
                sources,
                selected,
                settings,
            } => {
                if let Some(current) = session.as_mut() {
                    let sender = events.clone();
                    let result = current.sync_sources(
                        &sources,
                        &selected,
                        *settings,
                        Arc::new(move |error| {
                            let _ = sender.send(Event::Error(error));
                        }),
                    );
                    *frames.lock().unwrap() = current
                        .sources
                        .iter()
                        .map(|s| (s.source.id.clone(), s.ring.frames.clone()))
                        .collect();
                    let active: Vec<_> = current
                        .sources
                        .iter()
                        .filter(|s| s._worker.is_running())
                        .map(|s| s.source.id.clone())
                        .collect();
                    last_active = active.clone();
                    let _ = events.send(Event::ActiveSources(active));
                    result
                } else {
                    Ok(())
                }
            }
            Request::Save {
                source_id,
                selection,
            } => {
                let _ = events.send(Event::Status("Saving replay and isolated audio…".into()));
                match session
                    .as_ref()
                    .context("Start recording before saving a replay")
                    .and_then(|s| {
                        crate::replay::snapshot_selected(s, &source_id, selection.as_ref())
                    }) {
                    Ok(clip) => {
                        let _ = events.send(Event::Saved(Box::new(clip)));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            Request::SaveGroup {
                source_ids,
                tracks,
                name,
                max_mb,
            } => {
                let _ = events.send(Event::Status(format!("Saving group {name}…")));
                session
                    .as_ref()
                    .context("Start recording before clipping a group")
                    .and_then(|s| save_group(s, &source_ids, &tracks, &name, max_mb, &events))
            }
            Request::Shutdown => break,
        };
        if let Err(e) = outcome {
            let _ = events.send(Event::Error(format!("{e:#}")));
            let _ = events.send(Event::JobDone);
        }
    }
}

pub fn group_outputs(
    session: &Session,
    source_ids: &[String],
    tracks: &crate::model::ClipTracks,
    name: &str,
    max_mb: Option<f64>,
    saved: impl FnOnce(&Clip),
) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut clip = crate::replay::snapshot_group(session, source_ids, tracks)?;
    clip.name = format!("{}-{}", clip.name, safe_name(name));
    clip.save()?;
    saved(&clip);
    let root = session
        .settings
        .output_dir
        .join("Exports")
        .join("Groups")
        .join(safe_name(name));
    let gains = vec![1.; clip.audio.len()];
    let mut outputs = vec![];
    for (index, video) in clip.video_tracks().iter().enumerate() {
        let output = root.join(format!(
            "{}-{}-{:02}-{}.mp4",
            video.file.file_stem().unwrap_or_default().to_string_lossy(),
            safe_name(name),
            index + 1,
            clip.id.rsplit('-').next().unwrap_or("clip")
        ));
        let path = if let Some(max_mb) = max_mb {
            media::export(
                &session.ffmpeg,
                &clip,
                &crate::model::ExportOptions {
                    start: 0.,
                    end: clip.duration,
                    max_mb: Some(max_mb),
                    height: session.settings.height,
                    fps: video.fps,
                    gains: gains.clone(),
                    separate_tracks: false,
                    output,
                    video_index: index,
                    canvas: crate::model::Canvas::Original,
                },
                |_| {},
            )?
        } else {
            media::save_original(&session.ffmpeg, &clip, index, &gains, false, &output)?
        };
        outputs.push((path, video.thumbnail.clone()));
    }
    Ok(outputs)
}
fn save_group(
    session: &Session,
    source_ids: &[String],
    tracks: &crate::model::ClipTracks,
    name: &str,
    max_mb: Option<f64>,
    events: &Sender<Event>,
) -> Result<()> {
    let omitted = crate::replay::unavailable_group_audio(session, tracks);
    let outputs = group_outputs(session, source_ids, tracks, name, max_mb, |clip| {
        let _ = events.send(Event::GroupLibrary(Box::new(clip.clone())));
    })?;
    let _ = events.send(Event::GroupReady { outputs, omitted });
    Ok(())
}
