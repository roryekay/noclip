//! A short, click-through recording indicator. Four thin native windows leave
//! the source's content uncovered and are excluded from Windows capture.
use crate::{
    capture,
    model::{Source, SourceKind},
};
use anyhow::{Context, Result};
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{
                GetDC, GetMonitorInfoW, GetPixel, GetStockObject, HBRUSH, HMONITOR, MONITORINFO,
                ReleaseDC, UpdateWindow, WHITE_BRUSH,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

const FLASH_TIME: Duration = Duration::from_secs(1);
const THICKNESS: i32 = 3;

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn register_class() -> Result<()> {
    static CLASS: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    CLASS
        .get_or_init(|| {
            (|| -> Result<()> {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(window_proc),
                    hInstance: unsafe { GetModuleHandleW(None)? }.into(),
                    hbrBackground: HBRUSH(unsafe { GetStockObject(WHITE_BRUSH) }.0),
                    lpszClassName: w!("NOCLIP_RECORDING_FLASH"),
                    ..Default::default()
                };
                anyhow::ensure!(
                    unsafe { RegisterClassW(&class) } != 0,
                    "Could not register the recording indicator"
                );
                Ok(())
            })()
            .map_err(|e| format!("{e:#}"))
        })
        .clone()
        .map_err(anyhow::Error::msg)
}

struct Border {
    windows: Vec<HWND>,
}
impl Border {
    fn new(rect: RECT) -> Result<Self> {
        register_class()?;
        let mut border = Self { windows: vec![] };
        for _ in 0..4 {
            let window = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE
                        | WS_EX_TRANSPARENT
                        | WS_EX_LAYERED,
                    w!("NOCLIP_RECORDING_FLASH"),
                    w!("NOCLIP recording start"),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    Some(GetModuleHandleW(None)?.into()),
                    None,
                )?
            };
            border.windows.push(window);
            unsafe {
                SetLayeredWindowAttributes(window, Default::default(), 255, LWA_ALPHA)?;
                SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE)?;
            }
        }
        border.position(rect)?;
        Ok(border)
    }
    fn position(&self, rect: RECT) -> Result<()> {
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let t = THICKNESS.min(width / 2).min(height / 2).max(1);
        for (&window, (x, y, width, height)) in self.windows.iter().zip([
            (rect.left, rect.top, width, t),
            (rect.left, rect.bottom - t, width, t),
            (rect.left, rect.top + t, t, height - 2 * t),
            (rect.right - t, rect.top + t, t, height - 2 * t),
        ]) {
            unsafe {
                SetWindowPos(
                    window,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )?;
                let _ = UpdateWindow(window);
            }
        }
        Ok(())
    }
    fn pump(&self) {
        unsafe {
            let mut message = MSG::default();
            for &window in &self.windows {
                while PeekMessageW(&mut message, Some(window), 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
    }
}
impl Drop for Border {
    fn drop(&mut self) {
        for window in self.windows.drain(..) {
            unsafe {
                let _ = DestroyWindow(window);
            }
        }
    }
}

fn bounds(source: &Source) -> Result<RECT> {
    let mut rect = RECT::default();
    match &source.kind {
        SourceKind::Window { hwnd, .. } => unsafe {
            let window = HWND(*hwnd as *mut _);
            anyhow::ensure!(
                !IsIconic(window).as_bool() && IsWindowVisible(window).as_bool(),
                "Window is minimized or hidden"
            );
            if DwmGetWindowAttribute(
                window,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
            .is_err()
            {
                GetWindowRect(window, &mut rect)?;
            }
        },
        SourceKind::Monitor { index, device } => unsafe {
            let monitor = capture::resolve_monitor(*index, device)?;
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            anyhow::ensure!(
                GetMonitorInfoW(HMONITOR(monitor.as_raw_hmonitor()), &mut info).as_bool(),
                "Could not locate the display"
            );
            rect = info.rcMonitor;
        },
        SourceKind::Audio { .. } => anyhow::bail!("Audio has no screen border"),
    }
    anyhow::ensure!(
        rect.right > rect.left + 2 && rect.bottom > rect.top + 2,
        "Source has no visible area"
    );
    Ok(rect)
}

pub fn start(source: Source, stop: Arc<AtomicBool>) {
    thread::spawn(move || {
        let _ = run(&source, &stop, false);
    });
}

fn run(source: &Source, stop: &AtomicBool, verify: bool) -> Result<Duration> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Duration::ZERO);
    }
    let foreground = unsafe { GetForegroundWindow() };
    let border = Border::new(bounds(source)?)?;
    let windows = border.windows.clone();
    let started = Instant::now();
    if verify {
        border.pump();
        for &window in &windows {
            let mut affinity = 0;
            unsafe {
                GetWindowDisplayAffinity(window, &mut affinity)?;
                anyhow::ensure!(
                    affinity == WDA_EXCLUDEFROMCAPTURE.0,
                    "Flash could be captured"
                );
                let dc = GetDC(Some(window));
                let color = GetPixel(dc, 0, 0);
                let _ = ReleaseDC(Some(window), dc);
                anyhow::ensure!(
                    color.0 == 0x00ff_ffff,
                    "Flash was not painted white ({:x})",
                    color.0
                );
                let style = WINDOW_EX_STYLE(GetWindowLongW(window, GWL_EXSTYLE) as u32);
                anyhow::ensure!(
                    style.contains(WS_EX_TRANSPARENT | WS_EX_NOACTIVATE),
                    "Flash could intercept input"
                );
            }
        }
        anyhow::ensure!(
            unsafe { GetForegroundWindow() } == foreground,
            "Flash stole focus"
        );
    }
    let mut rect = bounds(source)?;
    while !stop.load(Ordering::Relaxed) && started.elapsed() < FLASH_TIME {
        border.pump();
        let Ok(current) = bounds(source) else { break };
        if current != rect {
            border.position(current)?;
            rect = current;
        }
        thread::sleep(
            (FLASH_TIME - started.elapsed().min(FLASH_TIME)).min(Duration::from_millis(16)),
        );
    }
    drop(border);
    if verify {
        anyhow::ensure!(
            windows
                .iter()
                .all(|&window| !unsafe { IsWindow(Some(window)) }.as_bool()),
            "Flash windows were not removed"
        );
        anyhow::ensure!(
            started.elapsed() >= FLASH_TIME
                && started.elapsed() < FLASH_TIME + Duration::from_millis(250),
            "Flash did not end after one second"
        );
    }
    Ok(started.elapsed())
}

pub fn validate(source: &Source) -> Result<String> {
    let duration =
        run(source, &AtomicBool::new(false), true).context("Validating recording flash")?;
    Ok(format!(
        "White flash removed after {}ms; click-through, no activation, excluded from capture; all overlay windows destroyed.\n",
        duration.as_millis()
    ))
}
