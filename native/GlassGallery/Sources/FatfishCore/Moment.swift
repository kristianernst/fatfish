import Foundation

public struct AppIdentity: Hashable, Sendable {
    public let bundleID: String
    public let name: String

    public init(bundleID: String, name: String) {
        self.bundleID = bundleID
        self.name = name
    }
}

/// One captured thing: a window of an app at a time.
public struct MomentItem: Identifiable, Hashable, Sendable {
    public let id: String
    public let app: AppIdentity
    public let title: String
    public let capturedAt: Date

    public init(id: String, app: AppIdentity, title: String, capturedAt: Date) {
        self.id = id
        self.app = app
        self.title = title
        self.capturedAt = capturedAt
    }
}

/// A row of the timeline: what was going on, from when, in which apps. It always has an item, so it
/// always has a real time; it has no range and no count to show.
public struct Moment: Identifiable, Hashable, Sendable {
    public static let maxStackedApps = 3

    public let id: String
    public let title: String
    /// Oldest first, never empty.
    public let items: [MomentItem]
    public let startedAt: Date

    /// Nil when there is nothing to show a time for.
    public init?(id: String, title: String, items: [MomentItem]) {
        let sorted = items.sorted { $0.capturedAt < $1.capturedAt }
        guard let first = sorted.first else { return nil }
        self.id = id
        self.title = title
        self.items = sorted
        self.startedAt = first.capturedAt
    }

    /// Each app once, in the order it first appeared.
    public var apps: [AppIdentity] {
        var seen: Set<AppIdentity> = []
        return items.map(\.app).filter { seen.insert($0).inserted }
    }

    /// The icons a row stacks: the first three apps. The rest are not shown and not counted.
    public var stackedApps: [AppIdentity] { Array(apps.prefix(Self.maxStackedApps)) }

    /// Every word of `query` is in the title, an app name or an item title, ignoring case. An empty query matches.
    public func matches(_ query: String) -> Bool {
        let haystack = ([title] + items.flatMap { [$0.title, $0.app.name] }).joined(separator: "\n")
        return query.split(separator: " ").allSatisfy { haystack.localizedCaseInsensitiveContains($0) }
    }
}
