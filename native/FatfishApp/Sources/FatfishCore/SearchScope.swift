/// A source, as `fatfish` names it on the wire. A person reads `label`, never the raw value.
public enum Feeder: String, CaseIterable, Hashable, Sendable {
    case git, note, window, shell, transcript, codex, cursor

    /// The name `fatfish source` takes.
    public var cliName: String {
        switch self {
        case .note: "notes"
        case .transcript: "transcripts"
        default: rawValue
        }
    }

    public var label: String {
        switch self {
        case .git: "Git"
        case .note: "Notes"
        case .window: "Windows"
        case .shell: "Shell"
        case .transcript: "Claude Code"
        case .codex: "Codex"
        case .cursor: "Cursor"
        }
    }

    /// What turning it on reads, in a sentence a person can consent to.
    public var summary: String {
        switch self {
        case .git: "Commit messages from your repos"
        case .note: "Notes you or your agents write"
        case .window: "The text of the front window, when you press its capture shortcut"
        case .shell: "Commands from your shell history"
        case .transcript: "Prompts you typed to Claude Code"
        case .codex: "Prompts you typed to Codex"
        case .cursor: "Prompts you typed to Cursor"
        }
    }

    public var kind: ItemKind {
        switch self {
        case .window: .appshot
        case .note: .note
        case .git, .shell, .transcript, .codex, .cursor: .code
        }
    }

    /// One-shot CLI command for file-backed feeders that sync from local history/transcripts,
    /// or `nil` for event-driven sources (`git`, `note`, `window`).
    public var feedCommand: String? {
        switch self {
        case .shell: "feed-shell"
        case .transcript: "feed-transcripts"
        case .codex: "feed-codex"
        case .cursor: "feed-cursor"
        case .git, .note, .window: nil
        }
    }

    /// File-backed feeders eligible for consent-gated background sync while the app is open.
    public static let syncableFeeders: [Feeder] = [.shell, .transcript, .codex, .cursor]
}

/// What an item is, as the timeline tells them apart.
public enum ItemKind: Hashable, Sendable {
    case appshot, note, code
}

public enum SearchScope: String, CaseIterable, Identifiable, Hashable, Sendable {
    case all, appshots, notes, code, pictures

    public var id: Self { self }

    public var label: String {
        switch self {
        case .all: "All"
        case .appshots: "Windows"
        case .notes: "Notes"
        case .code: "Code"
        case .pictures: "Pictures"
        }
    }

    /// True when the scope restricts results to items stored with an image (`"has_image": true`).
    public var hasImage: Bool { self == .pictures }

    public func contains(_ kind: ItemKind) -> Bool {
        switch self {
        case .all, .pictures: true
        case .appshots: kind == .appshot
        case .notes: kind == .note
        case .code: kind == .code
        }
    }

    /// True when `item` belongs in this scope.
    public func matches(_ item: MomentItem) -> Bool {
        hasImage ? item.hasImage : contains(item.kind)
    }

    /// The feeders a query is limited to. Empty means every feeder.
    public var feeders: [Feeder] {
        self == .all || self == .pictures ? [] : Feeder.allCases.filter { contains($0.kind) }
    }
}
