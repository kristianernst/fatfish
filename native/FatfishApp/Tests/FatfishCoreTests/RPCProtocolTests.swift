import Foundation
import Testing

@testable import FatfishCore

private func text(_ data: Data) -> String { String(decoding: data, as: UTF8.self) }

@Suite struct RequestTests {
    @Test func rpcLinesAreWhatRpcRsReads() {
        #expect(text(RPCRequest.status.line(id: 1)) == #"{"cmd":"status","id":1}"# + "\n")
        #expect(text(RPCRequest.recent(RPCQuery()).line(id: 2)) == #"{"cmd":"recent","id":2,"limit":50,"snippet_bytes":2000}"# + "\n")
        #expect(
            text(RPCRequest.search(terms: "auth  token", RPCQuery(feeders: [.window])).line(id: 3))
                == #"{"cmd":"search","feeders":["window"],"id":3,"limit":50,"snippet_bytes":2000,"terms":"auth token"}"# + "\n")
        #expect(text(RPCRequest.show(id: "5c2a9d40").line(id: 4)) == #"{"cmd":"show","id":4,"item_id":"5c2a9d40"}"# + "\n")
        #expect(text(RPCRequest.note(text: "Swapped the sleep").line(id: 5)) == #"{"cmd":"note","id":5,"text":"Swapped the sleep"}"# + "\n")
        #expect(text(RPCRequest.moments(RPCQuery()).line(id: 6)) == #"{"cmd":"moments","id":6,"limit":50,"snippet_bytes":2000}"# + "\n")
        #expect(
            text(RPCRequest.moments(RPCQuery(feeders: [.window]), includeItems: true).line(id: 7))
                == #"{"cmd":"moments","feeders":["window"],"id":7,"include_items":true,"limit":50,"snippet_bytes":2000}"# + "\n")
        #expect(text(RPCRequest.showImage(id: "5c2a9d40").line(id: 8)) == #"{"cmd":"show_image","id":8,"item_id":"5c2a9d40"}"# + "\n")
        #expect(
            text(RPCRequest.sync(feeders: [.shell, .transcript, .codex, .cursor], budgetMs: 250).line(id: 12))
                == #"{"budget_ms":250,"cmd":"sync","feeders":["shell","transcript","codex","cursor"],"id":12}"# + "\n")
    }

    @Test func hasImageQueryEmitsOnlyWhenTrue() {
        #expect(
            text(RPCRequest.recent(RPCQuery(hasImage: true)).line(id: 21))
                == #"{"cmd":"recent","has_image":true,"id":21,"limit":50,"snippet_bytes":2000}"# + "\n")
        #expect(
            text(RPCRequest.moments(RPCQuery(hasImage: true), includeItems: true).line(id: 22))
                == #"{"cmd":"moments","has_image":true,"id":22,"include_items":true,"limit":50,"snippet_bytes":2000}"# + "\n")
        #expect(
            text(RPCRequest.search(terms: "payment", RPCQuery(hasImage: true)).line(id: 23))
                == #"{"cmd":"search","has_image":true,"id":23,"limit":50,"snippet_bytes":2000,"terms":"payment"}"# + "\n")
        // Omitted when false (byte-identical to pre-Wave 8 wire format).
        #expect(!text(RPCRequest.recent(RPCQuery(hasImage: false)).line(id: 24)).contains("has_image"))
        #expect(!text(RPCRequest.moments(RPCQuery(hasImage: false), includeItems: true).line(id: 25)).contains("has_image"))
        #expect(!text(RPCRequest.search(terms: "payment", RPCQuery(hasImage: false)).line(id: 26)).contains("has_image"))
    }

    @Test func similarRequestEncodesItemLimitAndOptionalMaxDistance() {
        #expect(
            text(RPCCodec.similarRequest(id: 30, itemID: "5c2a9d40"))
                == #"{"cmd":"similar","id":30,"item_id":"5c2a9d40","limit":6}"# + "\n")
        #expect(
            text(RPCCodec.similarRequest(id: 31, itemID: "5c2a9d40", limit: 4, maxDistance: 0.25))
                == #"{"cmd":"similar","id":31,"item_id":"5c2a9d40","limit":4,"max_distance":0.25}"# + "\n")
        // Non-finite maxDistance is omitted rather than breaking JSON encoding.
        #expect(
            text(RPCRequest.similar(itemID: "5c2a9d40", limit: 3, maxDistance: .nan).line(id: 32))
                == #"{"cmd":"similar","id":32,"item_id":"5c2a9d40","limit":3}"# + "\n")
    }

    @Test func syncRequestEncodesFeedersAndBudgetForWarmRpc() {
        #expect(
            text(RPCCodec.syncRequest(id: 12, feeders: [.shell, .transcript, .codex, .cursor], budgetMs: 250))
                == #"{"budget_ms":250,"cmd":"sync","feeders":["shell","transcript","codex","cursor"],"id":12}"# + "\n")
        #expect(
            text(RPCCodec.syncRequest(id: 13, feeders: [.transcript, .note]))
                == #"{"budget_ms":250,"cmd":"sync","feeders":["transcript","note"],"id":13}"# + "\n")
        #expect(
            text(RPCCodec.syncRequest(id: 14, feeders: [], budgetMs: 100))
                == #"{"budget_ms":100,"cmd":"sync","feeders":[],"id":14}"# + "\n")
    }

    @Test func aWindowTravelsAsOneLineWhateverItHolds() throws {
        let window = Data("{\n  \"v\": 1,\n  \"app\": \"Editor\",\n  \"nodes\": []\n}".utf8)
        let line = RPCRequest.capture(window: window).line(id: 6)
        #expect(line.filter { $0 == 0x0A }.count == 1)
        #expect(line.last == 0x0A)
        let request = try #require(try JSONSerialization.jsonObject(with: line) as? [String: Any])
        #expect(request["cmd"] as? String == "capture")
        #expect(Data((request["window"] as? String ?? "").utf8) == window)
    }

    @Test func searchWordsCannotBeOptions() {
        #expect(RPCRequest.words("--home /tmp/elsewhere  -h auth") == ["home", "/tmp/elsewhere", "h", "auth"])
        #expect(RPCRequest.words("a b c d e f g h i j").count == 8)
        #expect(RPCRequest.words(" -- ").isEmpty)
    }

    @Test func loneUtf16SurrogateSerializesWithoutCrashing() {
        let loneSurrogate = NSString(characters: [0xD800], length: 1) as String
        let line = RPCRequest.note(text: "before \(loneSurrogate) after").line(id: 9)
        #expect(line.last == 0x0A)
        #expect(String(decoding: line, as: UTF8.self).contains(#""cmd":"note""#))
    }
}

@Suite struct ReplyTests {
    static let hit =
        #"{"v":1,"id":"5c2a9d40","feeder":"window","ref":null,"locator":"TextEdit","at":"2026-10-08T21:16:11.123456789Z","snippet":"Notes.txt\nSecond line\nThird"}"#

    @Test func anRpcResultDecodes() throws {
        let hits = try RPCCodec.result([Hit].self, rpcReply: Data(#"{"id":7,"ok":true,"result":[\#(Self.hit)]}"#.utf8))
        let item = try MomentItem(hit: try #require(hits.first))
        #expect(item.id == "5c2a9d40")
        #expect(item.kind == .appshot)
        #expect(item.app.name == "TextEdit")
        #expect(item.place == nil)
        #expect(item.title == "Notes.txt")
        #expect(item.body == "Second line\nThird")
        #expect(item.capturedAt == Date(timeIntervalSince1970: 1_791_494_171))
        #expect(!item.hasImage)
    }

    @Test func anRpcRefusalIsATypedError() {
        func refusal(_ code: String, retryable: Bool = false) -> FatfishError? {
            let line = Data(#"{"id":1,"ok":false,"code":"\#(code)","retryable":\#(retryable)}"#.utf8)
            do {
                _ = try RPCCodec.result(StatusReply.self, rpcReply: line)
                return nil
            } catch {
                return error
            }
        }
        #expect(refusal("usage") == .usage)
        #expect(refusal("not_found") == .notFound)
        #expect(refusal("journal_writer_already_open", retryable: true) == .busy)
        #expect(refusal("not_initialized") == .notInitialized)
        #expect(refusal("key_permissions_too_open") == .journalUnavailable)
        #expect(refusal("journal_missing") == .journalUnavailable)
        #expect(refusal("source_disabled") == .sourceOff)
        #expect(refusal("source_paused") == .sourcePaused)
        #expect(refusal("internal") == .refused(code: "internal"))
    }

    @Test func aReplyNamesTheRequestItAnswers() {
        #expect(RPCCodec.replyID(Data(#"{"id":12,"ok":true,"result":[]}"#.utf8)) == 12)
        // Top-level scanner skips nested `"id"` keys inside `result` and finds the outer `"id"`.
        #expect(RPCCodec.replyID(Data(#"{"ok":true,"result":{"id":99,"nested":[{"id":100}]},"id":12}"#.utf8)) == 12)
        #expect(RPCCodec.replyID(Data(#"{"id":null,"ok":false,"code":"invalid_json","retryable":false}"#.utf8)) == nil)
        #expect(RPCCodec.replyID(Data(#"{"id":"12","ok":true}"#.utf8)) == nil)
        #expect(RPCCodec.replyID(Data(#"{"v":1,"ok":false,"code":"usage","retryable":false}"#.utf8)) == nil)
        #expect(RPCCodec.replyID(Data("Usage: fatfish".utf8)) == nil)
    }

    @Test func forgetPreviewDecodesGaps() throws {
        let json = #"{"v":1,"ok":true,"dry_run":true,"would_forget":0,"would_forget_gaps":2,"first_at":null,"last_at":null}"#
        let preview = try RPCCodec.result(ForgetPreviewReply.self, stdout: Data(json.utf8)).preview
        #expect(preview.items == 0)
        #expect(preview.gaps == 2)
        #expect(preview.hasAnythingToForget)
    }

    @Test func aReplyThatIsNotTheProtocolIsUnreadable() {
        for line in ["", "{", #"{"id":1,"ok":true}"#, #"{"id":1,"ok":false}"#, #"{"id":1,"ok":true,"result":"text"}"#] {
            #expect(throws: FatfishError.unreadable) { try RPCCodec.result([Hit].self, rpcReply: Data(line.utf8)) }
        }
    }

    @Test func aOneShotRefusalIsTheSameTypedError() {
        let refusal = Data(#"{"v":1,"ok":false,"code":"not_initialized","retryable":false}"#.utf8 + [0x0A])
        #expect(throws: FatfishError.notInitialized) { try RPCCodec.result(StatusReply.self, stdout: refusal) }
        let broken = Data(#"{"v":1,"ok":false,"code":"key_permissions_too_open","retryable":false}"#.utf8 + [0x0A])
        #expect(throws: FatfishError.journalUnavailable) { try RPCCodec.result(StatusReply.self, stdout: broken) }
        #expect(throws: FatfishError.unreadable) { try RPCCodec.result(StatusReply.self, stdout: Data()) }
    }

    @Test func showCarriesTheWholeTextAndThePictureWhenThereIsOne() throws {
        let plain = #"{"v":1,"id":"a","feeder":"window","ref":null,"locator":"Design","at":"2026-12-07T14:21:00Z","text":"All of it"}"#
        #expect(try RPCCodec.result(ShownItem.self, stdout: Data(plain.utf8)).imagePath == nil)
        let pictured = plain.dropLast() + #","image_path":"/tmp/views/a.webp","mime_type":"image/webp","width":1568,"height":980}"#
        let shown = try RPCCodec.result(ShownItem.self, stdout: Data(pictured.utf8))
        #expect(shown.text == "All of it")
        #expect(shown.imagePath == "/tmp/views/a.webp")
    }

    @Test func showImageReplyDecodesOverRpc() throws {
        let reply = Data(
            #"{"id":11,"ok":true,"result":{"id":"a","image_path":"/tmp/views/a.webp","mime_type":"image/webp","width":1568,"height":980}}"#
                .utf8)
        let image = try RPCCodec.result(ShownImage.self, rpcReply: reply)
        #expect(image.id == "a")
        #expect(image.imagePath == "/tmp/views/a.webp")
        #expect(image.mimeType == "image/webp")
        #expect(image.width == 1568)
        #expect(image.height == 980)

        let missing = Data(#"{"id":12,"ok":false,"code":"image_not_found","retryable":false}"#.utf8)
        #expect(throws: FatfishError.refused(code: "image_not_found")) {
            _ = try RPCCodec.result(ShownImage.self, rpcReply: missing)
        }
    }

    @Test func syncResultDecodesFullMinimalAndRefusalReplies() throws {
        let fullReply = Data(
            #"{"id":12,"ok":true,"result":{"stored":3,"duplicates":12,"tombstoned":1,"skipped_secrets":2,"rejected":4,"complete":true,"dirty_files":5,"scanned_files":136}}"#
                .utf8)
        let full = try RPCCodec.result(RPCSyncResult.self, rpcReply: fullReply)
        #expect(
            full
                == RPCSyncResult(
                    stored: 3, duplicates: 12, tombstoned: 1, skippedSecrets: 2,
                    rejected: 4, complete: true, dirtyFiles: 5, scannedFiles: 136))

        // Minimal test fixtures with only `stored` and `complete` default optional counters to 0.
        let minimalReply = Data(#"{"id":13,"ok":true,"result":{"stored":7,"complete":false}}"#.utf8)
        let minimal = try RPCCodec.result(RPCSyncResult.self, rpcReply: minimalReply)
        #expect(minimal == RPCSyncResult(stored: 7, complete: false))

        // Direct JSONDecoder (without convertFromSnakeCase) also decodes snake_case counters cleanly.
        let directJSON = Data(
            #"{"stored":1,"skipped_secrets":2,"complete":true,"dirty_files":3,"scanned_files":9}"#.utf8)
        let direct = try JSONDecoder().decode(RPCSyncResult.self, from: directJSON)
        #expect(direct == RPCSyncResult(stored: 1, skippedSecrets: 2, complete: true, dirtyFiles: 3, scannedFiles: 9))

        // Missing required `stored` or `complete` fails closed as unreadable.
        let missingStored = Data(#"{"id":14,"ok":true,"result":{"complete":true}}"#.utf8)
        #expect(throws: FatfishError.unreadable) { _ = try RPCCodec.result(RPCSyncResult.self, rpcReply: missingStored) }
        let missingComplete = Data(#"{"id":15,"ok":true,"result":{"stored":1}}"#.utf8)
        #expect(throws: FatfishError.unreadable) { _ = try RPCCodec.result(RPCSyncResult.self, rpcReply: missingComplete) }

        // Refusals map to typed FatfishError values.
        let unsupported = Data(#"{"id":16,"ok":false,"code":"usage","retryable":false}"#.utf8)
        #expect(throws: FatfishError.usage) { _ = try RPCCodec.result(RPCSyncResult.self, rpcReply: unsupported) }
        let busy = Data(#"{"id":17,"ok":false,"code":"journal_writer_already_open","retryable":true}"#.utf8)
        #expect(throws: FatfishError.busy) { _ = try RPCCodec.result(RPCSyncResult.self, rpcReply: busy) }
    }

    @Test func timestampsAreRfc3339WithOrWithoutAFraction() {
        let expected = Date(timeIntervalSince1970: 1_791_494_171)
        #expect(Timestamp.date("2026-10-08T21:16:11Z") == expected)
        #expect(Timestamp.date("2026-10-08T23:16:11+02:00") == expected)
        #expect(Timestamp.date("2026-10-08T21:16:11.5Z") == expected)
        #expect(Timestamp.date("2026-10-08T23:16:11.123456789+02:00") == expected)
        #expect(Timestamp.date("yesterday") == nil)
    }

    @Test func hitDecodesBothImageAndHasImageFields() throws {
        let withImage = #"{"v":1,"id":"a1","feeder":"window","ref":null,"locator":"Design","at":"2026-12-07T14:21:00Z","snippet":"Title","image":true}"#
        let withHasImage = #"{"v":1,"id":"a2","feeder":"window","ref":null,"locator":"Design","at":"2026-12-07T14:21:00Z","snippet":"Title","has_image":true}"#
        let hits = try RPCCodec.result([Hit].self, rpcReply: Data(#"{"id":1,"ok":true,"result":[\#(withImage),\#(withHasImage)]}"#.utf8))
        let items = try hits.map { try MomentItem(hit: $0) }
        #expect(items.count == 2)
        #expect(items[0].hasImage)
        #expect(items[1].hasImage)
    }

    @Test func hitDecodesNearDuplicateOfAndPreservesThroughMomentsReply() throws {
        let json = #"{"v":1,"id":"a","feeder":"window","ref":null,"locator":"Design","at":"2026-12-07T14:21:00Z","snippet":"Checkout redesign","near_duplicate_of":"prev9"}"#
        let hits = try RPCCodec.result([Hit].self, rpcReply: Data(#"{"id":1,"ok":true,"result":[\#(json)]}"#.utf8))
        let item = try MomentItem(hit: try #require(hits.first))
        #expect(item.nearDuplicateOf == "prev9")

        // When MomentsReply propagates entry.hasImage onto window items, nearDuplicateOf must survive.
        let lineWithImage = MomentsReplyTests.line.replacingOccurrences(of: #""has_image":false"#, with: #""has_image":true"#)
        let moment = try #require(try MomentsReplyTests.reply(lineWithImage).moments(of: [item]).first)
        let preserved = try #require(moment.items.first { $0.id == "a" })
        #expect(preserved.hasImage)
        #expect(preserved.nearDuplicateOf == "prev9")
    }

    @Test func anItemWithNoReadableTimeIsNotShown() {
        let hit = Hit(id: "a", feeder: "note", at: "soon", snippet: "x")
        #expect(throws: FatfishError.unreadable) { try MomentItem(hit: hit) }
    }

    @Test func aFeederThisAppDoesNotKnowStillReads() throws {
        let item = try MomentItem(hit: Hit(id: "a", feeder: "voice", locator: "desk", at: "2026-12-07T14:21:00Z", snippet: "\n  Hello  \n"))
        #expect(item.kind == .code)
        #expect(item.app.name == "Other")
        #expect(item.title == "Hello")
        #expect(item.body.isEmpty)
    }
}

/// Status lines matching `fatfish status --json`.
@Suite struct StatusTests {
    static let healthy =
        #"{"v":1,"generated_at":"2026-10-08T15:00:00+02:00","stored_on":"this_device","encrypted":true,"capture_enabled":true,"continuity":"healthy","continuous_since":"2026-10-01T09:12:00+02:00","gap":null,"sources":[{"id":"git","label":"Git","state":"live","detail":"3 repos","last_event_at":"2026-10-08T14:56:00+02:00","failed_at":null},{"id":"note","label":"Notes","state":"live","detail":"This machine","last_event_at":"2026-10-08T14:00:00+02:00","failed_at":null}]}"#
    static let gap =
        #"{"v":1,"generated_at":"2026-10-08T10:05:00+02:00","stored_on":"this_device","encrypted":true,"capture_enabled":true,"continuity":"gap","continuous_since":null,"gap":{"gap_id":"00000000-0000-4000-8000-000000000042","since":"2026-10-08T09:40:00+02:00","feeder":"git","reason":"adapter_unavailable"},"sources":[{"id":"git","label":"Git","state":"failed","detail":"3 repos","last_event_at":"2026-10-08T09:38:00+02:00","failed_at":"2026-10-08T09:40:00+02:00"},{"id":"note","label":"Notes","state":"live","detail":"This machine","last_event_at":"2026-10-08T08:50:00+02:00","failed_at":null}]}"#
    static let empty =
        #"{"v":1,"generated_at":"2026-10-08T15:00:00+02:00","stored_on":"this_device","encrypted":true,"capture_enabled":false,"continuity":null,"continuous_since":null,"gap":null,"sources":[]}"#

    static func status(_ line: String) throws -> JournalStatus {
        try RPCCodec.result(StatusReply.self, stdout: Data(line.utf8)).status
    }

    @Test func healthy() throws {
        let status = try Self.status(Self.healthy)
        #expect(status.captureEnabled)
        #expect(status.continuity == .healthy)
        #expect(status.sources.map(\.feeder) == [.git, .note])
        #expect(status.source(.git).state == .live)
        #expect(status.source(.git).lastActiveAt == Timestamp.date("2026-10-08T12:56:00Z"))
        // Never configured, so status leaves it out: off.
        #expect(status.source(.window) == SourceStatus(feeder: .window, state: .off))
    }

    @Test func gap() throws {
        let status = try Self.status(Self.gap)
        #expect(status.continuity == .gap(since: Timestamp.date("2026-10-08T07:40:00Z"), feeder: .git))
        #expect(status.source(.git).state == .failed)
    }

    @Test func firstRun() throws {
        let status = try Self.status(Self.empty)
        #expect(!status.captureEnabled)
        #expect(status.continuity == .firstRun)
        #expect(status.sources.isEmpty)
    }

    @Test func theSameLineReadsOverRpc() throws {
        let reply = Data(#"{"id":1,"ok":true,"result":\#(Self.healthy)}"#.utf8)
        #expect(try RPCCodec.result(StatusReply.self, rpcReply: reply).status == (try Self.status(Self.healthy)))
    }

    @Test func windowPicturesAreTheirOwnConsent() throws {
        let line = Self.healthy.replacingOccurrences(
            of: #"{"id":"note","label":"Notes","state":"live""#, with: #"{"id":"window","label":"Window captures","images_enabled":true,"state":"paused""#)
        let window = try Self.status(line).source(.window)
        #expect(window.imagesEnabled)
        #expect(window.state == .paused)
        #expect(!window.isOn)
    }

    @Test func aSourceFromANewerFatfishIsLeftOut() throws {
        let line = Self.healthy.replacingOccurrences(of: #""id":"note""#, with: #""id":"voice""#)
        #expect(try Self.status(line).sources.map(\.feeder) == [.git])
    }

    @Test func globalGitHookStatusDecodesFromStatusLine() throws {
        #expect(!(try Self.status(Self.healthy).globalGitHookInstalled))
        let withHook = Self.healthy.dropLast() + #","global_git_hook":"installed"}"#
        #expect(try Self.status(String(withHook)).globalGitHookInstalled)
    }
}

/// The `recent --moments --json` line (src/engine/moments.rs).
@Suite struct MomentsReplyTests {
    static let line =
        #"{"schema_version":1,"moments":[{"id":"0b1c2d3e4f506172","day":"Today","display_time":"14:28","started_at":"2026-12-07T14:21:00Z","ended_at":"2026-12-07T14:28:00Z","title":"Checkout payment step","apps":["Design","checkout-web"],"item_ids":["a","b"],"has_image":false}]}"#
    static let items = [
        Hit(id: "a", feeder: "window", locator: "Design", at: "2026-12-07T14:21:00Z", snippet: "Checkout redesign", image: true),
        Hit(id: "b", feeder: "git", ref: "9c41e07", locator: "checkout-web", at: "2026-12-07T14:28:00Z", snippet: "Keep Apple Pay above the card form"),
    ].map { try! MomentItem(hit: $0) }

    static func reply(_ line: String) throws -> MomentsReply { try RPCCodec.result(MomentsReply.self, stdout: Data(line.utf8)) }

    @Test func momentsKeepTheServersIdAndTitleAndHoldTheItemsRecentListed() throws {
        let moments = try Self.reply(Self.line).moments(of: Self.items)
        let moment = try #require(moments.first)
        #expect(moments.count == 1)
        #expect(moment.id == "0b1c2d3e4f506172")
        #expect(moment.title == "Checkout payment step")
        #expect(moment.items.map(\.id) == ["b", "a"])
        #expect(moment.items[1].hasImage)
        #expect(moment.items[0].place == "checkout-web")
        #expect(moment.startedAt == Timestamp.date("2026-12-07T14:21:00Z"))
    }

    @Test func anItemStoredBetweenTheTwoReadsWaitsForTheNextRefresh() throws {
        let line = Self.line.replacingOccurrences(of: #""item_ids":["a","b"]"#, with: #""item_ids":["a","b","c"]"#)
        #expect(try Self.reply(line).moments(of: Self.items).first?.items.map(\.id) == ["b", "a"])
        // Server started_at is preserved even when the oldest item fell outside the recent slice.
        let onlyB = try Self.reply(Self.line).moments(of: [Self.items[1]])
        #expect(onlyB.first?.startedAt == Timestamp.date("2026-12-07T14:21:00Z"))
        // A moment of nothing `recent` listed is not shown.
        #expect(try Self.reply(Self.line).moments(of: []).isEmpty)
    }

    @Test func momentsPropagateEntryHasImageToWindowItemsWhenHitsOmitImageField() throws {
        let lineWithImage = Self.line.replacingOccurrences(of: #""has_image":false"#, with: #""has_image":true"#)
        let plainHits = [
            Hit(id: "a", feeder: "window", locator: "Design", at: "2026-12-07T14:21:00Z", snippet: "Checkout redesign"),
            Hit(id: "b", feeder: "git", ref: "9c41e07", locator: "checkout-web", at: "2026-12-07T14:28:00Z", snippet: "Keep Apple Pay above the card form"),
        ].map { try! MomentItem(hit: $0) }

        let moment = try #require(try Self.reply(lineWithImage).moments(of: plainHits).first)
        let windowItem = try #require(moment.items.first { $0.id == "a" })
        let gitItem = try #require(moment.items.first { $0.id == "b" })
        #expect(windowItem.hasImage)
        #expect(!gitItem.hasImage)
    }

    @Test func aNewerSchemaIsNotGuessedAt() throws {
        let newer = Self.line.replacingOccurrences(of: #""schema_version":1"#, with: #""schema_version":2"#)
        #expect(throws: FatfishError.unreadable) { try Self.reply(newer).moments(of: Self.items) }
    }

    @Test func aReplyInAnyOtherShapeIsUnreadable() {
        // Moments that carry their items instead of ids, and a moment missing a field.
        let carried = #"{"schema_version":1,"moments":[{"id":"m1","title":"Checkout","items":[]}]}"#
        let partial = Self.line.replacingOccurrences(of: #","has_image":false"#, with: "")
        for line in [carried, partial] {
            #expect(throws: FatfishError.unreadable) { try Self.reply(line) }
        }
    }

    @Test func hydratedMomentsDecodesInlineItemsOverRpc() throws {
        let withItems = Data(
            #"{"id":4,"ok":true,"result":{"schema_version":1,"moments":[{"id":"0b1c2d3e4f506172","day":"Today","display_time":"14:28","started_at":"2026-12-07T14:21:00Z","ended_at":"2026-12-07T14:28:00Z","title":"Checkout payment step","apps":["Design","checkout-web"],"item_ids":["a","b"],"has_image":true}],"items":[{"v":1,"id":"a","feeder":"window","ref":null,"locator":"Design","at":"2026-12-07T14:21:00Z","snippet":"Checkout redesign","image":true},{"v":1,"id":"b","feeder":"git","ref":"9c41e07","locator":"checkout-web","at":"2026-12-07T14:28:00Z","snippet":"Keep Apple Pay above the card form"}]}}"#
                .utf8)
        let moments = try RPCCodec.result(MomentsReply.self, rpcReply: withItems).hydratedMoments()
        let moment = try #require(moments.first)
        #expect(moments.count == 1)
        #expect(moment.id == "0b1c2d3e4f506172")
        #expect(moment.title == "Checkout payment step")
        #expect(moment.items.map(\.id) == ["b", "a"])
        #expect(moment.items[1].hasImage)

        // Without inline `items`, `hydratedMoments()` fails closed as unreadable.
        #expect(throws: FatfishError.unreadable) { try Self.reply(Self.line).hydratedMoments() }

        // Empty moments + empty items returns an empty array cleanly.
        let empty = Data(#"{"id":5,"ok":true,"result":{"schema_version":1,"moments":[],"items":[]}}"#.utf8)
        #expect(try RPCCodec.result(MomentsReply.self, rpcReply: empty).hydratedMoments().isEmpty)
    }
}

@Suite struct ProvenanceTests {
    @Test func provenanceIsAPlaceOrAnAppNeverASource() throws {
        let at = "2026-12-07T14:21:00Z"
        let commit = try MomentItem(hit: Hit(id: "a", feeder: "git", locator: "checkout-web", at: at, snippet: "Keep Apple Pay above the card form"))
        let note = try MomentItem(hit: Hit(id: "b", feeder: "note", at: at, snippet: "Standup"))
        let window = try MomentItem(hit: Hit(id: "c", feeder: "window", locator: "Design", at: at, snippet: "Checkout redesign"))
        let namelessWindow = try MomentItem(hit: Hit(id: "d", feeder: "window", locator: nil, at: at, snippet: "Untitled"))
        #expect(commit.provenance == "checkout-web")
        #expect(note.provenance == nil)
        #expect(window.provenance == "Design")
        #expect(namelessWindow.provenance == nil)
        for item in SyntheticFatfishData.moments.flatMap(\.items) {
            #expect(!Feeder.allCases.map(\.label).contains(item.provenance ?? ""))
        }
    }

    @Test func clientRejectsUnsafeIDsAndHandlesEmptyMomentsOverSingleRpc() async throws {
        actor CountingEmptyBackend: FatfishBackend {
            private(set) var rpcCalls = 0
            private(set) var runs: [[String]] = []
            func rpc(_ line: Data, id: Int) -> Data {
                rpcCalls += 1
                return Data(#"{"id":\#(id),"ok":true,"result":{"schema_version":1,"moments":[],"items":[]}}"#.utf8)
            }
            func run(_ arguments: [String], stdin: Data?) -> Data {
                runs.append(arguments)
                return Data()
            }
        }
        let backend = CountingEmptyBackend()
        let client = FatfishClient(backend: backend)
        #expect(try await client.moments().isEmpty)
        #expect(await backend.rpcCalls == 1)
        #expect(await backend.runs.isEmpty)

        await #expect(throws: FatfishError.usage) { _ = try await client.text(of: "") }
        await #expect(throws: FatfishError.usage) { _ = try await client.text(of: "--all") }
        await #expect(throws: FatfishError.usage) { _ = try await client.forget(.item("-bad")) }
        await #expect(throws: FatfishError.usage) { _ = try await client.image(of: "--flag") }
        #expect(await backend.rpcCalls == 1)
        #expect(await backend.runs.isEmpty)
    }

    @Test func forgetDetailedDecodesForgottenGaps() async throws {
        actor GapForgetBackend: FatfishBackend {
            func rpc(_ line: Data, id: Int) -> Data { Data() }
            func run(_ arguments: [String], stdin: Data?) -> Data {
                Data(#"{"v":1,"ok":true,"forgotten":0,"forgotten_gaps":3}"#.utf8 + [0x0A])
            }
        }
        let client = FatfishClient(backend: GapForgetBackend())
        let result = try await client.forgetDetailed(.everything)
        #expect(result == ForgetResult(items: 0, gaps: 3))
    }

    @Test func momentsHydratesAllItemsInSingleWarmRpcWithZeroSubprocesses() async throws {
        actor WarmMomentsBackend: FatfishBackend {
            private(set) var rpcCommands: [String] = []
            private(set) var runs: [[String]] = []
            func rpc(_ line: Data, id: Int) -> Data {
                if let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
                    let cmd = obj["cmd"] as? String
                {
                    rpcCommands.append(cmd)
                    if cmd == "moments", obj["include_items"] as? Bool == true {
                        return Data(
                            #"{"id":\#(id),"ok":true,"result":{"schema_version":1,"moments":[{"id":"m-new","day":"Today","display_time":"14:21","started_at":"2026-12-07T14:21:00Z","ended_at":"2026-12-07T14:21:00Z","title":"Recent note","apps":[],"item_ids":["new1"],"has_image":false},{"id":"m-old","day":"Yesterday","display_time":"Yesterday 11:00","started_at":"2026-12-06T11:00:00Z","ended_at":"2026-12-06T11:00:00Z","title":"Older work","apps":["Editor"],"item_ids":["old51"],"has_image":false}],"items":[{"v":1,"id":"new1","feeder":"note","ref":null,"locator":null,"at":"2026-12-07T14:21:00Z","snippet":"Recent note"},{"v":1,"id":"old51","feeder":"window","ref":null,"locator":"Editor","at":"2026-12-06T11:00:00Z","snippet":"Older item\nRecovered body"}]}}"#
                                .utf8)
                    }
                }
                return Data(#"{"id":\#(id),"ok":false,"code":"usage","retryable":false}"#.utf8)
            }
            func run(_ arguments: [String], stdin: Data?) -> Data {
                runs.append(arguments)
                return Data()
            }
        }
        let backend = WarmMomentsBackend()
        let client = FatfishClient(backend: backend)
        let moments = try await client.moments()
        #expect(moments.map(\.id) == ["m-new", "m-old"])
        #expect(moments[1].items.map(\.id) == ["old51"])
        #expect(moments[1].items.first?.title == "Older item")
        #expect(await backend.rpcCommands == ["moments"])
        #expect(await backend.runs.isEmpty)
    }

    @Test func imageUsesWarmRpcAndValidatesPathAndDistinguishesErrors() async throws {
        actor WarmImageBackend: FatfishBackend {
            private(set) var rpcCommands: [String] = []
            private(set) var runs: [[String]] = []
            func rpc(_ line: Data, id: Int) -> Data {
                guard let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
                    let cmd = obj["cmd"] as? String
                else {
                    return Data(#"{"id":\#(id),"ok":false,"code":"invalid_json","retryable":false}"#.utf8)
                }
                rpcCommands.append(cmd)
                guard cmd == "show_image", let itemID = obj["item_id"] as? String else {
                    return Data(#"{"id":\#(id),"ok":false,"code":"usage","retryable":false}"#.utf8)
                }
                switch itemID {
                case "ok1":
                    return Data(
                        #"{"id":\#(id),"ok":true,"result":{"id":"ok1","image_path":"/tmp/views/ok1.webp","mime_type":"image/webp","width":640,"height":480}}"#
                            .utf8)
                case "unsafe1":
                    return Data(
                        #"{"id":\#(id),"ok":true,"result":{"id":"unsafe1","image_path":"/tmp/../etc/passwd","mime_type":"image/webp","width":640,"height":480}}"#
                            .utf8)
                case "noimg":
                    return Data(#"{"id":\#(id),"ok":false,"code":"image_not_found","retryable":false}"#.utf8)
                case "busy1":
                    return Data(#"{"id":\#(id),"ok":false,"code":"journal_writer_already_open","retryable":true}"#.utf8)
                default:
                    return Data(#"{"id":\#(id),"ok":false,"code":"not_found","retryable":false}"#.utf8)
                }
            }
            func run(_ arguments: [String], stdin: Data?) -> Data {
                runs.append(arguments)
                return Data()
            }
        }
        let backend = WarmImageBackend()
        let client = FatfishClient(backend: backend)
        #expect(try await client.image(of: "ok1").path == "/tmp/views/ok1.webp")
        await #expect(throws: FatfishError.unreadable) { _ = try await client.image(of: "unsafe1") }
        await #expect(throws: FatfishError.refused(code: "image_not_found")) { _ = try await client.image(of: "noimg") }
        await #expect(throws: FatfishError.notFound) { _ = try await client.image(of: "missing") }
        await #expect(throws: FatfishError.busy) { _ = try await client.image(of: "busy1") }
        #expect(await backend.rpcCommands == ["show_image", "show_image", "show_image", "show_image", "show_image"])
        #expect(await backend.runs.isEmpty)

        // A pre-cancelled task throws `.busy` without issuing an RPC.
        let cancelled = Task { try await client.image(of: "ok1") }
        cancelled.cancel()
        await #expect(throws: FatfishError.busy) { _ = try await cancelled.value }
    }

    @Test func similarDecodesRepliesValidatesIDsAndDegradesGracefully() async throws {
        actor SimilarBackend: FatfishBackend {
            private(set) var lines: [String] = []
            func rpc(_ line: Data, id: Int) -> Data {
                lines.append(String(decoding: line, as: UTF8.self))
                guard let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
                    let itemID = obj["item_id"] as? String
                else {
                    return Data(#"{"id":\#(id),"ok":false,"code":"usage","retryable":false}"#.utf8)
                }
                switch itemID {
                case "i3":
                    return Data(
                        #"{"id":\#(id),"ok":true,"result":[{"v":1,"id":"i11","feeder":"window","ref":null,"locator":"Design","at":"2026-12-06T17:48:00Z","snippet":"Checkout redesign — shipping step\nAddress","image":true,"near_duplicate_of":"i3","distance":0.11,"changed_tiles":2}]}"#
                            .utf8)
                case "legacy":
                    return Data(#"{"id":\#(id),"ok":false,"code":"usage","retryable":false}"#.utf8)
                case "gone":
                    return Data(#"{"id":\#(id),"ok":false,"code":"not_found","retryable":false}"#.utf8)
                case "noimg":
                    return Data(#"{"id":\#(id),"ok":false,"code":"image_not_found","retryable":false}"#.utf8)
                case "busy":
                    return Data(#"{"id":\#(id),"ok":false,"code":"journal_writer_already_open","retryable":true}"#.utf8)
                default:
                    return Data(#"{"id":\#(id),"ok":true,"result":[]}"#.utf8)
                }
            }
            func run(_ arguments: [String], stdin: Data?) -> Data { Data() }
        }
        let backend = SimilarBackend()
        let client = FatfishClient(backend: backend)

        let hits = try await client.similar(to: "i3", limit: 4, maxDistance: 0.25)
        #expect(hits.count == 1)
        #expect(hits[0].id == "i11")
        #expect(hits[0].item.hasImage)
        #expect(hits[0].item.nearDuplicateOf == "i3")
        #expect(hits[0].distance == 0.11)
        #expect(hits[0].changedTiles == 2)
        #expect(await backend.lines.first == #"{"cmd":"similar","id":1,"item_id":"i3","limit":4,"max_distance":0.25}"# + "\n")

        // Older CLI (.usage), missing item (.notFound), and missing image degrade to [].
        #expect(try await client.similar(to: "legacy").isEmpty)
        #expect(try await client.similar(to: "gone").isEmpty)
        #expect(try await client.similar(to: "noimg").isEmpty)
        // Transient contention still surfaces as .busy.
        await #expect(throws: FatfishError.busy) { _ = try await client.similar(to: "busy") }
        // Invalid IDs are rejected locally without touching the backend.
        let callsBefore = await backend.lines.count
        await #expect(throws: FatfishError.usage) { _ = try await client.similar(to: "") }
        await #expect(throws: FatfishError.usage) { _ = try await client.similar(to: "--bad") }
        #expect(await backend.lines.count == callsBefore)
    }

    @Test func ingestImageNoteRunsCliCommandAndDecodesOutcome() async throws {
        actor IngestBackend: FatfishBackend {
            private(set) var calls: [([String], Data?)] = []
            var response = Data(#"{"v":1,"line":1,"status":"ok","id":"n9","image":true}"#.utf8 + [0x0A])
            func setResponse(_ data: Data) { response = data }
            func rpc(_ line: Data, id: Int) -> Data { Data() }
            func run(_ arguments: [String], stdin: Data?) -> Data {
                calls.append((arguments, stdin))
                return response
            }
        }
        let backend = IngestBackend()
        let client = FatfishClient(backend: backend)
        let payload = Data(#"{"v":1,"text":"Diagram"}"#.utf8)

        let saved = await client.ingestImageNote(payload: payload)
        #expect(saved == .saved(id: "n9", app: "Notes", hasImage: true))
        let call = try #require(await backend.calls.first)
        #expect(call.0 == ["ingest", "--feeder", "note", "--image", "-", "--json"])
        #expect(call.1 == payload)

        await backend.setResponse(Data(#"{"v":1,"line":1,"status":"rejected","code":"ocr_required"}"#.utf8 + [0x0A]))
        #expect(await client.ingestImageNote(payload: payload) == .failed("Image couldn't be scanned; nothing stored"))

        await backend.setResponse(Data(#"{"v":1,"ok":false,"code":"ocr_unavailable","retryable":false}"#.utf8 + [0x0A]))
        #expect(await client.ingestImageNote(payload: payload) == .failed("On-device image scanning isn't available on this Mac"))
    }

    @Test func isSafeAbsolutePathRejectsRelativeNullAndTraversal() {
        #expect(FatfishClient.isSafeAbsolutePath("/tmp/views/ok1.webp"))
        #expect(FatfishClient.isSafeAbsolutePath("/Users/example/.local/bin/fatfish"))
        #expect(!FatfishClient.isSafeAbsolutePath(""))
        #expect(!FatfishClient.isSafeAbsolutePath("relative/path.png"))
        #expect(!FatfishClient.isSafeAbsolutePath("/tmp/../etc/passwd"))
        #expect(!FatfishClient.isSafeAbsolutePath("/tmp/views/.."))
        #expect(!FatfishClient.isSafeAbsolutePath("/tmp/views/bad\0.png"))
    }
}
