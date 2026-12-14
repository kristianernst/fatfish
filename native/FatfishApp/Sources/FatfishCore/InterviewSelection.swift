import Foundation
import InterviewProtocol

/// A snapshot for the approval sheet. No raw speech, OCR dump, agent text,
/// suggestions, guessed intent or unsubmitted edits are brought in implicitly.
public struct InterviewSelection: Equatable, Sendable {
    public struct Picture: Equatable, Sendable {
        public let sequence: Int64
        public let timestamp: Int64
    }

    public let text: String
    public let stepID: String?
    public let picture: Picture?

    public init(brief: TaskBrief, review: WalkthroughReview?, selectedStep: String?) {
        let step = review?.steps.first(where: { $0.id == selectedStep }) ?? review?.steps.first
        stepID = step?.id
        if let reference = step?.reference, let timestamp = review?.timestamp(for: reference) {
            picture = Picture(sequence: reference, timestamp: timestamp)
        } else {
            picture = nil
        }
        // Keep the action in view even with a long brief. Remove sensitive text
        // before any truncation so a partial token is never made visible.
        var parts: [String] = []
        if let step {
            let action = Self.clean(step.observation)
            if !action.isEmpty { parts.append("Selected step — " + String(action.prefix(180))) }
        }
        let sentences = brief.sentences.filter { $0.state == .confirmed }
        for item in sentences {
            let body = Self.clean(item.text)
            if !body.isEmpty { parts.append(item.section.rawValue + " — " + String(body.prefix(460))) }
            if parts.count == 6 { break }
        }
        let input = Self.clean(parts.joined(separator: "\n"))
        // Clip on a character boundary, with a second byte limit for composed text.
        var bytes = 0
        text = String(input.prefix(1_200).prefix { character in
            bytes += character.utf8.count
            return bytes <= InterviewPreview.maxTextBytes
        })
    }

    public static func clean(_ input: String) -> String {
        let printable = String(input.unicodeScalars.filter {
            !$0.properties.isBidiControl && (!CharacterSet.controlCharacters.contains($0) || $0 == "\n" || $0 == "\t")
        })
        return ContextEgressSanitizer.sanitize(printable).text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// The app can display the cleaned copy and ask again if a person's edit
    /// contained a secret. Never silently send a different string from the one in view.
    public static func approved(text: String, picture: Data?) -> InterviewPreview? {
        let preview = InterviewPreview(text: text, picture: picture)
        guard preview.valid, clean(text) == text else { return nil }
        return preview
    }
}
