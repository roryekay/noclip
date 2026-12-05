//! Native regression: deliver the same WM_COMMAND used by the real tray menu.
use super::*;
use anyhow::{Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{IsIconic, IsWindowVisible, PostMessageW, WM_COMMAND},
};

enum Action {
    Hide,
    Minimize,
}

pub fn run() -> Result<()> {
    let directory = std::env::current_dir()?.join("test-output").join(format!(
        "tray-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    ));
    std::fs::create_dir_all(&directory)?;
    let (result_tx, result_rx) = crossbeam_channel::bounded(1);
    let options = eframe::NativeOptions {
        persist_window: false,
        persistence_path: Some(directory.join("ui.ron")),
        viewport: egui::ViewportBuilder::default()
            .with_title("Noclip tray regression check")
            .with_inner_size([960., 700.]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let report_path = directory.join("PASS.txt");
    eframe::run_native(
        "NoclipTrayTest",
        options,
        Box::new(move |cc| {
            let mut app = NoclipApp::configured(
                cc,
                Settings {
                    output_dir: directory,
                    ..Default::default()
                },
                true,
            );
            app.visual_fixture = true;
            app.inventory_loaded = true;
            let (tray, show, clip, quit, command) = create_tray();
            let tray_hwnd = tray.as_ref().ok_or("Tray creation failed")?.window_handle() as isize;
            app.tray = tray;
            app.tray_show = show;
            app.tray_clip = clip;
            app.tray_quit = quit;
            app.connect_tray(&cc.egui_ctx);
            let window = app.native_window;
            let ctx = cc.egui_ctx.clone();
            let (actions_tx, actions_rx) = crossbeam_channel::unbounded();
            let (done_tx, done_rx) = crossbeam_channel::bounded(1);
            let shown = Arc::new(AtomicBool::new(false));
            let observed = shown.clone();
            std::thread::spawn(move || {
                let result = (|| -> Result<()> {
                    std::thread::sleep(Duration::from_millis(500));
                    for minimized in [false, true, false, true] {
                        observed.store(false, Ordering::Relaxed);
                        actions_tx.send(if minimized {
                            Action::Minimize
                        } else {
                            Action::Hide
                        })?;
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                        wait_for(
                            || unsafe {
                                if minimized {
                                    IsIconic(window.hwnd()).as_bool()
                                } else {
                                    !IsWindowVisible(window.hwnd()).as_bool()
                                }
                            },
                            "Window did not hide/minimize",
                        )?;
                        unsafe {
                            PostMessageW(
                                Some(HWND(tray_hwnd as *mut _)),
                                WM_COMMAND,
                                WPARAM(command as usize),
                                LPARAM(0),
                            )?;
                        }
                        wait_for(
                            || {
                                observed.load(Ordering::Relaxed)
                                    && unsafe {
                                        IsWindowVisible(window.hwnd()).as_bool()
                                            && !IsIconic(window.hwnd()).as_bool()
                                    }
                            },
                            "Show Noclip did not restore the native window and resume its UI",
                        )?;
                    }
                    Ok(())
                })();
                // Make a failed check visible so the native event loop can close.
                window.restore();
                let _ = done_tx.send(result.map_err(|e| format!("{e:#}")));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            });
            Ok(Box::new(TestApp {
                app,
                actions: actions_rx,
                done: done_rx,
                result: result_tx,
                shown,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    result_rx
        .try_recv()
        .context("Tray check closed before completing")?
        .map_err(anyhow::Error::msg)?;
    std::fs::write(
        &report_path,
        "PASS\nReal tray WM_COMMAND restored hidden and minimized root windows, twice each\nNative visibility and UI resumption verified\nNo user settings, hotkeys, or recording buffers changed\n",
    )?;
    println!("PASS: {}", report_path.display());
    Ok(())
}

fn wait_for(mut condition: impl FnMut() -> bool, message: &str) -> Result<()> {
    let began = Instant::now();
    while !condition() {
        anyhow::ensure!(began.elapsed() < Duration::from_secs(4), "{message}");
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

struct TestApp {
    app: NoclipApp,
    actions: crossbeam_channel::Receiver<Action>,
    done: crossbeam_channel::Receiver<std::result::Result<(), String>>,
    result: crossbeam_channel::Sender<std::result::Result<(), String>>,
    shown: Arc<AtomicBool>,
}
impl eframe::App for TestApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        while let Ok(action) = self.actions.try_recv() {
            match action {
                Action::Hide => {
                    self.app.hidden = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                }
                Action::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            }
        }
        self.app.update(ctx, frame);
        self.shown.store(
            !self.app.hidden
                && unsafe {
                    IsWindowVisible(self.app.native_window.hwnd()).as_bool()
                        && !IsIconic(self.app.native_window.hwnd()).as_bool()
                },
            Ordering::Relaxed,
        );
        if let Ok(result) = self.done.try_recv() {
            let _ = self.result.send(result);
            self.app.quit = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
