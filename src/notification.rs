//! Small, non-activating native notices, independent of the recorder viewport.
use anyhow::Result;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use std::{
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

const LIFETIME: Duration = Duration::from_secs(3);

struct Notice {
    text: String,
    area: RECT,
    persistent: bool,
}

pub struct Notifications {
    tx: Sender<Notice>,
}
impl Notifications {
    pub fn new() -> Self {
        let (tx, rx) = unbounded();
        thread::spawn(move || worker(rx));
        Self { tx }
    }
    pub fn captured(&self, detail: &str) {
        self.send("clip captured", detail);
    }
    pub fn clipping(&self, detail: &str) {
        self.send("clipping...", detail);
    }
    pub fn failed(&self, detail: &str) {
        self.send("clip failed", detail);
    }
    fn send(&self, title: &str, detail: &str) {
        match work_area() {
            Ok(area) => {
                let detail = detail.replace(['\r', '\n'], " ");
                let _ = self.tx.send(Notice {
                    text: format!("{title}\n{detail}"),
                    area,
                    persistent: title == "clipping...",
                });
            }
            Err(error) => crate::diagnostics::record("notification", &format!("{error:#}")),
        }
    }
}

fn work_area() -> Result<RECT> {
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        anyhow::ensure!(
            GetMonitorInfoW(monitor, &mut info).as_bool(),
            "No notification display"
        );
        Ok(info.rcWork)
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                let mut rect = RECT::default();
                let _ = GetClientRect(window, &mut rect);
                FillRect(dc, &rect, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                FrameRect(dc, &rect, HBRUSH(GetStockObject(WHITE_BRUSH).0));
                SetTextColor(dc, COLORREF(0x00ff_ffff));
                SetBkMode(dc, TRANSPARENT);
                let font = CreateFontW(
                    -20,
                    0,
                    0,
                    0,
                    600,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    NONANTIALIASED_QUALITY,
                    FIXED_PITCH.0 as u32,
                    w!("Consolas"),
                );
                let previous = SelectObject(dc, HGDIOBJ(font.0));
                let mut text = [0u16; 1024];
                let length = GetWindowTextW(window, &mut text).max(0) as usize;
                let text = String::from_utf16_lossy(&text[..length]);
                for (row, line) in text.lines().take(2).enumerate() {
                    let mut line: Vec<_> = line.encode_utf16().collect();
                    let mut area = RECT {
                        left: 18,
                        top: 15 + row as i32 * 26,
                        right: rect.right - 18,
                        bottom: rect.bottom - 8,
                    };
                    DrawTextW(
                        dc,
                        &mut line,
                        &mut area,
                        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }
                SelectObject(dc, previous);
                let _ = DeleteObject(HGDIOBJ(font.0));
                let _ = EndPaint(window, &paint);
                LRESULT(0)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}

fn register_class() -> Result<()> {
    static CLASS: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    CLASS
        .get_or_init(|| {
            (|| -> Result<()> {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(window_proc),
                    hInstance: unsafe { GetModuleHandleW(None)? }.into(),
                    hbrBackground: HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
                    lpszClassName: w!("NOCLIP_CLIP_NOTIFICATION"),
                    ..Default::default()
                };
                anyhow::ensure!(
                    unsafe { RegisterClassW(&class) } != 0,
                    "Could not register clip notification"
                );
                Ok(())
            })()
            .map_err(|e| format!("{e:#}"))
        })
        .clone()
        .map_err(anyhow::Error::msg)
}

struct Toast {
    window: HWND,
    expires: Instant,
    persistent: bool,
}
impl Toast {
    fn new(notice: Notice) -> Result<Self> {
        register_class()?;
        let text: Vec<u16> = notice.text.encode_utf16().chain(Some(0)).collect();
        let rect = placement(notice.area);
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
                w!("NOCLIP_CLIP_NOTIFICATION"),
                PCWSTR(text.as_ptr()),
                WS_POPUP,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?
        };
        let toast = Self {
            window,
            expires: Instant::now() + LIFETIME,
            persistent: notice.persistent,
        };
        unsafe {
            SetLayeredWindowAttributes(window, Default::default(), 255, LWA_ALPHA)?;
            SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE)?;
            SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
            let _ = UpdateWindow(window);
        }
        Ok(toast)
    }
    fn pump(&self) {
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, Some(self.window), 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}
impl Drop for Toast {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}
fn placement(area: RECT) -> RECT {
    let right = area.right - 16;
    let top = area.top + 16;
    RECT {
        left: (right - 360).max(area.left + 16),
        top,
        right,
        bottom: (top + 86).min(area.bottom - 16),
    }
}
fn worker(rx: Receiver<Notice>) {
    let mut toast: Option<Toast> = None;
    loop {
        let message = if toast.is_some() {
            rx.recv_timeout(Duration::from_millis(20))
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match message {
            Ok(mut notice) => {
                for latest in rx.try_iter() {
                    notice = latest;
                }
                toast.take();
                match Toast::new(notice) {
                    Ok(window) => toast = Some(window),
                    Err(error) => crate::diagnostics::record("notification", &format!("{error:#}")),
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Some(window) = &toast {
            window.pump();
            if !window.persistent && Instant::now() >= window.expires {
                toast.take();
            }
        }
    }
}

pub fn validate() -> Result<()> {
    let foreground = unsafe { GetForegroundWindow() };
    let area = work_area()?;
    let toast = Toast::new(Notice {
        text: "clip captured\nnotification check".into(),
        area,
        persistent: false,
    })?;
    let window = toast.window;
    toast.pump();
    unsafe {
        anyhow::ensure!(
            GetForegroundWindow() == foreground,
            "Notification took focus"
        );
        let style = WINDOW_EX_STYLE(GetWindowLongW(window, GWL_EXSTYLE) as u32);
        anyhow::ensure!(
            style.contains(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT),
            "Notification intercepts input or appears in task switching"
        );
        let mut affinity = 0;
        GetWindowDisplayAffinity(window, &mut affinity)?;
        anyhow::ensure!(
            affinity == WDA_EXCLUDEFROMCAPTURE.0,
            "Notification appears in recordings"
        );
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect)?;
        anyhow::ensure!(
            rect == placement(area) && IsWindowVisible(window).as_bool(),
            "Notification not in top right"
        );
    }
    while Instant::now() < toast.expires {
        toast.pump();
        thread::sleep(Duration::from_millis(20));
    }
    drop(toast);
    unsafe {
        anyhow::ensure!(
            !IsWindow(Some(window)).as_bool(),
            "Notification did not close"
        );
        anyhow::ensure!(
            GetForegroundWindow() == foreground,
            "Notification changed foreground on exit"
        );
    }
    let notices = Notifications::new();
    let detail = format!("progress-check-{}", std::process::id());
    let find = |title: &str| {
        let title: Vec<u16> = format!("{title}\n{detail}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        unsafe { FindWindowW(w!("NOCLIP_CLIP_NOTIFICATION"), PCWSTR(title.as_ptr())).ok() }
    };
    notices.clipping(&detail);
    let began = Instant::now();
    while find("clipping...").is_none() && began.elapsed() < Duration::from_secs(2) {
        thread::sleep(Duration::from_millis(20));
    }
    anyhow::ensure!(
        find("clipping...").is_some(),
        "Clipping progress did not appear"
    );
    thread::sleep(LIFETIME + Duration::from_millis(200));
    anyhow::ensure!(
        find("clipping...").is_some(),
        "Progress disappeared before capture completed"
    );
    notices.captured(&detail);
    let began = Instant::now();
    while find("clip captured").is_none() && began.elapsed() < Duration::from_secs(2) {
        thread::sleep(Duration::from_millis(20));
    }
    anyhow::ensure!(
        find("clip captured").is_some() && find("clipping...").is_none(),
        "Success did not replace clipping progress"
    );
    thread::sleep(LIFETIME + Duration::from_millis(200));
    anyhow::ensure!(
        find("clip captured").is_none(),
        "Completed notification did not expire"
    );
    anyhow::ensure!(
        unsafe { GetForegroundWindow() } == foreground,
        "Progress/success notification changed focus"
    );
    println!(
        "PASS: clipping progress persists until success replaces it; completed notice expires without focus changes"
    );
    println!(
        "PASS: top-right clip notification; no focus/input capture; excluded from recordings; removed after three seconds"
    );
    Ok(())
}
