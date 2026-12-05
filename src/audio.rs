use crate::capture::{Ring, SEGMENT_SECONDS};
use anyhow::{Context, Result};
use std::{
    collections::VecDeque,
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    thread,
    time::Instant,
};
use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};

const RATE: u32 = 48000;
const CHANNELS: u16 = 2;
const SAMPLES_PER_SEGMENT: usize = RATE as usize * CHANNELS as usize * 2;

pub struct AudioWorker {
    pub stop: Arc<AtomicBool>,
    pub level: Arc<AtomicU32>,
    pub received_frames: Arc<AtomicU64>,
    handle: Option<thread::JoinHandle<()>>,
}
impl AudioWorker {
    pub fn is_finished(&self) -> bool {
        self.handle.as_ref().is_none_or(|h| h.is_finished())
    }
}

#[derive(Clone, Debug)]
pub struct Microphone {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Clone, Debug)]
pub struct MicrophoneStatus {
    pub id: String,
    pub level: f32,
    pub live: bool,
}

pub fn microphones() -> Result<Vec<Microphone>> {
    thread::spawn(|| -> Result<Vec<Microphone>> {
        wasapi::initialize_mta().ok()?;
        let result = (|| -> Result<Vec<Microphone>> {
            let enumerator = wasapi::DeviceEnumerator::new()?;
            let default = enumerator
                .get_default_device(Direction::Capture)
                .and_then(|d| d.get_id())
                .ok();
            let mut devices = vec![];
            for device in &enumerator.get_device_collection(Direction::Capture)? {
                let device = device?;
                let id = device.get_id()?;
                devices.push(Microphone {
                    is_default: default.as_ref() == Some(&id),
                    id,
                    name: device.get_friendlyname()?,
                });
            }
            devices.sort_by(|a, b| {
                b.is_default
                    .cmp(&a.is_default)
                    .then_with(|| a.name.cmp(&b.name))
            });
            Ok(devices)
        })();
        unsafe {
            wasapi::deinitialize();
        }
        result
    })
    .join()
    .map_err(|_| anyhow::anyhow!("Microphone enumeration failed"))?
}

enum Input {
    Application(u32),
    Microphone(String),
}

pub fn selected_microphones(
    available: Vec<Microphone>,
    selected: &[String],
    all: bool,
) -> Vec<Microphone> {
    available
        .into_iter()
        .filter(|d| all || selected.contains(&d.id))
        .collect()
}
impl Drop for AudioWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

pub fn start(
    pid: u32,
    name: String,
    ring: Ring,
    report: Arc<dyn Fn(String) + Send + Sync>,
) -> AudioWorker {
    start_input(Input::Application(pid), name, ring, report)
}

pub fn start_microphone(
    id: String,
    name: String,
    ring: Ring,
    report: Arc<dyn Fn(String) + Send + Sync>,
) -> AudioWorker {
    start_input(Input::Microphone(id), name, ring, report)
}

fn start_input(
    input: Input,
    name: String,
    ring: Ring,
    report: Arc<dyn Fn(String) + Send + Sync>,
) -> AudioWorker {
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let level = Arc::new(AtomicU32::new(0));
    let meter = level.clone();
    let received_frames = Arc::new(AtomicU64::new(0));
    let received = received_frames.clone();
    let handle = thread::spawn(move || {
        if let Err(e) = record(input, &ring, stopped, meter, received) {
            report(format!("Audio · {name}: {e:#}"));
        }
    });
    AudioWorker {
        stop,
        level,
        received_frames,
        handle: Some(handle),
    }
}

fn record(
    input: Input,
    ring: &Ring,
    stop: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    received: Arc<AtomicU64>,
) -> Result<()> {
    wasapi::initialize_mta().ok()?;
    let result = (|| -> Result<()> {
        let (mut client, channels) = match input {
            Input::Application(pid) => (
                AudioClient::new_application_loopback_client(pid, true)?,
                2usize,
            ),
            Input::Microphone(id) => {
                let device = wasapi::DeviceEnumerator::new()?
                    .get_device(&id)
                    .context("The selected microphone is disconnected or unavailable")?;
                let client = device.get_iaudioclient()?;
                let channels = client.get_mixformat()?.get_nchannels().max(1) as usize;
                (client, channels)
            }
        };
        let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, channels, None);
        client.initialize_client(
            &format,
            Direction::Capture,
            StreamMode::EventsShared {
                autoconvert: true,
                buffer_duration_hns: 0,
            },
            None,
        )?;
        let event = client.set_get_eventhandle()?;
        let capture = client.get_audiocaptureclient()?;
        client.start_stream()?;
        let epoch = Instant::now();
        *ring.epoch.lock().unwrap() = Some(epoch);
        let mut queue = VecDeque::<u8>::new();
        let mut samples = Vec::<f32>::with_capacity(SAMPLES_PER_SEGMENT);
        let mut total_frames = 0usize;
        let mut segment = 0u64;
        let recording = (|| -> Result<()> {
            while !stop.load(Ordering::Relaxed) {
                let _ = event.wait_for_event(20);
                while capture.get_next_packet_size()?.unwrap_or(0) > 0 {
                    let before = queue.len();
                    capture.read_from_device_to_deque(&mut queue)?;
                    received.fetch_add(
                        ((queue.len() - before) / (channels * 4)) as u64,
                        Ordering::Relaxed,
                    );
                }
                // A small scheduling cushion keeps silent periods on the same wall clock as video.
                let elapsed_frames =
                    (epoch.elapsed().as_secs_f64().saturating_sub_f64(0.04) * RATE as f64) as usize;
                let mut peak = 0_f32;
                while total_frames < elapsed_frames {
                    let stereo = read_stereo_frame(&mut queue, channels);
                    peak = peak.max(stereo[0].abs()).max(stereo[1].abs());
                    samples.extend_from_slice(&stereo);
                    total_frames += 1;
                    if samples.len() == SAMPLES_PER_SEGMENT {
                        let temporary = ring.dir.join(format!("seg-{segment:08}.partial"));
                        write_wav(&temporary, &samples)?;
                        {
                            let _lock = ring.io.lock().unwrap();
                            fs::rename(temporary, ring.dir.join(format!("seg-{segment:08}.wav")))?;
                        }
                        samples.clear();
                        segment += 1;
                        ring.prune();
                    }
                }
                let old = f32::from_bits(level.load(Ordering::Relaxed));
                level.store(peak.max(old * 0.85).min(1.).to_bits(), Ordering::Relaxed);
                // A bounded queue protects memory if a driver sends an unexpected burst.
                let max = RATE as usize * channels * 4;
                if queue.len() > max {
                    queue.drain(..queue.len() - max);
                }
            }
            Ok(())
        })();
        let _ = client.stop_stream();
        recording
    })();
    unsafe {
        wasapi::deinitialize();
    }
    result
}

// Kept explicit rather than relying on nightly float helpers.
fn read_stereo_frame(queue: &mut VecDeque<u8>, channels: usize) -> [f32; 2] {
    if queue.len() < channels * 4 {
        return [0., 0.];
    }
    let mut stereo = [0.; 2];
    for channel in 0..channels {
        let bytes = [
            queue.pop_front().unwrap(),
            queue.pop_front().unwrap(),
            queue.pop_front().unwrap(),
            queue.pop_front().unwrap(),
        ];
        let sample = f32::from_le_bytes(bytes);
        if let Some(value) = stereo.get_mut(channel) {
            *value = if sample.is_finite() { sample } else { 0. };
        }
    }
    if channels == 1 {
        stereo[1] = stereo[0];
    }
    stereo
}

trait SaturatingFloat {
    fn saturating_sub_f64(self, rhs: f64) -> f64;
}
impl SaturatingFloat for f64 {
    fn saturating_sub_f64(self, rhs: f64) -> f64 {
        (self - rhs).max(0.)
    }
}

pub fn write_wav(path: &Path, samples: &[f32]) -> Result<()> {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: CHANNELS,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for &sample in samples {
        writer.write_sample(sample)?;
    }
    writer.finalize()?;
    Ok(())
}

/// Create an aligned, immutable track; silence fills startup and missing packets.
pub fn snapshot(ring: &Ring, clip_start: Instant, seconds: f64, output: &Path) -> Result<bool> {
    let _lock = ring.io.lock().unwrap();
    let Some(epoch) = *ring.epoch.lock().unwrap() else {
        return Ok(false);
    };
    let offset = if clip_start >= epoch {
        clip_start.duration_since(epoch).as_secs_f64()
    } else {
        -epoch.duration_since(clip_start).as_secs_f64()
    };
    let length = (seconds * RATE as f64).round() as usize * CHANNELS as usize;
    let mut samples = vec![0_f32; length];
    let mut found = false;
    for (seq, path) in ring.files() {
        let begin = seq as f64 * SEGMENT_SECONDS - offset;
        if begin >= seconds || begin + SEGMENT_SECONDS <= 0. {
            continue;
        }
        let reader = hound::WavReader::open(path)?;
        let destination = (begin * RATE as f64).round() as i64 * CHANNELS as i64;
        for (i, sample) in reader.into_samples::<f32>().enumerate() {
            let dest = destination + i as i64;
            if dest >= 0 && (dest as usize) < length {
                samples[dest as usize] = sample?;
                found = true;
            }
        }
    }
    if found {
        write_wav(output, &samples)?;
    }
    Ok(found)
}

pub fn same_app_root(pid: u32, system: &sysinfo::System) -> u32 {
    let mut current = sysinfo::Pid::from_u32(pid);
    for _ in 0..20 {
        let Some(process) = system.process(current) else {
            break;
        };
        let Some(parent_id) = process.parent() else {
            break;
        };
        let Some(parent) = system.process(parent_id) else {
            break;
        };
        if parent.name() != process.name() {
            break;
        }
        current = parent_id;
    }
    current.as_u32()
}

pub fn app_audio_sources(
    sources: &[crate::model::Source],
    selected: &[String],
) -> Vec<(u32, String)> {
    let sys = sysinfo::System::new_with_specifics(
        sysinfo::RefreshKind::nothing().with_processes(sysinfo::ProcessRefreshKind::nothing()),
    );
    let mut result = Vec::new();
    for source in sources {
        if !selected.contains(&source.app) {
            continue;
        }
        if let crate::model::SourceKind::Window { pid, .. }
        | crate::model::SourceKind::Audio { pid } = source.kind
        {
            let root = same_app_root(pid, &sys);
            if !result.iter().any(|(id, _)| *id == root) {
                result.push((root, source.app.clone()));
            }
        }
    }
    result
}

pub fn enumerate_apps() -> Vec<(u32, String)> {
    thread::spawn(|| {
        if wasapi::initialize_mta().is_err() {
            return vec![];
        }
        let result = (|| -> Result<Vec<(u32, String)>> {
            let system = sysinfo::System::new_with_specifics(
                sysinfo::RefreshKind::nothing()
                    .with_processes(sysinfo::ProcessRefreshKind::nothing()),
            );
            let enumerator = wasapi::DeviceEnumerator::new()?;
            let mut apps = Vec::new();
            for device in &enumerator.get_device_collection(Direction::Render)? {
                let Ok(device) = device else {
                    continue;
                };
                let Ok(manager) = device.get_iaudiosessionmanager() else {
                    continue;
                };
                let Ok(sessions) = manager.get_audiosessionenumerator() else {
                    continue;
                };
                for control in &sessions {
                    let Ok(control) = control else {
                        continue;
                    };
                    let Ok(pid) = control.get_process_id() else {
                        continue;
                    };
                    if pid == 0 || pid == std::process::id() {
                        continue;
                    }
                    if let Some(process) = system.process(sysinfo::Pid::from_u32(pid)) {
                        let name = process.name().to_string_lossy().to_string();
                        if !apps.iter().any(|(id, _)| *id == pid) {
                            apps.push((pid, name));
                        }
                    }
                }
            }
            Ok(apps)
        })()
        .unwrap_or_default();
        unsafe {
            wasapi::deinitialize();
        }
        result
    })
    .join()
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes(samples: &[f32]) -> VecDeque<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }
    #[test]
    fn mono_and_multichannel_inputs_keep_stereo_frames_aligned() {
        let mut mono = bytes(&[0.25, -0.5]);
        assert_eq!(read_stereo_frame(&mut mono, 1), [0.25, 0.25]);
        assert_eq!(read_stereo_frame(&mut mono, 1), [-0.5, -0.5]);
        let mut multi = bytes(&[0.1, 0.2, 0.9, 0.8, 0.3, 0.4, 0.7, 0.6]);
        assert_eq!(read_stereo_frame(&mut multi, 4), [0.1, 0.2]);
        assert_eq!(read_stereo_frame(&mut multi, 4), [0.3, 0.4]);
        assert!(multi.is_empty());
    }
    #[test]
    fn microphone_selection_uses_ids_despite_duplicate_names_and_default_changes() {
        let devices = vec![
            Microphone {
                id: "usb-a".into(),
                name: "Microphone".into(),
                is_default: false,
            },
            Microphone {
                id: "usb-b".into(),
                name: "Microphone".into(),
                is_default: true,
            },
        ];
        let selected = selected_microphones(devices.clone(), &["usb-a".into()], false);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].id, "usb-a");
        assert_eq!(selected_microphones(devices, &[], true).len(), 2);
    }
}
