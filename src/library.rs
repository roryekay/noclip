use anyhow::{Context, Result};
use std::path::Path;
use windows::{Win32::UI::Shell::*, core::PCWSTR};

pub fn recording_bytes(folder: &Path) -> Option<u64> {
    let metadata = std::fs::symlink_metadata(folder).ok()?;
    if metadata.file_type().is_symlink() {
        return Some(0);
    }
    if metadata.is_file() {
        return Some(metadata.len());
    }
    let mut bytes = 0u64;
    for entry in std::fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        // Do not follow junctions or symlinks outside the recording folder.
        use std::os::windows::fs::MetadataExt;
        let metadata = entry.metadata().ok()?;
        if metadata.file_attributes() & 0x400 != 0 {
            continue;
        }
        bytes = bytes.saturating_add(if metadata.is_dir() {
            recording_bytes(&entry.path())?
        } else {
            metadata.len()
        });
    }
    Some(bytes)
}

pub fn size_label(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1_000_000_000.)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.)
    } else if bytes >= 1_000 {
        format!("{:.1} KB", bytes as f64 / 1_000.)
    } else {
        format!("{bytes} B")
    }
}

pub fn recycle_clip(output_dir: &Path, manifest: &Path) -> Result<()> {
    let library = output_dir
        .join("Clips")
        .canonicalize()
        .context("Clip library is unavailable")?;
    let directory = manifest
        .parent()
        .context("Clip has no recording folder")?
        .canonicalize()?;
    anyhow::ensure!(
        directory.parent() == Some(library.as_path())
            && manifest.file_name().is_some_and(|s| s == "clip.json"),
        "Only a recording directly inside the clip library can be deleted"
    );
    let text = directory.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let path: Vec<u16> = text.encode_utf16().chain([0, 0]).collect();
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let result = (|| -> Result<()> {
        unsafe {
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            operation.SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOF_NOCONFIRMATION
                    | FOF_NOERRORUI
                    | FOF_SILENT
                    | FOFX_RECYCLEONDELETE
                    | FOFX_EARLYFAILURE,
            )?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
            operation.DeleteItem(&item, None)?;
            operation.PerformOperations()?;
            anyhow::ensure!(
                !operation.GetAnyOperationsAborted()?.as_bool(),
                "Windows cancelled recycling this clip"
            );
            Ok(())
        }
    })();
    unsafe {
        CoUninitialize();
    }
    result.context("Could not move clip to Recycle Bin. Close any player using it and try again")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recording_size_includes_nested_video_and_audio_files() {
        let root = std::env::current_dir()
            .unwrap()
            .join("test-output")
            .join(format!(
                "sizes-{}",
                chrono::Local::now().timestamp_nanos_opt().unwrap()
            ));
        std::fs::create_dir_all(root.join("sources")).unwrap();
        std::fs::write(root.join("video.mp4"), [0; 123]).unwrap();
        std::fs::write(root.join("sources/audio.wav"), [0; 456]).unwrap();
        assert_eq!(recording_bytes(&root), Some(579));
        assert_eq!(recording_bytes(&root.join("missing")), None);
        assert_eq!(size_label(1_500_000_000), "1.50 GB");
    }
    #[test]
    fn recycling_only_moves_the_requested_recording_and_rejects_other_folders() {
        let root = std::env::current_dir()
            .unwrap()
            .join("test-output")
            .join(format!(
                "recycle-{}",
                chrono::Local::now().timestamp_nanos_opt().unwrap()
            ));
        let clip = root.join("Clips").join("test-recording");
        std::fs::create_dir_all(&clip).unwrap();
        let manifest = clip.join("clip.json");
        std::fs::write(&manifest, b"{}").unwrap();
        let protected = root.join("keep-this-file.txt");
        std::fs::write(&protected, b"keep").unwrap();
        assert!(recycle_clip(&root, &protected).is_err());
        recycle_clip(&root, &manifest).unwrap();
        assert!(!clip.exists());
        assert!(protected.exists());
    }
}
