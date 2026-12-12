import Foundation

public struct AppIdentity: Hashable, Sendable {
    public let name: String
    /// Known for a window captured just now. The journal keeps the name only.
    public let bundleID: String?

    public init(name: String, bundleID: String? = nil) {
        self.name = name
        self.bundleID = bundleID
    }
}

/// One stored thing: a window, a note or a piece of code work, at a real time.
public struct MomentItem: Identifiable, Hashable, Sendable {
    public let id: String
    public let kind: ItemKind
    /// Which capture source stored this item, when known (`git`, `shell`, `transcript`, `codex`, `cursor`, `note`, `window`).
    public let feeder: Feeder?
    /// The app a window belonged to. For a note or code, what stored it.
    public let app: AppIdentity
    /// The repo folder a commit or a note belongs to.
    public let place: String?
    public let title: String
    public let body: String
    public let capturedAt: Date
    public let hasImage: Bool
    /// The item ID this item is a visual near-duplicate of, if the journal reported one.
    public let nearDuplicateOf: String?

    public init(
        id: String, kind: ItemKind, app: AppIdentity, place: String? = nil, title: String, body: String = "",
        capturedAt: Date, hasImage: Bool = false, nearDuplicateOf: String? = nil, feeder: Feeder? = nil
    ) {
        self.id = id
        self.kind = kind
        self.feeder = feeder
        self.app = app
        self.place = place
        self.title = title
        self.body = body
        self.capturedAt = capturedAt
        self.hasImage = hasImage
        self.nearDuplicateOf = nearDuplicateOf
    }

    /// Distinct identity used to deduplicate stacked icons on a timeline row.
    var stackKey: String {
        switch kind {
        case .appshot: "app \(app.name)"
        case .note: "note"
        case .code: "code \(feeder?.rawValue ?? app.name)"
        }
    }
}

/// A row of the timeline: what was going on, from when, in which apps. It always has an item, so it
/// always has a real time. It has no range and no count to show.
public struct Moment: Identifiable, Hashable, Sendable {
    public static let maxStackedApps = 3

    public let id: String
    public let title: String
    /// Newest first, never empty.
    public let items: [MomentItem]
    public let startedAt: Date

    /// Nil when there is nothing to show a time for. Without an `id` the oldest item names the
    /// moment, so it keeps its identity while newer items join it. Without a `title` the newest
    /// window names it, else the newest item.
    public init?(id: String? = nil, title: String? = nil, items: [MomentItem], startedAt: Date? = nil) {
        let sorted = items.sorted { ($0.capturedAt, $0.id) > ($1.capturedAt, $1.id) }
        guard let newest = sorted.first, let oldest = sorted.last else { return nil }
        self.id = id ?? oldest.id
        self.title = title ?? (
            sorted.first { $0.kind == .appshot }
                ?? sorted.first { $0.agentReply == nil }
                ?? newest
        ).title
        self.items = sorted
        self.startedAt = startedAt ?? oldest.capturedAt
    }

    /// The icons a row stacks: one item per app, then one per distinct source, three at most.
    /// The rest are not shown and not counted.
    public var leadItems: [MomentItem] {
        var seen: Set<String> = []
        let windowsFirst = items.filter { $0.kind == .appshot } + items.filter { $0.kind != .appshot }
        return Array(windowsFirst.filter { seen.insert($0.stackKey).inserted }.prefix(Self.maxStackedApps))
    }
}

public struct MomentDaySection: Identifiable, Hashable, Sendable {
    /// The start of the day, in the calendar that made the section.
    public let day: Date
    /// Newest first.
    public let moments: [Moment]

    public var id: Date { day }

    /// One section per day a moment started on, newest day first.
    public static func sections(of moments: [Moment], calendar: Calendar) -> [MomentDaySection] {
        Dictionary(grouping: moments) { calendar.startOfDay(for: $0.startedAt) }
            .map { MomentDaySection(day: $0.key, moments: $0.value.sorted { ($0.startedAt, $0.id) > ($1.startedAt, $1.id) }) }
            .sorted { $0.day > $1.day }
    }

    public func title(now: Date, calendar: Calendar) -> String { Self.title(of: day, now: now, calendar: calendar) }

    /// "Today", "Yesterday", or the month and the day: "Dec 5".
    public static func title(of day: Date, now: Date, calendar: Calendar) -> String {
        if calendar.isDate(day, inSameDayAs: now) { return "Today" }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: now), calendar.isDate(day, inSameDayAs: yesterday) {
            return "Yesterday"
        }
        let parts = calendar.dateComponents([.month, .day], from: day)
        return "\(calendar.shortMonthSymbols[(parts.month ?? 1) - 1]) \(parts.day ?? 1)"
    }
}

extension MomentItem {
    /// Where the item came from, in a person's words, for the quiet line under it: the app a window
    /// was in, or the folder a commit or note belongs to. Never the name of the source that stored it.
    public var provenance: String? {
        kind == .appshot ? (app.name == Feeder.window.label ? nil : app.name) : place
    }
}
