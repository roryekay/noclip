//! Render a screen's kept pieces while keeping independent audio edits aligned.
use crate::{
    media,
    model::{Clip, EditProject, ExportOptions, TrackEdit},
};
use anyhow::{Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn audio_gate(edit: &TrackEdit, origin: f64) -> String {
    if edit.segments.is_empty() {
        return "volume=0".into();
    }
    let ranges = edit
        .segments
        .iter()
        .map(|s| format!("gte(t,{:.9})*lt(t,{:.9})", s.start - origin, s.end - origin))
        .collect::<Vec<_>>()
        .join("+");
    format!("volume=0:enable='not({ranges})'")
}

fn video_graph(clip: &Clip, project: &EditProject, options: &ExportOptions) -> Result<String> {
    let video = clip.video_track(project.video_index)?;
    let segments = &project.video_edits[project.video_index].segments;
    let count = segments.len();
    anyhow::ensure!(count > 0, "Keep at least one video piece");
    let mut graph = format!("[0:v]split={count}");
    for index in 0..count {
        graph.push_str(&format!("[vin{index}]"));
    }
    graph.push(';');
    for (index, segment) in segments.iter().enumerate() {
        graph.push_str(&format!(
            "[vin{index}]trim=start={:.9}:end={:.9},setpts=PTS-STARTPTS[v{index}];",
            segment.start + video.offset,
            segment.end + video.offset
        ));
    }
    for index in 0..count {
        graph.push_str(&format!("[v{index}]"));
    }
    graph.push_str(&format!(
        "concat=n={count}:v=1:a=0,{}[vout]",
        media::video_filter(options)
    ));
    Ok(graph)
}

pub fn export(
    ffmpeg: &Path,
    clip: &Clip,
    project: &EditProject,
    output: &Path,
    status: impl Fn(String),
) -> Result<PathBuf> {
    let videos = clip.video_tracks();
    anyhow::ensure!(
        project.video_index < videos.len()
            && !project.removed_videos.contains(&project.video_index),
        "Choose an included screen to export"
    );
    anyhow::ensure!(
        !output.exists()
            && videos.iter().all(|v| v.file != output)
            && clip.audio.iter().all(|a| a.file != output),
        "Choose a new export filename"
    );
    let video = &videos[project.video_index];
    let segments = &project.video_edits[project.video_index].segments;
    let seconds = project.video_edits[project.video_index].duration();
    anyhow::ensure!(
        seconds > 0.04
            && segments.iter().all(|s| s.start.is_finite()
                && s.end.is_finite()
                && s.start >= 0.
                && s.end <= clip.duration + 0.001
                && s.end > s.start),
        "Invalid track trim"
    );
    let selected: Vec<_> = clip
        .audio
        .iter()
        .enumerate()
        .filter(|(i, _)| project.gains.get(*i).copied().unwrap_or(0.) > 0.)
        .collect();
    let streams = if project.separate_tracks {
        selected.len()
    } else {
        usize::from(!selected.is_empty())
    };
    let mut bitrate = if let Some(max) = project.max_mb {
        media::video_budget(seconds, max, streams)?
    } else {
        12_000_000
    };
    fs::create_dir_all(output.parent().context("Choose an export folder")?)?;
    let temporary = output.with_extension("edit-partial.mp4");
    anyhow::ensure!(
        !temporary.exists(),
        "An unfinished export already exists at this destination"
    );
    let passlog = temporary.with_extension("pass");
    let options = ExportOptions {
        start: 0.,
        end: seconds,
        max_mb: project.max_mb,
        height: project.height,
        fps: project.fps,
        gains: project.gains.clone(),
        separate_tracks: project.separate_tracks,
        output: output.to_path_buf(),
        video_index: project.video_index,
        canvas: project.canvas,
    };
    let video_filter = video_graph(clip, project, &options)?;
    let mut graph = video_filter.clone();
    for (input, (original, _)) in selected.iter().enumerate() {
        let edit = project
            .audio_edits
            .get(*original)
            .context("Missing audio track edit")?;
        let count = segments.len();
        graph.push_str(&format!(
            ";[{}:a]apad,{},asplit={count}",
            input + 1,
            audio_gate(edit, 0.)
        ));
        for piece in 0..count {
            graph.push_str(&format!("[ain{input}_{piece}]"));
        }
        graph.push(';');
        for (piece, segment) in segments.iter().enumerate() {
            graph.push_str(&format!("[ain{input}_{piece}]atrim=start={:.9}:end={:.9},asetpts=PTS-STARTPTS[ap{input}_{piece}];",segment.start,segment.end));
        }
        for piece in 0..count {
            graph.push_str(&format!("[ap{input}_{piece}]"));
        }
        graph.push_str(&format!(
            "concat=n={count}:v=0:a=1,volume={}[a{input}]",
            project.gains[*original]
        ));
    }
    if !project.separate_tracks && !selected.is_empty() {
        graph.push(';');
        for input in 0..selected.len() {
            graph.push_str(&format!("[a{input}]"));
        }
        graph.push_str(&format!(
            "amix=inputs={}:duration=longest:normalize=0,alimiter=limit=0.95:latency=1[mix]",
            selected.len()
        ));
    }
    let result = (|| -> Result<()> {
        for attempt in 1..=3 {
            status(format!(
                "Analyzing {} screen pieces / attempt {attempt}",
                segments.len()
            ));
            let mut first = media::command(ffmpeg);
            first
                .args([
                    "-y",
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-filter_complex_threads",
                    "1",
                    "-i",
                ])
                .arg(&video.file)
                .args([
                    "-filter_complex",
                    &video_filter,
                    "-map",
                    "[vout]",
                    "-an",
                    "-t",
                    &seconds.to_string(),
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
            media::run(&mut first)?;
            status("Encoding screen cuts and independent audio edits".into());
            let mut second = media::command(ffmpeg);
            second
                .args([
                    "-y",
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-filter_complex_threads",
                    "1",
                    "-i",
                ])
                .arg(&video.file);
            for (_, audio) in &selected {
                second.arg("-i").arg(&audio.file);
            }
            second
                .args([
                    "-filter_complex",
                    &graph,
                    "-map",
                    "[vout]",
                    "-t",
                    &seconds.to_string(),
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
            if project.separate_tracks {
                for (input, (_, audio)) in selected.iter().enumerate() {
                    second.args([
                        "-map",
                        &format!("[a{input}]"),
                        &format!("-metadata:s:a:{input}"),
                        &format!("title={}", audio.name),
                    ]);
                }
            } else if !selected.is_empty() {
                second.args(["-map", "[mix]"]);
            }
            if !selected.is_empty() {
                second.args(["-c:a", "aac", "-b:a", "128k"]);
            }
            second.args(["-movflags", "+faststart"]).arg(&temporary);
            media::run(&mut second)?;
            let size = fs::metadata(&temporary)?.len();
            if project
                .max_mb
                .is_none_or(|mb| size as f64 <= mb * 1_000_000.)
            {
                fs::rename(&temporary, output)?;
                return Ok(());
            }
            bitrate = (bitrate as f64 * (project.max_mb.unwrap() * 1_000_000. / size as f64) * 0.9)
                as u64;
        }
        anyhow::bail!("Could not fit the requested size. Increase the limit or shorten the edit.")
    })();
    for suffix in ["-0.log", "-0.log.mbtree"] {
        let _ = fs::remove_file(format!("{}{suffix}", passlog.display()));
    }
    let _ = fs::remove_file(&temporary);
    result?;
    Ok(output.to_path_buf())
}
