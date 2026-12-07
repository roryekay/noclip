use crate::{
    engine::Session,
    media,
    model::{AudioTrack, Clip, ExportOptions, Settings},
};
use anyhow::{Context, Result};
use std::{fs, path::PathBuf, sync::Arc, thread, time::Duration};

fn test_root(name: &str) -> Result<PathBuf> {
    let p = std::env::current_dir()?.join("test-output").join(format!(
        "{name}-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S-%3f")
    ));
    fs::create_dir_all(&p)?;
    Ok(p)
}

pub fn display_test() -> Result<()> {
    use crate::{capture, model::SourceKind};
    let root = test_root("displays")?;
    let sources: Vec<_> = capture::enumerate()?
        .into_iter()
        .filter(|s| matches!(s.kind, SourceKind::Monitor { .. }))
        .collect();
    anyhow::ensure!(!sources.is_empty(), "No active monitors found");
    let mut report = String::from("PASS\nActive monitor identity and capture checks\n");
    for (ordinal, source) in sources.iter().enumerate() {
        let SourceKind::Monitor { index, ref device } = source.kind else {
            unreachable!()
        };
        anyhow::ensure!(index == ordinal + 1, "Display labels are not consecutive");
        anyhow::ensure!(
            capture::resolve_monitor(index, device)?.device_name()? == *device,
            "Display resolved to the wrong physical device"
        );
        let preview = capture::PreviewWorker::start(source.clone(), false);
        let began = std::time::Instant::now();
        let frame = loop {
            if let Some(error) = preview.take_error() {
                anyhow::bail!("{} ({device}): {error}", source.app);
            }
            if let Some(frame) = preview.frame() {
                break frame;
            }
            anyhow::ensure!(
                began.elapsed() < Duration::from_secs(10),
                "{} did not deliver a frame",
                source.app
            );
            thread::sleep(Duration::from_millis(20));
        };
        anyhow::ensure!(
            frame.width > 0 && frame.height > 0 && frame.bytes.len() == frame.byte_len(),
            "Invalid monitor frame"
        );
        report.push_str(&format!(
            "{} / {device} / {}x{} / preview {}x{} / first frame {}ms\n",
            source.app,
            source.width,
            source.height,
            frame.width,
            frame.height,
            began.elapsed().as_millis()
        ));
        drop(preview);
    }
    fs::write(root.join("PASS.txt"), &report)?;
    println!("{report}{}", root.display());
    Ok(())
}

pub fn replay_duration_test() -> Result<()> {
    use std::sync::atomic::Ordering;
    let root = test_root("replay-duration")?;
    let source = crate::capture::enumerate()?
        .into_iter()
        .find(|s| matches!(s.kind, crate::model::SourceKind::Monitor { .. }))
        .context("No monitor")?;
    let settings = Settings {
        output_dir: root.clone(),
        fps: 60,
        height: 240,
        bitrate_mbps: 2,
        replay_seconds: 60,
        auto_record_new_apps: false,
        ..Default::default()
    };
    let (session, _) = Session::start(
        vec![source.clone()],
        vec![source.id.clone()],
        settings,
        Arc::new(|s| eprintln!("{s}")),
    )?;
    let began = std::time::Instant::now();
    while session.sources[0].ring.epoch.lock().unwrap().is_none() {
        anyhow::ensure!(
            began.elapsed() < Duration::from_secs(15),
            "Encoder never started"
        );
        thread::sleep(Duration::from_millis(30));
    }
    let epoch = session.sources[0].ring.epoch.lock().unwrap().unwrap();
    let error = session
        .snapshot(&source.id)
        .expect_err("Warm-up must not silently save a short clip");
    anyhow::ensure!(
        error.to_string().contains("Buffer warming"),
        "Unexpected warm-up error: {error}"
    );
    println!(
        "Warm-up correctly rejects short replays; recording 60 seconds with a deliberate 3-second capture stall..."
    );
    while epoch.elapsed() < Duration::from_secs(64) {
        anyhow::ensure!(
            session.sources[0]._worker.is_running(),
            "Recorder restarted/stopped under temporary load"
        );
        thread::sleep(Duration::from_millis(200));
    }
    anyhow::ensure!(
        *session.sources[0].ring.epoch.lock().unwrap() == Some(epoch),
        "Temporary stall reset replay history"
    );
    let clip = session.snapshot(&source.id)?;
    let video = &clip.video_tracks()[0];
    let actual = media::duration(&session.ffmpeg, &video.file)?;
    anyhow::ensure!(
        (clip.duration - 60.).abs() < 0.001 && (actual - video.offset - 60.).abs() < 0.15,
        "Replay shortened: timeline {}, media {}, offset {}",
        clip.duration,
        actual,
        video.offset
    );
    anyhow::ensure!(
        session.sources[0]
            .ring
            .frames_written
            .load(Ordering::Relaxed)
            > 3000,
        "Insufficient capture frames"
    );
    let shared = media::save_replay(
        &session.ffmpeg,
        &clip,
        0,
        &[],
        false,
        &root.join("shared-60-seconds.mp4"),
    )?;
    let shared_seconds = media::duration(&session.ffmpeg, &shared)?;
    anyhow::ensure!(
        (shared_seconds - 60.).abs() < 0.15,
        "Shared replay has the wrong duration: {shared_seconds}"
    );
    fs::write(
        root.join("PASS.txt"),
        format!(
            "PASS\n60-second replay after a 3-second stall; encoder and history preserved\nShort warm-up replay rejected\nTimeline {}s / media {}s / offset {}s\n",
            clip.duration, actual, video.offset
        ),
    )?;
    println!("PASS: {}", root.display());
    Ok(())
}

pub fn clip_recovery_test() -> Result<()> {
    use crate::capture;
    use std::sync::atomic::Ordering;
    let root = test_root("clip-recovery")?;
    let sources: Vec<_> = capture::enumerate()?
        .into_iter()
        .filter(|s| matches!(s.kind, crate::model::SourceKind::Monitor { .. }))
        .take(2)
        .collect();
    anyhow::ensure!(
        !sources.is_empty(),
        "No monitors available for the monitor-only regression"
    );
    let ids: Vec<_> = sources.iter().map(|s| s.id.clone()).collect();
    let settings = Settings {
        output_dir: root.clone(),
        fps: 30,
        height: 480,
        bitrate_mbps: 4,
        replay_seconds: 10,
        auto_record_new_apps: false,
        ..Default::default()
    };
    let report: Arc<dyn Fn(String) + Send + Sync> =
        Arc::new(|message| println!("Capture recovery: {message}"));
    let (mut session, _) = Session::start(sources, ids.clone(), settings, report.clone())?;
    let wait_ready = |session: &mut Session, old_epoch: Option<std::time::Instant>| -> Result<()> {
        let began = std::time::Instant::now();
        loop {
            session.maintain(report.clone())?;
            if session.sources.iter().any(|s| {
                s.source.id == ids[0]
                    && s._worker.is_running()
                    && s.ring.frames_written.load(Ordering::Relaxed) >= 330
                    && old_epoch
                        .is_none_or(|old| s.ring.epoch.lock().unwrap().is_some_and(|now| now > old))
            }) {
                return Ok(());
            }
            anyhow::ensure!(
                began.elapsed() < Duration::from_secs(20),
                "Monitor did not recover and warm its replay buffer"
            );
            thread::sleep(Duration::from_millis(100));
        }
    };
    wait_ready(&mut session, None)?;
    let original = session
        .sources
        .iter()
        .find(|s| s.source.id == ids[0])
        .unwrap();
    let epoch = original.ring.epoch.lock().unwrap().unwrap();
    let flash_pending = original.ring.flash_pending.clone();
    anyhow::ensure!(
        !flash_pending.load(Ordering::Relaxed),
        "Recording did not consume its initial indicator"
    );
    let untouched = session
        .sources
        .iter()
        .find(|s| s.source.id != ids[0])
        .map(|s| {
            (
                s.source.id.clone(),
                s.ring.frames.clone(),
                *s.ring.epoch.lock().unwrap(),
            )
        });
    original._worker.stop.store(true, Ordering::Relaxed);
    wait_ready(&mut session, Some(epoch))?;
    if let Some((id, feed, epoch)) = untouched {
        let source = session.sources.iter().find(|s| s.source.id == id).unwrap();
        anyhow::ensure!(
            Arc::ptr_eq(&feed, &source.ring.frames) && *source.ring.epoch.lock().unwrap() == epoch,
            "Recovery restarted an unaffected monitor"
        );
    }
    let current = session
        .sources
        .iter()
        .find(|s| s.source.id == ids[0])
        .unwrap();
    let epoch = current.ring.epoch.lock().unwrap().unwrap();
    anyhow::ensure!(
        Arc::ptr_eq(&flash_pending, &current.ring.flash_pending)
            && !current.ring.flash_pending.load(Ordering::Relaxed),
        "Capture recovery rearmed the recording flash"
    );
    anyhow::ensure!(
        current.ring.terminate_encoder(),
        "Could not inject the encoder failure"
    );
    wait_ready(&mut session, Some(epoch))?;
    let recovered = session
        .sources
        .iter()
        .find(|s| s.source.id == ids[0])
        .unwrap();
    anyhow::ensure!(
        Arc::ptr_eq(&flash_pending, &recovered.ring.flash_pending)
            && !recovered.ring.flash_pending.load(Ordering::Relaxed),
        "Encoder recovery rearmed the recording flash"
    );
    let clip = session.snapshot(&ids[0])?;
    anyhow::ensure!(
        clip.duration >= 2. && !clip.video_tracks().is_empty(),
        "Monitor-only replay failed without an application selected"
    );
    let tracks = crate::model::ClipTracks {
        audio_apps: vec!["not-running-game.exe".into()],
        microphones: vec!["disconnected-mic".into()],
        seconds: 3,
    };
    anyhow::ensure!(
        crate::replay::unavailable_group_audio(&session, &tracks).len() == 2,
        "Missing group inputs were not reported"
    );
    let outputs = crate::engine::group_outputs(
        &session,
        &ids[..1],
        &tracks,
        "monitor without game",
        None,
        |saved| {
            assert!(saved.audio.is_empty());
        },
    )?;
    anyhow::ensure!(
        outputs.len() == 1
            && outputs[0].0.is_file()
            && audio_stream_count(&session.ffmpeg, &outputs[0].0)? == 0,
        "Absent game audio/microphone blocked the monitor group clip"
    );
    let available = session
        .sources
        .iter()
        .map(|s| s.source.clone())
        .collect::<Vec<_>>();
    session.sync_sources(
        &available,
        &ids[1..],
        session.settings.clone(),
        report.clone(),
    )?;
    session.sync_sources(&available, &ids, session.settings.clone(), report.clone())?;
    wait_ready(&mut session, None)?;
    let reenabled = session
        .sources
        .iter()
        .find(|s| s.source.id == ids[0])
        .unwrap();
    anyhow::ensure!(
        !Arc::ptr_eq(&flash_pending, &reenabled.ring.flash_pending)
            && !reenabled.ring.flash_pending.load(Ordering::Relaxed),
        "Re-enabling rec did not get a fresh one-shot indicator"
    );
    fs::write(
        root.join("PASS.txt"),
        "PASS\nMonitor-only replay without an application selected\nStopped display capture automatically reconnected\nTerminated encoder automatically recovered\nCapture/encoder recovery does not rearm the recording flash\nRe-enabling rec gets one fresh indicator\nUnaffected monitor feed/epoch preserved\nGroup monitor MP4 saved with absent game audio and disconnected mic\nMissing audio inputs reported without blocking video\n",
    )?;
    println!("PASS: {}", root.display());
    Ok(())
}

pub fn border_test() -> Result<()> {
    let root = test_root("border")?;
    let source = crate::capture::enumerate()?
        .into_iter()
        .find(|s| matches!(s.kind, crate::model::SourceKind::Monitor { .. }))
        .context("No display connected")?;
    let preview = crate::capture::PreviewWorker::start(source.clone(), false);
    let began = std::time::Instant::now();
    loop {
        if let Some(error) = preview.take_error() {
            anyhow::bail!("Borderless capture failed: {error}");
        }
        if preview.frame().is_some() {
            break;
        }
        anyhow::ensure!(
            began.elapsed() < Duration::from_secs(10),
            "Borderless capture did not deliver a frame"
        );
        thread::sleep(Duration::from_millis(20));
    }
    let flash = crate::flash::validate(&source)?;
    drop(preview);
    let report = format!("PASS\nBorderless Windows capture delivered frames\n{flash}");
    fs::write(root.join("PASS.txt"), &report)?;
    println!("{report}{}", root.display());
    Ok(())
}

pub(crate) fn process_cpu_seconds(pid: u32) -> Result<f64> {
    use windows::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let result = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(handle);
        result?;
        let ticks = |v: FILETIME| ((v.dwHighDateTime as u64) << 32) | v.dwLowDateTime as u64;
        Ok((ticks(kernel) + ticks(user)) as f64 / 10_000_000.)
    }
}

pub fn performance_ui_test() -> Result<()> {
    let sources: Vec<_> = crate::capture::enumerate()?
        .into_iter()
        .filter(|s| matches!(s.kind, crate::model::SourceKind::Monitor { .. }))
        .collect();
    let settings = Settings {
        output_dir: test_root("performance-ui")?,
        fps: 60,
        height: 1080,
        bitrate_mbps: 16,
        default_app: sources.first().context("No displays")?.app.clone(),
        ..crate::model::load_settings()
    };
    crate::ui::startup_test(settings, sources)
}

pub fn performance_test() -> Result<()> {
    use crate::{capture, model::SourceKind};
    use std::sync::atomic::Ordering;
    let root = test_root("performance")?;
    let sources: Vec<_> = capture::enumerate()?
        .into_iter()
        .filter(|s| matches!(s.kind, SourceKind::Monitor { .. }))
        .collect();
    let settings = Settings {
        output_dir: root.clone(),
        fps: 60,
        height: 1080,
        bitrate_mbps: 16,
        ..crate::model::load_settings()
    };
    let errors = Arc::new(std::sync::Mutex::new(vec![]));
    let reported = errors.clone();
    let (session, encoder) = Session::start(
        sources.clone(),
        sources.iter().map(|s| s.id.clone()).collect(),
        settings,
        Arc::new(move |e| reported.lock().unwrap().push(e)),
    )?;
    thread::sleep(Duration::from_secs(5));
    let pids: Vec<_> = std::iter::once(std::process::id())
        .chain(
            session
                .sources
                .iter()
                .map(|s| s.ring.encoder_pid.load(Ordering::Relaxed)),
        )
        .collect();
    anyhow::ensure!(pids.iter().all(|p| *p > 0), "An encoder did not start");
    let cores = thread::available_parallelism()?.get() as f64;
    let mut report = format!(
        "{} displays / 1080p60 / 16 Mbps per source / {encoder}\n",
        session.sources.len()
    );
    for source in &session.sources {
        let frame = source
            .ring
            .frames
            .lock()
            .unwrap()
            .as_ref()
            .context("Missing capture frames")?
            .clone();
        report.push_str(&format!(
            "{}: {}x{} {:?}, GPU encoder upload: {}\n",
            source.source.app,
            frame.width,
            frame.height,
            frame.format,
            source.ring.gpu_upload.load(Ordering::Relaxed)
        ));
        anyhow::ensure!(
            frame.format == capture::PixelFormat::Nv12,
            "GPU conversion was not active"
        );
    }
    for (name, preview_fps) in [
        ("minimized (no preview)", 0u32),
        ("background (15 FPS preview)", 15),
        ("focused (60 FPS preview)", 60),
    ] {
        let before: Vec<_> = pids
            .iter()
            .map(|pid| process_cpu_seconds(*pid))
            .collect::<Result<_>>()?;
        let frames_before: Vec<_> = session
            .sources
            .iter()
            .map(|s| s.ring.frames_written.load(Ordering::Relaxed))
            .collect();
        let began = std::time::Instant::now();
        let mut preview_at = began;
        let mut preview_frames = 0;
        let mut preview_image =
            eframe::egui::ColorImage::new([0, 0], eframe::egui::Color32::TRANSPARENT);
        while began.elapsed() < Duration::from_secs(8) {
            if preview_fps > 0 && std::time::Instant::now() >= preview_at {
                let frame = session.sources[0]
                    .ring
                    .frames
                    .lock()
                    .unwrap()
                    .as_ref()
                    .cloned();
                if let Some(frame) = frame {
                    capture::fill_preview_image(&frame, &mut preview_image);
                    std::hint::black_box(&preview_image);
                    preview_frames += 1;
                }
                preview_at += Duration::from_secs_f64(1. / preview_fps as f64);
            }
            thread::sleep(Duration::from_millis(1));
        }
        let elapsed = began.elapsed().as_secs_f64();
        let after: Vec<_> = pids
            .iter()
            .map(|pid| process_cpu_seconds(*pid))
            .collect::<Result<_>>()?;
        let percentages: Vec<_> = after
            .iter()
            .zip(&before)
            .map(|(a, b)| (a - b) / elapsed / cores * 100.)
            .collect();
        let rates: Vec<_> = session
            .sources
            .iter()
            .zip(&frames_before)
            .map(|(s, before)| {
                (s.ring.frames_written.load(Ordering::Relaxed) - before) as f64 / elapsed
            })
            .collect();
        let line = format!(
            "{name}: app {:.2}%, encoders {:.2}%, combined {:.2}% / {preview_frames} converted preview frames\n",
            percentages[0],
            percentages.iter().skip(1).sum::<f64>(),
            percentages.iter().sum::<f64>()
        );
        println!("{line}");
        report.push_str(&line);
        let rates_line = format!("Encoded frame rates: {rates:?}\n");
        println!("{rates_line}");
        report.push_str(&rates_line);
        anyhow::ensure!(
            rates.iter().all(|fps| *fps >= 58. && *fps <= 62.),
            "An encoder did not maintain 60 FPS"
        );
    }
    anyhow::ensure!(
        errors.lock().unwrap().is_empty(),
        "Capture errors: {:?}",
        errors.lock().unwrap()
    );
    report.push_str("Includes capture, selected app audio, and encoder CPU. Preview includes CPU conversion; GPU presentation/UI layout excluded. Other running Noclip versions were left running.\n");
    std::fs::write(root.join("performance.txt"), &report)?;
    println!("{report}{}", root.display());
    Ok(())
}

pub fn self_test() -> Result<()> {
    let root = test_root("export")?;
    let ffmpeg = media::find_ffmpeg("")?;
    let video = root.join("original.mp4");
    media::run(
        media::command(&ffmpeg)
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=640x360:r=30:d=8",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&video),
    )?;
    let mut audio = vec![];
    for (i, freq) in [440, 880].iter().enumerate() {
        let file = root.join(format!("track-{i}.wav"));
        media::run(
            media::command(&ffmpeg)
                .args([
                    "-y",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("sine=frequency={freq}:sample_rate=48000:duration=8"),
                    "-ac",
                    "2",
                    "-c:a",
                    "pcm_f32le",
                ])
                .arg(&file),
        )?;
        audio.push(AudioTrack {
            name: format!("Application {}", i + 1),
            file,
        });
    }
    let thumbnail = root.join("thumbnail.jpg");
    media::thumbnail(&ffmpeg, &video, 0., &thumbnail)?;
    let clip = Clip {
        id: "test".into(),
        name: "Integration fixture".into(),
        source: "Generated test pattern".into(),
        created: chrono::Local::now().to_rfc3339(),
        video,
        duration: 8.,
        fps: 30,
        audio,
        videos: vec![],
        thumbnail,
        manifest: root.join("clip.json"),
    };
    clip.save()?;
    let options = ExportOptions {
        start: 1.25,
        end: 6.75,
        max_mb: Some(0.6),
        height: 360,
        fps: 30,
        gains: vec![1., 0.5],
        separate_tracks: false,
        output: root.join("mixed-under-600kb.mp4"),
        video_index: 0,
        canvas: crate::model::Canvas::Original,
    };
    media::export(&ffmpeg, &clip, &options, |s| println!("{s}"))?;
    let size = fs::metadata(&options.output)?.len();
    anyhow::ensure!(size <= 600_000, "Export exceeded the requested cap");
    let duration = media::duration(&ffmpeg, &options.output)?;
    anyhow::ensure!(
        (duration - 5.5).abs() < 0.15,
        "Trim duration is wrong: {duration}"
    );
    let mut separate = options.clone();
    separate.separate_tracks = true;
    separate.max_mb = Some(1.);
    separate.output = root.join("two-audio-tracks.mp4");
    media::export(&ffmpeg, &clip, &separate, |_| {})?;
    let probe = ffmpeg.with_file_name("ffprobe.exe");
    let result = media::command(&probe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index",
            "-of",
            "csv=p=0",
        ])
        .arg(&separate.output)
        .output()?;
    let streams = String::from_utf8_lossy(&result.stdout)
        .lines()
        .filter(|s| !s.trim().is_empty())
        .count();
    anyhow::ensure!(
        streams == 2,
        "Expected two independent audio streams, got {streams}"
    );
    let mut silent = options.clone();
    silent.gains = vec![0., 0.];
    silent.output = root.join("muted.mp4");
    media::export(&ffmpeg, &clip, &silent, |_| {})?;
    let result = media::command(&probe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index",
            "-of",
            "csv=p=0",
        ])
        .arg(&silent.output)
        .output()?;
    anyhow::ensure!(
        String::from_utf8_lossy(&result.stdout).trim().is_empty(),
        "Muted audio leaked into export"
    );
    anyhow::ensure!(
        media::export(&ffmpeg, &clip, &silent, |_| {}).is_err(),
        "Existing exports must not be overwritten"
    );
    fs::write(
        root.join("PASS.txt"),
        format!(
            "PASS\nSize-limited mixed export: {size} / 600000 bytes\nTrim duration: {duration}s / 5.5s\nIndependent audio streams: {streams}\nMuted export: zero audio streams\nOverwrite protection: passed\n"
        ),
    )?;
    println!("PASS: {}", root.display());
    Ok(())
}

pub fn capture_test() -> Result<()> {
    crate::hotkey::validate_independent_bindings()?;
    let test_mics = std::env::args().any(|a| a == "--capture-mic-test" || a == "--groups-test");
    let microphones = if test_mics {
        crate::audio::microphones()?
    } else {
        vec![]
    };
    anyhow::ensure!(
        !test_mics || !microphones.is_empty(),
        "No active microphone inputs are available for the native input test"
    );
    for mic in &microphones {
        println!(
            "Input: {}{}",
            mic.name,
            if mic.is_default {
                " / Windows default"
            } else {
                ""
            }
        );
    }
    let root = test_root("capture")?;
    let ffmpeg = media::find_ffmpeg("")?;
    let script = std::env::current_dir()?.join("scripts/recording-fixture.ps1");
    let mut children = Vec::new();
    for (i, freq) in [440, 880].iter().enumerate() {
        let tone = root.join(format!("tone-{i}.wav"));
        media::run(
            media::command(&ffmpeg)
                .args([
                    "-y",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("sine=frequency={freq}:sample_rate=48000:duration=1"),
                    "-af",
                    "volume=0.12",
                    "-c:a",
                    "pcm_s16le",
                ])
                .arg(&tone),
        )?;
        let child = media::command("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .args(["-Title", &format!("NOCLIP TEST {}", i + 1), "-TonePath"])
            .arg(tone)
            .args(["-WindowLeft", &(80 + i * 680).to_string(), "-Seconds", "90"])
            .spawn()?;
        children.push(child);
    }
    let result = (|| -> Result<()> {
        thread::sleep(Duration::from_secs(4));
        let sources: Vec<_> = crate::capture::enumerate()?
            .into_iter()
            .filter(|s| s.name.starts_with("NOCLIP TEST "))
            .collect();
        anyhow::ensure!(
            sources.len() == 2,
            "Expected two test windows, found {}",
            sources.len()
        );
        let settings = Settings {
            output_dir: root.clone(),
            fps: 30,
            height: 720,
            replay_seconds: 10,
            audio_apps: sources.iter().map(|s| s.app.clone()).collect(),
            microphones: microphones.iter().map(|m| m.id.clone()).collect(),
            ..Default::default()
        };
        if test_mics {
            crate::ui::startup_test(settings.clone(), sources.clone())?;
            println!("Automatic recording on launch and hidden-window buffering: passed");
        }
        let errors = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let reported = errors.clone();
        let report = Arc::new(move |e: String| {
            eprintln!("{e}");
            reported.lock().unwrap().push(e);
        });
        let (mut session, encoder) = Session::start(
            sources.clone(),
            sources.iter().map(|s| s.id.clone()).collect(),
            settings,
            report.clone(),
        )?;
        println!("Recording two windows using {encoder}");
        thread::sleep(Duration::from_secs(11));
        if test_mics {
            let status = session.microphone_status();
            anyhow::ensure!(
                status.len() == microphones.len() && status.iter().all(|s| s.live),
                "Not all selected microphones delivered native audio frames: {status:?}"
            );
        }
        let shared_frames: Vec<_> = session
            .sources
            .iter()
            .map(|source| {
                source
                    .ring
                    .frames
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|frame| frame.bytes.clone())
            })
            .collect();
        anyhow::ensure!(
            shared_frames.iter().all(Option::is_some),
            "Live preview did not receive recording frames"
        );
        thread::sleep(Duration::from_millis(150));
        for (source, before) in session.sources.iter().zip(shared_frames) {
            let current = source.ring.frames.lock().unwrap();
            let current = current
                .as_ref()
                .context("Recording frame feed disappeared")?;
            anyhow::ensure!(
                !Arc::ptr_eq(before.as_ref().unwrap(), &current.bytes),
                "Recording preview frame feed stopped updating"
            );
            anyhow::ensure!(
                current.format == crate::capture::PixelFormat::Nv12,
                "GPU conversion did not activate for the test window"
            );
            let (_, _, rgba) = crate::capture::preview_rgba(current);
            for channel in 0..3 {
                let colors = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| {
                        pixel[channel] > 230
                            && (0..3).filter(|i| *i != channel).all(|i| pixel[i] < 25)
                    })
                    .count();
                anyhow::ensure!(
                    colors > 1000,
                    "GPU color conversion damaged test color {channel}: only {colors} pixels"
                );
            }
        }
        let mut saved = Vec::new();
        for source in &sources {
            let clip = session
                .snapshot(&source.id)
                .context("Snapshotting real window capture")?;
            anyhow::ensure!(clip.duration >= 4., "Captured clip was unexpectedly short");
            let encoded = crate::playback::still(&session.ffmpeg, &clip.video_tracks()[0], 1.)?;
            for channel in 0..3 {
                let colors = encoded
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| {
                        pixel[channel] > 220
                            && (0..3).filter(|i| *i != channel).all(|i| pixel[i] < 35)
                    })
                    .count();
                anyhow::ensure!(
                    colors > 1000,
                    "Saved video damaged test color {channel}: {colors} pixels"
                );
            }
            anyhow::ensure!(
                clip.video.file_stem().and_then(|p| p.to_str()) == Some(clip.name.as_str()),
                "Saved video filename does not match the clip's time/date/source label"
            );
            anyhow::ensure!(
                clip.audio.len() == 2 + microphones.len(),
                "Expected isolated application and microphone tracks, got {}",
                clip.audio.len()
            );
            anyhow::ensure!(
                clip.videos.len() == 2,
                "Replay did not preserve both armed video sources"
            );
            anyhow::ensure!(
                clip.videos
                    .iter()
                    .all(|v| v.offset >= 0. && v.duration + 0.1 >= v.offset + clip.duration),
                "Saved video sources do not cover the common clip timeline"
            );
            for track in &clip.audio {
                let reader = hound::WavReader::open(&track.file)?;
                anyhow::ensure!(
                    reader.spec().sample_rate == 48000 && reader.spec().channels == 2,
                    "Input track has an unexpected sample format"
                );
                let mic = track.name.starts_with("Microphone · ");
                let samples = reader
                    .into_samples::<f32>()
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let peak = samples.iter().map(|s| s.abs()).fold(0_f32, f32::max);
                anyhow::ensure!(
                    mic || peak > 0.0001,
                    "Process audio track is silent: {}",
                    track.file.display()
                );
            }
            saved.push(clip);
        }
        let tracks = crate::model::ClipTracks {
            audio_apps: vec![session.audio[0].name.clone()],
            microphones: microphones
                .first()
                .map(|m| vec![m.id.clone()])
                .unwrap_or_default(),
            seconds: 4,
        };
        let focused = crate::replay::snapshot_selected(&session, &sources[0].id, Some(&tracks))?;
        let selected_app_tracks = session
            .audio
            .iter()
            .filter(|track| track.device_id.is_none() && track.name == session.audio[0].name)
            .count();
        anyhow::ensure!(
            focused.videos.len() == 1
                && focused.audio.len()
                    == selected_app_tracks + usize::from(!microphones.is_empty()),
            "A specific clip bind retained unselected sources"
        );
        anyhow::ensure!(
            (focused.duration - 4.).abs() < 0.1,
            "A clip bind did not use its own clip length"
        );
        anyhow::ensure!(
            focused.audio.iter().all(|t| t.name == session.audio[0].name
                || microphones
                    .first()
                    .is_some_and(|m| t.name == format!("Microphone · {}", m.name))),
            "A bind saved the wrong audio input"
        );
        let silent = crate::replay::snapshot_selected(
            &session,
            &sources[1].id,
            Some(&crate::model::ClipTracks {
                seconds: 3,
                ..Default::default()
            }),
        )?;
        anyhow::ensure!(
            silent.videos.len() == 1 && silent.audio.is_empty(),
            "A silent clip bind retained audio or other screens"
        );
        std::fs::write(
            root.join("bindings-PASS.txt"),
            "PASS\nSpecific screen + selected app audio and mic only\nPer-bind clip length\nA silent bind retains no audio\nGPU NV12 conversion preserved RGB test colors\n",
        )?;
        if std::env::args().any(|a| a == "--groups-test") {
            let ids: Vec<_> = sources.iter().map(|s| s.id.clone()).collect();
            let mut grouped = None;
            let outputs = crate::engine::group_outputs(
                &session,
                &ids,
                &tracks,
                "both windows",
                None,
                |clip| grouped = Some(clip.clone()),
            )?;
            let grouped = grouped.context("Group library entry was not saved")?;
            fs::write(
                root.join("group-outputs.json"),
                serde_json::to_vec_pretty(&outputs)?,
            )?;
            anyhow::ensure!(
                outputs.len() == 2
                    && grouped.videos.len() == 2
                    && grouped.audio.len()
                        == selected_app_tracks + usize::from(!microphones.is_empty()),
                "Group retained wrong sources or did not create separate outputs"
            );
            for (index, (path, thumbnail)) in outputs.iter().enumerate() {
                anyhow::ensure!(
                    path.is_file() && thumbnail.is_file(),
                    "Group share file/thumbnail was not created"
                );
                anyhow::ensure!(
                    audio_stream_count(&session.ffmpeg, path)? == 1,
                    "Group audio was not mixed to one sharing track"
                );
                let source_hashes = packet_hashes(&session.ffmpeg, &grouped.videos[index].file)?;
                let output_hashes = packet_hashes(&session.ffmpeg, path)?;
                anyhow::ensure!(
                    !output_hashes.is_empty()
                        && source_hashes
                            .windows(output_hashes.len())
                            .any(|packets| packets == output_hashes.as_slice()),
                    "Original-quality group output re-encoded video packets"
                );
            }
            let silent_outputs = crate::engine::group_outputs(
                &session,
                &ids[..1],
                &crate::model::ClipTracks {
                    seconds: 3,
                    ..Default::default()
                },
                "silent window",
                None,
                |_| {},
            )?;
            anyhow::ensure!(
                silent_outputs.len() == 1
                    && audio_stream_count(&session.ffmpeg, &silent_outputs[0].0)? == 0,
                "Silent group included unselected audio"
            );
            let capped = crate::engine::group_outputs(
                &session,
                &ids[..1],
                &tracks,
                "small ready clip",
                Some(0.4),
                |_| {},
            )?;
            anyhow::ensure!(
                fs::metadata(&capped[0].0)?.len() <= 400_000,
                "Ready group output exceeded its size cap"
            );
            fs::write(
                root.join("groups-PASS.txt"),
                "PASS\nTwo selected video sources produced separate ready-to-share MP4 files\nOnly chosen application audio and microphone tracks retained\nSelected audio mixed to one AAC sharing stream\nOriginal-quality group exports preserve exact video packet hashes\nA silent group contains no audio\nAutomatic compressed group output stayed under 400000 bytes\n",
            )?;
        }
        anyhow::ensure!(
            errors.lock().unwrap().is_empty(),
            "Capture workers reported errors: {:?}",
            errors.lock().unwrap()
        );
        let output = root.join("real-recording-export.mp4");
        let clip = &saved[0];
        let mut gains = vec![0.; clip.audio.len()];
        gains[0] = 1.;
        media::export(
            &ffmpeg,
            clip,
            &ExportOptions {
                start: 0.5,
                end: clip.duration - 0.5,
                max_mb: Some(1.),
                height: 720,
                fps: 30,
                gains,
                separate_tracks: false,
                output: output.clone(),
                video_index: 0,
                canvas: crate::model::Canvas::Original,
            },
            |s| println!("{s}"),
        )?;
        let size = fs::metadata(output)?.len();
        anyhow::ensure!(size <= 1_000_000, "Real capture export exceeded cap");
        if test_mics {
            let epochs: Vec<_> = session
                .sources
                .iter()
                .map(|s| *s.ring.epoch.lock().unwrap())
                .collect();
            session.settings.microphones = vec![microphones[0].id.clone()];
            session.sync_microphones(report.clone())?;
            anyhow::ensure!(
                session.microphone_status().len() == 1,
                "Could not select a single mic while recording"
            );
            session.settings.microphones.clear();
            session.sync_microphones(report.clone())?;
            anyhow::ensure!(
                session.microphone_status().is_empty() && session.audio.len() == 2,
                "Mic switching changed application audio"
            );
            session.settings.microphones = microphones.iter().map(|m| m.id.clone()).collect();
            session.sync_microphones(report)?;
            let restarting = std::time::Instant::now();
            while session.microphone_status().iter().any(|s| !s.live)
                && restarting.elapsed() < Duration::from_secs(5)
            {
                thread::sleep(Duration::from_millis(50));
            }
            anyhow::ensure!(
                session.microphone_status().iter().all(|s| s.live),
                "Re-enabled microphones did not resume capture: {:?}",
                session.microphone_status()
            );
            anyhow::ensure!(
                session
                    .sources
                    .iter()
                    .map(|s| *s.ring.epoch.lock().unwrap())
                    .collect::<Vec<_>>()
                    == epochs,
                "Switching microphones restarted video capture"
            );
            fs::write(
                root.join("microphones-PASS.txt"),
                format!(
                    "PASS\n{} simultaneous native microphone inputs\nIndependent 48kHz stereo tracks saved in each replay\nLive selection, disabling and re-enabling inputs without restarting video or app audio\n",
                    microphones.len()
                ),
            )?;
        }
        drop(session);
        fs::write(
            root.join("PASS.txt"),
            format!(
                "PASS\nTwo independently captured application windows\nTwo non-silent process audio tracks in each replay\nHardware encoder: {encoder}\nReplay durations: {:?}\nSize-limited real capture export: {size} / 1000000 bytes\n",
                saved.iter().map(|c| c.duration).collect::<Vec<_>>()
            ),
        )?;
        println!("PASS: {}", root.display());
        Ok(())
    })();
    for child in &mut children {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn packet_hashes(ffmpeg: &std::path::Path, path: &std::path::Path) -> Result<Vec<String>> {
    let result = media::command(ffmpeg.with_file_name("ffprobe.exe"))
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_packets",
            "-show_data_hash",
            "sha256",
            "-show_entries",
            "packet=data_hash",
            "-of",
            "json",
        ])
        .arg(path)
        .output()?;
    anyhow::ensure!(result.status.success(), "Could not hash video packets");
    let data: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    Ok(data["packets"]
        .as_array()
        .context("Video packets missing")?
        .iter()
        .filter_map(|p| p["data_hash"].as_str().map(str::to_string))
        .collect())
}

fn audio_stream_count(ffmpeg: &std::path::Path, path: &std::path::Path) -> Result<usize> {
    let output = media::command(ffmpeg.with_file_name("ffprobe.exe"))
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index",
            "-of",
            "json",
        ])
        .arg(path)
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "Could not inspect group audio streams"
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    Ok(value["streams"]
        .as_array()
        .context("Missing stream list")?
        .len())
}

pub fn editor_test() -> Result<()> {
    use crate::{
        model::{Canvas, EditProject, VideoTrack},
        playback::{self, Playback, PlaybackSpec},
    };
    use std::sync::atomic::Ordering;
    let root = test_root("editor")?;
    let ffmpeg = media::find_ffmpeg("")?;
    let primary = root.join("15-43-22-03-12-2026-monitor1.mp4");
    media::run(
        media::command(&ffmpeg)
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=640x360:r=30:d=8",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&primary),
    )?;
    let alternate = root.join("15-43-22-03-12-2026-monitor2.mp4");
    media::run(
        media::command(&ffmpeg)
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=640x360:r=30:d=1.5",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=640x360:r=30:d=8",
                "-filter_complex",
                "[0:v][1:v]concat=n=2:v=1:a=0[v]",
                "-map",
                "[v]",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&alternate),
    )?;
    let mut audio = Vec::new();
    for (i, (frequency, label)) in [(440, "game audio"), (880, "voice chat")]
        .iter()
        .enumerate()
    {
        let file = root.join(format!("audio-{i}.wav"));
        media::run(
            media::command(&ffmpeg)
                .args([
                    "-y",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("sine=frequency={frequency}:sample_rate=48000:duration=8"),
                    "-ac",
                    "2",
                    "-c:a",
                    "pcm_f32le",
                ])
                .arg(&file),
        )?;
        audio.push(AudioTrack {
            name: label.to_string(),
            file,
        });
    }
    let thumb1 = root.join("thumbnail1.jpg");
    let thumb2 = root.join("thumbnail2.jpg");
    media::thumbnail(&ffmpeg, &primary, 0., &thumb1)?;
    media::thumbnail(&ffmpeg, &alternate, 1.5, &thumb2)?;
    let clip = Clip {
        id: "editor-fixture".into(),
        name: "15-43-22-03-12-2026-monitor1".into(),
        source: "monitor 1".into(),
        created: chrono::Local::now().to_rfc3339(),
        video: primary.clone(),
        duration: 8.,
        fps: 30,
        audio,
        videos: vec![
            VideoTrack {
                name: "monitor 1 / game".into(),
                file: primary.clone(),
                offset: 0.,
                duration: 8.,
                fps: 30,
                thumbnail: thumb1.clone(),
            },
            VideoTrack {
                name: "monitor 2 / second application".into(),
                file: alternate.clone(),
                offset: 1.5,
                duration: 9.5,
                fps: 30,
                thumbnail: thumb2,
            },
        ],
        thumbnail: thumb1,
        manifest: root.join("clip.json"),
    };
    clip.save()?;
    let original_bytes = fs::read(&primary)?;
    let selected = clip.video_track(1)?;
    let preview = playback::still(&ffmpeg, &selected, 0.)?;
    let center = ((preview.height / 2 * preview.width + preview.width / 2) * 4) as usize;
    anyhow::ensure!(
        preview.rgba[center + 2] > 200 && preview.rgba[center] < 30,
        "Screen preview ignored the selected source or its synchronization offset"
    );
    let wave = playback::waveform(&clip.audio[0].file, 600)?;
    anyhow::ensure!(
        wave.len() == 600 && wave.iter().any(|p| *p > 0.05),
        "Audio waveform did not contain the recorded signal"
    );
    let options = ExportOptions {
        start: 0.5,
        end: 6.,
        max_mb: Some(0.7),
        height: 360,
        fps: 30,
        gains: vec![1., 0.],
        separate_tracks: false,
        output: root.join("selected-screen-under-700kb.mp4"),
        video_index: 1,
        canvas: Canvas::Original,
    };
    media::export(&ffmpeg, &clip, &options, |s| println!("{s}"))?;
    anyhow::ensure!(
        fs::metadata(&options.output)?.len() <= 700_000,
        "Selected-source export exceeded its byte limit"
    );
    let exported_track = VideoTrack {
        file: options.output.clone(),
        offset: 0.,
        ..selected.clone()
    };
    let output_preview = playback::still(&ffmpeg, &exported_track, 0.)?;
    let center = ((output_preview.height / 2 * output_preview.width + output_preview.width / 2) * 4)
        as usize;
    anyhow::ensure!(
        output_preview.rgba[center + 2] > 200 && output_preview.rgba[center] < 30,
        "Export did not use the selected synchronized screen"
    );
    let mut portrait = options.clone();
    portrait.canvas = Canvas::Portrait;
    portrait.height = 480;
    portrait.output = root.join("portrait.mp4");
    media::export(&ffmpeg, &clip, &portrait, |_| {})?;
    let info = media::info(&ffmpeg, &portrait.output)?;
    anyhow::ensure!(
        (info.width, info.height) == (270, 480),
        "Portrait canvas size was incorrect"
    );
    let original = root.join("original-quality.mp4");
    media::save_original(&ffmpeg, &clip, 0, &[1., 0.], false, &original)?;
    anyhow::ensure!(
        packet_hashes(&ffmpeg, &primary)? == packet_hashes(&ffmpeg, &original)?,
        "Original-quality save changed the recorded video packets"
    );
    let alternate_original = root.join("alternate-original.mp4");
    media::save_original(&ffmpeg, &clip, 1, &[1., 1.], true, &alternate_original)?;
    anyhow::ensure!(
        packet_hashes(&ffmpeg, &alternate)? == packet_hashes(&ffmpeg, &alternate_original)?,
        "Alternate original save changed the recorded video"
    );
    let mut project = EditProject::for_clip(&clip);
    project.video_index = 1;
    project.start = 1.;
    project.end = 6.;
    project.gains = vec![1., 0.];
    project.save(&clip)?;
    let restored = EditProject::for_clip(&clip);
    anyhow::ensure!(
        restored.video_index == 1
            && restored.start == 1.
            && restored.end == 6.
            && restored.gains == vec![1., 0.],
        "Editor project did not restore source, audio and trim choices"
    );
    anyhow::ensure!(
        project.remove_video(1, 2) && project.video_index == 0,
        "Removing a selected source did not select the remaining screen"
    );
    anyhow::ensure!(
        !project.remove_video(0, 2),
        "Removed the last usable screen"
    );
    project.save(&clip)?;
    let restored = EditProject::for_clip(&clip);
    anyhow::ensure!(
        restored.video_index == 0 && restored.removed_videos == vec![1],
        "Source removals did not persist"
    );
    project.removed_videos.clear();
    anyhow::ensure!(
        fs::read(&primary)? == original_bytes,
        "Editing changed the source recording"
    );
    crate::file_drag::validate_file_payload(&options.output)?;
    let player = Playback::start(
        &ffmpeg,
        PlaybackSpec {
            audio_edits: vec![],
            video: selected.clone(),
            info: media::info(&ffmpeg, &selected.file)?,
            audio: clip.audio.clone(),
            gains: vec![0., 0.],
            position: 1.,
            end: 2.2,
            muted: true,
        },
    )?;
    let began = std::time::Instant::now();
    let mut saw_frame = false;
    while !player.finished.load(Ordering::Relaxed) && began.elapsed() < Duration::from_secs(6) {
        if let Some(frame) = player.latest.lock().unwrap().as_ref() {
            saw_frame = true;
            anyhow::ensure!(
                frame.position >= 1. && frame.position < 2.3,
                "Inline playback clock was wrong"
            );
        }
        thread::sleep(Duration::from_millis(20));
    }
    anyhow::ensure!(
        saw_frame && player.finished.load(Ordering::Relaxed),
        "Inline playback did not render and finish"
    );
    drop(player);
    let audio_player = Playback::start(
        &ffmpeg,
        PlaybackSpec {
            audio_edits: vec![],
            video: selected.clone(),
            info: media::info(&ffmpeg, &selected.file)?,
            audio: clip.audio.clone(),
            gains: vec![0.02, 0.],
            position: 1.,
            end: 2.2,
            muted: false,
        },
    )?;
    let began = std::time::Instant::now();
    while !audio_player.finished.load(Ordering::Relaxed) && began.elapsed() < Duration::from_secs(6)
    {
        thread::sleep(Duration::from_millis(20));
    }
    if let Some(error) = audio_player.error.lock().unwrap().as_ref() {
        anyhow::bail!("Inline audio preview failed: {error}");
    }
    anyhow::ensure!(
        audio_player.rendered_audio_frames() > 36000,
        "Inline preview did not render its selected audio track ({} frames)",
        audio_player.rendered_audio_frames()
    );
    drop(audio_player);
    validate_track_edits(&ffmpeg, &clip, &root)?;
    project.video_index = 0;
    project.start = 1.25;
    project.end = 6.75;
    project.max_mb = Some(10.);
    project.gains = vec![1., 0.7];
    project.last_output = Some(options.output.clone());
    project.save(&clip)?;
    let performance = crate::editor::benchmark(
        clip.clone(),
        &Settings {
            output_dir: root.clone(),
            ..Default::default()
        },
    )?;
    fs::write(root.join("performance.txt"), &performance)?;
    println!("{performance}");
    fs::write(
        root.join("PASS.txt"),
        "PASS\nTwo video sources with different start offsets\nSelected-source preview and export alignment\nStrict 700000-byte export cap\nPortrait 270x480 canvas\nOriginal-quality saves preserve exact video packet hashes\nAudio waveform generation\nEdit project source/audio/trim persistence\nSource removal persists and keeps one usable screen\nOriginal recording unchanged\nWindows file drag data object advertises a real file\nInline video playback renders and finishes\nSelected audio renders through the native Windows audio device\n",
    )?;
    println!("PASS: {}", root.display());
    Ok(())
}

fn validate_track_edits(
    ffmpeg: &std::path::Path,
    clip: &Clip,
    root: &std::path::Path,
) -> Result<()> {
    use crate::model::{EditProject, EditSegment, TrackEdit};
    let mut project = EditProject::for_clip(clip);
    project.removed_videos.clear();
    project.video_index = 1;
    project.video_edits[0] = TrackEdit::single(0., 8.);
    project.video_edits[1] = TrackEdit {
        segments: vec![
            EditSegment {
                start: 0.5,
                end: 2.,
            },
            EditSegment {
                start: 4.,
                end: 6.5,
            },
        ],
    };
    project.audio_edits[0] = TrackEdit::single(1., 5.);
    project.audio_edits[1] = TrackEdit { segments: vec![] };
    project.gains = vec![1., 1.];
    project.separate_tracks = true;
    project.height = 360;
    project.fps = 30;
    project.max_mb = Some(0.6);
    project.sync_video_range();
    project.save(clip)?;
    let restored = EditProject::for_clip(clip);
    anyhow::ensure!(
        restored.video_edits == project.video_edits && restored.audio_edits == project.audio_edits,
        "Independent cuts and trims did not persist"
    );
    let output = root.join("independent-track-cuts.mp4");
    crate::edit_render::export(ffmpeg, clip, &restored, &output, |s| println!("{s}"))?;
    anyhow::ensure!(
        (media::duration(ffmpeg, &output)? - 4.).abs() < 0.12
            && fs::metadata(&output)?.len() <= 600_000,
        "Edited duration or export size is incorrect"
    );
    anyhow::ensure!(
        audio_stream_count(ffmpeg, &output)? == 2,
        "Independent audio tracks were lost"
    );
    let mut reusable = restored.clone();
    reusable.remember_output(reusable.render_signature(clip, false)?, &output)?;
    reusable.save(clip)?;
    let before = fs::metadata(&output)?.modified()?;
    let ctx = eframe::egui::Context::default();
    let mut editor = crate::editor::ClipEditor::new(
        clip.clone(),
        &Settings {
            output_dir: root.to_path_buf(),
            ..Default::default()
        },
        &ctx,
    )?;
    anyhow::ensure!(
        editor.reopen_cached_export(false)
            && !editor.busy
            && editor.completed_output.take() == Some(output.clone()),
        "Unchanged export did not reopen its share popup"
    );
    anyhow::ensure!(
        fs::metadata(&output)?.modified()? == before,
        "Reopening an export rewrote the output file"
    );
    editor.project.gains[0] = 0.25;
    anyhow::ensure!(
        !editor.reopen_cached_export(false),
        "Changed audio incorrectly reused an older export"
    );
    drop(editor);
    println!("PASS: unchanged export reopened without encoding; changed edits invalidate reuse");
    let rms = |track: usize, start: f64| -> Result<f64> {
        let bytes = media::command(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(&output)
            .args([
                "-map",
                &format!("0:a:{track}"),
                "-ss",
                &start.to_string(),
                "-t",
                "0.18",
                "-ac",
                "1",
                "-ar",
                "48000",
                "-f",
                "f32le",
                "pipe:1",
            ])
            .output()?;
        anyhow::ensure!(
            bytes.status.success() && !bytes.stdout.is_empty(),
            "Could not decode edited audio"
        );
        let sum: f64 = bytes
            .stdout
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b) as f64)
            .map(|s| s * s)
            .sum();
        Ok((sum / (bytes.stdout.len() / 4) as f64).sqrt())
    };
    anyhow::ensure!(
        rms(0, 0.1)? < 0.003
            && rms(0, 0.7)? > 0.03
            && rms(0, 2.0)? > 0.03
            && rms(0, 3.4)? < 0.003
            && rms(1, 1.)? < 0.003,
        "Audio trims/gaps shifted or leaked across video cuts"
    );
    let video = crate::model::VideoTrack {
        file: output,
        offset: 0.,
        ..clip.video_track(1)?
    };
    for position in [0.1, 2.1] {
        let frame = crate::playback::still(ffmpeg, &video, position)?;
        let center = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
        anyhow::ensure!(
            frame.rgba[center + 2] > 200 && frame.rgba[center] < 30,
            "Cut export used the wrong screen or source offset"
        );
    }
    fs::write(
        root.join("track-edits-PASS.txt"),
        "PASS\nIndependent video and audio edits persist\nCuts join the selected screen's pieces into a four-second export\nAudio retains source sync and silence across trims and video cuts\nOther screen unchanged\n600000-byte cap retained\n",
    )?;
    Ok(())
}
