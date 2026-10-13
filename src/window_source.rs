//! Window-source consent for one journal, until BRA-277 replaces it.
//! `{journal}/window-source` is one line: `on`, `paused`, or anything else.
//! A missing file is off. The Linux walker reads the same path.

pub use fatfish_window_source::{FILE, WindowSource, denial, message, parse, read};
