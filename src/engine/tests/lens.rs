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
/// Trimmed from a real AT-SPI dump of gedit 48.1 on synthetic lorem.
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
            Kind::Workspace => ("com.tinyapp.TablePlus", "libreoffice-calc"),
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
    assert!(
        checked >= 130,
        "expected >= 130 Linux ids checked, got {checked}"
    );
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

/// Every modern macOS bundle ID resolves to its intended archetype cleanly.
#[test]
fn modern_bundle_ids_resolve_to_their_archetypes() {
    let probe = |bundle: &str| {
        tree(
            "App",
            bundle,
            r#"
            {"depth":0,"role":"AXWindow","title":"notes.rs - work - claude"},
             {"depth":1,"role":"AXOutline"},
              {"depth":2,"role":"AXStaticText","value":"Sidebar item"},
             {"depth":1,"role":"AXHeading","title":"Subject line"},
             {"depth":1,"role":"AXHeading","title":"You said:"},
             {"depth":1,"role":"AXStaticText","value":"Before the text area."},
             {"depth":1,"role":"AXTextArea","value":"fn main() {}\n"}
            "#,
        )
        .text
    };
    let page = probe("com.google.Chrome");
    let groups: [(&str, &[&str]); 6] = [
        (
            "com.anthropic.claudefordesktop",
            &["com.t3tools.t3code", "com.conductor.app"],
        ),
        (
            "com.microsoft.VSCode",
            &[
                "com.google.antigravity",
                "dev.zed.Zed-Preview",
                "dev.zed.Zed-Nightly",
                "com.microsoft.VSCodeInsiders",
            ],
        ),
        (
            "com.google.Chrome",
            &[
                "company.thebrowser.dia",
                "com.duckduckgo.macos.browser",
                "org.mozilla.firefoxdeveloperedition",
                "org.mozilla.nightly",
                "com.apple.SafariTechnologyPreview",
                "app.zen-browser.zen",
                "com.kagi.kagimacos",
            ],
        ),
        (
            "com.apple.Terminal",
            &["net.kovidgoyal.kitty", "org.alacritty"],
        ),
        (
            "com.tinyspeck.slackmacgap",
            &["org.whispersystems.signal-desktop", "im.riot.app"],
        ),
        (
            "com.apple.mail",
            &["com.superhuman.electron", "com.mimestream.Mimestream"],
        ),
    ];
    for (reference, ids) in groups {
        let expected = probe(reference);
        assert!(
            reference == "com.google.Chrome" || expected != page,
            "{reference} must be distinguishable from Kind::Page"
        );
        for &id in ids {
            assert_eq!(probe(id), expected, "{id} should match {reference}");
        }
    }
}

/// A web page with an `AXLandmarkMain` holding >= 60% of the web area's text mass
/// keeps only `<main>` under the web area's title and URL, dropping surrounding chrome.
/// Below 60%, it falls back to the full `AXWebArea`.
#[test]
fn page_prefers_dominant_main_landmark_at_sixty_percent_threshold() {
    let make_page = |chrome_len: usize, main_len: usize| {
        let chrome = "c".repeat(chrome_len);
        let main = "m".repeat(main_len);
        window(
            "Dia",
            "company.thebrowser.dia",
            vec![
                node(0, "AXWindow", json!({"title": "Guide - Dia"})),
                node(
                    1,
                    "AXWebArea",
                    json!({"title": "Guide", "url": "https://docs.example.test/guide"}),
                ),
                node(2, "AXGroup", json!({"subrole": "AXLandmarkBanner"})),
                node(3, "AXStaticText", json!({"value": chrome})),
                node(2, "AXGroup", json!({"subrole": "AXLandmarkMain"})),
                node(3, "AXStaticText", json!({"value": main})),
            ],
        )
        .text
    };

    // Exact 60% boundary: 60 / (40 + 60) == 0.60 -> prefer AXLandmarkMain.
    let at_60 = make_page(40, 60);
    assert_eq!(
        at_60,
        format!("Guide\nhttps://docs.example.test/guide\n{}", "m".repeat(60))
    );
    assert!(!at_60.contains(&"c".repeat(40)));

    // Strictly below 60%: 59 / (41 + 59) == 0.59 -> fall back to full AXWebArea.
    let below_60 = make_page(41, 59);
    assert!(below_60.contains(&"c".repeat(41)));
    assert!(below_60.contains(&"m".repeat(59)));

    // Multiple AXLandmarkMain nodes: the larger dominant one wins.
    let two_mains = window(
        "Google Chrome",
        "com.google.Chrome",
        vec![
            node(0, "AXWindow", json!({"title": "Article - Google Chrome"})),
            node(
                1,
                "AXWebArea",
                json!({"title": "Article", "url": "https://news.example.test/1"}),
            ),
            node(2, "AXGroup", json!({"subrole": "AXLandmarkNavigation"})),
            node(3, "AXStaticText", json!({"value": "Top nav links"})),
            node(2, "AXGroup", json!({"subrole": "AXLandmarkMain"})),
            node(3, "AXStaticText", json!({"value": "Tiny summary"})),
            node(2, "AXGroup", json!({"subrole": "AXLandmarkMain"})),
            node(
                3,
                "AXStaticText",
                json!({"value": "Full article body carrying more than sixty percent of all visible page text."}),
            ),
        ],
    );
    assert_eq!(
        two_mains.text,
        "Article\nhttps://news.example.test/1\nFull article body carrying more than sixty percent of all visible page text."
    );
}

/// Outside sidebar mode (`!sidebars`), banner, footer, complementary, search, and navigation
/// landmarks are skipped cleanly.
#[test]
fn non_sidebar_modes_skip_non_content_landmarks() {
    let w = tree(
        "T3 Code",
        "com.t3tools.t3code",
        r#"
        {"depth":0,"role":"AXWindow","title":"T3 Code"},
         {"depth":1,"role":"AXWebArea","title":"Lens upgrades - T3 Code"},
          {"depth":2,"role":"AXGroup","subrole":"AXLandmarkBanner"},
           {"depth":3,"role":"AXStaticText","value":"Upgrade banner promo"},
          {"depth":2,"role":"AXGroup","subrole":"AXLandmarkNavigation"},
           {"depth":3,"role":"AXStaticText","value":"Other thread sidebar"},
          {"depth":2,"role":"AXGroup","subrole":"AXLandmarkSearch"},
           {"depth":3,"role":"AXStaticText","value":"Search all threads"},
          {"depth":2,"role":"AXGroup","subrole":"AXLandmarkComplementary"},
           {"depth":3,"role":"AXStaticText","value":"Related inspector aside"},
          {"depth":2,"role":"AXGroup","subrole":"AXLandmarkMain"},
           {"depth":3,"role":"AXHeading"},
            {"depth":4,"role":"AXStaticText","value":"You said:"},
           {"depth":3,"role":"AXStaticText","value":"Tighten landmark filtering."},
           {"depth":3,"role":"AXHeading"},
            {"depth":4,"role":"AXStaticText","value":"Assistant said:"},
           {"depth":3,"role":"AXStaticText","value":"Skipped banner, footer, aside, and search."},
          {"depth":2,"role":"AXGroup","subrole":"AXLandmarkContentInfo"},
           {"depth":3,"role":"AXStaticText","value":"Copyright footer notice"}
        "#,
    );
    assert_eq!(
        w.text,
        "Lens upgrades\n## You said:\nTighten landmark filtering.\n\n\
         ## Assistant said:\nSkipped banner, footer, aside, and search."
    );
    for noise in [
        "Upgrade banner promo",
        "Other thread sidebar",
        "Search all threads",
        "Related inspector aside",
        "Copyright footer notice",
    ] {
        assert!(!w.text.contains(noise), "leaked landmark noise: {noise}");
    }
}

/// Terminal agent detection matches on word/token boundaries and recognizes modern coding agents
/// without false positives on repo or file names like `claude-docs` or `amplitudes`.
#[test]
fn terminal_matches_coding_agents_on_token_boundaries_only() {
    let head_for = |title: &str| {
        window(
            "Kitty",
            "net.kovidgoyal.kitty",
            vec![
                node(0, "AXWindow", json!({"title": title})),
                node(1, "AXTextArea", json!({"value": "ready\n"})),
            ],
        )
        .text
        .lines()
        .next()
        .unwrap()
        .to_owned()
    };

    for (title, expected_head) in [
        ("fatfish — claude — 120×40", "Claude Code — fatfish"),
        ("claude-docs — claude", "Claude Code — claude-docs"),
        ("fatfish — codex — 80×24", "Codex — fatfish"),
        ("fatfish — gemini", "Gemini CLI — fatfish"),
        ("fatfish — aider", "Aider — fatfish"),
        ("fatfish — opencode — 120×40", "OpenCode — fatfish"),
        ("/opt/homebrew/bin/opencode", "OpenCode"),
        ("fatfish — cursor-agent — 120×40", "Cursor Agent — fatfish"),
        ("✳ Cursor Agent", "Cursor Agent"),
        ("fatfish — copilot", "Copilot — fatfish"),
        ("fatfish — goose", "Goose — fatfish"),
        ("fatfish — amp — 100×30", "Amp — fatfish"),
    ] {
        assert_eq!(head_for(title), expected_head, "title={title:?}");
    }

    // False positives must NOT trigger agent prefixing.
    for (title, expected_head) in [
        ("claude-docs — zsh", "claude-docs — zsh"),
        ("amplitudes — zsh", "amplitudes — zsh"),
        ("example — zsh", "example — zsh"),
        ("mongoose — zsh", "mongoose — zsh"),
        ("my_claude — zsh", "my_claude — zsh"),
        ("cursor-agent-docs — zsh", "cursor-agent-docs — zsh"),
        ("vim claude.md", "vim claude.md"),
        ("vim amp.rs", "vim amp.rs"),
    ] {
        assert_eq!(
            head_for(title),
            expected_head,
            "false positive on {title:?}"
        );
    }
}

/// JetBrains IDEs, bundle prefixes, app-name fallbacks, Workspace apps (DB/API/Git/Containers),
/// GPU editors without AXTextArea, 3-pane splits, and whiteboards without layer trees all capture richly.
#[test]
fn expanded_apps_prefixes_fallbacks_and_three_pane_splits() {
    // 1. JetBrains prefix & case-insensitive bundle match -> Editor.
    let jb = tree(
        "IntelliJ IDEA",
        "com.jetbrains.intellij.eap",
        r#"
        {"depth":0,"role":"AXWindow","title":"payments.kt - billing"},
         {"depth":1,"role":"AXOutline"},
          {"depth":2,"role":"AXStaticText","value":"src/main"},
         {"depth":1,"role":"AXTextArea","value":"fun pay() = true\n"}
        "#,
    );
    assert_eq!(
        jb.text,
        "payments.kt — billing\n```kotlin\nfun pay() = true\n```"
    );

    // 2. Editor without AXTextArea (GPU/Java editor or diff tab) falls back to trimmed AX text
    // instead of returning only the window title.
    let gpu_editor = tree(
        "Zed",
        "dev.zed.Zed",
        r#"
        {"depth":0,"role":"AXWindow","title":"main.rs - fatfish"},
         {"depth":1,"role":"AXOutline"},
          {"depth":2,"role":"AXStaticText","value":"Sidebar file tree"},
         {"depth":1,"role":"AXStaticText","value":"fn handle_request() -> Result<()>"}
        "#,
    );
    assert!(gpu_editor.text.contains("main.rs — fatfish"));
    assert!(
        gpu_editor
            .text
            .contains("fn handle_request() -> Result<()>")
    );
    assert!(!gpu_editor.text.contains("Sidebar file tree"));

    // 3. App-name fallback when bundle ID is absent/custom-packaged.
    let by_name = tree(
        "TablePlus",
        "",
        r#"
        {"depth":0,"role":"AXWindow","title":"prod_replica - TablePlus"},
         {"depth":1,"role":"AXOutline"},
          {"depth":2,"role":"AXStaticText","value":"users_table_sidebar"},
         {"depth":1,"role":"AXStaticText","value":"SELECT count(*) FROM orders WHERE status = 'paid'"}
        "#,
    );
    assert!(by_name.text.contains("SELECT count(*) FROM orders"));
    assert!(!by_name.text.contains("users_table_sidebar"));

    // 4. 3-pane split (sidebar + main conversation + small right inspector) keeps the main pane.
    let three_pane = tree(
        "Slack",
        "com.tinyspeck.slackmacgap",
        r##"
        {"depth":0,"role":"AXWindow","title":"#incidents - Slack"},
         {"depth":1,"role":"AXSplitGroup"},
          {"depth":2,"role":"AXOutline"},
           {"depth":3,"role":"AXStaticText","value":"#general"},
          {"depth":2,"role":"AXSplitter"},
          {"depth":2,"role":"AXGroup"},
           {"depth":3,"role":"AXStaticText","value":"Deploy v0.3.3 finished cleanly with zero 500s across all shards."},
          {"depth":2,"role":"AXSplitter"},
          {"depth":2,"role":"AXGroup"},
           {"depth":3,"role":"AXStaticText","value":"Pinned"}
        "##,
    );
    assert!(three_pane.text.contains("Deploy v0.3.3 finished cleanly"));
    assert!(!three_pane.text.contains("#general"));

    // 5. Design/whiteboard app without an AXOutline layers panel falls back to content text.
    let board = tree(
        "Miro",
        "com.electron.realtimeboard",
        r#"
        {"depth":0,"role":"AXWindow","title":"Q3 Architecture - Miro"},
         {"depth":1,"role":"AXStaticText","value":"Event ingestion pipeline -> encrypted SQLite journal"}
        "#,
    );
    assert!(
        board
            .text
            .contains("Event ingestion pipeline -> encrypted SQLite journal")
    );
}

#[test]
fn desktop_names_are_unambiguous_and_new_profiles_read_content() {
    let mut seen = std::collections::HashSet::new();
    for &(kind, names) in &APP_NAME_HINTS {
        for &name in names {
            assert!(seen.insert(name), "ambiguous name: {name}");
            let detected = classify_kind("", &name.to_uppercase());
            assert_eq!(
                std::mem::discriminant(&detected),
                std::mem::discriminant(&kind),
                "{name}"
            );
        }
    }
    for app in [
        "Joplin",
        "Goodnotes",
        "Morgen",
        "DingTalk",
        "Grok",
        "Missive",
        "JupyterLab",
        "Penpot",
    ] {
        let w = tree(
            app,
            "test.unlisted",
            r#"
            {"depth":0,"role":"AXWindow","title":"Sprint planning"},
             {"depth":1,"role":"AXGroup","subrole":"AXLandmarkNavigation"},
              {"depth":2,"role":"AXStaticText","value":"Other projects"},
             {"depth":1,"role":"AXStaticText","value":"Prepare the December launch"}
            "#,
        );
        assert!(
            w.text.contains("Prepare the December launch"),
            "{app}: {}",
            w.text
        );
        assert!(!w.text.contains("Other projects"), "{app}: {}", w.text);
    }
    let code = tree(
        "Code - Insiders",
        "",
        r#"
        {"depth":0,"role":"AXWindow","title":"lib.rs - client"},
         {"depth":1,"role":"AXTextArea","value":"fn refresh() {}"}
    "#,
    );
    assert!(code.text.contains("\x60\x60\x60rust\nfn refresh() {}"));
}

#[test]
fn browser_apps_keep_the_active_url_and_omit_other_conversations_and_navigation() {
    for url in [
        "https://app.slack.com/client/T/C",
        "https://docs.google.com/document/d/fixture",
        "https://example.atlassian.net/browse/ISSUE-14",
        "https://mail.google.com/mail/u/0/",
        "https://www.figma.com/design/fixture",
        "https://GITHUB.COM/team/project",
        "https://claude.ai/chat/example",
    ] {
        let w = window(
            "Safari",
            "com.apple.Safari",
            vec![
                node(0, "AXWindow", json!({"title":"Browser"})),
                node(1, "AXWebArea", json!({"title":"Planning","url":url})),
                node(2, "AXGroup", json!({"subrole":"AXLandmarkNavigation"})),
                node(
                    3,
                    "AXStaticText",
                    json!({"value":"Sidebar with other client names and unrelated projects"}),
                ),
                node(2, "AXGroup", json!({"subrole":"AXLandmarkMain"})),
                node(3, "AXStaticText", json!({"value":"Release on Friday"})),
            ],
        );
        assert_eq!(w.text, format!("Planning\n{url}\nRelease on Friday"));
    }
    for url in [
        "https://app.slack.com.example.test",
        "https://example.test/?q=https://github.com",
        "https://github.com@example.test",
        "https://notatlassian.net/",
        "file:///tmp/claude.ai",
        "https://user@example.atlassian.net/",
    ] {
        assert!(web_app(url).is_none(), "{url}");
    }
}

#[test]
fn browser_chats_keep_latest_turns_and_still_reject_secrets_in_skipped_panels() {
    for host in [
        "chatgpt.com",
        "app.slack.com",
        "web.whatsapp.com",
        "gemini.google.com",
    ] {
        let mut nodes = vec![
            node(0, "AXWindow", json!({"title":"Design review"})),
            node(
                1,
                "AXTextField",
                json!({"description":"Address and search bar", "value":format!("{host}/chat/fixture")}),
            ),
            node(1, "AXWebArea", json!({})),
            node(2, "AXStaticText", json!({"value":"First message"})),
        ];
        nodes.extend((0..1800).map(|i| {
            node(
                2,
                "AXStaticText",
                json!({"value":format!("Older response number {i}")}),
            )
        }));
        nodes.push(node(2, "AXHeading", json!({"title":"You said:"})));
        nodes.push(node(
            2,
            "AXStaticText",
            json!({"value":"Ship the new version"}),
        ));
        let w = window("Safari", "com.apple.Safari", nodes);
        assert!(
            w.text
                .starts_with(&format!("Design review\n{host}/chat/fixture\n"))
        );
        assert!(!w.text.contains("First message"));
        assert!(w.text.ends_with("Ship the new version"));
        assert!(w.text.len() <= MAX_TEXT);
        if host == "chatgpt.com" {
            assert!(w.text.contains("\n\n## You said:\n"));
        }
    }
    let private = json!({"v":1, "app":"Safari", "bundle":"com.apple.Safari", "nodes":[
        {"depth":0,"role":"AXWindow","title":"Design"},
        {"depth":1,"role":"AXWebArea","url":"https://app.slack.com/client"},
        {"depth":2,"role":"AXGroup","subrole":"AXLandmarkNavigation"},
        {"depth":3,"role":"AXStaticText","value":"sk-proj-AbCdEfGhIjKlMnOpQrStUvWx_yz0123456789"},
        {"depth":2,"role":"AXStaticText","value":"Visible conversation"}
    ]});
    assert_eq!(
        Window::parse(private.to_string().as_bytes()).err(),
        Some(Reject::from("secret_detected"))
    );
}
