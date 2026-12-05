# Changelog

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
