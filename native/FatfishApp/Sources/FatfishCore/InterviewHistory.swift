import Foundation

/// Just enough to identify and review a task. Don't merge unrelated things
/// because the timeline displayed them in the same time bucket.
public struct InterviewHistory: Sendable {
    public let suggestions: [WorkSuggestion]
    public let recent: [Moment]

    @concurrent public static func read(from client: FatfishClient, now: Date = .now) async throws -> Self {
        let moments = try await client.interviewHistory()
        try Task.checkCancellation()
        return Self(moments: moments, now: now)
    }

    public init(moments: [Moment], now: Date) {
        var seen = Set<MomentItem.ID>()
        let items = moments.prefix(100).flatMap(\.items)
            .sorted { ($0.capturedAt, $0.id) > ($1.capturedAt, $1.id) }
            .filter { $0.nearDuplicateOf == nil && seen.insert($0.id).inserted }
        let candidates = items.prefix(200).compactMap { Moment(items: [$0]) }
        suggestions = WorkSuggestion.suggestions(from: candidates, now: now)
        recent = Array(candidates.prefix(12))
    }
}
