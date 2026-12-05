use crate::{
    media,
    model::{Settings, Source, SourceKind},
};
use anyhow::{Context, Result};
use std::os::windows::io::{AsHandle, AsRawHandle, OwnedHandle};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows_capture::{
    capture::{Context as CaptureContext, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings as CaptureSettings,
    },
    window::Window,
};
type EncoderProcess = Arc<Mutex<Option<Arc<OwnedHandle>>>>;

fn terminate_encoder(process: &EncoderProcess) -> bool {
    let process = process.lock().unwrap().clone();
    process.is_some_and(|handle| unsafe {
        windows::Win32::System::Threading::TerminateProcess(
            windows::Win32::Foundation::HANDLE(handle.as_raw_handle()),
            1,
        )
        .is_ok()
    })
}
struct ClearEncoder(EncoderProcess);
impl Drop for ClearEncoder {
    fn drop(&mut self) {
        self.0.lock().unwrap().take();
    }
}

pub const SEGMENT_SECONDS: f64 = 2.;

#[derive(Clone, Debug)]
pub struct VideoSegment {
    pub sequence: u64,
    pub path: PathBuf,
    pub start: f64,
    pub end: f64,
}

fn prepare_borderless() -> Result<()> {
    use std::sync::OnceLock;
    use windows::{
        Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind},
        Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus,
        Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    };
    static ACCESS: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    ACCESS.get_or_init(|| (|| -> Result<()> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)?; }
        let result = (|| -> Result<()> {
            let access = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)?.get()?;
            anyhow::ensure!(access == AppCapabilityAccessStatus::Allowed, "Windows did not allow borderless capture. Allow capture without a border in Windows permissions and restart Noclip.");
            Ok(())
        })();
        unsafe { RoUninitialize(); }
        result
    })().map_err(|e| format!("{e:#}"))).clone().map_err(anyhow::Error::msg)
}

#[derive(Clone)]
pub struct Ring {
    pub dir: PathBuf,
    pub extension: String,
    pub epoch: Arc<Mutex<Option<Instant>>>,
    pub io: Arc<Mutex<()>>,
    pub retain: u32,
    pub frames: FrameFeed,
    pub encoder_pid: Arc<AtomicU32>,
    pub frames_written: Arc<AtomicU64>,
    pub gpu_upload: Arc<AtomicBool>,
    pub flash_pending: Arc<AtomicBool>,
    encoder_process: EncoderProcess,
}

impl Ring {
    pub fn new(dir: PathBuf, extension: &str, retain: u32) -> Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            extension: extension.into(),
            epoch: Arc::new(Mutex::new(None)),
            io: Arc::new(Mutex::new(())),
            retain,
            frames: Arc::new(Mutex::new(None)),
            encoder_pid: Arc::new(AtomicU32::new(0)),
            frames_written: Arc::new(AtomicU64::new(0)),
            gpu_upload: Arc::new(AtomicBool::new(false)),
            flash_pending: Arc::new(AtomicBool::new(true)),
            encoder_process: Arc::new(Mutex::new(None)),
        })
    }
    pub fn files(&self) -> Vec<(u64, PathBuf)> {
        let mut files: Vec<_> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let p = entry.path();
                if p.extension()?.to_str()? != self.extension {
                    return None;
                }
                let seq = p
                    .file_stem()?
                    .to_str()?
                    .strip_prefix("seg-")?
                    .parse::<u64>()
                    .ok()?;
                Some((seq, p))
            })
            .collect();
        files.sort_by_key(|f| f.0);
        files
    }
    pub fn video_segments(&self) -> Vec<VideoSegment> {
        let Ok(list) = fs::read_to_string(self.dir.join("segments.csv")) else {
            return vec![];
        };
        list.lines()
            .filter_map(|line| {
                let mut fields = line.rsplitn(3, ',');
                let end: f64 = fields.next()?.parse().ok()?;
                let start: f64 = fields.next()?.parse().ok()?;
                let name = Path::new(fields.next()?.trim_matches('"'))
                    .file_name()?
                    .to_str()?;
                let sequence = name
                    .strip_prefix("seg-")?
                    .strip_suffix(".ts")?
                    .parse()
                    .ok()?;
                let path = self.dir.join(name);
                (start.is_finite()
                    && end.is_finite()
                    && start >= 0.
                    && end > start
                    && path.is_file())
                .then_some(VideoSegment {
                    sequence,
                    path,
                    start,
                    end,
                })
            })
            .collect()
    }
    pub fn terminate_encoder(&self) -> bool {
        terminate_encoder(&self.encoder_process)
    }
    pub fn encoder_started(&self) -> bool {
        self.encoder_process.lock().unwrap().is_some()
    }
    pub fn prune(&self) {
        let _lock = self.io.lock().unwrap();
        let files = self.files();
        let keep = (self.retain as f64 / SEGMENT_SECONDS).ceil() as usize + 3;
        for (_, p) in files.iter().take(files.len().saturating_sub(keep)) {
            let _ = fs::remove_file(p);
        }
    }
}

pub fn enumerate() -> Result<Vec<Source>> {
    let mut sources = vec![];
    for (ordinal, m) in Monitor::enumerate()
        .map_err(|e| anyhow::anyhow!(e.to_string()))?
        .into_iter()
        .enumerate()
    {
        // The library's index() is the sparse Windows DISPLAY number; from_index()
        // instead expects an enumeration ordinal. Capture by device identity.
        let index = ordinal + 1;
        let device = m.device_name()?;
        sources.push(Source {
            id: format!("monitor-{device}"),
            name: format!("DISPLAY {index} · {}", m.name().unwrap_or_default()),
            app: format!("Display {index}"),
            kind: SourceKind::Monitor { index, device },
            width: m.width()?,
            height: m.height()?,
        });
    }
    for w in Window::enumerate().map_err(|e| anyhow::anyhow!(e.to_string()))? {
        let title = w.title().unwrap_or_default();
        let pid = w.process_id().unwrap_or(0);
        if title.is_empty() || pid == std::process::id() {
            continue;
        }
        let width = w.width().unwrap_or(0);
        let height = w.height().unwrap_or(0);
        if width < 64 || height < 64 {
            continue;
        }
        let hwnd = w.as_raw_hwnd() as isize;
        sources.push(Source {
            id: format!("window-{hwnd}"),
            name: title,
            app: w.process_name().unwrap_or_else(|_| format!("PID {pid}")),
            kind: SourceKind::Window { hwnd, pid },
            width: width as u32,
            height: height as u32,
        });
    }
    for (pid, app) in crate::audio::enumerate_apps() {
        if !sources.iter().any(|s| s.app == app) {
            sources.push(Source {
                id: format!("audio-{pid}"),
                name: app.clone(),
                app,
                kind: SourceKind::Audio { pid },
                width: 0,
                height: 0,
            });
        }
    }
    Ok(sources)
}

pub fn resolve_monitor(index: usize, device: &str) -> Result<Monitor> {
    let monitors = Monitor::enumerate().map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let position = monitor_position(
        &monitors
            .iter()
            .map(|m| m.device_name().unwrap_or_default())
            .collect::<Vec<_>>(),
        index,
        device,
    )
    .context("This display is disconnected. Refresh the source list and select it again.")?;
    Ok(monitors[position])
}

fn monitor_position(devices: &[String], index: usize, device: &str) -> Option<usize> {
    if device.is_empty() {
        index.checked_sub(1).filter(|i| *i < devices.len())
    } else {
        devices
            .iter()
            .position(|name| name.eq_ignore_ascii_case(device))
    }
}

#[derive(Clone)]
pub struct Pixels {
    pub bytes: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Bgra,
    Nv12,
}
impl Pixels {
    pub fn byte_len(&self) -> usize {
        self.width as usize
            * self.height as usize
            * if self.format == PixelFormat::Bgra {
                4
            } else {
                3
            }
            / if self.format == PixelFormat::Bgra {
                1
            } else {
                2
            }
    }
}
pub type FrameFeed = Arc<Mutex<Option<Pixels>>>;

pub fn preview_size(width: u32, height: u32) -> (u32, u32) {
    let scale = (1920.0 / width.max(1) as f64)
        .min(1080.0 / height.max(1) as f64)
        .min(1.0);
    (
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
    )
}

/// Scale and convert in a single bounded allocation for the UI texture.
#[cfg(test)]
pub fn preview_image(frame: &Pixels) -> eframe::egui::ColorImage {
    let mut image = eframe::egui::ColorImage::new([0, 0], eframe::egui::Color32::TRANSPARENT);
    fill_preview_image(frame, &mut image);
    image
}

pub fn fill_preview_image(frame: &Pixels, image: &mut eframe::egui::ColorImage) {
    let (width, height) = preview_size(frame.width, frame.height);
    image.size = [width as usize, height as usize];
    image.pixels.resize(
        width as usize * height as usize,
        eframe::egui::Color32::TRANSPARENT,
    );
    if frame.format == PixelFormat::Nv12 && width == frame.width && height == frame.height {
        let split = width as usize * height as usize;
        let source = yuvutils_rs::YuvBiPlanarImage {
            y_plane: &frame.bytes[..split],
            y_stride: width,
            uv_plane: &frame.bytes[split..],
            uv_stride: width,
            width,
            height,
        };
        if yuvutils_rs::yuv_nv12_to_rgba(
            &source,
            bytemuck::cast_slice_mut(&mut image.pixels),
            width * 4,
            yuvutils_rs::YuvRange::Limited,
            yuvutils_rs::YuvStandardMatrix::Bt709,
            yuvutils_rs::YuvConversionMode::Balanced,
        )
        .is_ok()
        {
            return;
        }
    }
    let (_, _, rgba) = preview_rgba(frame);
    image.pixels.copy_from_slice(bytemuck::cast_slice(&rgba));
}
pub fn preview_rgba(frame: &Pixels) -> (u32, u32, Vec<u8>) {
    let (width, height) = preview_size(frame.width, frame.height);
    let mut result = vec![0; width as usize * height as usize * 4];
    if frame.format == PixelFormat::Nv12 {
        let columns: Vec<_> = (0..width)
            .map(|x| (x as u64 * frame.width as u64 / width as u64) as usize)
            .collect();
        for y in 0..height {
            let sy = (y as u64 * frame.height as u64 / height as u64) as usize;
            for (x, &sx) in columns.iter().enumerate() {
                let uv = frame.width as usize * frame.height as usize
                    + (sy / 2) * frame.width as usize
                    + (sx / 2) * 2;
                let c = (frame.bytes[sy * frame.width as usize + sx] as i32 - 16).max(0);
                let d = frame.bytes[uv] as i32 - 128;
                let e = frame.bytes[uv + 1] as i32 - 128;
                let out = (y as usize * width as usize + x) * 4;
                result[out..out + 4].copy_from_slice(&[
                    ((298 * c + 459 * e + 128) >> 8).clamp(0, 255) as u8,
                    ((298 * c - 55 * d - 136 * e + 128) >> 8).clamp(0, 255) as u8,
                    ((298 * c + 541 * d + 128) >> 8).clamp(0, 255) as u8,
                    255,
                ]);
            }
        }
        return (width, height, result);
    }
    let columns: Vec<_> = (0..width)
        .map(|x| (x as u64 * frame.width as u64 / width as u64) as usize * 4)
        .collect();
    for y in 0..height {
        let source_row =
            (y as u64 * frame.height as u64 / height as u64) as usize * frame.width as usize * 4;
        let output_row = y as usize * width as usize * 4;
        for (x, &column) in columns.iter().enumerate() {
            let source = source_row + column;
            let output = output_row + x * 4;
            result[output..output + 4].copy_from_slice(&[
                frame.bytes[source + 2],
                frame.bytes[source + 1],
                frame.bytes[source],
                255,
            ]);
        }
    }
    (width, height, result)
}
#[derive(Clone)]
struct Flags {
    latest: Arc<Mutex<Option<Pixels>>>,
    stop: Arc<AtomicBool>,
    fps: Arc<AtomicU32>,
    target_height: u32,
    report: Arc<dyn Fn(String) + Send + Sync>,
}
struct Handler {
    flags: Flags,
    gpu: Option<crate::gpu_capture::GpuCapture>,
    next_frame: Option<Instant>,
}

type HandlerError = Box<dyn std::error::Error + Send + Sync>;
struct CaptureGuard(Option<windows_capture::capture::CaptureControl<Handler, HandlerError>>);
impl Drop for CaptureGuard {
    fn drop(&mut self) {
        if let Some(control) = self.0.take() {
            let _ = control.stop();
        }
    }
}
impl GraphicsCaptureApiHandler for Handler {
    type Flags = Flags;
    type Error = Box<dyn std::error::Error + Send + Sync>;
    fn new(ctx: CaptureContext<Flags>) -> std::result::Result<Self, Self::Error> {
        Ok(Self {
            flags: ctx.flags,
            gpu: None,
            next_frame: None,
        })
    }
    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        control: InternalCaptureControl,
    ) -> std::result::Result<(), Self::Error> {
        if self.flags.stop.load(Ordering::Relaxed) {
            control.stop();
            return Ok(());
        }
        let now = Instant::now();
        let interval =
            Duration::from_secs_f64(1. / self.flags.fps.load(Ordering::Relaxed).max(1) as f64);
        if self.next_frame.is_some_and(|due| now < due) {
            return Ok(());
        }
        self.next_frame = Some(
            self.next_frame
                .filter(|due| now.duration_since(*due) < interval)
                .map_or(now + interval, |due| due + interval),
        );
        let submitted = (|| -> Result<()> {
            if self.gpu.is_none() {
                self.gpu = Some(crate::gpu_capture::GpuCapture::new(
                    frame,
                    self.flags.target_height,
                    self.flags.latest.clone(),
                    self.flags.stop.clone(),
                    self.flags.report.clone(),
                )?);
            }
            self.gpu.as_mut().unwrap().submit(frame)
        })();
        if let Err(error) = submitted {
            (self.flags.report)(format!("GPU capture: {error:#}"));
            self.flags.stop.store(true, Ordering::Relaxed);
            control.stop();
        }
        Ok(())
    }
    fn on_closed(&mut self) -> std::result::Result<(), Self::Error> {
        self.flags.stop.store(true, Ordering::Relaxed);
        Ok(())
    }
}

pub struct VideoWorker {
    pub stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    encoder_process: EncoderProcess,
}

/// A bounded 1080p preview with a live 60/15 FPS limit. It never starts an encoder or writes files.
pub struct PreviewWorker {
    fps: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Pixels>>>,
    error: Arc<Mutex<Option<String>>>,
    handle: Option<thread::JoinHandle<()>>,
}
impl PreviewWorker {
    pub fn set_fps(&self, fps: u32) {
        self.fps.store(fps.clamp(1, 60), Ordering::Relaxed);
    }
    pub fn stop_background(self) {
        self.stop.store(true, Ordering::Relaxed);
        thread::spawn(move || drop(self));
    }
    pub fn start(source: Source, cursor: bool) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let latest = Arc::new(Mutex::new(None));
        let error = Arc::new(Mutex::new(None));
        let fps = Arc::new(AtomicU32::new(60));
        let gpu_errors = error.clone();
        let flags = Flags {
            latest: latest.clone(),
            stop: stop.clone(),
            fps: fps.clone(),
            target_height: 1080,
            report: Arc::new(move |message| {
                *gpu_errors.lock().unwrap() = Some(message);
            }),
        };
        let stopped = stop.clone();
        let errors = error.clone();
        let handle = thread::spawn(move || {
            fn settings<T: TryInto<windows_capture::settings::GraphicsCaptureItemType>>(
                item: T,
                flags: Flags,
                cursor: bool,
            ) -> CaptureSettings<Flags, T> {
                CaptureSettings::new(
                    item,
                    if cursor {
                        CursorCaptureSettings::WithCursor
                    } else {
                        CursorCaptureSettings::WithoutCursor
                    },
                    DrawBorderSettings::WithoutBorder,
                    SecondaryWindowSettings::Default,
                    MinimumUpdateIntervalSettings::Default,
                    DirtyRegionSettings::Default,
                    ColorFormat::Bgra8,
                    flags,
                )
            }
            let result = (|| -> Result<()> {
                prepare_borderless()?;
                let control = match source.kind {
                    SourceKind::Window { hwnd, .. } => Handler::start_free_threaded(settings(
                        Window::from_raw_hwnd(hwnd as *mut std::ffi::c_void),
                        flags,
                        cursor,
                    )),
                    SourceKind::Monitor { index, ref device } => Handler::start_free_threaded(
                        settings(resolve_monitor(index, device)?, flags, cursor),
                    ),
                    SourceKind::Audio { .. } => {
                        anyhow::bail!("Choose a window or display to preview")
                    }
                }
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                let control = CaptureGuard(Some(control));
                while !stopped.load(Ordering::Relaxed) && !control.0.as_ref().unwrap().is_finished()
                {
                    thread::sleep(Duration::from_millis(50));
                }
                Ok(())
            })();
            if let Err(e) = result {
                *errors.lock().unwrap() = Some(e.to_string());
            }
        });
        Self {
            fps,
            stop,
            latest,
            error,
            handle: Some(handle),
        }
    }
    pub fn frame(&self) -> Option<Pixels> {
        self.latest.lock().unwrap().as_ref().cloned()
    }
    pub fn take_error(&self) -> Option<String> {
        self.error.lock().unwrap().take()
    }
}
impl Drop for PreviewWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
impl Drop for VideoWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let began = Instant::now();
            while !handle.is_finished() && began.elapsed() < Duration::from_secs(2) {
                thread::sleep(Duration::from_millis(10));
            }
            if !handle.is_finished() {
                terminate_encoder(&self.encoder_process);
            }
            while !handle.is_finished() && began.elapsed() < Duration::from_secs(4) {
                thread::sleep(Duration::from_millis(10));
            }
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                crate::diagnostics::record(
                    "capture",
                    "Capture cleanup delayed after encoder termination; shutdown continues in background.",
                );
            }
        }
    }
}
impl VideoWorker {
    pub fn is_finished(&self) -> bool {
        self.handle.as_ref().is_none_or(|h| h.is_finished())
    }
    pub fn is_running(&self) -> bool {
        !self.stop.load(Ordering::Relaxed) && !self.is_finished()
    }
}

pub fn start(
    source: Source,
    settings: Settings,
    ffmpeg: PathBuf,
    encoder: String,
    ring: Ring,
    report: Arc<dyn Fn(String) + Send + Sync>,
) -> VideoWorker {
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let encoder_process = ring.encoder_process.clone();
    let handle = thread::spawn(move || {
        let result = record(
            &source,
            &settings,
            &ffmpeg,
            &encoder,
            &ring,
            stopped,
            report.clone(),
        );
        if let Err(e) = result {
            report(format!("{}: {e:#}", source.name));
        }
    });
    VideoWorker {
        stop,
        handle: Some(handle),
        encoder_process,
    }
}

fn record(
    source: &Source,
    settings: &Settings,
    ffmpeg: &Path,
    encoder: &str,
    ring: &Ring,
    stop: Arc<AtomicBool>,
    _report: Arc<dyn Fn(String) + Send + Sync>,
) -> Result<()> {
    let latest = ring.frames.clone();
    let flags = Flags {
        latest: latest.clone(),
        stop: stop.clone(),
        fps: Arc::new(AtomicU32::new(settings.fps)),
        target_height: settings.height,
        report: _report.clone(),
    };
    prepare_borderless()?;
    fn capture_settings<T: TryInto<windows_capture::settings::GraphicsCaptureItemType>>(
        item: T,
        flags: Flags,
        s: &Settings,
    ) -> CaptureSettings<Flags, T> {
        CaptureSettings::new(
            item,
            if s.cursor {
                CursorCaptureSettings::WithCursor
            } else {
                CursorCaptureSettings::WithoutCursor
            },
            DrawBorderSettings::WithoutBorder,
            SecondaryWindowSettings::Default,
            MinimumUpdateIntervalSettings::Default,
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            flags,
        )
    }
    let control = match source.kind {
        SourceKind::Window { hwnd, .. } => {
            let window = Window::from_raw_hwnd(hwnd as *mut std::ffi::c_void);
            Handler::start_free_threaded(capture_settings(window, flags, settings))
        }
        SourceKind::Monitor { index, ref device } => Handler::start_free_threaded(
            capture_settings(resolve_monitor(index, device)?, flags, settings),
        ),
        SourceKind::Audio { .. } => anyhow::bail!("Audio-only apps cannot be video sources"),
    }
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let control = CaptureGuard(Some(control));
    let waiting = Instant::now();
    let (width, height, format) = loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if let Some(frame) = latest.lock().unwrap().as_ref() {
            break (frame.width, frame.height, frame.format);
        }
        anyhow::ensure!(
            waiting.elapsed() < Duration::from_secs(15),
            "No frames received. Restore the window and try again."
        );
        thread::sleep(Duration::from_millis(20));
    };
    let log = fs::File::create(ring.dir.join("encoder.log"))?;
    let scale = format!(
        "scale=-2:'trunc(min({},ih)/2)*2':flags=fast_bilinear,format=yuv420p",
        settings.height
    );
    let mut cmd = media::command(ffmpeg);
    let compatible_upload = std::env::args().any(|a| a == "--performance-test")
        && std::env::args().any(|a| a == "--software-upload");
    let gpu_upload = format == PixelFormat::Nv12
        && matches!(encoder, "h264_amf" | "h264_nvenc")
        && !compatible_upload
        && media::gpu_upload_supported(ffmpeg, encoder, width, height);
    ring.gpu_upload.store(gpu_upload, Ordering::Relaxed);
    if gpu_upload {
        cmd.args([
            "-init_hw_device",
            "d3d11va=noclip",
            "-filter_hw_device",
            "noclip",
        ]);
    }
    cmd.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "warning",
        "-filter_threads",
        "1",
        "-probesize",
        "32",
        "-analyzeduration",
        "0",
        "-use_wallclock_as_timestamps",
        "1",
        "-f",
        "rawvideo",
        "-pixel_format",
        if format == PixelFormat::Nv12 {
            "nv12"
        } else {
            "bgra"
        },
        "-video_size",
        &format!("{width}x{height}"),
        "-framerate",
        &settings.fps.to_string(),
        "-i",
        "pipe:0",
        "-an",
    ]);
    if format == PixelFormat::Bgra {
        cmd.args(["-vf", &scale]);
    } else {
        if gpu_upload {
            cmd.args(["-vf", "hwupload"]);
        }
        cmd.args([
            "-color_range",
            "tv",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
        ]);
    }
    cmd.args([
        "-fps_mode",
        "vfr",
        "-c:v",
        encoder,
        "-b:v",
        &format!("{}M", settings.bitrate_mbps),
        "-g",
        &(settings.fps * 2).to_string(),
    ]);
    if encoder == "libx264" {
        cmd.args(["-preset", "ultrafast", "-sc_threshold", "0"]);
    }
    if encoder == "h264_amf" {
        cmd.args(["-quality", "speed", "-rc", "cbr"]);
    }
    if encoder == "h264_nvenc" {
        cmd.args(["-preset", "p2", "-rc", "cbr"]);
    }
    let (video_input, mut input) = media::video_pipe(true)?;
    cmd.args([
        "-force_key_frames",
        "expr:gte(t,n_forced*2)",
        "-f",
        "segment",
        "-segment_time",
        "2",
        "-reset_timestamps",
        "1",
        "-segment_format",
        "mpegts",
    ])
    .args([
        "-segment_list_type",
        "csv",
        "-segment_list_size",
        &((ring.retain / 2) + 10).to_string(),
        "-segment_list",
    ])
    .arg(ring.dir.join("segments.csv"))
    .arg(ring.dir.join("seg-%08d.ts"))
    .stdin(video_input)
    .stdout(Stdio::null())
    .stderr(Stdio::from(log));
    let mut child = cmd.spawn().context("Could not start recording encoder")?;
    drop(cmd);
    *ring.encoder_process.lock().unwrap() = Some(Arc::new(child.as_handle().try_clone_to_owned()?));
    let _clear_encoder = ClearEncoder(ring.encoder_process.clone());
    ring.encoder_pid.store(child.id(), Ordering::Relaxed);
    let epoch = Instant::now();
    *ring.epoch.lock().unwrap() = Some(epoch);
    // Recovery replaces the encoder/ring, but shares this source's one-shot
    // indicator until the user disables and enables recording again.
    if ring.flash_pending.swap(false, Ordering::Relaxed) {
        crate::flash::start(source.clone(), stop.clone());
    }
    let mut written = 0_u64;
    let interval = Duration::from_secs_f64(1. / settings.fps as f64);
    let mut next_frame = Instant::now();
    let outcome = (|| -> Result<()> {
        while !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if next_frame > now {
                thread::sleep(next_frame - now);
            }
            // Cloning an Arc keeps the queue bounded to the newest frame.
            let pixels = latest
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| (p.bytes.clone(), p.width, p.height, p.format));
            if let Some((bytes, w, h, pixel_format)) = pixels {
                anyhow::ensure!(
                    pixel_format == format,
                    "The capture pixel format changed. Restart recording."
                );
                if w == width && h == height {
                    input.write_all(&bytes)?;
                } else {
                    let img = image::RgbaImage::from_raw(w, h, bytes.as_ref().clone())
                        .context("Invalid frame dimensions")?;
                    let resized = image::imageops::resize(
                        &img,
                        width,
                        height,
                        image::imageops::FilterType::Triangle,
                    );
                    input.write_all(resized.as_raw())?;
                }
            }
            written += 1;
            if written == settings.fps as u64 * 3
                && std::env::args().any(|a| a == "--replay-duration-test")
            {
                thread::sleep(Duration::from_secs(3));
            }
            // Do not replay a backlog of duplicate frames after GPU/encoder
            // contention. Packet timestamps keep real elapsed time, including
            // temporary frame-rate drops, without destroying the replay buffer.
            next_frame = (next_frame + interval).max(Instant::now());
            ring.frames_written.store(written, Ordering::Relaxed);
            if written.is_multiple_of(settings.fps as u64) {
                ring.prune();
                if let Some(status) = child.try_wait()? {
                    anyhow::bail!(
                        "Encoder stopped ({status}). See {}",
                        ring.dir.join("encoder.log").display()
                    );
                }
            }
        }
        Ok(())
    })();
    drop(control);
    drop(input);
    let end = Instant::now();
    while child.try_wait()?.is_none() {
        if end.elapsed() > Duration::from_secs(8) {
            let _ = child.kill();
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = child.wait();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopping_capture_unblocks_a_stalled_encoder_pipe() {
        let mut child = media::command("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 60",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let process = Arc::new(Mutex::new(Some(Arc::new(
            child.as_handle().try_clone_to_owned().unwrap(),
        ))));
        let mut input = child.stdin.take().unwrap();
        let worker = thread::spawn(move || {
            let _ = input.write_all(&vec![0; 16 * 1024 * 1024]);
            drop(input);
            let _ = child.wait();
        });
        let capture = VideoWorker {
            stop: Arc::new(AtomicBool::new(false)),
            handle: Some(worker),
            encoder_process: process,
        };
        thread::sleep(Duration::from_millis(100));
        let began = Instant::now();
        drop(capture);
        assert!(
            began.elapsed() < Duration::from_secs(4),
            "Stopping capture blocked behind encoder stdin"
        );
    }
    #[test]
    fn nv12_preview_uses_studio_range_bt709() {
        for (y, u, v, expected) in [
            (16, 128, 128, [0, 0, 0]),
            (235, 128, 128, [255, 255, 255]),
            (63, 102, 240, [255, 0, 0]),
            (173, 42, 26, [0, 255, 0]),
            (32, 240, 118, [0, 0, 255]),
        ] {
            let frame = Pixels {
                bytes: Arc::new(vec![y, y, y, y, u, v]),
                width: 2,
                height: 2,
                format: PixelFormat::Nv12,
            };
            let (_, _, rgba) = preview_rgba(&frame);
            let image = preview_image(&frame);
            for (actual, expected) in image.pixels[0].to_array()[..3].iter().zip(expected) {
                assert!((*actual as i32 - expected).abs() <= 2);
            }
            for (actual, expected) in rgba[..3].iter().zip(expected) {
                assert!((*actual as i32 - expected).abs() <= 2);
            }
            assert_eq!(rgba[3], 255);
        }
    }
    #[test]
    fn sparse_display_numbers_resolve_by_identity_even_after_reordering() {
        let devices = vec![
            r"\\.\DISPLAY1".into(),
            r"\\.\DISPLAY2".into(),
            r"\\.\DISPLAY8".into(),
        ];
        assert_eq!(monitor_position(&devices, 3, r"\\.\DISPLAY8"), Some(2));
        let reordered = vec![devices[2].clone(), devices[0].clone(), devices[1].clone()];
        assert_eq!(monitor_position(&reordered, 3, r"\\.\DISPLAY8"), Some(0));
        assert_eq!(monitor_position(&devices, 3, r"\\.\DISPLAY9"), None);
        assert_eq!(monitor_position(&devices, 3, ""), Some(2));
    }
    #[test]
    fn preview_is_1080p_with_correct_colors_and_no_upscaling() {
        assert_eq!(preview_size(3840, 2160), (1920, 1080));
        assert_eq!(preview_size(2160, 3840), (608, 1080));
        assert_eq!(preview_size(640, 360), (640, 360));
        let frame = Pixels {
            format: PixelFormat::Bgra,
            bytes: Arc::new(vec![1, 2, 3, 0, 4, 5, 6, 0]),
            width: 2,
            height: 1,
        };
        assert_eq!(
            preview_rgba(&frame),
            (2, 1, vec![3, 2, 1, 255, 6, 5, 4, 255])
        );
    }
}
