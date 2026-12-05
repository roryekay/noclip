use super::*;

pub(super) fn drag_handle(ui: &mut egui::Ui, source: GroupSource) -> egui::Response {
    let id = ui.id().with(("group-source", format!("{source:?}")));
    ui.dnd_drag_source(id, source, |ui| ui.label(RichText::new("::").color(WHITE)))
        .response
        .on_hover_text("Drag into a clip group")
}

impl NoclipApp {
    pub(super) fn groups_ui(&mut self, ui: &mut egui::Ui) {
        if section_button(ui, "groups", self.groups_open).clicked() {
            self.groups_open = !self.groups_open;
        }
        if !self.groups_open {
            return;
        }
        ui.small("Drag a source's :: handle into a group. A group hotkey saves one MP4 per screen/app with only its chosen audio and mics.");
        let mut groups = self.settings.clip_bindings.clone();
        let mut candidates: Vec<_> = self
            .sources
            .iter()
            .filter_map(VideoTarget::for_source)
            .map(GroupSource::Video)
            .collect();
        let mut apps = HashSet::new();
        for source in &self.sources {
            if !matches!(source.kind, SourceKind::Monitor { .. }) && apps.insert(source.app.clone())
            {
                candidates.push(GroupSource::Audio {
                    app: source.app.clone(),
                });
            }
        }
        candidates.extend(self.microphones.iter().map(|m| GroupSource::Microphone {
            id: m.id.clone(),
            name: m.name.clone(),
        }));
        let mut changed = false;
        let mut register = false;
        let mut arm = false;
        let mut capture = None;
        let mut save = None;
        let mut remove = None;
        for group in groups.iter_mut().filter(|g| g.group) {
            ui.push_id(group.id.clone(), |ui| {
                let (_, dropped) = ui.dnd_drop_zone::<GroupSource, _>(outlined().inner_margin(8.), |ui| {
                    changed |= ui.add(egui::TextEdit::singleline(&mut group.name).hint_text("group name").desired_width(ui.available_width())).changed();
                    ui.horizontal_wrapped(|ui| {
                        if ui.checkbox(&mut group.enabled, "enabled").changed() { changed = true; register = true; arm |= group.enabled; }
                        let listening = self.key_capture.is_some() && self.key_capture_target.as_deref() == Some(&group.id);
                        if ui.button(if listening { "press a key…" } else { &group.hotkey }).clicked() { capture = Some(group.id.clone()); }
                        if ui.small_button("delete").clicked() { remove = Some(group.id.clone()); }
                    });
                    if let Some(error) = self.binding_errors.get(&group.id) { ui.small(error); }
                    if self.key_capture_target.as_deref() == Some(&group.id) && let Some(error) = &self.key_capture_error { ui.small(error); }
                    ui.horizontal(|ui| {
                        ui.label("save last");
                        changed |= ui.add(egui::DragValue::new(&mut group.tracks.seconds).range(1..=self.settings.replay_seconds).suffix(" sec")).changed();
                    });
                    let mut removed_source = None;
                    if group.sources.is_empty() { ui.add_sized([ui.available_width(), 48.], egui::Label::new("drop screens/apps, audio, and mics here").wrap()); }
                    for (index, source) in group.sources.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.small_button("x").on_hover_text("Remove from this group").clicked() { removed_source = Some(index); }
                            ui.add(egui::Label::new(source.label()).wrap());
                        });
                    }
                    if let Some(index) = removed_source { group.sources.remove(index); changed = true; }
                    egui::ComboBox::from_id_salt("add-group-source").selected_text("+ add source").width(ui.available_width()).show_ui(ui, |ui| {
                        for source in &candidates {
                            if !group.sources.iter().any(|s| s.same_source(source)) && ui.selectable_label(false, source.label()).clicked() {
                                group.add_source(source.clone()); changed = true; arm = true; ui.close_menu();
                            }
                        }
                    });
                    let mut limited = group.max_mb.is_some();
                    if ui.checkbox(&mut limited, "limit each file's size").changed() { group.max_mb = limited.then_some(10.); changed = true; }
                    if let Some(cap) = &mut group.max_mb {
                        changed |= ui.add(egui::DragValue::new(cap).range(0.2..=1000.).speed(0.5).suffix(" MB per file")).changed();
                        ui.small("Compresses automatically; the actual file size is checked.");
                    } else { ui.small("Original video quality; no video re-encoding. May include up to 2 sec of lead-in."); }
                    if ui.add_enabled(self.recording && !self.busy && !self.transitioning, primary("clip group")).clicked() { save = Some(group.id.clone()); }
                });
                if let Some(source) = dropped { changed |= group.add_source((*source).clone()); arm = true; }
            });
        }
        if let Some(id) = remove {
            groups.retain(|g| g.id != id);
            changed = true;
            register = true;
            if self.key_capture_target.as_ref() == Some(&id) {
                self.key_capture = None;
                self.key_capture_target = None;
            }
        }
        if ui.button("+ new group").clicked() {
            let used: Vec<_> = std::iter::once(&self.settings.hotkey)
                .chain(groups.iter().map(|g| &g.hotkey))
                .filter_map(|key| crate::hotkey::parse(key).ok())
                .collect();
            let hotkey = (1..=24)
                .map(|n| format!("Ctrl+Alt+Shift+F{n}"))
                .find(|key| crate::hotkey::parse(key).is_ok_and(|k| !used.contains(&k)))
                .unwrap_or_else(|| "Ctrl+Alt+Shift+F8".into());
            groups.push(ClipBinding {
                id: format!(
                    "group-{}",
                    chrono::Local::now()
                        .timestamp_nanos_opt()
                        .unwrap_or_default()
                ),
                name: format!("group {}", groups.iter().filter(|g| g.group).count() + 1),
                enabled: true,
                hotkey,
                video: None,
                tracks: ClipTracks {
                    seconds: self.settings.replay_seconds.min(30),
                    ..Default::default()
                },
                group: true,
                sources: vec![],
                max_mb: None,
            });
            changed = true;
            register = true;
        }
        if changed {
            self.settings.clip_bindings = groups;
            if arm {
                self.arm_binding_sources();
                for group in self
                    .settings
                    .clip_bindings
                    .clone()
                    .iter()
                    .filter(|g| g.group && g.enabled)
                {
                    for target in group.video_targets() {
                        if let VideoTarget::Application { app, .. } = target {
                            self.settings.remember_app(&app, Some(true));
                        }
                    }
                }
                self.update_microphones();
                self.sync_recording_sources();
            }
            self.persist();
            if register && self.key_capture.is_none() {
                self.register_hotkey();
            }
        }
        if let Some(id) = capture {
            self.begin_binding_capture(ui.ctx(), Some(id));
        }
        if let Some(id) = save {
            self.save_binding(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dragging_a_real_source_handle_adds_it_to_the_group_drop_zone_once() {
        let ctx = egui::Context::default();
        let source = GroupSource::Audio {
            app: "game.exe".into(),
        };
        let mut group = ClipBinding {
            id: "group-test".into(),
            name: "game".into(),
            enabled: true,
            hotkey: "F9".into(),
            video: None,
            tracks: ClipTracks::default(),
            group: true,
            sources: vec![],
            max_mb: None,
        };
        let mut tick = 0.;
        let mut frame = |events: Vec<egui::Event>| {
            tick += 1. / 60.;
            let mut source_rect = egui::Rect::NOTHING;
            let mut drop_rect = egui::Rect::NOTHING;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(800., 600.),
                    )),
                    time: Some(tick),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        source_rect = drag_handle(ui, source.clone()).rect;
                        ui.add_space(80.);
                        let (zone, payload) =
                            ui.dnd_drop_zone::<GroupSource, _>(outlined(), |ui| {
                                ui.set_min_size(Vec2::new(260., 100.));
                                ui.label("drop group sources here");
                            });
                        drop_rect = zone.response.rect;
                        if let Some(payload) = payload {
                            group.add_source((*payload).clone());
                        }
                    });
                },
            );
            (source_rect, drop_rect)
        };
        let (source_rect, drop_rect) = frame(vec![]);
        for _ in 0..2 {
            let from = source_rect.center();
            let to = drop_rect.center();
            frame(vec![
                egui::Event::PointerMoved(from),
                egui::Event::PointerButton {
                    pos: from,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ]);
            frame(vec![egui::Event::PointerMoved(from + Vec2::new(20., 10.))]);
            frame(vec![egui::Event::PointerMoved(to)]);
            frame(vec![]);
            frame(vec![egui::Event::PointerButton {
                pos: to,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }]);
        }
        assert_eq!(group.sources, vec![source]);
    }
}
