import Foundation

/// One captured item as evidence for a task: where it came from, when, and the identifiers it carries.
struct WorkEvidence {
    let item: MomentItem
    /// Index into the moments being read.
    let moment: Int
    let surface: WorkSurface
    let time: Double
    /// The kept copy, when this item repeats another one.
    var duplicateOf: Int?
    var linkable: Bool
    var issue: String?
    /// The item is about its issue (a tracker page, a key it leads with, a branch carrying it), not
    /// mentioning it in passing. Only such items carry a task across repositories.
    let issueIsPrimary: Bool
    var branch: String?
    var project: String?
    var pullRequest: String?
    let docLinks: [String]
    let pageLinks: [String]
    let files: [String]
    let terms: [String]
    /// Terms shared with other items and not common to every task, sorted.
    var keyTerms: [String] = []
    let titleNames: Set<String>
    let bodyNames: Set<String>
    let forgeRepos: [String]
    let bareNumbers: [String]
    let homeNames: Set<String>

    init(item: MomentItem, moment: Int, terms cache: inout [String: String]) {
        self.item = item
        self.moment = moment
        let surface = WorkSurface(item)
        self.surface = surface
        time = item.capturedAt.timeIntervalSinceReferenceDate
        let title = WorkTextScan(item.title, limit: 300)
        let body = WorkTextScan(item.body, limit: surface == .agentReply ? 300 : 900)
        let issues = Self.merged(title.issues, body.issues)
        // An item that names many issues is a list (a board, an inbox), not work on any one of them.
        linkable = surface.isLinkable && issues.count < 3
        let issue = issues.count == 1 ? issues[0] : (title.issues.count == 1 && issues.count == 2 ? title.issues[0] : nil)
        self.issue = issue
        issueIsPrimary = issue.map { key in
            title.leadIssues.contains(key) || (surface == .tracker && title.issues.contains(key))
                || (body.leadIssues.contains(key) && !body.branches.isEmpty)
        } ?? false
        let branches = Self.merged(title.branches, body.branches)
        branch = branches.count == 1 ? branches[0] : nil
        let pulls = Self.merged(title.pullRequests, body.pullRequests)
        pullRequest = pulls.count == 1 ? pulls[0] : nil
        docLinks = Array(Self.merged(title.docLinks, body.docLinks).prefix(4))
        pageLinks = Array(Self.merged(title.pageLinks, body.pageLinks).prefix(4))
        files = Array(Self.merged(title.files, body.files).prefix(6))
        forgeRepos = Self.merged(title.forgeRepos, body.forgeRepos)
        bareNumbers = Self.merged(title.bareNumbers, body.bareNumbers)
        titleNames = title.nameTokens
        bodyNames = body.nameTokens
        homeNames = title.homeNames.union(body.homeNames)
        let appWords = Set(WorkTextScan.words(item.app.name).flatMap { [$0, WorkTerms.stem($0)] })
        var seen: Set<String> = []
        var terms: [String] = []
        for word in title.words + body.words {
            let term: String
            if let known = cache[word] {
                term = known
            } else {
                term = WorkTerms.term(word) ?? ""
                cache[word] = term
            }
            guard !term.isEmpty, !appWords.contains(term), seen.insert(term).inserted else { continue }
            terms.append(term)
            if terms.count >= 40 { break }
        }
        self.terms = terms
    }

    var hasAnchor: Bool { issue != nil || branch != nil || project != nil || pullRequest != nil || !docLinks.isEmpty }

    private static func merged(_ first: [String], _ second: [String]) -> [String] {
        var out = first
        for value in second where !out.contains(value) { out.append(value) }
        return out
    }
}

/// How two items are related, strongest first.
enum WorkLink: Int, Comparable {
    case issue, pullRequest, branch, doc, file, page, project, terms, nearby

    static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }

    var weight: Double {
        switch self {
        case .issue: 10
        case .pullRequest: 9
        case .branch: 8
        case .doc: 6
        case .file: 4
        case .page: 3.5
        case .project: 3
        case .terms: 1
        case .nearby: 1.2
        }
    }

    /// Past this, two items are not linked this way: an extended break splits a task unless an
    /// explicit identifier carries it across.
    var maxGap: Double {
        switch self {
        case .issue, .pullRequest, .branch, .doc: WorkSuggestionEngine.strongGap
        case .file, .page, .project: WorkSuggestionEngine.weakGap
        case .terms: WorkSuggestionEngine.termGap
        case .nearby: WorkSuggestionEngine.nearbyGap
        }
    }
}

/// Recognises tasks in recent moments. Pure and bounded: at most `maxRecentMoments` moments,
/// `maxItemsPerMoment` items each and `maxItems` items in all, with a fixed number of links per
/// identifier, so the work grows about linearly with what is read.
struct WorkSuggestionEngine {
    static let maxItemsPerMoment = 40
    static let maxItems = 1_600
    static let lookback: Double = 10 * 86_400
    static let staleAfter: Double = 4 * 86_400
    static let strongGap: Double = 7 * 86_400
    static let weakGap: Double = 5 * 3_600
    static let termGap: Double = 3 * 3_600
    static let nearbyGap: Double = 10 * 60
    static let duplicateGap: Double = 2 * 3_600
    static let neighbors = 3
    static let termNeighbors = 4

    let now: Date

    func suggestions(from input: [Moment]) -> [WorkSuggestion] {
        var analysis = WorkAnalysis(moments: Self.newest(input), now: now.timeIntervalSinceReferenceDate)
        guard !analysis.evidence.isEmpty else { return [] }
        analysis.resolveProjects()
        analysis.markDuplicates()
        analysis.weighTerms()
        analysis.cluster(analysis.links())
        return analysis.suggestions()
    }

    /// The newest moments, each once.
    static func newest(_ input: [Moment]) -> [Moment] {
        func latest(_ moment: Moment) -> Date { moment.items.first?.capturedAt ?? moment.startedAt }
        let ordered = input.sorted { lhs, rhs in
            let left = latest(lhs)
            let right = latest(rhs)
            return left != right ? left > right : lhs.id < rhs.id
        }
        var seen: Set<Moment.ID> = []
        var out: [Moment] = []
        for moment in ordered where seen.insert(moment.id).inserted {
            out.append(moment)
            if out.count == WorkSuggestion.maxRecentMoments { break }
        }
        return out
    }

    static func proximity(_ gap: Double) -> Double {
        switch gap {
        case ...600: 1.0
        case ...1_800: 0.85
        case ...7_200: 0.7
        case ...18_000: 0.5
        case ...86_400: 0.3
        default: 0.15
        }
    }
}

struct WorkEdge {
    let a: Int
    let b: Int
    let link: WorkLink
    let weight: Double
    let gap: Double
    /// Holds across repositories and branches: a pull request, or an issue both items are about.
    let isExplicit: Bool
}

/// The state of one run: evidence, links, clusters.
struct WorkAnalysis {
    let moments: [Moment]
    let now: Double
    private(set) var evidence: [WorkEvidence] = []
    /// When each item was captured, by evidence index: read in every hot loop.
    private var times: [Double] = []
    /// Moments holding items that were not read, so they cannot be shown whole.
    private var partial: Set<Int> = []
    private var momentEvidence: [[Int]]
    private var projectInfo: [String: ProjectInfo] = [:]
    private var parent: [Int] = []
    private var clusterKeys: [Int: ClusterKeys] = [:]

    struct ProjectInfo {
        var fromGit = false
        var fromForge = false
        /// An agent ran there.
        var fromAgent = false
        var fromNote = false
        var mentioned = false

        /// Code lives there: a repository, a forge, or a folder an agent ran in. A notes folder alone
        /// (a vault) is not a project.
        var isCode: Bool { fromGit || fromForge || fromAgent }

        /// Safe to name in a title: a repository, a forge, or a folder the person's own windows or
        /// commands also named.
        var isConfirmed: Bool { fromGit || fromForge || ((fromAgent || fromNote) && mentioned) }
    }

    struct ClusterKeys {
        var issues: Set<String> = []
        var projects: Set<String> = []
        var branches: Set<String> = []
        var pullRequests: Set<String> = []

        mutating func absorb(_ other: ClusterKeys) {
            issues.formUnion(other.issues)
            projects.formUnion(other.projects)
            branches.formUnion(other.branches)
            pullRequests.formUnion(other.pullRequests)
        }
    }

    init(moments: [Moment], now: Double) {
        self.moments = moments
        self.now = now
        momentEvidence = Array(repeating: [], count: moments.count)
        var seen: Set<String> = []
        var cache: [String: String] = [:]
        let oldest = now - WorkSuggestionEngine.lookback
        let newest = now + 86_400
        for (index, moment) in moments.enumerated() {
            var taken = 0
            for item in moment.items {
                guard evidence.count < WorkSuggestionEngine.maxItems, taken < WorkSuggestionEngine.maxItemsPerMoment else {
                    partial.insert(index)
                    break
                }
                let time = item.capturedAt.timeIntervalSinceReferenceDate
                guard time >= oldest, time <= newest, seen.insert(item.id).inserted else {
                    partial.insert(index)
                    continue
                }
                taken += 1
                momentEvidence[index].append(evidence.count)
                evidence.append(WorkEvidence(item: item, moment: index, terms: &cache))
                times.append(time)
            }
        }
    }

    // MARK: Projects

    mutating func resolveProjects() {
        let home = evidence.reduce(into: Set<String>()) { $0.formUnion($1.homeNames) }
        for e in evidence where e.item.kind != .appshot {
            guard let place = Self.meaningfulPlace(e.item.place, home: home) else { continue }
            switch e.surface {
            case .commit: projectInfo[place, default: ProjectInfo()].fromGit = true
            case .note: projectInfo[place, default: ProjectInfo()].fromNote = true
            case .agent, .agentReply: projectInfo[place, default: ProjectInfo()].fromAgent = true
            default: break
            }
        }
        for e in evidence {
            for repo in e.forgeRepos where Self.meaningfulPlace(repo, home: home) == repo {
                projectInfo[repo, default: ProjectInfo()].fromForge = true
            }
        }
        let matchable = Set(projectInfo.keys.filter { projectInfo[$0]?.isCode == true && Self.isMatchableName($0) })
        for index in evidence.indices {
            var e = evidence[index]
            if e.item.kind != .appshot, let place = Self.meaningfulPlace(e.item.place, home: home), projectInfo[place]?.isCode == true {
                e.project = place
            } else if e.linkable, !e.surface.isExplicitOnly {
                let forge = e.forgeRepos.filter { projectInfo[$0] != nil }
                if forge.count == 1 {
                    e.project = forge[0]
                } else if forge.isEmpty {
                    let inTitle = matchable.intersection(e.titleNames)
                    let inBody = inTitle.isEmpty ? matchable.intersection(e.bodyNames) : []
                    if let name = inTitle.count == 1 ? inTitle.first : (inBody.count == 1 ? inBody.first : nil) {
                        e.project = name
                        projectInfo[name]?.mentioned = true
                    }
                }
            }
            if e.pullRequest == nil, e.bareNumbers.count == 1, let project = e.project, Self.readsPullNumbers(e.surface) {
                e.pullRequest = "\(project)#\(e.bareNumbers[0])"
            }
            evidence[index] = e
        }
    }

    private static func readsPullNumbers(_ surface: WorkSurface) -> Bool {
        switch surface {
        case .commit, .browser, .tracker, .docs, .window, .terminal, .shell: true
        default: false
        }
    }

    /// The folder a commit, chat or note was stored under, when it names a project and not a
    /// history file, an agent's fallback, an encoded path or someone's home folder.
    static func meaningfulPlace(_ place: String?, home: Set<String>) -> String? {
        guard let place else { return nil }
        let name = place.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard (2...64).contains(name.count), let first = name.first, first != "-", first != ".", first != "~" else { return nil }
        guard !name.contains("/"), !name.contains("\\"), !name.contains("@"), !name.hasPrefix("users"), !name.contains("-users-"),
            !name.hasPrefix("home-"), !name.hasSuffix("history"), !genericPlaces.contains(name), !home.contains(name)
        else { return nil }
        return name
    }

    /// Names safe to look for in free text: long enough and not an everyday word.
    private static func isMatchableName(_ name: String) -> Bool {
        name.count >= 3 && name.contains(where: \.isLetter) && !name.contains(" ") && !genericProjectNames.contains(name)
            && !WorkTerms.stopwords.contains(name)
    }

    private static let genericPlaces: Set<String> = [
        "markdown", "notes", "note", "claude", "codex", "cursor", "gemini", "opencode", "aider", "goose", "amp", "cline",
        "copilot", "droid", "pi", "fallback", "transcripts", "transcript", "home", "desktop", "documents", "downloads",
        "tmp", "temp", "src", "code", "dev", "projects", "repos", "work", "workspace", "users", "root", "shell", "window",
        "windows", "git", "other", "unknown", "default", "untitled",
    ]

    private static let genericProjectNames: Set<String> = [
        "web", "api", "app", "apps", "docs", "site", "server", "client", "frontend", "backend", "core", "infra", "test",
        "tests", "demo", "main", "ui", "lib", "libs", "tools", "scripts", "config", "data", "design", "mobile", "ios",
        "android", "cli", "sdk", "service", "services", "platform", "website", "blog", "notes", "playground", "sandbox",
    ]

    // MARK: Duplicates and terms

    mutating func markDuplicates() {
        var byID: [String: Int] = [:]
        for (index, e) in evidence.enumerated() { byID[e.item.id] = index }
        var kept: [String: Int] = [:]
        for index in evidence.indices {
            let e = evidence[index]
            if let original = e.item.nearDuplicateOf, let other = byID[original], other != index {
                evidence[index].duplicateOf = other
                continue
            }
            let print = Self.fingerprint(e)
            if let other = kept[print], abs(times[other] - times[index]) <= WorkSuggestionEngine.duplicateGap {
                evidence[index].duplicateOf = other
            } else {
                kept[print] = index
            }
        }
        // Follow chains to the kept copy; break cycles at the newest item.
        for index in evidence.indices {
            var current = index
            var steps = 0
            while let next = evidence[current].duplicateOf, steps < 8 {
                current = next
                steps += 1
            }
            evidence[index].duplicateOf = current == index || steps >= 8 ? nil : current
        }
        for index in evidence.indices where evidence[index].duplicateOf != nil {
            if let target = evidence[index].duplicateOf, evidence[target].duplicateOf != nil { evidence[index].duplicateOf = nil }
        }
    }

    private static func fingerprint(_ e: WorkEvidence) -> String {
        func normal(_ text: String, _ limit: Int) -> String { String(decoding: text.utf8.prefix(limit), as: UTF8.self).lowercased() }
        return "\(e.surface.family.rawValue)|\(e.item.app.name.lowercased())|\(normal(e.item.title, 200))|\(normal(e.item.body, 240))"
    }

    func canonical(_ index: Int) -> Int { evidence[index].duplicateOf ?? index }

    private func isActive(_ index: Int) -> Bool { evidence[index].duplicateOf == nil && evidence[index].linkable }

    mutating func weighTerms() {
        var itemCount: [String: Int] = [:]
        var momentTerms: [Int: Set<String>] = [:]
        for index in evidence.indices where isActive(index) && !evidence[index].surface.isExplicitOnly {
            for term in evidence[index].terms {
                itemCount[term, default: 0] += 1
                momentTerms[evidence[index].moment, default: []].insert(term)
            }
        }
        var momentCount: [String: Int] = [:]
        for terms in momentTerms.values {
            for term in terms { momentCount[term, default: 0] += 1 }
        }
        let common = max(4, Int(Double(moments.count) * 0.3))
        for index in evidence.indices where isActive(index) && !evidence[index].surface.isExplicitOnly {
            evidence[index].keyTerms = evidence[index].terms
                .filter { (itemCount[$0] ?? 0) >= 2 && (momentCount[$0] ?? 0) <= common }
                .sorted()
        }
    }

    // MARK: Links

    func links() -> [WorkEdge] {
        struct Key: Hashable, Comparable {
            let link: WorkLink
            let value: String
            static func < (lhs: Key, rhs: Key) -> Bool { (lhs.link.rawValue, lhs.value) < (rhs.link.rawValue, rhs.value) }
        }
        var postings: [Key: [Int]] = [:]
        var termPostings: [String: [Int]] = [:]
        for index in evidence.indices where isActive(index) {
            let e = evidence[index]
            if let value = e.issue { postings[Key(link: .issue, value: value), default: []].append(index) }
            if let value = e.pullRequest { postings[Key(link: .pullRequest, value: value), default: []].append(index) }
            if let value = e.branch { postings[Key(link: .branch, value: value), default: []].append(index) }
            for value in e.docLinks { postings[Key(link: .doc, value: value), default: []].append(index) }
            guard !e.surface.isExplicitOnly else { continue }
            for value in e.files { postings[Key(link: .file, value: value), default: []].append(index) }
            for value in e.pageLinks { postings[Key(link: .page, value: value), default: []].append(index) }
            if let value = e.project { postings[Key(link: .project, value: value), default: []].append(index) }
            for term in e.keyTerms { termPostings[term, default: []].append(index) }
        }
        var edges: [WorkEdge] = []
        for key in postings.keys.sorted() {
            let list = byTime(postings[key] ?? [])
            for (position, a) in list.enumerated() {
                for b in list.dropFirst(position + 1).prefix(WorkSuggestionEngine.neighbors) {
                    let gap = times[b] - times[a]
                    guard gap <= key.link.maxGap else { break }
                    edges.append(edge(a, b, key.link, key.link.weight, gap))
                }
            }
        }
        let count = evidence.count
        var shared: [Int: Int] = [:]
        for term in termPostings.keys.sorted() {
            let list = byTime(termPostings[term] ?? [])
            for (position, a) in list.enumerated() {
                for b in list.dropFirst(position + 1).prefix(WorkSuggestionEngine.termNeighbors) {
                    guard times[b] - times[a] <= WorkSuggestionEngine.termGap else { break }
                    shared[min(a, b) * count + max(a, b), default: 0] += 1
                }
            }
        }
        for pair in shared.keys.sorted() {
            let a = pair / count
            let b = pair % count
            let terms = shared[pair] ?? 0
            let gap = abs(times[b] - times[a])
            let needed = evidence[a].surface.isAmbient || evidence[b].surface.isAmbient ? 3 : 2
            if terms >= needed {
                edges.append(edge(a, b, .terms, min(3.4, 1.0 + 0.6 * Double(terms)), gap))
            } else if terms >= 1, evidence[a].moment == evidence[b].moment, gap <= WorkSuggestionEngine.nearbyGap,
                evidence[a].surface.isDevelopment, evidence[b].surface.isDevelopment
            {
                edges.append(edge(a, b, .nearby, WorkLink.nearby.weight, gap))
            }
        }
        return edges.sorted { lhs, rhs in
            if lhs.weight != rhs.weight { return lhs.weight > rhs.weight }
            if lhs.gap != rhs.gap { return lhs.gap < rhs.gap }
            if lhs.link != rhs.link { return lhs.link < rhs.link }
            if lhs.a != rhs.a { return lhs.a < rhs.a }
            return lhs.b < rhs.b
        }
    }

    private func edge(_ a: Int, _ b: Int, _ link: WorkLink, _ weight: Double, _ gap: Double) -> WorkEdge {
        let explicit = link == .pullRequest || (link == .issue && evidence[a].issueIsPrimary && evidence[b].issueIsPrimary)
        return WorkEdge(
            a: min(a, b), b: max(a, b), link: link, weight: weight * WorkSuggestionEngine.proximity(abs(gap)), gap: abs(gap),
            isExplicit: explicit)
    }

    private func byTime(_ list: [Int]) -> [Int] {
        list.sorted { times[$0] != times[$1] ? times[$0] < times[$1] : $0 < $1 }
    }

    // MARK: Clusters

    /// Joins items strongest link first, and never across a conflict: two different issue keys, or,
    /// unless a shared pull request or an issue both items are about says otherwise, two different
    /// projects, branches or pull requests.
    mutating func cluster(_ edges: [WorkEdge]) {
        parent = Array(evidence.indices)
        var size = Array(repeating: 1, count: evidence.count)
        for index in evidence.indices where isActive(index) {
            let e = evidence[index]
            var keys = ClusterKeys()
            if let issue = e.issue { keys.issues.insert(issue) }
            if let project = e.project { keys.projects.insert(project) }
            if let branch = e.branch { keys.branches.insert(branch) }
            if let pull = e.pullRequest { keys.pullRequests.insert(pull) }
            clusterKeys[index] = keys
        }
        for edge in edges {
            let a = root(edge.a)
            let b = root(edge.b)
            guard a != b, let left = clusterKeys[a], let right = clusterKeys[b], Self.compatible(left, right, explicit: edge.isExplicit)
            else { continue }
            let (big, small) = size[a] >= size[b] ? (a, b) : (b, a)
            parent[small] = big
            size[big] += size[small]
            var merged = left
            merged.absorb(right)
            clusterKeys[big] = merged
            clusterKeys[small] = nil
        }
    }

    private static func compatible(_ x: ClusterKeys, _ y: ClusterKeys, explicit: Bool) -> Bool {
        if conflict(x.issues, y.issues) { return false }
        if explicit { return true }
        return !conflict(x.projects, y.projects) && !conflict(x.branches, y.branches) && !conflict(x.pullRequests, y.pullRequests)
    }

    private static func conflict(_ a: Set<String>, _ b: Set<String>) -> Bool { !a.isEmpty && !b.isEmpty && a.isDisjoint(with: b) }

    mutating func root(_ index: Int) -> Int {
        var current = index
        while parent[current] != current { current = parent[current] }
        var walk = index
        while parent[walk] != current {
            let next = parent[walk]
            parent[walk] = current
            walk = next
        }
        return current
    }

    // MARK: Suggestions

    struct Candidate {
        var members: [Int]
        var latest: Double
        var strength: Double
        var families: Set<WorkSurface>
        var momentIndexes: Set<Int>
        var score: Double
    }

    mutating func suggestions() -> [WorkSuggestion] {
        var groups: [Int: [Int]] = [:]
        for index in evidence.indices where isActive(index) { groups[root(index), default: []].append(index) }
        var candidates: [Candidate] = []
        for key in groups.keys.sorted() {
            guard let members = groups[key], let candidate = evaluate(members) else { continue }
            candidates.append(candidate)
        }
        candidates.sort { lhs, rhs in
            if lhs.score != rhs.score { return lhs.score > rhs.score }
            if lhs.latest != rhs.latest { return lhs.latest > rhs.latest }
            return lhs.members[0] < rhs.members[0]
        }
        var clusterOf: [Int: Int] = [:]
        for (position, candidate) in candidates.enumerated() {
            for member in candidate.members { clusterOf[member] = position }
        }
        var out: [WorkSuggestion] = []
        var titles: Set<String> = []
        var ids: Set<String> = []
        for (position, candidate) in candidates.enumerated() {
            guard out.count < WorkSuggestion.maxSuggestions else { break }
            let picture = WorkTaskPicture(candidate.members.map { evidence[$0] }, projects: projectInfo, now: now)
            guard let title = WorkSuggestionText.title(for: picture) else { continue }
            guard titles.insert(title.lowercased()).inserted else { continue }
            let shown = representatives(candidate, position: position, clusterOf: clusterOf)
            guard !shown.isEmpty else { continue }
            var id = WorkSuggestionText.stableID(picture.anchor)
            if !ids.insert(id).inserted {
                id = WorkSuggestionText.stableID(picture.anchor + "|" + picture.oldestItemID)
                guard ids.insert(id).inserted else { continue }
            }
            out.append(WorkSuggestion(id: id, title: title, summary: WorkSuggestionText.summary(for: picture), moments: shown))
        }
        return out
    }

    /// A cluster is a likely task when it has an anchor, three or more items, more than one kind of
    /// evidence (or steady work across moments), enough weight, and recent activity.
    private func evaluate(_ unsorted: [Int]) -> Candidate? {
        let members = unsorted.sorted { times[$0] != times[$1] ? times[$0] > times[$1] : $0 < $1 }
        let substantive = members.filter { evidence[$0].surface != .agentReply }
        guard substantive.count >= 3, members.contains(where: { evidence[$0].hasAnchor }) else { return nil }
        let latest = times[members[0]]
        guard now - latest <= WorkSuggestionEngine.staleAfter else { return nil }
        var perFamily: [WorkSurface: Double] = [:]
        var momentIndexes: Set<Int> = []
        for member in members {
            perFamily[evidence[member].surface.family, default: 0] += evidence[member].surface.weight
            momentIndexes.insert(evidence[member].moment)
        }
        let families = Set(perFamily.keys)
        guard families.count >= 2 || (substantive.count >= 4 && momentIndexes.count >= 2) else { return nil }
        let strength = perFamily.keys.sorted().reduce(0.0) { $0 + min(4.0, perFamily[$1] ?? 0) }
        guard strength >= 3.5 else { return nil }
        let explicit = members.contains { evidence[$0].issue != nil || evidence[$0].pullRequest != nil || evidence[$0].branch != nil }
        let hours = max(0, now - latest) / 3_600
        let score = strength * (1 + 0.2 * Double(min(families.count - 1, 3))) * (explicit ? 1.15 : 1) / (1 + hours / 3)
        return Candidate(members: members, latest: latest, strength: strength, families: families, momentIndexes: momentIndexes, score: score)
    }

    /// Up to six moments that show the task, newest first: the newest one, then whichever adds the
    /// most new kinds of evidence and identifiers, skipping moments that repeat one already chosen.
    /// A moment that also held other work, or items that were not read, comes back with only this
    /// task's items.
    private func representatives(_ candidate: Candidate, position: Int, clusterOf: [Int: Int]) -> [Moment] {
        struct Choice {
            let moment: Moment
            let latest: Double
            let families: Set<WorkSurface>
            let keys: Set<String>
            let signature: Set<String>
            let weight: Double
        }
        var choices: [Choice] = []
        for index in candidate.momentIndexes.sorted() {
            let all = momentEvidence[index]
            let mine = all.filter { evidence[$0].duplicateOf == nil && clusterOf[$0] == position }
            guard !mine.isEmpty else { continue }
            let whole = !partial.contains(index) && all.count == moments[index].items.count
                && all.allSatisfy { clusterOf[canonical($0)] == position }
            // A slice is named by its oldest item, as a moment without an id is, so two tasks cut from one
            // moment never share an id.
            let moment: Moment? = whole ? moments[index] : Moment(items: mine.map { evidence[$0].item })
            guard let moment else { continue }
            var keys: Set<String> = []
            var signature: Set<String> = []
            for member in mine {
                let e = evidence[member]
                for key in [e.issue.map { "i:" + $0 }, e.pullRequest.map { "p:" + $0 }, e.branch.map { "b:" + $0 }, e.project.map { "r:" + $0 }]
                    .compactMap({ $0 })
                {
                    keys.insert(key)
                }
                for link in e.docLinks { keys.insert("d:" + link) }
                for file in e.files { keys.insert("f:" + file) }
                signature.insert(e.item.app.name + "|" + e.item.title)
            }
            choices.append(Choice(
                moment: moment,
                latest: mine.map { times[$0] }.max() ?? 0,
                families: Set(mine.map { evidence[$0].surface.family }),
                keys: keys,
                signature: signature,
                weight: mine.reduce(0) { $0 + evidence[$1].surface.weight }))
        }
        choices.sort { $0.latest != $1.latest ? $0.latest > $1.latest : $0.moment.id < $1.moment.id }
        guard let first = choices.first else { return [] }
        var chosen = [first]
        var families = first.families
        var keys = first.keys
        var rest = Array(choices.dropFirst())
        let span = max(1, first.latest - (choices.last?.latest ?? first.latest))
        while chosen.count < WorkSuggestion.maxMoments, !rest.isEmpty {
            rest.removeAll { candidate in chosen.contains { Self.jaccard($0.signature, candidate.signature) >= 0.75 } }
            var best: (index: Int, gain: Double)?
            for (index, choice) in rest.enumerated() {
                let gain = 3 * Double(choice.families.subtracting(families).count)
                    + Double(min(3, choice.keys.subtracting(keys).count))
                    + 0.5 * min(choice.weight, 4) / 4
                    + 0.5 * (1 - (first.latest - choice.latest) / span)
                if let current = best, gain <= current.gain + 1e-9 { continue }
                best = (index, gain)
            }
            guard let pick = best else { break }
            let choice = rest.remove(at: pick.index)
            chosen.append(choice)
            families.formUnion(choice.families)
            keys.formUnion(choice.keys)
        }
        return chosen
            .sorted { $0.latest != $1.latest ? $0.latest > $1.latest : $0.moment.id < $1.moment.id }
            .map(\.moment)
    }

    private static func jaccard(_ a: Set<String>, _ b: Set<String>) -> Double {
        let union = a.union(b).count
        return union == 0 ? 1 : Double(a.intersection(b).count) / Double(union)
    }
}

/// What a cluster says about its task, for naming it.
struct WorkTaskPicture {
    let members: [WorkEvidence]
    let issue: String?
    let pullRequest: String?
    let branch: String?
    let projects: [String]
    let confirmedProjects: [String]
    let docLink: String?
    /// Terms more than one item shares.
    let sharedTerms: Set<String>
    let latest: Double
    let now: Double
    let oldestItemID: String

    /// Newest first.
    init(_ members: [WorkEvidence], projects info: [String: WorkAnalysis.ProjectInfo], now: Double) {
        self.members = members
        self.now = now
        issue = Self.dominant(members.compactMap(\.issue))
        pullRequest = Self.dominant(members.compactMap(\.pullRequest))
        branch = Self.dominant(members.compactMap(\.branch))
        projects = Self.ranked(members.compactMap(\.project))
        confirmedProjects = projects.filter { info[$0]?.isConfirmed == true }
        docLink = Self.dominant(members.flatMap(\.docLinks))
        var counts: [String: Int] = [:]
        for member in members {
            for term in member.keyTerms { counts[term, default: 0] += 1 }
        }
        sharedTerms = Set(counts.filter { $0.value >= 2 }.keys)
        latest = members.map(\.time).max() ?? now
        oldestItemID = members.min { $0.time != $1.time ? $0.time < $1.time : $0.item.id < $1.item.id }?.item.id ?? ""
    }

    /// What the task's id follows: its issue, pull request, branch, project or document.
    var anchor: String {
        if let issue { return "issue:" + issue }
        if let pullRequest { return "pull:" + pullRequest }
        if let branch { return "branch:" + (projects.first ?? "") + "/" + branch }
        if let project = projects.first { return "project:" + project }
        if let docLink { return "doc:" + docLink }
        return "item:" + oldestItemID
    }

    /// Most frequent; among equals, the one seen first (the newest).
    private static func dominant(_ values: [String]) -> String? { ranked(values).first }

    private static func ranked(_ values: [String]) -> [String] {
        var counts: [String: Int] = [:]
        var first: [String: Int] = [:]
        for (index, value) in values.enumerated() {
            counts[value, default: 0] += 1
            if first[value] == nil { first[value] = index }
        }
        return counts.keys.sorted { (counts[$0] ?? 0, -(first[$0] ?? 0)) > (counts[$1] ?? 0, -(first[$1] ?? 0)) }
    }
}
