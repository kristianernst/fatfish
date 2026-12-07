//! Local display check, image redaction/encoding helpers, and the exits `fatfish capture-window` reads.
//! The walk itself is Linux-only. The `fatfish` binary does not link this crate.

pub mod image;

/// X11 found no focused window.
pub const NO_FOCUSED_WINDOW: &str = "No focused window.";

/// Wayland found no accessible window in front.
pub const NO_WINDOW_ACCESSIBILITY: &str = "No window in front has accessibility. Nothing was read.";

/// Both no-window lines. `fatfish` uses 2 for engine errors, so it does not forward this.
pub const EXIT_NO_WINDOW: i32 = 2;

/// Process exit for a walker error line. Unknown options stay 64; everything else is 1.
pub fn exit_for(line: &str) -> i32 {
    match line {
        NO_FOCUSED_WINDOW | NO_WINDOW_ACCESSIBILITY => EXIT_NO_WINDOW,
        line if line.starts_with("Unknown") => 64,
        _ => 1,
    }
}

/// A local X11 display: `:N`, `:N.S`, or a `unix:` socket.
/// `host:N` names a remote display and is refused.
pub fn local_display(display: &str) -> bool {
    let display = display.trim();
    if let Some(rest) = display.strip_prefix("unix:") {
        return !rest.is_empty();
    }
    let Some(rest) = display.strip_prefix(':') else {
        return false;
    };
    let mut parts = rest.split('.');
    let Some(number) = parts.next() else {
        return false;
    };
    let screen = parts.next();
    parts.next().is_none() && digits(number) && screen.is_none_or(digits)
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_displays_are_accepted() {
        assert!(local_display(":0"));
        assert!(local_display(":17"));
        assert!(local_display(":0.0"));
        assert!(local_display(":0.1"));
        assert!(local_display(" :17.0 "));
        assert!(local_display("unix:0"));
        assert!(local_display("unix:/tmp/.X11-unix/X0"));
        assert!(!local_display(""));
        assert!(!local_display("unix:"));
        assert!(!local_display("localhost:0"));
        assert!(!local_display("127.0.0.1:0"));
        assert!(!local_display("example.com:1.0"));
        assert!(!local_display("::0"));
        assert!(!local_display(":0.0.1"));
        assert!(!local_display(":.0"));
        assert!(!local_display(":0."));
        assert!(!local_display("host:0"));
    }
}
