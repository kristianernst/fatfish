import Foundation
import Testing

@testable import FatfishCore

/// Counts what the client asks a backend for.
private actor Recorder: FatfishBackend {
    private let backend: SyntheticBackend
    private(set) var rpcLines = 0
    private(set) var runs: [[String]] = []

    init(_ backend: SyntheticBackend) { self.backend = backend }

    func rpc(_ line: Data, id: Int) async -> Data? {
        rpcLines += 1
        return await backend.rpc(line, id: id)
    }

    func run(_ arguments: [String], stdin: Data?) async -> Data {
        runs.append(arguments)
        return await backend.run(arguments, stdin: stdin)
    }
}

/// Every fatfish the app may meet: with and without `rpc`, with and without `recent --moments`.
private let kinds = [(true, true), (true, false), (false, true), (false, false)]

private func tree(app: String, _ text: String...) -> Data {
    try! JSONSerialization.data(withJSONObject: ["v": 1, "app": app, "bundle": "example.fatfish", "nodes": text.map { ["depth": 0, "value": $0] }])
}

@Suite struct SyntheticRoundTripTests {
    @Test(arguments: kinds)
    func theTimelineIsTheSameOverEveryFatfish(hasRPC: Bool, groupsMoments: Bool) async throws {
        let client = FatfishClient(backend: SyntheticBackend(hasRPC: hasRPC, groupsMoments: groupsMoments))
        let moments = try await client.moments()
        #expect(moments.map { $0.items.map(\.id) } == SyntheticFatfishData.moments.map { $0.items.map(\.id) })
        #expect(moments.map(\.startedAt) == SyntheticFatfishData.moments.map(\.startedAt))
        // A fatfish that groups moments also names them. Without it the newest window does.
        #expect(moments[1].title == (groupsMoments ? "lens.rs: rank recent windows above older notes" : "lens.rs — fatfish"))
        #expect(moments[0].title == "Checkout redesign — payment step")
        #expect(moments[0].items[2].hasImage)
    }

    @Test(arguments: kinds)
    func statusIsTheSameOverEveryFatfish(hasRPC: Bool, groupsMoments: Bool) async throws {
        let client = FatfishClient(backend: SyntheticBackend(hasRPC: hasRPC, groupsMoments: groupsMoments))
        #expect(try await client.status() == SyntheticFatfishData.status)
    }

    @Test func withoutRpcEveryRequestIsARunAndRpcIsAskedOnce() async throws {
        let recorder = Recorder(SyntheticBackend(hasRPC: false, groupsMoments: false))
        let client = FatfishClient(backend: recorder)
        _ = try await client.status()
        _ = try await client.status()
        _ = try await client.text(of: "i3")
        #expect(await recorder.rpcLines == 1)
        #expect(await recorder.runs == [["status", "--json"], ["status", "--json"], ["show", "--json", "--id", "i3"]])
    }

    @Test func withRpcOnlyWhatRpcLacksIsARun() async throws {
        let recorder = Recorder(SyntheticBackend())
        let client = FatfishClient(backend: recorder)
        _ = try await client.status()
        _ = try await client.search("lens")
        #expect(await client.note("A note").isStored)
        try await client.setSource(.codex, .enable)
        #expect(await recorder.rpcLines == 3)
        #expect(await recorder.runs == [["source", "enable", "codex", "--json"]])
    }

    @Test func aFatfishWithoutMomentsIsAskedForThemOnce() async throws {
        let recorder = Recorder(SyntheticBackend(groupsMoments: false))
        let client = FatfishClient(backend: recorder)
        _ = try await client.moments()
        _ = try await client.moments()
        #expect(await recorder.runs.filter { $0.contains("--moments") }.count == 1)
        #expect(await recorder.rpcLines == 2)
    }

    @Test(arguments: kinds)
    func searchFindsEveryWordInAScope(hasRPC: Bool, groupsMoments: Bool) async throws {
        let client = FatfishClient(backend: SyntheticBackend(hasRPC: hasRPC, groupsMoments: groupsMoments))
        func found(_ terms: String, _ scope: SearchScope = .all) async throws -> [String] {
            try await client.search(terms, in: scope).flatMap { $0.items.map(\.id) }
        }
        #expect(try await found("lens") == ["i5", "i6", "i12", "i13"])
        #expect(try await found("lens ranking") == ["i6", "i13"])
        #expect(try await found("lens", .appshots) == ["i5", "i6", "i12"])
        #expect(try await found("lens", .code) == ["i13"])
        #expect(try await found("payment", .notes) == ["i8", "i10"])
        #expect(try await found("nothing-like-this").isEmpty)
    }

    @Test(arguments: SearchScope.allCases)
    func theTimelineInAScopeHoldsOnlyThatScope(scope: SearchScope) async throws {
        for (hasRPC, groupsMoments) in kinds {
            let moments = try await FatfishClient(backend: SyntheticBackend(hasRPC: hasRPC, groupsMoments: groupsMoments)).moments(in: scope)
            #expect(!moments.isEmpty)
            #expect(moments.allSatisfy { $0.items.allSatisfy { scope.contains($0.kind) } })
        }
    }

    @Test(arguments: [true, false])
    func aNoteIsStoredAndShown(hasRPC: Bool) async throws {
        let client = FatfishClient(backend: SyntheticBackend(hasRPC: hasRPC))
        guard case .saved(let id?, "Notes", false) = await client.note("Ship the HUD\nAfter the review") else {
            Issue.record("the note was not stored")
            return
        }
        let newest = try #require(try await client.moments().first?.items.first)
        #expect(newest.id == id)
        #expect(newest.kind == .note)
        #expect(newest.title == "Ship the HUD")
        #expect(try await client.text(of: id) == "Ship the HUD\nAfter the review")
    }

    @Test(arguments: [true, false])
    func consentIsThePersonsAndFatfishKeepsIt(hasRPC: Bool) async throws {
        let client = FatfishClient(backend: SyntheticBackend(hasRPC: hasRPC))
        #expect(await client.note("export API_TOKEN=tk_example_not_a_real_token") == .looksLikeSecret)
        try await client.setSource(.note, .pause)
        #expect(await client.note("While paused") == .capturePaused)
        #expect(try await client.status().source(.note).state == .paused)
        try await client.setSource(.note, .resume)
        #expect(await client.note("Back on").isStored)
        try await client.setSource(.note, .disable)
        #expect(await client.note("While off") == .captureOff)
        // Cursor was never configured: nothing is stored until the person turns it on.
        #expect(try await client.status().source(.cursor).state == .off)
        try await client.setSource(.cursor, .enable)
        #expect(try await client.status().source(.cursor).isOn)
    }

    @Test(arguments: [true, false])
    func aWindowIsCapturedWithItsPictureOnlyWhilePicturesAreOn(hasRPC: Bool) async throws {
        let client = FatfishClient(backend: SyntheticBackend(hasRPC: hasRPC))
        let window = tree(app: "Design", "Checkout redesign — review", "Three comments left")
        #expect(await client.capture(window: window, app: "Design") == .saved(id: "s1", app: "Design", hasImage: false))
        #expect(try await client.text(of: "s1") == "Checkout redesign — review\nThree comments left")
        try await client.setWindowImages(true)
        #expect(try await client.status().source(.window).imagesEnabled)
        #expect(await client.capture(window: window, app: "Design") == .saved(id: "s2", app: "Design", hasImage: true))
        try await client.setWindowImages(false)
        #expect(await client.capture(window: window, app: "Design") == .saved(id: "s3", app: "Design", hasImage: false))
        #expect(await client.capture(window: tree(app: "Design", " "), app: "Design") == .emptyWindow)
        #expect(await client.capture(window: tree(app: "Terminal", "export API_TOKEN=tk_example"), app: "Terminal") == .looksLikeSecret)
        try await client.setSource(.window, .disable)
        #expect(await client.capture(window: window, app: "Design") == .captureOff)
    }

    @Test(arguments: [true, false])
    func forgettingIsPreviewedThenDone(hasRPC: Bool) async throws {
        let client = FatfishClient(backend: SyntheticBackend(hasRPC: hasRPC))
        #expect(try await client.forgetPreview(.everything) == SyntheticFatfishData.forgetPreview)
        // A preview deletes nothing.
        #expect(try await client.moments().count == SyntheticFatfishData.moments.count)

        #expect(try await client.forgetPreview(.item("i3")).items == 1)
        #expect(try await client.forget(.item("i3")) == 1)
        await #expect(throws: FatfishError.notFound) { try await client.text(of: "i3") }
        #expect(try await client.forget(.item("i3")) == 0)

        #expect(try await client.forget(.everything) == SyntheticFatfishData.forgetPreview.items - 1)
        #expect(try await client.moments().isEmpty)
        #expect(try await client.forgetPreview(.everything) == ForgetPreview(items: 0))
    }

    @Test func theSyntheticJournalKeepsNoPicturesOnDisk() async {
        #expect(await FatfishClient(backend: SyntheticBackend()).image(of: "i3") == nil)
    }

    @Test func theSyntheticDataCoversWhatThePlatesShow() {
        let moments = SyntheticFatfishData.moments
        #expect(moments.count == 7)
        #expect(Set(moments.flatMap(\.items).map(\.kind)) == [.appshot, .note, .code])
        #expect(moments.contains { $0.leadItems.count == Moment.maxStackedApps && $0.items.count > Moment.maxStackedApps })
        #expect(Set(SyntheticFatfishData.status.sources.map(\.state)) == [.live, .paused, .idle, .off])
        #expect(SyntheticFatfishData.hud.contains { $0.outcome.isStored } && SyntheticFatfishData.hud.contains { !$0.outcome.isStored })
        #expect(SyntheticFatfishData.forgetPreview.items == moments.flatMap(\.items).count)
    }
}
