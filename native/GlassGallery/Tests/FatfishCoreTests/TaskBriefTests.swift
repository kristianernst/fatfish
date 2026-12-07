import Testing

@testable import FatfishCore

struct TaskBriefTests {
    var draft = TaskBriefDraft(title: "Brief", sentences: [
        BriefSentence(id: "1", text: "Checked.", provenance: .confirmed),
        BriefSentence(id: "2", text: "Guessed.", provenance: .unconfirmed),
        BriefSentence(id: "3", text: "Also checked.", provenance: .confirmed),
    ])

    @Test func `an unconfirmed sentence never leaves the draft`() {
        #expect(draft.confirmedProse == "Checked. Also checked.")
        #expect(!draft.isReady)
    }

    @Test mutating func `confirming a sentence puts it in the prose, in place`() {
        let confirmed = draft.confirm("2")
        #expect(confirmed)
        #expect(draft.confirmedProse == "Checked. Guessed. Also checked.")
        #expect(draft.unconfirmed.isEmpty)
        #expect(draft.isReady)
    }

    @Test mutating func `discarding the last unconfirmed sentence makes the brief ready without it`() {
        let discarded = draft.discard("2")
        #expect(discarded)
        #expect(draft.sentences.map(\.id) == ["1", "3"])
        #expect(draft.confirmedProse == "Checked. Also checked.")
        #expect(draft.isReady)
    }

    @Test mutating func `an unknown id changes nothing`() {
        let before = draft
        let confirmed = draft.confirm("missing")
        let discarded = draft.discard("missing")
        #expect(!confirmed && !discarded)
        #expect(draft == before)
    }

    @Test func `an empty brief is not ready`() {
        let empty = TaskBriefDraft(title: "Brief", sentences: [])
        #expect(!empty.isReady)
        #expect(empty.confirmedProse.isEmpty)
    }

    @Test func `a brief of guesses alone hands over nothing`() {
        let guesses = TaskBriefDraft(title: "Brief", sentences: [BriefSentence(id: "1", text: "Guessed.", provenance: .unconfirmed)])
        #expect(guesses.confirmedProse.isEmpty)
        #expect(!guesses.isReady)
    }
}
