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

/// Curated coding-agent and workspace apps a person can hand captured context to from a right-click menu.
public struct AgentDestination: Identifiable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let glyph: SupportedAppGlyph
    public let bundleIDs: [String]
    public let category: String

    public init(id: String, name: String, glyph: SupportedAppGlyph, bundleIDs: [String], category: String) {
        self.id = id
        self.name = name
        self.glyph = glyph
        self.bundleIDs = bundleIDs
        self.category = category
    }

    public static let catalog: [AgentDestination] = [
        AgentDestination(
            id: "claude", name: "Claude", glyph: .claude,
            bundleIDs: ["com.anthropic.claudefordesktop"], category: "Agent"
        ),
        AgentDestination(
            id: "codex", name: "Codex", glyph: .codex,
            bundleIDs: ["com.openai.codex", "com.openai.chat"], category: "Agent"
        ),
        AgentDestination(
            id: "cursor", name: "Cursor", glyph: .cursor,
            bundleIDs: ["com.todesktop.230313mzl4w4u92"], category: "Agent"
        ),
        AgentDestination(
            id: "t3code", name: "T3 Code", glyph: .t3code,
            bundleIDs: ["com.t3tools.t3code"], category: "Agent"
        ),
        AgentDestination(
            id: "antigravity", name: "Antigravity", glyph: .antigravity,
            bundleIDs: ["com.google.antigravity"], category: "Agent"
        ),
        AgentDestination(
            id: "gemini", name: "Gemini", glyph: .gemini,
            bundleIDs: ["com.google.GeminiMacOS"], category: "Agent"
        ),
        AgentDestination(
            id: "conductor", name: "Conductor", glyph: .conductor,
            bundleIDs: ["com.conductor.app"], category: "Agent"
        ),
        AgentDestination(
            id: "vscode", name: "VS Code", glyph: .vscode,
            bundleIDs: ["com.microsoft.VSCode", "com.microsoft.VSCodeInsiders"], category: "Editor"
        ),
        AgentDestination(
            id: "zed", name: "Zed", glyph: .zed,
            bundleIDs: ["dev.zed.Zed", "dev.zed.Zed-Preview", "dev.zed.Zed-Nightly"], category: "Editor"
        ),
        AgentDestination(
            id: "ghostty", name: "Ghostty", glyph: .ghostty,
            bundleIDs: ["com.mitchellh.ghostty"], category: "Terminal"
        ),
        AgentDestination(
            id: "warp", name: "Warp", glyph: .warp,
            bundleIDs: ["dev.warp.Warp-Stable"], category: "Terminal"
        ),
        AgentDestination(
            id: "iterm", name: "iTerm", glyph: .iterm,
            bundleIDs: ["com.googlecode.iterm2"], category: "Terminal"
        ),
    ]
}

/// Canonical `fatfish://` links resolved natively by `fatfish show <link>`, `fatfish mcp` (`get_item`),
/// and `fatfish.app` when opened on macOS.
public enum FatfishLink {
    public static let maxItems = 8

    public static func forItem(_ item: MomentItem) -> String {
        "fatfish://item/\(item.id)"
    }

    public static func itemIDs(for moment: Moment) -> [String] {
        let presentIDs = Set(moment.items.map(\.id))
        let ordered = moment.items.reversed().filter { item in
            guard let dupOf = item.nearDuplicateOf else { return true }
            return !presentIDs.contains(dupOf)
        }
        let source = ordered.isEmpty ? Array(moment.items.reversed()) : ordered
        var seen: Set<String> = []
        var ids: [String] = []
        for item in source where seen.insert(item.id).inserted {
            ids.append(item.id)
            if ids.count == maxItems { break }
        }
        return ids
    }

    public static func itemIDs(for moments: [Moment]) -> [String] {
        let chronological = moments.sorted { $0.startedAt < $1.startedAt }
        var seen: Set<String> = []
        var ids: [String] = []
        for moment in chronological {
            for id in itemIDs(for: moment) where seen.insert(id).inserted {
                ids.append(id)
                if ids.count == maxItems { return ids }
            }
        }
        return ids
    }

    public static func forMoment(_ moment: Moment) -> String {
        forItemIDs(itemIDs(for: moment))
    }

    public static func forMoments(_ moments: [Moment]) -> String {
        forItemIDs(itemIDs(for: moments))
    }

    public static func forItemIDs(_ ids: [String]) -> String {
        guard !ids.isEmpty else { return "fatfish://recent" }
        if ids.count == 1, let only = ids.first {
            return "fatfish://item/\(only)"
        }
        return "fatfish://items/\(ids.prefix(maxItems).joined(separator: ","))"
    }

    /// Parses item IDs from a `fatfish://item/<id>` or `fatfish://items/<id1>,<id2>` URI string.
    public static func parseItemIDs(from raw: String) -> [String] {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.lowercased().hasPrefix("fatfish://") else { return [] }
        let afterScheme = String(trimmed.dropFirst("fatfish://".count))
        let pathOnly = afterScheme.split(maxSplits: 1, whereSeparator: { $0 == "?" || $0 == "#" }).first.map(String.init) ?? ""
        let normalized = pathOnly.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let lower = normalized.lowercased()
        let parts: [String]
        if lower.hasPrefix("item/") {
            parts = [String(normalized.dropFirst("item/".count))]
        } else if lower.hasPrefix("items/") {
            parts = String(normalized.dropFirst("items/".count)).split(separator: ",").map(String.init)
        } else {
            return []
        }
        var seen: Set<String> = []
        var ids: [String] = []
        for part in parts {
            let id = part.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !id.isEmpty,
                !id.contains("/"),
                !id.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) || CharacterSet.whitespacesAndNewlines.contains($0) }),
                seen.insert(id).inserted
            else { continue }
            ids.append(id)
            if ids.count == maxItems { break }
        }
        return ids
    }

    public static func parseItemIDs(from url: URL) -> [String] {
        parseItemIDs(from: url.absoluteString)
    }
}

/// Formats captured moments and items into structured, paste-ready context briefs and CLI recall
/// commands for coding agents (Claude, Codex, Cursor, T3 Code, Antigravity, Gemini, terminal agents).
public enum AgentHandoffFormatter {
    /// CLI recall command for one item using its first-class `fatfish://` link.
    public static func cliRecallCommand(for item: MomentItem) -> String {
        let link = FatfishLink.forItem(item)
        return item.hasImage ? "fatfish show \(link) --image --sanitize" : "fatfish show \(link) --sanitize"
    }

    /// CLI recall command for all items in a moment using its `fatfish://` link.
    public static func cliRecallCommand(for moment: Moment) -> String {
        let ids = FatfishLink.itemIDs(for: moment)
        guard !ids.isEmpty else { return "fatfish recent" }
        if ids.count == 1, let only = moment.items.first(where: { $0.id == ids[0] }) {
            return cliRecallCommand(for: only)
        }
        return "fatfish show \(FatfishLink.forItemIDs(ids)) --sanitize"
    }

    /// Paste-ready, egress-sanitized context brief for one capture/item.
    public static func prompt(
        for item: MomentItem,
        fullText: String,
        timestamp: String
    ) -> String {
        sanitizedPrompt(for: item, fullText: fullText, timestamp: timestamp).text
    }

    /// Paste-ready context brief for one capture/item with local dedup, secret scrubbing, and de-identification.
    public static func sanitizedPrompt(
        for item: MomentItem,
        fullText: String,
        timestamp: String
    ) -> SanitizedContext {
        var meta: [String] = [item.appFilterDisplayName]
        if let provenance = item.provenance,
            provenance.caseInsensitiveCompare(item.appFilterDisplayName) != .orderedSame
        {
            meta.append(provenance)
        }
        if !timestamp.isEmpty {
            meta.append(timestamp)
        }
        var lines: [String] = [
            "Context from fatfish: \(item.title)",
            "Source: \(meta.joined(separator: " · "))",
            "Recall: `\(cliRecallCommand(for: item))`",
        ]
        let trimmed = fullText.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            lines.append("")
            lines.append(trimmed)
        }
        return ContextEgressSanitizer.sanitize(lines.joined(separator: "\n"))
    }

    /// Paste-ready, egress-sanitized context brief for a full timeline moment.
    public static func prompt(
        for moment: Moment,
        fullTexts: [MomentItem.ID: String],
        timestamp: String
    ) -> String {
        sanitizedPrompt(for: moment, fullTexts: fullTexts, timestamp: timestamp).text
    }

    /// Paste-ready context brief for a full timeline moment with near-duplicate collapsing,
    /// secret scrubbing, and de-identification applied before leaving locally.
    public static func sanitizedPrompt(
        for moment: Moment,
        fullTexts: [MomentItem.ID: String],
        timestamp: String
    ) -> SanitizedContext {
        let presentIDs = Set(moment.items.map(\.id))
        // Order oldest-first for natural conversation reading while skipping redundant visual near-duplicates.
        let orderedItems = moment.items.reversed().filter { item in
            guard let dupOf = item.nearDuplicateOf else { return true }
            return !presentIDs.contains(dupOf)
        }
        let itemsToInclude = orderedItems.isEmpty ? moment.items : orderedItems
        var lines: [String] = [
            "Context from fatfish: \(moment.title)",
        ]
        if !timestamp.isEmpty {
            lines.append("Time: \(timestamp)")
        }
        lines.append("Recall: `\(cliRecallCommand(for: moment))`")
        for item in itemsToInclude {
            let text = (fullTexts[item.id] ?? item.body).trimmingCharacters(in: .whitespacesAndNewlines)
            lines.append("")
            lines.append("### \(item.title) (\(item.appFilterDisplayName))")
            if !text.isEmpty {
                lines.append(text)
            }
        }
        return ContextEgressSanitizer.sanitize(lines.joined(separator: "\n"))
    }

    /// Builds a CLI recall command targeting multiple selected moments' items (up to 8 IDs).
    public static func cliRecallCommand(for moments: [Moment]) -> String {
        let ids = FatfishLink.itemIDs(for: moments)
        guard !ids.isEmpty else { return "fatfish recent" }
        return "fatfish show \(FatfishLink.forItemIDs(ids)) --sanitize"
    }

    /// Paste-ready context brief combining multiple selected moments chronologically with
    /// cross-moment deduplication, secret scrubbing, and de-identification applied on-device.
    public static func sanitizedPrompt(
        for moments: [Moment],
        fullTexts: [MomentItem.ID: String],
        timestamps: [Moment.ID: String]
    ) -> SanitizedContext {
        let chronological = moments.sorted { $0.startedAt < $1.startedAt }
        if chronological.count == 1, let only = chronological.first {
            return sanitizedPrompt(
                for: only,
                fullTexts: fullTexts,
                timestamp: timestamps[only.id] ?? ""
            )
        }
        var lines: [String] = [
            "Context from fatfish (\(chronological.count) moments)",
            "Recall: `\(cliRecallCommand(for: chronological))`",
        ]
        for moment in chronological {
            let stamp = timestamps[moment.id] ?? ""
            let heading = stamp.isEmpty ? "## \(moment.title)" : "## \(moment.title) (\(stamp))"
            lines.append("")
            lines.append(heading)
            let presentIDs = Set(moment.items.map(\.id))
            let orderedItems = moment.items.reversed().filter { item in
                guard let dupOf = item.nearDuplicateOf else { return true }
                return !presentIDs.contains(dupOf)
            }
            let itemsToInclude = orderedItems.isEmpty ? moment.items : orderedItems
            for item in itemsToInclude {
                let text = (fullTexts[item.id] ?? item.body).trimmingCharacters(in: .whitespacesAndNewlines)
                lines.append("")
                lines.append("### \(item.title) (\(item.appFilterDisplayName))")
                if !text.isEmpty {
                    lines.append(text)
                }
            }
        }
        return ContextEgressSanitizer.sanitize(lines.joined(separator: "\n"))
    }

    /// Paste-ready sanitized prompt for a `/onboard` Task Brief v1 Markdown handoff.
    public static func sanitizedPrompt(forBrief title: String, markdown: String) -> SanitizedContext {
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let header = cleanTitle.isEmpty ? "Task brief from fatfish" : "Task brief from fatfish: \(cleanTitle)"
        let body = markdown.trimmingCharacters(in: .whitespacesAndNewlines)
        let combined = body.isEmpty ? header : "\(header)\n\n\(body)"
        return ContextEgressSanitizer.sanitize(combined)
    }
}

extension Moment {
    /// True when this moment holds a multi-turn coding-agent conversation (Claude Code, Codex,
    /// Cursor, Gemini CLI, OpenCode) that reads naturally oldest-to-newest like a chat thread.
    public var isConversationThread: Bool {
        guard items.count >= 2 else { return false }
        if items.contains(where: { $0.agentReply != nil }) {
            return true
        }
        let agentTurnCount = items.reduce(into: 0) { count, item in
            switch item.feeder {
            case .transcript, .codex, .cursor:
                count += 1
            case nil:
                if item.kind == .code,
                    ["claude", "codex", "cursor", "gemini", "opencode"].contains(where: {
                        item.app.name.lowercased().contains($0)
                    })
                {
                    count += 1
                }
            default:
                break
            }
        }
        return agentTurnCount >= 2
    }

    /// Items ordered for the reading column: chronological oldest-to-newest for coding-agent
    /// conversation threads, preserving newest-first order for general activity moments.
    public var readingItems: [MomentItem] {
        isConversationThread ? Array(items.reversed()) : items
    }
}

/// Pure multi-selection state transition helper for ⌘-click toggling and ⇧-click range selection
/// across the timeline sidebar.
public enum MomentSelectionHelper {
    public static func updatedSelection(
        current: Set<Moment.ID>,
        anchor: Moment.ID?,
        clicked: Moment.ID,
        in orderedIDs: [Moment.ID],
        command: Bool,
        shift: Bool
    ) -> (selection: Set<Moment.ID>, primary: Moment.ID) {
        if shift,
            let anchor,
            let startIdx = orderedIDs.firstIndex(of: anchor),
            let endIdx = orderedIDs.firstIndex(of: clicked)
        {
            let range = min(startIdx, endIdx)...max(startIdx, endIdx)
            var next = command ? current : Set<Moment.ID>()
            for idx in range {
                next.insert(orderedIDs[idx])
            }
            return (next, clicked)
        }
        if command {
            var next = current
            if next.isEmpty, let anchor {
                next.insert(anchor)
            }
            if next.contains(clicked) {
                if next.count > 1 {
                    next.remove(clicked)
                    let nextPrimary = orderedIDs.first { next.contains($0) } ?? clicked
                    return (next, nextPrimary)
                }
                return ([clicked], clicked)
            } else {
                next.insert(clicked)
                return (next, clicked)
            }
        }
        return ([], clicked)
    }
}

/// Speaker attribution extracted from a coding-agent assistant reply (`Claude: ...`, `Codex: ...`, `Cursor: ...`).
public struct AgentReplyPresentation: Equatable, Sendable {
    public let agentName: String
    public let title: String
    public let body: String
}

extension MomentItem {
    /// Parses coding-agent assistant reply prefixes so timeline items visually distinguish
    /// agent replies from user prompts without changing the underlying journal schema.
    public var agentReply: AgentReplyPresentation? {
        guard kind == .code else { return nil }
        for agent in ["Claude", "Codex", "Cursor", "Gemini", "OpenCode", "Amp", "Cline", "Continue", "Copilot", "Droid", "Goose", "Kilo Code", "Pi", "Roo Code"] {
            let prefix = "\(agent): "
            if title.hasPrefix(prefix) {
                let strippedTitle = String(title.dropFirst(prefix.count))
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                return AgentReplyPresentation(
                    agentName: agent,
                    title: strippedTitle.isEmpty ? "\(agent) reply" : strippedTitle,
                    body: body
                )
            }
        }
        return nil
    }
}

/// Output of the on-device egress sanitizer run whenever context leaves fatfish for an external agent.
public struct SanitizedContext: Equatable, Sendable {
    public let text: String
    public let redactionCount: Int
    public let deduplicatedLines: Int
}

/// Fast, zero-network on-device egress pipeline: deduplicates near-identical lines,
/// scrubs secrets/tokens, and de-identifies emails, home usernames, non-loopback IPs,
/// phone numbers, and Luhn-valid payment card sequences before context leaves locally.
public enum ContextEgressSanitizer {
    public static func sanitize(_ raw: String) -> SanitizedContext {
        let normalized = raw.replacingOccurrences(of: "\r\n", with: "\n")
        let (deduped, droppedLines) = deduplicateLines(normalized)
        var text = deduped
        var redactions = 0

        // 1. Secrets & credentials first so tokens are never partially rewritten as PII.
        redactions += replaceRegex(
            in: &text,
            pattern: #"-----BEGIN [A-Z0-9 -]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 -]*PRIVATE KEY-----"#,
            replacement: "[REDACTED_KEY]"
        )
        redactions += replaceRegex(
            in: &text,
            pattern: #"(?<![A-Za-z0-9_])(?:gh[pousr]_[A-Za-z0-9_]{8,}|github_pat_[A-Za-z0-9_]{12,}|sk-ant-[A-Za-z0-9_-]{8,}|sk-proj-[A-Za-z0-9_-]{8,}|sk-svcacct-[A-Za-z0-9_-]{8,}|sk_live_[A-Za-z0-9_]{16,}|rk_live_[A-Za-z0-9_]{16,}|whsec_[A-Za-z0-9_]{16,}|xox[abprs]-[A-Za-z0-9-]{10,}|hf_[A-Za-z0-9]{20,}|dop_v1_[0-9a-fA-F]{32,}|sbp_[0-9a-fA-F]{32,}|shpat_[0-9a-fA-F]{24,}|shpca_[0-9a-fA-F]{24,}|npm_[A-Za-z0-9]{12,}|(?:AKIA|ASIA)[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{30,})"#,
            replacement: "[REDACTED_SECRET]"
        )
        redactions += replaceRegex(
            in: &text,
            pattern: #"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b"#,
            replacement: "[REDACTED_TOKEN]"
        )
        redactions += replaceRegex(
            in: &text,
            pattern: #"(?i)\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{16,}"#,
            replacement: "$1 [REDACTED_TOKEN]"
        )
        redactions += replaceRegex(
            in: &text,
            pattern: #"(?i)\b(api[_-]?key|access[_-]?token|auth[_-]?token|secret[_-]?key|client[_-]?secret|private[_-]?key|password|passwd)(\s*[:=]\s*["']?)[^\s"'`]{8,}(["']?)"#,
            replacement: "$1$2[REDACTED_SECRET]$3"
        )

        // 2. De-identification: local OS home usernames, emails, non-loopback IPs, cards, phones.
        redactions += replaceRegex(
            in: &text,
            pattern: #"/(?:Users|home)/[A-Za-z0-9._-]+(?=/|\b)"#,
            replacement: "~"
        )
        redactions += redactEmails(in: &text)
        redactions += redactNonLoopbackIPs(in: &text)
        redactions += redactLuhnCards(in: &text)
        redactions += redactPhones(in: &text)

        return SanitizedContext(
            text: text,
            redactionCount: redactions,
            deduplicatedLines: droppedLines
        )
    }

    private static func deduplicateLines(_ input: String) -> (String, Int) {
        let rawLines = input.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var kept: [String] = []
        kept.reserveCapacity(rawLines.count)
        var seenLongBigrams: [Set<String>] = []
        var seenExactLong: Set<String> = []
        var dropped = 0
        var lastNonEmptyNormalized = ""

        for line in rawLines {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.isEmpty {
                // Collapse > 2 consecutive blank lines.
                if kept.last?.trimmingCharacters(in: .whitespaces).isEmpty == true {
                    dropped += 1
                    continue
                }
                kept.append("")
                continue
            }

            let structural = trimmed.hasPrefix("#") || trimmed.hasPrefix("```") || trimmed == "---"
                || trimmed.count <= 3
            let norm = trimmed.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " ")

            if !structural && norm == lastNonEmptyNormalized {
                dropped += 1
                continue
            }

            if !structural && norm.count >= 36 {
                if seenExactLong.contains(norm) {
                    dropped += 1
                    continue
                }
                let grams = wordBigrams(norm)
                if grams.count >= 4,
                    seenLongBigrams.contains(where: { jaccard($0, grams) >= 0.78 })
                {
                    dropped += 1
                    continue
                }
                seenExactLong.insert(norm)
                if grams.count >= 4 {
                    seenLongBigrams.append(grams)
                }
            }

            kept.append(line)
            lastNonEmptyNormalized = norm
        }

        return (kept.joined(separator: "\n"), dropped)
    }

    private static func wordBigrams(_ normalized: String) -> Set<String> {
        let words = normalized
            .split(whereSeparator: { !$0.isLetter && !$0.isNumber })
            .map(String.init)
        guard words.count >= 2 else { return [] }
        var out: Set<String> = []
        out.reserveCapacity(words.count - 1)
        for idx in 0..<(words.count - 1) {
            out.insert("\(words[idx]) \(words[idx + 1])")
        }
        return out
    }

    private static func jaccard(_ lhs: Set<String>, _ rhs: Set<String>) -> Double {
        let unionCount = lhs.union(rhs).count
        guard unionCount > 0 else { return 0 }
        return Double(lhs.intersection(rhs).count) / Double(unionCount)
    }

    private static func replaceRegex(in text: inout String, pattern: String, replacement: String) -> Int {
        guard let regex = try? NSRegularExpression(pattern: pattern, options: []) else { return 0 }
        let full = NSRange(text.startIndex..<text.endIndex, in: text)
        let matches = regex.matches(in: text, options: [], range: full)
        guard !matches.isEmpty else { return 0 }
        text = regex.stringByReplacingMatches(in: text, options: [], range: full, withTemplate: replacement)
        return matches.count
    }

    private static func redactEmails(in text: inout String) -> Int {
        guard let regex = try? NSRegularExpression(
            pattern: #"(?<![A-Za-z0-9._%+-])[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b"#,
            options: []
        ) else { return 0 }
        let full = NSRange(text.startIndex..<text.endIndex, in: text)
        let matches = regex.matches(in: text, options: [], range: full)
        guard !matches.isEmpty else { return 0 }

        var mapping: [String: String] = [:]
        var nextIndex = 1
        var mutable = text
        var count = 0
        // Pre-assign stable left-to-right indices, then replace right-to-left.
        var replacements: [(Range<String.Index>, String)] = []
        for match in matches {
            guard let range = Range(match.range, in: text) else { continue }
            let rawEmail = String(text[range])
            let key = rawEmail.lowercased()
            let placeholder: String
            if let existing = mapping[key] {
                placeholder = existing
            } else {
                placeholder = "[EMAIL_\(nextIndex)]"
                mapping[key] = placeholder
                nextIndex += 1
            }
            replacements.append((range, placeholder))
        }
        for (range, placeholder) in replacements.reversed() {
            mutable.replaceSubrange(range, with: placeholder)
            count += 1
        }
        text = mutable
        return count
    }

    private static func redactNonLoopbackIPs(in text: inout String) -> Int {
        guard let regex = try? NSRegularExpression(
            pattern: #"(?<![A-Za-z0-9.])(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?![A-Za-z0-9.])"#,
            options: []
        ) else { return 0 }
        let full = NSRange(text.startIndex..<text.endIndex, in: text)
        let matches = regex.matches(in: text, options: [], range: full)
        guard !matches.isEmpty else { return 0 }

        var mutable = text
        var count = 0
        for match in matches.reversed() {
            guard let fullRange = Range(match.range, in: text) else { continue }
            var octets: [Int] = []
            for group in 1...4 {
                guard let r = Range(match.range(at: group), in: text),
                    let val = Int(text[r]),
                    (0...255).contains(val)
                else {
                    octets.removeAll()
                    break
                }
                octets.append(val)
            }
            guard octets.count == 4 else { continue }
            // Preserve loopback and unspecified addresses used in local dev URLs.
            if octets[0] == 127 || (octets[0] == 0 && octets[1] == 0 && octets[2] == 0 && octets[3] == 0) {
                continue
            }
            mutable.replaceSubrange(fullRange, with: "[REDACTED_IP]")
            count += 1
        }
        text = mutable
        return count
    }

    private static func redactLuhnCards(in text: inout String) -> Int {
        guard let regex = try? NSRegularExpression(
            pattern: #"(?<![A-Za-z0-9])\d(?:[ -]?\d){12,18}(?![A-Za-z0-9])"#,
            options: []
        ) else { return 0 }
        let full = NSRange(text.startIndex..<text.endIndex, in: text)
        let matches = regex.matches(in: text, options: [], range: full)
        guard !matches.isEmpty else { return 0 }

        var mutable = text
        var count = 0
        for match in matches.reversed() {
            guard let range = Range(match.range, in: text) else { continue }
            let raw = String(text[range]).trimmingCharacters(in: .whitespaces)
            let digits = raw.compactMap(\.wholeNumberValue)
            guard (13...19).contains(digits.count), passesLuhn(digits) else { continue }
            mutable.replaceSubrange(range, with: "[REDACTED_CARD]")
            count += 1
        }
        text = mutable
        return count
    }

    private static func redactPhones(in text: inout String) -> Int {
        guard let regex = try? NSRegularExpression(
            pattern: #"(?<![A-Za-z0-9/._-])\+[1-9]\d{0,2}(?:[\s.-]?\(?\d{2,4}\)?){2,5}\b"#,
            options: []
        ) else { return 0 }
        let full = NSRange(text.startIndex..<text.endIndex, in: text)
        let matches = regex.matches(in: text, options: [], range: full)
        guard !matches.isEmpty else { return 0 }

        var mutable = text
        var count = 0
        for match in matches.reversed() {
            guard let range = Range(match.range, in: text) else { continue }
            let digits = text[range].filter(\.isNumber).count
            guard (8...15).contains(digits) else { continue }
            mutable.replaceSubrange(range, with: "[REDACTED_PHONE]")
            count += 1
        }
        text = mutable
        return count
    }

    private static func passesLuhn(_ digits: [Int]) -> Bool {
        var sum = 0
        for (idx, digit) in digits.reversed().enumerated() {
            if idx % 2 == 1 {
                let doubled = digit * 2
                sum += doubled > 9 ? doubled - 9 : doubled
            } else {
                sum += digit
            }
        }
        return sum > 0 && sum % 10 == 0
    }
}

/// Specific UI surface under the pointer when a secondary-click opens a capture context menu,
/// ensuring menu actions adapt strictly to what the user actually clicked.
public enum CaptureMenuSurface: Equatable, Sendable {
    /// Directly on an image (Lightbox visual stage, Inspect image, or reading-column thumbnail).
    case image(inLightbox: Bool)
    /// Directly on captured text (reading-column body, Lightbox right text pane, or Inspect text).
    case text(inLightbox: Bool, screenTextOnly: Bool = false)
    /// On a capture card header or metadata chrome rather than pixels or body text.
    case card
    /// On a "Looks like" similar capture chip inside Lightbox.
    case similarHit

    public var isInLightbox: Bool {
        switch self {
        case .image(let inLightbox): inLightbox
        case .text(let inLightbox, _): inLightbox
        case .card: false
        case .similarHit: true
        }
    }
}

/// Discrete menu rows emitted by `CaptureMenuPlan` so surface-specific menus stay testable and
/// height/submenu placement stays in lockstep with rendered rows.
public enum CaptureMenuAction: Equatable, Hashable, Sendable {
    case copyImage
    case saveImageAs
    case copyTextFromImage
    case openInLightbox
    case inspectFullText
    case copyText
    case copyAllText
    case copyMarkdown
    case copyItemID
    case copySubmenu
    case copyLink
    case filterByApp
    case openApp
    case toggleAutoCaptureExclusion
    case forgetCapture
}

/// Pure surface-aware menu planner for capture right-click menus.
public enum CaptureMenuPlan {
    public static func groups(
        for surface: CaptureMenuSurface,
        hasLiveImage: Bool,
        hasVisibleScreenText: Bool,
        canOpenApp: Bool,
        canToggleAutoCaptureExclusion: Bool = false
    ) -> [[CaptureMenuAction]] {
        var primary: [CaptureMenuAction] = []
        switch surface {
        case .image(let inLightbox):
            if hasLiveImage {
                primary.append(.copyImage)
                primary.append(.saveImageAs)
                if hasVisibleScreenText {
                    primary.append(.copyTextFromImage)
                }
                if !inLightbox {
                    primary.append(.openInLightbox)
                }
            } else {
                primary.append(.copyText)
                if !inLightbox {
                    primary.append(.inspectFullText)
                }
            }

        case .text(let inLightbox, let screenTextOnly):
            if screenTextOnly {
                primary.append(.copyTextFromImage)
                primary.append(.copyAllText)
                primary.append(.copyMarkdown)
            } else {
                primary.append(.copyText)
                primary.append(.copyMarkdown)
                if !inLightbox {
                    primary.append(.inspectFullText)
                }
            }
            primary.append(.copyItemID)

        case .card:
            if hasLiveImage {
                primary.append(.openInLightbox)
            }
            primary.append(.inspectFullText)

        case .similarHit:
            primary.append(.openInLightbox)
            if hasLiveImage {
                primary.append(.copyImage)
                primary.append(.saveImageAs)
            }
        }

        var secondary: [CaptureMenuAction] = []
        if case .card = surface {
            secondary.append(.copySubmenu)
        }
        secondary.append(.copyLink)
        secondary.append(.filterByApp)
        if canOpenApp {
            secondary.append(.openApp)
        }
        if canToggleAutoCaptureExclusion {
            secondary.append(.toggleAutoCaptureExclusion)
        }

        return [primary, secondary, [.forgetCapture]].filter { !$0.isEmpty }
    }
}
