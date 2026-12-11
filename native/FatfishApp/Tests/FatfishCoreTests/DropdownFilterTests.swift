import FatfishCore
import Foundation
import Testing

@Suite("DropdownFilterTests")
struct DropdownFilterTests {
    private static let cal: Calendar = {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = TimeZone(secondsFromGMT: 0)!
        return c
    }()

    private static let baseDate = Date(timeIntervalSince1970: 1_765_440_000)

    private static func makeSections() -> [MomentDaySection] {
        let items: [MomentItem] = [
            MomentItem(
                id: "m1-a", kind: .appshot, app: AppIdentity(name: "Figma", bundleID: "com.figma.Desktop"),
                title: "Checkout artboard", body: "Payment layout\n## Visible screen text\nPay €48.00",
                capturedAt: baseDate, hasImage: true
            ),
            MomentItem(
                id: "m1-b", kind: .code, app: AppIdentity(name: "Claude Code"),
                place: "fatfish", title: "Ranking fix", body: "Updated lens.rs",
                capturedAt: baseDate.addingTimeInterval(-60), feeder: .transcript
            ),
            MomentItem(
                id: "m2-a", kind: .appshot, app: AppIdentity(name: "Google Chrome", bundleID: "com.google.Chrome"),
                title: "RFC 0042", body: "Brief objects",
                capturedAt: baseDate.addingTimeInterval(-3600), hasImage: true
            ),
            MomentItem(
                id: "m2-b", kind: .code, app: AppIdentity(name: "Git"),
                place: "fatfish", title: "commit 9f3c8b4", body: "feat: dropdowns",
                capturedAt: baseDate.addingTimeInterval(-3700), feeder: .git
            ),
            MomentItem(
                id: "m3-a", kind: .code, app: AppIdentity(name: "Cursor"),
                place: "fatfish", title: "Refactor view", body: "Cleanup",
                capturedAt: baseDate.addingTimeInterval(-90_000), feeder: .cursor
            ),
            MomentItem(
                id: "m3-b", kind: .note, app: AppIdentity(name: "Notes"),
                title: "Standup note", body: "Ship v0.2.7",
                capturedAt: baseDate.addingTimeInterval(-90_100), feeder: .note
            ),
        ]

        let m1 = Moment(id: "m1", items: [items[0], items[1]])!
        let m2 = Moment(id: "m2", items: [items[2], items[3]])!
        let m3 = Moment(id: "m3", items: [items[4], items[5]])!
        return MomentDaySection.sections(of: [m1, m2, m3], calendar: cal)
    }

    @Test func extractsDeduplicatedCatalogGroupedByRecencyAndKind() {
        let sections = Self.makeSections()
        let catalog = AppFilterOption.catalog(from: sections)

        #expect(catalog.count == 6)
        // Top 4 most recent go into `.recent`.
        let recentNames = catalog.filter { $0.group == .recent }.map(\.name)
        #expect(recentNames == ["Figma", "Claude Code", "Google Chrome", "Git"])
        // Remaining coding agents go into `.agents`.
        let agentNames = catalog.filter { $0.group == .agents }.map(\.name)
        #expect(agentNames == ["Cursor"])
        // Remaining non-agent sources go into `.apps`.
        let appNames = catalog.filter { $0.group == .apps }.map(\.name)
        #expect(appNames == ["Notes"])

        let figma = catalog.first { $0.name == "Figma" }
        #expect(figma?.glyph == .figma)
        #expect(figma?.category == "Design")
        #expect(figma?.bundleID == "com.figma.Desktop")
    }

    @Test func filtersCatalogByNameAndCategoryCaseInsensitively() {
        let catalog = AppFilterOption.catalog(from: Self.makeSections())

        #expect(AppFilterOption.filtered(catalog, by: "").count == catalog.count)
        #expect(AppFilterOption.filtered(catalog, by: "agent").map(\.name) == ["Claude Code", "Cursor"])
        #expect(AppFilterOption.filtered(catalog, by: "chrome").map(\.name) == ["Google Chrome"])
        #expect(AppFilterOption.filtered(catalog, by: "design fig").map(\.name) == ["Figma"])
        #expect(AppFilterOption.filtered(catalog, by: "nonexistent-app").isEmpty)
    }

    @Test func momentFilterPreservesMatchingMomentsAndDropsEmptyDays() {
        let sections = Self.makeSections()
        #expect(sections.count == 2)

        let onlyCursor = MomentFilter.apply(sections: sections, selectedAppKeys: ["cursor"])
        #expect(onlyCursor.count == 1)
        #expect(onlyCursor[0].moments.map(\.id) == ["m3"])

        let figmaAndChrome = MomentFilter.apply(sections: sections, selectedAppKeys: ["figma", "google chrome"])
        #expect(figmaAndChrome.count == 1)
        #expect(figmaAndChrome[0].moments.map(\.id) == ["m1", "m2"])

        let all = MomentFilter.apply(sections: sections, selectedAppKeys: [])
        #expect(all.count == 2)
    }

    @Test func extractsVisibleScreenTextAndFormatsMarkdownCleanly() {
        let ocr = ItemClipboardFormatter.visibleScreenText(from: "Header\n## Visible screen text\nPay €48.00\nContinue")
        #expect(ocr == "Pay €48.00\nContinue")

        let ocrOnly = ItemClipboardFormatter.visibleScreenText(from: "## Visible screen text\nOnly OCR")
        #expect(ocrOnly == "Only OCR")

        #expect(ItemClipboardFormatter.visibleScreenText(from: "Plain text without OCR") == nil)
        #expect(ItemClipboardFormatter.visibleScreenText(from: "Header\n## Visible screen text\n   ") == nil)

        let item = MomentItem(
            id: "i1", kind: .appshot, app: AppIdentity(name: "Figma"),
            title: "Payment screen", body: "Snippet", capturedAt: Self.baseDate, hasImage: true
        )
        let md = ItemClipboardFormatter.markdown(for: item, fullText: "Full body text", timestamp: "Today · 14:28")
        #expect(md.contains("## Payment screen"))
        #expect(md.contains("_Figma · Today · 14:28_"))
        #expect(md.contains("Full body text"))
    }

    @Test func sanitizesScreenshotFilenamesAgainstPathTraversalAndEmptyTitles() {
        let hostile = MomentItem(
            id: "i1", kind: .appshot, app: AppIdentity(name: "Browser"),
            title: "../../etc/passwd: <secret>?", capturedAt: Self.baseDate, hasImage: true
        )
        let name = ItemClipboardFormatter.suggestedScreenshotFilename(for: hostile, calendar: Self.cal)
        #expect(!name.contains("/"))
        #expect(!name.contains(".."))
        #expect(!name.hasPrefix("."))
        #expect(name.hasSuffix(".png"))
        #expect(name.hasPrefix("etc-passwd-secret-"))

        let blank = MomentItem(
            id: "i2", kind: .appshot, app: AppIdentity(name: "   "),
            title: "///...", capturedAt: Self.baseDate, hasImage: true
        )
        let fallback = ItemClipboardFormatter.suggestedScreenshotFilename(for: blank, calendar: Self.cal)
        #expect(fallback.hasPrefix("fatfish-capture-"))
        #expect(fallback.hasSuffix(".png"))
    }

    @Test func formatsAgentHandoffPromptsAndCliRecallCommands() {
        let pictured = MomentItem(
            id: "img-42", kind: .appshot, app: AppIdentity(name: "Figma"),
            title: "Payment screen", body: "Snippet", capturedAt: Self.baseDate, hasImage: true
        )
        let note = MomentItem(
            id: "note-7", kind: .note, app: AppIdentity(name: "Notes"),
            place: "fatfish", title: "Release checklist", body: "Ship v0.2.7",
            capturedAt: Self.baseDate.addingTimeInterval(-30), hasImage: false, feeder: .note
        )

        #expect(AgentHandoffFormatter.cliRecallCommand(for: pictured) == "fatfish show img-42 --image")
        #expect(AgentHandoffFormatter.cliRecallCommand(for: note) == "fatfish show note-7")

        let moment = Moment(id: "m1", items: [pictured, note])!
        #expect(AgentHandoffFormatter.cliRecallCommand(for: moment) == "fatfish show img-42 note-7")

        let itemPrompt = AgentHandoffFormatter.prompt(for: pictured, fullText: "Card input + Pay €48", timestamp: "Today · 14:28")
        #expect(itemPrompt.contains("Context from fatfish: Payment screen"))
        #expect(itemPrompt.contains("Recall: `fatfish show img-42 --image`"))
        #expect(itemPrompt.contains("Card input + Pay €48"))

        let momentPrompt = AgentHandoffFormatter.prompt(
            for: moment,
            fullTexts: ["img-42": "Card input", "note-7": "Ship v0.2.7"],
            timestamp: "Today · 14:28"
        )
        #expect(momentPrompt.contains("Recall: `fatfish show img-42 note-7`"))
        #expect(momentPrompt.contains("### Payment screen (Figma)"))
        #expect(momentPrompt.contains("### Release checklist (Notes)"))

        #expect(AgentDestination.catalog.contains { $0.id == "claude" && $0.glyph == .claude })
        #expect(AgentDestination.catalog.contains { $0.id == "codex" && $0.glyph == .codex })
        #expect(AgentDestination.catalog.contains { $0.id == "cursor" && $0.glyph == .cursor })
        #expect(AgentDestination.catalog.contains { $0.id == "t3code" && $0.glyph == .t3code })
        #expect(AgentDestination.catalog.contains { $0.id == "antigravity" && $0.glyph == .antigravity })
    }

    @Test func surfaceAwareMenuPlanAdaptsActionsToClickedSurface() {
        // Right-clicking an image in Lightbox without OCR shows ONLY image, agent/app, and forget actions.
        let lightboxImageNoOCR = CaptureMenuPlan.groups(
            for: .image(inLightbox: true),
            hasLiveImage: true,
            hasVisibleScreenText: false,
            canOpenApp: true
        ).flatMap { $0 }
        #expect(lightboxImageNoOCR == [.copyImage, .saveImageAs, .sendToAgent, .filterByApp, .openApp, .forgetCapture])
        #expect(!lightboxImageNoOCR.contains(.copyText))
        #expect(!lightboxImageNoOCR.contains(.copyMarkdown))
        #expect(!lightboxImageNoOCR.contains(.copyItemID))
        #expect(!lightboxImageNoOCR.contains(.copyTextFromImage))

        // Right-clicking an image with OCR adds Copy text from image, still excluding generic text/markdown/ID.
        let lightboxImageWithOCR = CaptureMenuPlan.groups(
            for: .image(inLightbox: true),
            hasLiveImage: true,
            hasVisibleScreenText: true,
            canOpenApp: false
        ).flatMap { $0 }
        #expect(lightboxImageWithOCR == [.copyImage, .saveImageAs, .copyTextFromImage, .sendToAgent, .filterByApp, .forgetCapture])

        // Right-clicking a reading-column thumbnail includes Open in lightbox but no text clutter.
        let thumbImage = CaptureMenuPlan.groups(
            for: .image(inLightbox: false),
            hasLiveImage: true,
            hasVisibleScreenText: false,
            canOpenApp: false
        ).flatMap { $0 }
        #expect(thumbImage == [.copyImage, .saveImageAs, .openInLightbox, .sendToAgent, .filterByApp, .forgetCapture])

        // Right-clicking text body excludes image actions and keeps text actions.
        let bodyText = CaptureMenuPlan.groups(
            for: .text(inLightbox: false),
            hasLiveImage: true,
            hasVisibleScreenText: true,
            canOpenApp: true
        ).flatMap { $0 }
        #expect(bodyText == [.copyText, .copyMarkdown, .inspectFullText, .copyItemID, .sendToAgent, .filterByApp, .openApp, .forgetCapture])
        #expect(!bodyText.contains(.copyImage))
        #expect(!bodyText.contains(.saveImageAs))

        // Right-clicking Lightbox "Seen in the picture" leads with Copy text from image.
        let screenText = CaptureMenuPlan.groups(
            for: .text(inLightbox: true, screenTextOnly: true),
            hasLiveImage: true,
            hasVisibleScreenText: true,
            canOpenApp: false
        ).flatMap { $0 }
        #expect(screenText == [.copyTextFromImage, .copyAllText, .copyMarkdown, .copyItemID, .sendToAgent, .filterByApp, .forgetCapture])
        #expect(!screenText.contains(.inspectFullText))

        // Right-clicking card chrome groups secondary copy formats into the Copy submenu.
        let card = CaptureMenuPlan.groups(
            for: .card,
            hasLiveImage: true,
            hasVisibleScreenText: false,
            canOpenApp: false
        ).flatMap { $0 }
        #expect(card == [.openInLightbox, .inspectFullText, .copySubmenu, .sendToAgent, .filterByApp, .forgetCapture])

        // Right-clicking a "Looks like" similar chip opens or copies THAT hit.
        let similar = CaptureMenuPlan.groups(
            for: .similarHit,
            hasLiveImage: true,
            hasVisibleScreenText: false,
            canOpenApp: true
        ).flatMap { $0 }
        #expect(similar == [.openInLightbox, .copyImage, .saveImageAs, .sendToAgent, .filterByApp, .openApp, .forgetCapture])
    }
}
