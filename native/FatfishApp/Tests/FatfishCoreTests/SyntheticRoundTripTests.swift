import Foundation
import Testing

@testable import FatfishCore

/// Counts what the client asks a backend for.
private actor Recorder: FatfishBackend {
    private let backend: SyntheticBackend
    private(set) var rpcLines = 0
    private(set) var runs: [[String]] = []

    init(_ backend: SyntheticBackend) { self.backend = backend }

    func rpc(_ line: Data, id: Int) async -> Data {
        rpcLines += 1
        return await backend.rpc(line, id: id)
    }

    func run(_ arguments: [String], stdin: Data?) async -> Data {
        runs.append(arguments)
        return await backend.run(arguments, stdin: stdin)
    }
}

private func tree(app: String, _ text: String...) -> Data {
    try! JSONSerialization.data(withJSONObject: ["v": 1, "app": app, "bundle": "example.fatfish", "nodes": text.map { ["depth": 0, "value": $0] }])
}

@Suite struct SyntheticRoundTripTests {
    @Test func theTimelineMatchesSyntheticMoments() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
        let moments = try await client.moments()
        #expect(moments.map { $0.items.map(\.id) } == SyntheticFatfishData.moments.map { $0.items.map(\.id) })
        #expect(moments.map(\.startedAt) == SyntheticFatfishData.moments.map(\.startedAt))
        #expect(moments[1].title == "lens.rs: rank recent windows above older notes")
        #expect(moments[0].title == "Checkout redesign — payment step")
        #expect(moments[0].items[2].hasImage)
    }

    @Test func statusMatchesSyntheticStatus() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
        #expect(try await client.status() == SyntheticFatfishData.status)
    }

    @Test func onlyWhatRpcLacksIsARun() async throws {
        let recorder = Recorder(SyntheticBackend())
        let client = FatfishClient(backend: recorder)
        _ = try await client.status()
        _ = try await client.moments()
        _ = try await client.search("lens")
        await #expect(throws: FatfishError.refused(code: "image_not_found")) { _ = try await client.image(of: "i3") }
        #expect(await client.note("A note").isStored)
        try await client.setSource(.codex, .enable)
        #expect(await recorder.rpcLines == 5)
        #expect(await recorder.runs == [["source", "enable", "codex", "--json"]])
    }

    @Test func searchFindsEveryWordInAScope() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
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
        let moments = try await FatfishClient(backend: SyntheticBackend()).moments(in: scope)
        #expect(!moments.isEmpty)
        #expect(moments.allSatisfy { $0.items.allSatisfy { scope.contains($0.kind) } })
    }

    @Test func aNoteIsStoredAndShown() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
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

    @Test func consentIsThePersonsAndFatfishKeepsIt() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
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

    @Test func aWindowIsCapturedWithItsPictureOnlyWhilePicturesAreOn() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
        let window = tree(app: "Design", "Checkout redesign — review", "Three comments left")
        #expect(await client.capture(window: window, app: "Design") == .saved(id: "s1", app: "Design", hasImage: false))
        #expect(try await client.text(of: "s1") == "Checkout redesign — review\nThree comments left")
        try await client.setWindowImages(true)
        #expect(try await client.status().source(.window).imagesEnabled)
        #expect(await client.capture(window: window, app: "Design") == .saved(id: "s2", app: "Design", hasImage: true))
        let imageWindow = try JSONSerialization.data(withJSONObject: [
            "v": 1, "app": "Design", "bundle": "example.fatfish",
            "nodes": [["depth": 0, "value": "Checkout redesign — pictured"]],
            "image": ["mime_type": "image/png", "data_base64": "iVBORw0KGgo=", "width": 16, "height": 12],
        ])
        #expect(await client.captureWithImage(window: imageWindow, app: "Design") == .saved(id: "s3", app: "Design", hasImage: true))
        try await client.setWindowImages(false)
        #expect(await client.capture(window: window, app: "Design") == .saved(id: "s4", app: "Design", hasImage: false))
        #expect(await client.capture(window: tree(app: "Design", " "), app: "Design") == .emptyWindow)
        #expect(await client.capture(window: tree(app: "Terminal", "export API_TOKEN=tk_example"), app: "Terminal") == .looksLikeSecret)
        try await client.setSource(.window, .disable)
        #expect(await client.capture(window: window, app: "Design") == .captureOff)
    }

    @Test func forgettingIsPreviewedThenDone() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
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
        await #expect(throws: FatfishError.refused(code: "image_not_found")) {
            _ = try await FatfishClient(backend: SyntheticBackend()).image(of: "i3")
        }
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
