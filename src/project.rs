use std::fs;
use std::path::PathBuf;

fn base_dir() -> PathBuf {
    let home = dirs::home_dir().expect("Cannot determine home directory");
    home.join(".memm")
}

pub fn dir(name: &str) -> PathBuf {
    base_dir().join(name)
}

pub fn ensure(name: &str) -> PathBuf {
    let d = dir(name);
    fs::create_dir_all(&d).expect("Failed to create project directory");
    d
}

pub fn list() -> Vec<String> {
    let base = base_dir();
    if !base.exists() {
        return vec![];
    }

    let mut names: Vec<String> = fs::read_dir(&base)
        .expect("Failed to read .memm directory")
        .filter_map(|entry| {
            let entry = entry.ok()?;
            if entry.file_type().ok()?.is_dir() {
                entry.file_name().into_string().ok()
            } else {
                None
            }
        })
        .collect();

    names.sort();
    names
}
