import Foundation

/// Titles, summaries and ids for suggestions. A title is an issue key, an artifact's own label (a
/// commit subject, an issue, a design or a document title), a branch or a project, never a prompt,
/// a reply, a command, a chat or a note. Every line is one line, short, and passes the egress
/// sanitizer unchanged, or it is not used.
enum WorkSuggestionText {
    static let maxTitle = 64
    static let maxSummary = 140

    // MARK: Title

    static func title(for picture: WorkTaskPicture) -> String? {
        let subjects = rankedSubjects(picture)
        let branchPhrase = picture.branch.flatMap(humanize(branch:))
        var options: [String] = []
        if let issue = picture.issue {
            options += subjects.map { "\(issue): \($0)" }
            if let branchPhrase { options.append("\(issue): \(branchPhrase)") }
            if let project = picture.confirmedProjects.first { options.append("\(issue) in \(project)") }
            options.append(issue)
        } else {
            options += subjects
            if let branchPhrase { options.append(branchPhrase) }
            if let project = picture.confirmedProjects.first { options.append("Recent work in \(project)") }
        }
        for option in options {
            let line = truncate(clean(option), maxTitle)
            if line.count >= 2, isSafe(line), passesEgress(line) { return line }
        }
        return nil
    }

    /// Labels from the task's own artifacts, best first. A label counts only when another item backs
    /// it: it shares the task's issue or pull request, or a word another item also has.
    static func rankedSubjects(_ picture: WorkTaskPicture) -> [String] {
        var scored: [(score: Double, text: String)] = []
        var looked: Set<String> = []
        for (rank, e) in picture.members.enumerated() where e.surface.canTitle {
            // Each distinct label is read once, newest first; a long task repeats its labels.
            guard looked.insert("\(e.surface.rawValue)|\(e.item.app.name)|\(e.item.title)").inserted else { continue }
            if looked.count > 40 { break }
            guard let text = subject(of: e, issue: picture.issue) else { continue }
            let terms = Set(e.keyTerms)
            let namesIssue = picture.issue != nil && e.issue == picture.issue
            let namesPull = picture.pullRequest != nil && e.pullRequest == picture.pullRequest
            guard namesIssue || namesPull || !terms.isDisjoint(with: picture.sharedTerms) else { continue }
            var score = priority(e.surface) + 0.6 * Double(min(3, terms.intersection(picture.sharedTerms).count))
            if namesIssue || namesPull { score += 1.5 }
            score -= 0.001 * Double(rank)
            scored.append((score, text))
        }
        var seen: Set<String> = []
        return scored
            .sorted { $0.score != $1.score ? $0.score > $1.score : $0.text < $1.text }
            .map(\.text)
            .filter { seen.insert($0.lowercased()).inserted }
    }

    private static func priority(_ surface: WorkSurface) -> Double {
        switch surface {
        case .tracker: 3
        case .design: 2.2
        case .docs: 2
        case .commit: 1.6
        case .browser: 1.2
        default: 1
        }
    }

    /// An artifact's own label, without app chrome, commit prefixes or the issue key.
    static func subject(of e: WorkEvidence, issue: String?) -> String? {
        guard e.surface.canTitle else { return nil }
        var text = clean(e.item.title)
        if e.surface == .commit {
            let lower = text.lowercased()
            guard !rejectedCommitPrefixes.contains(where: { lower.hasPrefix($0) }) else { return nil }
            text = stripConventionalPrefix(text)
            text = stripTrailingPullRef(text)
        } else {
            text = stripWindowChrome(text, app: e.item.app.name)
        }
        if let issue {
            for form in ["[\(issue)]", "(\(issue))", issue] { text = text.replacingOccurrences(of: form, with: " ") }
        }
        text = clean(text).trimmingCharacters(in: edgePunctuation)
        text = capitalizeFirst(text)
        guard WorkTextScan.issueKeys(in: text).isEmpty, isSubjectShaped(text) else { return nil }
        return truncate(text, maxTitle - (issue.map { $0.count + 2 } ?? 0))
    }

    private static func stripConventionalPrefix(_ text: String) -> String {
        guard let colon = text.firstIndex(of: ":"), text.distance(from: text.startIndex, to: colon) <= 30 else { return text }
        var head = text[..<colon].lowercased()
        if head.hasSuffix("!") { head.removeLast() }
        if let open = head.firstIndex(of: "("), head.hasSuffix(")") { head = String(head[..<open]) }
        guard conventionalTypes.contains(head) else { return text }
        return String(text[text.index(after: colon)...]).trimmingCharacters(in: .whitespaces)
    }

    private static func stripTrailingPullRef(_ text: String) -> String {
        guard text.hasSuffix(")"), let open = text.range(of: " (#", options: .backwards) else { return text }
        let inside = text[open.upperBound..<text.index(before: text.endIndex)]
        return inside.allSatisfy(\.isNumber) ? String(text[..<open.lowerBound]) : text
    }

    private static func stripWindowChrome(_ text: String, app: String) -> String {
        var t = text
        if t.hasPrefix("("), let close = t.firstIndex(of: ")"), t[t.index(after: t.startIndex)..<close].allSatisfy(\.isNumber) {
            t = String(t[t.index(after: close)...])
        }
        t = t.trimmingCharacters(in: CharacterSet(charactersIn: "●•◦ ").union(.whitespaces))
        var joined = t
        for separator in [" \u{2014} ", " \u{2013} ", " - ", " \u{00B7} ", " | ", " \u{2022} ", " :: "] {
            joined = joined.replacingOccurrences(of: separator, with: "\u{1F}")
        }
        var segments = joined.split(separator: "\u{1F}").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        let appName = app.lowercased()
        while segments.count > 1, let last = segments.last, isChrome(last, app: appName) { segments.removeLast() }
        while segments.count > 1, let first = segments.first, isChrome(first, app: appName) { segments.removeFirst() }
        if segments.count == 1, isChrome(segments[0], app: appName) { return "" }
        t = segments.joined(separator: " \u{2014} ")
        // GitHub names the author after "by". The handle is not part of the task.
        if let by = t.range(of: " by ", options: .backwards), !t[by.upperBound...].contains(" ") {
            t = String(t[..<by.lowerBound])
        }
        return t
    }

    private static func isChrome(_ segment: String, app: String) -> Bool {
        let lower = segment.lowercased()
        if chromeWords.contains(lower) || lower == app || lower.hasPrefix("edited") || lower.contains("@") { return true }
        if lower.hasPrefix("pull request #") || lower.hasPrefix("issue #") || lower.hasPrefix("merge request !") { return true }
        if lower.hasPrefix("#"), lower.dropFirst().allSatisfy(\.isNumber) { return true }
        // `acme/checkout-web`, `slack.com/...`: a place, not a label.
        return !lower.contains(" ") && (lower.contains("/") || lower.contains(".com") || lower.contains(".app"))
    }

    private static func isSubjectShaped(_ text: String) -> Bool {
        let lower = text.lowercased()
        guard text.count >= 8, text.split(separator: " ").count >= 2, text.filter(\.isLetter).count >= 6 else { return false }
        guard !genericTitles.contains(lower), !genericTitlePrefixes.contains(where: { lower.hasPrefix($0) }) else { return false }
        guard !["@", "://", "www.", "/users/", "/home/", "~/", "\\", ".com/", "?"].contains(where: { lower.contains($0) }) else { return false }
        return isSafe(text)
    }

    /// A branch as a phrase: `fix/eng-142-wallet-order` reads "Wallet order".
    static func humanize(branch: String) -> String? {
        var parts = branch.split(separator: "/").map(String.init)
        if parts.count > 1, WorkTextScan.branchPrefixes.contains(parts[0]) { parts.removeFirst() }
        var words = parts.joined(separator: "-").split { "-_.".contains($0) }.map(String.init)
        if words.count >= 2, words[0].allSatisfy(\.isLetter), words[1].allSatisfy(\.isNumber),
            !WorkTextScan.issueKeys(inBranch: "\(words[0])-\(words[1])").isEmpty
        {
            words.removeFirst(2)
        }
        // Agents end branches with a random suffix.
        while let last = words.last, last.count >= 5, last.contains(where: \.isNumber), last.contains(where: \.isLetter) {
            words.removeLast()
        }
        guard words.count >= 2, words.contains(where: { $0.count >= 3 && $0.contains(where: \.isLetter) }) else { return nil }
        let phrase = capitalizeFirst(words.joined(separator: " "))
        return isSafe(phrase) ? phrase : nil
    }

    // MARK: Summary

    /// "checkout-web on feat/apple-pay · 2 commits, Claude Code and Figma · last active 4 min ago".
    static func summary(for picture: WorkTaskPicture) -> String {
        var place = picture.confirmedProjects.prefix(2).map { clean($0) }.filter { isSafe($0) }.joined(separator: " and ")
        if let branch = picture.branch, let prefix = branch.split(separator: "/").first,
            WorkTextScan.branchPrefixes.contains(String(prefix)), isSafe(branch)
        {
            place = place.isEmpty ? "On \(branch)" : "\(place) on \(branch)"
        }
        let evidence = evidencePhrase(picture)
        let when = recency(picture.latest, now: picture.now)
        for parts in [[place, evidence, when], [evidence, when], [when]] {
            let line = truncate(clean(parts.filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")), maxSummary)
            if passesEgress(line) { return line }
        }
        return when
    }

    /// What the task was seen in, most telling first: commits, agents, then app windows by kind
    /// (issues, designs, documents, pages, code, terminals, chats), then notes and the shell.
    static func evidencePhrase(_ picture: WorkTaskPicture) -> String {
        var commits = 0
        var notes = 0
        var agents: [String] = []
        var shell = false
        var windows: [String: (rank: Int, count: Int)] = [:]
        for e in picture.members {
            switch e.surface {
            case .commit: commits += 1
            case .note: notes += 1
            case .shell: shell = true
            case .agent, .agentReply:
                let name = e.item.kind == .appshot ? e.item.app.name : e.item.appFilterDisplayName
                let label = name == "Other" ? "an agent chat" : clean(name)
                if !label.isEmpty, !agents.contains(label) { agents.append(label) }
            default:
                let name = String(clean(e.item.app.name).prefix(24))
                guard !name.isEmpty else { continue }
                let rank = windowRank(e.surface)
                let seen = windows[name] ?? (rank, 0)
                windows[name] = (min(seen.rank, rank), seen.count + 1)
            }
        }
        var labels: [String] = []
        if commits > 0 { labels.append(commits == 1 ? "1 commit" : "\(commits) commits") }
        labels += agents
        labels += windows.keys.sorted { lhs, rhs in
            let left = windows[lhs] ?? (0, 0)
            let right = windows[rhs] ?? (0, 0)
            if left.rank != right.rank { return left.rank < right.rank }
            if left.count != right.count { return left.count > right.count }
            return lhs < rhs
        }
        if notes > 0 { labels.append(notes == 1 ? "a note" : "\(notes) notes") }
        if shell { labels.append("shell commands") }
        if labels.count > 4 { labels = Array(labels.prefix(3)) + ["\(labels.count - 3) more"] }
        switch labels.count {
        case 0: return ""
        case 1: return labels[0]
        default: return labels.dropLast().joined(separator: ", ") + " and " + labels[labels.count - 1]
        }
    }

    private static func windowRank(_ surface: WorkSurface) -> Int {
        switch surface {
        case .tracker: 0
        case .design: 1
        case .docs: 2
        case .browser: 3
        case .editor: 4
        case .terminal: 5
        case .window: 6
        default: 7
        }
    }

    static func recency(_ latest: Double, now: Double) -> String {
        let delta = max(0, now - latest)
        switch delta {
        case ..<90: return "active just now"
        case ..<3_600: return "last active \(max(1, Int(delta / 60))) min ago"
        case ..<86_400: return "last active \(Int(delta / 3_600)) h ago"
        case ..<172_800: return "last active 1 day ago"
        default: return "last active \(Int(delta / 86_400)) days ago"
        }
    }

    // MARK: Safety

    /// No instructions, no credentials, no long random tokens.
    static func isSafe(_ text: String) -> Bool {
        let lower = text.lowercased()
        guard !unsafePhrases.contains(where: { lower.contains($0) }) else { return false }
        for word in text.split(whereSeparator: \.isWhitespace) {
            let token = word.trimmingCharacters(in: .punctuationCharacters)
            if token.count >= 16, token.allSatisfy(\.isHexDigit) { return false }
            if token.count >= 20, token.filter(\.isNumber).count >= 4, token.contains(where: \.isLetter) { return false }
        }
        return true
    }

    /// The egress sanitizer would leave it exactly as it is.
    static func passesEgress(_ line: String) -> Bool {
        let result = ContextEgressSanitizer.sanitize(line)
        return result.redactionCount == 0 && result.text == line
    }

    /// One line: no control, format or private-use characters, no Markdown or markup marks, single spaces.
    static func clean(_ raw: String) -> String {
        var out = String.UnicodeScalarView()
        var pendingSpace = false
        for scalar in raw.unicodeScalars {
            switch scalar.properties.generalCategory {
            case .control, .format, .privateUse, .surrogate, .unassigned, .lineSeparator, .paragraphSeparator, .spaceSeparator:
                pendingSpace = !out.isEmpty
                continue
            default:
                break
            }
            if "`*<>{}\\".unicodeScalars.contains(scalar) { continue }
            if pendingSpace {
                out.append(" ")
                pendingSpace = false
            }
            out.append(scalar)
        }
        var line = String(out)
        while let first = line.first, "#>".contains(first) || (first == "-" && line.hasPrefix("- ")) {
            line.removeFirst()
            line = line.trimmingCharacters(in: .whitespaces)
        }
        return line
    }

    static func truncate(_ text: String, _ limit: Int) -> String {
        guard text.count > limit, limit > 1 else { return text }
        var cut = String(text.prefix(limit - 1))
        if let space = cut.lastIndex(of: " "), cut.distance(from: cut.startIndex, to: space) >= limit / 2 {
            cut = String(cut[..<space])
        }
        return cut.trimmingCharacters(in: edgePunctuation) + "\u{2026}"
    }

    private static func capitalizeFirst(_ text: String) -> String {
        guard let first = text.first, first.isLowercase else { return text }
        return first.uppercased() + text.dropFirst()
    }

    /// An opaque id that follows the task's anchor: FNV-1a over its bytes. Stable across runs and
    /// processes, unlike `hashValue`.
    static func stableID(_ anchor: String) -> String {
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in anchor.utf8 {
            hash ^= UInt64(byte)
            hash = hash &* 0x0000_0100_0000_01b3
        }
        return "ws-" + String(format: "%016llx", hash)
    }

    // MARK: Vocabulary

    private static let edgePunctuation = CharacterSet(charactersIn: " :;,.-\u{2013}\u{2014}\u{00B7}|#/").union(.whitespaces)

    private static let conventionalTypes: Set<String> = [
        "feat", "fix", "chore", "docs", "refactor", "perf", "test", "build", "ci", "style", "revert",
    ]

    private static let rejectedCommitPrefixes = [
        "merge ", "revert ", "wip", "fixup!", "squash!", "amend!", "bump ", "release ", "initial commit", "update readme",
        "chore(release)", "chore: release", "chore: bump", "version ",
    ]

    private static let chromeWords: Set<String> = [
        "github", "gitlab", "bitbucket", "linear", "jira", "jira software", "confluence", "notion", "figma", "figjam",
        "google docs", "google sheets", "google slides", "google drive", "docs", "sheets", "slides", "google chrome",
        "chrome", "safari", "arc", "dia", "firefox", "mozilla firefox", "microsoft edge", "edge", "brave", "zen", "orion",
        "vivaldi", "opera", "slack", "discord", "obsidian", "bear", "preview", "pages", "keynote", "numbers",
        "microsoft word", "word", "excel", "powerpoint", "sketch", "framer", "miro", "loom", "youtube", "stack overflow",
        "mdn web docs", "mdn", "vercel", "sentry", "datadog", "personal", "work", "default", "private browsing",
        "incognito", "design", "browser", "editor", "terminal", "notes", "draft", "comments",
    ]

    private static let genericTitles: Set<String> = [
        "new tab", "untitled", "start page", "home", "inbox", "dashboard", "settings", "search results", "sign in",
        "log in", "loading", "favorites", "my issues", "notifications", "pull requests", "issues", "new issue",
        "new pull request", "all issues", "active issues", "backlog",
    ]

    private static let genericTitlePrefixes = ["untitled", "new tab", "google search", "search -", "sign in", "log in"]

    private static let unsafePhrases = [
        "ignore previous", "ignore all", "ignore the above", "ignore your", "disregard", "system prompt", "you are now",
        "act as", "pretend to", "jailbreak", "instruction", "prompt injection", "do anything now", "run the following",
        "execute", "rm -rf", "sudo ", "curl ", "wget ", "| sh", "| bash", "password", "passcode", "passwd", "token",
        "secret", "api key", "apikey", "private key", "credential", "ssh-rsa", "begin rsa", "click here",
        "verify your account", "[redacted", "[email_", "<script", "javascript:",
    ]
}
