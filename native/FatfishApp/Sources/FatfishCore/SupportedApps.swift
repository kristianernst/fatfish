import Foundation

/// Canonical identifiers for fatfish's supported capture sources and apps (matching `Feeder`
/// and `src/engine/lens.rs`). Real macOS apps always prefer their live `.app` icon via
/// LaunchServices; `bundledIconName` maps supported brands to their authentic official full-color
/// brand icon asset (never fake drawings), and generic concepts fall back to native SF Symbols.
public enum SupportedAppGlyph: String, CaseIterable, Hashable, Sendable {
    // Capture sources
    case git
    case note
    case window
    case shell

    // AI & coding agents
    case claude
    case codex
    case cursor
    case gemini
    case perplexity
    case t3code
    case conductor
    case aider
    case opencode
    case copilot
    case goose
    case amp

    // Editors & IDEs
    case vscode
    case vscodium
    case zed
    case windsurf
    case antigravity
    case kiro
    case xcode
    case sublime
    case editor

    // Terminals
    case terminal
    case ghostty
    case iterm
    case warp
    case wezterm
    case kitty
    case alacritty

    // Browsers
    case safari
    case chrome
    case arc
    case dia
    case brave
    case firefox
    case edge
    case duckduckgo
    case zen
    case browser

    // Design, docs & issue trackers
    case figma
    case design
    case linear
    case obsidian
    case notion
    case bear
    case document
    case preview

    // Chat, mail & system
    case slack
    case discord
    case messages
    case telegram
    case whatsapp
    case signal
    case element
    case chat
    case mail
    case superhuman
    case thunderbird
    case finder

    /// Bundled official full-color brand icon filename (without `.png`) under `AppIcons/`, or `nil`
    /// when no official open-licensed SVG asset is bundled (uses live macOS `.app` icon when
    /// installed, else an honest native SF Symbol).
    public var bundledIconName: String? {
        switch self {
        case .git, .claude, .codex, .cursor, .gemini, .perplexity, .antigravity, .kiro, .amp,
            .copilot, .windsurf, .opencode, .goose, .chrome, .safari, .firefox, .brave, .arc,
            .duckduckgo, .zen, .ghostty, .iterm, .warp, .wezterm, .kitty, .alacritty, .vscode,
            .vscodium, .xcode, .zed, .sublime, .figma, .linear, .obsidian, .notion, .slack,
            .discord, .telegram, .whatsapp, .signal, .element, .thunderbird:
            rawValue
        case .note, .window, .shell, .t3code, .conductor, .aider, .editor, .terminal, .dia,
            .edge, .browser, .design, .bear, .document, .preview, .messages, .chat, .mail,
            .superhuman, .finder:
            nil
        }
    }

    /// Honest native SF Symbol for generic concepts or uninstalled apps without a bundled official icon.
    public var fallbackSymbol: String {
        switch self {
        case .git: "arrow.triangle.branch"
        case .note: "note.text"
        case .window: "macwindow"
        case .shell, .terminal, .ghostty, .iterm, .warp, .wezterm, .kitty, .alacritty: "terminal"
        case .claude, .codex, .gemini, .perplexity, .antigravity, .kiro, .amp, .copilot, .goose: "sparkles"
        case .cursor, .t3code, .conductor, .aider, .opencode, .vscode, .vscodium, .zed, .windsurf, .sublime, .editor:
            "chevron.left.forwardslash.chevron.right"
        case .xcode: "hammer.fill"
        case .safari: "safari"
        case .chrome, .arc, .dia, .brave, .firefox, .edge, .duckduckgo, .zen, .browser: "globe"
        case .figma, .design: "square.on.square"
        case .linear: "checklist"
        case .obsidian, .notion, .bear, .document: "doc.text"
        case .preview: "doc.richtext"
        case .messages: "message.fill"
        case .telegram: "paperplane.fill"
        case .slack, .discord, .whatsapp, .signal, .element, .chat: "bubble.left.and.bubble.right"
        case .mail, .superhuman, .thunderbird: "envelope"
        case .finder: "folder"
        }
    }
}

/// Canonical catalog mapping every fatfish-supported source, macOS app, and coding agent to
/// its macOS bundle identifiers (for crisp LaunchServices `.app` icon lookup) and its
/// official brand icon entry.
public enum SupportedApps {
    private struct Entry: Sendable {
        let glyph: SupportedAppGlyph
        let bundleIDs: [String]
        let names: [String]
    }

    private static let catalog: [Entry] = [
        // Browsers (`src/engine/lens.rs` Kind::Page)
        Entry(
            glyph: .safari,
            bundleIDs: ["com.apple.Safari", "com.apple.SafariTechnologyPreview"],
            names: ["safari", "safari technology preview"]
        ),
        Entry(
            glyph: .chrome,
            bundleIDs: ["com.google.Chrome", "org.chromium.Chromium"],
            names: ["google chrome", "chrome", "chromium", "google-chrome", "google-chrome-stable", "chromium-browser"]
        ),
        Entry(
            glyph: .arc,
            bundleIDs: ["company.thebrowser.Browser"],
            names: ["arc"]
        ),
        Entry(
            glyph: .dia,
            bundleIDs: ["company.thebrowser.dia"],
            names: ["dia"]
        ),
        Entry(
            glyph: .brave,
            bundleIDs: ["com.brave.Browser"],
            names: ["brave", "brave browser", "brave-browser"]
        ),
        Entry(
            glyph: .firefox,
            bundleIDs: ["org.mozilla.firefox", "org.mozilla.firefoxdeveloperedition", "org.mozilla.nightly"],
            names: ["firefox", "firefox developer edition", "firefox nightly"]
        ),
        Entry(
            glyph: .edge,
            bundleIDs: ["com.microsoft.edgemac"],
            names: ["microsoft edge", "edge", "microsoft-edge"]
        ),
        Entry(
            glyph: .zen,
            bundleIDs: ["app.zen-browser.zen"],
            names: ["zen", "zen browser"]
        ),
        Entry(
            glyph: .duckduckgo,
            bundleIDs: ["com.duckduckgo.macos.browser"],
            names: ["duckduckgo"]
        ),
        Entry(
            glyph: .browser,
            bundleIDs: ["com.kagi.kagimacos"],
            names: ["orion"]
        ),
        Entry(
            glyph: .browser,
            bundleIDs: [],
            names: ["browser"]
        ),

        // Terminals (`src/engine/lens.rs` Kind::Terminal)
        Entry(
            glyph: .ghostty,
            bundleIDs: ["com.mitchellh.ghostty"],
            names: ["ghostty"]
        ),
        Entry(
            glyph: .iterm,
            bundleIDs: ["com.googlecode.iterm2"],
            names: ["iterm", "iterm2"]
        ),
        Entry(
            glyph: .warp,
            bundleIDs: ["dev.warp.Warp-Stable"],
            names: ["warp"]
        ),
        Entry(
            glyph: .alacritty,
            bundleIDs: ["org.alacritty"],
            names: ["alacritty"]
        ),
        Entry(
            glyph: .wezterm,
            bundleIDs: ["com.github.wez.wezterm"],
            names: ["wezterm", "org.wezfurlong.wezterm"]
        ),
        Entry(
            glyph: .kitty,
            bundleIDs: ["net.kovidgoyal.kitty"],
            names: ["kitty"]
        ),
        Entry(
            glyph: .terminal,
            bundleIDs: ["com.apple.Terminal"],
            names: ["terminal", "gnome-terminal", "konsole", "foot", "xterm", "xfce4-terminal", "kgx"]
        ),

        // Editors & IDEs (`src/engine/lens.rs` Kind::Editor)
        Entry(
            glyph: .vscode,
            bundleIDs: ["com.microsoft.VSCode", "com.microsoft.VSCodeInsiders"],
            names: [
                "visual studio code", "visual studio code - insiders", "vs code", "vscode",
                "code", "code - insiders", "code-oss",
            ]
        ),
        Entry(
            glyph: .vscodium,
            bundleIDs: ["com.vscodium", "com.vscodium.codium"],
            names: ["vscodium", "codium"]
        ),
        Entry(
            glyph: .cursor,
            bundleIDs: ["com.todesktop.230313mzl4w4u92"],
            names: ["cursor", "cursor agent", "cursor-agent"]
        ),
        Entry(
            glyph: .windsurf,
            bundleIDs: ["com.exafunction.windsurf"],
            names: ["windsurf"]
        ),
        Entry(
            glyph: .antigravity,
            bundleIDs: ["com.google.antigravity"],
            names: ["antigravity"]
        ),
        Entry(
            glyph: .kiro,
            bundleIDs: ["dev.kiro.desktop"],
            names: ["kiro"]
        ),
        Entry(
            glyph: .xcode,
            bundleIDs: ["com.apple.dt.Xcode"],
            names: ["xcode"]
        ),
        Entry(
            glyph: .zed,
            bundleIDs: ["dev.zed.Zed", "dev.zed.Zed-Preview", "dev.zed.Zed-Nightly"],
            names: ["zed", "zed preview", "zed nightly"]
        ),
        Entry(
            glyph: .sublime,
            bundleIDs: ["com.sublimetext.4"],
            names: ["sublime text", "sublime_text", "sublime"]
        ),
        Entry(
            glyph: .editor,
            bundleIDs: [],
            names: ["editor"]
        ),

        // Coding Agents & AI (`src/engine/lens.rs` Kind::Agent & AGENTS)
        Entry(
            glyph: .claude,
            bundleIDs: ["com.anthropic.claudefordesktop"],
            names: ["claude", "claude code", "claude desktop"]
        ),
        Entry(
            glyph: .codex,
            bundleIDs: ["com.openai.codex", "com.openai.chat"],
            names: ["codex", "chatgpt"]
        ),
        Entry(
            glyph: .perplexity,
            bundleIDs: ["ai.perplexity.mac"],
            names: ["perplexity"]
        ),
        Entry(
            glyph: .t3code,
            bundleIDs: ["com.t3tools.t3code"],
            names: ["t3 code", "t3code", "t3 code (alpha)", "t3 code (beta)"]
        ),
        Entry(
            glyph: .conductor,
            bundleIDs: ["com.conductor.app"],
            names: ["conductor"]
        ),
        Entry(
            glyph: .gemini,
            bundleIDs: ["com.google.GeminiMacOS"],
            names: ["gemini", "gemini cli"]
        ),
        Entry(
            glyph: .aider,
            bundleIDs: [],
            names: ["aider"]
        ),
        Entry(
            glyph: .opencode,
            bundleIDs: [],
            names: ["opencode"]
        ),
        Entry(
            glyph: .copilot,
            bundleIDs: [],
            names: ["copilot", "github copilot"]
        ),
        Entry(
            glyph: .goose,
            bundleIDs: [],
            names: ["goose"]
        ),
        Entry(
            glyph: .amp,
            bundleIDs: [],
            names: ["amp"]
        ),

        // Docs, Notes & Issue Trackers (`src/engine/lens.rs` Kind::Document)
        Entry(
            glyph: .note,
            bundleIDs: ["com.apple.Notes"],
            names: ["notes", "apple notes"]
        ),
        Entry(
            glyph: .bear,
            bundleIDs: ["net.shinyfrog.bear"],
            names: ["bear"]
        ),
        Entry(
            glyph: .obsidian,
            bundleIDs: ["md.obsidian"],
            names: ["obsidian"]
        ),
        Entry(
            glyph: .notion,
            bundleIDs: ["notion.id"],
            names: ["notion", "notion-app"]
        ),
        Entry(
            glyph: .linear,
            bundleIDs: ["com.linear"],
            names: ["linear"]
        ),
        Entry(
            glyph: .document,
            bundleIDs: ["com.apple.iWork.Pages"],
            names: ["pages"]
        ),
        Entry(
            glyph: .document,
            bundleIDs: ["com.microsoft.Word"],
            names: ["word", "microsoft word", "libreoffice-writer"]
        ),
        Entry(
            glyph: .document,
            bundleIDs: ["com.apple.TextEdit"],
            names: ["textedit", "gnome-text-editor", "gedit", "kate"]
        ),
        Entry(
            glyph: .preview,
            bundleIDs: ["com.apple.Preview"],
            names: ["preview", "evince", "okular"]
        ),

        // Chat (`src/engine/lens.rs` Kind::Chat)
        Entry(
            glyph: .slack,
            bundleIDs: ["com.tinyspeck.slackmacgap"],
            names: ["slack"]
        ),
        Entry(
            glyph: .discord,
            bundleIDs: ["com.hnc.Discord"],
            names: ["discord"]
        ),
        Entry(
            glyph: .chat,
            bundleIDs: ["com.microsoft.teams2"],
            names: ["teams", "microsoft teams"]
        ),
        Entry(
            glyph: .messages,
            bundleIDs: ["com.apple.MobileSMS"],
            names: ["messages"]
        ),
        Entry(
            glyph: .whatsapp,
            bundleIDs: ["net.whatsapp.WhatsApp"],
            names: ["whatsapp"]
        ),
        Entry(
            glyph: .telegram,
            bundleIDs: ["ru.keepcoder.Telegram"],
            names: ["telegram", "telegramdesktop"]
        ),
        Entry(
            glyph: .signal,
            bundleIDs: ["org.whispersystems.signal-desktop"],
            names: ["signal"]
        ),
        Entry(
            glyph: .element,
            bundleIDs: ["im.riot.app"],
            names: ["element"]
        ),

        // Mail (`src/engine/lens.rs` Kind::Mail)
        Entry(
            glyph: .mail,
            bundleIDs: ["com.apple.mail"],
            names: ["mail", "apple mail"]
        ),
        Entry(
            glyph: .mail,
            bundleIDs: ["com.microsoft.Outlook"],
            names: ["outlook", "microsoft outlook"]
        ),
        Entry(
            glyph: .superhuman,
            bundleIDs: ["com.superhuman.electron"],
            names: ["superhuman"]
        ),
        Entry(
            glyph: .mail,
            bundleIDs: ["com.mimestream.Mimestream"],
            names: ["mimestream"]
        ),
        Entry(
            glyph: .thunderbird,
            bundleIDs: ["org.mozilla.thunderbird"],
            names: ["thunderbird"]
        ),
        Entry(
            glyph: .mail,
            bundleIDs: [],
            names: ["evolution"]
        ),

        // System & Design (`src/engine/lens.rs` Kind::Finder & Kind::Design)
        Entry(
            glyph: .finder,
            bundleIDs: ["com.apple.finder"],
            names: ["finder"]
        ),
        Entry(
            glyph: .figma,
            bundleIDs: ["com.figma.Desktop"],
            names: ["figma"]
        ),
        Entry(
            glyph: .design,
            bundleIDs: [],
            names: ["design"]
        ),

        // Feeders as standalone labels
        Entry(
            glyph: .git,
            bundleIDs: [],
            names: ["git"]
        ),
        Entry(
            glyph: .shell,
            bundleIDs: [],
            names: ["shell"]
        ),
        Entry(
            glyph: .window,
            bundleIDs: [],
            names: ["windows"]
        ),
    ]

    private static let byBundleID: [String: Entry] = {
        var map: [String: Entry] = [:]
        for entry in catalog {
            for bundleID in entry.bundleIDs {
                map[bundleID.lowercased()] = entry
            }
        }
        return map
    }()

    private static let byName: [String: Entry] = {
        var map: [String: Entry] = [:]
        for entry in catalog {
            for name in entry.names {
                map[name] = entry
            }
        }
        return map
    }()

    /// The canonical icon identity for any fatfish capture feeder.
    public static func glyph(for feeder: Feeder) -> SupportedAppGlyph {
        switch feeder {
        case .git: .git
        case .note: .note
        case .window: .window
        case .shell: .shell
        case .transcript: .claude
        case .codex: .codex
        case .cursor: .cursor
        }
    }

    /// Resolves a supported app's icon identity from its macOS bundle ID (preferred) or app name.
    /// Returns `nil` for unknown apps so callers fall back to an initial monogram.
    public static func glyph(forAppName name: String, bundleID: String? = nil) -> SupportedAppGlyph? {
        if let bundleID = bundleID?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
            !bundleID.isEmpty,
            let entry = byBundleID[bundleID]
        {
            return entry.glyph
        }
        let key = normalize(name)
        guard !key.isEmpty else { return nil }
        return byName[key]?.glyph ?? byBundleID[key]?.glyph
    }

    /// Candidate macOS bundle identifiers for `appName`, ordered from most common to variants.
    /// Used by `SecureImageLoader` and `MediaCache` to resolve real installed `.app` icons even
    /// when the bundle lives outside `/Applications` or uses a different filename (e.g., `Code` ->
    /// `Visual Studio Code.app`, `iTerm2` -> `iTerm.app`, `Finder` -> `CoreServices/Finder.app`).
    public static func bundleIDs(forAppName name: String) -> [String] {
        let key = normalize(name)
        guard !key.isEmpty else { return [] }
        return byName[key]?.bundleIDs ?? byBundleID[key]?.bundleIDs ?? []
    }

    private static func normalize(_ name: String) -> String {
        var trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if trimmed.hasSuffix(".app") {
            trimmed = String(trimmed.dropLast(4))
        }
        return trimmed
    }
}

/// Decides when an item's body text in the reading column is long or raw enough to start collapsed
/// behind a semi-visible fade until the person clicks to expand it.
public enum BodyCollapsePolicy {
    /// Bodies up to this many estimated visual lines stay fully visible with zero extra UI.
    public static let maxInlineLines = 4
    /// Long single-paragraph bodies past this character count collapse even without explicit newlines.
    public static let maxInlineCharacters = 280
    /// Conservative wrap estimate for the reading column's 13 pt body text.
    public static let defaultWrapColumns = 72
    /// Canonical OCR heading emitted by `fatfish capture --image` and `ingest --image`.
    public static let visibleScreenTextHeading = "## Visible screen text"

    /// Estimates how many visual lines `text` occupies at a typical reading-column width.
    public static func estimatedLineCount(of text: String, wrapColumns: Int = defaultWrapColumns) -> Int {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return 0 }
        let cols = max(wrapColumns, 20)
        var total = 0
        for rawLine in trimmed.split(separator: "\n", omittingEmptySubsequences: false) {
            let len = rawLine.count
            total += max(1, (len + cols - 1) / cols)
        }
        return total
    }

    /// True when `text` should render in the compact semi-visible collapsed state by default.
    public static func shouldCollapse(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        if trimmed.count > maxInlineCharacters {
            return true
        }
        let lines = estimatedLineCount(of: trimmed)
        if lines > maxInlineLines {
            return true
        }
        if trimmed.contains(visibleScreenTextHeading) && lines > 3 {
            return true
        }
        return false
    }

    /// Plain-language label for the inline disclosure button when collapsed.
    public static func showFullLabel(for text: String) -> String {
        let lines = estimatedLineCount(of: text)
        return lines >= 6 ? "Show full text · \(lines) lines" : "Show full text"
    }
}
