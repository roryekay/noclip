#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod branding;
mod capture;
mod diagnostics;
mod discovery;
mod edit_render;
mod editor;
mod engine;
mod file_drag;
mod flash;
mod gpu_capture;
mod hotkey;
mod library;
mod media;
mod model;
mod notification;
mod playback;
mod replay;
mod runtime;
mod share;
mod startup;
#[path = "dashboard.rs"]
mod ui;
mod validation;

fn main() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args().collect();
    if arguments.iter().any(|a| a == "--replay-duration-test") {
        return validation::replay_duration_test();
    }
    if arguments.iter().any(|a| a == "--notification-test") {
        return notification::validate();
    }
    if arguments.iter().any(|a| a == "--monitor-ui-test") {
        return ui::monitor_clip_test();
    }
    if arguments.iter().any(|a| a == "--clip-recovery-test") {
        return validation::clip_recovery_test();
    }
    if arguments.iter().any(|a| a == "--auto-apps-test") {
        return ui::auto_apps_test();
    }
    if arguments.iter().any(|a| a == "--tray-test") {
        return ui::tray_test();
    }
    if arguments.iter().any(|a| a == "--enable-startup") {
        return startup::set_enabled(&std::env::current_exe()?, true);
    }
    if arguments.iter().any(|a| a == "--disable-startup") {
        return startup::set_enabled(&std::env::current_exe()?, false);
    }
    if let Some(index) = arguments.iter().position(|a| a == "--share-ui-test") {
        let paths = arguments
            .get(index + 1..index + 4)
            .ok_or_else(|| anyhow::anyhow!("Specify file, thumbnail and screenshot paths"))?;
        return share::render_test(
            paths[0].clone().into(),
            paths[1].clone().into(),
            paths[2].clone().into(),
        );
    }
    if let Some(index) = arguments.iter().position(|arg| {
        arg == "--dashboard-ui-test"
            || arg == "--bindings-ui-test"
            || arg == "--groups-ui-test"
            || arg == "--sources-ui-test"
    }) {
        return ui::render_test(
            arguments
                .get(index + 1)
                .ok_or_else(|| anyhow::anyhow!("Specify a screenshot path"))?
                .into(),
        );
    }
    if let Some(index) = arguments.iter().position(|arg| arg == "--editor-ui-test") {
        let manifest = arguments
            .get(index + 1)
            .ok_or_else(|| anyhow::anyhow!("Specify a clip manifest"))?;
        let output = arguments
            .get(index + 2)
            .ok_or_else(|| anyhow::anyhow!("Specify a screenshot path"))?;
        return editor::render_test(manifest.into(), output.into());
    }
    if std::env::args().any(|a| a == "--self-test") {
        return validation::self_test();
    }
    if std::env::args().any(|a| a == "--capture-test") {
        return validation::capture_test();
    }
    if std::env::args().any(|a| a == "--capture-mic-test") {
        return validation::capture_test();
    }
    if std::env::args().any(|a| a == "--groups-test") {
        return validation::capture_test();
    }
    if std::env::args().any(|a| a == "--editor-test") {
        return validation::editor_test();
    }
    if std::env::args().any(|a| a == "--display-test") {
        return validation::display_test();
    }
    if std::env::args().any(|a| a == "--border-test") {
        return validation::border_test();
    }
    if std::env::args().any(|a| a == "--performance-test") {
        return validation::performance_test();
    }
    if std::env::args().any(|a| a == "--performance-ui-test") {
        return validation::performance_ui_test();
    }
    let Some(instance) = startup::InstanceGuard::acquire()? else {
        return Ok(());
    };
    let instance = std::sync::Arc::new(std::sync::Mutex::new(instance));
    let instance_for_ui = instance.clone();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("NOCLIP")
            .with_icon(branding::icon())
            .with_inner_size([1280., 820.])
            .with_min_inner_size([900., 620.])
            .with_resizable(true),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Noclip",
        options,
        Box::new(move |cc| {
            let mut app = ui::NoclipApp::new(cc);
            app.attach_instance(instance_for_ui.lock().unwrap().listen(cc.egui_ctx.clone()));
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))
}
