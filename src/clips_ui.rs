use super::*;

fn trash_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.), egui::Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 0., WHITE);
    }
    let color = if response.hovered() { BLACK } else { WHITE };
    let stroke = Stroke::new(1.5_f32, color);
    let origin = rect.min;
    painter.line_segment(
        [origin + Vec2::new(6., 8.), origin + Vec2::new(22., 8.)],
        stroke,
    );
    painter.rect_stroke(
        egui::Rect::from_min_max(origin + Vec2::new(8., 10.), origin + Vec2::new(20., 23.)),
        0.,
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.rect_stroke(
        egui::Rect::from_min_max(origin + Vec2::new(11., 4.), origin + Vec2::new(17., 8.)),
        0.,
        stroke,
        egui::StrokeKind::Inside,
    );
    for x in [12., 16.] {
        painter.line_segment(
            [origin + Vec2::new(x, 12.), origin + Vec2::new(x, 20.)],
            stroke,
        );
    }
    response.on_hover_text("Move recording to Recycle Bin")
}

impl NoclipApp {
    pub(super) fn clip_grid(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if let Some(result) = self.delete_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.delete_rx = None;
            match result {
                Ok(id) => {
                    self.clips.retain(|c| c.id != id);
                    self.thumbnails.remove(&id);
                    self.clip_bytes.remove(&id);
                    self.clip_bytes_checked = Instant::now() - Duration::from_secs(15);
                    self.status =
                        "Clip moved to Windows Recycle Bin. Restore it there if needed.".into();
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(sizes) = self
            .clip_bytes_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.clip_bytes_rx = None;
            self.clip_bytes = sizes
                .into_iter()
                .filter(|(id, _)| self.clips.iter().any(|c| &c.id == id))
                .collect();
        }
        if self.clip_bytes_rx.is_none()
            && (self.clip_bytes_checked.elapsed() >= Duration::from_secs(10)
                || self
                    .clips
                    .iter()
                    .any(|c| !self.clip_bytes.contains_key(&c.id)))
        {
            self.clip_bytes_checked = Instant::now();
            let folders: Vec<_> = self
                .clips
                .iter()
                .filter_map(|c| c.manifest.parent().map(|p| (c.id.clone(), p.to_path_buf())))
                .collect();
            let (tx, rx) = crossbeam_channel::bounded(1);
            self.clip_bytes_rx = Some(rx);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let sizes = folders
                    .into_iter()
                    .map(|(id, path)| (id, crate::library::recording_bytes(&path)))
                    .collect();
                let _ = tx.send(sizes);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("open clips folder").clicked() {
                open_folder(&self.settings.output_dir.join("Clips"));
            }
            let total:u64=self.clip_bytes.values().flatten().copied().sum();
            let complete=self.clips.iter().all(|c|self.clip_bytes.get(&c.id).is_some_and(|n|n.is_some()));
            ui.small(if complete {format!("{} total",crate::library::size_label(total))} else if self.clip_bytes_rx.is_some() {"calculating sizes…".into()} else {format!("{} total / some sizes unavailable",crate::library::size_label(total))}).on_hover_text("Storage used by saved clip recordings, including every recorded screen and audio track");
            if !self.group_outputs.is_empty() && ui.button("share last group").clicked() {
                self.share_window =
                    crate::share::ExportWindow::from_outputs(self.group_outputs.clone(), ctx);
                if let (Some(window), Some(notice)) = (&mut self.share_window, &self.group_notice) {
                    window.set_notice(notice.clone());
                }
            }
            if self.delete_rx.is_some() {
                ui.spinner();
                ui.small("moving clip to Recycle Bin…");
            }
        });
        let mut selected = None;
        let mut delete = None;
        let mut visible = HashSet::new();
        let columns = ((ui.available_width() + 8.) / 228.).floor().max(1.) as usize;
        egui::ScrollArea::vertical()
            .id_salt("clips-grid")
            .max_height(ui.available_height().max(180.))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.clips.is_empty() {
                    ui.label("Your saved clips will appear here.");
                }
                for (row, clips) in self.clips.chunks(columns).enumerate() {
                    ui.horizontal(|ui| {
                        for (column, clip) in clips.iter().enumerate() {
                            ui.push_id(&clip.id, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(220.);
                                    let (rect, response) = ui.allocate_exact_size(
                                        Vec2::new(220., 124.),
                                        egui::Sense::click(),
                                    );
                                    if ui.is_rect_visible(rect) {
                                        visible.insert(clip.id.clone());
                                        let texture =
                                            self.thumbnails.entry(clip.id.clone()).or_insert_with(
                                                || load_thumbnail_texture(ctx, &clip.thumbnail),
                                            );
                                        let painter = ui.painter();
                                        painter.rect_filled(rect, 0., BLACK);
                                        if let Some(texture) = texture {
                                            let scale = (rect.width() / texture.size_vec2().x)
                                                .min(rect.height() / texture.size_vec2().y);
                                            painter.image(
                                                texture.id(),
                                                egui::Rect::from_center_size(
                                                    rect.center(),
                                                    texture.size_vec2() * scale,
                                                ),
                                                egui::Rect::from_min_max(
                                                    egui::Pos2::ZERO,
                                                    egui::pos2(1., 1.),
                                                ),
                                                WHITE,
                                            );
                                        }
                                        painter.rect_stroke(
                                            rect,
                                            0.,
                                            Stroke::new(
                                                if response.hovered() { 2.0_f32 } else { 1.0_f32 },
                                                WHITE,
                                            ),
                                            egui::StrokeKind::Inside,
                                        );
                                    }
                                    if response.on_hover_text("Open in clip editor").clicked() {
                                        selected = Some(row * columns + column);
                                    }
                                    ui.add(
                                        egui::Label::new(RichText::new(&clip.name).size(11.))
                                            .truncate(),
                                    )
                                    .on_hover_text(&clip.name);
                                    ui.horizontal(|ui| {
                                        ui.small(format!(
                                            "{:.1} sec / {} audio",
                                            clip.duration,
                                            clip.audio.len()
                                        ));
                                        let locked = self.delete_rx.is_some()
                                            || self
                                                .editor
                                                .as_ref()
                                                .is_some_and(|e| e.clip.id == clip.id && e.busy);
                                        ui.add_enabled_ui(!locked, |ui| {
                                            if trash_button(ui).clicked() {
                                                delete = Some(clip.clone());
                                            }
                                        });
                                    });
                                    ui.small(match self.clip_bytes.get(&clip.id) {
                                        Some(Some(bytes)) => crate::library::size_label(*bytes),
                                        Some(None) => "size unavailable".into(),
                                        None => "calculating size...".into(),
                                    })
                                    .on_hover_text("Total size of this clip's recording folder");
                                });
                            });
                        }
                    });
                    ui.add_space(10.);
                }
            });
        self.thumbnails.retain(|id, _| visible.contains(id));
        if let Some(clip) = delete {
            if self.editor.as_ref().is_some_and(|e| e.clip.id == clip.id) {
                self.editor.take();
            }
            let output_dir = self.settings.output_dir.clone();
            let (tx, rx) = crossbeam_channel::bounded(1);
            self.delete_rx = Some(rx);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let result = crate::library::recycle_clip(&output_dir, &clip.manifest)
                    .map(|_| clip.id)
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(result);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            });
        } else if let Some(index) = selected {
            self.select_clip(index, ctx);
        }
    }
}
