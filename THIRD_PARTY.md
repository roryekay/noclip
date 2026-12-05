# Third-party components

## FFmpeg / FFprobe / FFplay

The development machine supplies Gyan's 2024-02-22 full Windows build, FFmpeg revision `76b2bb96b4`, built with GPL and version-3 components enabled. Binaries are copied unchanged by the portable packaging script.

- FFmpeg: https://ffmpeg.org/
- Source at the exact FFmpeg revision: https://github.com/FFmpeg/FFmpeg/tree/76b2bb96b4
- Builder, release archives, build recipes, and dependency/source links: https://www.gyan.dev/ffmpeg/builds/
- License information: https://ffmpeg.org/legal.html

The portable folder includes FFmpeg's `COPYING.GPLv3`. Its `ffmpeg-build.txt` records the exact version, configuration, and enabled third-party libraries. A FFmpeg source archive alone does not cover all enabled external libraries; use the builder's recipes and corresponding dependency sources for the distributed build. Retain notices and provide corresponding source as required when redistributing this GPL-enabled tool bundle.

## Silkscreen

Copyright 2001 The Silkscreen Project Authors. SIL Open Font License 1.1. The full font notice is in `assets/Silkscreen-OFL.txt` and is copied to the portable folder.

## Microsoft Visual C++ runtime

The portable package copies the x64 VCRUNTIME140 runtime files from Visual Studio's redistributable directory for application-local loading. These are Microsoft components, distributed under the Visual Studio runtime redistribution terms, not Noclip's MIT license. Runtime information: https://learn.microsoft.com/en-us/cpp/windows/redistributing-visual-cpp-files

## Rust dependencies

NV12 preview conversion uses yuvutils-rs 0.8.3 by Radzivon Bartoshyk under its BSD-3-Clause license. Its complete notice is included as `yuvutils-LICENSE.md` in the portable bundle. Source: https://github.com/awxkee/yuvutils-rs

Exact crate versions are pinned in `Cargo.lock`. Their licenses remain in their published crate sources. Noclip uses eframe/egui, windows-capture, wasapi, windows-rs, tray-icon, image, hound, serde, serde_json, chrono, directories, sysinfo, rfd, crossbeam-channel, and anyhow.
