use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum SourceKind {
    Window {
        hwnd: isize,
        pid: u32,
    },
    Monitor {
        index: usize,
        #[serde(default)]
        device: String,
    },
    Audio {
        pid: u32,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub app: String,
    pub kind: SourceKind,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub fps: u32,
    pub height: u32,
    pub bitrate_mbps: u32,
    pub replay_seconds: u32,
    pub encoder: String,
    pub cursor: bool,
    pub hotkey: String,
    pub clip_bindings: Vec<ClipBinding>,
    pub launch_at_login: bool,
    pub output_dir: PathBuf,
    pub default_app: String,
    pub display_devices: std::collections::BTreeMap<String, String>,
    pub armed_apps: Vec<String>,
    pub audio_apps: Vec<String>,
    pub ffmpeg_path: String,
    pub profiles: std::collections::BTreeMap<String, CaptureProfile>,
    pub muted_audio: Vec<String>,
    pub capture_all_displays: bool,
    pub capture_all_audio: bool,
    pub microphones: Vec<String>,
    pub microphone_names: std::collections::BTreeMap<String, String>,
    pub capture_all_mics: bool,
    pub record_on_launch: bool,
    pub auto_record_new_apps: bool,
    pub app_choices: std::collections::BTreeMap<String, AppChoice>,
    pub app_choices_initialized: bool,
    pub follow_recorded_app: bool,
    pub preview_width: f32,
    pub preview_height: f32,
    pub added_sources: Vec<GroupSource>,
    pub added_sources_initialized: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptureProfile {
    pub fps: u32,
    pub height: u32,
    pub bitrate_mbps: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppChoice {
    pub record: bool,
    pub audio: bool,
    pub muted: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let videos = directories::UserDirs::new()
            .and_then(|d| d.video_dir().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            fps: 60,
            height: 1080,
            bitrate_mbps: 16,
            replay_seconds: 60,
            encoder: "Auto".into(),
            cursor: true,
            hotkey: "Ctrl+Shift+F8".into(),
            clip_bindings: vec![],
            launch_at_login: false,
            output_dir: videos.join("Noclip"),
            default_app: String::new(),
            display_devices: Default::default(),
            armed_apps: vec![],
            audio_apps: vec![],
            ffmpeg_path: String::new(),
            profiles: Default::default(),
            muted_audio: vec![],
            capture_all_displays: false,
            capture_all_audio: false,
            microphones: vec![],
            microphone_names: Default::default(),
            capture_all_mics: false,
            record_on_launch: false,
            auto_record_new_apps: true,
            app_choices: Default::default(),
            app_choices_initialized: false,
            follow_recorded_app: true,
            preview_width: 0.,
            preview_height: 0.,
            added_sources: vec![],
            added_sources_initialized: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum VideoTarget {
    Monitor { device: String, name: String },
    Application { app: String, title: String },
}
impl VideoTarget {
    pub fn for_source(source: &Source) -> Option<Self> {
        match &source.kind {
            SourceKind::Monitor { device, .. } => Some(Self::Monitor {
                device: device.clone(),
                name: source.app.clone(),
            }),
            SourceKind::Window { .. } => Some(Self::Application {
                app: source.app.clone(),
                title: source.name.clone(),
            }),
            SourceKind::Audio { .. } => None,
        }
    }
    pub fn label(&self) -> String {
        match self {
            Self::Monitor { name, .. } => name.clone(),
            Self::Application { app, title } => format!("{app} / {title}"),
        }
    }
    pub fn resolve<'a>(
        &self,
        sources: &'a [Source],
        active: &[String],
        preferred: &str,
    ) -> Option<&'a Source> {
        let matches = |s: &&Source| {
            active.contains(&s.id)
                && match (self, &s.kind) {
                    (
                        Self::Monitor { device, .. },
                        SourceKind::Monitor {
                            device: current, ..
                        },
                    ) => current == device,
                    (Self::Application { app, .. }, SourceKind::Window { .. }) => {
                        s.app.eq_ignore_ascii_case(app)
                    }
                    _ => false,
                }
        };
        let candidates: Vec<_> = sources.iter().filter(matches).collect();
        candidates
            .iter()
            .find(|s| matches!(self, Self::Application { title, .. } if &s.name == title))
            .copied()
            .or_else(|| candidates.iter().find(|s| s.id == preferred).copied())
            .or_else(|| candidates.first().copied())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipBinding {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub hotkey: String,
    pub video: Option<VideoTarget>,
    pub tracks: ClipTracks,
    #[serde(default)]
    pub group: bool,
    #[serde(default)]
    pub sources: Vec<GroupSource>,
    #[serde(default)]
    pub max_mb: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum GroupSource {
    Video(VideoTarget),
    Audio { app: String },
    Microphone { id: String, name: String },
}
impl GroupSource {
    pub fn label(&self) -> String {
        match self {
            Self::Video(target) => target.label(),
            Self::Audio { app } => format!("audio / {app}"),
            Self::Microphone { name, .. } => format!("mic / {name}"),
        }
    }
    pub fn same_source(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Video(VideoTarget::Monitor { device: a, .. }),
                Self::Video(VideoTarget::Monitor { device: b, .. }),
            ) => a.eq_ignore_ascii_case(b),
            (Self::Microphone { id: a, .. }, Self::Microphone { id: b, .. }) => a == b,
            (Self::Audio { app: a }, Self::Audio { app: b }) => a.eq_ignore_ascii_case(b),
            _ => self == other,
        }
    }
}
impl ClipBinding {
    pub fn video_targets(&self) -> Vec<VideoTarget> {
        if self.group {
            self.sources
                .iter()
                .filter_map(|s| {
                    if let GroupSource::Video(v) = s {
                        Some(v.clone())
                    } else {
                        None
                    }
                })
                .collect()
        } else {
            self.video.iter().cloned().collect()
        }
    }
    pub fn selected_tracks(&self) -> ClipTracks {
        if !self.group {
            return self.tracks.clone();
        }
        ClipTracks {
            seconds: self.tracks.seconds,
            audio_apps: self
                .sources
                .iter()
                .filter_map(|s| {
                    if let GroupSource::Audio { app } = s {
                        Some(app.clone())
                    } else {
                        None
                    }
                })
                .collect(),
            microphones: self
                .sources
                .iter()
                .filter_map(|s| {
                    if let GroupSource::Microphone { id, .. } = s {
                        Some(id.clone())
                    } else {
                        None
                    }
                })
                .collect(),
        }
    }
    pub fn add_source(&mut self, source: GroupSource) -> bool {
        if self.sources.iter().any(|s| s.same_source(&source)) {
            return false;
        }
        self.sources.push(source);
        true
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClipTracks {
    pub audio_apps: Vec<String>,
    pub microphones: Vec<String>,
    pub seconds: u32,
}
impl ClipTracks {
    pub fn includes(&self, app_name: &str, microphone: Option<&str>) -> bool {
        match microphone {
            Some(id) => self.microphones.iter().any(|s| s == id),
            None => self.audio_apps.iter().any(|s| s == app_name),
        }
    }
}

impl Settings {
    pub fn waits_for_apps(&self) -> bool {
        self.auto_record_new_apps || self.app_choices.values().any(|c| c.record)
    }
    pub fn app_key(app: &str) -> String {
        app.to_lowercase()
    }
    pub fn discover_apps(&mut self, sources: &[Source]) -> bool {
        let mut changed = false;
        // Migrate explicit old choices without treating every currently open
        // app as newly launched when upgrading an existing installation.
        let initial = !self.app_choices_initialized;
        for app in sources
            .iter()
            .filter(|s| !matches!(s.kind, SourceKind::Monitor { .. }))
            .map(|s| &s.app)
            .chain(
                self.armed_apps
                    .iter()
                    .filter(|s| !s.starts_with("Display ") && !s.starts_with("monitor:")),
            )
        {
            let key = Self::app_key(app);
            if let std::collections::btree_map::Entry::Vacant(entry) = self.app_choices.entry(key) {
                let record = if initial {
                    self.armed_apps.contains(app)
                } else {
                    self.auto_record_new_apps && !self.added_sources_initialized
                };
                entry.insert(AppChoice {
                    record,
                    audio: self.audio_apps.contains(app) || (!initial && record),
                    muted: self.muted_audio.contains(app),
                });
                changed = true;
            }
        }
        self.app_choices_initialized = true;
        for source in sources
            .iter()
            .filter(|s| !matches!(s.kind, SourceKind::Monitor { .. }))
        {
            if let Some(choice) = self.app_choices.get(&Self::app_key(&source.app)) {
                if choice.audio && !self.audio_apps.contains(&source.app) {
                    self.audio_apps.push(source.app.clone());
                }
                if choice.muted && !self.muted_audio.contains(&source.app) {
                    self.muted_audio.push(source.app.clone());
                }
            }
        }
        changed || initial
    }
    pub fn remember_app(&mut self, app: &str, record: Option<bool>) {
        let choice = self
            .app_choices
            .entry(Self::app_key(app))
            .or_insert(AppChoice {
                record: false,
                audio: false,
                muted: false,
            });
        if let Some(record) = record {
            choice.record = record;
        }
        choice.audio = self.audio_apps.contains(&app.to_owned());
        choice.muted = self.muted_audio.contains(&app.to_owned());
    }
    pub fn app_records(&self, app: &str) -> bool {
        self.app_choices
            .get(&Self::app_key(app))
            .is_some_and(|c| c.record)
    }
    pub fn source_records(&self, source: &Source) -> bool {
        match source.kind {
            SourceKind::Window { .. } => self.app_records(&source.app),
            SourceKind::Monitor { .. } => self.armed_apps.contains(&source.app),
            SourceKind::Audio { .. } => false,
        }
    }
    /// Follow physical device identities when friendly display numbers change.
    pub fn remap_displays(&mut self, sources: &[Source]) {
        let displays: Vec<_> = sources
            .iter()
            .filter_map(|s| match &s.kind {
                SourceKind::Monitor { device, .. } => Some((s.app.clone(), device.clone())),
                _ => None,
            })
            .collect();
        let previous = if self.display_devices.is_empty() {
            displays
                .iter()
                .filter_map(|(_, device)| {
                    device
                        .rsplit("DISPLAY")
                        .next()
                        .and_then(|n| n.parse::<usize>().ok())
                        .map(|n| (format!("Display {n}"), device.clone()))
                })
                .collect()
        } else {
            self.display_devices.clone()
        };
        let remap = |name: &str| {
            let device = previous
                .get(name)
                .map(String::as_str)
                .or_else(|| name.strip_prefix("monitor:"));
            match device {
                Some(device) => displays
                    .iter()
                    .find(|(_, current)| current == device)
                    .map(|(name, _)| name.clone())
                    .unwrap_or_else(|| format!("monitor:{device}")),
                None => name.to_owned(),
            }
        };
        self.default_app = remap(&self.default_app);
        self.armed_apps = self.armed_apps.iter().map(|name| remap(name)).collect();
        self.profiles = self
            .profiles
            .iter()
            .map(|(name, profile)| (remap(name), profile.clone()))
            .collect();
        self.display_devices = displays.into_iter().collect();
    }
}

pub fn config_dir() -> PathBuf {
    directories::ProjectDirs::from("", "", "Noclip")
        .map(|p| p.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".noclip"))
}

pub fn load_settings() -> Settings {
    std::fs::read(config_dir().join("settings.json"))
        .ok()
        .and_then(|v| serde_json::from_slice(&v).ok())
        .unwrap_or_default()
}

pub fn save_settings(s: &Settings) -> anyhow::Result<()> {
    std::fs::create_dir_all(config_dir())?;
    std::fs::write(
        config_dir().join("settings.json"),
        serde_json::to_vec_pretty(s)?,
    )?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioTrack {
    pub name: String,
    pub file: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VideoTrack {
    pub name: String,
    pub file: PathBuf,
    /// Seconds of keyframe lead-in before project time zero.
    #[serde(default)]
    pub offset: f64,
    pub duration: f64,
    pub fps: u32,
    pub thumbnail: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Clip {
    pub id: String,
    pub name: String,
    pub source: String,
    pub created: String,
    pub video: PathBuf,
    pub duration: f64,
    pub fps: u32,
    pub audio: Vec<AudioTrack>,
    #[serde(default)]
    pub videos: Vec<VideoTrack>,
    pub thumbnail: PathBuf,
    #[serde(skip)]
    pub manifest: PathBuf,
}

impl Clip {
    pub fn save(&self) -> anyhow::Result<()> {
        std::fs::write(&self.manifest, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
    pub fn video_tracks(&self) -> Vec<VideoTrack> {
        if self.videos.is_empty() {
            vec![VideoTrack {
                name: self.source.clone(),
                file: self.video.clone(),
                offset: 0.,
                duration: self.duration,
                fps: self.fps,
                thumbnail: self.thumbnail.clone(),
            }]
        } else {
            self.videos.clone()
        }
    }
    pub fn video_track(&self, index: usize) -> anyhow::Result<VideoTrack> {
        self.video_tracks()
            .get(index)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("That screen was not saved with this clip"))
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Canvas {
    #[default]
    Original,
    Portrait,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditSegment {
    pub start: f64,
    pub end: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackEdit {
    pub segments: Vec<EditSegment>,
}
impl TrackEdit {
    pub fn single(start: f64, end: f64) -> Self {
        Self {
            segments: vec![EditSegment { start, end }],
        }
    }
    pub fn duration(&self) -> f64 {
        self.segments.iter().map(|s| s.end - s.start).sum()
    }
    pub fn split(&mut self, time: f64) -> Option<usize> {
        let index = self
            .segments
            .iter()
            .position(|s| time >= s.start + 0.05 && time <= s.end - 0.05)?;
        let end = self.segments[index].end;
        self.segments[index].end = time;
        self.segments
            .insert(index + 1, EditSegment { start: time, end });
        Some(index + 1)
    }
    pub fn normalize(&mut self, duration: f64) {
        self.segments
            .retain(|s| s.start.is_finite() && s.end.is_finite());
        self.segments.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut previous = 0_f64;
        self.segments.retain_mut(|s| {
            s.start = s.start.clamp(previous, duration);
            s.end = s.end.clamp(s.start, duration);
            if s.end - s.start < 0.05 {
                false
            } else {
                previous = s.end;
                true
            }
        });
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditTrack {
    Video(usize),
    Audio(usize),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct FileStamp {
    path: PathBuf,
    bytes: u64,
    modified_ns: u128,
}
impl FileStamp {
    fn read(path: &std::path::Path) -> anyhow::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        anyhow::ensure!(
            metadata.is_file(),
            "Source is not a file: {}",
            path.display()
        );
        Ok(Self {
            path: path.to_path_buf(),
            bytes: metadata.len(),
            modified_ns: metadata
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos(),
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedExport {
    signature: String,
    output: FileStamp,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EditProject {
    pub title: String,
    pub description: String,
    pub video_index: usize,
    pub removed_videos: Vec<usize>,
    pub start: f64,
    pub end: f64,
    pub gains: Vec<f32>,
    pub canvas: Canvas,
    pub height: u32,
    pub fps: u32,
    pub max_mb: Option<f64>,
    pub separate_tracks: bool,
    pub last_output: Option<PathBuf>,
    pub video_edits: Vec<TrackEdit>,
    pub audio_edits: Vec<TrackEdit>,
    pub cached_exports: Vec<CachedExport>,
}
impl Default for EditProject {
    fn default() -> Self {
        Self {
            title: String::new(),
            description: String::new(),
            video_index: 0,
            removed_videos: vec![],
            start: 0.,
            end: 0.,
            gains: vec![],
            canvas: Canvas::Original,
            height: 1080,
            fps: 60,
            max_mb: Some(10.),
            separate_tracks: false,
            last_output: None,
            video_edits: vec![],
            audio_edits: vec![],
            cached_exports: vec![],
        }
    }
}
impl EditProject {
    pub fn active_edit_tracks(&self) -> Vec<EditTrack> {
        (0..self.video_edits.len())
            .filter(|i| !self.removed_videos.contains(i))
            .map(EditTrack::Video)
            .chain((0..self.audio_edits.len()).map(EditTrack::Audio))
            .collect()
    }
    pub fn trim_linked(
        &mut self,
        anchor: EditTrack,
        piece: usize,
        start: f64,
        end: f64,
        duration: f64,
    ) -> bool {
        let Some(before) = self.edit(anchor).segments.get(piece).copied() else {
            return false;
        };
        let ds = start - before.start;
        let de = end - before.end;
        let targets: Vec<_> = self
            .active_edit_tracks()
            .into_iter()
            .filter_map(|track| {
                let segments = &self.edit(track).segments;
                let index = if track == anchor {
                    piece
                } else {
                    segments
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| {
                            let distance = |s: &EditSegment| {
                                if de.abs() < 1e-9 {
                                    (s.start - before.start).abs()
                                } else if ds.abs() < 1e-9 {
                                    (s.end - before.end).abs()
                                } else {
                                    ((s.start + s.end) - (before.start + before.end)).abs()
                                }
                            };
                            distance(a).total_cmp(&distance(b))
                        })?
                        .0
                };
                let segment = *segments.get(index)?;
                let lower = index.checked_sub(1).map_or(0., |i| segments[i].end);
                let upper = segments.get(index + 1).map_or(duration, |s| s.start);
                Some((track, index, segment, lower, upper))
            })
            .collect();
        let mut factor = 1_f64;
        for (_, _, s, lower, upper) in &targets {
            if ds < 0. {
                factor = factor.min((s.start - lower) / -ds);
            }
            if de > 0. {
                factor = factor.min((upper - s.end) / de);
            }
            if ds - de > 0. {
                factor = factor.min(((s.end - s.start - 0.05).max(0.)) / (ds - de));
            }
        }
        factor = factor.clamp(0., 1.);
        if factor == 0. || (ds.abs() < 1e-9 && de.abs() < 1e-9) {
            return false;
        }
        for (track, index, s, _, _) in targets {
            self.edit_mut(track).segments[index] = EditSegment {
                start: s.start + ds * factor,
                end: s.end + de * factor,
            };
        }
        self.sync_video_range();
        true
    }
    pub fn render_signature(&self, clip: &Clip, original: bool) -> anyhow::Result<String> {
        anyhow::ensure!(
            !self.removed_videos.contains(&self.video_index),
            "Choose an included screen"
        );
        let video = clip.video_track(self.video_index)?;
        let audio=clip.audio.iter().enumerate().filter(|(i,_)|self.gains.get(*i).copied().unwrap_or(0.)>0.).map(|(i,track)| -> anyhow::Result<_> {
            Ok(serde_json::json!({"source":FileStamp::read(&track.file)?,"name":track.name,"gain":self.gains[i],"edit":if original {None} else {self.audio_edits.get(i)}}))
        }).collect::<anyhow::Result<Vec<_>>>()?;
        Ok(serde_json::to_string(&serde_json::json!({
            "version":1,"original":original,"video":FileStamp::read(&video.file)?,"offset":video.offset,"duration":clip.duration,
            "audio":audio,"separate_tracks":self.separate_tracks,
            "edit":if original {None} else {Some(serde_json::json!({"segments":self.video_edits.get(self.video_index),"canvas":self.canvas,"height":self.height,"fps":self.fps,"max_mb":self.max_mb}))}
        }))?)
    }
    pub fn cached_output(&self, clip: &Clip, original: bool) -> Option<PathBuf> {
        let signature = self.render_signature(clip, original).ok()?;
        self.cached_exports
            .iter()
            .rev()
            .find(|cached| {
                cached.signature == signature
                    && FileStamp::read(&cached.output.path).ok().as_ref() == Some(&cached.output)
            })
            .map(|cached| cached.output.path.clone())
    }
    pub fn remember_output(
        &mut self,
        signature: String,
        path: &std::path::Path,
    ) -> anyhow::Result<()> {
        let output = FileStamp::read(path)?;
        self.cached_exports
            .retain(|cached| cached.signature != signature);
        self.cached_exports.push(CachedExport { signature, output });
        if self.cached_exports.len() > 24 {
            self.cached_exports.remove(0);
        }
        Ok(())
    }
    pub fn for_clip(clip: &Clip) -> Self {
        let path = clip.manifest.with_file_name("edit.json");
        let mut project: Self = std::fs::read(path)
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_else(|| Self {
                title: clip.name.clone(),
                end: clip.duration,
                gains: vec![1.; clip.audio.len()],
                fps: clip.fps,
                ..Self::default()
            });
        project.video_index = project
            .video_index
            .min(clip.video_tracks().len().saturating_sub(1));
        let count = clip.video_tracks().len();
        project.removed_videos.retain(|&i| i < count);
        project.removed_videos.sort_unstable();
        project.removed_videos.dedup();
        if project.removed_videos.len() == count {
            project.removed_videos.retain(|&i| i != project.video_index);
        }
        if project.removed_videos.contains(&project.video_index) {
            project.video_index = (0..count)
                .find(|i| !project.removed_videos.contains(i))
                .unwrap_or(0);
        }
        if !project.start.is_finite() {
            project.start = 0.;
        }
        if !project.end.is_finite() {
            project.end = clip.duration;
        }
        project.start = project.start.clamp(0., (clip.duration - 0.05).max(0.));
        project.end = project
            .end
            .clamp((project.start + 0.05).min(clip.duration), clip.duration);
        project
            .video_edits
            .resize_with(count, || TrackEdit::single(project.start, project.end));
        project.video_edits.truncate(count);
        for edit in &mut project.video_edits {
            edit.normalize(clip.duration);
            if edit.segments.is_empty() {
                *edit = TrackEdit::single(0., clip.duration);
            }
        }
        project
            .audio_edits
            .resize_with(clip.audio.len(), || TrackEdit::single(0., clip.duration));
        project.audio_edits.truncate(clip.audio.len());
        for edit in &mut project.audio_edits {
            edit.normalize(clip.duration);
        }
        project.sync_video_range();
        project.gains.resize(clip.audio.len(), 1.);
        project.gains.truncate(clip.audio.len());
        for gain in &mut project.gains {
            *gain = if gain.is_finite() {
                gain.clamp(0., 2.)
            } else {
                1.
            };
        }
        if ![24, 30, 60, 120].contains(&project.fps) {
            project.fps = clip.fps.clamp(1, 120);
        }
        if ![360, 480, 720, 1080, 1440, 2160].contains(&project.height) {
            project.height = 1080;
        }
        if project.max_mb.is_some_and(|v| !v.is_finite() || v <= 0.) {
            project.max_mb = Some(10.);
        }
        project
    }
    pub fn save(&self, clip: &Clip) -> anyhow::Result<()> {
        let mut saved = self.clone();
        // Preserve callers and old edit.json files that use the original range.
        if let Some(edit) = saved.video_edits.get_mut(saved.video_index) {
            let span = edit
                .segments
                .first()
                .zip(edit.segments.last())
                .map(|(a, b)| (a.start, b.end));
            if span != Some((saved.start, saved.end)) {
                *edit = TrackEdit::single(saved.start, saved.end);
            }
        }
        let destination = clip.manifest.with_file_name("edit.json");
        let temporary = destination.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(&saved)?)?;
        std::fs::rename(temporary, destination)?;
        Ok(())
    }
    pub fn edit(&self, track: EditTrack) -> &TrackEdit {
        match track {
            EditTrack::Video(i) => &self.video_edits[i],
            EditTrack::Audio(i) => &self.audio_edits[i],
        }
    }
    pub fn edit_mut(&mut self, track: EditTrack) -> &mut TrackEdit {
        match track {
            EditTrack::Video(i) => &mut self.video_edits[i],
            EditTrack::Audio(i) => &mut self.audio_edits[i],
        }
    }
    pub fn sync_video_range(&mut self) {
        if let Some(edit) = self.video_edits.get(self.video_index)
            && let (Some(first), Some(last)) = (edit.segments.first(), edit.segments.last())
        {
            self.start = first.start;
            self.end = last.end;
        }
    }
    /// Remove from the edit without deleting any recorded media. Keep one usable source.
    pub fn remove_video(&mut self, index: usize, count: usize) -> bool {
        if index >= count
            || self.removed_videos.contains(&index)
            || count.saturating_sub(self.removed_videos.len()) <= 1
        {
            return false;
        }
        self.removed_videos.push(index);
        if self.video_index == index {
            self.video_index = (0..count)
                .find(|i| !self.removed_videos.contains(i))
                .unwrap();
        }
        true
    }
}

pub fn load_clips(root: &std::path::Path) -> Vec<Clip> {
    let mut clips: Vec<Clip> = std::fs::read_dir(root.join("Clips"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let manifest = entry.path().join("clip.json");
            let mut clip: Clip = serde_json::from_slice(&std::fs::read(&manifest).ok()?).ok()?;
            clip.name = display_clip_name(&clip);
            clip.manifest = manifest;
            Some(clip)
        })
        .collect();
    clips.sort_by(|a, b| b.created.cmp(&a.created));
    clips
}

#[derive(Clone, Debug)]
pub struct ExportOptions {
    pub start: f64,
    pub end: f64,
    pub max_mb: Option<f64>,
    pub height: u32,
    pub fps: u32,
    pub gains: Vec<f32>,
    pub separate_tracks: bool,
    pub output: PathBuf,
    pub video_index: usize,
    pub canvas: Canvas,
}

pub fn safe_name(s: &str) -> String {
    let value: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(72)
        .collect();
    if value.is_empty() {
        "clip".into()
    } else {
        value
    }
}

pub fn recording_name(source: &Source, created: &chrono::DateTime<chrono::Local>) -> String {
    let target = match source.kind {
        SourceKind::Monitor { index, .. } => format!("monitor{index}"),
        _ => std::path::Path::new(&source.app)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&source.app)
            .to_string(),
    };
    format!(
        "{}-{}",
        created.format("%H-%M-%S-%d-%m-%Y"),
        safe_name(&target)
    )
}

/// Present legacy recordings using the new naming format without moving original files.
pub fn display_clip_name(clip: &Clip) -> String {
    let Some((target, _)) = clip.name.split_once(" · ") else {
        return clip.name.clone();
    };
    let Ok(created) = chrono::DateTime::parse_from_rfc3339(&clip.created) else {
        return clip.name.clone();
    };
    let target = if let Some(index) = target.strip_prefix("Display ") {
        format!("monitor{index}")
    } else {
        std::path::Path::new(target)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(target)
            .to_string()
    };
    format!(
        "{}-{}",
        created
            .with_timezone(&chrono::Local)
            .format("%H-%M-%S-%d-%m-%Y"),
        safe_name(&target)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linked_trims_move_all_tracks_and_preserve_individual_offsets() {
        let mut project = EditProject {
            video_edits: vec![TrackEdit::single(0., 60.); 3],
            audio_edits: vec![TrackEdit::single(0., 60.)],
            removed_videos: vec![2],
            ..Default::default()
        };
        assert!(project.trim_linked(EditTrack::Video(0), 0, 5., 55., 60.));
        assert_eq!(project.video_edits[0], TrackEdit::single(5., 55.));
        assert_eq!(project.video_edits[1], TrackEdit::single(5., 55.));
        assert_eq!(project.audio_edits[0], TrackEdit::single(5., 55.));
        assert_eq!(project.video_edits[2], TrackEdit::single(0., 60.));
        project.video_edits[1].segments[0].start = 8.;
        assert_eq!(project.video_edits[0].segments[0].start, 5.);
        assert!(project.trim_linked(EditTrack::Video(0), 0, 7., 55., 60.));
        assert_eq!(project.video_edits[1].segments[0].start, 10.);
        assert_eq!(project.audio_edits[0].segments[0].start, 7.);
    }
    #[test]
    fn linked_trim_stops_at_shared_bounds_without_overlapping_cuts() {
        let mut project = EditProject {
            video_edits: vec![TrackEdit::single(0., 10.), TrackEdit::single(2., 8.)],
            audio_edits: vec![TrackEdit { segments: vec![] }],
            ..Default::default()
        };
        assert!(project.trim_linked(EditTrack::Video(0), 0, 0., 1., 10.));
        assert!(project.video_edits[1].duration() >= 0.05 - 1e-9);
        assert!(project.video_edits[0].duration() > 2.);
        assert!(project.audio_edits[0].segments.is_empty());
    }
    #[test]
    fn unchanged_export_cache_survives_reload_and_rejects_real_changes() {
        let root = std::env::current_dir()
            .unwrap()
            .join("test-output")
            .join(format!(
                "export-cache-{}",
                chrono::Local::now().timestamp_nanos_opt().unwrap()
            ));
        std::fs::create_dir_all(&root).unwrap();
        let video = root.join("video.mp4");
        let audio = root.join("audio.wav");
        let output = root.join("export.mp4");
        std::fs::write(&video, [0; 20]).unwrap();
        std::fs::write(&audio, [0; 30]).unwrap();
        std::fs::write(&output, [0; 10]).unwrap();
        let clip = Clip {
            id: "cache".into(),
            name: "cache".into(),
            source: "screen".into(),
            created: String::new(),
            video: video.clone(),
            duration: 10.,
            fps: 60,
            audio: vec![AudioTrack {
                name: "audio".into(),
                file: audio,
            }],
            videos: vec![],
            thumbnail: root.join("thumb.jpg"),
            manifest: root.join("clip.json"),
        };
        let mut project = EditProject::for_clip(&clip);
        project
            .remember_output(project.render_signature(&clip, false).unwrap(), &output)
            .unwrap();
        project.save(&clip).unwrap();
        let mut project = EditProject::for_clip(&clip);
        assert_eq!(project.cached_output(&clip, false), Some(output.clone()));
        project.title = "renamed display title".into();
        assert_eq!(project.cached_output(&clip, false), Some(output.clone()));
        project.video_edits[0].segments[0].start = 1.;
        assert!(project.cached_output(&clip, false).is_none());
        project.video_edits[0].segments[0].start = 0.;
        project.gains[0] = 0.5;
        assert!(project.cached_output(&clip, false).is_none());
        project.gains[0] = 1.;
        project.max_mb = Some(25.);
        assert!(project.cached_output(&clip, false).is_none());
        project.max_mb = Some(10.);
        assert_eq!(project.cached_output(&clip, false), Some(output.clone()));
        std::fs::write(&video, [0; 21]).unwrap();
        assert!(project.cached_output(&clip, false).is_none());
        project
            .remember_output(project.render_signature(&clip, false).unwrap(), &output)
            .unwrap();
        std::fs::remove_file(&output).unwrap();
        assert!(project.cached_output(&clip, false).is_none());
    }
    #[test]
    fn cuts_and_trims_are_independent_for_every_screen_and_audio_track() {
        let mut screens = [TrackEdit::single(0., 60.), TrackEdit::single(0., 60.)];
        let mut microphone = TrackEdit::single(0., 60.);
        assert_eq!(screens[0].split(20.), Some(1));
        assert_eq!(screens[0].split(35.), Some(2));
        screens[0].segments.remove(1);
        screens[0].segments[0].start = 5.;
        assert_eq!(screens[0].duration(), 40.);
        assert_eq!(screens[1], TrackEdit::single(0., 60.));
        assert_eq!(microphone.split(10.), Some(1));
        microphone.segments.remove(0);
        assert_eq!(microphone.duration(), 50.);
        assert_eq!(screens[0].duration(), 40.);
        assert!(screens[1].split(0.).is_none());
        assert!(screens[1].split(59.99).is_none());
        let saved = serde_json::to_vec(&screens).unwrap();
        assert_eq!(
            serde_json::from_slice::<Vec<TrackEdit>>(&saved).unwrap(),
            screens
        );
    }
    #[test]
    fn malformed_track_ranges_are_clamped_without_overlap() {
        let mut edit = TrackEdit {
            segments: vec![
                EditSegment {
                    start: 5.,
                    end: 80.,
                },
                EditSegment {
                    start: -2.,
                    end: 10.,
                },
                EditSegment {
                    start: f64::NAN,
                    end: 2.,
                },
            ],
        };
        edit.normalize(60.);
        assert_eq!(
            edit.segments,
            vec![
                EditSegment {
                    start: 0.,
                    end: 10.
                },
                EditSegment {
                    start: 10.,
                    end: 60.
                }
            ]
        );
    }
    #[test]
    fn group_members_remember_device_ids_and_exact_audio_choices() {
        let mut group = ClipBinding {
            id: "group".into(),
            name: "game".into(),
            enabled: true,
            hotkey: "Ctrl+F9".into(),
            video: None,
            tracks: ClipTracks {
                seconds: 15,
                ..Default::default()
            },
            group: true,
            sources: vec![],
            max_mb: Some(10.),
        };
        assert!(group.add_source(GroupSource::Video(VideoTarget::Monitor {
            device: "DISPLAY8".into(),
            name: "Display 3".into()
        })));
        assert!(!group.add_source(GroupSource::Video(VideoTarget::Monitor {
            device: "DISPLAY8".into(),
            name: "Display 1".into()
        })));
        group.add_source(GroupSource::Audio {
            app: "game.exe".into(),
        });
        group.add_source(GroupSource::Microphone {
            id: "usb-mic-a".into(),
            name: "USB Microphone".into(),
        });
        let restored: ClipBinding =
            serde_json::from_slice(&serde_json::to_vec(&group).unwrap()).unwrap();
        assert_eq!(restored.sources.len(), 3);
        assert_eq!(restored.video_targets().len(), 1);
        let tracks = restored.selected_tracks();
        assert_eq!(tracks.seconds, 15);
        assert!(tracks.includes("game.exe", None));
        assert!(!tracks.includes("chat.exe", None));
        assert!(tracks.includes("USB Microphone", Some("usb-mic-a")));
        assert!(!tracks.includes("USB Microphone", Some("usb-mic-b")));
        let legacy: ClipBinding = serde_json::from_value(serde_json::json!({"id":"old","name":"old bind","enabled":true,"hotkey":"F8","video":null,"tracks":{"audio_apps":[],"microphones":[],"seconds":15}})).unwrap();
        assert!(!legacy.group);
        assert_eq!(legacy.selected_tracks().seconds, 15);
    }
    #[test]
    fn newly_opened_apps_get_defaults_and_keep_overrides_across_reopens_and_reload() {
        let source = |id: &str, app: &str| Source {
            id: id.into(),
            name: id.into(),
            app: app.into(),
            kind: SourceKind::Window { hwnd: 1, pid: 1 },
            width: 640,
            height: 360,
        };
        let existing = source("old", "existing.exe");
        let mut settings = Settings::default();
        settings.discover_apps(std::slice::from_ref(&existing));
        assert!(!settings.app_records("existing.exe"));
        let game = source("new-window", "game.exe");
        settings.discover_apps(&[existing, game.clone()]);
        assert!(settings.app_records("game.exe"));
        assert!(settings.audio_apps.contains(&"game.exe".into()));
        settings.audio_apps.retain(|a| a != "game.exe");
        settings.muted_audio.push("game.exe".into());
        settings.profiles.insert(
            "game.exe".into(),
            CaptureProfile {
                fps: 24,
                height: 720,
                bitrate_mbps: 6,
            },
        );
        settings.remember_app("game.exe", Some(false));
        let mut reloaded: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        reloaded.discover_apps(&[]);
        reloaded.discover_apps(&[source("different-window-and-process", "game.exe")]);
        assert!(!reloaded.app_records("GAME.EXE"));
        reloaded.armed_apps.push("game.exe".into());
        assert!(!reloaded.source_records(&game));
        assert!(!reloaded.audio_apps.contains(&"game.exe".into()));
        assert!(reloaded.muted_audio.contains(&"game.exe".into()));
        assert_eq!(reloaded.profiles["game.exe"].fps, 24);
        reloaded.auto_record_new_apps = false;
        reloaded.remember_app("game.exe", Some(true));
        reloaded.discover_apps(&[source("another", "unknown.exe")]);
        assert!(!reloaded.app_records("unknown.exe"));
        assert!(reloaded.app_records("game.exe"));
        assert!(reloaded.waits_for_apps());
    }
    #[test]
    fn specific_bind_uses_physical_monitor_identity_and_never_another_screen() {
        let monitor = |index, device: &str| Source {
            id: format!("screen-{device}"),
            name: format!("Display {index}"),
            app: format!("Display {index}"),
            kind: SourceKind::Monitor {
                index,
                device: device.into(),
            },
            width: 1920,
            height: 1080,
        };
        let target = VideoTarget::for_source(&monitor(3, "DISPLAY8")).unwrap();
        let current = vec![monitor(1, "DISPLAY8"), monitor(3, "DISPLAY2")];
        assert_eq!(
            target
                .resolve(
                    &current,
                    &["screen-DISPLAY8".into(), "screen-DISPLAY2".into()],
                    "screen-DISPLAY2"
                )
                .unwrap()
                .id,
            "screen-DISPLAY8"
        );
        assert!(
            target
                .resolve(&current, &["screen-DISPLAY2".into()], "")
                .is_none()
        );
    }
    #[test]
    fn application_bind_prefers_its_selected_window_over_the_live_preview() {
        let window = |id: &str, title: &str| Source {
            id: id.into(),
            name: title.into(),
            app: "game.exe".into(),
            kind: SourceKind::Window { hwnd: 1, pid: 1 },
            width: 1920,
            height: 1080,
        };
        let sources = vec![
            window("one", "Game window one"),
            window("two", "Game window two"),
        ];
        let target = VideoTarget::for_source(&sources[0]).unwrap();
        assert_eq!(
            target
                .resolve(&sources, &["one".into(), "two".into()], "two")
                .unwrap()
                .id,
            "one"
        );
    }
    #[test]
    fn bind_audio_selection_distinguishes_mic_ids_from_application_names() {
        let tracks = ClipTracks {
            audio_apps: vec!["game.exe".into()],
            microphones: vec!["mic-physical-a".into()],
            seconds: 15,
        };
        assert!(tracks.includes("game.exe", None));
        assert!(!tracks.includes("chat.exe", None));
        assert!(tracks.includes("Microphone", Some("mic-physical-a")));
        assert!(!tracks.includes("Microphone", Some("mic-physical-b")));
        assert!(!ClipTracks::default().includes("game.exe", None));
    }
    #[test]
    fn display_preferences_follow_sparse_device_ids_and_reordering() {
        let mut settings = Settings {
            default_app: "Display 8".into(),
            armed_apps: vec!["Display 8".into()],
            ..Default::default()
        };
        let mut source = Source {
            id: "physical-eight".into(),
            name: "third screen".into(),
            app: "Display 3".into(),
            kind: SourceKind::Monitor {
                index: 3,
                device: r"\\.\DISPLAY8".into(),
            },
            width: 1440,
            height: 900,
        };
        settings.remap_displays(&[source.clone()]);
        assert_eq!(settings.default_app, "Display 3");
        assert_eq!(settings.armed_apps, vec!["Display 3"]);
        source.app = "Display 1".into();
        settings.remap_displays(&[source.clone()]);
        assert_eq!(settings.default_app, "Display 1");
        settings.remap_displays(&[]);
        assert!(settings.default_app.starts_with("monitor:"));
        settings.remap_displays(&[source]);
        assert_eq!(settings.default_app, "Display 1");
    }
    #[test]
    fn legacy_single_video_manifests_remain_editable() {
        let data = serde_json::json!({"id":"legacy","name":"older recording","source":"monitor 1","created":"2026-12-03T15:00:00-05:00","video":"original.mp4","duration":8.0,"fps":30,"audio":[],"thumbnail":"thumbnail.jpg"});
        let clip: Clip = serde_json::from_value(data).unwrap();
        let videos = clip.video_tracks();
        assert_eq!(videos.len(), 1);
        assert_eq!(videos[0].offset, 0.);
        assert_eq!(videos[0].file, PathBuf::from("original.mp4"));
    }
    #[test]
    fn filenames_use_time_day_month_year_and_source() {
        use chrono::TimeZone;
        let time = chrono::Local
            .with_ymd_and_hms(2026, 12, 3, 15, 43, 22)
            .unwrap();
        let mut source = Source {
            id: "test".into(),
            name: "Window".into(),
            app: "valorant.exe".into(),
            kind: SourceKind::Window { hwnd: 0, pid: 1 },
            width: 1920,
            height: 1080,
        };
        assert_eq!(
            recording_name(&source, &time),
            "15-43-22-03-12-2026-valorant"
        );
        source.kind = SourceKind::Monitor {
            index: 2,
            device: String::new(),
        };
        assert_eq!(
            recording_name(&source, &time),
            "15-43-22-03-12-2026-monitor2"
        );
    }
}
