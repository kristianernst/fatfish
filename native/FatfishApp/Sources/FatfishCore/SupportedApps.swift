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
    case cline
    case continueDev
    case pi
    case droid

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

    // Design, docs, workspaces & dev tools
    case figma
    case design
    case linear
    case obsidian
    case notion
    case bear
    case document
    case preview
    case spreadsheet
    case presentation
    case calendar
    case devtools
    case database
    case api
    case container

    // Chat, meetings, mail & system
    case slack
    case discord
    case messages
    case telegram
    case whatsapp
    case signal
    case element
    case chat
    case meetings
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
        case .note, .window, .shell, .t3code, .conductor, .aider, .cline, .continueDev, .pi, .droid,
            .editor, .terminal, .dia, .edge, .browser, .design, .bear, .document, .preview,
            .spreadsheet, .presentation, .calendar, .devtools, .database, .api, .container,
            .messages, .chat, .meetings, .mail, .superhuman, .finder:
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
        case .claude, .codex, .gemini, .perplexity, .antigravity, .kiro, .amp, .copilot, .goose,
            .cline, .continueDev, .pi, .droid:
            "sparkles"
        case .cursor, .t3code, .conductor, .aider, .opencode, .vscode, .vscodium, .zed, .windsurf, .sublime, .editor:
            "chevron.left.forwardslash.chevron.right"
        case .xcode: "hammer.fill"
        case .safari: "safari"
        case .chrome, .arc, .dia, .brave, .firefox, .edge, .duckduckgo, .zen, .browser: "globe"
        case .figma, .design: "square.on.square"
        case .linear: "checklist"
        case .obsidian, .notion, .bear, .document: "doc.text"
        case .preview: "doc.richtext"
        case .spreadsheet: "tablecells"
        case .presentation: "rectangle.on.rectangle"
        case .calendar: "calendar"
        case .devtools: "wrench.and.screwdriver"
        case .database: "cylinder.split.1x2"
        case .api: "network"
        case .container: "shippingbox"
        case .messages: "message.fill"
        case .telegram: "paperplane.fill"
        case .meetings: "video"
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
            bundleIDs: [
                "com.google.Chrome", "com.google.Chrome.beta", "com.google.Chrome.dev",
                "com.google.Chrome.canary", "org.chromium.Chromium",
            ],
            names: [
                "google chrome", "google chrome beta", "google chrome dev", "google chrome canary",
                "chrome", "chromium", "google-chrome", "google-chrome-stable", "chromium-browser",
            ]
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
        Entry(glyph: .browser, bundleIDs: ["com.kagi.kagimacos"], names: ["orion"]),
        Entry(glyph: .browser, bundleIDs: ["com.vivaldi.Vivaldi"], names: ["vivaldi"]),
        Entry(glyph: .browser, bundleIDs: ["com.operasoftware.Opera"], names: ["opera"]),
        Entry(glyph: .browser, bundleIDs: ["com.operasoftware.OperaGX"], names: ["opera gx"]),
        Entry(glyph: .browser, bundleIDs: ["com.operasoftware.OperaAir"], names: ["opera air"]),
        Entry(glyph: .browser, bundleIDs: ["ai.perplexity.comet"], names: ["comet"]),
        Entry(glyph: .browser, bundleIDs: ["io.gitlab.librewolf-community"], names: ["librewolf"]),
        Entry(glyph: .browser, bundleIDs: ["net.mullvad.mullvadbrowser"], names: ["mullvad browser"]),
        Entry(glyph: .browser, bundleIDs: ["net.waterfox.waterfox"], names: ["waterfox"]),
        Entry(glyph: .browser, bundleIDs: ["org.mozilla.floorp"], names: ["floorp"]),
        Entry(glyph: .browser, bundleIDs: ["com.sigmaos.sigmaos.macos"], names: ["sigmaos"]),
        Entry(glyph: .browser, bundleIDs: ["io.wavebox.wavebox"], names: ["wavebox"]),
        Entry(glyph: .browser, bundleIDs: ["com.pushplaylabs.sidekick"], names: ["sidekick"]),
        Entry(glyph: .browser, bundleIDs: ["net.imput.helium"], names: ["helium"]),
        Entry(glyph: .browser, bundleIDs: ["com.electron.min"], names: ["min"]),
        Entry(glyph: .browser, bundleIDs: [], names: ["epiphany", "falkon", "qutebrowser", "browser"]),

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
            names: ["terminal", "gnome-terminal", "konsole", "foot", "xterm", "xfce4-terminal", "kgx", "ptyxis", "tilix", "terminator"]
        ),
        Entry(glyph: .terminal, bundleIDs: ["co.zeit.hyper"], names: ["hyper"]),
        Entry(glyph: .terminal, bundleIDs: ["org.tabby"], names: ["tabby"]),
        Entry(glyph: .terminal, bundleIDs: ["com.raphaelamorim.rio"], names: ["rio"]),
        Entry(glyph: .terminal, bundleIDs: ["dev.commandline.waveterm"], names: ["wave", "waveterm"]),
        Entry(glyph: .terminal, bundleIDs: ["org.contourterminal.Contour"], names: ["contour"]),
        Entry(glyph: .terminal, bundleIDs: ["com.termius-dmg.mac"], names: ["termius"]),
        Entry(glyph: .terminal, bundleIDs: ["io.codinn.CoreShell"], names: ["core shell"]),
        Entry(glyph: .terminal, bundleIDs: ["com.panic.Prompt3"], names: ["prompt"]),
        Entry(glyph: .terminal, bundleIDs: ["com.lemonmojo.RoyalTSX.App"], names: ["royal tsx"]),
        Entry(glyph: .terminal, bundleIDs: ["com.vandyke.SecureCRT"], names: ["securecrt"]),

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
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.intellij", "com.jetbrains.intellij.ce"], names: ["intellij idea"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.WebStorm"], names: ["webstorm"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.pycharm", "com.jetbrains.pycharm.ce"], names: ["pycharm"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.rustrover"], names: ["rustrover"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.goland"], names: ["goland"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.CLion"], names: ["clion"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.PhpStorm"], names: ["phpstorm"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.rider"], names: ["rider"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.rubymine"], names: ["rubymine"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.datagrip"], names: ["datagrip"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.fleet"], names: ["fleet"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.AppCode"], names: ["appcode"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.Aqua"], names: ["aqua"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.Writerside"], names: ["writerside"]),
        Entry(glyph: .editor, bundleIDs: ["com.jetbrains.dataspell"], names: ["dataspell"]),
        Entry(glyph: .editor, bundleIDs: ["com.google.android.studio"], names: ["android studio"]),
        Entry(glyph: .editor, bundleIDs: ["com.panic.Nova"], names: ["nova"]),
        Entry(glyph: .editor, bundleIDs: ["com.barebones.bbedit"], names: ["bbedit"]),
        Entry(glyph: .editor, bundleIDs: ["com.coteditor.CotEditor"], names: ["coteditor"]),
        Entry(glyph: .editor, bundleIDs: ["austincondiff.CodeEdit"], names: ["codeedit"]),
        Entry(glyph: .editor, bundleIDs: ["com.neovide.neovide"], names: ["neovide"]),
        Entry(glyph: .editor, bundleIDs: ["org.vim.MacVim"], names: ["macvim"]),
        Entry(glyph: .editor, bundleIDs: ["com.qvacua.VimR"], names: ["vimr"]),
        Entry(glyph: .editor, bundleIDs: ["org.gnu.Emacs"], names: ["emacs"]),
        Entry(glyph: .editor, bundleIDs: ["dev.lapce.Lapce"], names: ["lapce"]),
        Entry(glyph: .editor, bundleIDs: ["com.trae.app"], names: ["trae"]),
        Entry(glyph: .editor, bundleIDs: ["com.pearai.app"], names: ["pearai"]),
        Entry(glyph: .editor, bundleIDs: ["com.voideditor.code"], names: ["void"]),
        Entry(glyph: .editor, bundleIDs: ["co.posit.positron"], names: ["positron"]),
        Entry(glyph: .editor, bundleIDs: ["com.rstudio.desktop"], names: ["rstudio"]),
        Entry(glyph: .editor, bundleIDs: ["org.spyder-ide.Spyder"], names: ["spyder"]),
        Entry(glyph: .editor, bundleIDs: ["org.eclipse.platform.ide"], names: ["eclipse"]),
        Entry(glyph: .editor, bundleIDs: ["cc.arduino.IDE2"], names: ["arduino ide"]),
        Entry(glyph: .editor, bundleIDs: ["com.macromates.TextMate"], names: ["textmate"]),
        Entry(glyph: .editor, bundleIDs: ["dev.pulsar-edit.pulsar"], names: ["pulsar"]),
        Entry(glyph: .editor, bundleIDs: ["org.jupyter.jupyterlab-desktop"], names: ["jupyterlab"]),
        Entry(glyph: .editor, bundleIDs: ["org.qt-project.qtcreator"], names: ["qt creator"]),
        Entry(glyph: .editor, bundleIDs: ["org.godotengine.godot"], names: ["godot"]),
        Entry(glyph: .editor, bundleIDs: ["com.unity3d.UnityEditor5.x"], names: ["unity"]),
        Entry(glyph: .editor, bundleIDs: [], names: ["editor"]),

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
        Entry(
            glyph: .cline,
            bundleIDs: [],
            names: ["cline", "roo", "roo code", "kilo", "kilo code"]
        ),
        Entry(
            glyph: .continueDev,
            bundleIDs: [],
            names: ["continue", "continue.dev"]
        ),
        Entry(
            glyph: .pi,
            bundleIDs: [],
            names: ["pi", "pi-coding-agent"]
        ),
        Entry(glyph: .droid, bundleIDs: [], names: ["droid", "factory droid", "crush", "mistral vibe", "augment", "devin", "openhands"]),
        Entry(glyph: .droid, bundleIDs: ["com.quora.poe.electron"], names: ["poe"]),
        Entry(glyph: .droid, bundleIDs: ["ai.elementlabs.lmstudio"], names: ["lm studio"]),
        Entry(glyph: .droid, bundleIDs: ["com.electron.ollama"], names: ["ollama"]),
        Entry(glyph: .droid, bundleIDs: ["jan.ai.app"], names: ["jan"]),
        Entry(glyph: .droid, bundleIDs: ["app.msty.desktop"], names: ["msty"]),
        Entry(glyph: .droid, bundleIDs: ["com.anythingllm"], names: ["anythingllm"]),
        Entry(glyph: .droid, bundleIDs: ["co.podzim.BoltGPT"], names: ["boltai"]),
        Entry(glyph: .droid, bundleIDs: ["com.typingmind.desktop"], names: ["typingmind"]),
        Entry(glyph: .droid, bundleIDs: ["com.mindmac.app"], names: ["mindmac"]),
        Entry(glyph: .droid, bundleIDs: ["com.cherry-ai.CherryStudio"], names: ["cherry studio"]),
        Entry(glyph: .droid, bundleIDs: ["xyz.chatboxapp.app"], names: ["chatbox"]),
        Entry(glyph: .droid, bundleIDs: ["com.sidekicks.app"], names: ["sidekicks"]),
        Entry(glyph: .droid, bundleIDs: ["com.superset.desktop"], names: ["superset"]),
        Entry(glyph: .droid, bundleIDs: ["com.openai.atlas"], names: ["atlas"]),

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
        Entry(glyph: .document, bundleIDs: ["com.apple.TextEdit"], names: ["textedit", "gnome-text-editor", "gedit", "kate"]),
        Entry(glyph: .document, bundleIDs: ["com.lukilabs.lukiapp"], names: ["craft"]),
        Entry(glyph: .document, bundleIDs: ["com.electron.logseq"], names: ["logseq"]),
        Entry(glyph: .document, bundleIDs: ["com.roamresearch.desktop-app"], names: ["roam research"]),
        Entry(glyph: .document, bundleIDs: ["app.reflect.ReflectDesktop"], names: ["reflect"]),
        Entry(glyph: .document, bundleIDs: ["inc.tana.desktop"], names: ["tana"]),
        Entry(glyph: .document, bundleIDs: ["io.capacities.app"], names: ["capacities"]),
        Entry(glyph: .document, bundleIDs: ["com.anytype.anytype"], names: ["anytype"]),
        Entry(glyph: .document, bundleIDs: ["project.meta.heptabase"], names: ["heptabase"]),
        Entry(glyph: .document, bundleIDs: ["com.ulyssesapp.mac"], names: ["ulysses"]),
        Entry(glyph: .document, bundleIDs: ["pro.writer.mac"], names: ["ia writer"]),
        Entry(glyph: .document, bundleIDs: ["com.metaclassy.byword"], names: ["byword"]),
        Entry(glyph: .document, bundleIDs: ["abnerworks.Typora"], names: ["typora"]),
        Entry(glyph: .document, bundleIDs: ["com.brettterpstra.marked2"], names: ["marked 2"]),
        Entry(glyph: .document, bundleIDs: ["com.momenta.agenda.macos"], names: ["agenda"]),
        Entry(glyph: .document, bundleIDs: ["com.agiletortoise.Drafts-OSX"], names: ["drafts"]),
        Entry(glyph: .document, bundleIDs: ["com.culturedcode.ThingsMac"], names: ["things"]),
        Entry(glyph: .document, bundleIDs: ["com.todoist.mac.Todoist"], names: ["todoist"]),
        Entry(glyph: .document, bundleIDs: ["com.omnigroup.OmniFocus4", "com.omnigroup.OmniFocus3"], names: ["omnifocus"]),
        Entry(glyph: .document, bundleIDs: ["com.omnigroup.OmniOutliner5"], names: ["omnioutliner"]),
        Entry(glyph: .document, bundleIDs: ["com.TickTick.task.mac"], names: ["ticktick"]),
        Entry(glyph: .document, bundleIDs: ["com.apple.freeform"], names: ["freeform"]),
        Entry(glyph: .document, bundleIDs: ["com.apple.iBooksX"], names: ["books"]),
        Entry(glyph: .document, bundleIDs: ["com.apple.journal"], names: ["journal"]),
        Entry(glyph: .document, bundleIDs: ["com.microsoft.onenote.mac"], names: ["onenote", "microsoft onenote"]),
        Entry(glyph: .document, bundleIDs: ["org.zotero.zotero"], names: ["zotero"]),
        Entry(glyph: .document, bundleIDs: ["io.readwise.reader"], names: ["readwise reader"]),
        Entry(glyph: .document, bundleIDs: ["com.reederapp.5.macOS"], names: ["reeder"]),
        Entry(glyph: .document, bundleIDs: ["com.ranchero.NetNewsWire-Evergreen"], names: ["netnewswire"]),
        Entry(glyph: .document, bundleIDs: ["com.evernote.Evernote"], names: ["evernote"]),
        Entry(glyph: .document, bundleIDs: ["net.cozic.joplin-desktop"], names: ["joplin"]),
        Entry(glyph: .document, bundleIDs: ["org.standardnotes.standardnotes"], names: ["standard notes"]),
        Entry(glyph: .document, bundleIDs: ["com.automattic.SimplenoteMac"], names: ["simplenote"]),
        Entry(glyph: .document, bundleIDs: ["com.bloombuilt.dayone-mac"], names: ["day one"]),
        Entry(glyph: .document, bundleIDs: ["com.devon-technologies.think3"], names: ["devonthink"]),
        Entry(glyph: .document, bundleIDs: ["com.literatureandlatte.scrivener3"], names: ["scrivener"]),
        Entry(glyph: .document, bundleIDs: ["com.ideasoncanvas.mindnode.macos"], names: ["mindnode"]),
        Entry(glyph: .document, bundleIDs: ["net.xmind.vana.app"], names: ["xmind"]),
        Entry(glyph: .document, bundleIDs: ["com.goodnotesapp.x"], names: ["goodnotes"]),
        Entry(glyph: .document, bundleIDs: ["com.gingerlabs.NotabilityMac"], names: ["notability"]),
        Entry(glyph: .document, bundleIDs: ["com.granola.app"], names: ["granola"]),
        Entry(glyph: .document, bundleIDs: ["com.goodsnooze.macwhisper"], names: ["macwhisper"]),
        Entry(glyph: .document, bundleIDs: ["com.raycast.macos"], names: ["raycast"]),
        Entry(glyph: .preview, bundleIDs: ["com.apple.Preview"], names: ["preview", "evince", "okular", "zathura"]),
        Entry(glyph: .preview, bundleIDs: ["net.sourceforge.skim-app.skim"], names: ["skim"]),
        Entry(glyph: .preview, bundleIDs: ["com.readdle.PDFExpert-Mac"], names: ["pdf expert"]),
        Entry(glyph: .preview, bundleIDs: ["com.adobe.Acrobat.Pro", "com.adobe.Reader"], names: ["adobe acrobat", "adobe acrobat reader"]),
        Entry(glyph: .spreadsheet, bundleIDs: ["com.apple.iWork.Numbers"], names: ["numbers"]),
        Entry(glyph: .spreadsheet, bundleIDs: ["com.microsoft.Excel"], names: ["excel", "microsoft excel", "libreoffice-calc"]),
        Entry(glyph: .spreadsheet, bundleIDs: ["com.airtable.airtable"], names: ["airtable"]),
        Entry(glyph: .presentation, bundleIDs: ["com.apple.iWork.Keynote"], names: ["keynote"]),
        Entry(glyph: .presentation, bundleIDs: ["com.microsoft.Powerpoint"], names: ["powerpoint", "microsoft powerpoint", "libreoffice-impress"]),
        Entry(glyph: .calendar, bundleIDs: ["com.apple.iCal"], names: ["calendar"]),
        Entry(glyph: .calendar, bundleIDs: ["com.apple.reminders"], names: ["reminders"]),
        Entry(glyph: .calendar, bundleIDs: ["com.cron.electron"], names: ["notion calendar", "cron"]),
        Entry(glyph: .calendar, bundleIDs: ["com.flexibits.fantastical2.mac"], names: ["fantastical"]),
        Entry(glyph: .calendar, bundleIDs: ["com.busymac.busycal3"], names: ["busycal"]),
        Entry(glyph: .database, bundleIDs: ["com.tinyapp.TablePlus"], names: ["tableplus"]),
        Entry(glyph: .database, bundleIDs: ["at.eggerapps.Postico2", "at.eggerapps.Postico"], names: ["postico"]),
        Entry(glyph: .database, bundleIDs: ["org.pgadmin.pgadmin4"], names: ["pgadmin"]),
        Entry(glyph: .database, bundleIDs: ["org.jkiss.dbeaver.core.product"], names: ["dbeaver"]),
        Entry(glyph: .database, bundleIDs: ["com.sequel-ace.sequel-ace"], names: ["sequel ace"]),
        Entry(glyph: .database, bundleIDs: ["com.mongodb.compass"], names: ["mongodb compass"]),
        Entry(glyph: .database, bundleIDs: ["com.redis.RedisInsight-V2"], names: ["redis insight"]),
        Entry(glyph: .database, bundleIDs: ["io.beekeeperstudio.desktop"], names: ["beekeeper studio"]),
        Entry(glyph: .database, bundleIDs: ["com.araeliumgroup.querious"], names: ["querious"]),
        Entry(glyph: .database, bundleIDs: ["com.prect.NavicatPremium17"], names: ["navicat"]),
        Entry(glyph: .database, bundleIDs: ["net.sourceforge.sqlitebrowser"], names: ["db browser for sqlite"]),
        Entry(glyph: .api, bundleIDs: ["com.postmanlabs.mac"], names: ["postman"]),
        Entry(glyph: .api, bundleIDs: ["com.insomnia.app"], names: ["insomnia"]),
        Entry(glyph: .api, bundleIDs: ["com.usebruno.app"], names: ["bruno"]),
        Entry(glyph: .api, bundleIDs: ["io.hoppscotch.desktop"], names: ["hoppscotch"]),
        Entry(glyph: .api, bundleIDs: ["com.luckymarmot.Paw"], names: ["rapidapi", "paw"]),
        Entry(glyph: .api, bundleIDs: ["com.proxyman.NSProxy"], names: ["proxyman"]),
        Entry(glyph: .api, bundleIDs: ["com.xk72.Charles"], names: ["charles"]),
        Entry(glyph: .api, bundleIDs: ["org.wireshark.Wireshark"], names: ["wireshark"]),
        Entry(glyph: .api, bundleIDs: ["io.httpie.desktop"], names: ["httpie"]),
        Entry(glyph: .api, bundleIDs: ["app.yaak.desktop"], names: ["yaak"]),
        Entry(glyph: .api, bundleIDs: ["app.kreya.desktop"], names: ["kreya"]),
        Entry(glyph: .container, bundleIDs: ["com.docker.docker"], names: ["docker", "docker desktop"]),
        Entry(glyph: .container, bundleIDs: ["dev.kdrag0n.MacVirt"], names: ["orbstack"]),
        Entry(glyph: .container, bundleIDs: ["io.rancherdesktop.app"], names: ["rancher desktop"]),
        Entry(glyph: .container, bundleIDs: ["io.podman_desktop.PodmanDesktop"], names: ["podman desktop"]),
        Entry(glyph: .container, bundleIDs: ["com.electron.kontena-lens"], names: ["lens"]),
        Entry(glyph: .container, bundleIDs: ["io.kinvolk.headlamp"], names: ["headlamp"]),
        Entry(glyph: .container, bundleIDs: ["com.aptakube.Aptakube"], names: ["aptakube"]),
        Entry(glyph: .devtools, bundleIDs: ["com.github.GitHubClient"], names: ["github desktop"]),
        Entry(glyph: .devtools, bundleIDs: ["com.DanPristupov.Fork"], names: ["fork"]),
        Entry(glyph: .devtools, bundleIDs: ["com.fournova.Tower3"], names: ["tower"]),
        Entry(glyph: .devtools, bundleIDs: ["com.axosoft.gitkraken"], names: ["gitkraken"]),
        Entry(glyph: .devtools, bundleIDs: ["com.torusknot.SourceTreeNotMAS"], names: ["sourcetree"]),
        Entry(glyph: .devtools, bundleIDs: ["com.sublimemerge"], names: ["sublime merge"]),
        Entry(glyph: .devtools, bundleIDs: ["com.gitbutler.app"], names: ["gitbutler"]),
        Entry(glyph: .devtools, bundleIDs: ["com.syntevo.smartgit"], names: ["smartgit"]),
        Entry(glyph: .devtools, bundleIDs: ["co.gitup.mac"], names: ["gitup"]),
        Entry(glyph: .devtools, bundleIDs: ["com.apple.Console"], names: ["console"]),
        Entry(glyph: .devtools, bundleIDs: ["com.apple.ActivityMonitor"], names: ["activity monitor"]),
        Entry(glyph: .devtools, bundleIDs: ["com.apple.iphonesimulator"], names: ["simulator"]),
        Entry(glyph: .devtools, bundleIDs: ["com.atlassian.jira"], names: ["jira"]),
        Entry(glyph: .devtools, bundleIDs: ["com.electron.asana"], names: ["asana"]),
        Entry(glyph: .devtools, bundleIDs: ["com.trello.desktop"], names: ["trello"]),
        Entry(glyph: .devtools, bundleIDs: ["com.clickup.desktop-app"], names: ["clickup"]),
        Entry(glyph: .devtools, bundleIDs: ["com.monday.desktop"], names: ["monday"]),
        Entry(glyph: .devtools, bundleIDs: ["com.basecamp.bc3-mac"], names: ["basecamp"]),
        Entry(glyph: .devtools, bundleIDs: ["app.height.desktop"], names: ["height"]),
        Entry(glyph: .devtools, bundleIDs: ["so.plane.desktop"], names: ["plane"]),
        Entry(glyph: .devtools, bundleIDs: ["io.coda.desktop"], names: ["coda"]),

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
        Entry(glyph: .chat, bundleIDs: ["com.microsoft.teams2", "com.microsoft.teams"], names: ["teams", "microsoft teams"]),
        Entry(glyph: .chat, bundleIDs: ["im.beeper.mac"], names: ["beeper"]),
        Entry(glyph: .chat, bundleIDs: ["com.kishanbagaria.jack"], names: ["texts"]),
        Entry(glyph: .chat, bundleIDs: ["com.electron.lark"], names: ["lark", "feishu"]),
        Entry(glyph: .chat, bundleIDs: ["com.tencent.xinWeChat"], names: ["wechat"]),
        Entry(glyph: .chat, bundleIDs: ["jp.naver.line.mac"], names: ["line"]),
        Entry(glyph: .chat, bundleIDs: ["com.viber.osx"], names: ["viber"]),
        Entry(glyph: .chat, bundleIDs: ["org.zulip.zulip-electron"], names: ["zulip"]),
        Entry(glyph: .chat, bundleIDs: ["Mattermost.Desktop"], names: ["mattermost"]),
        Entry(glyph: .chat, bundleIDs: ["chat.rocket"], names: ["rocket.chat"]),
        Entry(glyph: .chat, bundleIDs: ["com.ringcentral.glip"], names: ["ringcentral"]),
        Entry(glyph: .chat, bundleIDs: ["com.doist.Twist"], names: ["twist"]),
        Entry(glyph: .chat, bundleIDs: ["org.squidowl.halloy"], names: ["halloy"]),
        Entry(glyph: .chat, bundleIDs: ["com.codeux.apps.textual"], names: ["textual"]),
        Entry(glyph: .chat, bundleIDs: ["net.limechat.LimeChat"], names: ["limechat"]),
        Entry(glyph: .meetings, bundleIDs: ["us.zoom.xos"], names: ["zoom", "zoom.us"]),
        Entry(glyph: .meetings, bundleIDs: ["com.apple.FaceTime"], names: ["facetime"]),
        Entry(glyph: .meetings, bundleIDs: ["com.cisco.webexmeetingsapp"], names: ["webex"]),
        Entry(glyph: .meetings, bundleIDs: ["app.tuple.app"], names: ["tuple"]),
        Entry(glyph: .meetings, bundleIDs: ["com.loom.desktop"], names: ["loom"]),
        Entry(glyph: .meetings, bundleIDs: ["co.teamstream.Around"], names: ["around"]),
        Entry(glyph: .meetings, bundleIDs: ["com.gather.GatherV2"], names: ["gather"]),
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
        Entry(glyph: .mail, bundleIDs: ["com.readdle.SparkDesktop", "com.readdle.smartemail-Mac"], names: ["spark", "spark desktop"]),
        Entry(glyph: .mail, bundleIDs: ["it.bloop.airmail2"], names: ["airmail"]),
        Entry(glyph: .mail, bundleIDs: ["io.canarymail.mac"], names: ["canary mail"]),
        Entry(glyph: .mail, bundleIDs: ["com.freron.MailMate"], names: ["mailmate"]),
        Entry(glyph: .mail, bundleIDs: ["com.postbox-inc.postboxexpress"], names: ["postbox"]),
        Entry(glyph: .mail, bundleIDs: ["ch.protonmail.desktop"], names: ["proton mail"]),
        Entry(glyph: .mail, bundleIDs: ["com.hey.app.desktop"], names: ["hey"]),
        Entry(glyph: .mail, bundleIDs: ["com.shortwave.desktop"], names: ["shortwave"]),
        Entry(glyph: .mail, bundleIDs: ["com.fastmail.mac"], names: ["fastmail"]),
        Entry(glyph: .mail, bundleIDs: ["com.notion.mail.id"], names: ["notion mail"]),
        Entry(glyph: .mail, bundleIDs: ["com.emclient.mail.client"], names: ["em client"]),
        Entry(glyph: .mail, bundleIDs: ["me.bluemail.mail"], names: ["bluemail"]),
        Entry(glyph: .mail, bundleIDs: ["com.mailspring.mailspring"], names: ["mailspring"]),
        Entry(glyph: .mail, bundleIDs: ["com.edisonmail.edisonmail"], names: ["edison mail"]),
        Entry(glyph: .mail, bundleIDs: ["com.spikenow.spike"], names: ["spike"]),
        Entry(glyph: .mail, bundleIDs: [], names: ["evolution", "geary", "kmail"]),

        // System, File Managers & Design (`src/engine/lens.rs` Kind::Finder & Kind::Design)
        Entry(glyph: .finder, bundleIDs: ["com.apple.finder"], names: ["finder"]),
        Entry(glyph: .finder, bundleIDs: ["com.binarynights.ForkLift"], names: ["forklift"]),
        Entry(glyph: .finder, bundleIDs: ["com.cocoatech.PathFinder"], names: ["path finder"]),
        Entry(glyph: .finder, bundleIDs: ["com.eltima.cmd1"], names: ["commander one"]),
        Entry(glyph: .finder, bundleIDs: ["com.jinghaoshe.qspace.pro"], names: ["qspace"]),
        Entry(glyph: .finder, bundleIDs: ["com.panic.Transmit"], names: ["transmit"]),
        Entry(glyph: .finder, bundleIDs: ["ch.sudo.cyberduck"], names: ["cyberduck"]),
        Entry(glyph: .finder, bundleIDs: ["org.filezilla-project.filezilla"], names: ["filezilla"]),
        Entry(glyph: .finder, bundleIDs: ["io.mountainduck"], names: ["mountain duck"]),
        Entry(glyph: .finder, bundleIDs: [], names: ["nautilus", "dolphin", "thunar", "nemo"]),
        Entry(glyph: .figma, bundleIDs: ["com.figma.Desktop"], names: ["figma"]),
        Entry(glyph: .design, bundleIDs: ["com.bohemiancoding.sketch3"], names: ["sketch"]),
        Entry(glyph: .design, bundleIDs: ["com.framer.desktop"], names: ["framer"]),
        Entry(glyph: .design, bundleIDs: ["com.adobe.Photoshop"], names: ["photoshop", "adobe photoshop"]),
        Entry(glyph: .design, bundleIDs: ["com.adobe.illustrator"], names: ["illustrator", "adobe illustrator"]),
        Entry(glyph: .design, bundleIDs: ["com.adobe.InDesign"], names: ["indesign", "adobe indesign"]),
        Entry(glyph: .design, bundleIDs: ["com.adobe.xd"], names: ["adobe xd"]),
        Entry(glyph: .design, bundleIDs: ["com.adobe.PremierePro"], names: ["premiere pro", "adobe premiere pro"]),
        Entry(glyph: .design, bundleIDs: ["com.adobe.AfterEffects"], names: ["after effects", "adobe after effects"]),
        Entry(glyph: .design, bundleIDs: ["com.adobe.LightroomClassicCC7", "com.adobe.mas.lightroomCC"], names: ["lightroom", "adobe lightroom"]),
        Entry(glyph: .design, bundleIDs: ["com.seriflabs.affinitydesigner2"], names: ["affinity designer"]),
        Entry(glyph: .design, bundleIDs: ["com.seriflabs.affinityphoto2"], names: ["affinity photo"]),
        Entry(glyph: .design, bundleIDs: ["com.seriflabs.affinitypublisher2"], names: ["affinity publisher"]),
        Entry(glyph: .design, bundleIDs: ["com.pixelmatorteam.pixelmator.x"], names: ["pixelmator pro"]),
        Entry(glyph: .design, bundleIDs: ["com.flyingmeat.Acorn7"], names: ["acorn"]),
        Entry(glyph: .design, bundleIDs: ["com.canva.CanvaDesktop"], names: ["canva"]),
        Entry(glyph: .design, bundleIDs: ["com.electron.realtimeboard"], names: ["miro"]),
        Entry(glyph: .design, bundleIDs: ["com.whimsical.desktop"], names: ["whimsical"]),
        Entry(glyph: .design, bundleIDs: ["org.blenderfoundation.blender"], names: ["blender"]),
        Entry(glyph: .design, bundleIDs: ["com.spline.desktop"], names: ["spline"]),
        Entry(glyph: .design, bundleIDs: ["app.rive.editor"], names: ["rive"]),
        Entry(glyph: .design, bundleIDs: ["com.danielhooper.principle"], names: ["principle"]),
        Entry(glyph: .design, bundleIDs: ["com.facebook.OrigamiStudio"], names: ["origami studio"]),
        Entry(glyph: .design, bundleIDs: ["io.protopie.studio"], names: ["protopie"]),
        Entry(glyph: .design, bundleIDs: ["com.timpler.screenstudio"], names: ["screen studio"]),
        Entry(glyph: .design, bundleIDs: ["com.apple.FinalCut"], names: ["final cut pro"]),
        Entry(glyph: .design, bundleIDs: ["com.blackmagic-design.DaVinciResolve"], names: ["davinci resolve"]),
        Entry(glyph: .design, bundleIDs: ["com.apple.logic10"], names: ["logic pro"]),
        Entry(glyph: .design, bundleIDs: ["com.ableton.live"], names: ["ableton live"]),
        Entry(glyph: .design, bundleIDs: [], names: ["design", "inkscape", "gimp", "krita"]),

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

    private static let bundlePrefixes: [(prefix: String, glyph: SupportedAppGlyph)] = [
        ("com.jetbrains.", .editor),
        ("jetbrains-", .editor),
        ("com.google.chrome.", .chrome),
        ("com.brave.browser.", .brave),
        ("com.microsoft.edgemac.", .edge),
        ("org.mozilla.firefox", .firefox),
        ("com.microsoft.vscode", .vscode),
        ("dev.zed.zed", .zed),
        ("com.sublimetext.", .sublime),
        ("com.mitchellh.ghostty", .ghostty),
        ("dev.warp.", .warp),
        ("com.tinyspeck.slackmacgap", .slack),
        ("com.hnc.discord", .discord),
        ("com.seriflabs.affinity", .design),
    ]

    /// Resolves a supported app's icon identity from its macOS bundle ID (preferred) or app name.
    /// Returns `nil` for unknown apps so callers fall back to an initial monogram.
    public static func glyph(forAppName name: String, bundleID: String? = nil) -> SupportedAppGlyph? {
        if let bundleID = bundleID?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
            !bundleID.isEmpty
        {
            if let entry = byBundleID[bundleID] {
                return entry.glyph
            }
            if let prefixed = bundlePrefixes.first(where: { bundleID.hasPrefix($0.prefix) }) {
                return prefixed.glyph
            }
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
