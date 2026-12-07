# Changelog

## 0.9.0 — 2026-12-06

- Display each saved clip folder's size at the bottom left of its card and the library total beside open clips folder. Measure all nested recording files in a background cache to keep the UI responsive.
- Left-drag trims included video/audio/mic tracks together with shared bounds and preserved offsets. Right-drag trims only the chosen track. Linked drags undo in one step.
- Remember verified export results across restarts. Unchanged renders reopen the existing share popup immediately; changes to edits, output options, source assets, or the output file invalidate reuse.

Validation: 37 tests, clippy, primary/secondary drag checks, linked boundary and offset tests, nested recording-size checks, native unchanged-export popup reuse without rewriting media, and clip/editor UI renders.

## 0.8.1 — 2026-12-05

- Hide closed added applications and application-audio rows without removing their saved choices. Show them again automatically when their app returns, including changed window titles and process IDs.
- Keep the saved clip grid visible below the preview; remove the view clips/collapse bar.

Validation: 32 tests, clippy, source close/reopen visibility checks with saved settings retained, and native clip-grid rendering.

## 0.8.0 — 2026-12-05

- Show **clipping...** immediately after a clip request, keep it visible through saving, and replace it with success/failure without changing focus or recorder state.
- Display every saved screen on a separate selectable timeline row for quick preview/export switching.
- Give screen, app-audio, and mic tracks independent piece handles, cuts at the playhead, piece deletion, reset, and undo. Save those edits per source with migration of older projects.
- Preview and export kept screen pieces in order, with independent audio trims/silence and synchronized audio across removed screen intervals. Preserve strict byte caps and manual original-quality saves.

Validation: 32 tests, native progress-notice lifecycle/focus checks, real multi-piece video/audio exports with decoded silence/signal alignment and size-cap checks, editor layout render, and monitor clip routes while hidden/minimized/maximized.

## 0.7.0 — 2026-12-05

- Add displays, applications, audio, and microphones through searchable **+** pickers. Only added sources are shown; **x** removes them from recording and groups. Source lists persist and existing armed choices migrate.
- Replace the horizontal clip strip with a vertical thumbnail grid and per-clip trash icons. Recording folders go to Windows Recycle Bin; unrelated files and separate exports are retained.
- Keep replay history through temporary encoder load using real timestamps instead of restarting after a frame backlog. Use actual segment timing when saving variable-frame-rate footage.
- Require the full requested replay duration and show warm-up progress instead of silently saving shorter clips. New groups default to the global replay length.
- Align packet-copy group sharing to the requested range without keyframe lead-in; manual save-original behavior is retained.

Validation: 30 tests, clippy, native 60-second recording with a deliberate stall, source picker/list persistence checks, clip grid rendering, monitor save routes, and real group video/audio exports.

## 0.6.3 — 2026-12-05

- Show a small black-and-white **clip captured** notice in the active display's top-right corner after a successful regular or group save. It closes after three seconds without taking focus or intercepting clicks, and is excluded from recordings.
- Keep the recorder hidden, minimized, maximized, or open as it was. Clip errors use a passive **clip failed** notice rather than restoring the app.
- Group clips no longer open the share window automatically. Open **clips → share last group** when ready to drag the saved files; manual editor exports still open their share window.
- Clip hotkeys always save directly. The explicit **clip another app** button still opens the source chooser.

Validation: 29 tests, clippy, native notification focus/lifetime/placement checks, and real monitor saves while hidden, minimized, and maximized.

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
