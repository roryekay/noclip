//! A cheap window identity scan; expensive audio/device enumeration runs only
//! when the window set changes. One queued notification also wakes hidden UI.
use crossbeam_channel::{Receiver, Sender};
use std::{
    thread,
    time::{Duration, Instant},
};

pub struct WindowWatcher {
    pub events: Receiver<()>,
    stop: Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}
fn fingerprint() -> Vec<(isize, u32)> {
    let mut windows: Vec<_> = windows_capture::window::Window::enumerate()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|w| {
            let pid = w.process_id().ok()?;
            (pid != std::process::id()).then_some((w.as_raw_hwnd() as isize, pid))
        })
        .collect();
    windows.sort_unstable();
    windows
}
impl WindowWatcher {
    pub fn new(ctx: eframe::egui::Context, window: crate::runtime::NativeWindow) -> Self {
        let (tx, events) = crossbeam_channel::bounded(1);
        let (stop, stopped) = crossbeam_channel::bounded(1);
        let worker = thread::spawn(move || {
            let mut previous = fingerprint();
            let mut last_scan = Instant::now();
            let _ = tx.try_send(());
            ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
            while stopped.recv_timeout(Duration::from_millis(250)).is_err() {
                window.wake_if_suspended();
                if last_scan.elapsed() < Duration::from_secs(1) {
                    continue;
                }
                last_scan = Instant::now();
                let current = fingerprint();
                if current != previous {
                    previous = current;
                    if tx.try_send(()).is_ok() {
                        ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
                    }
                }
            }
        });
        Self {
            events,
            stop,
            worker: Some(worker),
        }
    }
}
impl Drop for WindowWatcher {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
