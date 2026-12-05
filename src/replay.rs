use crate::{
    audio,
    capture::{Ring, SEGMENT_SECONDS},
    engine::{RecordedSource, Session},
    media,
    model::{AudioTrack, Clip, ClipTracks, VideoTrack, recording_name},
};
use anyhow::{Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

fn freeze_file(source: &Path, destination: &Path) -> Result<()> {
    if fs::hard_link(source, destination).is_err() {
        fs::copy(source, destination)?;
    }
    Ok(())
}

struct Plan<'a> {
    source: &'a RecordedSource,
    epoch: Instant,
    files: Vec<(u64, PathBuf)>,
}

/// Save every available armed video against one common project clock.
pub fn snapshot(session: &Session, source_id: &str) -> Result<Clip> {
    snapshot_selected(session, source_id, None)
}

pub fn snapshot_selected(
    session: &Session,
    source_id: &str,
    selection: Option<&ClipTracks>,
) -> Result<Clip> {
    snapshot_sources(session, source_id, selection, None)
}

pub fn snapshot_group(
    session: &Session,
    source_ids: &[String],
    selection: &ClipTracks,
) -> Result<Clip> {
    anyhow::ensure!(
        !source_ids.is_empty(),
        "Add a display or application to the group first"
    );
    anyhow::ensure!(
        source_ids
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            == source_ids.len(),
        "Remove duplicate video sources from this group"
    );
    for id in source_ids {
        anyhow::ensure!(
            session
                .sources
                .iter()
                .any(|s| &s.source.id == id && !s._worker.is_finished()),
            "A group video source is not recording"
        );
    }
    snapshot_sources(session, &source_ids[0], Some(selection), Some(source_ids))
}

fn snapshot_sources(
    session: &Session,
    source_id: &str,
    selection: Option<&ClipTracks>,
    subset: Option<&[String]>,
) -> Result<Clip> {
    if subset.is_none()
        && let Some(selection) = selection
    {
        for app in &selection.audio_apps {
            anyhow::ensure!(
                session.audio.iter().any(|t| t.device_id.is_none()
                    && &t.name == app
                    && t.ring.epoch.lock().unwrap().is_some()),
                "Audio for {app} is not recording yet. Enable it before starting the replay buffer."
            );
        }
        for mic in &selection.microphones {
            anyhow::ensure!(
                session
                    .audio
                    .iter()
                    .any(|t| t.device_id.as_ref() == Some(mic)
                        && t.ring.epoch.lock().unwrap().is_some()),
                "A microphone selected by this clip bind is not recording yet. Enable it in microphone inputs."
            );
        }
    }
    let triggered = Instant::now();
    let created = chrono::Local::now();
    let primary = session
        .sources
        .iter()
        .find(|s| s.source.id == source_id)
        .context("That source is not being recorded")?;
    let primary_epoch =
        (*primary.ring.epoch.lock().unwrap()).context("Waiting for the first captured frame")?;
    anyhow::ensure!(
        triggered
            .saturating_duration_since(primary_epoch)
            .as_secs_f64()
            >= 2.,
        "Buffer warming up. Wait a few seconds before clipping."
    );
    let mut ordered = vec![primary];
    let requested_start = triggered
        .checked_sub(Duration::from_secs(
            selection.map_or(session.settings.replay_seconds, |s| {
                s.seconds.clamp(1, session.settings.replay_seconds)
            }) as u64,
        ))
        .unwrap_or(primary_epoch)
        .max(primary_epoch);
    let primary_start = primary
        .ring
        .files()
        .first()
        .map_or(requested_start, |(seq, _)| {
            requested_start
                .max(primary_epoch + Duration::from_secs_f64(*seq as f64 * SEGMENT_SECONDS))
        });
    if selection.is_none() {
        ordered.extend(session.sources.iter().filter(|s| s.source.id != source_id));
    } else if let Some(ids) = subset {
        ordered.extend(
            ids.iter()
                .skip(1)
                .filter_map(|id| session.sources.iter().find(|s| &s.source.id == id)),
        );
    }
    let mut plans = Vec::new();
    for source in ordered {
        let Some(epoch) = *source.ring.epoch.lock().unwrap() else {
            continue;
        };
        if source._worker.is_finished() || epoch >= triggered {
            continue;
        }
        // A newly attached source must not shorten the primary source's saved
        // replay. It can still be clipped directly while its buffer warms up.
        if subset.is_none()
            && source.source.id != source_id
            && source.ring.files().first().is_none_or(|(seq, _)| {
                epoch + Duration::from_secs_f64(*seq as f64 * SEGMENT_SECONDS)
                    > primary_start + Duration::from_secs_f64(SEGMENT_SECONDS)
            })
        {
            continue;
        }
        let trigger_segment =
            (triggered.duration_since(epoch).as_secs_f64() / SEGMENT_SECONDS).floor() as u64;
        let complete = loop {
            let mut files = source.ring.files();
            files.pop();
            if files.last().is_some_and(|(seq, _)| *seq >= trigger_segment) {
                break Some(files);
            }
            if source._worker.is_finished() || triggered.elapsed() > Duration::from_secs(8) {
                break None;
            }
            thread::sleep(Duration::from_millis(30));
        };
        if let Some(files) = complete {
            plans.push(Plan {
                source,
                epoch,
                files,
            });
        } else if source.source.id == source_id {
            anyhow::bail!(
                "The selected recorder did not finish its current segment. Lower capture quality or restart recording."
            );
        }
    }
    anyhow::ensure!(
        plans
            .first()
            .is_some_and(|p| p.source.source.id == source_id),
        "The selected video source stopped before it could be clipped"
    );
    anyhow::ensure!(
        subset.is_none_or(|ids| plans.len() == ids.len()),
        "A group source has not finished its replay segment yet. Wait a moment before clipping again."
    );
    let mut start = triggered
        .checked_sub(Duration::from_secs(
            selection.map_or(session.settings.replay_seconds, |s| {
                s.seconds.clamp(1, session.settings.replay_seconds)
            }) as u64,
        ))
        .unwrap_or(primary_epoch);
    for plan in &plans {
        let first = plan
            .files
            .first()
            .context("No completed replay segments")?
            .0;
        start = start.max(plan.epoch + Duration::from_secs_f64(first as f64 * SEGMENT_SECONDS));
    }
    let seconds = triggered.saturating_duration_since(start).as_secs_f64();
    anyhow::ensure!(seconds > 0.05, "No shared recording time is available yet");
    let name = recording_name(&primary.source, &created);
    let id = format!("{}-{:03}", name, created.timestamp_subsec_millis());
    let directory = session.settings.output_dir.join("Clips").join(&id);
    fs::create_dir_all(&directory)?;
    let work = directory.join("work");
    fs::create_dir_all(&work)?;
    let mut frozen_videos = Vec::new();
    for (index, plan) in plans.iter().enumerate() {
        let _guard = plan.source.ring.io.lock().unwrap();
        let first_needed =
            (start.duration_since(plan.epoch).as_secs_f64() / SEGMENT_SECONDS).floor() as u64;
        let last_needed =
            (triggered.duration_since(plan.epoch).as_secs_f64() / SEGMENT_SECONDS).floor() as u64;
        let parts_dir = work.join(format!("video-{index:02}"));
        fs::create_dir_all(&parts_dir)?;
        let mut parts = Vec::new();
        for (seq, file) in plan
            .source
            .ring
            .files()
            .into_iter()
            .filter(|(seq, _)| *seq >= first_needed && *seq <= last_needed)
        {
            anyhow::ensure!(
                seq == first_needed + parts.len() as u64,
                "Replay has a missing video segment"
            );
            let destination = parts_dir.join(format!("part-{seq:08}.ts"));
            freeze_file(&file, &destination)?;
            parts.push(destination);
        }
        anyhow::ensure!(
            parts.len() as u64 == last_needed - first_needed + 1,
            "A video segment was not ready"
        );
        let file_start =
            plan.epoch + Duration::from_secs_f64(first_needed as f64 * SEGMENT_SECONDS);
        let offset = start.duration_since(file_start).as_secs_f64();
        frozen_videos.push((parts_dir, parts, offset));
    }
    // Freeze closed audio files before remuxing video, so rolling cleanup cannot remove them.
    let mut frozen_audio = Vec::new();
    for (index, track) in session.audio.iter().enumerate() {
        if subset.is_some() && !track.is_live() {
            continue;
        }
        if selection.is_some_and(|s| !s.includes(&track.name, track.device_id.as_deref())) {
            continue;
        }
        let Some(epoch) = *track.ring.epoch.lock().unwrap() else {
            continue;
        };
        while track.ring.files().last().is_none_or(|(seq, _)| {
            epoch + Duration::from_secs_f64((*seq + 1) as f64 * SEGMENT_SECONDS) < triggered
        }) && triggered.elapsed() < Duration::from_secs(9)
        {
            thread::sleep(Duration::from_millis(20));
        }
        let _guard = track.ring.io.lock().unwrap();
        let frozen = Ring::new(
            work.join(format!("audio-{index:02}")),
            "wav",
            session.settings.replay_seconds,
        )?;
        *frozen.epoch.lock().unwrap() = Some(epoch);
        for (seq, file) in track.ring.files() {
            let file_start = epoch + Duration::from_secs_f64(seq as f64 * SEGMENT_SECONDS);
            if file_start >= triggered
                || file_start + Duration::from_secs_f64(SEGMENT_SECONDS) <= start
            {
                continue;
            }
            freeze_file(&file, &frozen.dir.join(file.file_name().unwrap()))?;
        }
        frozen_audio.push((track.name.clone(), frozen));
    }
    let mut videos = Vec::new();
    for (index, (plan, (parts_dir, parts, offset))) in plans.iter().zip(frozen_videos).enumerate() {
        let destination = if index == 0 {
            directory.clone()
        } else {
            directory.join("sources").join(format!("{index:02}"))
        };
        fs::create_dir_all(&destination)?;
        let video = destination.join(format!(
            "{}.mp4",
            recording_name(&plan.source.source, &created)
        ));
        media::concat(&session.ffmpeg, &parts, &video, seconds + offset)?;
        let thumbnail = destination.join("thumbnail.jpg");
        media::thumbnail(&session.ffmpeg, &video, offset, &thumbnail)?;
        let duration = media::duration(&session.ffmpeg, &video).unwrap_or(seconds + offset);
        videos.push(VideoTrack {
            name: plan.source.source.name.clone(),
            file: video,
            offset,
            duration,
            fps: plan.source.profile.fps,
            thumbnail,
        });
        for file in parts {
            let _ = fs::remove_file(file);
        }
        let _ = fs::remove_dir(parts_dir);
    }
    let mut tracks = Vec::new();
    for (index, (name, frozen)) in frozen_audio.into_iter().enumerate() {
        let output = directory.join(format!("audio-{index:02}.wav"));
        if audio::snapshot(&frozen, start, seconds, &output)? {
            tracks.push(AudioTrack { name, file: output });
        }
        for (_, file) in frozen.files() {
            let _ = fs::remove_file(file);
        }
        let _ = fs::remove_dir(frozen.dir);
    }
    let first = videos.first().unwrap();
    let clip = Clip {
        id,
        name,
        source: primary.source.name.clone(),
        created: created.to_rfc3339(),
        video: first.file.clone(),
        duration: seconds,
        fps: first.fps,
        audio: tracks,
        thumbnail: first.thumbnail.clone(),
        videos,
        manifest: directory.join("clip.json"),
    };
    clip.save()?;
    let _ = fs::remove_dir(work);
    Ok(clip)
}

pub fn unavailable_group_audio(session: &Session, selection: &ClipTracks) -> Vec<String> {
    let mut missing = vec![];
    for app in &selection.audio_apps {
        if !session.audio.iter().any(|t| {
            t.is_live()
                && t.device_id.is_none()
                && &t.name == app
                && t.ring.epoch.lock().unwrap().is_some()
        }) {
            missing.push(format!("audio for {app}"));
        }
    }
    for mic in &selection.microphones {
        if !session.audio.iter().any(|t| {
            t.is_live()
                && t.device_id.as_ref() == Some(mic)
                && t.ring.epoch.lock().unwrap().is_some()
        }) {
            missing.push(format!(
                "microphone {}",
                session
                    .settings
                    .microphone_names
                    .get(mic)
                    .map_or(mic.as_str(), String::as_str)
            ));
        }
    }
    missing
}
