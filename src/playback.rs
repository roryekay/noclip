use crate::{
    capture, media,
    model::{AudioTrack, VideoTrack},
};
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::{
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct PreviewFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub position: f64,
    pub image: Arc<eframe::egui::ColorImage>,
}
impl PreviewFrame {
    fn new(width: u32, height: u32, bytes: Vec<u8>, position: f64) -> Self {
        let image = eframe::egui::ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            &bytes,
        );
        Self {
            width,
            height,
            rgba: Arc::new(bytes),
            position,
            image: Arc::new(image),
        }
    }
}

pub fn still(ffmpeg: &Path, video: &VideoTrack, position: f64) -> Result<PreviewFrame> {
    decode_still(ffmpeg, video, position, false)
}
fn decode_still(
    ffmpeg: &Path,
    video: &VideoTrack,
    position: f64,
    quick: bool,
) -> Result<PreviewFrame> {
    let output = media::command(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-filter_threads",
            "1",
            "-threads",
            "2",
            "-ss",
            &(video.offset + position).max(0.).to_string(),
            "-i",
        ])
        .arg(&video.file)
        .args([
            "-frames:v",
            "1",
            "-an",
            "-vf",
            if quick {
                "scale=w='min(960,iw)':h='min(540,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2"
            } else {
                "scale=w='min(1920,iw)':h='min(1080,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2"
            },
            "-f",
            "image2pipe",
            "-c:v",
            "mjpeg",
            "-threads",
            "1",
            "-q:v",
            "2",
            "pipe:1",
        ])
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "Could not decode that preview frame"
    );
    let image = image::load_from_memory(&output.stdout)?.into_rgba8();
    Ok(PreviewFrame::new(
        image.width(),
        image.height(),
        image.into_raw(),
        position,
    ))
}

pub struct StillRequest {
    pub token: u64,
    pub video: VideoTrack,
    pub position: f64,
    pub quick: bool,
}
pub struct StillResult {
    pub token: u64,
    pub frame: Result<PreviewFrame>,
    pub video: PathBuf,
}
pub struct StillDecoder {
    pub tx: Sender<Option<StillRequest>>,
    pub rx: Receiver<StillResult>,
    handle: Option<thread::JoinHandle<()>>,
}
impl StillDecoder {
    pub fn new(ffmpeg: PathBuf) -> Self {
        let (tx, requests) = unbounded::<Option<StillRequest>>();
        let (responses, rx) = unbounded();
        let handle = thread::spawn(move || {
            while let Ok(mut request) = requests.recv() {
                while let Ok(new) = requests.try_recv() {
                    request = new;
                }
                let Some(request) = request else {
                    break;
                };
                let frame = decode_still(&ffmpeg, &request.video, request.position, request.quick);
                if responses
                    .send(StillResult {
                        token: request.token,
                        frame,
                        video: request.video.file,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            tx,
            rx,
            handle: Some(handle),
        }
    }
}
impl Drop for StillDecoder {
    fn drop(&mut self) {
        let _ = self.tx.send(None);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub struct PlaybackSpec {
    pub video: VideoTrack,
    pub info: media::MediaInfo,
    pub audio: Vec<AudioTrack>,
    pub gains: Vec<f32>,
    pub audio_edits: Vec<crate::model::TrackEdit>,
    pub position: f64,
    pub end: f64,
    pub muted: bool,
}

pub struct Playback {
    child: Arc<Mutex<Child>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    pub latest: Arc<Mutex<Option<PreviewFrame>>>,
    pub finished: Arc<AtomicBool>,
    pub error: Arc<Mutex<Option<String>>>,
    _audio: Option<AudioPlayback>,
}
impl Playback {
    pub fn stop_background(self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(audio) = &self._audio {
            audio.stop.store(true, Ordering::Relaxed);
        }
        thread::spawn(move || drop(self));
    }
    pub fn rendered_audio_frames(&self) -> u64 {
        self._audio
            .as_ref()
            .map_or(0, |audio| audio.rendered.load(Ordering::Relaxed))
    }
    pub fn start(ffmpeg: &Path, spec: PlaybackSpec) -> Result<Self> {
        anyhow::ensure!(
            spec.info.width > 0 && spec.info.height > 0,
            "Video metadata is still loading"
        );
        let (width, height) = capture::preview_size(spec.info.width, spec.info.height);
        let fps = spec.info.fps.clamp(1., 60.);
        let (video_output, mut output) = media::video_pipe(false)?;
        let child = media::command(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-filter_threads",
                "1",
                "-threads",
                "2",
                "-ss",
                &(spec.video.offset + spec.position).to_string(),
                "-i",
            ])
            .arg(&spec.video.file)
            .args([
                "-t",
                &(spec.end - spec.position).to_string(),
                "-an",
                "-vf",
                &format!("scale={width}:{height}:flags=fast_bilinear,fps={fps}"),
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-threads",
                "1",
                "pipe:1",
            ])
            .stdout(video_output)
            .stderr(Stdio::null())
            .spawn()
            .context("Could not start inline video preview")?;
        let child = Arc::new(Mutex::new(child));
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let latest = Arc::new(Mutex::new(None));
        let frames = latest.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let done = finished.clone();
        let error = Arc::new(Mutex::new(None));
        let errors = error.clone();
        let start = spec.position;
        let audio = if spec.muted {
            None
        } else {
            AudioPlayback::start(
                ffmpeg,
                &spec.audio,
                &spec.gains,
                &spec.audio_edits,
                spec.position,
                spec.end,
                error.clone(),
            )
            .ok()
        };
        let handle = thread::spawn(move || {
            let mut count = 0u64;
            let clock = Instant::now();
            while !stopped.load(Ordering::Relaxed) {
                let mut bytes = vec![0u8; width as usize * height as usize * 4];
                match output.read_exact(&mut bytes) {
                    Ok(()) => {
                        let deadline = clock + Duration::from_secs_f64(count as f64 / fps);
                        if let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                            thread::sleep(remaining);
                        }
                        *frames.lock().unwrap() = Some(PreviewFrame::new(
                            width,
                            height,
                            bytes,
                            start + count as f64 / fps,
                        ));
                        count += 1;
                    }
                    Err(e) => {
                        if e.kind() != ErrorKind::UnexpectedEof && !stopped.load(Ordering::Relaxed)
                        {
                            *errors.lock().unwrap() = Some(e.to_string());
                        }
                        break;
                    }
                }
            }
            if !stopped.load(Ordering::Relaxed) {
                let end = clock + Duration::from_secs_f64(count as f64 / fps);
                if let Some(remaining) = end.checked_duration_since(Instant::now()) {
                    thread::sleep(remaining);
                }
            }
            done.store(true, Ordering::Relaxed);
        });
        Ok(Self {
            child,
            stop,
            handle: Some(handle),
            latest,
            finished,
            error,
            _audio: audio,
        })
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self._audio.take();
        let _ = self.child.lock().unwrap().kill();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = self.child.lock().unwrap().wait();
    }
}

struct AudioPlayback {
    child: Arc<Mutex<Child>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    rendered: Arc<AtomicU64>,
}
impl AudioPlayback {
    fn start(
        ffmpeg: &Path,
        tracks: &[AudioTrack],
        gains: &[f32],
        edits: &[crate::model::TrackEdit],
        start: f64,
        end: f64,
        error: Arc<Mutex<Option<String>>>,
    ) -> Result<Self> {
        let selected: Vec<_> = tracks
            .iter()
            .enumerate()
            .filter(|(i, _)| gains.get(*i).copied().unwrap_or(1.) > 0.)
            .collect();
        anyhow::ensure!(!selected.is_empty(), "All audio tracks are muted");
        let mut cmd = media::command(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        for (_, track) in &selected {
            cmd.args([
                "-probesize",
                "32",
                "-analyzeduration",
                "0",
                "-ss",
                &start.to_string(),
                "-i",
            ])
            .arg(&track.file);
        }
        let mut graph = String::new();
        for (i, (original, _)) in selected.iter().enumerate() {
            graph.push_str(&format!(
                "[{i}:a]{}volume={}[a{i}];",
                edits.get(*original).map_or(String::new(), |edit| format!(
                    "{},",
                    crate::edit_render::audio_gate(edit, start)
                )),
                gains.get(*original).copied().unwrap_or(1.)
            ));
        }
        for i in 0..selected.len() {
            graph.push_str(&format!("[a{i}]"));
        }
        graph.push_str(&format!(
            "amix=inputs={}:normalize=0,alimiter=limit=0.95:latency=1[mix]",
            selected.len()
        ));
        let mut child = cmd
            .args([
                "-filter_complex",
                &graph,
                "-map",
                "[mix]",
                "-t",
                &(end - start).to_string(),
                "-f",
                "f32le",
                "-ac",
                "2",
                "-ar",
                "48000",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut output = child.stdout.take().unwrap();
        let child = Arc::new(Mutex::new(child));
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let total_frames = ((end - start) * 48000.).ceil() as u64;
        let rendered = Arc::new(AtomicU64::new(0));
        let written_count = rendered.clone();
        let handle = thread::spawn(move || {
            let result = (|| -> Result<()> {
                wasapi::initialize_mta().ok()?;
                let result = (|| -> Result<()> {
                    let enumerator = wasapi::DeviceEnumerator::new()?;
                    let device = enumerator.get_default_device(wasapi::Direction::Render)?;
                    let mut client = device.get_iaudioclient()?;
                    let format =
                        wasapi::WaveFormat::new(32, 32, wasapi::SampleType::Float, 48000, 2, None);
                    client.initialize_client(
                        &format,
                        wasapi::Direction::Render,
                        wasapi::StreamMode::EventsShared {
                            autoconvert: true,
                            buffer_duration_hns: 200_000,
                        },
                        None,
                    )?;
                    let event = client.set_get_eventhandle()?;
                    let render = client.get_audiorenderclient()?;
                    let mut written = 0u64;
                    let mut started = false;
                    while written < total_frames && !stopped.load(Ordering::Relaxed) {
                        let available = (client.get_available_space_in_frames()? as u64)
                            .min(total_frames - written);
                        if available == 0 {
                            let _ = event.wait_for_event(50);
                            continue;
                        }
                        let mut data = vec![0u8; available as usize * 8];
                        let mut read = 0;
                        while read < data.len() {
                            match output.read(&mut data[read..]) {
                                Ok(0) => break,
                                Ok(n) => read += n,
                                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                                Err(e) => return Err(e.into()),
                            }
                        }
                        render.write_to_device(&data, None)?;
                        written += available;
                        written_count.fetch_add(available, Ordering::Relaxed);
                        if !started {
                            client.start_stream()?;
                            started = true;
                        }
                        let _ = event.wait_for_event(50);
                    }
                    let _ = client.stop_stream();
                    Ok(())
                })();
                unsafe {
                    wasapi::deinitialize();
                }
                result
            })();
            if let Err(e) = result
                && !stopped.load(Ordering::Relaxed)
            {
                *error.lock().unwrap() = Some(format!("Audio preview: {e:#}"));
            }
        });
        Ok(Self {
            child,
            stop,
            handle: Some(handle),
            rendered,
        })
    }
}
impl Drop for AudioPlayback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.child.lock().unwrap().kill();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let _ = self.child.lock().unwrap().wait();
    }
}

pub fn waveform(path: &Path, bins: usize) -> Result<Vec<f32>> {
    let reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let total = reader.duration() as usize * spec.channels as usize;
    let mut peaks = vec![0_f32; bins];
    if total == 0 || bins == 0 {
        return Ok(peaks);
    }
    let mut add = |i: usize, sample: f32| {
        let bin = (i * bins / total).min(bins - 1);
        if sample.is_finite() {
            peaks[bin] = peaks[bin].max(sample.abs().min(1.));
        }
    };
    if spec.sample_format == hound::SampleFormat::Float {
        for (i, sample) in reader.into_samples::<f32>().enumerate() {
            add(i, sample?);
        }
    } else {
        let max = 2f32.powi(spec.bits_per_sample as i32 - 1);
        for (i, sample) in reader.into_samples::<i32>().enumerate() {
            add(i, sample? as f32 / max);
        }
    }
    Ok(peaks)
}
