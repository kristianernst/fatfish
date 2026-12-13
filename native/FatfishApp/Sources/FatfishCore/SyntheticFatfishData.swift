import Foundation

/// Made-up data for `--synthetic`, the snapshot plates and the tests: fixed times, invented apps and
/// work. Nothing here was captured, and nothing here reads a journal or a key.
public enum SyntheticFatfishData {
    /// Every fixture time is in UTC, and month names are English, so a plate reads the same anywhere.
    public static let calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        calendar.locale = Locale(identifier: "en_GB")
        return calendar
    }()

    /// 2026-12-07 14:31 UTC: what every synthetic clock shows.
    public static let now = at(7, "14:31")

    /// What the journal holds, newest first: today, yesterday and 5 December.
    static let hits: [Hit] = [
        hit("i1", "git", at(7, "14:28"), "checkout-web", "Keep Apple Pay above the card form\n\n2 files changed, 14 insertions(+), 6 deletions(-)", ref: "9c41e07"),
        hit("i2", "note", at(7, "14:24"), "checkout-web", "CVC hint reads too quiet next to the card number\nRaise it to secondary ink and keep it under the field, not in a tooltip."),
        hit("i3", "window", at(7, "14:21"), "Design", "Checkout redesign — payment step\nPayment form: card number, expiry, CVC and name on card, with Apple Pay above them.", image: true),
        hit("i4", "window", at(7, "14:16"), "Browser", "RFC 0042: Brief objects\nPayment order\nWallet buttons sit above the card form. A buyer who has one never scrolls past fields they will not fill.", image: true),
        hit("i5", "window", at(7, "13:42"), "Editor", "lens.rs — fatfish\nfn rank(items: &[Item], now: Instant) -> Vec<Item>: recency first, then kind.", image: true),
        hit("i6", "window", at(7, "13:36"), "Terminal", "cargo test lens::ranking\nrunning 12 tests\ntest result: ok. 12 passed; 0 failed"),
        hit("i7", "git", at(7, "13:31"), "fatfish", "Rank recent windows above older notes\n\n1 file changed, 22 insertions(+), 9 deletions(-)", ref: "0a71bea"),
        hit("i8", "note", at(7, "11:40"), "fatfish", "Standup: ranking fix before lunch, payment step after\nDesign review for the payment step is at 16:00."),
        hit("i9", "window", at(7, "10:05"), "Browser", "RFC 0042: Brief objects — comments\nOpen question: should a brief carry its evidence inline or by reference?"),
        hit("i10", "note", at(6, "17:52"), "checkout-web", "Shipping step is done; payment step next"),
        hit("i11", "window", at(6, "17:48"), "Design", "Checkout redesign — shipping step\nAddress, delivery speed and a summary of the order.", image: true),
        hit("i12", "window", at(6, "16:34"), "Terminal", "cargo bench lens\nrank/1000 items  time: [412.3 µs 415.0 µs 418.1 µs]"),
        hit("i13", "transcript", at(5, "15:10"), "fatfish", "Explain why the lens ranking test is flaky under load"),
        hit("i14", "git", at(5, "15:02"), "fatfish", "Add a regression case for stale windows\n\n1 file changed, 31 insertions(+)", ref: "5d02c11"),
    ]

    /// The titles `recent --moments` gives, by a moment's oldest item. A moment without one is
    /// named by its newest window.
    static let titles = ["i7": "lens.rs: rank recent windows above older notes", "i8": "Standup notes", "i9": "RFC 0042 review"]

    /// What a made-up window's picture shows. The made-up journal keeps no pixels, so the app draws
    /// a miniature of the window instead.
    public enum Picture: Sendable {
        case paymentForm, shippingForm, document, code
    }

    public static let pictures: [MomentItem.ID: Picture] = ["i3": .paymentForm, "i4": .document, "i5": .code, "i11": .shippingForm]

    /// The synthetic timeline grouped into moments.
    public static let moments: [Moment] = Moment.grouped(hits.map { try! MomentItem(hit: $0) })

    /// One capsule for each thing a capture can say.
    public static let hud: [AppshotPreview] = [
        preview("a1", "Design", "Checkout redesign — payment step", .saved(id: "i3", app: "Design", hasImage: true)),
        preview("a2", "Editor", "lens.rs — fatfish", .saved(id: "i5", app: "Editor", hasImage: false)),
        preview("a3", "Terminal", "checkout-web — zsh", .looksLikeSecret),
        preview("a4", "Passwords", "Passwords", .excludedApp(name: "Passwords")),
        preview("a5", "Design", "Untitled", .emptyWindow),
        preview("a6", "Browser", "RFC 0042: Brief objects", .permissionNeeded),
    ]

    /// Every consent state a source can be in. Cursor was never configured, so status leaves it out.
    public static let status = JournalStatus(
        captureEnabled: true, continuity: .healthy,
        sources: [
            SourceStatus(feeder: .git, state: .live, lastActiveAt: at(7, "14:28")),
            SourceStatus(feeder: .note, state: .live, lastActiveAt: at(7, "14:24")),
            SourceStatus(feeder: .window, state: .live, lastActiveAt: at(7, "14:21")),
            SourceStatus(feeder: .shell, state: .paused, lastActiveAt: at(6, "18:02")),
            SourceStatus(feeder: .transcript, state: .idle, lastActiveAt: at(5, "15:10")),
            SourceStatus(feeder: .codex, state: .off),
        ],
        globalGitHookInstalled: true)

    public static let forgetPreview = ForgetPreview(items: hits.count, firstAt: at(5, "15:02"), lastAt: at(7, "14:28"))

    /// What macOS has allowed in the plates: a window's text, not its pixels. Window pictures are off to match.
    public static let permissions = PermissionStatus(accessibility: true, screenRecording: false)

    static func at(_ day: Int, _ time: String) -> Date {
        let clock = time.split(separator: ":").compactMap { Int($0) }
        return calendar.date(from: DateComponents(year: 2026, month: 12, day: day, hour: clock[0], minute: clock[1]))!
    }

    private static func hit(_ id: String, _ feeder: String, _ at: Date, _ locator: String, _ text: String, ref: String? = nil, image: Bool = false) -> Hit {
        Hit(id: id, feeder: feeder, ref: ref, locator: locator, at: at.formatted(.iso8601), snippet: text, image: image ? true : nil)
    }

    private static func preview(_ id: String, _ app: String, _ title: String, _ outcome: CaptureOutcome) -> AppshotPreview {
        AppshotPreview(id: id, app: AppIdentity(name: app), windowTitle: title, capturedAt: now, outcome: outcome)
    }
}

/// A made-up `fatfish`: it answers `rpc` lines and non-RPC commands from SyntheticFatfishData, in
/// the shapes the real one prints, and keeps what it is told in memory.
public actor SyntheticBackend: FatfishBackend {
    private var hits = SyntheticFatfishData.hits
    private var sources = SyntheticFatfishData.status.sources
    private var globalGitHookState: GitHookState = .installed
    private var watchedFolders: [String] = []
    private var enabledAdapters: Set<String> = []
    private var stored = 0

    public init(globalGitHookState: GitHookState = .installed) {
        self.globalGitHookState = globalGitHookState
    }

    public func rpc(_ line: Data, id: Int) -> Data {
        guard let request = (try? JSONSerialization.jsonObject(with: line)) as? [String: Any] else {
            return Self.line(["id": id, "ok": false, "code": "invalid_json", "retryable": false])
        }
        let feeders = request["feeders"] as? [String] ?? []
        let hasImage = request["has_image"] as? Bool ?? false
        let result: Result<Any, Refusal> = switch request["cmd"] as? String {
        case "status": .success(status())
        case "recent": .success(list(feeders: feeders, hasImage: hasImage).map(\.object))
        case "moments":
            .success(
                moments(
                    feeders: feeders,
                    hasImage: hasImage,
                    limit: request["limit"] as? Int,
                    includeItems: request["include_items"] as? Bool ?? false))
        case "search":
            .success(
                list(
                    feeders: feeders,
                    terms: (request["terms"] as? String ?? "").split(separator: " ").map(String.init),
                    hasImage: hasImage
                ).map(\.object))
        case "show":
            if let ids = request["ids"] as? [String] {
                .success(showMany(ids))
            } else {
                show(request["item_id"] as? String).map { $0 }
            }
        case "show_image":
            showImage(request["item_id"] as? String).map { $0 }
        case "similar":
            similar(request).map { $0 }
        case "note": store("note", locator: nil, text: request["text"] as? String ?? "").map { $0 }
        case "capture": capture(Data((request["window"] as? String ?? "").utf8)).map { $0 }
        case "sync": sync(request).map { $0 }
        default: .failure(Refusal(code: "usage"))
        }
        return switch result {
        case .success(let result): Self.line(["id": id, "ok": true, "result": result])
        case .failure(let refusal): Self.line(["id": id, "ok": false, "code": refusal.code, "retryable": false])
        }
    }

    public func run(_ arguments: [String], stdin: Data?) -> Data {
        let options = Options(arguments.dropFirst())
        switch arguments.first {
        case "init":
            return Self.line(["v": 1, "ok": true, "key_path": "~/.config/fatfish/agents.key", "journal_path": "~/.local/share/fatfish/agents/", "capture_enabled": false])
        case "recent" where options.has("--moments"):
            return Self.line(moments(feeders: options.all("--feeder"), hasImage: options.has("--has-image")))
        case "show" where options.has("--image"):
            // The made-up journal keeps no pictures. The app draws a stand-in for one.
            return Self.refusal("image_not_found")
        case "capture" where options.has("--image"):
            return Self.reply(captureWithImage(stdin ?? Data()))
        case "ingest":
            return Self.reply(ingest(arguments: arguments, stdin: stdin ?? Data()))
        case "source":
            return Self.reply(source(options))
        case "forget":
            return Self.reply(forget(options))
        case "feed-shell":
            return syncFeeder(.shell)
        case "feed-transcripts":
            return syncFeeder(.transcript)
        case "feed-codex":
            return syncFeeder(.codex)
        case "feed-cursor":
            return syncFeeder(.cursor)
        case "feed-git":
            return feedGit(options)
        case "feed-markdown":
            return feedMarkdown(options)
        case "feed-sync":
            return feedSync(options)
        default:
            return Self.refusal("usage")
        }
    }

    private struct Refusal: Error {
        let code: String
    }

    private func status() -> [String: Any] {
        var object: [String: Any] = [
            "v": 1, "generated_at": SyntheticFatfishData.now.formatted(.iso8601), "stored_on": "this_device", "encrypted": true,
            "capture_enabled": sources.contains(where: \.isOn), "continuity": "healthy", "continuous_since": NSNull(),
            "gap": NSNull(),
            "sources": sources.map { source -> [String: Any] in
                var entry: [String: Any] = [
                    "id": source.feeder.rawValue, "label": source.feeder.label, "state": source.state.rawValue, "detail": NSNull(),
                    "last_event_at": source.lastActiveAt.map { $0.formatted(.iso8601) } ?? NSNull(), "failed_at": NSNull(),
                ]
                if source.imagesEnabled { entry["images_enabled"] = true }
                return entry
            },
        ]
        if globalGitHookState == .installed {
            object["global_git_hook"] = "installed"
        }
        return object
    }

    private func list(feeders: [String], terms: [String] = [], hasImage: Bool = false) -> [Hit] {
        hits.filter { hit in
            (feeders.isEmpty || feeders.contains(hit.feeder))
                && (!hasImage || hit.resolvedHasImage)
                && terms.allSatisfy { hit.snippet.localizedCaseInsensitiveContains($0) }
        }
    }

    /// `recent --moments` / `rpc moments` output: each moment names its items, oldest first.
    private func moments(feeders: [String], hasImage: Bool = false, limit: Int? = nil, includeItems: Bool = false) -> [String: Any] {
        let calendar = SyntheticFatfishData.calendar
        let matchedHits = list(feeders: feeders, hasImage: hasImage)
        let grouped = Moment.grouped(matchedHits.compactMap { try? MomentItem(hit: $0) })
        let bounded = limit.map { Array(grouped.prefix(max(0, $0))) } ?? grouped
        let moments = bounded.map { moment -> [String: Any] in
            let oldestFirst = moment.items.reversed()
            let end = moment.items[0].capturedAt
            let day = MomentDaySection.title(of: end, now: SyntheticFatfishData.now, calendar: calendar)
            let clock = calendar.dateComponents([.hour, .minute], from: end)
            let time = String(format: "%02d:%02d", clock.hour ?? 0, clock.minute ?? 0)
            var apps: [String] = []
            for app in oldestFirst.compactMap(\.provenance) where !apps.contains(app) { apps.append(app) }
            return [
                "id": moment.id, "day": day, "display_time": day == "Today" ? time : "\(day) \(time)",
                "started_at": moment.startedAt.formatted(.iso8601), "ended_at": end.formatted(.iso8601),
                "title": SyntheticFatfishData.titles[moment.id] ?? moment.title, "apps": Array(apps.prefix(Moment.maxStackedApps)),
                "item_ids": oldestFirst.map(\.id), "has_image": moment.items.contains(where: \.hasImage),
            ]
        }
        var reply: [String: Any] = ["schema_version": 1, "moments": moments]
        if includeItems {
            let byID = Dictionary(matchedHits.map { ($0.id, $0) }) { first, _ in first }
            var seen: Set<String> = []
            var included: [[String: Any]] = []
            for moment in bounded {
                for item in moment.items.reversed() where seen.insert(item.id).inserted {
                    if let hit = byID[item.id] {
                        included.append(hit.object)
                    }
                }
            }
            reply["items"] = included
        }
        return reply
    }

    private func fullText(for hit: Hit) -> String {
        if hit.id == "i3" {
            return "\(hit.snippet)\n\n## Visible screen text\nApple Pay · Express Checkout\nCard number · Expiry · CVC"
        }
        return hit.snippet
    }

    private func show(_ id: String?) -> Result<[String: Any], Refusal> {
        guard let hit = hits.first(where: { $0.id == id }) else { return .failure(Refusal(code: "not_found")) }
        var object = hit.object
        object.removeValue(forKey: "snippet")
        object["text"] = fullText(for: hit)
        return .success(object)
    }

    private func showImage(_ id: String?) -> Result<[String: Any], Refusal> {
        guard let id else { return .failure(Refusal(code: "usage")) }
        guard hits.contains(where: { $0.id == id }) else { return .failure(Refusal(code: "not_found")) }
        // The made-up journal keeps no pictures. The app draws a stand-in for one.
        return .failure(Refusal(code: "image_not_found"))
    }

    private func showMany(_ ids: [String]) -> [[String: Any]] {
        let byID = Dictionary(hits.map { ($0.id, $0) }) { first, _ in first }
        return ids.compactMap { id in
            guard let hit = byID[id] else { return nil }
            var object = hit.object
            object.removeValue(forKey: "snippet")
            object["text"] = fullText(for: hit)
            return object
        }
    }

    private func similar(_ request: [String: Any]) -> Result<[[String: Any]], Refusal> {
        guard let itemID = request["item_id"] as? String, !itemID.isEmpty else {
            return .failure(Refusal(code: "usage"))
        }
        guard let target = hits.first(where: { $0.id == itemID }) else {
            return .failure(Refusal(code: "not_found"))
        }
        guard target.resolvedHasImage else {
            return .success([])
        }
        let limit: Int
        if let rawLimit = request["limit"] {
            guard let parsed = Self.exactInt(rawLimit), parsed >= 0 else {
                return .failure(Refusal(code: "usage"))
            }
            limit = parsed
        } else {
            limit = 6
        }
        let maxDistance: Double?
        if let rawMax = request["max_distance"] {
            guard let parsed = Self.exactDouble(rawMax) else {
                return .failure(Refusal(code: "usage"))
            }
            maxDistance = parsed
        } else {
            maxDistance = nil
        }
        let neighbors: [(id: String, distance: Double, changedTiles: Int)] = switch itemID {
        case "i3": [("i11", 0.11, 2), ("i4", 0.19, 4)]
        case "i11": [("i3", 0.11, 2)]
        case "i4": [("i3", 0.19, 4)]
        default: []
        }
        let byID = Dictionary(hits.map { ($0.id, $0) }) { first, _ in first }
        var out: [[String: Any]] = []
        for neighbor in neighbors {
            if let maxDistance, neighbor.distance > maxDistance { continue }
            guard let hit = byID[neighbor.id], hit.resolvedHasImage else { continue }
            var object = hit.object
            object["distance"] = neighbor.distance
            object["changed_tiles"] = neighbor.changedTiles
            out.append(object)
            if out.count >= limit { break }
        }
        return .success(out)
    }

    private func ingest(arguments: [String], stdin: Data) -> Result<[String: Any], Refusal> {
        func value(_ flag: String) -> String? {
            guard let idx = arguments.firstIndex(of: flag), idx + 1 < arguments.count else { return nil }
            return arguments[idx + 1]
        }
        guard value("--feeder") == "note", value("--image") == "-" else {
            return .failure(Refusal(code: "usage"))
        }
        let noteSource = sources.first { $0.feeder == .note }
        switch noteSource?.state {
        case nil, .off:
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "source_disabled"])
        case .paused:
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "source_paused"])
        default:
            break
        }
        guard let payload = (try? JSONSerialization.jsonObject(with: stdin)) as? [String: Any] else {
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "invalid_json"])
        }
        guard Self.exactInt(payload["v"]) == 1 else {
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "unsupported_version"])
        }
        let userText = (payload["text"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let ref = payload["ref"] as? String
        let locator = payload["locator"] as? String
        let ocr = payload["ocr"] as? [String: Any]
        let ocrLineTexts: [String] = (ocr?["lines"] as? [[String: Any]] ?? []).compactMap { line in
            let text = (line["t"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return text.isEmpty ? nil : text
        }
        if userText.contains("API_TOKEN=")
            || (ref?.contains("API_TOKEN=") ?? false)
            || (locator?.contains("API_TOKEN=") ?? false)
            || ocrLineTexts.contains(where: { $0.contains("API_TOKEN=") })
        {
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "secret_detected"])
        }
        guard let ocr, Self.exactInt(ocr["v"]) == 1, let ocrStatus = ocr["status"] as? String else {
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "ocr_required"])
        }
        if ocrStatus == "timeout" {
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "ocr_timeout"])
        }
        guard ocrStatus == "ok" else {
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "ocr_required"])
        }
        guard let image = payload["image"] as? [String: Any],
            (image["mime_type"] as? String) == "image/png",
            let b64 = image["data_base64"] as? String,
            !b64.isEmpty,
            Data(base64Encoded: b64) != nil
        else {
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "invalid_image"])
        }
        let combined: String
        if !userText.isEmpty && !ocrLineTexts.isEmpty {
            combined = "\(userText)\n\n## Visible screen text\n\(ocrLineTexts.joined(separator: "\n"))"
        } else if !userText.isEmpty {
            combined = userText
        } else if !ocrLineTexts.isEmpty {
            combined = "## Visible screen text\n\(ocrLineTexts.joined(separator: "\n"))"
        } else {
            return .success(["v": 1, "line": 1, "status": "rejected", "code": "empty_text"])
        }
        stored += 1
        let hit = Hit(
            id: "s\(stored)", feeder: "note", ref: ref, locator: locator,
            at: SyntheticFatfishData.now.addingTimeInterval(TimeInterval(stored)).formatted(.iso8601),
            snippet: combined, image: true)
        hits.insert(hit, at: 0)
        return .success(["v": 1, "line": 1, "status": "ok", "id": hit.id, "image": true])
    }

    /// Stores like `ingest`: a source that is off or paused stores nothing, and neither does a secret.
    private func store(_ feeder: String, locator: String?, text: String, image: Bool = false) -> Result<[String: Any], Refusal> {
        let source = sources.first { $0.feeder.rawValue == feeder }
        let code: String? = switch source?.state {
        case nil, .off: "source_disabled"
        case .paused: "source_paused"
        default: text.contains("API_TOKEN=") ? "secret_detected" : text.allSatisfy(\.isWhitespace) ? "empty_text" : nil
        }
        if let code { return .success(["status": "rejected", "code": code]) }
        stored += 1
        let hit = Hit(
            id: "s\(stored)", feeder: feeder, ref: nil, locator: locator,
            at: SyntheticFatfishData.now.addingTimeInterval(TimeInterval(stored)).formatted(.iso8601), snippet: text, image: image ? true : nil)
        hits.insert(hit, at: 0)
        return .success(image ? ["status": "ok", "id": hit.id, "image": true] : ["status": "ok", "id": hit.id])
    }

    /// The tree WindowCaptureBridge sends: the app, and nodes whose titles and values are the text.
    private func capture(_ window: Data) -> Result<[String: Any], Refusal> {
        guard let tree = (try? JSONSerialization.jsonObject(with: window)) as? [String: Any], let app = tree["app"] as? String,
            let nodes = tree["nodes"] as? [[String: Any]]
        else { return .success(["status": "rejected", "code": "invalid_json"]) }
        let text = nodes.flatMap { [$0["title"] as? String, $0["value"] as? String] }.compactMap { $0 }.joined(separator: "\n")
        return store("window", locator: app, text: text, image: sources.first { $0.feeder == .window }?.imagesEnabled ?? false)
    }

    private func captureWithImage(_ payload: Data) -> Result<[String: Any], Refusal> {
        guard let tree = (try? JSONSerialization.jsonObject(with: payload)) as? [String: Any],
            let app = tree["app"] as? String,
            let nodes = tree["nodes"] as? [[String: Any]],
            let image = tree["image"] as? [String: Any],
            let mime = image["mime_type"] as? String,
            let b64 = image["data_base64"] as? String,
            !mime.isEmpty, !b64.isEmpty
        else { return .success(["status": "rejected", "code": "invalid_image"]) }
        let text = nodes.flatMap { [$0["title"] as? String, $0["value"] as? String] }.compactMap { $0 }.joined(separator: "\n")
        return store("window", locator: app, text: text, image: sources.first { $0.feeder == .window }?.imagesEnabled ?? false)
    }

    private func source(_ options: Options) -> Result<[String: Any], Refusal> {
        guard options.words.count == 2, let action = SourceAction(rawValue: options.words[0])
        else { return .failure(Refusal(code: "usage")) }
        if options.words[1] == "all" {
            let on = action == .enable
            guard on || (action == .disable && !options.has("--images")) else {
                return .failure(Refusal(code: "usage"))
            }
            sources = Feeder.allCases.map { feeder in
                let old = sources.first { $0.feeder == feeder }
                return SourceStatus(
                    feeder: feeder, state: on ? .enabled : .off, lastActiveAt: old?.lastActiveAt,
                    imagesEnabled: on && feeder == .window && (options.has("--images") || old?.imagesEnabled == true)
                )
            }
            enabledAdapters = on ? Set(ExtraAgentAdapter.allCases.map(\.rawValue)) : []
            return .success(["v": 1, "ok": true, "source": "all", "capture_enabled": on])
        }
        guard let feeder = Feeder.allCases.first(where: { $0.cliName == options.words[1] })
        else { return .failure(Refusal(code: "usage")) }
        let old = sources.first { $0.feeder == feeder } ?? SourceStatus(feeder: feeder, state: .off)
        var state = old.state
        var images = old.imagesEnabled
        if options.has("--images") {
            guard feeder == .window, action == .enable || action == .disable else { return .failure(Refusal(code: "usage")) }
            images = action == .enable
        } else {
            switch action {
            case .enable: state = .enabled
            case .disable: state = .off
            case .pause where old.isOn: state = .paused
            case .resume where old.state == .paused: state = .enabled
            default: break
            }
        }
        sources.removeAll { $0.feeder == feeder }
        sources.append(SourceStatus(feeder: feeder, state: state, lastActiveAt: old.lastActiveAt, imagesEnabled: images))
        sources.sort { Feeder.allCases.firstIndex(of: $0.feeder)! < Feeder.allCases.firstIndex(of: $1.feeder)! }
        return .success(["v": 1, "ok": true, "source": feeder.cliName, "state": state == .off || state == .paused ? state.rawValue : "enabled"])
    }

    private func sync(_ request: [String: Any]) -> Result<[String: Any], Refusal> {
        if let rawFeeders = request["feeders"] {
            guard let names = rawFeeders as? [String], names.allSatisfy({ Feeder(rawValue: $0) != nil }) else {
                return .failure(Refusal(code: "usage"))
            }
        }
        if let rawBudget = request["budget_ms"] {
            guard !(rawBudget is Bool), let budget = rawBudget as? Int, budget >= 0 else {
                return .failure(Refusal(code: "usage"))
            }
        }
        return .success([
            "stored": 0,
            "duplicates": 0,
            "tombstoned": 0,
            "skipped_secrets": 0,
            "rejected": 0,
            "complete": true,
            "dirty_files": 0,
            "scanned_files": 0,
        ])
    }

    private func syncFeeder(_ feeder: Feeder) -> Data {
        let state = sources.first { $0.feeder == feeder }?.state ?? .off
        switch state {
        case .off:
            return Self.line(["v": 1, "line": 1, "status": "rejected", "code": "source_disabled"])
        case .paused:
            return Self.line(["v": 1, "line": 1, "status": "rejected", "code": "source_paused"])
        case .live, .idle, .enabled, .failed:
            return Data()
        }
    }

    private func feedGit(_ options: Options) -> Data {
        if options.has("--scan") {
            guard !options.words.isEmpty else { return Self.refusal("usage") }
            let state = sources.first { $0.feeder == .git }?.state ?? .off
            switch state {
            case .off: return Self.refusal("source_disabled")
            case .paused: return Self.refusal("source_paused")
            case .live, .idle, .enabled, .failed:
                return Self.line([
                    "v": 1, "ok": true, "repos": 2, "stored": 3, "duplicates": 0, "rejected": 0,
                ])
            }
        }
        guard options.has("--global"), options.words.count == 2, options.words[0] == "hook" else {
            return Self.refusal("usage")
        }
        switch options.words[1] {
        case "status":
            return Data("\(globalGitHookState.rawValue)\n".utf8)
        case "install":
            if globalGitHookState == .foreign {
                return Data()
            }
            globalGitHookState = .installed
            return Data("installed\n".utf8)
        case "uninstall":
            switch globalGitHookState {
            case .absent:
                return Data("absent\n".utf8)
            case .foreign:
                return Data("foreign\n".utf8)
            case .installed:
                globalGitHookState = .absent
                return Data("removed\n".utf8)
            }
        default:
            return Self.refusal("usage")
        }
    }

    private func feedMarkdown(_ options: Options) -> Data {
        if options.has("--list") {
            return Self.line(["v": 1, "ok": true, "roots": watchedFolders])
        }
        guard let dir = options.words.first, !dir.isEmpty else {
            return Self.refusal("usage")
        }
        if options.has("--unwatch") {
            let before = watchedFolders.count
            watchedFolders.removeAll { $0 == dir }
            return Self.line(["v": 1, "ok": true, "root": dir, "watched": false, "changed": watchedFolders.count != before])
        }
        if options.has("--watch") {
            if !watchedFolders.contains(dir) {
                watchedFolders.append(dir)
                watchedFolders.sort()
            }
            return Self.line(["v": 1, "line": 1, "status": "ok", "id": "md-watch"])
        }
        return Self.line(["v": 1, "ok": true])
    }

    private func feedSync(_ options: Options) -> Data {
        if options.has("--list-adapters") {
            return Self.line([
                "v": 1,
                "ok": true,
                "adapters": Array(enabledAdapters).sorted(),
                "available": ExtraAgentAdapter.allCases.map(\.rawValue),
            ])
        }
        for name in options.all("--enable-adapter") {
            enabledAdapters.insert(name)
        }
        for name in options.all("--disable-adapter") {
            enabledAdapters.remove(name)
        }
        return Self.line([
            "v": 1, "ok": true, "stored": 0, "duplicates": 0, "tombstoned": 0,
            "skipped_secrets": 0, "rejected": 0, "complete": true, "dirty_files": 0, "scanned_files": 0,
        ])
    }

    private func forget(_ options: Options) -> Result<[String: Any], Refusal> {
        let going: [Hit]
        if let id = options.one("--id") {
            going = hits.filter { $0.id == id }
        } else if options.has("--all"), options.has("--dry-run") || options.has("--yes") {
            going = hits
        } else {
            return .failure(Refusal(code: "usage"))
        }
        if options.has("--dry-run") {
            return .success([
                "v": 1, "ok": true, "dry_run": true, "would_forget": going.count, "would_forget_gaps": 0,
                "first_at": going.last?.at ?? NSNull(), "last_at": going.first?.at ?? NSNull(),
            ])
        }
        hits.removeAll { hit in going.contains { $0.id == hit.id } }
        return .success(["v": 1, "ok": true, "forgotten": going.count, "forgotten_gaps": 0])
    }

    private static func exactInt(_ value: Any?) -> Int? {
        guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
        let intValue = number.intValue
        return number.doubleValue == Double(intValue) ? intValue : nil
    }

    private static func exactDouble(_ value: Any?) -> Double? {
        guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
        let doubleValue = number.doubleValue
        return doubleValue.isFinite ? doubleValue : nil
    }

    private static func reply(_ result: Result<[String: Any], Refusal>) -> Data {
        switch result {
        case .success(let object): line(object)
        case .failure(let failure): refusal(failure.code)
        }
    }

    private static func refusal(_ code: String) -> Data {
        line(["v": 1, "ok": false, "code": code, "retryable": false])
    }

    private static func line(_ object: [String: Any]) -> Data {
        // The objects above hold strings, numbers, booleans, nulls, arrays and objects only.
        var line = (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes]))
            ?? Data(#"{"v":1,"ok":false,"code":"invalid_json","retryable":false}"#.utf8)
        line.append(0x0A)
        return line
    }
}

extension Hit {
    /// The hit as `recent --json` prints it.
    fileprivate var object: [String: Any] {
        var object: [String: Any] = [
            "v": 1, "id": id, "feeder": feeder, "ref": ref ?? NSNull(), "locator": locator ?? NSNull(), "at": at, "snippet": snippet,
        ]
        if image == true { object["image"] = true }
        if let nearDuplicateOf { object["near_duplicate_of"] = nearDuplicateOf }
        return object
    }
}

/// The arguments after the command, read as the CLI reads them.
private struct Options {
    private static let valued: Set<String> = [
        "--limit", "--snippet-bytes", "--feeder", "--id", "--enable-adapter", "--disable-adapter",
    ]
    private var values: [(String, String)] = []
    private var flags: Set<String> = []
    private(set) var words: [String] = []

    init(_ arguments: ArraySlice<String>) {
        var rest = arguments[...]
        while let argument = rest.popFirst() {
            if Self.valued.contains(argument) {
                values.append((argument, rest.popFirst() ?? ""))
            } else if argument.hasPrefix("--") {
                flags.insert(argument)
            } else {
                words.append(argument)
            }
        }
    }

    func has(_ flag: String) -> Bool { flags.contains(flag) }
    func one(_ name: String) -> String? { values.first { $0.0 == name }?.1 }
    func all(_ name: String) -> [String] { values.filter { $0.0 == name }.map(\.1) }
}
