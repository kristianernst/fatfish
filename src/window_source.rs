//! Window-source consent for one journal, until BRA-277 replaces it.
//! `{journal}/window-source` is one line: `on`, `paused`, or anything else.
//! A missing file is off. The Linux walker reads the same path.

use std::fs;
use std::path::Path;

pub const FILE: &str = "window-source";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowSource {
    Off,
    On,
    Paused,
}

pub fn read(journal: &Path) -> WindowSource {
    match fs::read_to_string(journal.join(FILE)) {
        Ok(text) => parse(&text),
        Err(_) => WindowSource::Off,
    }
}

pub fn parse(text: &str) -> WindowSource {
    match text.trim() {
        "on" => WindowSource::On,
        "paused" => WindowSource::Paused,
        _ => WindowSource::Off,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_other_is_off() {
        assert_eq!(parse(""), WindowSource::Off);
        assert_eq!(parse("off\n"), WindowSource::Off);
        assert_eq!(parse("nope"), WindowSource::Off);
        let dir =
            std::env::temp_dir().join(format!("fatfish-window-source-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        assert_eq!(read(&dir), WindowSource::Off);
        fs::write(dir.join(FILE), "on\n").unwrap();
        assert_eq!(read(&dir), WindowSource::On);
        fs::write(dir.join(FILE), "paused\n").unwrap();
        assert_eq!(read(&dir), WindowSource::Paused);
        let _ = fs::remove_dir_all(&dir);
    }
}
