use super::*;
use crate::model::{EditTrack, TrackEdit};

impl ClipEditor {
    pub(super) fn select_edit_track(&mut self, track: EditTrack, piece: usize) {
        if matches!(track,EditTrack::Video(index) if self.project.removed_videos.contains(&index)) {
            return;
        }
        self.selected_track = track;
        self.selected_piece = piece.min(self.project.edit(track).segments.len().saturating_sub(1));
        if let EditTrack::Video(index) = track {
            if self.project.video_index != index {
                self.stop();
                self.project.video_index = index;
                self.request_frame(true);
            }
            self.project.sync_video_range();
        }
    }
    fn remember_edit(&mut self, track: EditTrack) {
        self.undo_edits
            .push(vec![(track, self.project.edit(track).clone())]);
        if self.undo_edits.len() > 50 {
            self.undo_edits.remove(0);
        }
    }
    fn remember_linked_edit(&mut self, anchor: EditTrack) {
        let mut tracks = self.project.active_edit_tracks();
        tracks.sort_by_key(|track| *track != anchor);
        self.undo_edits.push(
            tracks
                .into_iter()
                .map(|track| (track, self.project.edit(track).clone()))
                .collect(),
        );
        if self.undo_edits.len() > 50 {
            self.undo_edits.remove(0);
        }
    }
    fn split_track(&mut self, track: EditTrack) {
        let mut edit = self.project.edit(track).clone();
        if let Some(piece) = edit.split(self.cursor) {
            self.remember_edit(track);
            *self.project.edit_mut(track) = edit;
            self.select_edit_track(track, piece);
            self.stop();
            self.changed();
            self.status = "Cut at playhead. Select either piece to trim it or remove it.".into();
        } else {
            self.status = "Place the playhead inside a piece to cut it.".into();
        }
    }
    pub(super) fn multitrack_timeline(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("timeline").size(19.));
            if ui
                .add_enabled(!self.busy, egui::Button::new("cut at playhead"))
                .clicked()
            {
                self.split_track(self.selected_track);
            }
            let count = self.project.edit(self.selected_track).segments.len();
            let can_delete = match self.selected_track {
                EditTrack::Video(_) => count > 1,
                EditTrack::Audio(_) => count > 0,
            };
            if ui
                .add_enabled(!self.busy && can_delete, egui::Button::new("delete piece"))
                .clicked()
            {
                self.remember_edit(self.selected_track);
                self.project
                    .edit_mut(self.selected_track)
                    .segments
                    .remove(self.selected_piece.min(count - 1));
                self.selected_piece = self.selected_piece.min(count.saturating_sub(2));
                self.stop();
                self.changed();
            }
            if ui
                .add_enabled(
                    !self.busy && !self.undo_edits.is_empty(),
                    egui::Button::new("undo edit"),
                )
                .clicked()
            {
                let edits = self.undo_edits.pop().unwrap();
                let track = edits[0].0;
                for (track, edit) in edits {
                    *self.project.edit_mut(track) = edit;
                }
                self.select_edit_track(track, 0);
                self.stop();
                self.changed();
            }
            if ui
                .add_enabled(!self.busy, egui::Button::new("reset track"))
                .clicked()
            {
                self.remember_edit(self.selected_track);
                *self.project.edit_mut(self.selected_track) =
                    TrackEdit::single(0., self.clip.duration);
                self.selected_piece = 0;
                self.stop();
                self.changed();
            }
            ui.small(format!(
                "{} export",
                timecode(self.project.video_edits[self.project.video_index].duration())
            ));
        });
        ui.small("Left-drag trims all source tracks together; right-drag trims only this track. White ends shorten/extend pieces. Cut splits the selected track.");
        let label_width = 200.;
        ui.horizontal(|ui| {
            ui.allocate_exact_size(Vec2::new(label_width, 24.), egui::Sense::hover());
            let (rect, response) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), 24.),
                egui::Sense::click_and_drag(),
            );
            for i in 0..=10 {
                let x = rect.left() + rect.width() * i as f32 / 10.;
                ui.painter().text(
                    egui::pos2(x, rect.top()),
                    if i == 10 {
                        egui::Align2::RIGHT_TOP
                    } else {
                        egui::Align2::LEFT_TOP
                    },
                    timecode(self.clip.duration * i as f64 / 10.),
                    FontId::monospace(10.),
                    WHITE,
                );
                ui.painter().line_segment(
                    [
                        egui::pos2(x, rect.bottom() - 5.),
                        egui::pos2(x, rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, WHITE),
                );
            }
            if (response.clicked() || response.dragged())
                && let Some(p) = response.interact_pointer_pos()
            {
                self.seek(self.time_at(rect, p.x), response.drag_stopped());
            }
        });
        let videos = self.clip.video_tracks();
        egui::ScrollArea::vertical()
            .id_salt("editor-track-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, video) in videos.iter().enumerate() {
                    if !self.project.removed_videos.contains(&index) {
                        self.edit_track_row(ui, EditTrack::Video(index), &video.name, label_width);
                    }
                }
                for index in 0..self.clip.audio.len() {
                    self.edit_track_row(
                        ui,
                        EditTrack::Audio(index),
                        &self.clip.audio[index].name.clone(),
                        label_width,
                    );
                }
            });
    }
    fn edit_track_row(
        &mut self,
        ui: &mut egui::Ui,
        track: EditTrack,
        name: &str,
        label_width: f32,
    ) {
        ui.push_id(track, |ui| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(label_width, 68.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(label_width);
                        if ui
                            .selectable_label(
                                self.selected_track == track,
                                RichText::new(name).size(11.),
                            )
                            .on_hover_text("Select this track")
                            .clicked()
                        {
                            self.select_edit_track(track, 0);
                        }
                        ui.horizontal(|ui| {
                            ui.small(match track {
                                EditTrack::Video(i) => format!("V{}", i + 1),
                                EditTrack::Audio(i) => format!("A{}", i + 1),
                            });
                            if ui
                                .add_enabled(!self.busy, egui::Button::new("cut"))
                                .clicked()
                            {
                                self.split_track(track);
                            }
                            if let EditTrack::Audio(index) = track {
                                let mut enabled = self.project.gains[index] > 0.;
                                if ui
                                    .checkbox(&mut enabled, "on")
                                    .on_hover_text("Include audio in export and preview")
                                    .changed()
                                {
                                    self.project.gains[index] = if enabled { 1. } else { 0. };
                                    self.audio_changed();
                                }
                                if ui.small_button("solo").clicked() {
                                    if self
                                        .solo_before
                                        .as_ref()
                                        .is_some_and(|(solo, _)| *solo == index)
                                    {
                                        self.project.gains = self.solo_before.take().unwrap().1;
                                    } else {
                                        let previous = self.project.gains.clone();
                                        self.solo_before = Some((index, previous));
                                        self.project.gains.fill(0.);
                                        self.project.gains[index] = 1.;
                                    }
                                    self.audio_changed();
                                }
                            } else if self.project.video_index
                                == match track {
                                    EditTrack::Video(i) => i,
                                    _ => usize::MAX,
                                }
                            {
                                ui.small("preview");
                            }
                        });
                        if let EditTrack::Audio(index) = track {
                            ui.spacing_mut().slider_width = 110.;
                            if ui
                                .add(
                                    egui::Slider::new(&mut self.project.gains[index], 0.0..=2.0)
                                        .show_value(false),
                                )
                                .changed()
                            {
                                self.audio_changed();
                            }
                        }
                    },
                );
                let (rect, row) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 68.),
                    egui::Sense::click(),
                );
                let painter = ui.painter().with_clip_rect(rect);
                painter.rect_filled(rect, 0., Color32::from_gray(12));
                painter.rect_stroke(
                    rect,
                    0.,
                    Stroke::new(1.0_f32, Color32::from_gray(80)),
                    egui::StrokeKind::Inside,
                );
                let texture = match track {
                    EditTrack::Video(i) => self.source_thumbnails.get(i),
                    EditTrack::Audio(i) => self.wave_textures.get(i),
                }
                .and_then(|t| t.as_ref());
                if let Some(texture) = texture {
                    let area = if matches!(track, EditTrack::Video(_)) {
                        Rect::from_min_size(rect.min, Vec2::new(110., rect.height()))
                    } else {
                        rect
                    };
                    painter.image(
                        texture.id(),
                        area,
                        Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                        Color32::from_gray(150),
                    );
                }
                if row.clicked()
                    && let Some(p) = row.interact_pointer_pos()
                {
                    self.select_edit_track(track, 0);
                    self.seek(self.time_at(rect, p.x), true);
                }
                let segments = self.project.edit(track).segments.clone();
                for (piece, segment) in segments.iter().enumerate() {
                    let x1 =
                        rect.left() + rect.width() * (segment.start / self.clip.duration) as f32;
                    let x2 = rect.left() + rect.width() * (segment.end / self.clip.duration) as f32;
                    let block = Rect::from_min_max(
                        egui::pos2(x1, rect.top()),
                        egui::pos2(x2, rect.bottom()),
                    );
                    let response = ui.interact(
                        block,
                        ui.id().with(piece),
                        if self.busy {
                            egui::Sense::hover()
                        } else {
                            egui::Sense::click_and_drag()
                        },
                    );
                    let selected = self.selected_track == track && self.selected_piece == piece;
                    painter.rect_filled(
                        block,
                        0.,
                        Color32::from_white_alpha(if selected { 35 } else { 12 }),
                    );
                    painter.rect_stroke(
                        block,
                        0.,
                        Stroke::new(if selected { 2.0_f32 } else { 1.0_f32 }, WHITE),
                        egui::StrokeKind::Inside,
                    );
                    let handle = 6_f32.min(block.width() / 3.);
                    painter.rect_filled(
                        Rect::from_min_size(block.min, Vec2::new(handle, block.height())),
                        0.,
                        WHITE,
                    );
                    painter.rect_filled(
                        Rect::from_min_size(
                            egui::pos2(block.right() - handle, block.top()),
                            Vec2::new(handle, block.height()),
                        ),
                        0.,
                        WHITE,
                    );
                    if block.width() > 100. {
                        painter.text(
                            block.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("{} / {}", piece + 1, timecode(segment.end - segment.start)),
                            FontId::monospace(11.),
                            WHITE,
                        );
                    }
                    if response.clicked() || response.secondary_clicked() || response.drag_started()
                    {
                        self.select_edit_track(track, piece);
                    }
                    let key = (track, piece);
                    if response.drag_started() {
                        if response.drag_started_by(egui::PointerButton::Primary) {
                            self.linked_drags.insert(key);
                            self.remember_linked_edit(track);
                        } else {
                            self.linked_drags.remove(&key);
                            self.remember_edit(track);
                        }
                    }
                    let mut drag = self.track_drags.remove(&key).flatten();
                    let mut start = segment.start;
                    let mut end = segment.end;
                    let change = trim_interaction(
                        ui,
                        &response,
                        rect,
                        self.clip.duration,
                        &mut start,
                        &mut end,
                        &mut drag,
                    );
                    if let Some(drag) = drag {
                        self.track_drags.insert(key, Some(drag));
                    }
                    if change.changed {
                        let lower = piece.checked_sub(1).map_or(0., |i| segments[i].end);
                        let upper = segments
                            .get(piece + 1)
                            .map_or(self.clip.duration, |s| s.start);
                        start = start.clamp(lower, (end - 0.05).max(lower));
                        end = end.clamp((start + 0.05).min(upper), upper);
                        if self.linked_drags.contains(&key) {
                            self.project
                                .trim_linked(track, piece, start, end, self.clip.duration);
                        } else {
                            self.project.edit_mut(track).segments[piece] =
                                crate::model::EditSegment { start, end };
                        }
                        self.stop();
                        self.changed();
                    }
                    if let Some(time) = change.seek {
                        self.seek(time, change.finished);
                    }
                    if change.finished {
                        self.linked_drags.remove(&key);
                    }
                }
                // Draw gaps after waveforms so removed/trimmed areas are visibly empty.
                let mut previous = 0.;
                for next in segments
                    .iter()
                    .map(|s| (s.start, s.end))
                    .chain(std::iter::once((self.clip.duration, self.clip.duration)))
                {
                    if next.0 > previous {
                        painter.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(
                                    rect.left()
                                        + rect.width() * (previous / self.clip.duration) as f32,
                                    rect.top(),
                                ),
                                egui::pos2(
                                    rect.left()
                                        + rect.width() * (next.0 / self.clip.duration) as f32,
                                    rect.bottom(),
                                ),
                            ),
                            0.,
                            Color32::from_black_alpha(220),
                        );
                    }
                    previous = next.1;
                }
                self.playhead(ui, rect);
            });
        });
        ui.add_space(5.);
    }
}
