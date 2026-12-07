pub mod appshot;
pub mod engine;
pub mod fixtures;
pub mod journal;
pub mod onboard;
pub mod owner;
pub mod owner_ui;
pub mod policy;
pub mod runtime;
pub mod session;
pub mod storage;
pub mod window;

use serde_json::Value;
use std::io::{self, Write};

pub struct Report;

impl Report {
    pub fn emit(value: Value) {
        // A closed pipe cannot panic across the native boundary.
        let mut out = io::stdout().lock();
        let _ = serde_json::to_writer(&mut out, &value);
        let _ = out.write_all(b"\n");
    }
}
