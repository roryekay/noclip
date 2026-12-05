use crate::model::{AudioTrack, Canvas, Clip, ExportOptions};
use anyhow::{Context, Result, bail};
use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.creation_flags(0x08000000);
    cmd
}

/// Large video frames otherwise cross a small anonymous pipe in thousands of
/// short reads/writes. Keep one megabyte buffered without adding frame latency.
pub fn video_pipe(child_input: bool) -> Result<(Stdio, fs::File)> {
    use capture_windows::Win32::{
        Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation},
        System::Pipes::CreatePipe,
    };
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    let mut read = HANDLE::default();
    let mut write = HANDLE::default();
    let arguments: Vec<_> = std::env::args().collect();
    let test_buffer = if arguments.iter().any(|a| a == "--performance-test") {
        arguments
            .windows(2)
            .find(|a| a[0] == "--pipe-kib")
            .and_then(|a| a[1].parse::<u32>().ok())
            .map(|s| s.clamp(4, 1024))
    } else {
        None
    };
    unsafe {
        CreatePipe(
            &mut read,
            &mut write,
            None,
            test_buffer.unwrap_or(1024) * 1024,
        )?;
    }
    let read = unsafe { OwnedHandle::from_raw_handle(read.0) };
    let write = unsafe { OwnedHandle::from_raw_handle(write.0) };
    let (child, parent) = if child_input {
        (read, write)
    } else {
        (write, read)
    };
    unsafe {
        SetHandleInformation(
            HANDLE(child.as_raw_handle()),
            HANDLE_FLAG_INHERIT.0,
            HANDLE_FLAG_INHERIT,
        )?;
    }
    Ok((Stdio::from(child), fs::File::from(parent)))
}

pub fn find_ffmpeg(custom: &str) -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let local = exe.parent().unwrap().join("ffmpeg.exe");
    let candidates = [PathBuf::from(custom), local, PathBuf::from("ffmpeg.exe")];
    for path in candidates {
        if path.as_os_str().is_empty() {
            continue;
        }
        if command(&path)
            .args(["-version"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Ok(path);
        }
    }
    bail!("FFmpeg was not found. Put ffmpeg.exe beside Noclip.exe or choose it in Settings.")
}

pub fn run(cmd: &mut Command) -> Result<()> {
    let output = cmd.output().context("Could not start FFmpeg")?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!(
            "{}",
            error
                .chars()
                .rev()
                .take(2400)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        );
    }
    Ok(())
}

pub fn choose_encoder(ffmpeg: &Path, requested: &str) -> Result<String> {
    let encoders: Vec<&str> = match requested {
        "NVIDIA" => vec!["h264_nvenc"],
        "AMD" => vec!["h264_amf"],
        "Intel" => vec!["h264_qsv"],
        "CPU" => vec!["libx264"],
        _ => vec!["h264_nvenc", "h264_amf", "h264_qsv", "libx264"],
    };
    for encoder in encoders {
        // A real encode probe catches missing drivers and unsupported hardware.
        let result = command(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=black:s=256x144:r=30",
                "-frames:v",
                "2",
                "-pix_fmt",
                "yuv420p",
                "-c:v",
                encoder,
                "-f",
                "null",
                "-",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if result.is_ok_and(|s| s.success()) {
            return Ok(encoder.into());
        }
    }
    bail!("The selected encoder could not initialize. Try Auto or CPU in Settings.")
}

/// Probe the exact codec and dimensions before choosing GPU-frame upload.
/// Unsupported adapters/old drivers keep the compatible NV12 upload path.
pub fn gpu_upload_supported(ffmpeg: &Path, encoder: &str, width: u32, height: u32) -> bool {
    use std::{
        collections::HashMap,
        sync::{Mutex, OnceLock},
    };
    type ProbeKey = (PathBuf, String, u32, u32);
    static CACHE: OnceLock<Mutex<HashMap<ProbeKey, bool>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap();
    let key = (ffmpeg.to_path_buf(), encoder.to_owned(), width, height);
    if let Some(supported) = cache.get(&key) {
        return *supported;
    }
    let supported = command(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-init_hw_device",
            "d3d11va=noclip",
            "-filter_hw_device",
            "noclip",
            "-f",
            "lavfi",
            "-i",
            &format!("color=black:s={width}x{height}:r=30"),
            "-vf",
            "format=nv12,hwupload",
            "-frames:v",
            "2",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    cache.insert(key, supported);
    supported
}

pub fn concat_timed(
    ffmpeg: &Path,
    files: &[PathBuf],
    durations: &[f64],
    output: &Path,
    seconds: f64,
) -> Result<()> {
    anyhow::ensure!(
        !files.is_empty(),
        "No completed video segments yet; wait a few seconds."
    );
    let list = output.with_extension("concat.txt");
    let body = files
        .iter()
        .enumerate()
        .map(|(index, p)| {
            format!(
                "file '{}'\n{}",
                p.to_string_lossy()
                    .replace('\\', "/")
                    .replace('\'', "'\\''"),
                durations
                    .get(index)
                    .map_or(String::new(), |duration| format!(
                        "duration {duration:.9}\n"
                    ))
            )
        })
        .collect::<String>();
    fs::write(&list, body)?;
    let result = run(command(ffmpeg)
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
        ])
        .arg(&list)
        .args([
            "-map",
            "0:v:0",
            "-t",
            &seconds.to_string(),
            "-c",
            "copy",
            "-an",
            "-movflags",
            "+faststart",
        ])
        .arg(output));
    let _ = fs::remove_file(list);
    result
}

pub fn thumbnail(ffmpeg: &Path, video: &Path, time: f64, output: &Path) -> Result<()> {
    extract_frame(ffmpeg, video, time, output, 800)
}

fn extract_frame(ffmpeg: &Path, video: &Path, time: f64, output: &Path, width: u32) -> Result<()> {
    run(command(ffmpeg)
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &format!("{time:.3}"),
            "-i",
        ])
        .arg(video)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("scale='min({width},iw)':-2"),
            "-q:v",
            "2",
            "-update",
            "1",
        ])
        .arg(output))
}

pub fn duration(ffmpeg: &Path, path: &Path) -> Result<f64> {
    let probe = ffmpeg.with_file_name("ffprobe.exe");
    let output = command(if probe.exists() {
        probe
    } else {
        PathBuf::from("ffprobe.exe")
    })
    .args([
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "default=nw=1:nk=1",
    ])
    .arg(path)
    .output()?;
    anyhow::ensure!(output.status.success(), "Could not inspect clip duration");
    Ok(String::from_utf8_lossy(&output.stdout).trim().parse()?)
}

pub fn video_budget(duration: f64, max_mb: f64, audio_tracks: usize) -> Result<u64> {
    anyhow::ensure!(
        duration.is_finite() && duration > 0.,
        "Select a nonempty trim range"
    );
    anyhow::ensure!(
        max_mb.is_finite() && max_mb > 0.,
        "File size must be positive"
    );
    // Decimal MB, with a 6% muxing/encoder reserve; audio is budgeted separately.
    let total = max_mb * 1_000_000. * 8. * 0.94 / duration;
    let video = total - audio_tracks as f64 * 128_000.;
    anyhow::ensure!(
        video >= 80_000.,
        "Size limit is too small for this duration and audio. Trim the clip or raise the limit."
    );
    Ok(video as u64)
}

pub fn export(
    ffmpeg: &Path,
    clip: &Clip,
    options: &ExportOptions,
    status: impl Fn(String),
) -> Result<PathBuf> {
    let video = clip.video_track(options.video_index)?;
    let video_seek = options.start + video.offset;
    anyhow::ensure!(
        options.start.is_finite()
            && options.end.is_finite()
            && options.start >= 0.
            && options.end <= clip.duration + 0.05
            && options.end > options.start + 0.04,
        "Invalid trim range"
    );
    anyhow::ensure!(
        clip.video_tracks()
            .iter()
            .all(|track| options.output != track.file),
        "Choose a different destination from the original clip"
    );
    anyhow::ensure!(
        !options.output.exists(),
        "An export with that name already exists; choose a new name"
    );
    let parent = options
        .output
        .parent()
        .context("Export needs a destination folder")?;
    fs::create_dir_all(parent)?;
    let temp = options.output.with_extension("noclip-partial.mp4");
    anyhow::ensure!(
        !temp.exists(),
        "A partial export already exists at this destination"
    );
    let seconds = options.end - options.start;
    let selected: Vec<_> = clip
        .audio
        .iter()
        .enumerate()
        .filter(|(i, _)| options.gains.get(*i).copied().unwrap_or(1.) > 0.)
        .collect();
    let tracks = if selected.is_empty() {
        0
    } else if options.separate_tracks {
        selected.len()
    } else {
        1
    };
    let mut bitrate = if let Some(mb) = options.max_mb {
        video_budget(seconds, mb, tracks)?
    } else {
        12_000_000
    };
    let passlog = temp.with_extension("pass");
    let filter = video_filter(options);
    let result = (|| -> Result<()> {
        for attempt in 0..3 {
            status(format!("Analyzing video · attempt {}", attempt + 1));
            let mut first = command(ffmpeg);
            first
                .args([
                    "-y",
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-ss",
                    &video_seek.to_string(),
                    "-i",
                ])
                .arg(&video.file)
                .args([
                    "-t",
                    &seconds.to_string(),
                    "-map",
                    "0:v:0",
                    "-an",
                    "-vf",
                    &filter,
                    "-c:v",
                    "libx264",
                    "-preset",
                    "fast",
                    "-pix_fmt",
                    "yuv420p",
                    "-b:v",
                    &bitrate.to_string(),
                    "-pass",
                    "1",
                    "-passlogfile",
                ])
                .arg(&passlog)
                .args(["-f", "null", "NUL"]);
            run(&mut first)?;
            status("Encoding video and selected audio".into());
            let mut second = command(ffmpeg);
            second
                .args([
                    "-y",
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-ss",
                    &video_seek.to_string(),
                    "-i",
                ])
                .arg(&video.file);
            for (_, track) in &selected {
                second
                    .args(["-ss", &options.start.to_string(), "-i"])
                    .arg(&track.file);
            }
            second
                .args([
                    "-t",
                    &seconds.to_string(),
                    "-map",
                    "0:v:0",
                    "-vf",
                    &filter,
                    "-c:v",
                    "libx264",
                    "-preset",
                    "fast",
                    "-pix_fmt",
                    "yuv420p",
                    "-b:v",
                    &bitrate.to_string(),
                    "-pass",
                    "2",
                    "-passlogfile",
                ])
                .arg(&passlog);
            if !selected.is_empty() {
                let mut graph = String::new();
                for (input, (original, _)) in selected.iter().enumerate() {
                    graph.push_str(&format!(
                        "[{}:a]volume={},apad[a{}];",
                        input + 1,
                        options.gains.get(*original).copied().unwrap_or(1.),
                        input
                    ));
                }
                if options.separate_tracks {
                    graph.pop();
                    second.args(["-filter_complex", &graph]);
                    for (i, (_, track)) in selected.iter().enumerate() {
                        second.args([
                            "-map",
                            &format!("[a{i}]"),
                            &format!("-metadata:s:a:{i}"),
                            &format!("title={}", track.name),
                        ]);
                    }
                } else {
                    for i in 0..selected.len() {
                        graph.push_str(&format!("[a{i}]"));
                    }
                    graph.push_str(&format!(
                        "amix=inputs={}:duration=longest:normalize=0,alimiter=limit=0.95[mix]",
                        selected.len()
                    ));
                    second.args(["-filter_complex", &graph, "-map", "[mix]"]);
                }
                second.args(["-c:a", "aac", "-b:a", "128k"]);
            }
            second.args(["-movflags", "+faststart"]).arg(&temp);
            run(&mut second)?;
            let size = fs::metadata(&temp)?.len();
            if options
                .max_mb
                .is_none_or(|mb| size as f64 <= mb * 1_000_000.)
            {
                fs::rename(&temp, &options.output)?;
                return Ok(());
            }
            bitrate = (bitrate as f64 * (options.max_mb.unwrap() * 1_000_000. / size as f64) * 0.90)
                as u64;
        }
        bail!("Could not fit the requested size. Increase the limit or shorten the clip.")
    })();
    for suffix in ["-0.log", "-0.log.mbtree"] {
        let _ = fs::remove_file(format!("{}{suffix}", passlog.display()));
    }
    let _ = fs::remove_file(temp);
    result?;
    Ok(options.output.clone())
}

pub fn video_filter(options: &ExportOptions) -> String {
    let scale = match options.canvas {
        Canvas::Original => format!(
            "scale=-2:'trunc(min({},ih)/2)*2':flags=lanczos",
            options.height
        ),
        Canvas::Portrait | Canvas::Square => {
            let h = options.height / 2 * 2;
            let w = if options.canvas == Canvas::Square {
                h
            } else {
                ((h as f64 * 9. / 16. / 2.).round() as u32) * 2
            };
            format!(
                "scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1"
            )
        }
    };
    format!("{scale},fps={}", options.fps)
}

#[derive(Clone, Debug, Default)]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub bytes: u64,
    pub codec: String,
}

pub fn info(ffmpeg: &Path, path: &Path) -> Result<MediaInfo> {
    let probe = ffmpeg.with_file_name("ffprobe.exe");
    let result = command(if probe.exists() {
        probe
    } else {
        PathBuf::from("ffprobe.exe")
    })
    .args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height,avg_frame_rate,codec_name:format=duration,size",
        "-of",
        "json",
    ])
    .arg(path)
    .output()?;
    anyhow::ensure!(
        result.status.success(),
        "Could not read media information for {}",
        path.display()
    );
    let data: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    let stream = &data["streams"][0];
    let fps = stream["avg_frame_rate"]
        .as_str()
        .and_then(|s| s.split_once('/'))
        .and_then(|(a, b)| Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?)))
        .map_or(30., |(a, b)| if b > 0. { a / b } else { 30. });
    Ok(MediaInfo {
        width: stream["width"].as_u64().unwrap_or(0) as u32,
        height: stream["height"].as_u64().unwrap_or(0) as u32,
        fps,
        duration: data["format"]["duration"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.),
        bytes: fs::metadata(path)?.len(),
        codec: stream["codec_name"].as_str().unwrap_or("unknown").into(),
    })
}

fn map_audio(
    cmd: &mut Command,
    selected: &[(usize, &AudioTrack)],
    gains: &[f32],
    separate: bool,
    delay: f64,
    bitrate: &str,
) {
    if selected.is_empty() {
        return;
    }
    let mut graph = String::new();
    for (input, (original, _)) in selected.iter().enumerate() {
        graph.push_str(&format!(
            "[{}:a]volume={},adelay={}:all=1,apad[a{}];",
            input + 1,
            gains.get(*original).copied().unwrap_or(1.),
            (delay * 1000.).round() as u64,
            input
        ));
    }
    if separate {
        graph.pop();
        cmd.args(["-filter_complex", &graph]);
        for (i, (_, track)) in selected.iter().enumerate() {
            cmd.args([
                "-map",
                &format!("[a{i}]"),
                &format!("-metadata:s:a:{i}"),
                &format!("title={}", track.name),
            ]);
        }
    } else {
        for i in 0..selected.len() {
            graph.push_str(&format!("[a{i}]"));
        }
        graph.push_str(&format!(
            "amix=inputs={}:duration=longest:normalize=0,alimiter=limit=0.95:latency=1[mix]",
            selected.len()
        ));
        cmd.args(["-filter_complex", &graph, "-map", "[mix]"]);
    }
    cmd.args(["-c:a", "aac", "-b:a", bitrate]);
}

/// Keep the recorded video packets, resolution and FPS. Only selected audio is muxed for MP4 playback.
pub fn save_original(
    ffmpeg: &Path,
    clip: &Clip,
    video_index: usize,
    gains: &[f32],
    separate: bool,
    output: &Path,
) -> Result<PathBuf> {
    save_recording(ffmpeg, clip, video_index, gains, separate, output, false)
}
pub fn save_replay(
    ffmpeg: &Path,
    clip: &Clip,
    video_index: usize,
    gains: &[f32],
    separate: bool,
    output: &Path,
) -> Result<PathBuf> {
    save_recording(ffmpeg, clip, video_index, gains, separate, output, true)
}
#[allow(clippy::too_many_arguments)]
fn save_recording(
    ffmpeg: &Path,
    clip: &Clip,
    video_index: usize,
    gains: &[f32],
    separate: bool,
    output: &Path,
    aligned: bool,
) -> Result<PathBuf> {
    let video = clip.video_track(video_index)?;
    anyhow::ensure!(
        !output.exists(),
        "Choose a new name; that file already exists"
    );
    anyhow::ensure!(
        clip.video_tracks().iter().all(|v| v.file != output),
        "Original recordings cannot be overwritten"
    );
    fs::create_dir_all(output.parent().context("Choose a save folder")?)?;
    let temporary = output.with_extension("original-partial.mp4");
    anyhow::ensure!(
        !temporary.exists(),
        "A partial original save already exists"
    );
    let selected: Vec<_> = clip
        .audio
        .iter()
        .enumerate()
        .filter(|(i, _)| gains.get(*i).copied().unwrap_or(1.) > 0.)
        .collect();
    let mut cmd = command(ffmpeg);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error"]);
    if aligned {
        cmd.args(["-ss", &video.offset.to_string()]);
    }
    cmd.arg("-i").arg(&video.file);
    for (_, track) in &selected {
        cmd.arg("-i").arg(&track.file);
    }
    cmd.args([
        "-map",
        "0:v:0",
        "-c:v",
        "copy",
        "-t",
        &((if aligned { 0. } else { video.offset }) + clip.duration).to_string(),
    ]);
    map_audio(
        &mut cmd,
        &selected,
        gains,
        separate,
        if aligned { 0. } else { video.offset },
        "192k",
    );
    if aligned {
        cmd.args(["-avoid_negative_ts", "disabled"]);
    }
    cmd.args(["-movflags", "+faststart"]).arg(&temporary);
    if let Err(e) = run(&mut cmd) {
        let _ = fs::remove_file(&temporary);
        return Err(e);
    }
    fs::rename(&temporary, output)?;
    Ok(output.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_reserves_audio_and_container_space() {
        assert_eq!(video_budget(60., 10., 1).unwrap(), 1_125_333);
        assert!(video_budget(60., 1., 2).is_err());
        assert!(video_budget(0., 10., 0).is_err());
        assert!(video_budget(f64::NAN, 10., 0).is_err());
        assert!(video_budget(10., -1., 0).is_err());
    }
}
