use anyhow::{Result, bail};
use crossbeam_channel::{Receiver, unbounded};
use std::{sync::mpsc, thread};
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
            RegisterHotKey, UnregisterHotKey,
        },
        WindowsAndMessaging::{
            GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
        },
    },
};

pub struct Hotkey {
    thread_id: u32,
    pub events: Receiver<()>,
    handle: Option<thread::JoinHandle<()>>,
}
impl Hotkey {
    pub fn register(value: &str) -> Result<Self> {
        let (modifiers, key) = parse(value)?;
        let (tx, events) = unbounded();
        let (ready_tx, ready_rx) = mpsc::channel();
        let handle = thread::spawn(move || unsafe {
            let mut message = MSG::default();
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            let id = GetCurrentThreadId();
            match RegisterHotKey(None, 1, modifiers | MOD_NOREPEAT, key) {
                Ok(()) => {
                    let _ = ready_tx.send(Ok(id));
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e.to_string()));
                    return;
                }
            }
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                if message.message == WM_HOTKEY {
                    let _ = tx.send(());
                }
            }
            let _ = UnregisterHotKey(None, 1);
        });
        match ready_rx.recv()? {
            Ok(thread_id) => Ok(Self {
                thread_id,
                events,
                handle: Some(handle),
            }),
            Err(e) => bail!("Hotkey unavailable; another app may be using it. {e}"),
        }
    }
}
impl Drop for Hotkey {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub fn validate_independent_bindings() -> Result<()> {
    let mut keys = Vec::new();
    for number in 13..=24 {
        if let Ok(key) = Hotkey::register(&format!("Ctrl+Alt+Shift+F{number}")) {
            keys.push(key);
            if keys.len() == 2 {
                break;
            }
        }
    }
    anyhow::ensure!(
        keys.len() == 2,
        "Could not reserve two temporary hotkeys for validation"
    );
    for index in 0..2 {
        unsafe {
            PostThreadMessageW(keys[index].thread_id, WM_HOTKEY, WPARAM(1), LPARAM(0))?;
        }
        keys[index]
            .events
            .recv_timeout(std::time::Duration::from_secs(2))?;
        anyhow::ensure!(
            keys[1 - index].events.try_recv().is_err(),
            "A clip bind delivered to the wrong action"
        );
    }
    Ok(())
}
pub fn parse(value: &str) -> Result<(HOT_KEY_MODIFIERS, u32)> {
    let mut modifiers = HOT_KEY_MODIFIERS(0);
    let mut key = None;
    for part in value.split('+').map(str::trim) {
        match part.to_uppercase().as_str() {
            "CTRL" | "CONTROL" => modifiers |= MOD_CONTROL,
            "ALT" => modifiers |= MOD_ALT,
            "SHIFT" => modifiers |= MOD_SHIFT,
            "WIN" => modifiers |= MOD_WIN,
            k if k.starts_with('F')
                && k[1..].parse::<u32>().is_ok_and(|v| (1..=24).contains(&v)) =>
            {
                anyhow::ensure!(key.is_none(), "Use only one key");
                key = Some(0x70 + k[1..].parse::<u32>()? - 1);
            }
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => {
                anyhow::ensure!(key.is_none(), "Use only one key");
                key = Some(k.as_bytes()[0] as u32);
            }
            k => {
                let code = match k {
                    "SPACE" => 0x20,
                    "ENTER" => 0x0D,
                    "TAB" => 0x09,
                    "BACKSPACE" => 0x08,
                    "INSERT" => 0x2D,
                    "DELETE" => 0x2E,
                    "HOME" => 0x24,
                    "END" => 0x23,
                    "PAGEUP" => 0x21,
                    "PAGEDOWN" => 0x22,
                    "UP" => 0x26,
                    "DOWN" => 0x28,
                    "LEFT" => 0x25,
                    "RIGHT" => 0x27,
                    "COMMA" => 0xBC,
                    "PERIOD" => 0xBE,
                    "SLASH" => 0xBF,
                    "BACKSLASH" => 0xDC,
                    "SEMICOLON" => 0xBA,
                    "QUOTE" => 0xDE,
                    "BACKTICK" => 0xC0,
                    "MINUS" => 0xBD,
                    "EQUALS" => 0xBB,
                    "OPENBRACKET" => 0xDB,
                    "CLOSEBRACKET" => 0xDD,
                    _ => bail!("Use a key such as F8, Space, or Ctrl+Shift+K"),
                };
                anyhow::ensure!(key.is_none(), "Use only one key");
                key = Some(code);
            }
        }
    }
    Ok((
        modifiers,
        key.ok_or_else(|| anyhow::anyhow!("Choose a hotkey key"))?,
    ))
}

pub fn from_key(key: eframe::egui::Key, modifiers: eframe::egui::Modifiers) -> Option<String> {
    use eframe::egui::Key;
    let name = match key {
        Key::Escape => return None,
        Key::ArrowUp => "Up".into(),
        Key::ArrowDown => "Down".into(),
        Key::ArrowLeft => "Left".into(),
        Key::ArrowRight => "Right".into(),
        Key::Num0 => "0".into(),
        Key::Num1 => "1".into(),
        Key::Num2 => "2".into(),
        Key::Num3 => "3".into(),
        Key::Num4 => "4".into(),
        Key::Num5 => "5".into(),
        Key::Num6 => "6".into(),
        Key::Num7 => "7".into(),
        Key::Num8 => "8".into(),
        Key::Num9 => "9".into(),
        _ => format!("{key:?}"),
    };
    let mut parts = Vec::new();
    if modifiers.ctrl {
        parts.push("Ctrl".to_string());
    }
    if modifiers.alt {
        parts.push("Alt".to_string());
    }
    if modifiers.shift {
        parts.push("Shift".to_string());
    }
    parts.push(name);
    let binding = parts.join("+");
    parse(&binding).ok().map(|_| binding)
}

#[derive(Default)]
pub struct KeyCapture {
    pending: Option<(eframe::egui::Key, String)>,
}
pub enum CaptureResult {
    Waiting,
    Cancelled,
    Ready(String),
}
impl KeyCapture {
    pub fn update(
        &mut self,
        events: &[eframe::egui::Event],
        held: impl Fn(eframe::egui::Key) -> bool,
    ) -> CaptureResult {
        use eframe::egui::{Event, Key};
        if events.iter().any(|e| {
            matches!(
                e,
                Event::Key {
                    key: Key::Escape,
                    pressed: true,
                    ..
                }
            )
        }) {
            return CaptureResult::Cancelled;
        }
        if let Some((key, binding)) = &self.pending {
            if !held(*key) {
                let binding = binding.clone();
                self.pending = None;
                return CaptureResult::Ready(binding);
            }
            return CaptureResult::Waiting;
        }
        for event in events {
            if let Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat: false,
                ..
            } = event
                && let Some(binding) = from_key(*key, *modifiers)
            {
                self.pending = Some((*key, binding));
                break;
            }
        }
        CaptureResult::Waiting
    }
    pub fn pending_label(&self) -> Option<&str> {
        self.pending.as_ref().map(|(_, s)| s.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_hotkeys() {
        assert_eq!(parse("Ctrl+Shift+F8").unwrap().1, 0x77);
        assert_eq!(parse("F8").unwrap().1, 0x77);
        assert_eq!(parse("Ctrl+Space").unwrap().1, 0x20);
        assert!(parse("Ctrl+F25").is_err());
        assert!(parse("Ctrl+A+B").is_err());
        assert!(parse("Ctrl").is_err());
    }
    #[test]
    fn captured_keys_round_trip_to_windows_shortcuts() {
        use eframe::egui::{Key, Modifiers};
        assert_eq!(from_key(Key::F8, Modifiers::NONE).as_deref(), Some("F8"));
        let chord = from_key(
            Key::K,
            Modifiers {
                ctrl: true,
                shift: true,
                ..Modifiers::NONE
            },
        )
        .unwrap();
        assert_eq!(chord, "Ctrl+Shift+K");
        assert_eq!(parse(&chord).unwrap().1, 0x4B);
        assert_eq!(
            from_key(Key::Num4, Modifiers::ALT).as_deref(),
            Some("Alt+4")
        );
        assert!(from_key(Key::Escape, Modifiers::NONE).is_none());
        assert!(from_key(Key::F25, Modifiers::NONE).is_none());
    }
    #[test]
    fn rebinding_waits_for_release_and_escape_cancels() {
        use eframe::egui::{Event, Key, Modifiers};
        let mut capture = KeyCapture::default();
        let event = Event::Key {
            key: Key::F8,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert!(matches!(
            capture.update(&[event], |_| true),
            CaptureResult::Waiting
        ));
        assert_eq!(capture.pending_label(), Some("F8"));
        assert!(matches!(capture.update(&[],|_|false),CaptureResult::Ready(value) if value=="F8"));
        let event = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert!(matches!(
            capture.update(&[event], |_| true),
            CaptureResult::Cancelled
        ));
    }
}
