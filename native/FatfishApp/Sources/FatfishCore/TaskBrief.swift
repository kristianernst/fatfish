import Foundation

/// One captured keyframe the brief can point at. The pixels stay with whoever captured them; this
/// is what the brief knows about the frame.
public struct EvidenceFrame: Identifiable, Hashable, Sendable {
    /// When it was captured, in milliseconds: how `fatfish onboard record` is told which frame.
    public let tsMs: Int64
    public let app: String
    public let windowTitle: String
    public fileprivate(set) var isPinned = false
    public fileprivate(set) var isMasked = false

    public var id: Int64 { tsMs }

    public init(tsMs: Int64, app: String, windowTitle: String) {
        self.tsMs = tsMs
        self.app = app
        self.windowTitle = windowTitle
    }

    /// "Design · Checkout redesign": where a sentence came from, for the person.
    public var provenance: String { windowTitle.isEmpty ? app : "\(app) · \(windowTitle)" }
}

/// One sentence of a brief, and whether the person has stood behind it.
public struct BriefSentence: Identifiable, Hashable, Sendable {
    public enum State: Hashable, Sendable {
        /// The person wrote or accepted it.
        case confirmed
        /// Drawn from what was captured or heard; nobody has checked it.
        case inferred
        /// The person took it out. It stays in the draft, struck, and never leaves it.
        case redacted
    }

    public let id: String
    public let section: TaskBrief.Section
    public fileprivate(set) var text: String
    public fileprivate(set) var state: State
    /// The frame it was drawn from, if any.
    public fileprivate(set) var evidence: EvidenceFrame.ID?

    public init(id: String, section: TaskBrief.Section, text: String, state: State, evidence: EvidenceFrame.ID? = nil) {
        self.id = id
        self.section = section
        self.text = text
        self.state = state
        self.evidence = evidence
    }
}

/// The living brief `/onboard` hands to an agent. Only what the person confirmed ever leaves it.
public struct TaskBrief: Hashable, Sendable {
    public enum Section: String, CaseIterable, Hashable, Sendable {
        case goal = "Goal"
        case why = "Why"
        case doneWhen = "Done when"
        case doNotTouch = "Do not touch"
        case openQuestions = "Open questions"
    }

    public var title: String
    public private(set) var sentences: [BriefSentence]
    /// Oldest first.
    public private(set) var evidence: [EvidenceFrame]
    private var added = 0

    public init(title: String, sentences: [BriefSentence] = [], evidence: [EvidenceFrame] = []) {
        self.title = title
        self.sentences = sentences
        self.evidence = evidence
    }

    public func sentences(in section: Section) -> [BriefSentence] { sentences.filter { $0.section == section } }

    public func frame(_ id: EvidenceFrame.ID?) -> EvidenceFrame? { evidence.first { $0.id == id } }

    /// There is something to hand over: at least one sentence the person stands behind.
    public var canCommit: Bool { sentences.contains { $0.state == .confirmed } }

    /// A guess is still waiting. Committing leaves it out.
    public var hasGuesses: Bool { sentences.contains { $0.state == .inferred } }

    /// The confirmed sentences as Markdown, a heading per section that has any. A guess or a
    /// redacted sentence is never in it.
    public var markdown: String {
        Section.allCases.compactMap { section in
            let confirmed = sentences(in: section).filter { $0.state == .confirmed }.map(\.text)
            return confirmed.isEmpty ? nil : "## \(section.rawValue)\n\(confirmed.joined(separator: " "))"
        }
        .joined(separator: "\n\n")
    }

    // MARK: Sentences

    /// Adds a sentence at the end of its section. Whitespace alone adds nothing.
    @discardableResult
    public mutating func add(_ text: String, to section: Section, state: BriefSentence.State, evidence: EvidenceFrame.ID? = nil) -> BriefSentence.ID? {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return nil }
        added += 1
        let sentence = BriefSentence(id: "added-\(added)", section: section, text: text, state: state, evidence: frame(evidence)?.id)
        let after = sentences.lastIndex { $0.section == section }.map { $0 + 1 }
            ?? sentences.firstIndex { Section.allCases.firstIndex(of: $0.section)! > Section.allCases.firstIndex(of: section)! }
            ?? sentences.count
        sentences.insert(sentence, at: after)
        return sentence.id
    }

    /// Returns false when no sentence has that id.
    @discardableResult
    public mutating func confirm(_ id: BriefSentence.ID) -> Bool { set(id) { $0.state = .confirmed } }

    @discardableResult
    public mutating func redact(_ id: BriefSentence.ID) -> Bool { set(id) { $0.state = .redacted } }

    /// The person's own words replace the sentence, so it is confirmed. Emptying it redacts it.
    @discardableResult
    public mutating func edit(_ id: BriefSentence.ID, text: String) -> Bool {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return set(id) { sentence in
            if text.isEmpty {
                sentence.state = .redacted
            } else {
                sentence.text = text
                sentence.state = .confirmed
            }
        }
    }

    /// Takes the sentence out of the draft altogether, words and all: what a secret gets.
    @discardableResult
    public mutating func delete(_ id: BriefSentence.ID) -> Bool {
        guard let index = sentences.firstIndex(where: { $0.id == id }) else { return false }
        sentences.remove(at: index)
        return true
    }

    private mutating func set(_ id: BriefSentence.ID, _ change: (inout BriefSentence) -> Void) -> Bool {
        guard let index = sentences.firstIndex(where: { $0.id == id }) else { return false }
        change(&sentences[index])
        return true
    }

    // MARK: Evidence

    /// Keeps the newest `limit` frames. A pinned frame is never the one dropped.
    public mutating func capture(_ frame: EvidenceFrame, limit: Int = 12) {
        guard !evidence.contains(where: { $0.id == frame.id }) else { return }
        evidence.append(frame)
        while evidence.count > limit, let oldest = evidence.firstIndex(where: { !$0.isPinned }) {
            remove(evidence[oldest].id)
        }
    }

    @discardableResult
    public mutating func pin(_ id: EvidenceFrame.ID) -> Bool { setFrame(id) { $0.isPinned = true } }

    /// Masks the frame's pixels in the draft. The caller decides whether there is a real mask behind it.
    @discardableResult
    public mutating func mask(_ id: EvidenceFrame.ID) -> Bool { setFrame(id) { $0.isMasked = true } }

    /// Takes the frame out. A sentence drawn from it keeps its words and loses its source.
    @discardableResult
    public mutating func remove(_ id: EvidenceFrame.ID) -> Bool {
        guard let index = evidence.firstIndex(where: { $0.id == id }) else { return false }
        evidence.remove(at: index)
        for index in sentences.indices where sentences[index].evidence == id { sentences[index].evidence = nil }
        return true
    }

    private mutating func setFrame(_ id: EvidenceFrame.ID, _ change: (inout EvidenceFrame) -> Void) -> Bool {
        guard let index = evidence.firstIndex(where: { $0.id == id }) else { return false }
        change(&evidence[index])
        return true
    }
}
