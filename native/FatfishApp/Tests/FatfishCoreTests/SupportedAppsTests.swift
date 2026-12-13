import FatfishCore
import Foundation
import Testing

@Suite("SupportedAppsTests")
struct SupportedAppsTests {
    @Test("Every Feeder resolves to a distinct first-class glyph")
    func everyFeederHasDistinctGlyph() {
        let glyphs = Feeder.allCases.map { SupportedApps.glyph(for: $0) }
        #expect(Set(glyphs).count == Feeder.allCases.count)
        #expect(SupportedApps.glyph(for: .git) == .git)
        #expect(SupportedApps.glyph(for: .shell) == .shell)
        #expect(SupportedApps.glyph(for: .note) == .note)
        #expect(SupportedApps.glyph(for: .window) == .window)
        #expect(SupportedApps.glyph(for: .transcript) == .claude)
        #expect(SupportedApps.glyph(for: .codex) == .codex)
        #expect(SupportedApps.glyph(for: .cursor) == .cursor)
    }

    @Test("All canonical macOS bundle IDs from src/engine/lens.rs resolve to first-class glyphs")
    func lensBundleIDsResolveToGlyphs() {
        let cases: [(bundleID: String, expected: SupportedAppGlyph)] = [
            // Browsers
            ("com.apple.Safari", .safari),
            ("com.google.Chrome", .chrome),
            ("company.thebrowser.Browser", .arc),
            ("company.thebrowser.dia", .dia),
            ("com.brave.Browser", .brave),
            ("org.mozilla.firefox", .firefox),
            ("com.microsoft.edgemac", .edge),
            ("app.zen-browser.zen", .zen),
            ("com.duckduckgo.macos.browser", .duckduckgo),
            ("com.kagi.kagimacos", .browser),
            // Terminals
            ("com.apple.Terminal", .terminal),
            ("com.mitchellh.ghostty", .ghostty),
            ("com.googlecode.iterm2", .iterm),
            ("dev.warp.Warp-Stable", .warp),
            ("com.github.wez.wezterm", .wezterm),
            ("net.kovidgoyal.kitty", .kitty),
            ("org.alacritty", .alacritty),
            // Editors
            ("com.microsoft.VSCode", .vscode),
            ("com.vscodium", .vscodium),
            ("com.todesktop.230313mzl4w4u92", .cursor),
            ("com.exafunction.windsurf", .windsurf),
            ("com.google.antigravity", .antigravity),
            ("dev.kiro.desktop", .kiro),
            ("com.apple.dt.Xcode", .xcode),
            ("dev.zed.Zed", .zed),
            ("com.sublimetext.4", .sublime),
            // Agents
            ("com.anthropic.claudefordesktop", .claude),
            ("com.openai.codex", .codex),
            ("com.openai.chat", .codex),
            ("com.google.GeminiMacOS", .gemini),
            ("ai.perplexity.mac", .perplexity),
            ("com.t3tools.t3code", .t3code),
            ("com.conductor.app", .conductor),
            // Docs, notes & issue trackers
            ("com.apple.Notes", .note),
            ("net.shinyfrog.bear", .bear),
            ("md.obsidian", .obsidian),
            ("notion.id", .notion),
            ("com.linear", .linear),
            ("com.apple.Preview", .preview),
            // Chat & mail
            ("com.tinyspeck.slackmacgap", .slack),
            ("com.hnc.Discord", .discord),
            ("com.apple.MobileSMS", .messages),
            ("net.whatsapp.WhatsApp", .whatsapp),
            ("ru.keepcoder.Telegram", .telegram),
            ("org.whispersystems.signal-desktop", .signal),
            ("im.riot.app", .element),
            ("com.apple.mail", .mail),
            ("com.superhuman.electron", .superhuman),
            ("org.mozilla.thunderbird", .thunderbird),
            // System & design
            ("com.apple.finder", .finder),
            ("com.figma.Desktop", .figma),
            // Expanded catalog: JetBrains, DB, API, Containers, Git GUIs, Meetings, Mail, Spreadsheets, Design
            ("com.jetbrains.intellij", .editor),
            ("com.jetbrains.rustrover", .editor),
            ("com.jetbrains.intellij.eap", .editor),
            ("com.tinyapp.TablePlus", .database),
            ("com.postmanlabs.mac", .api),
            ("dev.kdrag0n.MacVirt", .container),
            ("com.github.GitHubClient", .devtools),
            ("us.zoom.xos", .meetings),
            ("com.readdle.SparkDesktop", .mail),
            ("com.apple.iWork.Numbers", .spreadsheet),
            ("com.apple.iWork.Keynote", .presentation),
            ("com.cron.electron", .calendar),
            ("com.bohemiancoding.sketch3", .design),
            ("com.vivaldi.Vivaldi", .browser),
            ("com.termius-dmg.mac", .terminal),
        ]
        for (bundleID, expected) in cases {
            #expect(SupportedApps.glyph(forAppName: "Unknown", bundleID: bundleID) == expected, "bundle \(bundleID)")
        }
    }

    @Test("App names, aliases, and terminal coding agents resolve to glyphs and bundle IDs; unknown apps return nil")
    func appNamesAndBundleLookups() {
        #expect(SupportedApps.glyph(forAppName: "Visual Studio Code") == .vscode)
        #expect(SupportedApps.glyph(forAppName: "Code") == .vscode)
        #expect(SupportedApps.bundleIDs(forAppName: "Code").contains("com.microsoft.VSCode"))
        #expect(SupportedApps.bundleIDs(forAppName: "iTerm2") == ["com.googlecode.iterm2"])
        #expect(SupportedApps.bundleIDs(forAppName: "Finder") == ["com.apple.finder"])
        #expect(SupportedApps.bundleIDs(forAppName: "T3 Code") == ["com.t3tools.t3code"])
        #expect(SupportedApps.bundleIDs(forAppName: "Figma") == ["com.figma.Desktop"])
        #expect(SupportedApps.glyph(forAppName: "Claude Code") == .claude)
        #expect(SupportedApps.glyph(forAppName: "Gemini CLI") == .gemini)
        #expect(SupportedApps.glyph(forAppName: "Aider") == .aider)
        #expect(SupportedApps.glyph(forAppName: "OpenCode") == .opencode)
        #expect(SupportedApps.glyph(forAppName: "Copilot") == .copilot)
        #expect(SupportedApps.glyph(forAppName: "Goose") == .goose)
        #expect(SupportedApps.glyph(forAppName: "Amp") == .amp)
        #expect(SupportedApps.glyph(forAppName: "Design") == .design)
        #expect(SupportedApps.glyph(forAppName: "Figma") == .figma)
        #expect(SupportedApps.glyph(forAppName: "Figma")?.bundledIconName == "figma")
        #expect(SupportedApps.glyph(forAppName: "Google Chrome")?.bundledIconName == "chrome")
        #expect(SupportedApps.glyph(forAppName: "Claude Code")?.bundledIconName == "claude")
        #expect(SupportedApps.glyph(forAppName: "Codex")?.bundledIconName == "codex")
        #expect(SupportedApps.glyph(forAppName: "Cursor")?.bundledIconName == "cursor")
        #expect(SupportedApps.glyph(forAppName: "Design")?.bundledIconName == nil)
        #expect(SupportedApps.bundleIDs(forAppName: "Gemini") == ["com.google.GeminiMacOS"])
        #expect(SupportedApps.bundleIDs(forAppName: "T3 Code (Beta)") == ["com.t3tools.t3code"])
        #expect(SupportedApps.glyph(forAppName: "Browser") == .browser)
        #expect(SupportedApps.glyph(forAppName: "Editor") == .editor)
        #expect(SupportedApps.glyph(forAppName: "Terminal") == .terminal)
        #expect(SupportedApps.glyph(forAppName: "Safari.app") == .safari)
        #expect(SupportedApps.bundleIDs(forAppName: "IntelliJ IDEA") == ["com.jetbrains.intellij", "com.jetbrains.intellij.ce"])
        #expect(SupportedApps.bundleIDs(forAppName: "PyCharm") == ["com.jetbrains.pycharm", "com.jetbrains.pycharm.ce"])
        #expect(SupportedApps.bundleIDs(forAppName: "Craft") == ["com.lukilabs.lukiapp"])
        #expect(SupportedApps.bundleIDs(forAppName: "TablePlus") == ["com.tinyapp.TablePlus"])
        #expect(SupportedApps.bundleIDs(forAppName: "Zoom") == ["us.zoom.xos"])
        #expect(SupportedApps.bundleIDs(forAppName: "Spark") == ["com.readdle.SparkDesktop", "com.readdle.smartemail-Mac"])
        #expect(SupportedApps.bundleIDs(forAppName: "Sketch") == ["com.bohemiancoding.sketch3"])
        #expect(SupportedApps.glyph(forAppName: "TotallyUnknownApp") == nil)
        #expect(SupportedApps.bundleIDs(forAppName: "TotallyUnknownApp").isEmpty)
    }

    @Test("Every bundled official brand icon PNG exists on disk under App/AppIcons")
    func everyBundledOfficialIconAssetExists() {
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let iconsDir = repoRoot.appendingPathComponent("native/FatfishApp/App/AppIcons")
        let bundled = SupportedAppGlyph.allCases.compactMap(\.bundledIconName)
        #expect(bundled.count == 42)
        for slug in bundled {
            let file = iconsDir.appendingPathComponent("\(slug).png")
            #expect(FileManager.default.fileExists(atPath: file.path), "missing official icon asset: \(slug).png")
        }
    }

    @Test("BodyCollapsePolicy keeps short text inline and collapses long or raw multi-line dumps")
    func bodyCollapsePolicyThresholds() {
        #expect(!BodyCollapsePolicy.shouldCollapse(""))
        #expect(!BodyCollapsePolicy.shouldCollapse("   \n  "))
        #expect(!BodyCollapsePolicy.shouldCollapse("Raise it to secondary ink and keep it under the field."))
        #expect(!BodyCollapsePolicy.shouldCollapse("Line 1\nLine 2\nLine 3\nLine 4"))

        // 5 explicit lines collapses.
        let fiveLines = "Line 1\nLine 2\nLine 3\nLine 4\nLine 5"
        #expect(BodyCollapsePolicy.shouldCollapse(fiveLines))
        #expect(BodyCollapsePolicy.estimatedLineCount(of: fiveLines) == 5)
        #expect(BodyCollapsePolicy.showFullLabel(for: fiveLines) == "Show full text")

        // Long single paragraph collapses past character cap.
        let longParagraph = String(repeating: "word ", count: 70)
        #expect(BodyCollapsePolicy.shouldCollapse(longParagraph))

        // Raw OCR screen text block collapses and shows line count when >= 6 lines.
        let ocrDump = """
            Checkout redesign — payment step
            ## Visible screen text
            Apple Pay · Express Checkout
            Card number · Expiry · CVC
            Billing address matches shipping
            Order total $142.00
            Pay now
            """
        #expect(BodyCollapsePolicy.shouldCollapse(ocrDump))
        #expect(BodyCollapsePolicy.showFullLabel(for: ocrDump) == "Show full text · 7 lines")
    }
}
