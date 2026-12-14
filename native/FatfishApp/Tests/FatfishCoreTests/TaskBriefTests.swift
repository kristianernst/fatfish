import Testing

@testable import FatfishCore

@Suite struct TaskBriefTests {
    static let frame = EvidenceFrame(tsMs: 1_000, app: "Design", windowTitle: "Payment step")

    var brief = TaskBrief(
        title: "Brief",
        sentences: [
            BriefSentence(id: "1", section: .goal, text: "Checked.", state: .confirmed),
            BriefSentence(id: "2", section: .goal, text: "Guessed.", state: .inferred, evidence: frame.id),
            BriefSentence(id: "3", section: .doNotTouch, text: "Also checked.", state: .confirmed),
        ],
        evidence: [frame])

    @Test func theBriefHasItsFiveSectionsInOrder() {
        #expect(TaskBrief.Section.interview.map(\.rawValue) == ["Goal", "Why", "Done when", "Do not touch", "Open questions"])
        #expect(TaskBrief.Section.allCases == TaskBrief.Section.interview + [.notes])
    }

    @Test func freeformNotesDoNotTurnIntoRequirements() {
        var draft = TaskBrief(title: "Invoices")
        draft.add("Open invoices", to: .notes, state: .confirmed)
        draft.add("Export the CSV", to: .notes, state: .inferred)
        #expect(draft.markdown.contains("## Walkthrough notes\n- Open invoices"))
        #expect(!draft.markdown.contains("Export the CSV"))
        #expect(draft.markdown.contains("## Do not touch\n- None specified."))
        #expect(TaskBrief.validateV1(draft.markdown) == nil)
    }

    @Test func aGuessNeverLeavesTheDraft() {
        let md = brief.markdown
        #expect(TaskBrief.validateV1(md) == nil)
        #expect(md.contains("## Goal\nChecked."))
        #expect(!md.contains("Guessed."))
        #expect(md.contains("## Do not touch\nAlso checked."))
        #expect(md.contains("## Decisions\n"))
        #expect(md.contains("## Anchors\n- Design · Payment step"))
        #expect(brief.canCommit && brief.hasGuesses)
    }

    @Test mutating func confirmingASentencePutsItInTheBriefInPlace() {
        let confirmed = brief.confirm("2")
        #expect(confirmed)
        let md = brief.markdown
        #expect(TaskBrief.validateV1(md) == nil)
        #expect(md.contains("## Goal\nChecked. Guessed."))
        #expect(md.contains("## Do not touch\nAlso checked."))
        #expect(brief.canCommit && !brief.hasGuesses)
    }

    @Test mutating func aRedactedSentenceStaysInTheDraftAndOutOfTheBrief() {
        let redacted = [brief.redact("1"), brief.redact("2")]
        #expect(redacted == [true, true])
        #expect(brief.sentences.map(\.state) == [.redacted, .redacted, .confirmed])
        let md = brief.markdown
        #expect(TaskBrief.validateV1(md) == nil)
        #expect(!md.contains("Checked.") && !md.contains("Guessed."))
        #expect(md.contains("## Do not touch\nAlso checked."))
        #expect(brief.canCommit && !brief.hasGuesses)
    }

    @Test func markdownSatisfiesTaskBriefV1Contract() {
        let md = brief.markdown(anchors: ["repo:fatfish", "branch:main", "src/PaymentForm.tsx\n", "repo:fatfish"])
        #expect(TaskBrief.validateV1(md) == nil)
        #expect(md.contains("## Goal\n"))
        #expect(md.contains("## Why\n"))
        #expect(md.contains("## Decisions\n"))
        #expect(md.contains("## Do not touch\n"))
        #expect(md.contains("## Open questions\n"))
        #expect(md.contains("## Anchors\n- repo:fatfish\n- branch:main\n- src/PaymentForm.tsx\n- Design · Payment step"))

        // Validator rejects empty, oversized, and incomplete drafts identically to compact.rs.
        #expect(TaskBrief.validateV1("") == "brief_empty")
        #expect(TaskBrief.validateV1("## Goal\nOnly goal.") == "brief_missing_section:why")
        #expect(TaskBrief.validateV1(String(repeating: "a", count: TaskBrief.maxBriefBytes + 1)) == "brief_too_large")
    }

    @Test mutating func editingMakesTheSentenceThePersonsOwn() {
        let edited = brief.edit("2", text: "  Rewritten by hand. ")
        #expect(edited)
        #expect(brief.sentences[1].text == "Rewritten by hand.")
        #expect(brief.sentences[1].state == .confirmed)
        #expect(brief.sentences[1].evidence == Self.frame.id)
        let emptied = brief.edit("1", text: "   ")
        #expect(emptied)
        #expect(brief.sentences[0].state == .redacted)
        #expect(brief.sentences[0].text == "Checked.")
    }

    @Test mutating func aNewSentenceJoinsTheEndOfItsSection() {
        let goal = brief.add("One more goal.", to: .goal, state: .confirmed)
        let why = brief.add("Because.", to: .why, state: .inferred, evidence: Self.frame.id)
        let last = brief.add("Undecided.", to: .openQuestions, state: .inferred, evidence: 404)
        #expect(brief.sentences.map(\.text) == ["Checked.", "Guessed.", "One more goal.", "Because.", "Also checked.", "Undecided."])
        #expect(Set([goal, why, last].compactMap { $0 }).count == 3)
        #expect(brief.sentences[3].evidence == Self.frame.id)
        // A frame the brief does not hold is not a source.
        #expect(brief.sentences[5].evidence == nil)
        let blank = brief.add(" \n", to: .goal, state: .confirmed)
        #expect(blank == nil)
        #expect(brief.sentences.count == 6)
    }

    @Test mutating func aDeletedSentenceLeavesNoWordsBehind() {
        let deleted = brief.delete("2")
        #expect(deleted)
        #expect(brief.sentences.map(\.id) == ["1", "3"])
        #expect(!brief.hasGuesses)
    }

    @Test mutating func anUnknownIdChangesNothing() {
        let before = brief
        let changed = [brief.confirm("missing"), brief.redact("missing"), brief.edit("missing", text: "x"), brief.delete("missing"), brief.pin(7), brief.remove(7)]
        #expect(changed == Array(repeating: false, count: 6))
        #expect(brief == before)
    }

    @Test func anEmptyBriefOrOneOfGuessesHandsOverNothing() {
        #expect(!TaskBrief(title: "Brief").canCommit)
        let guesses = TaskBrief(title: "Brief", sentences: [BriefSentence(id: "1", section: .goal, text: "Guessed.", state: .inferred)])
        #expect(guesses.markdown.isEmpty)
        #expect(!guesses.canCommit && guesses.hasGuesses)
    }

    @Test mutating func aFrameCanBePinned() {
        let pinned = brief.pin(Self.frame.id)
        #expect(pinned)
        #expect(brief.evidence[0].isPinned)
        #expect(brief.frame(Self.frame.id)?.provenance == "Design · Payment step")
    }

    @Test mutating func removingAFrameLeavesItsSentenceWithoutASource() {
        let removed = brief.remove(Self.frame.id)
        #expect(removed)
        #expect(brief.evidence.isEmpty)
        #expect(brief.sentences[1].text == "Guessed.")
        #expect(brief.sentences[1].evidence == nil)
    }

    @Test mutating func theFilmstripKeepsTheNewestFramesAndEveryPinnedOne() {
        brief.pin(Self.frame.id)
        for index in 1...6 { brief.capture(EvidenceFrame(tsMs: 1_000 + Int64(index), app: "Editor", windowTitle: ""), limit: 4) }
        #expect(brief.evidence.map(\.tsMs) == [1_000, 1_004, 1_005, 1_006])
        // The same frame twice is one frame.
        brief.capture(EvidenceFrame(tsMs: 1_006, app: "Editor", windowTitle: ""), limit: 4)
        #expect(brief.evidence.count == 4)
        #expect(brief.frame(1_006)?.provenance == "Editor")
    }

    @Test func theSyntheticBriefShowsEveryState() {
        let brief = SyntheticOnboardData.brief
        #expect(Set(brief.sentences.map(\.state)) == [.confirmed, .inferred, .redacted])
        #expect(Set(brief.sentences.map(\.section)) == Set(TaskBrief.Section.interview))
        #expect(brief.evidence.contains { $0.isPinned })
        #expect(brief.sentences.compactMap(\.evidence).allSatisfy { brief.frame($0) != nil })
        #expect(!brief.markdown.contains("order summary"))
        #expect(brief.evidence.allSatisfy { SyntheticOnboardData.pictures[$0.id] != nil })
    }

    @Test func seedingFromRecentMomentPopulatesTitleGoalWhyDedupesAndSanitizes() throws {
        var draft = TaskBrief(title: "Task brief")
        let now = SyntheticFatfishData.now
        let item1 = MomentItem(
            id: "m1", kind: .code, app: AppIdentity(name: "Claude Code"),
            title: "Fix checkout retry backoff",
            body: "Contact alice@example.com with token ghp_1234567890abcdefghijklmnop1234567890",
            capturedAt: now, feeder: .transcript
        )
        let item2 = MomentItem(
            id: "m2", kind: .appshot, app: AppIdentity(name: "Linear"),
            title: "Payment retry timeout",
            body: "Keep exponential backoff capped at 30s.",
            capturedAt: now.addingTimeInterval(60)
        )
        let firstMoment = try #require(Moment(id: "mom-1", title: "Fix checkout retry backoff", items: [item1], startedAt: now))
        let secondMoment = try #require(Moment(id: "mom-2", title: "Payment retry timeout", items: [item2], startedAt: now.addingTimeInterval(60)))

        var context = TaskBrief(title: "Task brief")
        let preview = try #require(TaskBrief.excerpt(from: firstMoment))
        let contextID = context.seed(from: firstMoment, asContext: true)
        let attached = try #require(contextID)
        #expect(context.sentences(in: .notes).map(\.text) == [preview.text])
        #expect(context.sentences(in: .goal).isEmpty)
        #expect(context.sentences(in: .why).isEmpty)
        #expect(!preview.text.contains("alice@example.com") && !preview.text.contains("ghp_"))
        let duplicate = context.seed(from: firstMoment, asContext: true)
        #expect(duplicate == nil)
        let removed = context.redact(attached)
        #expect(removed)
        #expect(!context.canCommit)
        #expect(context.title != preview.title)

        let firstID = draft.seed(from: firstMoment)
        #expect(firstID != nil)
        #expect(draft.title == "Fix checkout retry backoff")
        #expect(draft.canCommit)
        #expect(draft.sentences(in: .goal).count == 1)
        let goalText = draft.sentences(in: .goal)[0].text
        #expect(!goalText.contains("ghp_"))
        #expect(!goalText.contains("alice@example.com"))

        // Re-seeding the exact same moment is a no-op.
        #expect(draft.seed(from: firstMoment) == nil)
        #expect(draft.sentences.count == 1)

        // Seeding a second moment keeps the title and appends under Why.
        let secondID = draft.seed(from: secondMoment)
        #expect(secondID != nil)
        #expect(draft.title == "Fix checkout retry backoff")
        #expect(draft.sentences(in: .why).count == 1)
        #expect(draft.sentences(in: .why)[0].text.contains("Payment retry timeout"))

        // Handoff prompt formatter sanitizes Task Brief v1 Markdown cleanly.
        let prompt = AgentHandoffFormatter.sanitizedPrompt(forBrief: draft.title, markdown: draft.markdown)
        #expect(prompt.text.contains("Task brief from fatfish: Fix checkout retry backoff"))
        #expect(prompt.text.contains("## Goal"))
        #expect(prompt.text.contains("## Why"))

        // The title is part of the actual handoff even though it isn't in the Markdown.
        let source = try #require(firstID)
        var withdrawn = draft
        withdrawn.redact(source)
        let corrected = AgentHandoffFormatter.sanitizedPrompt(forBrief: withdrawn.title, markdown: withdrawn.markdown)
        #expect(!corrected.text.contains(firstMoment.title))
        #expect(corrected.text.contains(secondMoment.title))
        var edited = draft
        edited.edit(source, text: "Use a different approach")
        #expect(edited.title == "Task brief")
        var deleted = draft
        deleted.delete(source)
        #expect(deleted.title == "Task brief")
        draft.title = "My own title"
        draft.redact(source)
        #expect(draft.title == "My own title")
    }
}
