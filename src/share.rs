use crate::{file_drag, media};
use eframe::egui::{self, Color32, FontId, Pos2, Rect, RichText, Vec2};
use std::path::{Path, PathBuf};

pub struct ExportWindow {
    pub open: bool,
    pub path: PathBuf,
    texture: Option<egui::TextureHandle>,
    bytes: u64,
    focus: bool,
    error: Option<String>,
    outputs: Vec<(PathBuf, PathBuf)>,
    selected: usize,
    notice: Option<String>,
}
impl ExportWindow {
    pub fn new(path: PathBuf, thumbnail: &Path, ctx: &egui::Context) -> Self {
        let texture = image::open(thumbnail).ok().map(|image| {
            let image = image.thumbnail(640, 300).into_rgba8();
            ctx.load_texture(
                "export-share-thumbnail",
                egui::ColorImage::from_rgba_unmultiplied(
                    [image.width() as usize, image.height() as usize],
                    image.as_raw(),
                ),
                egui::TextureOptions::LINEAR,
            )
        });
        let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
        Self {
            open: true,
            outputs: vec![(path.clone(), thumbnail.to_path_buf())],
            selected: 0,
            notice: None,
            path,
            texture,
            bytes,
            focus: true,
            error: None,
        }
    }
    pub fn from_outputs(outputs: Vec<(PathBuf, PathBuf)>, ctx: &egui::Context) -> Option<Self> {
        let (path, thumbnail) = outputs.first()?;
        let mut window = Self::new(path.clone(), thumbnail, ctx);
        window.outputs = outputs;
        Some(window)
    }
    pub fn set_notice(&mut self, notice: String) {
        self.notice = Some(notice);
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("noclip-export-ready"),
            egui::ViewportBuilder::default()
                .with_title("NOCLIP / EXPORT READY")
                .with_icon(crate::branding::icon())
                .with_inner_size([560., 400.])
                .with_min_inner_size([400., 330.])
                .with_always_on_top(),
            |ctx, _| self.ui(ctx),
        );
    }
    pub fn ui(&mut self, ctx: &egui::Context) {
        if self.focus {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.focus = false;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.open = false;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::BLACK).inner_margin(18.))
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("export ready")
                        .font(FontId::new(23., egui::FontFamily::Proportional)),
                );
                if self.outputs.len() > 1 {
                    let previous = self.selected;
                    egui::ComboBox::from_id_salt("group-share-file")
                        .selected_text(format!(
                            "file {} of {}",
                            self.selected + 1,
                            self.outputs.len()
                        ))
                        .show_ui(ui, |ui| {
                            for (index, (path, _)) in self.outputs.iter().enumerate() {
                                ui.selectable_value(
                                    &mut self.selected,
                                    index,
                                    path.file_name().unwrap_or_default().to_string_lossy(),
                                );
                            }
                        });
                    if self.selected != previous {
                        let (path, thumbnail) = &self.outputs[self.selected];
                        let replacement = Self::new(path.clone(), thumbnail, ctx);
                        self.path = replacement.path;
                        self.texture = replacement.texture;
                        self.bytes = replacement.bytes;
                    }
                }
                ui.add(
                    egui::Label::new(self.path.file_name().unwrap_or_default().to_string_lossy())
                        .wrap(),
                );
                ui.small(format!(
                    "{:.2} MB / saved on your PC",
                    self.bytes as f64 / 1_000_000.
                ));
                if let Some(notice) = &self.notice {
                    ui.add(egui::Label::new(notice).wrap());
                }
                let (rect, response) = ui.allocate_exact_size(
                    Vec2::new(
                        ui.available_width(),
                        (ui.available_height() - 70.).max(120.),
                    ),
                    egui::Sense::click_and_drag(),
                );
                let painter = ui.painter();
                painter.rect_stroke(
                    rect,
                    0.,
                    egui::Stroke::new(
                        if response.hovered() { 3.0_f32 } else { 1.0_f32 },
                        Color32::WHITE,
                    ),
                    egui::StrokeKind::Inside,
                );
                if let Some(texture) = &self.texture {
                    let area = rect.shrink2(Vec2::new(10., 32.));
                    let size = texture.size_vec2();
                    let scale = (area.width() / size.x).min(area.height() / size.y);
                    painter.image(
                        texture.id(),
                        Rect::from_center_size(area.center(), size * scale),
                        Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                        Color32::WHITE,
                    );
                }
                let banner = Rect::from_min_size(
                    egui::pos2(rect.left() + 1., rect.bottom() - 36.),
                    Vec2::new(rect.width() - 2., 35.),
                );
                painter.rect_filled(banner, 0., Color32::WHITE);
                painter.text(
                    banner.center(),
                    egui::Align2::CENTER_CENTER,
                    "drag this clip to share",
                    FontId::monospace(19.),
                    Color32::BLACK,
                );
                if response.drag_started()
                    && let Err(error) = file_drag::start(&self.path)
                {
                    self.error = Some(format!("File drag: {error:#}"));
                }
                ui.horizontal(|ui| {
                    if ui.button("show in folder").clicked() {
                        let _ = media::command("explorer.exe")
                            .arg(format!("/select,{}", self.path.display()))
                            .spawn();
                    }
                    if ui.button("close").clicked() {
                        self.open = false;
                    }
                });
                if let Some(error) = &self.error {
                    ui.small(error);
                }
            });
    }
}

pub fn render_test(path: PathBuf, thumbnail: PathBuf, output: PathBuf) -> anyhow::Result<()> {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };
    let finished = Arc::new(AtomicBool::new(false));
    let result = finished.clone();
    let outputs: Vec<(PathBuf, PathBuf)> = if path.extension().is_some_and(|ext| ext == "json") {
        serde_json::from_slice(&std::fs::read(&path)?)?
    } else {
        vec![(path, thumbnail)]
    };
    let options = eframe::NativeOptions {
        persist_window: false,
        persistence_path: Some(output.with_extension("ron")),
        viewport: egui::ViewportBuilder::default()
            .with_title("Noclip export window check")
            .with_inner_size([560., 400.]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "NoclipShareTest",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.memory_mut(|m| *m = egui::Memory::default());
            crate::ui::configure_style(&cc.egui_ctx);
            Ok(Box::new(ShareTestApp {
                window: ExportWindow::from_outputs(outputs, &cc.egui_ctx)
                    .ok_or("No share outputs")?,
                output,
                finished,
                started: Instant::now(),
                requested: false,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    anyhow::ensure!(
        result.load(Ordering::Relaxed),
        "Export window screenshot failed"
    );
    struct ShareTestApp {
        window: ExportWindow,
        output: PathBuf,
        finished: Arc<AtomicBool>,
        started: Instant,
        requested: bool,
    }
    impl eframe::App for ShareTestApp {
        fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            self.window.ui(ctx);
            for event in ctx.input(|i| i.events.clone()) {
                if let egui::Event::Screenshot { image, .. } = event {
                    let rgba: Vec<_> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
                    if image::save_buffer(
                        &self.output,
                        &rgba,
                        image.size[0] as u32,
                        image.size[1] as u32,
                        image::ColorType::Rgba8,
                    )
                    .is_ok()
                    {
                        self.finished.store(true, Ordering::Relaxed);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
            ctx.request_repaint_after(Duration::from_millis(50));
            if !self.requested && self.started.elapsed() > Duration::from_secs(1) {
                self.requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
            if self.started.elapsed() > Duration::from_secs(10) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
    Ok(())
}
