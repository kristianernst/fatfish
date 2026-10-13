//! `{journal}/window-source` until a caller reads consent from the journal.
//! One line: `on`, `paused`, or anything else. A missing file is off.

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

/// `None` when capture may proceed.
pub fn denial(source: WindowSource) -> Option<&'static str> {
    match source {
        WindowSource::On => None,
        WindowSource::Paused => Some("Window capture is paused."),
        WindowSource::Off => Some("Window capture is off on this machine."),
    }
}

pub fn message(source: WindowSource) -> &'static str {
    denial(source).unwrap_or("Window capture is off on this machine.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_other_is_off() {
        assert_eq!(parse(""), WindowSource::Off);
        assert_eq!(parse("off\n"), WindowSource::Off);
        assert_eq!(parse("nope"), WindowSource::Off);
        assert_eq!(parse("on"), WindowSource::On);
        assert_eq!(parse("  paused\n"), WindowSource::Paused);
        assert_eq!(denial(WindowSource::On), None);
        assert_eq!(
            denial(WindowSource::Paused),
            Some("Window capture is paused.")
        );
        assert_eq!(
            denial(WindowSource::Off),
            Some("Window capture is off on this machine.")
        );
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
