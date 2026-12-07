import Foundation

/// One sentence of a brief, and whether the person has stood behind it.
public struct BriefSentence: Identifiable, Hashable, Sendable {
    public enum Provenance: Hashable, Sendable {
        /// The person wrote or accepted it.
        case confirmed
        /// Drawn from captured moments; nobody has checked it.
        case unconfirmed
    }

    public let id: String
    public let text: String
    public private(set) var provenance: Provenance

    public init(id: String, text: String, provenance: Provenance) {
        self.id = id
        self.text = text
        self.provenance = provenance
    }

    fileprivate mutating func confirm() { provenance = .confirmed }
}

/// The living brief `/onboard` hands to an agent. Only what the person confirmed ever leaves it.
public struct TaskBriefDraft: Hashable, Sendable {
    public var title: String
    public private(set) var sentences: [BriefSentence]

    public init(title: String, sentences: [BriefSentence]) {
        self.title = title
        self.sentences = sentences
    }

    public var unconfirmed: [BriefSentence] { sentences.filter { $0.provenance == .unconfirmed } }

    /// Ready to hand over: something is confirmed and nothing is still waiting.
    public var isReady: Bool { !sentences.isEmpty && unconfirmed.isEmpty }

    /// The confirmed sentences as prose, in order. An unconfirmed sentence is never in it.
    public var confirmedProse: String {
        sentences.filter { $0.provenance == .confirmed }.map(\.text).joined(separator: " ")
    }

    /// Returns false when no sentence has that id.
    @discardableResult
    public mutating func confirm(_ id: BriefSentence.ID) -> Bool {
        guard let index = sentences.firstIndex(where: { $0.id == id }) else { return false }
        sentences[index].confirm()
        return true
    }

    /// Drops a sentence the person does not stand behind. Returns false when no sentence has that id.
    @discardableResult
    public mutating func discard(_ id: BriefSentence.ID) -> Bool {
        guard let index = sentences.firstIndex(where: { $0.id == id }) else { return false }
        sentences.remove(at: index)
        return true
    }
}
