//! GPU scaling/color conversion followed by bounded asynchronous readback.
//! The callback queues work; a worker maps completed reusable staging textures.
use crate::capture::{FrameFeed, PixelFormat, Pixels};
use anyhow::{Context, Result};
use capture_windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, DXGI_ERROR_WAS_STILL_DRAWING},
        },
    },
    core::Interface,
};
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use windows_capture::frame::Frame;

struct Processor {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    output: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
    inputs: VecDeque<(usize, ID3D11VideoProcessorInputView)>,
}
impl Processor {
    fn new(frame: &Frame, width: u32, height: u32) -> Result<Self> {
        let device: ID3D11VideoDevice = frame.device().cast()?;
        let context: ID3D11VideoContext1 = frame.device_context().cast()?;
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            InputWidth: frame.width(),
            InputHeight: frame.height(),
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            },
            OutputWidth: width,
            OutputHeight: height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        unsafe {
            let enumerator = device.CreateVideoProcessorEnumerator(&desc)?;
            let processor = device.CreateVideoProcessor(&enumerator, 0)?;
            let output = texture(frame.device(), width, height, DXGI_FORMAT_NV12, false)?;
            let mut view = None;
            device.CreateVideoProcessorOutputView(
                &output,
                &enumerator,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut view),
            )?;
            let view = view.context("GPU output view was not created")?;
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamSourceRect(
                &processor,
                0,
                true,
                Some(&RECT {
                    left: 0,
                    top: 0,
                    right: frame.width() as i32,
                    bottom: frame.height() as i32,
                }),
            );
            let destination = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&destination));
            context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&destination));
            context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            Ok(Self {
                device,
                context,
                enumerator,
                processor,
                output,
                view,
                inputs: VecDeque::new(),
            })
        }
    }
    fn submit(&mut self, frame: &Frame) -> Result<()> {
        let key = frame.as_raw_texture().as_raw() as usize;
        let input = if let Some((_, view)) = self.inputs.iter().find(|(k, _)| *k == key) {
            view.clone()
        } else {
            let mut view = None;
            unsafe {
                self.device.CreateVideoProcessorInputView(
                    frame.as_raw_texture(),
                    &self.enumerator,
                    &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    },
                    Some(&mut view),
                )?;
            }
            let view = view.context("GPU input view was not created")?;
            if self.inputs.len() >= 8 {
                self.inputs.pop_front();
            }
            self.inputs.push_back((key, view.clone()));
            view
        };
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(input)),
            ..Default::default()
        };
        let result = unsafe {
            self.context.VideoProcessorBlt(
                &self.processor,
                &self.view,
                0,
                std::slice::from_ref(&stream),
            )
        };
        unsafe {
            ManuallyDrop::drop(&mut stream.pInputSurface);
        }
        result?;
        Ok(())
    }
}

fn texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    staging: bool,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: if staging {
            D3D11_USAGE_STAGING
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: if staging {
            0
        } else {
            D3D11_BIND_RENDER_TARGET.0 as u32
        },
        CPUAccessFlags: if staging {
            D3D11_CPU_ACCESS_READ.0 as u32
        } else {
            0
        },
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
    }
    texture.context("GPU texture was not created")
}

struct State {
    context: ID3D11DeviceContext,
    processor: Option<Processor>,
    staging: Vec<ID3D11Texture2D>,
    pending: VecDeque<usize>,
    input_size: (u32, u32),
    width: u32,
    height: u32,
    format: PixelFormat,
}
impl State {
    fn new(frame: &Frame, size: (u32, u32)) -> Result<Self> {
        let processor = match Processor::new(frame, size.0, size.1) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("GPU conversion unavailable, using compatible readback: {e:#}");
                None
            }
        };
        let (width, height, format, dxgi) = if processor.is_some() {
            (size.0, size.1, PixelFormat::Nv12, DXGI_FORMAT_NV12)
        } else {
            (
                frame.width(),
                frame.height(),
                PixelFormat::Bgra,
                frame.desc().Format,
            )
        };
        let staging = (0..3)
            .map(|_| texture(frame.device(), width, height, dxgi, true))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            context: frame.device_context().clone(),
            processor,
            staging,
            pending: VecDeque::new(),
            input_size: (frame.width(), frame.height()),
            width,
            height,
            format,
        })
    }
    fn submit(&mut self, frame: &Frame) -> Result<()> {
        let Some(slot) = (0..self.staging.len()).find(|i| !self.pending.contains(i)) else {
            return Ok(());
        };
        unsafe {
            if let Some(processor) = &mut self.processor {
                processor.submit(frame)?;
                self.context
                    .CopyResource(&self.staging[slot], &processor.output);
            } else {
                self.context
                    .CopyResource(&self.staging[slot], frame.as_raw_texture());
            }
            self.context.Flush();
        }
        self.pending.push_back(slot);
        Ok(())
    }
    fn read(&mut self, feed: &FrameFeed) -> Result<bool> {
        let Some(&slot) = self.pending.front() else {
            return Ok(false);
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let result = unsafe {
            self.context.Map(
                &self.staging[slot],
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapped),
            )
        };
        if result
            .as_ref()
            .is_err_and(|e| e.code() == DXGI_ERROR_WAS_STILL_DRAWING)
        {
            return Ok(false);
        }
        result?;
        let rows = if self.format == PixelFormat::Nv12 {
            self.height as usize * 3 / 2
        } else {
            self.height as usize
        };
        let row_bytes = self.width as usize
            * if self.format == PixelFormat::Nv12 {
                1
            } else {
                4
            };
        if (mapped.RowPitch as usize) < row_bytes || mapped.pData.is_null() {
            unsafe { self.context.Unmap(&self.staging[slot], 0) };
            anyhow::bail!("Invalid GPU readback layout");
        }
        let length = row_bytes * rows;
        let mut latest = feed.lock().unwrap();
        let old = latest.take();
        let mut bytes = old
            .and_then(|p| Arc::try_unwrap(p.bytes).ok())
            .unwrap_or_default();
        bytes.resize(length, 0);
        unsafe {
            for row in 0..rows {
                std::ptr::copy_nonoverlapping(
                    (mapped.pData as *const u8).add(row * mapped.RowPitch as usize),
                    bytes.as_mut_ptr().add(row * row_bytes),
                    row_bytes,
                );
            }
            self.context.Unmap(&self.staging[slot], 0);
        }
        self.pending.pop_front();
        *latest = Some(Pixels {
            bytes: Arc::new(bytes),
            width: self.width,
            height: self.height,
            format: self.format,
        });
        Ok(true)
    }
}

pub struct GpuCapture {
    shared: Arc<(Mutex<State>, Condvar)>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    size: (u32, u32),
}
impl GpuCapture {
    pub fn new(
        frame: &Frame,
        target_height: u32,
        feed: FrameFeed,
        recording_stop: Arc<AtomicBool>,
        report: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Self> {
        let height = frame.height().min(target_height).max(2) / 2 * 2;
        let width = ((frame.width() as f64 * height as f64 / frame.height().max(1) as f64 / 2.)
            .round() as u32
            * 2)
        .max(2);
        let size = (width, height);
        let shared = Arc::new((Mutex::new(State::new(frame, size)?), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let reader = shared.clone();
        let worker = thread::spawn(move || {
            loop {
                if stopped.load(Ordering::Relaxed) || recording_stop.load(Ordering::Relaxed) {
                    break;
                }
                let mut state = reader.0.lock().unwrap();
                if state.pending.is_empty() {
                    drop(
                        reader
                            .1
                            .wait_timeout(state, Duration::from_millis(100))
                            .unwrap(),
                    );
                    continue;
                }
                match state.read(&feed) {
                    Ok(true) => {}
                    Ok(false) => {
                        drop(state);
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => {
                        report(format!("GPU readback: {error:#}"));
                        recording_stop.store(true, Ordering::Relaxed);
                        break;
                    }
                }
            }
        });
        Ok(Self {
            shared,
            stop,
            worker: Some(worker),
            size,
        })
    }
    pub fn submit(&mut self, frame: &Frame) -> Result<()> {
        let mut state = self.shared.0.lock().unwrap();
        if state.input_size != (frame.width(), frame.height()) {
            *state = State::new(frame, self.size)?;
        }
        state.submit(frame)?;
        self.shared.1.notify_one();
        Ok(())
    }
}
impl Drop for GpuCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.shared.1.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
