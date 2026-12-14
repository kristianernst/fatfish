import Foundation

/// One captured keyframe the brief can point at. The pixels stay with whoever captured them; this
/// is what the brief knows about the frame.
public struct EvidenceFrame: Identifiable, Hashable, Sendable {
    /// When it was captured, in milliseconds: how `fatfish onboard record` is told which frame.
    public let tsMs: Int64
    public let app: String
    public let windowTitle: String
    public fileprivate(set) var isPinned = false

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
        /// Explicit freeform notes are context, not answers to unseen questions.
        case notes = "Walkthrough notes"

        public static let interview = allCases.filter { $0 != .notes }
    }

    public var title: String {
        didSet { titleSource = nil }
    }
    /// A handoff title derived from recent work must follow the sentence that supplied it.
    private var titleSource: BriefSentence.ID?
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

    /// compact.rs MAX_BRIEF_BYTES: the ceiling enforced by `fatfish onboard brief`.
    public static let maxBriefBytes = 32 * 1024

    /// The confirmed sentences as Task Brief v1 Markdown (`Goal`, `Why`, `Decisions`,
    /// `Do not touch`, `Open questions`, `Anchors`), matching `validate_task_brief_v1`.
    /// Empty when nothing is confirmed. A guess or a redacted sentence is never in it.
    public var markdown: String { markdown(anchors: []) }

    /// Builds Task Brief v1 Markdown with optional session anchors (repo, branch, dirty files)
    /// alongside captured evidence provenance. Returns empty when `!canCommit`.
    public func markdown(anchors: [String]) -> String {
        guard canCommit else { return "" }
        func confirmed(_ section: Section, fallback: String) -> String {
            let kept = sentences(in: section).filter { $0.state == .confirmed }.map(\.text)
            return kept.isEmpty ? fallback : kept.joined(separator: " ")
        }
        var seen: Set<String> = []
        var anchorLines: [String] = []
        for raw in anchors + evidence.map(\.provenance) {
            let clean = String(decoding: raw.utf8, as: UTF8.self)
                .replacingOccurrences(of: "\0", with: "")
                .replacingOccurrences(of: "\r", with: " ")
                .replacingOccurrences(of: "\n", with: " ")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard !clean.isEmpty, seen.insert(clean).inserted else { continue }
            anchorLines.append("- \(clean)")
        }
        let anchorBody = anchorLines.isEmpty ? "- None." : anchorLines.joined(separator: "\n")
        var sections = [
            "## Goal\n\(confirmed(.goal, fallback: "- None specified."))",
            "## Why\n\(confirmed(.why, fallback: "- None specified."))",
            "## Decisions\n\(confirmed(.doneWhen, fallback: "- None specified."))",
            "## Do not touch\n\(confirmed(.doNotTouch, fallback: "- None specified."))",
            "## Open questions\n\(confirmed(.openQuestions, fallback: "- None."))",
        ]
        let notes = sentences(in: .notes).filter { $0.state == .confirmed }.map { "- " + $0.text }
        if !notes.isEmpty { sections.append("## Walkthrough notes\n" + notes.joined(separator: "\n")) }
        sections.append("## Anchors\n\(anchorBody)")
        return sections.joined(separator: "\n\n")
    }

    /// Mirrors `compact.rs::validate_task_brief_v1`. Returns `nil` when valid, or the
    /// rejection reason string when invalid.
    public static func validateV1(_ markdown: String) -> String? {
        let trimmed = markdown.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return "brief_empty" }
        if trimmed.utf8.count > maxBriefBytes { return "brief_too_large" }
        var sections: [String: [String]] = [:]
        var current: String?
        for line in trimmed.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let s = line.trimmingCharacters(in: .whitespaces)
            if let heading = parseSectionHeading(s) {
                current = heading
                sections[heading, default: []] += []
            } else if let cur = current, !s.isEmpty {
                sections[cur, default: []].append(s)
            }
        }
        func hasNonEmpty(_ key: String) -> Bool {
            sections[key]?.contains { !$0.trimmingCharacters(in: .whitespaces).isEmpty } == true
        }
        let required: [(String, Bool)] = [
            ("goal", hasNonEmpty("goal")),
            ("why", hasNonEmpty("why")),
            ("decisions", hasNonEmpty("decisions")),
            ("constraints", hasNonEmpty("constraints") || hasNonEmpty("do not touch")),
            ("open questions", hasNonEmpty("open questions")),
            ("anchors", hasNonEmpty("anchors")),
        ]
        for (name, ok) in required where !ok {
            return "brief_missing_section:\(name)"
        }
        return nil
    }

    private static func parseSectionHeading(_ line: String) -> String? {
        let stripped: String
        if line.hasPrefix("#") {
            stripped = String(line.drop { $0 == "#" }).trimmingCharacters(in: .whitespaces)
        } else if line.hasPrefix("**"), line.hasSuffix("**"), line.count >= 4 {
            stripped = String(line.dropFirst(2).dropLast(2)).trimmingCharacters(in: .whitespaces)
        } else {
            return nil
        }
        let normalized = stripped.replacingOccurrences(of: #":+$"#, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespaces)
            .lowercased()
        switch normalized {
        case "goal", "why", "decisions", "constraints", "do not touch", "open questions", "walkthrough notes", "anchors":
            return normalized
        default:
            if normalized.hasPrefix("constraints") || normalized.hasPrefix("do not touch") {
                return "constraints"
            }
            if normalized.hasPrefix("open question") {
                return "open questions"
            }
            return nil
        }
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

    /// Seeds the brief with a sanitized, user-confirmed context sentence drawn from a recent timeline moment.
    /// Sets the brief title if it is still blank or the default `"Task brief"`, and skips duplicates.
    @discardableResult
    public mutating func seed(from moment: Moment, asContext: Bool = false) -> BriefSentence.ID? {
        guard let excerpt = Self.excerpt(from: moment),
            !sentences.contains(where: { $0.state != .redacted && $0.text == excerpt.text }) else { return nil }
        let target: Section = asContext ? .notes : (sentences(in: .goal).contains { $0.state != .redacted } ? .why : .goal)
        guard let id = add(excerpt.text, to: target, state: .confirmed) else { return nil }
        let currentTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if currentTitle.isEmpty || currentTitle == "Task brief" {
            title = excerpt.title
            titleSource = id
        }
        return id
    }

    /// Use the same sanitized text in the picker and in the brief. Selecting
    /// material for background never answers a question about intent.
    public static func excerpt(from moment: Moment) -> (title: String, text: String)? {
        let cleanTitle = moment.title
            .replacingOccurrences(of: "\r", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanTitle.isEmpty else { return nil }

        let sanitizedTitle = ContextEgressSanitizer.sanitize(cleanTitle).text
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sanitizedTitle.isEmpty else { return nil }
        let title = String(sanitizedTitle.prefix(180))

        let appLabel = moment.items.first?.appFilterDisplayName.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let firstExcerpt: String? = moment.items.first.flatMap { item in
            let firstLine = item.body
                .split(whereSeparator: \.isNewline)
                .map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }
                .first { !$0.isEmpty && $0.caseInsensitiveCompare(cleanTitle) != .orderedSame }
            guard let firstLine else { return nil }
            let clean = ContextEgressSanitizer.sanitize(firstLine).text
            let clipped = clean.count > 140 ? String(clean.prefix(139)) + "…" : clean
            return clipped
        }

        let rawSentence: String
        if !appLabel.isEmpty, let firstExcerpt {
            rawSentence = "From \(appLabel): \(title) (\(firstExcerpt))"
        } else if !appLabel.isEmpty {
            rawSentence = "From \(appLabel): \(title)"
        } else {
            rawSentence = title
        }

        let sanitizedSentence = ContextEgressSanitizer.sanitize(rawSentence).text
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sanitizedSentence.isEmpty else { return nil }
        return (title, sanitizedSentence)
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
        if id == titleSource { title = "Task brief" }
        return true
    }

    private mutating func set(_ id: BriefSentence.ID, _ change: (inout BriefSentence) -> Void) -> Bool {
        guard let index = sentences.firstIndex(where: { $0.id == id }) else { return false }
        let previous = sentences[index].text
        change(&sentences[index])
        if id == titleSource, sentences[index].state != .confirmed || sentences[index].text != previous {
            title = "Task brief"
        }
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
