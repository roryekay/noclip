# Noclip

A native Rust replay recorder and clip editor for Windows, with a black-and-white pixel interface.

## Download for Windows

### [Download Noclip — Windows x64 ZIP](https://github.com/roryekay/noclip/releases/latest/download/Noclip-Windows-x64.zip)

[All releases](https://github.com/roryekay/noclip/releases) · [Full user guide](docs/USER_GUIDE.md) · [Report a bug](https://github.com/roryekay/noclip/issues/new/choose)

1. Download the **Windows ZIP** above and **extract all files**. GitHub's “Source code” ZIP is for developers.
2. Open **Noclip.exe** in the extracted folder. Keep FFmpeg, FFprobe, and the runtime DLLs beside it. No Rust installation is needed.
3. Select the displays/apps and audio/mics to record, then click **start recording**.
4. Press **Ctrl+Shift+F8** to save a replay, or set your own shortcut. Quit older copies from the tray before upgrading.

Supported configuration: **64-bit Windows 11**, current graphics drivers, and an available video encoder. NVIDIA, AMD, and Intel hardware encoders are supported; a CPU fallback is available. This is an early release, so compatibility and performance can vary.

## What it does

- Record selected displays and application windows into a rolling replay buffer.
- Keep application audio and multiple microphones as independent tracks.
- Add displays, applications, application audio, and microphones with each section's **+** button. Only added sources appear in the sidebar.
- Browse the always-visible saved clips vertically and use each card's trash icon to move a recording to Windows Recycle Bin.
- Create named **groups** by dragging source handles into them; give each group its own hotkey.
- Save a separate, ready-to-share MP4 for each screen/app in a group, with only that group's selected audio and mics. The editor stays closed.
- Set an optional MB limit per exported file, then drag the finished clip directly into Discord or another app.
- Edit each screen, application audio, and mic on its own timeline row, with independent drag trims, cuts, piece deletion, and undo. Choose the screen to export; edited audio stays synchronized.
- Remember added apps' recording, audio, mute, and quality choices when they reopen.
- Optionally launch in the tray with Windows and start recording automatically.

![Noclip recorder and source groups](docs/images/recorder.png)

## Clip groups

Expand **groups → + new group**. Drag the **::** handles beside displays, apps, application audio, and microphone inputs into the group, or use **+ add source**. Give it a name and click its key button to set a shortcut.

The shortcut saves **one video per selected screen/app** and mixes only the chosen audio/mics into each file. A small **clip captured** notice confirms success without changing Noclip's window state or taking focus. Open **share last group** below the preview, choose the file from the dropdown, and drag its tile into another app. Groups default to original video quality; enable **limit each file's size** for automatic compression.

![Ready-to-share group clips](docs/images/sharing.png)

See the [user guide](docs/USER_GUIDE.md) for recording settings, app preferences, the editor, startup, storage, and troubleshooting.

## Build from source

Install stable Rust with the MSVC toolchain and Visual Studio C++ build tools. Put `ffmpeg.exe` and `ffprobe.exe` on PATH or choose FFmpeg in Settings.

```powershell
cargo build --release --locked
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
```

To make the portable Windows ZIP using a local FFmpeg distribution:

```powershell
./scripts/package.ps1 -FfmpegDirectory C:\ffmpeg\bin -BundleName Noclip-0.9.0
```

The [user guide](docs/USER_GUIDE.md#develop) documents native capture, microphone, editor, group, and tray regression checks. These require an interactive Windows desktop and suitable capture/audio devices.

## Storage and compatibility

Clips default to **Videos/Noclip**. Settings live in **%APPDATA%/Noclip/config/settings.json**. Original source recordings remain in the clip library when you edit or export them.

Each armed video source uses an independent encoder. Hardware, source count, and other system load affect performance. Protected content may be black, minimized source windows can freeze, and some exclusive-fullscreen games need display capture or borderless mode. Application audio is separated by process tree, rather than by browser tab.

**Monitor-only clipping works without selecting an application.** Version 0.6.1 reconnects stopped captures and recovers stalled encoders. A closed game's audio or a disconnected mic no longer blocks a group video; the share window notes any unavailable audio that was omitted.

## Licenses

Noclip's code is [MIT-licensed](LICENSE). The portable release includes external FFmpeg tools and third-party runtime/font components with their own licenses. Retain the included notices; see [THIRD_PARTY.md](THIRD_PARTY.md) for build identity and corresponding-source information.

Replay timing uses real capture timestamps. A temporary encoder slowdown can reduce delivered FPS while keeping the requested resolution/bitrate and the replay history intact. A full requested buffer must be available before saving; warm-up is reported instead of silently producing a shorter clip. New groups use the global replay length by default.

**Clip status:** pressing clip shows **clipping...** immediately; it stays until **clip captured** confirms saving succeeded, or **clip failed** reports an error. Notices preserve the current app/window state.

Added applications and application audio are shown only while the app is open. Closing an app hides its rows without forgetting its recording/audio/mute/quality choices; its remembered rows return when it reopens. The saved clip grid stays visible without a view/collapse button.

Each clip card shows the total size of its recording folder at the bottom left; the total for saved clips appears beside **open clips folder**. Sizes include all saved screen and audio assets, are read in the background, and refresh after recording/deletion and periodically while viewing the grid.

Exports created with 0.9 are remembered across restarts. If the selected screen, edits, audio, export settings, source files, and existing output are unchanged, pressing export again immediately reopens the ready-to-share popup, without a file picker or another encode. Changing render settings/edits or deleting/changing the saved output requests a new export. Older exports can still be opened with **share window**; they gain automatic reuse after their first export with this version.
