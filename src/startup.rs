use anyhow::{Context, Result};
use std::path::Path;
const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

pub fn command_line(executable: &Path) -> String {
    format!("\"{}\" --startup", executable.display())
}

pub fn registered_command() -> Option<String> {
    let output = crate::media::command("reg.exe")
        .args(["query", KEY, "/v", "Noclip"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| {
            line.split_once("REG_SZ")
                .map(|(_, value)| value.trim().to_owned())
        })
}

pub fn set_enabled(executable: &Path, enabled: bool) -> Result<()> {
    if !enabled && registered_command().is_none() {
        return Ok(());
    }
    let mut command = crate::media::command("reg.exe");
    if enabled {
        anyhow::ensure!(executable.is_file(), "The startup executable was not found");
        command.args([
            "add",
            KEY,
            "/v",
            "Noclip",
            "/t",
            "REG_SZ",
            "/d",
            &command_line(executable),
            "/f",
        ]);
    } else {
        command.args(["delete", KEY, "/v", "Noclip", "/f"]);
    }
    let output = command
        .output()
        .context("Could not change Windows startup")?;
    anyhow::ensure!(
        output.status.success(),
        "Windows startup could not be updated: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

pub struct InstanceGuard {
    _mutex: std::os::windows::io::OwnedHandle,
    event: std::sync::Arc<std::os::windows::io::OwnedHandle>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl InstanceGuard {
    pub fn acquire() -> Result<Option<Self>> {
        Self::acquire_named("Local\\NoclipRecorder")
    }
    fn acquire_named(name: &str) -> Result<Option<Self>> {
        use capture_windows::{
            Win32::{
                Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
                System::Threading::{CreateEventW, CreateMutexW, SetEvent},
            },
            core::{HSTRING, PCWSTR},
        };
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        let name = HSTRING::from(name);
        let event_name = HSTRING::from(format!("{}-show", name));
        unsafe {
            let mutex = CreateMutexW(None, false, PCWSTR(name.as_ptr()))?;
            let existed = GetLastError() == ERROR_ALREADY_EXISTS;
            let mutex = OwnedHandle::from_raw_handle(mutex.0);
            let event = OwnedHandle::from_raw_handle(
                CreateEventW(None, false, false, PCWSTR(event_name.as_ptr()))?.0,
            );
            if existed {
                use std::os::windows::io::AsRawHandle;
                SetEvent(capture_windows::Win32::Foundation::HANDLE(
                    event.as_raw_handle(),
                ))?;
                return Ok(None);
            }
            Ok(Some(Self {
                _mutex: mutex,
                event: std::sync::Arc::new(event),
                stop: Default::default(),
                worker: None,
            }))
        }
    }
    pub fn listen(&mut self, ctx: eframe::egui::Context) -> crossbeam_channel::Receiver<()> {
        use capture_windows::Win32::{
            Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::WaitForSingleObject,
        };
        use std::{os::windows::io::AsRawHandle, sync::atomic::Ordering};
        let event = self.event.clone();
        let stop = self.stop.clone();
        let (tx, rx) = crossbeam_channel::unbounded();
        self.worker = Some(std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let result = unsafe { WaitForSingleObject(HANDLE(event.as_raw_handle()), 250) };
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if result == WAIT_OBJECT_0 {
                    if tx.send(()).is_err() {
                        break;
                    }
                    ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
                } else if result != WAIT_TIMEOUT {
                    break;
                }
            }
        }));
        rx
    }
}
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        use std::{os::windows::io::AsRawHandle, sync::atomic::Ordering};
        self.stop.store(true, Ordering::Relaxed);
        unsafe {
            let _ = capture_windows::Win32::System::Threading::SetEvent(
                capture_windows::Win32::Foundation::HANDLE(self.event.as_raw_handle()),
            );
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn second_instance_signals_the_owner_and_does_not_start_recording_again() {
        let name = format!("Local\\NoclipInstanceTest-{}", std::process::id());
        let mut owner = InstanceGuard::acquire_named(&name).unwrap().unwrap();
        let requests = owner.listen(eframe::egui::Context::default());
        assert!(InstanceGuard::acquire_named(&name).unwrap().is_none());
        requests
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        drop(owner);
        assert!(InstanceGuard::acquire_named(&name).unwrap().is_some());
    }
    #[test]
    fn startup_quotes_the_complete_executable_path() {
        assert_eq!(
            command_line(Path::new(r"C:\Users\Test Person\Noclip\Noclip.exe")),
            r#""C:\Users\Test Person\Noclip\Noclip.exe" --startup"#
        );
    }
}
