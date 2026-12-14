import Foundation

/// A task the person seems to be in the middle of, recognised on this Mac from their recent
/// moments: commits, agent chats, terminals, windows, designs and documents that share an issue
/// key, a branch, a pull request, a project, a document or enough distinctive words, close enough
/// in time.
///
/// Nothing leaves the device to make one, and nothing is guessed: the title and the summary are
/// built from identifiers and labels the person's own tools showed, cleaned for egress. When the
/// evidence is thin there is no suggestion, and the caller shows recent work instead.
public struct WorkSuggestion: Identifiable, Hashable, Sendable {
    /// At most this many suggestions, most likely first.
    public static let maxSuggestions = 3
    /// At most this many moments stand for one suggestion.
    public static let maxMoments = 6
    /// Only the newest this many moments are read.
    public static let maxRecentMoments = 200

    /// Stable while the task keeps its anchor (issue, pull request, branch or project). Opaque: it
    /// holds no captured text.
    public let id: String
    /// What the task is, in a line: "ENG-142: Keep Apple Pay above the card form".
    public let title: String
    /// Where and with what, in a line: "checkout-web · 2 commits, Claude Code and Figma · last active 4 min ago".
    public let summary: String
    /// Representative moments, newest first, varied in where they came from. A moment that holds only
    /// this task comes back as it was. One that also held other work, or more items than were read,
    /// comes back as a slice of this task's items, named like any moment by its oldest item, so ids
    /// never repeat across suggestions.
    public let moments: [Moment]

    public init(id: String, title: String, summary: String, moments: [Moment]) {
        self.id = id
        self.title = title
        self.summary = summary
        self.moments = moments
    }

    /// Up to three independent tasks found in `moments`, most likely first, or none when the
    /// evidence is sparse or weak. Deterministic: the same moments and `now` give the same answer.
    public static func suggestions(from moments: [Moment], now: Date) -> [WorkSuggestion] {
        WorkSuggestionEngine(now: now).suggestions(from: moments)
    }
}
