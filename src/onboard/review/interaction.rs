//! Describe the control and gesture using only the captured, non-sensitive event metadata.
use super::screening::{excerpt, has_secret_text};
use super::{OBSERVATION_LIMIT, TARGET_LIMIT};
use crate::onboard::hot::HotEventRow;
use std::fmt::Write as _;

#[derive(Clone, Debug, Default)]
pub(super) struct EventDetail {
    pub(super) button: Option<&'static str>,
    pub(super) click_count: u8,
    role: Option<&'static str>,
    title: Option<String>,
    state: Option<&'static str>,
    pub(super) share_window: bool,
    pub(super) target_summary: String,
}

pub(super) fn canonical_event_kind(kind: &str) -> &'static str {
    match kind.trim().to_ascii_lowercase().as_str() {
        "click" | "left_click" | "right_click" | "double_click" | "triple_click" => "click",
        "dwell" | "hover" => "dwell",
        "focus" => "focus",
        "select" => "select",
        _ => "event",
    }
}

pub(super) fn is_pointer_interaction(kind: &str) -> bool {
    matches!(canonical_event_kind(kind), "click" | "dwell" | "select")
}

pub(super) fn parse_event_detail(event: &HotEventRow) -> EventDetail {
    let mut detail = EventDetail::default();
    let kind_lower = event.kind.trim().to_ascii_lowercase();
    if kind_lower == "right_click" {
        detail.button = Some("right");
    } else if kind_lower == "double_click" {
        detail.click_count = 2;
    } else if kind_lower == "triple_click" {
        detail.click_count = 3;
    }

    let raw = event.detail_json.trim();
    if raw.is_empty() || raw == "{}" {
        return detail;
    }
    if has_secret_text(raw) {
        return EventDetail::default();
    }
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return detail;
    };

    let nested_obj = ["target", "element", "ax", "control"]
        .into_iter()
        .find_map(|k| map.get(k).and_then(serde_json::Value::as_object));

    let get_str = |keys: &[&str]| -> Option<&str> {
        for &k in keys {
            if let Some(s) = map.get(k).and_then(serde_json::Value::as_str) {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t);
                }
            }
            if let Some(obj) = nested_obj
                && let Some(s) = obj.get(k).and_then(serde_json::Value::as_str)
            {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t);
                }
            }
        }
        None
    };

    detail.share_window = map.get("share").and_then(serde_json::Value::as_str) == Some("window");

    let raw_role = get_str(&["role", "ax_role", "element_role", "control_role"]);
    let raw_subrole = get_str(&["subrole", "ax_subrole"]);
    if raw_role.is_some_and(is_secure_role) || raw_subrole.is_some_and(is_secure_role) {
        return EventDetail::default();
    }

    if let Some(btn) = get_str(&["button", "mouse_button"]) {
        detail.button = match btn.to_ascii_lowercase().as_str() {
            "right" | "secondary" => Some("right"),
            "middle" | "other" => Some("middle"),
            "left" | "primary" => Some("left"),
            _ => detail.button,
        };
    }

    if let Some(cnt) = map
        .get("click_count")
        .or_else(|| map.get("clicks"))
        .or_else(|| map.get("count"))
    {
        let parsed = cnt
            .as_u64()
            .or_else(|| cnt.as_str().and_then(|s| s.trim().parse::<u64>().ok()));
        if let Some(c) = parsed
            && (2..=3).contains(&c)
        {
            detail.click_count = c as u8;
        }
    }

    detail.role = raw_subrole
        .and_then(human_ax_role)
        .or_else(|| raw_role.and_then(human_ax_role));

    let raw_title = get_str(&[
        "title",
        "ax_title",
        "label",
        "ax_label",
        "name",
        "element_name",
        "target_name",
        "description",
        "ax_description",
        "element",
        "target",
        "text",
        "help",
    ]);
    if let Some(t) = raw_title
        && !looks_opaque_identifier(t)
    {
        let clean = excerpt(t, TARGET_LIMIT);
        if !clean.is_empty() {
            detail.title = Some(clean);
        }
    }

    detail.state = extract_safe_state(&map, nested_obj);
    detail.target_summary = format_target_phrase(&detail);
    detail
}

pub(super) fn is_secure_role(role: &str) -> bool {
    let lower = role.to_ascii_lowercase();
    lower.contains("securetextfield") || lower.contains("password")
}

fn human_ax_role(raw: &str) -> Option<&'static str> {
    let normalized = raw.trim().to_ascii_lowercase();
    let stripped = normalized.strip_prefix("ax").unwrap_or(&normalized);
    match stripped {
        "button" | "push button" | "push_button" | "pushbutton" => Some("button"),
        "closebutton" | "close button" => Some("close button"),
        "radiobutton" | "radio button" | "radio" => Some("option"),
        "checkbox" | "check box" => Some("checkbox"),
        "switch" | "toggle" | "toggle button" | "togglebutton" => Some("toggle"),
        "tab" | "tabbutton" | "page tab" => Some("tab"),
        "menuitem" | "menu item" => Some("menu item"),
        "menubutton" | "popupbutton" | "popup button" | "combobox" | "combo box" => Some("menu"),
        "link" => Some("link"),
        "textfield" | "text field" | "searchfield" | "search field" | "textbox" | "searchbox"
        | "entry" => Some("field"),
        "textarea" | "text area" => Some("editor"),
        "row" | "outlinerow" | "treeitem" | "tree item" => Some("row"),
        "cell" => Some("cell"),
        "slider" => Some("slider"),
        "disclosuretriangle" | "disclosure" => Some("section"),
        "dialog" | "sheet" => Some("dialog"),
        _ => None,
    }
}

fn looks_opaque_identifier(s: &str) -> bool {
    let t = s.trim();
    if t.len() >= 24 && !t.contains(' ') {
        let hex_or_dash = t
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || matches!(b, b'-' | b'_'));
        if hex_or_dash {
            return true;
        }
    }
    false
}

fn extract_safe_state(
    map: &serde_json::Map<String, serde_json::Value>,
    nested: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Option<&'static str> {
    let get_val = |k: &str| map.get(k).or_else(|| nested.and_then(|o| o.get(k)));
    if let Some(b) = get_val("checked").and_then(serde_json::Value::as_bool) {
        return Some(if b { "checked" } else { "unchecked" });
    }
    if let Some(b) = get_val("selected").and_then(serde_json::Value::as_bool)
        && b
    {
        return Some("selected");
    }
    if let Some(b) = get_val("expanded").and_then(serde_json::Value::as_bool) {
        return Some(if b { "expanded" } else { "collapsed" });
    }
    if let Some(s) = get_val("state").and_then(serde_json::Value::as_str) {
        return match s.trim().to_ascii_lowercase().as_str() {
            "on" => Some("on"),
            "off" => Some("off"),
            "checked" => Some("checked"),
            "unchecked" => Some("unchecked"),
            "selected" => Some("selected"),
            "expanded" => Some("expanded"),
            "collapsed" => Some("collapsed"),
            "enabled" => Some("enabled"),
            "disabled" => Some("disabled"),
            _ => None,
        };
    }
    None
}

fn format_target_phrase(detail: &EventDetail) -> String {
    let mut base = match (detail.role, detail.title.as_deref()) {
        (Some(role), Some(title)) => {
            let lower_title = title.to_ascii_lowercase();
            if lower_title.contains(role) {
                format!("“{title}”")
            } else {
                format!("{role} “{title}”")
            }
        }
        (None, Some(title)) => format!("“{title}”"),
        (Some(role), None) => role.to_owned(),
        (None, None) => String::new(),
    };
    if let Some(state) = detail.state
        && !base.is_empty()
    {
        let _ = write!(base, " ({state})");
    }
    base
}

pub(super) fn format_place(app: &str, window_title: &str, url: &str) -> String {
    let clean_app = app.trim();
    let clean_title = window_title.trim();
    let fallback_url = if clean_title.is_empty() {
        short_safe_url(url)
    } else {
        String::new()
    };
    let secondary = if !clean_title.is_empty() {
        clean_title
    } else {
        fallback_url.as_str()
    };
    [clean_app, secondary]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" — ")
}

fn short_safe_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || has_secret_text(trimmed) {
        return String::new();
    }
    let without_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    // Strip query string and fragment to avoid leaking noisy params.
    let no_query = without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme)
        .trim_end_matches('/');
    if no_query.contains('@') {
        return String::new();
    }
    excerpt(no_query, 64)
}

pub(super) fn format_event_observation(
    event: &HotEventRow,
    detail: &EventDetail,
    place: &str,
    has_visual: bool,
) -> String {
    let kind = canonical_event_kind(&event.kind);
    let verb = match kind {
        "click" => match (detail.button, detail.click_count) {
            (Some("right"), _) => "Right-clicked",
            (Some("middle"), _) => "Middle-clicked",
            (_, 2) => "Double-clicked",
            (_, 3) => "Triple-clicked",
            _ => "Clicked",
        },
        "dwell" => "Pointed",
        "focus" => "Focused on",
        "select" => "Selected",
        _ => "Interacted in",
    };

    if place.is_empty() {
        if !detail.target_summary.is_empty() {
            return excerpt(
                &format!("{verb} {}", detail.target_summary),
                OBSERVATION_LIMIT,
            );
        }
        return if has_visual {
            "Shared window"
        } else {
            "Narration"
        }
        .to_owned();
    }

    let raw = match kind {
        "click" => {
            if detail.target_summary.is_empty() {
                format!("{verb} in {place}")
            } else {
                format!("{verb} {} in {place}", detail.target_summary)
            }
        }
        "dwell" => {
            if detail.target_summary.is_empty() {
                format!("Pointed in {place}")
            } else {
                format!("Pointed at {} in {place}", detail.target_summary)
            }
        }
        "focus" => format!("Focused on {place}"),
        "select" => {
            if detail.target_summary.is_empty() {
                format!("Selected in {place}")
            } else {
                format!("Selected {} in {place}", detail.target_summary)
            }
        }
        _ => format!("{verb} {place}"),
    };
    excerpt(&raw, OBSERVATION_LIMIT)
}
