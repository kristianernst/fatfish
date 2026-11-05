//! A window capture's text, from the front window's accessibility tree as the fatfish app sends
//! it: `{"v":1,"app":NAME,"bundle":ID,"nodes":[{"depth":0,"role":"AXWindow",...},...]}`, nodes
//! in document order, flat, each with its depth and its non-empty `subrole`, `title`,
//! `description`, `value`, `url` and `selected`. What is content depends on the kind of app
//! (`APPS`): a browser keeps its page, a terminal the end of its text, an editor the open file,
//! a notes or document app the document, a chat the open conversation, mail the open message,
//! Finder the folder's file names. Sidebars listing other documents, chats or folders stay out,
//! and toolbars, tab strips, menus and controls are never content. The text reads like markdown:
//! sentences rejoined across inline links, `## ` headings, `[text](url)` links, image alt text,
//! and labels that carry data the visible text doesn't.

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

/// Which part of a window is content, by the kind of app it is.
#[derive(Clone, Copy)]
enum Kind {
    /// The web area holding the most text, under its title and URL. Any app not in `APPS` reads
    /// this way, from its whole window when it has no web area.
    Page,
    /// The largest text area (else the window), its end kept (newest last), under the title,
    /// led by a coding agent's name when the title names one (`AGENTS`).
    Terminal,
    /// The largest text area as a fenced code block (else nothing), under "<file> — <project>";
    /// with focus in a pane beside it (a chat or agent panel), that pane read like `Agent`.
    Editor,
    /// The smallest subtree holding every text area (a note's body, a block editor's blocks),
    /// else the window, without sidebars, under the title or the document's first line.
    Document,
    /// The window without sidebars, its end kept (newest last), under the title.
    Chat,
    /// A chat with a coding or AI agent: like `Chat`, with a blank line before each speaker's
    /// label ("You said:"), under the page's title, the window's, or the first other heading.
    Agent,
    /// The window without sidebars, under the message's first heading (its subject) or the title.
    Mail,
    /// The names in the window's last list, one per line, under the folder's name.
    Finder,
    /// A design file's page, top layers, selected layer, labelled fields and comments, under
    /// the file's name. The canvas has no text of its own, so nothing else is said.
    Design,
}

/// Apps by bundle id: the Mac's, then the Linux walker's (Flatpak or Snap id, desktop-file id,
/// else the lowercased X11 class). Browsers read like any unlisted app; they are here to say so.
const APPS: [(Kind, &[&str]); 9] = [
    (
        Kind::Page,
        &[
            "com.google.Chrome",
            "com.apple.Safari",
            "company.thebrowser.Browser",
            "com.microsoft.edgemac",
            "com.brave.Browser",
            "org.mozilla.firefox",
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "org.chromium.Chromium",
            "firefox",
            "brave-browser",
            "microsoft-edge",
        ],
    ),
    (
        Kind::Terminal,
        &[
            "com.apple.Terminal",
            "com.mitchellh.ghostty",
            "com.googlecode.iterm2",
            "dev.warp.Warp-Stable",
            "com.github.wez.wezterm",
            "org.gnome.Terminal",
            "gnome-terminal",
            "org.gnome.Console",
            "kgx",
            "org.kde.konsole",
            "konsole",
            "org.wezfurlong.wezterm",
            "kitty",
            "alacritty",
            "foot",
            "xterm",
            "xfce4-terminal",
        ],
    ),
    (
        Kind::Editor,
        &[
            "com.microsoft.VSCode",
            "com.todesktop.230313mzl4w4u92", // Cursor
            "com.exafunction.windsurf",
            "com.vscodium",
            "dev.kiro.desktop",
            "com.apple.dt.Xcode",
            "dev.zed.Zed",
            "com.sublimetext.4",
            "code",
            "code-oss",
            "com.visualstudio.code",
            "cursor",
            "codium",
            "com.vscodium.codium",
            "dev.zed.zed",
            "sublime_text",
        ],
    ),
    (
        Kind::Document,
        &[
            "com.apple.Notes",
            "net.shinyfrog.bear",
            "md.obsidian",
            "notion.id",
            "com.linear",
            "com.apple.iWork.Pages",
            "com.microsoft.Word",
            "com.apple.TextEdit",
            "com.apple.Preview",
            "obsidian",
            "md.obsidian.Obsidian",
            "notion-app",
            "org.gnome.TextEditor",
            "gnome-text-editor",
            "org.gnome.gedit",
            "gedit",
            "org.kde.kate",
            "kate",
            "libreoffice-writer",
            "org.gnome.Papers",
            "org.gnome.Evince",
            "evince",
            "org.kde.okular",
            "okular",
        ],
    ),
    (
        Kind::Chat,
        &[
            "com.tinyspeck.slackmacgap",
            "com.hnc.Discord",
            "com.microsoft.teams2",
            "com.apple.MobileSMS",
            "net.whatsapp.WhatsApp",
            "ru.keepcoder.Telegram",
            "slack",
            "com.slack.Slack",
            "discord",
            "com.discordapp.Discord",
            "org.telegram.desktop",
            "telegramdesktop",
            "signal",
            "org.signal.Signal",
        ],
    ),
    (
        Kind::Agent,
        &[
            "com.anthropic.claudefordesktop",
            "com.openai.codex", // ChatGPT, its Codex build
            "com.openai.chat",
            "ai.perplexity.mac",
        ],
    ),
    (
        Kind::Mail,
        &[
            "com.apple.mail",
            "com.microsoft.Outlook",
            "thunderbird",
            "org.mozilla.Thunderbird",
            "org.gnome.Evolution",
            "evolution",
        ],
    ),
    (Kind::Finder, &["com.apple.finder"]),
    (Kind::Design, &["com.figma.Desktop"]),
];

/// Coding agents a terminal's title can name, by their command, and what to call them.
const AGENTS: [(&str, &str); 4] = [
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("gemini", "Gemini CLI"),
    ("aider", "Aider"),
];

/// Fence names for file extensions an agent knows better by their language's name.
const LANGUAGES: [(&str, &str); 8] = [
    ("rs", "rust"),
    ("py", "python"),
    ("js", "javascript"),
    ("ts", "typescript"),
    ("rb", "ruby"),
    ("md", "markdown"),
    ("yml", "yaml"),
    ("kt", "kotlin"),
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
    subrole: String,
    title: String,
    description: String,
    value: String,
    url: String,
    selected: bool,
    focused: bool,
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

/// How much text node `i` and everything below it hold.
fn mass(nodes: &[Node], i: usize) -> usize {
    subtree(nodes, i).iter().map(|n| n.value.len()).sum()
}

/// The node with this role holding the most text.
fn largest(nodes: &[Node], role: &str) -> Option<usize> {
    (0..nodes.len())
        .filter(|&i| nodes[i].role == role)
        .max_by_key(|&i| mass(nodes, i))
}

fn text(capture: &Capture) -> String {
    let nodes = &capture.nodes;
    let Some(window) = nodes.first() else {
        return String::new();
    };
    let kind = APPS
        .iter()
        .find(|(_, ids)| ids.contains(&capture.bundle.as_str()))
        .map_or(Kind::Page, |&(kind, _)| kind);
    let named = parts(&window.title, &capture.app);
    let title = named.join(" — ");
    let title = title.as_str();
    match kind {
        Kind::Page => page(capture),
        Kind::Terminal => {
            let root = largest(nodes, "AXTextArea").filter(|&i| mass(nodes, i) > 0);
            let body = render(nodes, root.unwrap_or(0), true);
            let head = terminal(&window.title, &named);
            fit(&[&head], &clean(&body, &[&head]), tail)
        }
        Kind::Editor => editor(nodes, named),
        Kind::Document => {
            let body = render(nodes, editable(nodes).unwrap_or(0), false);
            let first = body
                .lines()
                .map(|l| l.trim_start_matches("## ").trim())
                .find(|l| !l.is_empty());
            let head = if title.is_empty() {
                first.unwrap_or("")
            } else {
                title
            };
            fit(&[head], &clean(&body, &[head]), start)
        }
        Kind::Chat => {
            let body = render(nodes, 0, false);
            fit(&[title], &clean(&body, &[title]), tail)
        }
        Kind::Agent => {
            let body = render(nodes, 0, false);
            let page = largest(nodes, "AXWebArea")
                .map(|i| parts(&nodes[i].title, &capture.app).join(" — "))
                .unwrap_or_default();
            let heading = body
                .lines()
                .filter_map(|l| l.strip_prefix("## "))
                .map(str::trim)
                .find(|h| !h.ends_with(':'));
            let head = [page.as_str(), title, heading.unwrap_or("")]
                .into_iter()
                .find(|h| !h.is_empty())
                .unwrap_or("");
            fit(&[head], &turns(&body, head), tail)
        }
        Kind::Mail => {
            let body = render(nodes, 0, false);
            let subject = body.lines().find_map(|l| l.strip_prefix("## "));
            let head = subject.unwrap_or(title).trim();
            fit(&[head], &clean(&body, &[head]), start)
        }
        Kind::Finder => fit(&[title], &files(nodes), start),
        Kind::Design => fit(&[title], &clean(&design(nodes), &[title]), start),
    }
}

/// A terminal's head: its title's parts, led by the coding agent the title names, so
/// "fatfish — claude — 80×24" is "Claude Code — fatfish".
fn terminal(title: &str, parts: &[&str]) -> String {
    let lower = title.to_lowercase();
    match AGENTS.iter().find(|(command, _)| lower.contains(command)) {
        Some((command, name)) => std::iter::once(*name)
            .chain(
                parts
                    .iter()
                    .copied()
                    .filter(|p| !p.to_lowercase().contains(command)),
            )
            .collect::<Vec<_>>()
            .join(" — "),
        None => parts.join(" — "),
    }
}

/// A conversation's lines, turns in order with a blank line before each speaker's label (a
/// heading like "You said:"); a speaker is only named where the window names one.
fn turns(body: &str, head: &str) -> String {
    let mut out = String::new();
    for line in clean(body, &[head]).lines() {
        if line.starts_with("## ") && line.ends_with(':') && !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_end().to_owned()
}

/// A browser's page, or any other app's window read like one.
fn page(capture: &Capture) -> String {
    let nodes = &capture.nodes;
    let window = &nodes[0];
    // The page: the web area holding the most text (a browser's tab, or a web-view app's body).
    let (title, url, root) = match largest(nodes, "AXWebArea") {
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
    let head = [title, url];
    fit(&head, &clean(&render(nodes, root, true), &head), start)
}

/// An editor's open file as a fenced code block under "<file> — <project>": the title's part
/// with a file extension leads, so "main.rs — fatfish — Cursor" and Xcode's
/// "fatfish — App.swift" read alike. With focus in a chat or agent panel, that conversation.
fn editor(nodes: &[Node], mut parts: Vec<&str>) -> String {
    if let Some(i) = parts.iter().position(|p| extension(p).is_some()) {
        let file = parts.remove(i);
        parts.insert(0, file);
    }
    let head = parts.join(" — ");
    let code = largest(nodes, "AXTextArea").filter(|&i| !nodes[i].value.trim().is_empty());
    if let Some(pane) = focused_pane(nodes, code) {
        return fit(&[&head], &turns(&render(nodes, pane, false), &head), tail);
    }
    let Some(code) = code.map(|i| nodes[i].value.trim_end().trim_start_matches('\n')) else {
        return head;
    };
    let lang = parts
        .first()
        .and_then(|file| extension(file))
        .map_or_else(String::new, language);
    let fence = fence(code);
    let room = MAX_TEXT.saturating_sub(head.len() + 2 * fence.len() + lang.len() + 3);
    let block = format!("{fence}{lang}\n{}\n{fence}", start(code, room));
    fit(&[&head], &block, start)
}

/// Backticks enough to fence `code`: one more than its longest run, so a markdown file's own
/// fences stay inside, and at least three.
fn fence(code: &str) -> String {
    let run = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(run.max(2) + 1)
}

/// The widest pane around the focused node that holds neither the open file nor a tree, when it
/// holds more than the focused node does: an editor's chat or agent panel, not its find field.
fn focused_pane(nodes: &[Node], code: Option<usize>) -> Option<usize> {
    let focused = nodes.iter().position(|n| n.focused)?;
    let mut pane = focused;
    for up in ancestors(nodes, focused) {
        let below = subtree(nodes, up);
        let holds_code = code.is_some_and(|c| (up..up + below.len()).contains(&c));
        match nodes[up].role.as_str() {
            "AXOutline" => return None,
            "AXWebArea" | "AXWindow" => break,
            _ if holds_code || below.iter().any(|n| n.role == "AXOutline") => break,
            _ => pane = up,
        }
    }
    (mass(nodes, pane) > mass(nodes, focused)).then_some(pane)
}

/// The nodes above node `i`, nearest first.
fn ancestors(nodes: &[Node], i: usize) -> impl Iterator<Item = usize> + '_ {
    let mut depth = nodes[i].depth;
    (0..i).rev().filter(move |&j| {
        let above = nodes[j].depth < depth;
        if above {
            depth = nodes[j].depth;
        }
        above
    })
}

/// A file name's extension: "rs" in "main.rs", none in "Makefile" or ".gitignore".
fn extension(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    let ext_like = !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric());
    (!stem.is_empty() && ext_like).then_some(ext)
}

fn language(ext: &str) -> String {
    let ext = ext.to_ascii_lowercase();
    match LANGUAGES.iter().find(|(e, _)| *e == ext) {
        Some((_, lang)) => (*lang).to_owned(),
        None => ext,
    }
}

/// The smallest subtree holding every text area with text: a note's body, or a block editor's
/// blocks and its page title.
fn editable(nodes: &[Node]) -> Option<usize> {
    let mut areas = (0..nodes.len())
        .filter(|&i| nodes[i].role == "AXTextArea" && !nodes[i].value.trim().is_empty());
    let first = areas.next()?;
    let last = areas.next_back().unwrap_or(first);
    // The nearest node at or before `first` shallower than everything up to `last` holds both.
    let floor = nodes[first + 1..=last]
        .iter()
        .map(|n| n.depth)
        .min()
        .unwrap_or(usize::MAX);
    (0..=first).rev().find(|&i| nodes[i].depth < floor)
}

/// Finder's items: the names in the window's last list (the sidebar's comes first), one per
/// line, selected ones marked. A list view's rows, an icon view's icons, a column view's column.
fn files(nodes: &[Node]) -> String {
    let lists = ["AXOutline", "AXList", "AXTable"];
    let Some(list) = (0..nodes.len())
        .rev()
        .find(|&i| lists.contains(&nodes[i].role.as_str()))
    else {
        return String::new();
    };
    let below = subtree(nodes, list);
    let mut names = Vec::new();
    for (i, item) in below.iter().enumerate().skip(1) {
        if item.depth != below[0].depth + 1 || item.role == "AXColumn" {
            continue;
        }
        let name = label(subtree(below, i));
        match (name.is_empty(), item.selected) {
            (true, _) => {}
            (false, true) => names.push(format!("{name} (selected)")),
            (false, false) => names.push(name),
        }
    }
    names.join("\n")
}

/// What the item at the top of `below` is called: its title, else the first text it shows,
/// else its description.
fn label(below: &[Node]) -> String {
    let shown = below.iter().find(|n| {
        ["AXTextField", "AXStaticText"].contains(&n.role.as_str()) && !n.value.trim().is_empty()
    });
    or(
        &below[0].title,
        &or(shown.map_or("", |n| &n.value), &below[0].description),
    )
}

/// A design file (Figma): the current page, the layers panel's top layers indented, the selected
/// layer, the labelled fields of the properties panel, and the comments panel. Panel labels,
/// toolbars and percentages (zoom, opacity) stay out.
fn design(nodes: &[Node]) -> String {
    const LAYERS: usize = 40;
    let span = |i: Option<usize>| i.map_or(0..0, |i| i..i + subtree(nodes, i).len());
    // The layers panel: the tree with the most nodes.
    let layers = (0..nodes.len())
        .filter(|&i| nodes[i].role == "AXOutline")
        .max_by_key(|&i| subtree(nodes, i).len());
    let comments = (0..nodes.len()).find(|&i| {
        !CONTROLS.contains(&nodes[i].role.as_str())
            && [&nodes[i].title, &nodes[i].description]
                .iter()
                .any(|t| t.trim().eq_ignore_ascii_case("comments"))
    });
    let (in_layers, in_comments) = (span(layers), span(comments));
    let mut lines = Vec::new();
    // The current page: the selected item of another list, like the pages list.
    let page = (0..nodes.len()).find(|&i| {
        nodes[i].selected
            && !in_layers.contains(&i)
            && ancestors(nodes, i)
                .any(|a| ["AXOutline", "AXList", "AXTable"].contains(&nodes[a].role.as_str()))
    });
    lines.extend(page.map(|i| format!("Page: {}", label(subtree(nodes, i)))));
    let mut selected = None;
    if let Some(layers) = layers {
        let below = subtree(nodes, layers);
        // The depths of the rows holding the current one: its nesting level.
        let mut open: Vec<usize> = Vec::new();
        let mut shown = 0;
        for (i, row) in below.iter().enumerate().filter(|(_, n)| n.role == "AXRow") {
            while open.last().is_some_and(|&depth| depth >= row.depth) {
                open.pop();
            }
            let name = label(subtree(below, i));
            if row.selected {
                selected = Some(name.clone());
            }
            if open.len() < 2 && shown < LAYERS && !name.is_empty() {
                lines.push(format!("{}- {name}", "  ".repeat(open.len())));
                shown += 1;
            }
            open.push(row.depth);
        }
    }
    lines.extend(selected.map(|name| format!("Selected: {name}")));
    for (i, n) in nodes.iter().enumerate() {
        let value = n.value.trim();
        let field = ["AXTextField", "AXComboBox", "AXTextArea"].contains(&n.role.as_str());
        if !field
            || value.is_empty()
            || value.ends_with('%')
            || in_layers.contains(&i)
            || in_comments.contains(&i)
            || ancestors(nodes, i).any(|a| CHROME.contains(&nodes[a].role.as_str()))
        {
            continue;
        }
        lines.push(match or(&n.description, &n.title).as_str() {
            "" => value.to_owned(),
            name => format!("{name}: {value}"),
        });
    }
    let said = comments.map_or_else(String::new, |i| render(nodes, i, false));
    if !said.trim().is_empty() {
        lines.push("Comments".to_owned());
        lines.push(said);
    }
    lines.join("\n")
}

/// The body's lines without blanks, repeats of a head line, or repeats of the line before.
fn clean(body: &str, head: &[&str]) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in body.lines().map(str::trim_end) {
        let bare = line.trim_start_matches("## ").trim();
        if !bare.is_empty() && !head.contains(&bare) && lines.last() != Some(&line) {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// The head's lines, then as much of the body as fits, cut by `start` or `tail`.
fn fit(head: &[&str], body: &str, cut: fn(&str, usize) -> &str) -> String {
    let head: Vec<&str> = head.iter().copied().filter(|l| !l.is_empty()).collect();
    let head = head.join("\n");
    let body = cut(body, MAX_TEXT.saturating_sub(head.len() + 1));
    [head.as_str(), body]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The subtree at `root` as text, a line per block and inline runs rejoined. Without `sidebars`,
/// lists of other places stay out: trees (folders, files, channels), navigation landmarks, and
/// a split view's panes before its last.
fn render(nodes: &[Node], root: usize, sidebars: bool) -> String {
    let mut out = String::new();
    let end = root + subtree(nodes, root).len();
    let mut i = root;
    while i < end {
        let node = &nodes[i];
        let below = subtree(nodes, i);
        let role = node.role.as_str();
        let whole = match role {
            _ if CHROME.contains(&role) => true,
            "AXOutline" if !sidebars => true,
            _ if !sidebars && node.subrole == "AXLandmarkNavigation" => true,
            "AXSplitGroup" if !sidebars => match last_pane(nodes, i) {
                Some(last) => {
                    i = last;
                    continue;
                }
                None => false,
            },
            // What the window marks as code: a block of lines fenced, inline code read as text.
            _ if node.subrole == "AXCodeStyleGroup" => {
                let code: String = below
                    .iter()
                    .filter(|n| n.role == "AXStaticText")
                    .map(|n| n.value.as_str())
                    .collect();
                let code = code.trim_matches('\n');
                let lines = code.contains('\n');
                if lines {
                    let fence = fence(code);
                    block(&mut out, &format!("{fence}\n{code}\n{fence}"));
                }
                lines
            }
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
                // A rich text area's runs repeat its value.
                !node.value.trim().is_empty()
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

/// The last pane of the split view at `i`, past its splitters.
fn last_pane(nodes: &[Node], i: usize) -> Option<usize> {
    let depth = nodes[i].depth + 1;
    (i + 1..i + subtree(nodes, i).len())
        .rev()
        .find(|&j| nodes[j].depth == depth && nodes[j].role != "AXSplitter")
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

/// A window title's parts, without the app's name at the end, an unsaved-changes dot, "Edited"
/// or a terminal's size: "● main.rs — fatfish — Cursor" is ["main.rs", "fatfish"], and
/// "fatfish — -zsh — 80×24" is ["fatfish", "-zsh"].
fn parts<'a>(title: &'a str, app: &str) -> Vec<&'a str> {
    let size = |p: &str| {
        p.split_once('×').is_some_and(|(w, h)| {
            [w, h]
                .iter()
                .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
    };
    let mut parts: Vec<&str> = title
        .split(" — ")
        .flat_map(|p| p.split(" – "))
        .flat_map(|p| p.split(" - "))
        .map(|p| p.trim().trim_start_matches('●').trim())
        .filter(|p| !p.is_empty() && *p != "Edited" && !size(p))
        .collect();
    // Several parts: drop the last if it contains the app ("Visual Studio Code"
    // for Code, "Obsidian v1.9.12" for Obsidian). One part: drop it if it equals,
    // starts with or ends with the app; keep it when the name sits in the middle
    // ("FAT6 xterm synth").
    if !app.is_empty() {
        let drop = match parts.as_slice() {
            [] => false,
            [p] => {
                *p == app
                    || p.strip_prefix(app)
                        .is_some_and(|rest| rest.starts_with(' '))
                    || p.strip_suffix(app).is_some_and(|rest| rest.ends_with(' '))
            }
            [.., p] => p.contains(app),
        };
        if drop {
            parts.pop();
        }
    }
    parts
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

    /// A window from its nodes as JSON, one per line, indented by depth to read as a tree.
    fn tree(app: &str, bundle: &str, nodes: &str) -> Window {
        window(
            app,
            bundle,
            serde_json::from_str(&format!("[{nodes}]")).unwrap(),
        )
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

    #[test]
    fn a_title_loses_its_app_name_and_state() {
        let none: [&str; 0] = [];
        assert_eq!(
            parts("● main.rs — fatfish — Cursor", "Cursor"),
            ["main.rs", "fatfish"]
        );
        assert_eq!(
            parts("Plan - Work - Obsidian v1.9.12", "Obsidian"),
            ["Plan", "Work"]
        );
        assert_eq!(parts("plan.txt — Edited", "TextEdit"), ["plan.txt"]);
        assert_eq!(
            parts("fatfish — -zsh — 80×24", "Terminal"),
            ["fatfish", "-zsh"]
        );
        assert_eq!(parts("Notes", "Notes"), none);
        assert_eq!(parts("Visual Studio Code", "Code"), none);
        assert_eq!(parts("Obsidian v1.9.12", "Obsidian"), none);
        assert_eq!(parts("FAT6 xterm synth", "xterm"), ["FAT6 xterm synth"]);
        assert_eq!(parts("hello — xterm", "xterm"), ["hello"]);
    }

    /// An Electron editor (Cursor, VS Code): the open file as rust under file and project; the
    /// explorer, tabs, a smaller chat draft and the status bar stay out. Assumes Monaco's text
    /// area holds the file, as in screen reader mode, which AXManualAccessibility turns on.
    #[test]
    fn an_electron_editor_keeps_the_open_file_assumes_monaco_text_area() {
        let w = tree(
            "Cursor",
            "com.todesktop.230313mzl4w4u92",
            r#"
            {"depth":0,"role":"AXWindow","title":"● main.rs — fatfish — Cursor"},
             {"depth":1,"role":"AXGroup"},
              {"depth":2,"role":"AXWebArea","title":"● main.rs — fatfish — Cursor"},
               {"depth":3,"role":"AXOutline","description":"Files Explorer"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXStaticText","value":"salaries.csv"},
               {"depth":3,"role":"AXTabGroup"},
                {"depth":4,"role":"AXRadioButton","title":"notes.md"},
               {"depth":3,"role":"AXGroup","description":"main.rs"},
                {"depth":4,"role":"AXTextArea","description":"Editor content","value":"fn main() {\n    let x = 1;\n\n    println!(\"{x}\");\n}\n"},
               {"depth":3,"role":"AXGroup","description":"Chat"},
                {"depth":4,"role":"AXTextArea","value":"explain this"},
               {"depth":3,"role":"AXGroup","description":"Status Bar"},
                {"depth":4,"role":"AXButton","description":"Ln 3, Col 5"},
                {"depth":4,"role":"AXStaticText","value":"Rust"}
            "#,
        );
        assert_eq!(
            w.text,
            "main.rs — fatfish\n```rust\nfn main() {\n    let x = 1;\n\n    println!(\"{x}\");\n}\n```"
        );
    }

    /// Xcode's title puts the project first; the file still leads. The navigator and a smaller
    /// console stay out. Assumes the source editor is an AXTextArea holding the file.
    #[test]
    fn xcode_names_the_file_before_the_project() {
        let w = tree(
            "Xcode",
            "com.apple.dt.Xcode",
            r#"
            {"depth":0,"role":"AXWindow","title":"fatfish — App.swift"},
             {"depth":1,"role":"AXSplitGroup"},
              {"depth":2,"role":"AXGroup","description":"Navigator"},
               {"depth":3,"role":"AXOutline","description":"Project navigator"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXStaticText","value":"Secrets.xcconfig"},
              {"depth":2,"role":"AXSplitter"},
              {"depth":2,"role":"AXGroup","description":"Editor"},
               {"depth":3,"role":"AXTextArea","description":"Source Editor","value":"import AppKit\n\nlet app = NSApplication.shared\n"},
               {"depth":3,"role":"AXTextArea","description":"Console","value":"Build succeeded"}
            "#,
        );
        assert_eq!(
            w.text,
            "App.swift — fatfish\n```swift\nimport AppKit\n\nlet app = NSApplication.shared\n```"
        );
    }

    /// A markdown file's own fences stay inside a longer one. VS Code's app is named "Code"
    /// though its title ends in "Visual Studio Code".
    #[test]
    fn a_markdown_file_keeps_its_own_fences() {
        let w = tree(
            "Code",
            "com.microsoft.VSCode",
            r#"
            {"depth":0,"role":"AXWindow","title":"README.md — fatfish — Visual Studio Code"},
             {"depth":1,"role":"AXTextArea","value":"Run:\n```sh\ncargo test\n```"}
            "#,
        );
        assert_eq!(
            w.text,
            "README.md — fatfish\n````markdown\nRun:\n```sh\ncargo test\n```\n````"
        );
    }

    /// Terminal.app: the text area under its title without the "80×24"; another tab's title
    /// and the blank rows below the prompt stay out.
    #[test]
    fn a_terminal_heads_with_its_cleaned_title() {
        let w = tree(
            "Terminal",
            "com.apple.Terminal",
            r#"
            {"depth":0,"role":"AXWindow","title":"fatfish — -zsh — 80×24"},
             {"depth":1,"role":"AXTabGroup"},
              {"depth":2,"role":"AXRadioButton","title":"prod — ssh"},
             {"depth":1,"role":"AXSplitGroup"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXTextArea","value":"$ cargo test\ntest result: ok. 726 passed\n$ \n\n\n"},
               {"depth":3,"role":"AXScrollBar"}
            "#,
        );
        assert_eq!(
            w.text,
            "fatfish — -zsh\n$ cargo test\ntest result: ok. 726 passed\n$"
        );
    }

    /// Notes: the open note only, titled by its first line since the window is just "Notes".
    /// The folders, the list of other notes and the search field stay out. Assumes a split view
    /// whose last pane holds the body as one AXTextArea.
    #[test]
    fn notes_keeps_the_open_note_only() {
        let w = tree(
            "Notes",
            "com.apple.Notes",
            r#"
            {"depth":0,"role":"AXWindow","title":"Notes"},
             {"depth":1,"role":"AXToolbar"},
              {"depth":2,"role":"AXTextField","description":"Search","value":"gift"},
             {"depth":1,"role":"AXSplitGroup"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXOutline","description":"Folders"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXStaticText","value":"Private"},
              {"depth":2,"role":"AXSplitter"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXTable","description":"Notes"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXStaticText","value":"Gift ideas"},
                 {"depth":5,"role":"AXStaticText","value":"A scarf for Ada"},
              {"depth":2,"role":"AXSplitter"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXTextArea","value":"Launch plan\nShip the lens table.\n\nThen check real dumps."}
            "#,
        );
        assert_eq!(
            w.text,
            "Launch plan\nShip the lens table.\nThen check real dumps."
        );
    }

    /// A block editor (Notion): every block under the page's title, once each though a block's
    /// runs repeat its value; the page tree stays out. Assumes each block is an AXTextArea.
    #[test]
    fn a_block_editor_keeps_every_block() {
        let w = tree(
            "Notion",
            "notion.id",
            r#"
            {"depth":0,"role":"AXWindow","title":"Roadmap"},
             {"depth":1,"role":"AXWebArea","title":"Roadmap"},
              {"depth":2,"role":"AXGroup","subrole":"AXLandmarkNavigation"},
               {"depth":3,"role":"AXLink","url":"https://www.notion.so/salary-review"},
                {"depth":4,"role":"AXStaticText","value":"Salary review"},
              {"depth":2,"role":"AXGroup","subrole":"AXLandmarkMain"},
               {"depth":3,"role":"AXButton","description":"Share"},
               {"depth":3,"role":"AXGroup"},
                {"depth":4,"role":"AXTextArea","value":"Roadmap"},
                {"depth":4,"role":"AXGroup"},
                 {"depth":5,"role":"AXTextArea","value":"Ship app lenses.\nThen real dumps."},
                  {"depth":6,"role":"AXStaticText","value":"Ship app lenses."},
                  {"depth":6,"role":"AXStaticText","value":"Then real dumps."},
                {"depth":4,"role":"AXGroup"},
                 {"depth":5,"role":"AXTextArea","value":"Owner reviews."}
            "#,
        );
        assert_eq!(
            w.text,
            "Roadmap\nShip app lenses.\nThen real dumps.\nOwner reviews."
        );
    }

    /// Preview: a PDF's text without its thumbnail sidebar. Assumes the page text is static
    /// text in the split view's last pane.
    #[test]
    fn a_pdf_skips_its_thumbnails() {
        let w = tree(
            "Preview",
            "com.apple.Preview",
            r#"
            {"depth":0,"role":"AXWindow","title":"paper.pdf"},
             {"depth":1,"role":"AXSplitGroup"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXList","description":"Thumbnails"},
                {"depth":4,"role":"AXStaticText","value":"1"},
                {"depth":4,"role":"AXStaticText","value":"2"},
              {"depth":2,"role":"AXSplitter"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXGroup"},
                {"depth":4,"role":"AXStaticText","value":"Abstract"},
                {"depth":4,"role":"AXStaticText","value":"We measure capture quality."}
            "#,
        );
        assert_eq!(w.text, "paper.pdf\nAbstract\nWe measure capture quality.");
    }

    /// Slack: the open channel under its name; the workspace switcher and the channel sidebar
    /// stay out. Assumes the sidebar is a tree (AXOutline) and senders are static text.
    #[test]
    fn slack_keeps_the_open_channel_only() {
        let w = tree(
            "Slack",
            "com.tinyspeck.slackmacgap",
            r#"
            {"depth":0,"role":"AXWindow","title":"general (Channel) - Acme - Slack"},
             {"depth":1,"role":"AXGroup"},
              {"depth":2,"role":"AXWebArea","title":"general (Channel) - Acme - Slack"},
               {"depth":3,"role":"AXTabGroup","description":"Workspaces"},
                {"depth":4,"role":"AXRadioButton","title":"Other workspace"},
               {"depth":3,"role":"AXOutline","description":"Channels and direct messages"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXStaticText","value":"hiring"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXStaticText","value":"Grace Hopper"},
               {"depth":3,"role":"AXGroup"},
                {"depth":4,"role":"AXHeading"},
                 {"depth":5,"role":"AXStaticText","value":"general"},
                {"depth":4,"role":"AXList"},
                 {"depth":5,"role":"AXGroup"},
                  {"depth":6,"role":"AXStaticText","value":"Ada Lovelace"},
                  {"depth":6,"role":"AXStaticText","value":"Ship the lens table today?"},
                 {"depth":5,"role":"AXGroup"},
                  {"depth":6,"role":"AXStaticText","value":"Grace Hopper"},
                  {"depth":6,"role":"AXStaticText","value":"Yes, after the gate passes."},
                {"depth":4,"role":"AXTextArea","description":"Message to general"}
            "#,
        );
        assert_eq!(
            w.text,
            "general (Channel) — Acme\n## general\nAda Lovelace\nShip the lens table today?\n\
             Grace Hopper\nYes, after the gate passes."
        );
    }

    /// A web chat (Claude, ChatGPT): the conversation without the sidebar of other chats. Its
    /// title is only the app's name, so there is no head. Assumes the sidebar is a navigation
    /// landmark, which needs the app to send `subrole`.
    #[test]
    fn a_web_chat_skips_its_other_chats_assumes_nav_subrole() {
        let w = tree(
            "Claude",
            "com.anthropic.claudefordesktop",
            r#"
            {"depth":0,"role":"AXWindow","title":"Claude"},
             {"depth":1,"role":"AXWebArea","title":"Claude"},
              {"depth":2,"role":"AXGroup","subrole":"AXLandmarkNavigation","description":"Sidebar"},
               {"depth":3,"role":"AXList"},
                {"depth":4,"role":"AXLink","url":"https://claude.ai/chat/2"},
                 {"depth":5,"role":"AXStaticText","value":"Birthday gift ideas"},
              {"depth":2,"role":"AXGroup","subrole":"AXLandmarkMain"},
               {"depth":3,"role":"AXStaticText","value":"Plan the app lenses."},
               {"depth":3,"role":"AXStaticText","value":"Start with a table from bundle id to kind."},
               {"depth":3,"role":"AXTextArea","description":"Write your prompt to Claude"}
            "#,
        );
        assert_eq!(
            w.text,
            "Plan the app lenses.\nStart with a table from bundle id to kind."
        );
    }

    /// Messages: a long conversation keeps its newest messages; the list of other conversations
    /// stays out. Assumes a split view with that list as its first pane.
    #[test]
    fn a_long_chat_keeps_its_newest_messages() {
        let mut nodes = vec![
            node(0, "AXWindow", json!({"title": "Messages"})),
            node(1, "AXSplitGroup", json!({})),
            node(2, "AXList", json!({"description": "Conversations"})),
            node(3, "AXStaticText", json!({"value": "Sam: see you Sunday"})),
            node(2, "AXSplitter", json!({})),
            node(2, "AXList", json!({"description": "Messages"})),
        ];
        nodes.extend((0..3000).map(|i| {
            node(
                3,
                "AXStaticText",
                json!({"value": format!("message {i:04} in the open chat")}),
            )
        }));
        let w = window("Messages", "com.apple.MobileSMS", nodes);
        assert!(
            w.text
                .ends_with("message 2998 in the open chat\nmessage 2999 in the open chat")
        );
        assert!(!w.text.contains("message 0000") && !w.text.contains("Sunday"));
        assert!(w.text.len() <= MAX_TEXT);
    }

    /// Mail: the open message under its subject, then the header the viewer shows; the
    /// mailboxes and the message list stay out. Assumes the subject is a heading and the
    /// mailboxes, list and message are a split view's panes.
    #[test]
    fn mail_keeps_the_open_message_assumes_subject_heading() {
        let w = tree(
            "Mail",
            "com.apple.mail",
            r#"
            {"depth":0,"role":"AXWindow","title":"Inbox – 12 messages"},
             {"depth":1,"role":"AXToolbar"},
              {"depth":2,"role":"AXButton","description":"Reply"},
             {"depth":1,"role":"AXSplitGroup"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXOutline","description":"Mailboxes"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXStaticText","value":"Bank"},
              {"depth":2,"role":"AXSplitter"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXTable","description":"Messages"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXStaticText","value":"Your statement is ready"},
              {"depth":2,"role":"AXSplitter"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXGroup"},
                {"depth":4,"role":"AXHeading"},
                 {"depth":5,"role":"AXStaticText","value":"Launch plan"},
                {"depth":4,"role":"AXStaticText","value":"From: Ada Lovelace"},
                {"depth":4,"role":"AXStaticText","value":"To: Grace Hopper"},
                {"depth":4,"role":"AXStaticText","value":"9 October 2026 at 10:42"},
                {"depth":4,"role":"AXWebArea"},
                 {"depth":5,"role":"AXStaticText","value":"Ship the lens table on Friday."}
            "#,
        );
        assert_eq!(
            w.text,
            "Launch plan\nFrom: Ada Lovelace\nTo: Grace Hopper\n9 October 2026 at 10:42\n\
             Ship the lens table on Friday."
        );
    }

    /// Finder: the folder's names, one per line, selected ones marked, from a list view's rows
    /// and an icon view's icons; the sidebar stays out. Assumes the sidebar comes first, an icon
    /// view is an AXList of titled icons, and the app sends `selected`.
    #[test]
    fn finder_lists_the_folder_assumes_selected_attribute() {
        let rows = tree(
            "Finder",
            "com.apple.finder",
            r#"
            {"depth":0,"role":"AXWindow","title":"Projects"},
             {"depth":1,"role":"AXToolbar"},
              {"depth":2,"role":"AXTextField","description":"Search"},
             {"depth":1,"role":"AXSplitGroup"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXOutline","description":"sidebar"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXCell"},
                  {"depth":6,"role":"AXStaticText","value":"Downloads"},
              {"depth":2,"role":"AXSplitter"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXOutline"},
                {"depth":4,"role":"AXRow"},
                 {"depth":5,"role":"AXCell"},
                  {"depth":6,"role":"AXImage"},
                  {"depth":6,"role":"AXTextField","value":"fatfish"},
                 {"depth":5,"role":"AXCell"},
                  {"depth":6,"role":"AXStaticText","value":"Today at 10:42"},
                {"depth":4,"role":"AXRow","selected":true},
                 {"depth":5,"role":"AXCell"},
                  {"depth":6,"role":"AXTextField","value":"lens-notes.md"},
                {"depth":4,"role":"AXColumn","title":"Name"}
            "#,
        );
        assert_eq!(rows.text, "Projects\nfatfish\nlens-notes.md (selected)");
        let icons = tree(
            "Finder",
            "com.apple.finder",
            r#"
            {"depth":0,"role":"AXWindow","title":"Downloads"},
             {"depth":1,"role":"AXSplitGroup"},
              {"depth":2,"role":"AXOutline"},
               {"depth":3,"role":"AXRow"},
                {"depth":4,"role":"AXStaticText","value":"Applications"},
              {"depth":2,"role":"AXSplitter"},
              {"depth":2,"role":"AXScrollArea"},
               {"depth":3,"role":"AXList"},
                {"depth":4,"role":"AXImage","title":"invoice.pdf"},
                {"depth":4,"role":"AXImage","title":"draft.key","selected":true}
            "#,
        );
        assert_eq!(icons.text, "Downloads\ninvoice.pdf\ndraft.key (selected)");
    }

    /// Figma: the file's name (an em dash in it survives), the current page, the top two levels
    /// of layers, the selected layer, the labelled fields and the comments. The menu, zoom,
    /// tabs bar, plugin button, panel labels and opacity percentage stay out. Assumes the pages
    /// are a list and the layers a tree of nested rows, both marked with `selected`, fields
    /// labelled by their description, and the comments panel labelled "Comments".
    #[test]
    fn figma_outlines_the_design_file_assumes_layer_tree() {
        let w = tree(
            "Figma",
            "com.figma.Desktop",
            r#"
            {"depth":0,"role":"AXWindow","title":"Sidekicks — Product design – Figma"},
             {"depth":1,"role":"AXTabGroup"},
              {"depth":2,"role":"AXRadioButton","title":"Recents"},
             {"depth":1,"role":"AXWebArea","title":"Sidekicks — Product design – Figma"},
              {"depth":2,"role":"AXToolbar"},
               {"depth":3,"role":"AXButton","description":"Main menu"},
               {"depth":3,"role":"AXComboBox","description":"Zoom","value":"100%"},
              {"depth":2,"role":"AXList","description":"Pages"},
               {"depth":3,"role":"AXRow","selected":true},
                {"depth":4,"role":"AXStaticText","value":"Cover"},
               {"depth":3,"role":"AXRow"},
                {"depth":4,"role":"AXStaticText","value":"Explorations"},
              {"depth":2,"role":"AXOutline","description":"Layers"},
               {"depth":3,"role":"AXRow"},
                {"depth":4,"role":"AXStaticText","value":"Hero"},
                {"depth":4,"role":"AXGroup"},
                 {"depth":5,"role":"AXRow","selected":true},
                  {"depth":6,"role":"AXStaticText","value":"Headline"},
                  {"depth":6,"role":"AXGroup"},
                   {"depth":7,"role":"AXRow"},
                    {"depth":8,"role":"AXStaticText","value":"Headline text"},
               {"depth":3,"role":"AXRow"},
                {"depth":4,"role":"AXStaticText","value":"Footer"},
              {"depth":2,"role":"AXGroup","description":"Design panel"},
               {"depth":3,"role":"AXStaticText","value":"Layout"},
               {"depth":3,"role":"AXTextField","description":"W","value":"1440"},
               {"depth":3,"role":"AXTextField","description":"H","value":"120"},
               {"depth":3,"role":"AXComboBox","description":"Font","value":"Inter"},
               {"depth":3,"role":"AXTextField","description":"Opacity","value":"100%"},
               {"depth":3,"role":"AXButton"},
                {"depth":4,"role":"AXStaticText","value":"Run plugin"},
              {"depth":2,"role":"AXGroup","description":"Comments"},
               {"depth":3,"role":"AXStaticText","value":"Ada: make the headline shorter."}
            "#,
        );
        assert_eq!(
            w.text,
            "Sidekicks — Product design\nPage: Cover\n- Hero\n  - Headline\n- Footer\n\
             Selected: Headline\nW: 1440\nH: 120\nFont: Inter\nComments\n\
             Ada: make the headline shorter."
        );
        let canvas = tree(
            "Figma",
            "com.figma.Desktop",
            r#"
            {"depth":0,"role":"AXWindow","title":"Landing page – Figma"},
             {"depth":1,"role":"AXStaticText","value":"Design"}
            "#,
        );
        assert_eq!(canvas.text, "Landing page");
    }

    /// An agent app (ChatGPT's Codex build): the open conversation under its heading, since the
    /// title is only the app's name; a blank line before each speaker's label; a marked code
    /// block fenced. The sidebar of other chats, the model picker, the copy button and the empty
    /// composer stay out. Assumes speaker labels are headings ending in ":" (as in a real
    /// capture), the title a heading, the sidebar a nav landmark and code `AXCodeStyleGroup`.
    #[test]
    fn an_agent_chat_keeps_its_turns_assumes_speaker_headings() {
        let w = tree(
            "ChatGPT",
            "com.openai.codex",
            r#"
            {"depth":0,"role":"AXWindow","title":"ChatGPT"},
             {"depth":1,"role":"AXWebArea","title":"ChatGPT"},
              {"depth":2,"role":"AXGroup","subrole":"AXLandmarkNavigation"},
               {"depth":3,"role":"AXLink"},
                {"depth":4,"role":"AXStaticText","value":"Plan a birthday party"},
               {"depth":3,"role":"AXStaticText","value":"⌃1"},
              {"depth":2,"role":"AXGroup","subrole":"AXLandmarkMain"},
               {"depth":3,"role":"AXHeading"},
                {"depth":4,"role":"AXStaticText","value":"Design a desk stand"},
               {"depth":3,"role":"AXHeading"},
                {"depth":4,"role":"AXStaticText","value":"You said:"},
               {"depth":3,"role":"AXStaticText","value":"Make it print without supports."},
               {"depth":3,"role":"AXHeading"},
                {"depth":4,"role":"AXStaticText","value":"ChatGPT said:"},
               {"depth":3,"role":"AXStaticText","value":"Use a 45 degree chamfer."},
               {"depth":3,"role":"AXGroup","subrole":"AXCodeStyleGroup"},
                {"depth":4,"role":"AXStaticText","value":"chamfer(45)\n"},
                {"depth":4,"role":"AXStaticText","value":"print()"},
               {"depth":3,"role":"AXButton"},
                {"depth":4,"role":"AXStaticText","value":"Copy code"},
               {"depth":3,"role":"AXPopUpButton","title":"GPT-5"},
               {"depth":3,"role":"AXTextArea","description":"Ask anything"},
               {"depth":3,"role":"AXButton","description":"Send prompt"}
            "#,
        );
        assert_eq!(
            w.text,
            "Design a desk stand\n## You said:\nMake it print without supports.\n\n\
             ## ChatGPT said:\nUse a 45 degree chamfer.\n```\nchamfer(45)\nprint()\n```"
        );
    }

    /// Claude: a long conversation keeps its newest turns under the page's title (the window's
    /// is just "Claude"), its sidebar out. Assumes the web area's title names the chat.
    #[test]
    fn a_long_agent_chat_keeps_its_newest_turns_assumes_page_title() {
        let mut nodes = vec![
            node(0, "AXWindow", json!({"title": "Claude"})),
            node(1, "AXWebArea", json!({"title": "Lens plan - Claude"})),
            node(2, "AXGroup", json!({"subrole": "AXLandmarkNavigation"})),
            node(3, "AXStaticText", json!({"value": "Birthday gift ideas"})),
            node(2, "AXGroup", json!({})),
        ];
        for i in 0..2000 {
            let speaker = if i % 2 == 0 {
                "You said:"
            } else {
                "Claude said:"
            };
            nodes.push(node(3, "AXHeading", json!({})));
            nodes.push(node(4, "AXStaticText", json!({"value": speaker})));
            nodes.push(node(
                3,
                "AXStaticText",
                json!({"value": format!("turn {i}")}),
            ));
        }
        let w = window("Claude", "com.anthropic.claudefordesktop", nodes);
        assert!(w.text.starts_with("Lens plan\n"), "{}", &w.text[..40]);
        assert!(w.text.ends_with("turn 1998\n\n## Claude said:\nturn 1999"));
        assert!(!w.text.contains("turn 0\n") && !w.text.contains("Birthday"));
        assert!(w.text.len() <= MAX_TEXT);
    }

    /// Cursor with focus in its chat panel: that conversation instead of the code, its end
    /// kept, under the file and project; the explorer and model picker stay out. With focus on
    /// the code, the code. Assumes the app sends `focused` on the focused node, and that the
    /// open file is the largest text area (a draft longer than the file would pass for it).
    #[test]
    fn an_editor_reads_its_focused_chat_panel_assumes_focused_attribute() {
        let chat = |focus_code: bool, focus_chat: bool| {
            let nodes = format!(
                r#"
                {{"depth":0,"role":"AXWindow","title":"main.rs — fatfish — Cursor"}},
                 {{"depth":1,"role":"AXWebArea"}},
                  {{"depth":2,"role":"AXOutline","description":"Files Explorer"}},
                   {{"depth":3,"role":"AXRow"}},
                    {{"depth":4,"role":"AXStaticText","value":"secrets.env"}},
                  {{"depth":2,"role":"AXGroup","description":"Editor"}},
                   {{"depth":3,"role":"AXTextArea","value":"fn main() {{\n    lens::run();\n}}\n","focused":{focus_code}}},
                  {{"depth":2,"role":"AXGroup","description":"Chat"}},
                   {{"depth":3,"role":"AXGroup"}},
                    {{"depth":4,"role":"AXStaticText","value":"Fix the failing test."}},
                    {{"depth":4,"role":"AXStaticText","value":"I changed the assertion."}},
                   {{"depth":3,"role":"AXGroup"}},
                    {{"depth":4,"role":"AXPopUpButton","title":"claude-opus"}},
                    {{"depth":4,"role":"AXTextArea","value":"add a test","focused":{focus_chat}}}
                "#
            );
            tree("Cursor", "com.todesktop.230313mzl4w4u92", &nodes).text
        };
        assert_eq!(
            chat(false, true),
            "main.rs — fatfish\nFix the failing test.\nI changed the assertion.\nadd a test"
        );
        assert_eq!(
            chat(true, false),
            "main.rs — fatfish\n```rust\nfn main() {\n    lens::run();\n}\n```"
        );
    }

    /// A terminal running a coding agent names it first: Terminal.app's "<dir> — <process>"
    /// title, and Ghostty's title as Claude Code sets it. Assumes those titles.
    #[test]
    fn a_terminal_names_its_coding_agent_assumes_title() {
        let terminal = |app: &str, bundle: &str, title: &str| {
            window(
                app,
                bundle,
                vec![
                    node(0, "AXWindow", json!({"title": title})),
                    node(
                        1,
                        "AXTextArea",
                        json!({"value": "> fix the auth test\n⏺ Done. 726 passed.\n"}),
                    ),
                ],
            )
            .text
        };
        assert_eq!(
            terminal(
                "Terminal",
                "com.apple.Terminal",
                "fatfish — claude — 120×40"
            ),
            "Claude Code — fatfish\n> fix the auth test\n⏺ Done. 726 passed."
        );
        assert_eq!(
            terminal("Ghostty", "com.mitchellh.ghostty", "✳ Claude Code"),
            "Claude Code\n> fix the auth test\n⏺ Done. 726 passed."
        );
    }

    /// A one-part Obsidian title that is only the app name (with version) is
    /// dropped, so the note body leads and "Obsidian v1.9.12" is not a heading.
    #[test]
    fn obsidian_title_alone_is_not_the_heading() {
        let w = tree(
            "Obsidian",
            "md.obsidian",
            r#"
            {"depth":0,"role":"AXWindow","title":"Obsidian v1.9.12"},
             {"depth":1,"role":"AXTextArea","value":"Ship the lens.\nThen real dumps."}
            "#,
        );
        assert_eq!(w.text, "Ship the lens.\nThen real dumps.");
        assert!(!w.text.contains("Obsidian v1.9.12"));
    }

    /// gedit (Linux): the open file's text, not the language list beside it.
    /// Trimmed from a real AT-SPI dump of gedit 48.1 on synthetic lorem (FAT-6).
    #[test]
    fn gedit_keeps_the_open_file_not_the_language_list() {
        let w = tree(
            "gedit",
            "org.gnome.gedit",
            r#"
            {"depth":0,"role":"AXWindow","title":"lorem.txt - gedit"},
             {"depth":1,"role":"AXToolbar"},
              {"depth":2,"role":"AXButton","title":"Save"},
             {"depth":1,"role":"AXList"},
              {"depth":2,"role":"AXStaticText","title":"Plain Text","value":"Plain Text"},
              {"depth":2,"role":"AXStaticText","title":"Python","value":"Python"},
             {"depth":1,"role":"AXTextArea","value":"Lorem ipsum dolor sit amet, consectetur adipiscing elit.\nSed do eiusmod tempor incididunt ut labore et dolore magna aliqua.\n"}
            "#,
        );
        assert_eq!(
            w.text,
            "lorem.txt\nLorem ipsum dolor sit amet, consectetur adipiscing elit.\nSed do eiusmod tempor incididunt ut labore et dolore magna aliqua."
        );
        assert!(!w.text.contains("Plain Text"));
        assert!(!w.text.contains("Python"));
    }

    /// Each Linux id reads exactly like a Mac app of its kind, and unlike a page.
    #[test]
    fn linux_ids_read_like_their_mac_kind() {
        let probe = |bundle: &str| {
            tree(
                "App",
                bundle,
                r#"
                {"depth":0,"role":"AXWindow","title":"notes.md - work - claude"},
                 {"depth":1,"role":"AXOutline"},
                  {"depth":2,"role":"AXStaticText","value":"Other document"},
                 {"depth":1,"role":"AXHeading","title":"Subject line"},
                 {"depth":1,"role":"AXStaticText","value":"Before the text area."},
                 {"depth":1,"role":"AXTextArea","value":"first line\nlast line"}
                "#,
            )
            .text
        };
        let page = probe("com.google.Chrome");
        let mut checked = 0;
        for (kind, ids) in APPS {
            // A Mac app of this kind, and the kind's first Linux id.
            let (mac, first) = match kind {
                Kind::Page => ("com.google.Chrome", "google-chrome"),
                Kind::Terminal => ("com.apple.Terminal", "org.gnome.Terminal"),
                Kind::Editor => ("com.microsoft.VSCode", "code"),
                Kind::Document => ("com.apple.TextEdit", "obsidian"),
                Kind::Chat => ("com.tinyspeck.slackmacgap", "slack"),
                Kind::Mail => ("com.apple.mail", "thunderbird"),
                _ => continue,
            };
            let expected = probe(mac);
            assert!(
                mac == "com.google.Chrome" || expected != page,
                "{mac} reads like a page"
            );
            for id in ids.iter().skip_while(|id| **id != first) {
                assert_eq!(probe(id), expected, "{id} reads unlike {mac}");
                checked += 1;
            }
        }
        assert_eq!(checked, 55);
    }

    /// An app with no profile reads like a page, as before: its sidebar stays in.
    #[test]
    fn an_unlisted_app_reads_like_a_page() {
        let w = tree(
            "System Settings",
            "com.apple.systempreferences",
            r#"
            {"depth":0,"role":"AXWindow","title":"Privacy & Security"},
             {"depth":1,"role":"AXSplitGroup"},
              {"depth":2,"role":"AXOutline"},
               {"depth":3,"role":"AXStaticText","value":"Wi-Fi"},
              {"depth":2,"role":"AXSplitter"},
              {"depth":2,"role":"AXStaticText","value":"Allow applications from"}
            "#,
        );
        assert_eq!(w.text, "Privacy & Security\nWi-Fi\nAllow applications from");
    }
}
