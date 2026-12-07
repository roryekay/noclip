use super::*;

fn category(source: &GroupSource) -> u8 {
    match source {
        GroupSource::Video(VideoTarget::Monitor { .. }) => 0,
        GroupSource::Video(_) => 1,
        GroupSource::Audio { .. } => 2,
        GroupSource::Microphone { .. } => 3,
    }
}

fn entry_is_visible(entry: &GroupSource, sources: &[Source], preferred: &str) -> bool {
    match entry {
        GroupSource::Video(target @ VideoTarget::Application { .. }) => {
            let available: Vec<_> = sources.iter().map(|s| s.id.clone()).collect();
            target.resolve(sources, &available, preferred).is_some()
        }
        GroupSource::Audio { app } => sources.iter().any(|s| {
            !matches!(s.kind, SourceKind::Monitor { .. }) && s.app.eq_ignore_ascii_case(app)
        }),
        _ => true,
    }
}

impl NoclipApp {
    pub(super) fn source_candidates(&self) -> Vec<GroupSource> {
        let mut choices: Vec<_> = self
            .sources
            .iter()
            .filter_map(VideoTarget::for_source)
            .map(GroupSource::Video)
            .collect();
        let mut seen = HashSet::new();
        choices.extend(
            self.sources
                .iter()
                .filter(|s| {
                    !matches!(s.kind, SourceKind::Monitor { .. })
                        && seen.insert(s.app.to_lowercase())
                })
                .map(|s| GroupSource::Audio { app: s.app.clone() }),
        );
        choices.extend(self.microphones.iter().map(|m| GroupSource::Microphone {
            id: m.id.clone(),
            name: m.name.clone(),
        }));
        choices
    }
    pub(super) fn remember_visible_source(&mut self, source: GroupSource) {
        if !self
            .settings
            .added_sources
            .iter()
            .any(|s| s.same_source(&source))
        {
            self.settings.added_sources.push(source);
        }
    }
    pub(super) fn initialize_added_sources(&mut self) -> bool {
        if self.settings.added_sources_initialized {
            return false;
        }
        for source in self.source_candidates() {
            let wanted = match &source {
                GroupSource::Video(target) => self.sources.iter().any(|s| {
                    VideoTarget::for_source(s).as_ref() == Some(target)
                        && (self.settings.source_records(s)
                            || (self.settings.capture_all_displays
                                && matches!(s.kind, SourceKind::Monitor { .. })))
                }),
                GroupSource::Audio { app } => {
                    self.settings.capture_all_audio || self.settings.audio_apps.contains(app)
                }
                GroupSource::Microphone { id, .. } => {
                    self.settings.capture_all_mics || self.settings.microphones.contains(id)
                }
            };
            if wanted {
                self.remember_visible_source(source);
            }
        }
        for app in self.settings.audio_apps.clone() {
            self.remember_visible_source(GroupSource::Audio { app });
        }
        for app in self.settings.armed_apps.clone() {
            if !app.starts_with("Display ") && !app.starts_with("monitor:") && !self.settings.added_sources.iter().any(|s| matches!(s,GroupSource::Video(VideoTarget::Application { app: current, .. }) if current.eq_ignore_ascii_case(&app))) {
                self.remember_visible_source(GroupSource::Video(VideoTarget::Application { app, title:String::new() }));
            }
        }
        for id in self.settings.microphones.clone() {
            self.remember_visible_source(GroupSource::Microphone {
                name: self
                    .settings
                    .microphone_names
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| "disconnected microphone".into()),
                id,
            });
        }
        self.settings.added_sources_initialized = true;
        self.settings.capture_all_displays = false;
        self.settings.capture_all_audio = false;
        self.settings.capture_all_mics = false;
        true
    }
    pub(super) fn added_video_ids(&self) -> Vec<String> {
        let all: Vec<_> = self.sources.iter().map(|s| s.id.clone()).collect();
        self.settings
            .added_sources
            .iter()
            .filter_map(|s| match s {
                GroupSource::Video(target) => target
                    .resolve(&self.sources, &all, &self.live_id)
                    .map(|s| s.id.clone()),
                _ => None,
            })
            .collect()
    }
    pub(super) fn add_source_entry(&mut self, source: GroupSource) {
        self.remember_visible_source(source.clone());
        match source {
            GroupSource::Video(target) => {
                let all: Vec<_> = self.sources.iter().map(|s| s.id.clone()).collect();
                if let Some(s) = target.resolve(&self.sources, &all, &self.live_id).cloned() {
                    self.selected.insert(s.id.clone());
                    if self.default_id.is_empty() {
                        self.default_id = s.id.clone();
                    }
                    self.select_source(s.id);
                    if matches!(s.kind, SourceKind::Window { .. }) {
                        self.settings.remember_app(&s.app, Some(true));
                    }
                }
            }
            GroupSource::Audio { app } => {
                toggle(&mut self.settings.audio_apps, &app, true);
                self.settings.remember_app(&app, None);
            }
            GroupSource::Microphone { id, .. } => {
                toggle(&mut self.settings.microphones, &id, true);
                self.update_microphones();
            }
        }
        self.persist();
        self.sync_recording_sources();
    }
    pub(super) fn remove_source_entry(&mut self, source: &GroupSource) {
        self.settings
            .added_sources
            .retain(|s| !s.same_source(source));
        for bind in &mut self.settings.clip_bindings {
            bind.sources.retain(|s| !s.same_source(source));
            match source {
                GroupSource::Video(target) if bind.video.as_ref() == Some(target) => {
                    bind.enabled = false
                }
                GroupSource::Audio { app } => bind.tracks.audio_apps.retain(|s| s != app),
                GroupSource::Microphone { id, .. } => bind.tracks.microphones.retain(|s| s != id),
                _ => {}
            }
        }
        match source {
            GroupSource::Audio { app } => { toggle(&mut self.settings.audio_apps, app, false); self.settings.remember_app(app, None); }
            GroupSource::Microphone { id, .. } => { toggle(&mut self.settings.microphones, id, false); self.update_microphones(); }
            GroupSource::Video(VideoTarget::Application { app, .. }) => {
                if !self.settings.added_sources.iter().any(|s| matches!(s, GroupSource::Video(VideoTarget::Application { app: other, .. }) if app.eq_ignore_ascii_case(other))) {
                    self.settings.remember_app(app, Some(false));
                }
            }
            GroupSource::Video(VideoTarget::Monitor { name, .. }) => self.settings.armed_apps.retain(|s| s != name),
        }
        let allowed = self.added_video_ids();
        self.selected.retain(|id| allowed.contains(id));
        self.persist();
        self.sync_recording_sources();
    }
    pub(super) fn source_manager_ui(&mut self, ui: &mut egui::Ui) {
        self.groups_ui(ui);
        let all: Vec<_> = self.sources.iter().map(|s| s.id.clone()).collect();
        let mut remove = None;
        for (kind, heading) in [
            "displays",
            "applications",
            "application audio",
            "microphones",
        ]
        .iter()
        .enumerate()
        {
            ui.separator();
            ui.horizontal(|ui| {
                ui.heading(*heading);
                if ui
                    .add_enabled(!self.transitioning, egui::Button::new("+"))
                    .on_hover_text(format!("Add {heading}"))
                    .clicked()
                {
                    self.source_picker = Some(kind as u8);
                    self.search.clear();
                }
            });
            let entries: Vec<_> = self
                .settings
                .added_sources
                .iter()
                .filter(|s| {
                    category(s) == kind as u8 && entry_is_visible(s, &self.sources, &self.live_id)
                })
                .cloned()
                .collect();
            if entries.is_empty() {
                let remembered = self
                    .settings
                    .added_sources
                    .iter()
                    .any(|s| category(s) == kind as u8);
                ui.small(if remembered && (kind == 1 || kind == 2) {
                    "No added apps are open. They return here when opened."
                } else {
                    "Press + to add a source."
                });
            }
            for entry in entries {
                ui.push_id(format!("added-{entry:?}"), |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!self.transitioning, egui::Button::new("x"))
                            .on_hover_text("Remove from the source list and clip groups")
                            .clicked()
                        {
                            remove = Some(entry.clone());
                        }
                        ui.vertical(|ui| match &entry {
                            GroupSource::Video(target) => {
                                if let Some(source) =
                                    target.resolve(&self.sources, &all, &self.live_id).cloned()
                                {
                                    self.source_row(ui, &source);
                                } else {
                                    ui.label(target.label());
                                    ui.small("waiting for source");
                                }
                            }
                            GroupSource::Audio { app } => {
                                ui.horizontal_wrapped(|ui| {
                                    group_ui::drag_handle(ui, entry.clone());
                                    ui.label(app);
                                });
                                let mut armed = self.settings.audio_apps.contains(app);
                                if ui.checkbox(&mut armed, "rec").changed() {
                                    toggle(&mut self.settings.audio_apps, app, armed);
                                    self.settings.remember_app(app, None);
                                    self.persist();
                                    self.sync_recording_sources();
                                }
                                let mut muted = self.settings.muted_audio.contains(app);
                                if ui.checkbox(&mut muted, "mute in new clips").changed() {
                                    toggle(&mut self.settings.muted_audio, app, muted);
                                    self.persist();
                                }
                            }
                            GroupSource::Microphone { id, name } => {
                                ui.horizontal_wrapped(|ui| {
                                    group_ui::drag_handle(ui, entry.clone());
                                    ui.add(egui::Label::new(name).wrap());
                                });
                                let mut armed = self.settings.microphones.contains(id);
                                if ui.checkbox(&mut armed, "rec").changed() {
                                    toggle(&mut self.settings.microphones, id, armed);
                                    self.update_microphones();
                                }
                                if let Some(status) = self.microphone_status.get(id) {
                                    ui.small(if status.live {
                                        "live"
                                    } else {
                                        "waiting / unavailable"
                                    });
                                    ui.add(
                                        egui::ProgressBar::new(status.level.sqrt().clamp(0., 1.))
                                            .desired_height(6.)
                                            .fill(WHITE),
                                    );
                                } else if !self.microphones.iter().any(|m| &m.id == id) {
                                    ui.small("disconnected");
                                }
                            }
                        });
                    });
                });
            }
        }
        if let Some(source) = remove {
            self.remove_source_entry(&source);
        }
        if let Some(kind) = self.source_picker {
            let mut open = true;
            let mut add = None;
            let candidates = self.source_candidates();
            egui::Window::new("add source").id(egui::Id::new("add-recording-source")).open(&mut open).default_width(500.).show(ui.ctx(), |ui| {
                ui.text_edit_singleline(&mut self.search);
                let search = self.search.to_lowercase();
                egui::ScrollArea::vertical().max_height(420.).show(ui, |ui| {
                    let mut count = 0;
                    for candidate in candidates.iter().filter(|s| category(s) == kind && s.label().to_lowercase().contains(&search) && !self.settings.added_sources.iter().any(|added| added.same_source(s))) {
                        count += 1;
                        if ui.button(format!("+ {}", candidate.label())).clicked() { add = Some(candidate.clone()); }
                    }
                    if count == 0 { ui.label("No more matching sources. Open an app or connect an input, then refresh sources."); }
                });
                if ui.button("refresh sources").clicked() { self.refresh(); }
            });
            if let Some(source) = add {
                self.add_source_entry(source);
                self.source_picker = None;
            } else if !open {
                self.source_picker = None;
            }
        }
    }
    pub(super) fn validate_source_fixture(&mut self) -> anyhow::Result<()> {
        self.settings.added_sources.clear();
        self.settings.added_sources_initialized = true;
        self.settings.microphones.clear();
        self.settings.audio_apps.clear();
        let candidates = self.source_candidates();
        for kind in 0..4 {
            let source = candidates
                .iter()
                .find(|s| category(s) == kind)
                .unwrap()
                .clone();
            self.add_source_entry(source.clone());
            self.add_source_entry(source.clone());
            anyhow::ensure!(
                self.settings.added_sources.len() == kind as usize + 1,
                "Adding a source created duplicate entries"
            );
            self.remove_source_entry(&source);
            anyhow::ensure!(
                !self
                    .settings
                    .added_sources
                    .iter()
                    .any(|s| s.same_source(&source)),
                "Removed source still listed"
            );
            if let GroupSource::Microphone { id, .. } = &source {
                anyhow::ensure!(
                    !self.settings.microphones.contains(id),
                    "Removed mic still recording"
                );
            }
            if let GroupSource::Audio { app } = &source {
                anyhow::ensure!(
                    !self.settings.audio_apps.contains(app),
                    "Removed audio still recording"
                );
            }
            self.add_source_entry(source);
        }
        let saved = serde_json::to_vec(&self.settings)?;
        let restored: Settings = serde_json::from_slice(&saved)?;
        anyhow::ensure!(
            restored.added_sources.len() == 4 && self.added_video_ids().len() == 2,
            "Added sources did not persist or unadded sources leaked into list"
        );
        let app_entries: Vec<_> = self
            .settings
            .added_sources
            .iter()
            .filter(|s| matches!(category(s), 1 | 2))
            .cloned()
            .collect();
        let closed: Vec<_> = self
            .sources
            .iter()
            .filter(|s| matches!(s.kind, SourceKind::Monitor { .. }))
            .cloned()
            .collect();
        anyhow::ensure!(
            app_entries
                .iter()
                .all(|s| !entry_is_visible(s, &closed, "")),
            "Closed applications/audio remained visible"
        );
        let mut reopened = self.sources.clone();
        for source in &mut reopened {
            if let SourceKind::Window { hwnd, pid } = &mut source.kind {
                *hwnd += 1000;
                *pid += 1000;
                source.id = format!("reopened-{hwnd}");
                source.name = "reopened window with a new title".into();
            }
        }
        anyhow::ensure!(
            app_entries
                .iter()
                .all(|s| entry_is_visible(s, &reopened, "")),
            "Remembered application/audio did not reappear on reopen"
        );
        anyhow::ensure!(
            serde_json::to_vec(&self.settings)? == saved,
            "Hiding closed apps changed remembered settings"
        );
        self.groups_open = false;
        self.settings.preview_height = 180.;
        let thumbnail = self.settings.output_dir.join("fixture-thumbnail.png");
        image::RgbImage::from_pixel(320, 180, image::Rgb([35, 35, 35])).save(&thumbnail)?;
        for index in 0..24 {
            let directory = self
                .settings
                .output_dir
                .join("Clips")
                .join(format!("fixture-{index:02}"));
            std::fs::create_dir_all(&directory)?;
            let clip = Clip {
                id: format!("fixture-{index:02}"),
                name: format!("17-00-00-05-12-2026-monitor{}", index % 3 + 1),
                source: "monitor".into(),
                created: chrono::Local::now().to_rfc3339(),
                video: directory.join("fixture.mp4"),
                duration: 60.,
                fps: 60,
                audio: vec![],
                videos: vec![],
                thumbnail: thumbnail.clone(),
                manifest: directory.join("clip.json"),
            };
            std::fs::write(&clip.video, [0u8; 16 * 1024])?;
            clip.save()?;
            self.clips.push(clip);
        }
        println!(
            "PASS: displays, applications, audio and mic add/remove/dedup/persistence; unadded sources excluded; 24-clip vertical grid fixture"
        );
        Ok(())
    }
}
