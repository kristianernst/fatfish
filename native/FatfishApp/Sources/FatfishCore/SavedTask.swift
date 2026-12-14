import Foundation

/// A picker entry is only a title and an exact link. It cannot be used to
/// resolve a different task that happens to have the same slug.
public struct SavedTaskEntry: Decodable, Identifiable, Sendable {
    public let title: String
    public let link: OnboardLink
    public let committedAt: String
    public var id: String { link.sessionID }

    private enum CodingKeys: CodingKey { case title, appLink, committedAt }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        title = try c.decode(String.self, forKey: .title)
        committedAt = try c.decode(String.self, forKey: .committedAt)
        let raw = try c.decode(String.self, forKey: .appLink)
        guard !title.isEmpty, title.count <= 110, let url = URL(string: raw),
              let link = OnboardLink(url), link.string == raw else { throw FatfishError.unreadable }
        self.link = link
    }
}

/// Read-only. The approved text and retained frame references are returned
/// without ever opening a recorder, reading temporary turns or creating a draft.
public struct SavedTask: Decodable, Equatable, Sendable {
    public struct Frame: Decodable, Identifiable, Equatable, Sendable {
        public let seq: Int64
        public let caption: String
        public let width: Int
        public let height: Int
        public var id: Int64 { seq }
    }

    public let link: OnboardLink
    public let brief: String
    public let frames: [Frame]
    public let sections: [Section]

    public struct Section: Equatable, Sendable {
        public let heading: String?
        public let text: String
    }

    /// Hide only the template's empty sections. Preserve all free text, unknown
    /// headings and mixed sections. The exact approved brief stays available for copy.
    static func sections(in text: String) -> [Section] {
        var result: [Section] = []
        var heading: String?
        var lines: [String] = []
        func appendSection() {
            let body = lines.joined(separator: "\n").trimmingCharacters(in: .newlines)
            if let heading {
                switch (heading, body) {
                case ("Why", "- None specified."), ("Goal", "- None specified."),
                     ("Decisions", "- None specified."), ("Do not touch", "- None specified."),
                     ("Anchors", "- None."), ("Open questions", "- None."): return
                default: break
                }
            }
            if heading != nil || !body.isEmpty {
                result.append(Section(heading: heading, text: body))
            }
        }
        for line in text.components(separatedBy: "\n") {
            if line.hasPrefix("## "), line.count > 3 {
                appendSection()
                // Render highly fragmented Markdown in one selectable text view.
                if result.count >= 32 { return [] }
                lines.removeAll(keepingCapacity: true)
                heading = String(line.dropFirst(3))
            } else {
                lines.append(line)
            }
        }
        appendSection()
        return result.contains(where: { $0.heading != nil }) ? result : []
    }

    private enum CodingKeys: CodingKey { case status, slug, sessionUuid, appLink, brief, frameRefs }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let slug = try c.decode(String.self, forKey: .slug)
        let session = try c.decode(String.self, forKey: .sessionUuid)
        guard try c.decode(String.self, forKey: .status) == "committed",
              let exact = OnboardLink(slug: slug, sessionID: session), exact.sessionID == session,
              try c.decode(String.self, forKey: .appLink) == exact.string else { throw FatfishError.unreadable }
        link = exact
        brief = try c.decode(String.self, forKey: .brief)
        frames = try c.decode([Frame].self, forKey: .frameRefs)
        guard !brief.isEmpty, brief.utf8.count <= TaskBrief.maxBriefBytes, !brief.contains("\0"),
              frames.count <= 64, Set(frames.map(\.seq)).count == frames.count,
              frames.allSatisfy({ $0.seq > 0 && $0.caption.count <= 256 && $0.height > 0
                  && $0.width > 0 && $0.width <= 8_000_000 / $0.height }) else { throw FatfishError.unreadable }
        sections = Self.sections(in: brief)
    }
}
