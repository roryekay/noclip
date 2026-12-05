# Changelog

## 0.6.2 — 2026-12-05

- Flash the white recording border once per enabled screen/application, instead of repeating it whenever a capture or encoder reconnects.
- Turning a source's rec off and on allows one fresh flash. Previews remain borderless.

Validation: 29 tests; native capture/encoder recovery verifies the flash stays consumed, re-enabling rec allows a fresh indicator, and the border still disappears after one second.

## 0.6.1 — 2026-12-05

- Fixed regular clipping when monitors are recording but the selected/default application is absent or unavailable.
- Automatically reconnect stopped screen/app captures with bounded retry backoff, without restarting healthy sources.
- Detect encoders that stop advancing and terminate only Noclip's owned encoder process so capture can recover.
- Bound capture shutdown so a blocked encoder stdin cannot freeze the backend and prevent future clips.
- Save group monitor videos when selected game audio or microphones are unavailable; show which inputs were omitted.
- Added per-source recording/warming/reconnecting status and persistent local diagnostic logs.

Validation: 29 tests, including blocked encoder shutdown; native monitor-only clipping, display/encoder recovery, and all three UI save routes with no application target.

## 0.6.0 — 2026-12-05

- Source groups with drag-and-drop, independent hotkeys, and per-file size limits.
- Separate ready-to-share MP4 outputs for each selected screen/app, using only the group's chosen audio and mics.
- Multiple-file selector in the export-ready drag-to-share window.
- Automatic recording of newly opened apps and remembered per-app recording/audio/mute/quality choices.
- Live source attachment without restarting other recordings; closed/reopened apps restore saved choices.
- N branding in the recorder, editor, tray, and native window icons.
- Background control wake-ups while hidden, preserving paused live preview/layout work.
- Preserved recording quality with GPU capture conversion/upload, reusable preview buffers, and bounded queues.

Validation: 27 unit/UI interaction tests, native recording/microphone/group export checks, app reopen tests with the recorder actually hidden, and tray restoration tests.

## 0.5.1

- Fixed Show Noclip after hiding or minimizing by waking and restoring the native main window.
