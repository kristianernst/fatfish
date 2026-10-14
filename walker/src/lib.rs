//! Local display check. The walk itself is Linux-only.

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
