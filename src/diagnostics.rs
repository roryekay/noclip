use std::{
    fs::{self, OpenOptions},
    io::Write,
};

pub fn record(event: &str, message: &str) {
    let Some(dirs) = directories::ProjectDirs::from("", "", "Noclip") else {
        return;
    };
    let directory = dirs.data_local_dir().join("logs");
    if fs::create_dir_all(&directory).is_err() {
        return;
    }
    let path = directory.join("noclip.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = fs::rename(&path, directory.join("noclip.previous.log"));
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(
            file,
            "{} [{event}] {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            message.replace(['\r', '\n'], " ")
        );
    }
}
