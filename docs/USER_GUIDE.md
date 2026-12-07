# NOCLIP

A native Rust Windows replay recorder with a black-and-white, pixel-font interface.

## Run

Open `dist/Noclip-0.9.0/Noclip.exe`. Quit older running copies from the tray menu first so they release the clip hotkey and any older capture outlines. Friends can extract the ZIP and run the app without installing Rust. Keep the bundled video tools and runtime files beside the executable.

Requires 64-bit Windows 11 for the supported configuration, current graphics drivers, and an available encoder. Application audio uses Windows process-loopback capture (build 20348+). Hardware recording supports NVIDIA NVENC, AMD AMF, and Intel Quick Sync, with an explicit CPU option and automatic CPU fallback when no hardware encoder passes the startup probe.

The recorder stays on one page: settings expand on the left and saved clips stay visible below the preview. The entire left sidebar scrolls as one list, with full names for microphone inputs, displays, applications, and app audio. Clicking a clip thumbnail opens a dedicated editor window. Recording continues in the background while you edit. The small **N** logo stays at the top left and also appears in the tray and native window icons; panel dividers and both native windows can be resized.

**Add sources explicitly** with the **+** beside each section. Sources outside the added list are hidden and are not automatically recorded. Added applications keep their rec, audio, mute, and quality choices when they reopen; removing one with **x** stops its capture and removes it from groups. Existing armed sources migrate into the list on upgrade. Stopping recording globally pauses all video recording.

Source discovery checks window identities once per second and only enumerates audio/devices when that set changes. Capture sessions for other sources remain running when an app opens or closes. Per-app quality edits save automatically and apply on reopen or when recording restarts. Rec and app audio toggles apply live. The replay remains ready for new apps if the last recorded app closes. Each additional recorded application needs its own encoder and can increase CPU/GPU usage.

Under **microphones**, press **+** to add any number of physical or virtual input devices. Each microphone becomes an independent audio track alongside application audio. The Windows default is labeled; saved selections use device IDs, so changing the Windows default or connecting a similarly named microphone does not silently change the selected device. A level meter and live status show input activity. You can enable or disable mics during recording without restarting video; newly enabled tracks begin at that moment and have silence before it. Refresh sources after connecting inputs. Previously selected unavailable inputs remain labeled **disconnected** until removed or reconnected. Windows microphone access must be allowed.

The live preview follows the last focused application that is being recorded, or its recorded display. Returning to Noclip keeps that last source visible. Disable **preview follows last recorded app** in Settings for manual selection. This does not change the hotkey's default clip source or recorded microphone choices. Drag the preview's bottom-right corner to resize it freely; its size is remembered. **fit preview** restores automatic sizing. Large previews can be scrolled horizontally and vertically.

The UI and live preview target 60 FPS while their window has focus and 15 FPS in the background. When the recorder is hidden or minimized, preview capture, conversion, and UI layout pause, while hotkeys and the replay buffer continue. Minimizing the editor pauses its playback. Recorded resolution and FPS remain controlled by recording settings; the UI rate does not lower recording quality. Editor playback supports up to 60 FPS when available in the recording.

Enable **start recording when Noclip opens** in Settings to start the saved source/mic selection automatically on the next launch. Select sources and start recording once to save the selection first. If no saved source is available, automatic app recording keeps the buffer ready for an app to open; otherwise the app explains what to select. This setting does not add Noclip to Windows startup.

Enable **launch with Windows (sign-in)** in Settings to start Noclip in the tray when you sign in. **Start recording when Noclip opens** independently controls whether the saved source selection starts recording. Opening another copy of this version shows the running copy instead of starting more recorders. Keep the portable folder in its installed location; opening it after a move refreshes its startup path.

Under **Settings → specific clip binds**, add a bind, click its key button, then press and release a shortcut. Choose one recorded display or application, its clip length, and exactly which application audio and microphone tracks it should keep. Empty audio/mic selections produce a silent clip. Enabled binds arm their selected inputs the next time recording starts. After changing video/app audio inputs, restart recording to begin buffering those sources. The main clip button/default key still retains the full recording project.

A custom bind creates a project containing only its selected video and audio, including the chosen microphone IDs. Other screens and audio are not copied into that saved project. Its independent replay length can reduce its size further without changing the recording quality. Selected sources that are not recording produce an actionable error instead of saving a different source.

After an export or original-quality save finishes, a separate **export ready** window opens automatically, even when the editor was closed while the job ran. Drag its large thumbnail/file tile into a chat or another app, or use **show in folder**. It shows the actual file size and does not upload anything automatically. The editor's **share window** button reopens it later.

Expand **groups** in the left sidebar and click **+ new group**. Drag a source's **::** handle into the group's outlined area: displays, app windows, app audio, and microphone inputs each have a handle. **+ add source** provides the same choices without dragging. Remove a member with its **x**. Give the group a name, choose its replay length, and click the key button to press/release a new shortcut. Group settings and binds are remembered.

Adding sources to an enabled group arms those inputs while recording is on. A group needs at least one display/app window; add exactly the audio and mic tracks wanted in its finished files. The group hotkey or **clip group** saves **one separate MP4 per selected video source**, each containing only the group's selected audio/mics mixed into one sharing track. Other recordings are excluded from its saved project. The editor and share window stay closed. Open **share last group** below the preview for a file selector and drag each finished clip into Discord or another app.

Groups default to the global replay length and original video quality without video re-encoding. Ready-to-share files are aligned to the requested replay range, without extra keyframe lead-in. Existing custom group lengths remain configurable. Enable **limit each file's size** for automatic trimmed/compressed exports with a per-file MB cap. Actual byte limits are checked. The source recording project stays in the clip library as well. Missing video sources produce an error rather than saving a different screen. Unavailable selected app audio or mics are omitted with a notice so they do not block a monitor clip.

Monitor-only clipping does not require selecting an application. The regular clip action uses the configured source when ready, then falls back to a recorded monitor if the selected app is unavailable. Group video choices stay exact. Stopped captures reconnect automatically, and stalled encoder processes are recovered without restarting healthy sources. Source rows show recording, warming, or reconnecting status. Local diagnostics are written to `%LOCALAPPDATA%/Noclip/data/logs/noclip.log`; these logs are not included in downloads or uploaded automatically.

Previews and recordings use borderless capture. Each screen or application flashes a thin white border once for one second when recording is enabled, then the border disappears. Automatic capture/encoder reconnects do not repeat it; turning rec off and on allows one fresh flash. The flash follows a moving window, does not take focus or intercept clicks, and is excluded from captured footage. Previewing alone does not flash. Windows' borderless-capture permission must be allowed; Noclip requests it through the Windows capture API.

1. Press **+** beside displays, applications, application audio, or microphones. Choose a source from the searchable list to add it and enable recording. Only added sources appear in the sidebar, with their full names. Their **x** removes them from recording and groups. **rec** can pause a source while keeping it listed. Previously armed sources are carried into the list on upgrade; choices are remembered across launches.
2. Choose **use as default** beneath the selected application to make it the hotkey's default source. Previewing another application or editing a clip does not change that default.
3. Add the application audio and microphone inputs you want with their **+** buttons. Several mics can be added at once; their tracks stay separate. Mute defaults affect new clips' initial export mix; original tracks are retained.
4. Set resolution, FPS, and replay duration above the preview. Expand **settings** for bitrate, encoder, keybind, and save location. The selected application's **quality** control allows a recording override.
5. Click **start recording**, wait for the full replay duration (60 seconds by default), then press **clip** or your keybind (initially **Ctrl+Shift+F8**). Added applications resume their saved recording choices when reopened. Unadded applications are not automatically recorded. Click the keybind button, press a new key or combination, and release it to save. Single keys such as **F8** are supported. **Esc** cancels; shortcuts in use by another app are rejected. **clip another app** opens the source chooser. Hotkeys save directly without bringing Noclip forward.
6. A hotkey save keeps every available armed screen/application against the same timeline, plus independent application audio tracks. Pressing clip immediately shows **clipping...** while saving is underway. It stays until success or failure. A successful save replaces it with **clip captured** in the active display's top-right corner for three seconds. It does not take focus, intercept clicks, appear in recordings, or change Noclip's window state. Errors show **clip failed** quietly; open Noclip for the full error. It stays in the clip library immediately; exporting is optional. New recording and suggested export names use `HH-MM-SS-DD-MM-YYYY-application` or `HH-MM-SS-DD-MM-YYYY-monitorN`.
7. The saved clip grid is always visible below the preview. Scroll vertically through its thumbnails. Click a thumbnail to open its editor. Each card's trash-can icon moves the recording folder to Windows Recycle Bin, including its source media and edit project; separate exported files remain. Deletion is disabled while that clip is exporting. Restore accidental deletions through Recycle Bin, then reopen Noclip. Choose a saved video source on the left. The **x** beside each source removes it from this edit; **undo source removals** restores it. Original recordings are retained and at least one source stays available. Saving/exporting uses the selected screen. Each saved screen/application has its own timeline row; click its row or source tile to switch preview and export selection. Audio and microphone tracks have their own rows too. Left-drag a piece or its white ends to trim the included video/audio/mic tracks together, preserving their existing offsets and respecting shared bounds. Right-drag to trim only that piece on that track. A linked drag is undone as one edit. Move the playhead with the ruler, then press that row's **cut** or **cut at playhead** to split only the selected track. Select a split piece and press **delete piece** to remove it. **Undo edit** restores the last track edit; **reset track** restores that track's full recording. Audio also has include, volume, and solo controls. Edits save automatically to `edit.json` and restore when reopened.
8. Use **save original** to save the full chosen video at its recorded resolution, FPS, and encoded video quality. It copies video packets without re-encoding; selected audio is muxed to AAC for MP4 playback. It ignores trim and canvas changes. The recording assets in the library are kept as well.
9. Use **export edit** or **export edited screen** for an MP4 of every kept piece on the selected screen. Screen gaps are joined in order and matching audio time is removed with them. Audio-only gaps stay silent and do not move the screen footage. Other screens retain their independent edits. Choose original, portrait 9:16, or square 1:1 canvas, resolution/FPS, and a file-size preset or custom MB cap. Portrait/square canvases fit the full video with black padding. Export uses two-pass encoding, checks the actual byte count, and retries if necessary. A result that still exceeds the cap is not published as successful.
10. Once a file is ready, drag its tile from the automatic export-ready window, or grab **drag saved file** in the bottom share bar and drop it into another app, such as a chat's attachment area. **show in folder** opens its location for conventional file dragging. The share bar reports its actual size.

By default selected audio is mixed into one AAC track for sharing. Enable **separate audio tracks** when you want independent tracks in another editor. Most sharing players play only one audio stream, so use the default mix when sharing.

The editor has native inline video and audio playback. Space toggles playback; left/right arrows step through the selected video's frames when not editing a text field. **mute preview** silences monitoring without changing export track selection. **back to recorder** closes the editor and returns to capture controls.

Older clips remain editable as single-source projects. A source can be selected only if it was saved with that replay. New saves retain every armed, available video source. Application audio tracks represent process playback output; microphone tracks represent their selected capture endpoint.

**Hide** keeps the app in the system tray. Closing the window while recording also hides it. The tray menu can show the app, save a replay, or quit. Recording on launch is optional. Windows sign-in launch is controlled separately in Settings.

Version 0.5.1 fixes **Show Noclip** after hiding or minimizing. Tray commands wake the root UI immediately; showing the recorder first restores its native Windows window, then brings it forward. This does not restart recording.

Display labels are consecutive (Display 1, 2, 3). Capture uses the physical Windows device identity, so a device named `DISPLAY8` can correctly appear as Display 3. Saved display choices are migrated by device identity when numbering changes.

## Storage and performance

The live preview scales and converts frames in a background worker with bounded queues. The editor caches audio waveforms as textures, converts decoded frames off the UI thread, and cleans up stopped playback asynchronously. Scrubbing uses a smaller temporary preview and refines to full preview resolution when released; export resolution is unchanged. Idle redraws are reduced while editing or minimizing the recorder.

The save folder defaults to `Videos/Noclip`:

- `Buffer`: bounded, compressed two-second video segments and separate stereo audio segments. Recording stops and removes its temporary segments when the app exits normally; encoder logs remain for diagnosis.
- `Clips`: saved video sources, separate WAV audio tracks, thumbnails, a `clip.json` source manifest, and an `edit.json` project. Source media remains intact when saving edits or exporting.
- `Originals`: the suggested destination for original-quality standalone MP4 saves.
- `Exports`: the suggested destination for shareable MP4 files.

Settings live in `%APPDATA%/Noclip/config/settings.json` (the exact path follows the Windows known-folder API).

Each selected video source needs an independent encoder session. Recording all applications simultaneously can use substantial GPU, CPU, memory bandwidth, and disk space. Capture scales and converts BGRA to NV12 on the GPU when supported. A bounded worker reads reusable staging textures without spinning on unfinished GPU work. The hardware encoder receives NV12 directly, avoiding software color conversion/scaling. For AMD AMF and NVIDIA NVENC, a real compatibility probe at the recording dimensions enables D3D11 encoder upload automatically. Unsupported devices keep the compatible upload or BGRA capture path. Preview conversion uses SIMD and recycled image buffers, and video pipes use larger buffers to reduce small I/O operations. Resolution, FPS, bitrate, and encoder quality settings are retained. Export uses the CPU for predictable two-pass file-size control; recording uses the selected hardware encoder.

On this machine, the final 0.5.0 automatic path measured **3.28–3.95% combined app and encoder CPU** while recording all three displays at 60 FPS and 16 Mbps each: two at 1920×1080 and one at its native 1440×900. All three encoded approximately 60 frames per second. This measurement includes application audio and preview CPU conversion. A separate run with the actual native UI drawing and driver presentation work included measured **5.00% combined CPU**, at 60.35 UI updates per second with 100% focus. The UI pacer compensates for egui's predicted-frame adjustment to avoid unnecessary redraws. GPU utilization is separate. Results depend on hardware, source count, content, and system load. Close older copies before comparing Task Manager usage: version 0.5.0 prevents duplicates among new copies, but cannot replace already-running 0.4.0 recorders without losing their replay buffers.

A later 0.6.0 run with the window watcher and actual background controls enabled measured **6.84% focused / 6.98% hidden**, recording the same three displays. UI updates were about 59/sec focused and 4/sec hidden; preview/layout work remained paused while hidden. These runs used the system's current load and left the older recorder running. They are observations rather than a fixed CPU guarantee. Automatic recording of additional apps adds independent encoders; groups reduce which sources are saved, while the armed sources still determine recording load.

Saving requires the complete requested history and waits briefly for the segments containing the hotkey moment to finish. A warming or reconnected source reports how many seconds are available and does not silently create a short clip. Optional newly added sources are left out of a regular replay until they cover its full timeline. Groups wait for every chosen video source. Saved videos keep keyframe lead-in with synchronization offsets; the editor's shared clock and exports account for those offsets. A newly added video source joins another source's saved project once it covers that replay period (within the two-second segment tolerance); it does not truncate the established source's replay while warming up. You can clip the new source directly after its own buffer warms up. Original-quality MP4 saves keep the full video and can include up to two seconds before the edit timeline. Their audio is delayed to stay aligned. The live preview targets up to 1920x1080 at 60 FPS while focused and 15 FPS in the background and reuses recording frames when available; recording FPS is configured independently. Minimized windows may freeze, and protected video may be black. Exclusive fullscreen games can require display capture or borderless mode. Capturing a display records everything visible on it. App audio is isolated by process tree, not browser tab. Video/app audio selections and microphone inputs can be changed live. Global capture defaults and encoder changes require restarting recording; per-app quality applies to newly started captures of that app.

## Develop

Install stable Rust with the MSVC toolchain and Visual Studio C++ build tools. Put `ffmpeg.exe` and `ffprobe.exe` on PATH or choose FFmpeg in Settings.

```powershell
cargo run
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
./scripts/package.ps1 -BundleName Noclip-0.9.0
```

Additional end-to-end checks:

```powershell
cargo run -- --self-test
cargo run -- --capture-test
cargo run -- --editor-test
cargo run -- --display-test
cargo run -- --border-test
cargo run -- --notification-test
cargo run -- --capture-mic-test
cargo run -- --performance-test
cargo run -- --performance-ui-test
cargo run -- --tray-test
cargo run -- --auto-apps-test
cargo run -- --groups-test
cargo run -- --clip-recovery-test
cargo run -- --monitor-ui-test
```

`--self-test` checks legacy single-source exports, trim duration, byte limits, multiple/muted audio streams, and overwrite protection. `--capture-test` opens two dedicated windows with quiet test tones, records both video and audio sources into each replay, validates shared clocks and live frame feeds, then exports under a byte cap. `--editor-test` generates two offset video sources and two audio tracks, checks source selection/alignment, portrait sizing, strict file limits, original-video packet hashes, waveform generation, edit persistence, Windows file-drag payloads, and native video/audio playback. Tests write timestamped media and `PASS.txt` reports under `test-output`.

To render the actual editor UI with a generated fixture for layout inspection:

`--display-test` checks every connected monitor's device mapping and actual preview frame delivery without saving screen pixels. `--editor-test` also checks source-removal persistence and writes CPU layout/tessellation measurements to `performance.txt` (GPU presentation and recording load are excluded).

`--border-test` checks borderless frame delivery and the actual white indicator's color, one-second lifetime, click-through/no-activation styles, capture exclusion, and native window cleanup. `--replay-duration-test` checks a real 60-second recording through a deliberate three-second stall, rejects short warm-up saves, and verifies the ready-to-share file duration. `--sources-ui-test SCREENSHOT` checks source add/remove/deduplication and saved choices for all four types and renders a 24-clip grid. The implementation follows the [Windows capture border API](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.isborderrequired).

`--notification-test` checks the native clip notice's top-right placement, three-second lifetime, click-through/no-activation styles, capture exclusion, foreground preservation, and cleanup. `--monitor-ui-test` saves real monitor clips through the regular, button, and group routes while checking hidden/minimized/maximized window states and that group saves do not open the editor or share window.

`--capture-mic-test` records all currently active microphone endpoints along with two generated test windows and their isolated audio. It validates independent 48kHz tracks, simultaneous capture, mic switching without restarting video, and automatic recording on launch. Its native UI check also verifies that hiding the recorder stops preview updates while recording frames keep advancing. Media stays local under `test-output`.

`--dashboard-ui-test C:\path\to\dashboard-preview.png` renders a generated layout fixture with full source names and microphone meters without using real source footage or changing user settings.

`--bindings-ui-test C:\path\to\bindings-preview.png` renders the expanded settings and custom bind controls. `--share-ui-test FILE THUMBNAIL SCREENSHOT` renders the export-ready file tile. `--performance-ui-test` runs a temporary recording with the actual focused native recorder UI and reports combined app/encoder CPU; it does not modify user preferences.

`--tray-test` posts the real Windows tray menu command after hiding and minimizing a native recorder window, twice each. It verifies native visibility and UI resumption without changing user settings, hotkeys, or replay buffers.

`--auto-apps-test` opens and closes generated application windows with the recorder actually hidden. It verifies automatic attachment, unchanged existing recording feeds, a remembered quality profile on reopen, primary replay duration after adding a new source, and remembered rec/audio/mute choices. Settings and recordings stay in its isolated test folder. `--performance-ui-test --hidden-window` measures the native hidden recorder with discovery and background controls active.

`--groups-test` records two generated windows plus all active mics and checks exact group membership, separate ready-to-share MP4 outputs, one mixed sharing audio stream, packet-preserving original video, silent groups, and an automatic compressed file under 400000 bytes. `--groups-ui-test SCREENSHOT` renders the actual group controls with generated fixture sources. `--share-ui-test` also accepts the generated `group-outputs.json` list as its FILE argument for checking the multiple-file selector.

```powershell
cargo run -- --editor-ui-test C:\path\to\test-output\editor-fixture\clip.json C:\path\to\editor-preview.png
```

## Distribution and licenses

The portable bundle includes the app, FFmpeg tools, font license, and documentation. FFmpeg is an external executable; this project does not link Rust code against FFmpeg libraries. The included Gyan full build is GPL-enabled. The packaging script includes its build identity, FFmpeg's GPL license, and source/build information. If you redistribute binaries, retain the notices and fulfill the corresponding source obligations for the exact FFmpeg build you distribute; see `THIRD_PARTY.md`.

Noclip code is MIT-licensed. Silkscreen is licensed under the SIL Open Font License; its notice is in `assets/Silkscreen-OFL.txt`.


`--performance-test` measures the current app and its own encoder processes with three UI-preview workloads, confirms GPU NV12 conversion, and checks per-source encoded frame rates. It records temporary buffers only and leaves other running copies alone. Reports in `test-output` exclude UI layout/GPU presentation and are specific to the current machine/load. Recording resolution, FPS, bitrate, and encoder quality are retained.

Under sustained encoder load, video uses real timestamps and up to the selected FPS, preserving elapsed replay duration and configured image quality. Temporary FPS drops no longer force the encoder to restart and erase its buffer. Recording fewer added video sources reduces load.

![Independent screen and audio tracks](images/editor.png)

Playback follows the selected screen's kept pieces and applies independent audio/mic trims. Cuts and trims are nondestructive; the original recorded files remain intact. **Save original** still saves the full selected source without applying timeline cuts.

Added applications and application audio are shown only while the app is open. Closing an app hides its rows without forgetting its recording/audio/mute/quality choices; its remembered rows return when it reopens. The saved clip grid stays visible without a view/collapse button.

Each clip card shows the total size of its recording folder at the bottom left; the total for saved clips appears beside **open clips folder**. Sizes include all saved screen and audio assets, are read in the background, and refresh after recording/deletion and periodically while viewing the grid.

Exports created with 0.9 are remembered across restarts. If the selected screen, edits, audio, export settings, source files, and existing output are unchanged, pressing export again immediately reopens the ready-to-share popup, without a file picker or another encode. Changing render settings/edits or deleting/changing the saved output requests a new export. Older exports can still be opened with **share window**; they gain automatic reuse after their first export with this version.
