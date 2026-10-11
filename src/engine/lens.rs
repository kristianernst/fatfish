//! A window capture's text, from the front window's accessibility tree as the fatfish app sends
//! it: `{"v":1,"app":NAME,"bundle":ID,"nodes":[{"depth":0,"role":"AXWindow",...},...]}`, nodes
//! in document order, flat, each with its depth. A browser or web-view app keeps its page only,
//! a terminal keeps the end of its text, and toolbars, tab strips, menus and controls are never
//! content. The text reads like markdown: sentences rejoined across inline links, `## ` headings,
//! `[text](url)` links, image alt text, and labels that carry data the visible text doesn't.

use serde::Deserialize;
use zeroize::Zeroizing;

use super::{Line, Reject};
use crate::policy::ids::Feeder;

/// Text kept, so the item stays under ingest's 32 KiB with room for the head lines.
const MAX_TEXT: usize = 30 * 1024;
/// Subtrees that are never content.
const CHROME: [&str; 5] = [
    "AXToolbar",
    "AXTabGroup",
    "AXMenuBar",
    "AXMenu",
    "AXScrollBar",
];
/// Controls: a label names an action and a value is state, neither is content.
const CONTROLS: [&str; 8] = [
    "AXButton",
    "AXPopUpButton",
    "AXMenuButton",
    "AXRadioButton",
    "AXCheckBox",
    "AXSlider",
    "AXIncrementor",
    "AXDisclosureTriangle",
];
/// Apps whose newest text is at the end.
const TAIL: [&str; 4] = [
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "dev.warp.Warp-Stable",
];

#[derive(Deserialize)]
struct Capture {
    v: u8,
    app: String,
    #[serde(default)]
    bundle: String,
    nodes: Vec<Node>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Node {
    depth: usize,
    role: String,
    title: String,
    description: String,
    value: String,
    url: String,
}

/// What one capture would store: the app's name as the locator, and the text.
#[derive(Clone)]
pub struct Window {
    pub locator: String,
    pub text: String,
}

impl Window {
    pub fn parse(input: &[u8]) -> Result<Self, Reject> {
        let capture: Capture =
            serde_json::from_slice(input).map_err(|_| Reject::from("invalid_json"))?;
        if capture.v != 1 {
            return Err("unsupported_version".into());
        }
        Ok(Self {
            locator: capture.app.replace('/', "-"),
            text: text(&capture),
        })
    }

    pub fn line(self) -> Result<Line, Reject> {
        Line::new(
            Feeder::Window,
            Zeroizing::new(self.text),
            None,
            Some(&self.locator),
        )
    }
}

/// Node `i` and everything below it.
fn subtree(nodes: &[Node], i: usize) -> &[Node] {
    let end = nodes[i + 1..]
        .iter()
        .position(|n| n.depth <= nodes[i].depth)
        .map_or(nodes.len(), |n| i + 1 + n);
    &nodes[i..end]
}

fn text(capture: &Capture) -> String {
    let nodes = &capture.nodes;
    let Some(window) = nodes.first() else {
        return String::new();
    };
    // The page: the web area holding the most text (a browser's tab, or a web-view app's body).
    let page = (0..nodes.len())
        .filter(|&i| nodes[i].role == "AXWebArea")
        .max_by_key(|&i| {
            subtree(nodes, i)
                .iter()
                .map(|n| n.value.len())
                .sum::<usize>()
        });
    let (title, url, root) = match page {
        Some(i) => {
            let page = &nodes[i];
            let title = [&page.title, &page.description]
                .into_iter()
                .find(|t| !t.trim().is_empty())
                .map_or_else(|| untitled(&window.title, &capture.app), |t| t.trim());
            let url = match page.url.trim() {
                "" => address(nodes),
                url => url,
            };
            (title, url, i)
        }
        None => (untitled(&window.title, &capture.app), "", 0),
    };
    let rendered = render(nodes, root);
    let mut lines: Vec<&str> = Vec::new();
    for line in rendered.lines().map(str::trim_end) {
        let bare = line.trim_start_matches("## ").trim();
        if !bare.is_empty() && ![title, url].contains(&bare) && lines.last() != Some(&line) {
            lines.push(line);
        }
    }
    let head: Vec<&str> = [title, url].into_iter().filter(|l| !l.is_empty()).collect();
    let head = head.join("\n");
    let room = MAX_TEXT.saturating_sub(head.len() + 1);
    let body = lines.join("\n");
    let body = if TAIL.contains(&capture.bundle.as_str()) {
        tail(&body, room)
    } else {
        start(&body, room)
    };
    [head.as_str(), body]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The subtree at `root` as text, a line per block and inline runs rejoined.
fn render(nodes: &[Node], root: usize) -> String {
    let mut out = String::new();
    let end = root + subtree(nodes, root).len();
    let mut i = root;
    while i < end {
        let node = &nodes[i];
        let below = subtree(nodes, i);
        let role = node.role.as_str();
        let whole = match role {
            _ if CHROME.contains(&role) => true,
            // A control is skipped unless it holds a paragraph, like a person card drawn as a button.
            _ if CONTROLS.contains(&role) => inner(below).split_whitespace().count() < 6,
            "AXHeading" => {
                block(&mut out, &format!("## {}", or(&inner(below), &node.title)));
                true
            }
            "AXImage" => {
                let alt = or(&node.description, &node.title);
                if alt.split_whitespace().count() >= 3 {
                    block(&mut out, &format!("[image: {alt}]"));
                }
                true
            }
            "AXLink" => {
                let text = or(&inner(below), &node.title);
                match (text.as_str(), node.url.trim()) {
                    ("", _) => {}
                    (text, "") => inline(&mut out, text),
                    (text, url) => inline(&mut out, &format!("[{text}]({url})")),
                }
                true
            }
            "AXStaticText" => {
                inline(&mut out, &node.value);
                false
            }
            "AXTextArea" | "AXTextField" | "AXComboBox" => {
                block(&mut out, &node.value);
                false
            }
            _ => {
                if labels_data(node, below) {
                    block(&mut out, &node.description);
                }
                false
            }
        };
        i += if whole { below.len() } else { 1 };
    }
    out
}

fn or(first: &str, second: &str) -> String {
    match first.trim() {
        "" => second.trim().to_owned(),
        first => first.to_owned(),
    }
}

/// The static text below a node, as one line: a heading's or a link's words.
fn inner(below: &[Node]) -> String {
    let mut text = String::new();
    for node in below.iter().filter(|n| n.role == "AXStaticText") {
        inline(&mut text, &node.value);
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A label of two or more words on a node whose text doesn't already say it, like the
/// "1049 replies, 900 reposts" a post's action bar carries over buttons that show "1K".
fn labels_data(node: &Node, below: &[Node]) -> bool {
    let words: Vec<&str> = node.description.split_whitespace().collect();
    if words.len() < 2 {
        return false;
    }
    let shown = inner(below);
    let said = words.iter().filter(|w| shown.contains(*w)).count();
    said * 5 < words.len() * 4
}

/// A run of text: joined to the line when the page put a space or punctuation at the seam
/// (a sentence split around an inline link), else on a line of its own.
fn inline(out: &mut String, run: &str) {
    if run.trim().is_empty() {
        if !run.is_empty() && !out.is_empty() && !out.ends_with(char::is_whitespace) {
            out.push(' ');
        }
        return;
    }
    let seam = out.ends_with(|c: char| c.is_whitespace() && c != '\n')
        || run.starts_with(char::is_whitespace)
        || run.starts_with(|c: char| ".,;:!?)]}'’”".contains(c));
    if out.is_empty() || out.ends_with('\n') {
        out.push_str(run.trim_start());
    } else if seam {
        out.push_str(run);
    } else {
        out.push('\n');
        out.push_str(run);
    }
}

fn block(out: &mut String, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(text);
    out.push('\n');
}

/// A window title without the trailing " - <app>" most apps add.
fn untitled<'a>(title: &'a str, app: &str) -> &'a str {
    let title = title.trim();
    title
        .strip_suffix(app)
        .and_then(|t| t.strip_suffix(" - "))
        .unwrap_or(title)
}

/// A browser's address field, when its page carries no URL.
fn address(nodes: &[Node]) -> &str {
    nodes
        .iter()
        .find(|n| n.role == "AXTextField" && n.description.to_lowercase().contains("address"))
        .map_or("", |n| n.value.trim())
}

fn start(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn tail(s: &str, max: usize) -> &str {
    let mut begin = s.len().saturating_sub(max);
    while !s.is_char_boundary(begin) {
        begin += 1;
    }
    &s[begin..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(depth: usize, role: &str, extra: serde_json::Value) -> serde_json::Value {
        let mut n = json!({"depth": depth, "role": role});
        n.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        n
    }

    fn window(app: &str, bundle: &str, nodes: Vec<serde_json::Value>) -> Window {
        let input = json!({"v": 1, "app": app, "bundle": bundle, "nodes": nodes});
        Window::parse(input.to_string().as_bytes()).unwrap()
    }

    /// Chrome: the tab strip, toolbar and address bar stay out; the page's title and URL lead.
    #[test]
    fn a_browser_keeps_its_page_only() {
        let w = window(
            "Google Chrome",
            "com.google.Chrome",
            vec![
                node(
                    0,
                    "AXWindow",
                    json!({"title": "Atlas - High memory usage - 811 MB - Google Chrome"}),
                ),
                node(1, "AXTabGroup", json!({})),
                node(
                    2,
                    "AXRadioButton",
                    json!({"title": "Other tab", "value": "Bank statement"}),
                ),
                node(1, "AXToolbar", json!({})),
                node(
                    2,
                    "AXTextField",
                    json!({"description": "Address and search bar", "value": "work.example.test/atlas"}),
                ),
                node(1, "AXGroup", json!({})),
                node(
                    2,
                    "AXWebArea",
                    json!({"title": "Atlas capture experiment", "url": "https://work.example.test/atlas"}),
                ),
                node(3, "AXHeading", json!({})),
                node(
                    4,
                    "AXStaticText",
                    json!({"value": "Atlas capture experiment"}),
                ),
                node(
                    3,
                    "AXStaticText",
                    json!({"value": "Compare text-only capture."}),
                ),
                node(
                    3,
                    "AXStaticText",
                    json!({"value": "Compare text-only capture."}),
                ),
                node(3, "AXStaticText", json!({"value": "store(text)"})),
            ],
        );
        assert_eq!(w.locator, "Google Chrome");
        assert_eq!(
            w.text,
            "Atlas capture experiment\nhttps://work.example.test/atlas\nCompare text-only capture.\nstore(text)"
        );
    }

    /// A page without its own URL takes the address bar's.
    #[test]
    fn a_page_without_a_url_takes_the_address_bar() {
        let w = window(
            "Arc",
            "company.thebrowser.Browser",
            vec![
                node(0, "AXWindow", json!({"title": "Docs"})),
                node(
                    1,
                    "AXTextField",
                    json!({"description": "Address", "value": "docs.example.test/a"}),
                ),
                node(1, "AXWebArea", json!({"description": "Release checklist"})),
                node(2, "AXStaticText", json!({"value": "Tag, then publish."})),
            ],
        );
        assert_eq!(
            w.text,
            "Release checklist\ndocs.example.test/a\nTag, then publish."
        );
    }

    /// A terminal's newest output is at the end, so a long scrollback keeps its end.
    #[test]
    fn a_terminal_keeps_the_end() {
        let scrollback = format!("{}exit=0", "old line\n".repeat(10_000));
        let w = window(
            "Terminal",
            "com.apple.Terminal",
            vec![
                node(0, "AXWindow", json!({"title": "fatfish — zsh"})),
                node(1, "AXTextArea", json!({"value": scrollback})),
            ],
        );
        assert!(w.text.starts_with("fatfish — zsh\n"));
        assert!(w.text.ends_with("old line\nexit=0"));
        assert!(w.text.len() <= MAX_TEXT);
    }

    /// Any other app: menus and toolbars out, the window title without its " - <app>".
    #[test]
    fn a_native_app_skips_menus_and_toolbars() {
        let w = window(
            "TextEdit",
            "com.apple.TextEdit",
            vec![
                node(0, "AXWindow", json!({"title": "plan.txt - TextEdit"})),
                node(1, "AXToolbar", json!({})),
                node(2, "AXPopUpButton", json!({"value": "Helvetica"})),
                node(1, "AXScrollArea", json!({})),
                node(
                    2,
                    "AXTextArea",
                    json!({"value": "Timeline first.\nThen lenses."}),
                ),
            ],
        );
        assert_eq!(w.text, "plan.txt\nTimeline first.\nThen lenses.");
    }

    /// A web page's structure survives: sentences rejoined around inline links, headings, the
    /// counts a post's action bar labels over its buttons, a person card drawn as a button,
    /// and image alt text. Small buttons, short alt text and labels that repeat the text go.
    #[test]
    fn a_page_reads_like_markdown() {
        let w = window(
            "Google Chrome",
            "com.google.Chrome",
            vec![
                node(0, "AXWindow", json!({"title": "Feed - Google Chrome"})),
                node(
                    1,
                    "AXWebArea",
                    json!({"title": "Feed", "url": "https://x.example.test/feed"}),
                ),
                node(2, "AXHeading", json!({"title": "Story"})),
                node(3, "AXStaticText", json!({"value": "Story"})),
                node(2, "AXGroup", json!({})),
                node(3, "AXStaticText", json!({"value": "Launched custom "})),
                node(3, "AXGroup", json!({})),
                node(
                    4,
                    "AXLink",
                    json!({"title": "@mail", "url": "https://x.example.test/mail"}),
                ),
                node(5, "AXStaticText", json!({"value": "@mail"})),
                node(
                    3,
                    "AXStaticText",
                    json!({"value": ".example.test addresses this week."}),
                ),
                node(
                    2,
                    "AXGroup",
                    json!({"description": "Ada Lovelace @ada Oct 9 Shipped it"}),
                ),
                node(3, "AXStaticText", json!({"value": "Ada Lovelace"})),
                node(3, "AXStaticText", json!({"value": "@ada Oct 9 Shipped it"})),
                node(
                    3,
                    "AXGroup",
                    json!({"description": "12 replies, 3 reposts, 40 likes"}),
                ),
                node(4, "AXButton", json!({"description": "12 Replies. Reply"})),
                node(5, "AXStaticText", json!({"value": "12"})),
                node(
                    2,
                    "AXImage",
                    json!({"description": "A chart of weekly sign-ups"}),
                ),
                node(2, "AXImage", json!({"description": "Ada Lovelace"})),
                node(2, "AXButton", json!({})),
                node(3, "AXStaticText", json!({"value": "Grace Hopper"})),
                node(
                    3,
                    "AXStaticText",
                    json!({"value": "Writes compilers and explains them to admirals"}),
                ),
                node(3, "AXButton", json!({"description": "Follow @grace"})),
                node(4, "AXStaticText", json!({"value": "Follow"})),
            ],
        );
        assert_eq!(
            w.text,
            "Feed\nhttps://x.example.test/feed\n## Story\n\
             Launched custom [@mail](https://x.example.test/mail).example.test addresses this week.\n\
             Ada Lovelace\n@ada Oct 9 Shipped it\n12 replies, 3 reposts, 40 likes\n\
             [image: A chart of weekly sign-ups]\nGrace Hopper\n\
             Writes compilers and explains them to admirals"
        );
    }

    #[test]
    fn a_long_document_keeps_its_start_on_a_character_boundary() {
        let w = window(
            "TextEdit",
            "com.apple.TextEdit",
            vec![
                node(0, "AXWindow", json!({"title": "æøå"})),
                node(1, "AXTextArea", json!({"value": "ø".repeat(MAX_TEXT)})),
            ],
        );
        assert!(w.text.starts_with("æøå\nøø"));
        assert!(w.text.len() <= MAX_TEXT);
    }

    #[test]
    fn a_bad_capture_is_refused() {
        assert_eq!(
            Window::parse(b"{}").err(),
            Some(Reject::from("invalid_json"))
        );
        let v2 = json!({"v": 2, "app": "x", "nodes": []}).to_string();
        assert_eq!(
            Window::parse(v2.as_bytes()).err(),
            Some(Reject::from("unsupported_version"))
        );
        let empty = window("TextEdit", "com.apple.TextEdit", vec![]);
        assert_eq!(empty.line().err(), Some(Reject::from("empty_text")));
    }
}
