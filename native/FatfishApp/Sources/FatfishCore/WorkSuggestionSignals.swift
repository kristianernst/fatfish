import Foundation

/// Where an item came from, as task recognition weighs it.
enum WorkSurface: Int, Hashable, Sendable, Comparable {
    case commit, agent, agentReply, shell, note, tracker, design, docs, editor, terminal, browser, window, chat, mail, system

    static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }

    init(_ item: MomentItem) {
        switch item.kind {
        case .note:
            self = .note
        case .code:
            switch item.feeder {
            case .git: self = .commit
            case .shell: self = .shell
            case .note: self = .note
            case .window: self = .window
            case .transcript, .codex, .cursor, nil: self = item.agentReply == nil ? .agent : .agentReply
            }
        case .appshot:
            self = Self.window(item.app)
        }
    }

    /// How much one item of this kind says about a task.
    var weight: Double {
        switch self {
        case .commit: 2.0
        case .agent, .note: 1.5
        case .tracker: 1.6
        case .design: 1.4
        case .docs: 1.3
        case .editor: 1.2
        case .shell, .terminal, .browser, .window: 1.0
        case .chat: 0.8
        case .mail: 0.6
        case .agentReply: 0.5
        case .system: 0
        }
    }

    /// An agent's prompt and its reply are one source when counting how varied the evidence is.
    var family: WorkSurface { self == .agentReply ? .agent : self }

    /// System and media windows never join a task.
    var isLinkable: Bool { self != .system }

    /// Chat and mail join a task only through an explicit identifier: an issue key, a pull request,
    /// a branch or a shared document. Never through words, nearness or a project name.
    var isExplicitOnly: Bool { self == .chat || self == .mail }

    /// Open-ended windows: a page, a document or an unknown app. Two of them share many words by
    /// chance, so words alone link them only when there are more of them.
    var isAmbient: Bool { self == .browser || self == .window || self == .docs }

    /// Where code is written, run and discussed: nearness in time means something here.
    var isDevelopment: Bool {
        switch self {
        case .commit, .agent, .agentReply, .shell, .editor, .terminal: true
        default: false
        }
    }

    /// Labels a person gave an artifact: a commit subject, an issue, a design or a document.
    /// Prompts, replies, notes, shell commands, editor and terminal titles and chats never title a task.
    var canTitle: Bool {
        switch self {
        case .commit, .tracker, .design, .docs, .browser, .window: true
        default: false
        }
    }

    private static let systemApps: Set<String> = [
        "finder", "system settings", "system preferences", "spotlight", "music", "spotify", "photos",
        "activity monitor", "app store", "clock", "weather", "control center", "notification center",
        "loginwindow", "passwords", "1password", "1password 7", "keychain access", "bitwarden", "dock",
        "screenshot", "calculator", "podcasts", "tv", "books", "news", "stocks", "home", "maps", "contacts",
        "facetime", "phone", "wallet",
    ]

    private static func window(_ app: AppIdentity) -> WorkSurface {
        let name = app.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if systemApps.contains(name) { return .system }
        if let glyph = SupportedApps.glyph(forAppName: app.name, bundleID: app.bundleID) {
            switch glyph {
            case .safari, .chrome, .arc, .dia, .brave, .firefox, .edge, .duckduckgo, .zen, .browser:
                return .browser
            case .vscode, .vscodium, .zed, .windsurf, .antigravity, .kiro, .xcode, .sublime, .editor, .cursor,
                .t3code, .conductor, .devtools, .database, .api, .container:
                return .editor
            case .terminal, .ghostty, .iterm, .warp, .wezterm, .kitty, .alacritty, .shell:
                return .terminal
            case .figma, .design:
                return .design
            case .linear:
                return .tracker
            case .obsidian, .notion, .bear, .document, .preview, .spreadsheet, .presentation, .note:
                return .docs
            case .slack, .discord, .messages, .telegram, .whatsapp, .signal, .element, .chat, .meetings:
                return .chat
            case .mail, .superhuman, .thunderbird:
                return .mail
            case .finder, .calendar:
                return .system
            case .claude, .codex, .gemini, .perplexity, .aider, .opencode, .copilot, .goose, .amp, .cline,
                .continueDev, .pi, .droid:
                return .agent
            case .git, .window:
                return .window
            }
        }
        let byName: [(WorkSurface, [String])] = [
            (.design, ["figma", "sketch", "design", "affinity", "pixelmator", "framer", "penpot"]),
            (.tracker, ["jira", "linear", "asana", "trello", "clickup", "youtrack"]),
            (.chat, ["slack", "teams", "discord", "messages", "chat", "zoom", "whatsapp", "telegram", "signal"]),
            (.mail, ["mail", "outlook", "mimestream"]),
            (.docs, ["notion", "docs", "word", "pages", "notes", "obsidian", "craft", "confluence", "coda"]),
            (.terminal, ["terminal", "console", "shell"]),
            (.editor, ["code", "editor", "studio", "vim", "emacs", "intellij", "xcode"]),
            (.browser, ["browser", "safari", "chrome", "firefox"]),
        ]
        for (surface, needles) in byName where needles.contains(where: name.contains) {
            return surface
        }
        return .window
    }
}

/// Identifiers and words read from one piece of captured text. Only shapes are kept: issue keys,
/// branches, pull requests, documents, files, folder-like names and plain words. Nothing here is
/// shown to a person as it was captured.
struct WorkTextScan {
    private(set) var issues: [String] = []
    /// Issue keys the text leads with, or that a branch name carries: what the text is about,
    /// rather than what it mentions in passing.
    private(set) var leadIssues: [String] = []
    private(set) var branches: [String] = []
    private(set) var pullRequests: [String] = []
    private(set) var bareNumbers: [String] = []
    private(set) var docLinks: [String] = []
    private(set) var pageLinks: [String] = []
    private(set) var forgeRepos: [String] = []
    private(set) var files: [String] = []
    private(set) var nameTokens: Set<String> = []
    private(set) var words: [String] = []
    private(set) var homeNames: Set<String> = []
    private var wordSet: Set<String> = []

    static let maxWords = 64

    init(_ text: String, limit: Int) {
        var recent: [String] = []
        for (index, chunk) in Self.chunks(of: text, limit: limit).enumerated() {
            let shape = Shape(chunk)
            let lower = shape.upper || !shape.ascii ? chunk.lowercased() : chunk
            read(chunk, lower: lower, shape: shape, recent: recent, leading: index < 2)
            recent.append(lower)
            if recent.count > 3 { recent.removeFirst() }
        }
    }

    /// What a chunk holds, in one pass over its bytes, so most chunks (plain words) skip every
    /// identifier check.
    struct Shape {
        var dash = false
        var slash = false
        var dot = false
        var at = false
        var hash = false
        var colon = false
        var underscore = false
        var upper = false
        var ascii = true
        /// Only ASCII letters and digits.
        var plain = true

        init(_ chunk: String) {
            for byte in chunk.utf8 {
                switch byte {
                case 97...122, 48...57:
                    continue
                case 65...90:
                    upper = true
                    continue
                case 45: dash = true
                case 47: slash = true
                case 46: dot = true
                case 64: at = true
                case 35: hash = true
                case 58: colon = true
                case 95: underscore = true
                default: if byte >= 128 { ascii = false }
                }
                plain = false
            }
        }
    }

    // MARK: Reading one chunk

    private mutating func read(_ chunk: String, lower: String, shape: Shape, recent: [String], leading: Bool) {
        if shape.dash, shape.upper {
            for key in Self.issueKeys(in: chunk) {
                Self.add(key, to: &issues)
                if leading { Self.add(key, to: &leadIssues) }
            }
        }
        if shape.dot || shape.colon, Self.looksLikeURL(lower) {
            readURL(lower)
            return
        }
        if shape.at, let at = lower.firstIndex(of: "@") {
            let user = Self.trimName(String(lower[..<at]))
            if user.count >= 2 { homeNames.insert(user) }
        }
        if shape.slash {
            let parts = lower.split(separator: "/").map(String.init)
            for (index, part) in parts.enumerated() where (part == "users" || part == "home") && index + 1 < parts.count {
                homeNames.insert(Self.trimName(parts[index + 1]))
            }
        }
        if shape.hash, let hash = lower.firstIndex(of: "#") {
            let digits = lower[lower.index(after: hash)...]
            if (1...7).contains(digits.count), digits.allSatisfy(Self.isASCIIDigit), let number = Int(digits), number > 0 {
                let left = lower[..<hash].split(separator: "/").map(String.init)
                if left.isEmpty {
                    Self.add(String(number), to: &bareNumbers)
                } else if left.count == 2 {
                    let repo = Self.trimName(left[1])
                    if repo.count >= 2 {
                        Self.add("\(repo)#\(number)", to: &pullRequests)
                        Self.add(repo, to: &forgeRepos)
                    }
                }
            }
        }
        if shape.slash || shape.dash || shape.underscore, let branch = Self.branch(lower, recent: recent) {
            Self.add(branch, to: &branches)
            for key in Self.issueKeys(inBranch: branch) {
                Self.add(key, to: &issues)
                Self.add(key, to: &leadIssues)
            }
        }
        if shape.dot, let file = Self.file(lower) { Self.add(file, to: &files) }
        if shape.plain {
            if lower.utf8.count >= 2 { nameTokens.insert(lower) }
        } else {
            for token in Self.nameParts(lower) { nameTokens.insert(token) }
        }
        guard words.count < Self.maxWords else { return }
        let plainWords = shape.plain && !shape.upper ? [lower] : Self.words(chunk)
        for word in plainWords where wordSet.insert(word).inserted {
            words.append(word)
            if words.count >= Self.maxWords { break }
        }
    }

    private mutating func readURL(_ lower: String) {
        var rest = Substring(lower)
        for scheme in ["https://", "http://"] where rest.hasPrefix(scheme) { rest = rest.dropFirst(scheme.count) }
        if rest.hasPrefix("www.") { rest = rest.dropFirst(4) }
        let end = rest.firstIndex { $0 == "?" || $0 == "#" } ?? rest.endIndex
        let segments = rest[..<end].split(separator: "/").map(String.init)
        guard var host = segments.first, !host.contains("@") else { return }
        if let colon = host.firstIndex(of: ":") { host = String(host[..<colon]) }
        let path = Array(segments.dropFirst())
        if host == "localhost" || host.hasPrefix("127.") || host == "0.0.0.0" || host.hasSuffix(".local")
            || host.hasSuffix(".localhost") || Self.privateHosts.contains(where: { host == $0 || host.hasSuffix("." + $0) })
            || host.hasPrefix("google.")
        {
            return
        }
        switch host {
        case "github.com", "gitlab.com", "bitbucket.org":
            guard path.count >= 2 else { return }
            var repo = Self.trimName(path[1])
            if repo.hasSuffix(".git") { repo.removeLast(4) }
            guard repo.count >= 2 else { return }
            Self.add(repo, to: &forgeRepos)
            var tail = Array(path.dropFirst(2))
            if tail.first == "-" { tail.removeFirst() }
            if tail.count >= 2, ["pull", "pulls", "issues", "merge_requests"].contains(tail[0]), let number = Int(tail[1]), number > 0 {
                Self.add("\(repo)#\(number)", to: &pullRequests)
            }
            if tail.count >= 2, tail[0] == "tree" {
                let branch = tail.dropFirst().joined(separator: "/")
                if Self.isBranchShaped(branch), !Self.genericBranches.contains(branch) {
                    Self.add(branch, to: &branches)
                    for key in Self.issueKeys(inBranch: branch) {
                        Self.add(key, to: &issues)
                        Self.add(key, to: &leadIssues)
                    }
                }
            }
        case "figma.com":
            if path.count >= 2, ["file", "design", "proto", "board", "slides", "make"].contains(path[0]) {
                Self.add("figma:\(path[1])", to: &docLinks)
            }
        case "docs.google.com":
            if let d = path.firstIndex(of: "d"), d + 1 < path.count { Self.add("gdoc:\(path[d + 1])", to: &docLinks) }
        default:
            if host == "notion.so" || host.hasSuffix(".notion.site"), let last = path.last {
                let hex = last.suffix(32)
                if hex.count == 32, hex.allSatisfy(\.isHexDigit) { Self.add("notion:\(hex)", to: &docLinks) }
                return
            }
            if path.count >= 2 {
                Self.add("page:\(host)/\(path.prefix(4).joined(separator: "/"))", to: &pageLinks)
            }
        }
    }

    // MARK: Shapes

    /// Issue keys as trackers print them: `ENG-142`, `PAY-7`. Never `UTF-8`, `SHA-256` or a date.
    static func issueKeys(in chunk: String) -> [String] {
        let s = Array(chunk.unicodeScalars)
        var keys: [String] = []
        var i = 0
        while i < s.count {
            guard isUpper(s[i]), i == 0 || !isAlnum(s[i - 1]) else {
                i += 1
                continue
            }
            var j = i + 1
            while j < s.count, isUpper(s[j]) || isDigit(s[j]), j - i <= 10 { j += 1 }
            guard (2...10).contains(j - i), j < s.count, s[j] == "-" else {
                i = j
                continue
            }
            var k = j + 1
            while k < s.count, isDigit(s[k]), k - j <= 7 { k += 1 }
            let digits = k - j - 1
            if (1...6).contains(digits), k == s.count || !(isAlnum(s[k]) || s[k] == "-") {
                let prefix = String(String.UnicodeScalarView(s[i..<j]))
                let number = Int(String(String.UnicodeScalarView(s[(j + 1)..<k]))) ?? 0
                if number > 0, accepts(prefix: prefix) { add("\(prefix)-\(number)", to: &keys) }
            }
            i = k
        }
        return keys
    }

    /// `fix/eng-142-wallet-order` names ENG-142.
    static func issueKeys(inBranch branch: String) -> [String] {
        var keys: [String] = []
        for segment in branch.split(separator: "/") {
            let parts = segment.split(separator: "-", maxSplits: 2).map(String.init)
            guard parts.count >= 2, let first = parts[0].first, first.isASCII, first.isLetter,
                (2...10).contains(parts[0].count), parts[0].allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber) }),
                (1...6).contains(parts[1].count), parts[1].allSatisfy(isASCIIDigit), let number = Int(parts[1]), number > 0
            else { continue }
            let prefix = parts[0].uppercased()
            if accepts(prefix: prefix) { add("\(prefix)-\(number)", to: &keys) }
        }
        return keys
    }

    private static func accepts(prefix: String) -> Bool {
        prefix.unicodeScalars.filter(isUpper).count >= 2 && !deniedIssuePrefixes.contains(prefix)
    }

    static func branch(_ lower: String, recent: [String]) -> String? {
        var candidate = lower
        for prefix in ["refs/heads/", "remotes/origin/", "origin/"] where candidate.hasPrefix(prefix) {
            candidate.removeFirst(prefix.count)
        }
        guard isBranchShaped(candidate), !genericBranches.contains(candidate) else { return nil }
        let parts = candidate.split(separator: "/")
        if parts.count >= 2, branchPrefixes.contains(String(parts[0])) { return candidate }
        let last = recent.last
        let gitVerb = ["-b", "-c", "--create", "switch", "checkout"].contains(last ?? "") && recent.contains("git")
        let onBranch = last == "branch" && recent.dropLast().last == "on"
        let pushed = last == "origin" && recent.contains("push")
        guard gitVerb || onBranch || pushed, candidate.contains(where: { "-_/".contains($0) }) else { return nil }
        return candidate
    }

    static func isBranchShaped(_ s: String) -> Bool {
        guard (3...100).contains(s.count), let first = s.first, first.isASCII, first.isLetter || first.isNumber else { return false }
        guard s.allSatisfy({ ($0.isASCII && ($0.isLetter || $0.isNumber)) || "-_./".contains($0) }) else { return false }
        guard !s.contains("//"), !s.contains(".."), !s.hasSuffix("/"), !s.hasSuffix("."), s.contains(where: \.isLetter) else { return false }
        if let last = s.split(separator: "/").last, let dot = last.lastIndex(of: ".") {
            if fileExtensions.contains(String(last[last.index(after: dot)...])) { return false }
        }
        return true
    }

    /// A source file named on screen or in a command: `lens.rs`, `src/Moment.swift:42`.
    static func file(_ lower: String) -> String? {
        guard let last = lower.split(separator: "/").last, let name = last.split(separator: ":").first.map(String.init),
            let dot = name.lastIndex(of: "."), dot != name.startIndex
        else { return nil }
        let ext = String(name[name.index(after: dot)...])
        let stem = String(name[..<dot])
        guard fileExtensions.contains(ext), stem.count >= 2, stem.contains(where: \.isLetter),
            stem.allSatisfy({ $0.isLetter || $0.isNumber || "-_.+".contains($0) }),
            !genericFiles.contains(name), !genericStems.contains(stem)
        else { return nil }
        return name
    }

    /// Folder-like names a chunk holds, for matching project names: `~/code/checkout-web/src` holds `checkout-web`.
    static func nameParts(_ lower: String) -> [String] {
        var parts: [String] = []
        var current: [UInt8] = []
        func flush() {
            if !current.isEmpty {
                let part = trimName(String(decoding: current, as: UTF8.self))
                if part.utf8.count >= 2 { parts.append(part) }
                current.removeAll(keepingCapacity: true)
            }
        }
        for byte in lower.utf8 {
            switch byte {
            case 97...122, 48...57, 46, 95, 45: current.append(byte)
            default: flush()
            }
        }
        flush()
        return parts
    }

    /// Plain words, with `camelCase` split, lowercased.
    static func words(_ chunk: String) -> [String] {
        var out: [String] = []
        guard !chunk.utf8.contains(where: { $0 >= 128 }) else { return unicodeWords(chunk) }
        var current: [UInt8] = []
        var previousLower = false
        func flush() {
            if !current.isEmpty { out.append(String(decoding: current, as: UTF8.self)) }
            current.removeAll(keepingCapacity: true)
        }
        for byte in chunk.utf8 {
            let lower = (97...122).contains(byte)
            let upper = (65...90).contains(byte)
            guard lower || upper || (48...57).contains(byte) else {
                flush()
                previousLower = false
                continue
            }
            if previousLower, upper { flush() }
            current.append(upper ? byte + 32 : byte)
            previousLower = lower
        }
        flush()
        return out
    }

    private static func unicodeWords(_ chunk: String) -> [String] {
        var out: [String] = []
        var current = String.UnicodeScalarView()
        var previousLower = false
        func flush() {
            if !current.isEmpty { out.append(String(current).lowercased()) }
            current = String.UnicodeScalarView()
        }
        for scalar in chunk.unicodeScalars {
            let letter = scalar.properties.isAlphabetic
            let digit = scalar.properties.numericType == .decimal
            guard letter || digit else {
                flush()
                previousLower = false
                continue
            }
            if previousLower, scalar.properties.isUppercase { flush() }
            current.append(scalar)
            previousLower = scalar.properties.isLowercase
        }
        flush()
        return out
    }

    static func trimName(_ name: String) -> String {
        name.trimmingCharacters(in: nameTrim)
    }

    // MARK: Chunks

    /// The text split at spaces and punctuation that never sits inside an identifier, a path or a URL,
    /// reading at most `limit` characters.
    static func chunks(of text: String, limit: Int) -> [String] {
        let scalars = text.unicodeScalars
        var result: [String] = []
        var start: String.UnicodeScalarView.Index?
        var index = scalars.startIndex
        var seen = 0
        while index != scalars.endIndex, seen < limit {
            seen += 1
            if isSeparator(scalars[index]) {
                if let from = start {
                    let chunk = trimChunk(String(Substring(scalars[from..<index])))
                    if !chunk.isEmpty { result.append(chunk) }
                    start = nil
                }
            } else if start == nil {
                start = index
            }
            scalars.formIndex(after: &index)
        }
        if let from = start {
            let chunk = trimChunk(String(Substring(scalars[from..<index])))
            if !chunk.isEmpty { result.append(chunk) }
        }
        return result
    }

    private static func isSeparator(_ s: Unicode.Scalar) -> Bool {
        if s.isASCII {
            switch s.value {
            case 0...32, 127, 33, 34, 39, 40, 41, 42, 44, 59, 60, 62, 91, 93, 96, 123, 124, 125: return true
            default: return false
            }
        }
        switch s {
        case "\u{2014}", "\u{2013}", "\u{00B7}", "\u{2022}", "\u{201C}", "\u{201D}", "\u{2018}", "\u{2019}", "\u{00AB}",
            "\u{00BB}", "\u{2026}":
            return true
        default:
            if s.properties.isWhitespace { return true }
            let category = s.properties.generalCategory
            return category == .control || category == .format
        }
    }

    private static func trimChunk(_ chunk: String) -> String {
        guard let last = chunk.utf8.last, let first = chunk.utf8.first else { return chunk }
        // `.` `:` `?` `,` end a sentence, not an identifier; a leading `:` is a label's tail.
        guard [46, 58, 63, 44].contains(last) || first == 58 else { return chunk }
        var chunk = Substring(chunk)
        while let last = chunk.last, ".:?,".contains(last) { chunk.removeLast() }
        while let first = chunk.first, first == ":" { chunk.removeFirst() }
        return String(chunk)
    }

    private static func looksLikeURL(_ lower: String) -> Bool {
        lower.hasPrefix("http://") || lower.hasPrefix("https://") || lower.hasPrefix("www.")
            || forgeHosts.contains { lower.hasPrefix($0) }
    }

    private static func add(_ value: String, to list: inout [String]) {
        if list.count < 8, !list.contains(value) { list.append(value) }
    }

    private static let nameTrim = CharacterSet(charactersIn: "._-~:")

    private static func isASCIIDigit(_ c: Character) -> Bool { c.isASCII && c.isNumber }
    private static func isUpper(_ s: Unicode.Scalar) -> Bool { s.value >= 65 && s.value <= 90 }
    private static func isDigit(_ s: Unicode.Scalar) -> Bool { s.value >= 48 && s.value <= 57 }
    private static func isAlnum(_ s: Unicode.Scalar) -> Bool { s.properties.isAlphabetic || s.properties.numericType == .decimal }

    // MARK: Vocabulary

    private static let forgeHosts = [
        "github.com/", "gitlab.com/", "bitbucket.org/", "linear.app/", "figma.com/", "docs.google.com/", "notion.so/",
    ]

    /// Personal, social and search pages never link two pieces of work.
    private static let privateHosts = [
        "bing.com", "duckduckgo.com", "kagi.com", "search.brave.com", "perplexity.ai", "chatgpt.com", "chat.openai.com",
        "claude.ai", "mail.google.com", "outlook.office.com", "outlook.live.com", "calendar.google.com",
        "web.whatsapp.com", "app.slack.com", "teams.microsoft.com", "discord.com", "youtube.com", "twitter.com", "x.com",
        "facebook.com", "instagram.com", "linkedin.com", "reddit.com", "accounts.google.com", "meet.google.com",
        "zoom.us",
    ]

    static let branchPrefixes: Set<String> = [
        "feat", "feature", "fix", "bugfix", "hotfix", "chore", "refactor", "release", "wip", "spike", "exp", "perf",
        "improvement", "codex", "claude",
    ]

    static let genericBranches: Set<String> = [
        "main", "master", "develop", "development", "dev", "trunk", "head", "staging", "stage", "production", "prod",
        "release", "gh-pages", "origin", "upstream",
    ]

    private static let deniedIssuePrefixes: Set<String> = [
        "UTF", "ISO", "SHA", "RFC", "HTTP", "HTTPS", "TLS", "SSL", "AES", "RSA", "MD", "GPT", "ES", "ECMA", "IPV", "COVID",
        "CVE", "CWE", "UTC", "GMT", "MP", "PEP", "ARM", "USB", "HDMI", "PCI", "DDR", "LTE", "PR", "MR", "FY", "CY", "WK",
        "IEEE", "ANSI", "WCAG", "CSS", "HTML", "IOS", "OS", "QT", "VT", "RC", "LTS", "TS", "JS", "PY", "AM", "PM", "GEN",
        "VER", "TOP", "NO", "NR", "DM", "BC", "AD",
    ]

    static let fileExtensions: Set<String> = [
        "swift", "rs", "ts", "tsx", "js", "jsx", "mjs", "py", "go", "rb", "java", "kt", "m", "mm", "h", "c", "cc", "cpp",
        "cs", "php", "vue", "svelte", "css", "scss", "html", "md", "mdx", "json", "yaml", "yml", "toml", "sql", "sh",
        "proto", "graphql", "ex", "exs", "dart", "scala", "lua", "zig", "fig", "sketch", "pdf",
    ]

    private static let genericFiles: Set<String> = [
        "readme.md", "package.json", "package-lock.json", "cargo.toml", "cargo.lock", "mod.rs", "lib.rs", "main.rs",
        "__init__.py", "setup.py", "changelog.md", "agents.md", "claude.md", "tsconfig.json", "makefile",
        "pnpm-lock.yaml", "yarn.lock", "license.md", "contributing.md",
    ]

    private static let genericStems: Set<String> = [
        "index", "main", "app", "utils", "util", "helpers", "types", "styles", "config", "test", "tests", "spec",
        "constants", "common", "shared", "untitled",
    ]
}

/// Normalizes plain words into comparable terms: lowercase, light stemming, and no words that every
/// task shares.
enum WorkTerms {
    static func term(_ word: String) -> String? {
        var length = 0
        var letters = 0
        var digits = 0
        var hex = true
        for scalar in word.unicodeScalars {
            length += 1
            if scalar.properties.numericType == .decimal {
                digits += 1
            } else if scalar.properties.isAlphabetic {
                letters += 1
                if !("a"..."f").contains(scalar) { hex = false }
            } else {
                hex = false
            }
        }
        guard (3...24).contains(length), letters > 0, digits * 2 < length, !(hex && length >= 7) else { return nil }
        guard !stopwords.contains(word) else { return nil }
        let stemmed = stem(word)
        guard stemmed.count >= 3, !stopwords.contains(stemmed) else { return nil }
        return stemmed
    }

    static func stem(_ word: String) -> String {
        var w = word
        if w.hasSuffix("ies"), w.count > 4 { return String(w.dropLast(3)) + "y" }
        if w.hasSuffix("sses") { return String(w.dropLast(2)) }
        if w.hasSuffix("ing"), w.count >= 6 {
            w.removeLast(3)
            return undouble(w)
        }
        if w.hasSuffix("ed"), w.count >= 5 {
            w.removeLast(2)
            return undouble(w)
        }
        if w.hasSuffix("s"), !w.hasSuffix("ss"), !w.hasSuffix("us"), !w.hasSuffix("is"), w.count >= 4 {
            w.removeLast()
        }
        return w
    }

    private static func undouble(_ w: String) -> String {
        let tail = w.suffix(2)
        if tail.count == 2, tail.first == tail.last, let last = tail.last, !"lsz".contains(last), !"aeiou".contains(last) {
            return String(w.dropLast())
        }
        return w
    }

    static let stopwords: Set<String> = [
        // English
        "the", "and", "for", "are", "but", "not", "you", "all", "any", "can", "had", "her", "was", "one", "our", "out",
        "day", "get", "has", "him", "his", "how", "man", "new", "now", "old", "see", "two", "way", "who", "boy", "did",
        "its", "let", "put", "say", "she", "too", "use", "yes", "yet", "via", "per", "off", "own", "why", "may", "few",
        "that", "with", "have", "this", "will", "your", "from", "they", "know", "want", "been", "good", "much", "some",
        "time", "very", "when", "come", "here", "just", "like", "long", "make", "many", "more", "most", "only", "over",
        "such", "take", "than", "them", "well", "were", "what", "which", "while", "would", "there", "their", "these",
        "those", "then", "into", "onto", "about", "after", "again", "also", "before", "being", "below", "above",
        "between", "both", "could", "does", "doing", "done", "down", "each", "even", "every", "first", "last", "next",
        "same", "should", "still", "through", "under", "until", "upon", "where", "whether", "without", "within",
        "other", "another", "please", "thanks", "thank", "maybe", "really", "think", "look", "looks", "need", "needs",
        "able", "already", "always", "never", "anything", "something", "nothing", "everything", "because", "since",
        "though", "although", "instead", "rather", "whose", "whom", "lets", "it's", "don", "didn",
        "doesn", "isn", "wasn", "aren", "won", "can't", "cannot", "etc", "okay", "sure", "right", "left",
        "today", "yesterday", "tomorrow", "morning", "afternoon", "evening", "week", "weeks", "month", "year", "hour",
        "hours", "minute", "minutes", "seconds", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday",
        "sunday", "lunch", "soon", "later", "keep", "kept", "made", "work", "working", "works",
        "thing", "things", "stuff", "help", "used", "using", "try", "trying", "tried", "check", "checking",
        "find", "found", "show", "shows", "showing", "read", "reads", "write", "writes", "open", "opened", "close",
        "closed", "start", "started", "stop", "end", "ended", "set", "sets", "gets", "got", "run", "runs",
        "running", "ran", "call", "calls", "called", "give", "gave", "tell", "told", "ask", "asked", "seems", "seem",
        "explain", "what's", "how's", "here's", "there's", "you're", "we're", "i'm", "i've", "i'll",
        // Development chrome
        "file", "files", "line", "lines", "changed", "change", "changes", "insertion", "insertions", "deletion",
        "deletions", "commit", "commits", "merge", "merged", "branch", "branches", "pull", "push", "request",
        "requests", "update", "updated", "updates", "fix", "fixed", "fixes", "add", "added", "adds", "remove",
        "removed", "removes", "test", "tests", "testing", "passed", "failed", "error", "errors", "warning", "warnings",
        "build", "building", "built", "result", "results", "main", "master", "origin", "head", "true", "false",
        "null", "nil", "none", "return", "func", "function", "var", "const", "class", "struct", "public",
        "private", "static", "import", "export", "default", "string", "int", "bool", "void", "self", "async", "await",
        "todo", "wip", "src", "lib", "bin", "tmp", "dev", "app", "apps", "code", "repo", "repos", "project",
        "projects", "version", "release", "ok", "item", "items", "value", "values", "data", "type", "types",
        "name", "names", "list", "status", "issue", "issues", "comment", "comments", "review",
        "reviews", "draft", "note", "notes", "doc", "docs", "page", "pages", "section", "question", "questions",
        "http", "https", "www", "com", "org", "net", "html", "json", "swift", "rust", "python", "typescript",
        "javascript", "bash", "zsh", "git", "npm", "pnpm", "yarn", "cargo", "sudo", "brew", "ssh", "users",
        "home", "desktop", "documents", "downloads", "library", "volumes",
        // Window chrome
        "window", "windows", "tab", "tabs", "view", "edit", "edited", "menu", "untitled", "chrome", "safari",
        "firefox", "browser", "editor", "terminal", "slack", "github", "gitlab", "linear", "figma", "notion",
        "google", "search", "settings", "preferences", "inbox", "screen", "visible", "text", "button", "click",
        "loading", "back", "forward", "reload", "share", "copy", "paste", "save", "saved", "cancel",
        "claude", "codex", "cursor", "gemini", "agent", "agents", "assistant", "prompt", "reply", "chat",
    ]
}
