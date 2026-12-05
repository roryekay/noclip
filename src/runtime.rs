use crate::model::{Source, SourceKind};
use std::time::{Duration, Instant};
use windows::Win32::{
    Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

#[derive(Clone, Copy, Default)]
pub struct NativeWindow(isize);
impl NativeWindow {
    pub fn from_creation(cc: &eframe::CreationContext<'_>) -> Self {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => Self(handle.hwnd.get()),
            _ => Self::default(),
        }
    }
    pub fn hwnd(self) -> windows::Win32::Foundation::HWND {
        windows::Win32::Foundation::HWND(self.0 as *mut _)
    }
    pub fn wake_if_suspended(self) {
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            UI::WindowsAndMessaging::{
                IsIconic, IsWindow, IsWindowVisible, PostMessageW, WM_PAINT,
            },
        };
        unsafe {
            if IsWindow(Some(self.hwnd())).as_bool()
                && (!IsWindowVisible(self.hwnd()).as_bool() || IsIconic(self.hwnd()).as_bool())
            {
                // RedrawWindow ignores hidden windows. Poll controls without
                // showing the window; layout and preview remain suspended.
                let _ = PostMessageW(Some(self.hwnd()), WM_PAINT, WPARAM(0), LPARAM(0));
            }
        }
    }
    pub fn restore(self) {
        use windows::Win32::UI::WindowsAndMessaging::{
            IsIconic, IsWindow, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindowAsync,
        };
        unsafe {
            if IsWindow(Some(self.hwnd())).as_bool() {
                let command = if IsIconic(self.hwnd()).as_bool() {
                    SW_RESTORE
                } else {
                    SW_SHOW
                };
                let _ = ShowWindowAsync(self.hwnd(), command);
                let _ = SetForegroundWindow(self.hwnd());
            }
        }
    }
}

pub fn ui_fps(focused: bool, suspended: bool) -> u32 {
    if suspended {
        0
    } else if focused {
        60
    } else {
        15
    }
}

pub fn default_clip_source<'a>(
    sources: &'a [Source],
    active: &[String],
    preferred: &str,
    live: &str,
) -> Option<&'a Source> {
    let ready = |s: &&Source| active.contains(&s.id) && !matches!(s.kind, SourceKind::Audio { .. });
    sources
        .iter()
        .filter(ready)
        .find(|s| s.id == preferred)
        .or_else(|| {
            sources
                .iter()
                .filter(ready)
                .find(|s| matches!(s.kind, SourceKind::Monitor { .. }))
        })
        .or_else(|| sources.iter().filter(ready).find(|s| s.id == live))
        .or_else(|| sources.iter().find(ready))
}
pub fn repaint_interval(fps: u32) -> Duration {
    if fps == 0 {
        Duration::from_millis(200)
    } else {
        Duration::from_secs_f64(1. / fps as f64)
    }
}

pub struct FramePacer {
    fps: u32,
    next: Instant,
}
impl Default for FramePacer {
    fn default() -> Self {
        Self {
            fps: u32::MAX,
            next: Instant::now(),
        }
    }
}
impl FramePacer {
    pub fn delay(&mut self, fps: u32) -> Duration {
        let now = Instant::now();
        let interval = repaint_interval(fps);
        if self.fps != fps {
            self.fps = fps;
            self.next = now;
        }
        if now >= self.next {
            self.next += interval;
            if self.next <= now {
                self.next = now + interval;
            }
        }
        self.next.saturating_duration_since(now)
    }
    pub fn schedule(&mut self, ctx: &eframe::egui::Context, fps: u32) {
        // egui 0.31 subtracts predicted_dt from delayed repaint requests. Add it
        // back so a 60 Hz deadline does not become an immediate second redraw.
        let predicted =
            ctx.input(|i| Duration::try_from_secs_f32(i.predicted_dt).unwrap_or_default());
        ctx.request_repaint_after(self.delay(fps).saturating_add(predicted));
    }
}

pub fn foreground() -> (isize, u32, String) {
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let device = windows_capture::monitor::Monitor::from_raw_hmonitor(monitor.0)
            .device_name()
            .unwrap_or_default();
        (window.0 as isize, pid, device)
    }
}

pub fn focused_source<'a>(
    sources: &'a [Source],
    active: &[String],
    hwnd: isize,
    pid: u32,
    monitor: &str,
) -> Option<&'a str> {
    let recorded = |s: &&Source| active.contains(&s.id);
    sources
        .iter()
        .filter(recorded)
        .find(|s| matches!(s.kind, SourceKind::Window { hwnd: h, .. } if h == hwnd))
        .or_else(|| {
            sources
                .iter()
                .filter(recorded)
                .find(|s| matches!(s.kind, SourceKind::Window { pid: p, .. } if p == pid))
        })
        .or_else(|| {
            sources.iter().filter(recorded).find(
                |s| matches!(&s.kind, SourceKind::Monitor { device, .. } if device == monitor),
            )
        })
        .map(|s| s.id.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regular_clip_uses_a_recorded_monitor_without_any_application() {
        let screen = Source {
            id: "screen".into(),
            name: "Display 1".into(),
            app: "Display 1".into(),
            kind: SourceKind::Monitor {
                index: 1,
                device: "DISPLAY1".into(),
            },
            width: 1920,
            height: 1080,
        };
        let sources = vec![screen];
        assert_eq!(
            default_clip_source(
                &sources,
                &["screen".into()],
                "closed-app",
                "unrecorded-preview"
            )
            .unwrap()
            .id,
            "screen"
        );
        assert!(default_clip_source(&sources, &[], "screen", "").is_none());
    }
    #[test]
    fn focus_and_minimize_control_ui_rate() {
        assert_eq!(ui_fps(true, false), 60);
        assert_eq!(ui_fps(false, false), 15);
        assert_eq!(ui_fps(true, true), 0);
        assert_eq!(ui_fps(false, true), 0);
    }
    #[test]
    fn foreground_preview_uses_recorded_window_then_recorded_monitor() {
        let make = |id: &str, kind| Source {
            id: id.into(),
            app: id.into(),
            name: id.into(),
            kind,
            width: 1920,
            height: 1080,
        };
        let sources = vec![
            make(
                "screen",
                SourceKind::Monitor {
                    index: 3,
                    device: "DISPLAY8".into(),
                },
            ),
            make("game", SourceKind::Window { hwnd: 10, pid: 20 }),
            make("chat", SourceKind::Window { hwnd: 11, pid: 21 }),
        ];
        let active = vec!["screen".into(), "game".into()];
        assert_eq!(
            focused_source(&sources, &active, 10, 20, "DISPLAY8"),
            Some("game")
        );
        assert_eq!(
            focused_source(&sources, &active, 11, 21, "DISPLAY8"),
            Some("screen")
        );
        assert_eq!(focused_source(&sources, &active, 11, 21, "OTHER"), None);
    }
}
