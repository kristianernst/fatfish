import Foundation

/// Identifies a capturable app or source for multi-select timeline filtering in Liquid Glass menus.
public struct AppFilterOption: Identifiable, Hashable, Sendable {
    public enum Group: String, CaseIterable, Sendable {
        case recent = "Recent"
        case agents = "Coding agents"
        case apps = "Apps & sources"
    }

    /// Canonical lowercase filter key (`MomentItem.appFilterKey`).
    public let id: String
    public let name: String
    public let bundleID: String?
    public let glyph: SupportedAppGlyph?
    public let category: String?
    public let group: Group
    public let itemCount: Int
    public let latestCapturedAt: Date

    public init(
        id: String,
        name: String,
        bundleID: String? = nil,
        glyph: SupportedAppGlyph? = nil,
        category: String? = nil,
        group: Group,
        itemCount: Int,
        latestCapturedAt: Date
    ) {
        self.id = id
        self.name = name
        self.bundleID = bundleID
        self.glyph = glyph
        self.category = category
        self.group = group
        self.itemCount = itemCount
        self.latestCapturedAt = latestCapturedAt
    }

    /// Builds a grouped catalog of distinct apps and capture sources present across `sections`.
    public static func catalog(from sections: [MomentDaySection]) -> [AppFilterOption] {
        struct Accumulator {
            var name: String
            var bundleID: String?
            var glyph: SupportedAppGlyph?
            var count: Int
            var latest: Date
        }

        var buckets: [String: Accumulator] = [:]
        for section in sections {
            for moment in section.moments {
                for item in moment.items {
                    let key = item.appFilterKey
                    guard !key.isEmpty else { continue }
                    let displayName = item.appFilterDisplayName
                    let glyph = item.resolvedGlyph
                    if var existing = buckets[key] {
                        existing.count += 1
                        if item.capturedAt > existing.latest {
                            existing.latest = item.capturedAt
                        }
                        if existing.bundleID == nil, let bundleID = item.app.bundleID {
                            existing.bundleID = bundleID
                        }
                        if existing.glyph == nil, let glyph {
                            existing.glyph = glyph
                        }
                        buckets[key] = existing
                    } else {
                        buckets[key] = Accumulator(
                            name: displayName,
                            bundleID: item.app.bundleID,
                            glyph: glyph,
                            count: 1,
                            latest: item.capturedAt
                        )
                    }
                }
            }
        }

        let sortedByRecency = buckets.sorted { lhs, rhs in
            if lhs.value.latest != rhs.value.latest {
                return lhs.value.latest > rhs.value.latest
            }
            return lhs.value.name.localizedCaseInsensitiveCompare(rhs.value.name) == .orderedAscending
        }

        let recentKeys = Set(sortedByRecency.prefix(4).map(\.key))
        return sortedByRecency.map { key, acc in
            let category = Self.categoryLabel(for: acc.glyph)
            let group: Group
            if recentKeys.contains(key) {
                group = .recent
            } else if Self.isCodingAgent(acc.glyph) {
                group = .agents
            } else {
                group = .apps
            }
            return AppFilterOption(
                id: key,
                name: acc.name,
                bundleID: acc.bundleID,
                glyph: acc.glyph,
                category: category,
                group: group,
                itemCount: acc.count,
                latestCapturedAt: acc.latest
            )
        }
    }

    /// Filters options case-insensitively by name or category tag.
    public static func filtered(_ options: [AppFilterOption], by query: String) -> [AppFilterOption] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return options }
        let needles = trimmed.split(whereSeparator: \.isWhitespace).map { $0.lowercased() }
        return options.filter { option in
            let haystack = [option.name, option.category ?? "", option.id]
                .joined(separator: " ")
                .lowercased()
            return needles.allSatisfy { haystack.contains($0) }
        }
    }

    /// Groups options into display order (`Recent`, `Coding agents`, `Apps & sources`), omitting empty groups.
    public static func grouped(_ options: [AppFilterOption]) -> [(group: Group, options: [AppFilterOption])] {
        Group.allCases.compactMap { group in
            let matching = options.filter { $0.group == group }
            return matching.isEmpty ? nil : (group, matching)
        }
    }

    private static func isCodingAgent(_ glyph: SupportedAppGlyph?) -> Bool {
        guard let glyph else { return false }
        switch glyph {
        case .claude, .codex, .cursor, .gemini, .perplexity, .t3code, .conductor, .aider, .opencode, .copilot, .goose, .amp:
            return true
        default:
            return false
        }
    }

    private static func categoryLabel(for glyph: SupportedAppGlyph?) -> String? {
        guard let glyph else { return nil }
        switch glyph {
        case .claude, .codex, .cursor, .gemini, .perplexity, .t3code, .conductor, .aider, .opencode, .copilot, .goose, .amp:
            return "Agent"
        case .vscode, .vscodium, .zed, .windsurf, .antigravity, .kiro, .xcode, .sublime, .editor:
            return "Editor"
        case .terminal, .ghostty, .iterm, .warp, .wezterm, .kitty, .alacritty, .shell:
            return "Terminal"
        case .safari, .chrome, .arc, .dia, .brave, .firefox, .edge, .duckduckgo, .zen, .browser:
            return "Browser"
        case .figma, .design:
            return "Design"
        case .obsidian, .notion, .bear, .document, .preview, .note:
            return "Docs"
        case .linear:
            return "Issues"
        case .slack, .discord, .messages, .telegram, .whatsapp, .signal, .element, .chat:
            return "Chat"
        case .mail, .superhuman, .thunderbird:
            return "Mail"
        case .git:
            return "Git"
        case .window:
            return "Window"
        case .finder:
            return "System"
        }
    }
}

extension MomentItem {
    /// Stable lowercase key identifying this item's app or source for multi-select filtering.
    public var appFilterKey: String {
        appFilterDisplayName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    /// Human-readable app/source label shown in filter submenus and active filter chips.
    public var appFilterDisplayName: String {
        switch kind {
        case .appshot:
            return app.name
        case .note:
            return Feeder.note.label
        case .code:
            if let feeder {
                return feeder.label
            }
            return app.name
        }
    }

    /// Best-match canonical glyph for this item.
    public var resolvedGlyph: SupportedAppGlyph? {
        switch kind {
        case .appshot:
            return SupportedApps.glyph(forAppName: app.name, bundleID: app.bundleID)
        case .note:
            return .note
        case .code:
            if let feeder {
                return SupportedApps.glyph(for: feeder)
            }
            return SupportedApps.glyph(forAppName: app.name, bundleID: app.bundleID)
        }
    }
}

/// Pure multi-app timeline filter preserving day section ordering and omitting empty days.
public enum MomentFilter {
    public static func apply(
        sections: [MomentDaySection],
        selectedAppKeys: Set<String>
    ) -> [MomentDaySection] {
        guard !selectedAppKeys.isEmpty else { return sections }
        return sections.compactMap { section in
            let matching = section.moments.filter { moment in
                moment.items.contains { selectedAppKeys.contains($0.appFilterKey) }
            }
            return matching.isEmpty ? nil : MomentDaySection(day: section.day, moments: matching)
        }
    }
}

/// Pure clipboard & export helpers for right-click actions on captures and moments.
public enum ItemClipboardFormatter {
    private static let ocrHeading = "## Visible screen text"

    /// Extracts only the on-device OCR text beneath `## Visible screen text`, or `nil` if absent/empty.
    public static func visibleScreenText(from rawText: String) -> String? {
        let normalized = rawText.replacingOccurrences(of: "\r\n", with: "\n")
        let prefix = ocrHeading + "\n"
        if normalized.hasPrefix(prefix) {
            let trimmed = String(normalized.dropFirst(prefix.count)).trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }
        let marker = "\n" + prefix
        if let range = normalized.range(of: marker) {
            let trimmed = String(normalized[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }
        return nil
    }

    /// Formats one capture/item as clean, shareable Markdown.
    public static func markdown(
        for item: MomentItem,
        fullText: String,
        timestamp: String
    ) -> String {
        var lines: [String] = ["## \(item.title)"]
        var meta: [String] = [item.appFilterDisplayName]
        if let provenance = item.provenance,
            provenance.caseInsensitiveCompare(item.appFilterDisplayName) != .orderedSame
        {
            meta.append(provenance)
        }
        if !timestamp.isEmpty {
            meta.append(timestamp)
        }
        lines.append("_\(meta.joined(separator: " · "))_")
        let body = fullText.trimmingCharacters(in: .whitespacesAndNewlines)
        if !body.isEmpty {
            lines.append("")
            lines.append(body)
        }
        return lines.joined(separator: "\n")
    }

    /// Formats a whole moment (title, time, and each item) as clean Markdown.
    public static func markdown(
        for moment: Moment,
        fullTexts: [MomentItem.ID: String],
        timestamp: String
    ) -> String {
        var blocks: [String] = ["# \(moment.title)"]
        if !timestamp.isEmpty {
            blocks.append("_\(timestamp)_")
        }
        for item in moment.items {
            let raw = fullTexts[item.id] ?? item.body
            let body = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            var entryLines = ["### \(item.title) (\(item.appFilterDisplayName))"]
            if !body.isEmpty {
                entryLines.append("")
                entryLines.append(body)
            }
            blocks.append("")
            blocks.append(entryLines.joined(separator: "\n"))
        }
        return blocks.joined(separator: "\n")
    }

    /// Produces a safe, readable `.png` filename for `NSSavePanel` (no slashes, control chars, or leading dots).
    public static func suggestedScreenshotFilename(
        for item: MomentItem,
        calendar: Calendar = .current
    ) -> String {
        let baseRaw = item.title.isEmpty ? item.appFilterDisplayName : item.title
        var slug = ""
        var lastWasDash = false
        for scalar in baseRaw.unicodeScalars {
            if CharacterSet.alphanumerics.contains(scalar) {
                slug.unicodeScalars.append(scalar)
                lastWasDash = false
            } else if !slug.isEmpty && !lastWasDash {
                slug.append("-")
                lastWasDash = true
            }
            if slug.count >= 48 { break }
        }
        slug = slug.trimmingCharacters(in: CharacterSet(charactersIn: "-."))
        if slug.isEmpty {
            slug = "fatfish-capture"
        }
        let comps = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: item.capturedAt)
        let stamp = String(
            format: "%04d%02d%02d-%02d%02d",
            comps.year ?? 2026,
            comps.month ?? 1,
            comps.day ?? 1,
            comps.hour ?? 0,
            comps.minute ?? 0
        )
        return "\(slug)-\(stamp).png"
    }
}
