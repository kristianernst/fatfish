pub mod appshot;
pub mod clock;
pub mod engine;
pub mod ids;
pub mod journal;
pub mod onboard;
pub mod storage;

#[cfg(test)]
mod tests {
    /// `[profile.dev] debug = "line-tables-only"` (BRA-213) must still resolve
    /// backtrace frames in this crate to file:line. With `debug = 0` this fails.
    #[test]
    fn backtrace_keeps_file_and_line() {
        let (backtrace, line) = (std::backtrace::Backtrace::force_capture(), line!());
        let rendered = backtrace.to_string();
        let location = format!("{}:{line}:", file!());
        assert!(
            rendered.contains(&location),
            "no {location} frame in backtrace:\n{rendered}"
        );
    }
}
