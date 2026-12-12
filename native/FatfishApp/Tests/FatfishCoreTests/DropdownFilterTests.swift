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

        #expect(FatfishLink.forItem(pictured) == "fatfish://item/img-42")
        #expect(FatfishLink.forItem(note) == "fatfish://item/note-7")
        #expect(AgentHandoffFormatter.cliRecallCommand(for: pictured) == "fatfish show fatfish://item/img-42 --image --sanitize")
        #expect(AgentHandoffFormatter.cliRecallCommand(for: note) == "fatfish show fatfish://item/note-7 --sanitize")

        let moment = Moment(id: "m1", items: [pictured, note])!
        #expect(FatfishLink.forMoment(moment) == "fatfish://items/note-7,img-42")
        #expect(AgentHandoffFormatter.cliRecallCommand(for: moment) == "fatfish show fatfish://items/note-7,img-42 --sanitize")

        #expect(FatfishLink.parseItemIDs(from: "fatfish://item/img-42") == ["img-42"])
        #expect(FatfishLink.parseItemIDs(from: "fatfish://items/note-7,img-42,note-7") == ["note-7", "img-42"])
        #expect(FatfishLink.parseItemIDs(from: "fatfish://unknown/foo").isEmpty)

        let itemPrompt = AgentHandoffFormatter.prompt(for: pictured, fullText: "Card input + Pay €48", timestamp: "Today · 14:28")
        #expect(itemPrompt.contains("Context from fatfish: Payment screen"))
        #expect(itemPrompt.contains("Recall: `fatfish show fatfish://item/img-42 --image --sanitize`"))
        #expect(itemPrompt.contains("Card input + Pay €48"))

        let momentPrompt = AgentHandoffFormatter.prompt(
            for: moment,
            fullTexts: ["img-42": "Card input", "note-7": "Ship v0.2.7"],
            timestamp: "Today · 14:28"
        )
        #expect(momentPrompt.contains("Recall: `fatfish show fatfish://items/note-7,img-42 --sanitize`"))
        #expect(momentPrompt.contains("### Payment screen (Figma)"))
        #expect(momentPrompt.contains("### Release checklist (Notes)"))
    }

    @Test func surfaceAwareMenuPlanAdaptsActionsToClickedSurface() {
        // Right-clicking an image in Lightbox without OCR shows ONLY image, agent/app, and forget actions.
        let lightboxImageNoOCR = CaptureMenuPlan.groups(
            for: .image(inLightbox: true),
            hasLiveImage: true,
            hasVisibleScreenText: false,
            canOpenApp: true
        ).flatMap { $0 }
        #expect(lightboxImageNoOCR == [.copyImage, .saveImageAs, .copyLink, .filterByApp, .openApp, .forgetCapture])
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
        #expect(lightboxImageWithOCR == [.copyImage, .saveImageAs, .copyTextFromImage, .copyLink, .filterByApp, .forgetCapture])

        // Right-clicking a reading-column thumbnail includes Open in lightbox but no text clutter.
        let thumbImage = CaptureMenuPlan.groups(
            for: .image(inLightbox: false),
            hasLiveImage: true,
            hasVisibleScreenText: false,
            canOpenApp: false
        ).flatMap { $0 }
        #expect(thumbImage == [.copyImage, .saveImageAs, .openInLightbox, .copyLink, .filterByApp, .forgetCapture])

        // Right-clicking text body excludes image actions and keeps text actions.
        let bodyText = CaptureMenuPlan.groups(
            for: .text(inLightbox: false),
            hasLiveImage: true,
            hasVisibleScreenText: true,
            canOpenApp: true
        ).flatMap { $0 }
        #expect(bodyText == [.copyText, .copyMarkdown, .inspectFullText, .copyItemID, .copyLink, .filterByApp, .openApp, .forgetCapture])
        #expect(!bodyText.contains(.copyImage))
        #expect(!bodyText.contains(.saveImageAs))

        // Right-clicking Lightbox "Seen in the picture" leads with Copy text from image.
        let screenText = CaptureMenuPlan.groups(
            for: .text(inLightbox: true, screenTextOnly: true),
            hasLiveImage: true,
            hasVisibleScreenText: true,
            canOpenApp: false
        ).flatMap { $0 }
        #expect(screenText == [.copyTextFromImage, .copyAllText, .copyMarkdown, .copyItemID, .copyLink, .filterByApp, .forgetCapture])
        #expect(!screenText.contains(.inspectFullText))

        // Right-clicking card chrome groups secondary copy formats into the Copy submenu.
        let card = CaptureMenuPlan.groups(
            for: .card,
            hasLiveImage: true,
            hasVisibleScreenText: false,
            canOpenApp: false
        ).flatMap { $0 }
        #expect(card == [.openInLightbox, .inspectFullText, .copySubmenu, .copyLink, .filterByApp, .forgetCapture])

        // Right-clicking a "Looks like" similar chip opens or copies THAT hit.
        let similar = CaptureMenuPlan.groups(
            for: .similarHit,
            hasLiveImage: true,
            hasVisibleScreenText: false,
            canOpenApp: true
        ).flatMap { $0 }
        #expect(similar == [.openInLightbox, .copyImage, .saveImageAs, .copyLink, .filterByApp, .openApp, .forgetCapture])
    }

    @Test func egressSanitizerDeduplicatesScrubsSecretsAndDeidentifiesPII() {
        let raw = """
        Opened /Users/kristian/tools/fatfish/src/main.rs with alice@example.org and bob@acme.io.
        Sent follow-up to alice@example.org from 198.51.100.42 (local server 127.0.0.1:8080 ok).
        Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc123def456
        GITHUB_TOKEN=ghp_1234567890abcdef123456
        api_key = "super-secret-value-99"
        Call +45 12 34 56 78 if billing fails.
        This exact long diagnostic line repeats verbatim across screenshots in the burst.
        This exact long diagnostic line repeats verbatim across screenshots in the burst.
        This exact long diagnostic line repeats verbatim across screenshots in the burst today.
        """
        let clean = ContextEgressSanitizer.sanitize(raw)
        #expect(clean.redactionCount >= 7)
        #expect(clean.deduplicatedLines >= 2)
        #expect(clean.text.contains("~/tools/fatfish/src/main.rs"))
        #expect(!clean.text.contains("/Users/kristian"))
        #expect(clean.text.contains("[EMAIL_1]"))
        #expect(clean.text.contains("[EMAIL_2]"))
        #expect(!clean.text.contains("alice@example.org"))
        #expect(!clean.text.contains("bob@acme.io"))
        // alice@example.org maps consistently to [EMAIL_1] both times.
        #expect(clean.text.components(separatedBy: "[EMAIL_1]").count == 3)
        // Public IP scrubbed, loopback dev server preserved.
        #expect(clean.text.contains("[REDACTED_IP]"))
        #expect(!clean.text.contains("198.51.100.42"))
        #expect(clean.text.contains("127.0.0.1:8080"))
        // Secrets scrubbed.
        #expect(!clean.text.contains("ghp_1234567890abcdef123456"))
        #expect(!clean.text.contains("super-secret-value-99"))
        #expect(!clean.text.contains("eyJhbGciOiJIUzI1NiJ9"))
        #expect(!clean.text.contains("+45 12 34 56 78"))
        #expect(clean.text.contains("[REDACTED_PHONE]"))
    }

    @Test func detectsAgentReplyPresentationAndSanitizesHandoffPrompts() {
        let userTurn = MomentItem(
            id: "u1", kind: .code, app: AppIdentity(name: "Claude Code"),
            place: "ash-conference", title: "ok so 663 signed in?",
            body: "why do you then say 443?",
            capturedAt: Self.baseDate.addingTimeInterval(-30), feeder: .transcript
        )
        let replyTurn = MomentItem(
            id: "a1", kind: .code, app: AppIdentity(name: "Claude Code"),
            place: "ash-conference",
            title: "Claude: 663 is total sign-ins; 443 is unique accounts",
            body: "Checked /Users/alice/src/metrics.sql for ops@ash.io",
            capturedAt: Self.baseDate, feeder: .transcript
        )
        #expect(userTurn.agentReply == nil)
        #expect(replyTurn.agentReply?.agentName == "Claude")
        #expect(replyTurn.agentReply?.title == "663 is total sign-ins; 443 is unique accounts")

        let moment = Moment(id: "m-chat", items: [replyTurn, userTurn])!
        let handoff = AgentHandoffFormatter.sanitizedPrompt(
            for: moment,
            fullTexts: [
                "u1": "why do you then say 443?",
                "a1": "Checked /Users/alice/src/metrics.sql for ops@ash.io",
            ],
            timestamp: "Today · 15:30"
        )
        #expect(handoff.redactionCount == 2)
        #expect(handoff.text.contains("~/src/metrics.sql"))
        #expect(handoff.text.contains("[EMAIL_1]"))
        // Chronological order: user prompt appears before Claude's reply.
        let userPos = handoff.text.range(of: "### ok so 663 signed in?")!.lowerBound
        let replyPos = handoff.text.range(of: "### Claude: 663 is total sign-ins")!.lowerBound
        #expect(userPos < replyPos)
    }

    @Test func ordersConversationThreadsChronologicallyAndCombinesMultiSelectMoments() {
        let turn1 = MomentItem(
            id: "t1", kind: .code, app: AppIdentity(name: "Claude Code"),
            place: "fatfish", title: "check logins again please", body: "",
            capturedAt: Self.baseDate.addingTimeInterval(-180), feeder: .transcript
        )
        let turn2 = MomentItem(
            id: "t2", kind: .code, app: AppIdentity(name: "Claude Code"),
            place: "fatfish", title: "Claude: 663 total sign-ins today",
            body: "Checked /Users/alice/dev/fatfish",
            capturedAt: Self.baseDate.addingTimeInterval(-120), feeder: .transcript
        )
        let turn3 = MomentItem(
            id: "t3", kind: .code, app: AppIdentity(name: "Claude Code"),
            place: "fatfish", title: "ok so 663 signed in?", body: "",
            capturedAt: Self.baseDate.addingTimeInterval(-60), feeder: .transcript
        )
        // Stored newest-first in Moment.items, displayed oldest-first in Moment.readingItems.
        let chatMoment = Moment(id: "m-chat", items: [turn3, turn2, turn1])!
        #expect(chatMoment.isConversationThread)
        #expect(chatMoment.readingItems.map(\.id) == ["t1", "t2", "t3"])

        // Mixed window + note moment keeps newest-first reading order.
        let winItem = MomentItem(
            id: "w1", kind: .appshot, app: AppIdentity(name: "Google Chrome"),
            title: "Linear", body: "Issue details", capturedAt: Self.baseDate.addingTimeInterval(-300),
            hasImage: true, feeder: .window
        )
        let noteItem = MomentItem(
            id: "n1", kind: .note, app: AppIdentity(name: "Notes"),
            title: "Standup", body: "Contact bob@example.org", capturedAt: Self.baseDate.addingTimeInterval(-240),
            feeder: .note
        )
        let mixedMoment = Moment(id: "m-mixed", items: [noteItem, winItem])!
        #expect(!mixedMoment.isConversationThread)
        #expect(mixedMoment.readingItems.map(\.id) == ["n1", "w1"])

        // Multi-moment handoff orders moments chronologically and sanitizes across all moments.
        let combined = AgentHandoffFormatter.sanitizedPrompt(
            for: [chatMoment, mixedMoment],
            fullTexts: [
                "t2": "Checked /Users/alice/dev/fatfish with bob@example.org",
                "n1": "Contact bob@example.org",
            ],
            timestamps: ["m-mixed": "Today · 14:00", "m-chat": "Today · 15:30"]
        )
        #expect(combined.text.contains("Context from fatfish (2 moments)"))
        #expect(combined.text.contains("~/dev/fatfish"))
        #expect(combined.text.contains("[EMAIL_1]"))
        #expect(!combined.text.contains("bob@example.org"))
        let mixedPos = combined.text.range(of: "## Linear")!.lowerBound
        let chatPos = combined.text.range(of: "## ok so 663 signed in?")!.lowerBound
        #expect(mixedPos < chatPos)

        // Multi-select helper: ⌘-click toggles and ⇧-click selects contiguous range.
        let order = ["m1", "m2", "m3", "m4"]
        let cmdAdd = MomentSelectionHelper.updatedSelection(
            current: [], anchor: "m1", clicked: "m3", in: order, command: true, shift: false
        )
        #expect(cmdAdd.selection == ["m1", "m3"])
        #expect(cmdAdd.primary == "m3")

        let shiftRange = MomentSelectionHelper.updatedSelection(
            current: [], anchor: "m2", clicked: "m4", in: order, command: false, shift: true
        )
        #expect(shiftRange.selection == ["m2", "m3", "m4"])
        #expect(shiftRange.primary == "m4")

        let cmdRemove = MomentSelectionHelper.updatedSelection(
            current: ["m1", "m3"], anchor: "m3", clicked: "m3", in: order, command: true, shift: false
        )
        #expect(cmdRemove.selection == ["m1"])
        #expect(cmdRemove.primary == "m1")

        let plain = MomentSelectionHelper.updatedSelection(
            current: ["m1", "m3"], anchor: "m1", clicked: "m2", in: order, command: false, shift: false
        )
        #expect(plain.selection.isEmpty)
        #expect(plain.primary == "m2")
    }
}
