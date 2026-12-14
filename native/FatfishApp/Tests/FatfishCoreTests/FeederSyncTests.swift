import Foundation
import Testing

@testable import FatfishCore

/// Records exact CLI commands invoked by `FatfishClient` and returns scripted stdout per command.
private actor ScriptedSyncBackend: FatfishBackend {
    private let responses: [String: Data]
    private(set) var runs: [[String]] = []

    init(responses: [String: Data] = [:]) {
        self.responses = responses
    }

    func rpc(_ line: Data, id: Int) -> Data {
        Data(#"{"id":\#(id),"ok":false,"code":"usage","retryable":false}"#.utf8)
    }

    func run(_ arguments: [String], stdin: Data?) -> Data {
        runs.append(arguments)
        let key = arguments.first ?? ""
        return responses[key] ?? Data()
    }
}

/// Records every warm `rpc` request and every cold `run` invocation, returning scripted per-slice replies.
private actor WarmSyncBackend: FatfishBackend {
    struct RecordedRPC: Equatable, Sendable {
        let id: Int
        let cmd: String
        let feeders: [String]
        let budgetMs: Int
    }

    private var replies: [@Sendable (Int) -> Data]
    private let defaultReply: @Sendable (Int) -> Data
    private let runResponses: [String: Data]
    private(set) var rpcCalls: [RecordedRPC] = []
    private(set) var runs: [[String]] = []

    init(
        replies: [@Sendable (Int) -> Data] = [],
        defaultReply: @escaping @Sendable (Int) -> Data = { id in
            Data(#"{"id":\#(id),"ok":true,"result":{"stored":0,"complete":true}}"#.utf8)
        },
        runResponses: [String: Data] = [:]
    ) {
        self.replies = replies
        self.defaultReply = defaultReply
        self.runResponses = runResponses
    }

    func rpc(_ line: Data, id: Int) -> Data {
        if let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any] {
            rpcCalls.append(
                RecordedRPC(
                    id: obj["id"] as? Int ?? -1,
                    cmd: obj["cmd"] as? String ?? "",
                    feeders: obj["feeders"] as? [String] ?? [],
                    budgetMs: obj["budget_ms"] as? Int ?? -1
                ))
        }
        let responder = replies.isEmpty ? defaultReply : replies.removeFirst()
        return responder(id)
    }

    func run(_ arguments: [String], stdin: Data?) -> Data {
        runs.append(arguments)
        return runResponses[arguments.first ?? ""] ?? Data()
    }
}

/// Wraps `SyntheticBackend` to count warm RPC vs cold subprocess invocations.
private actor CountingSyntheticBackend: FatfishBackend {
    private let inner = SyntheticBackend()
    private(set) var rpcFeeders: [[String]] = []
    private(set) var runs: [[String]] = []

    func rpc(_ line: Data, id: Int) async -> Data {
        if let obj = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
            obj["cmd"] as? String == "sync"
        {
            rpcFeeders.append(obj["feeders"] as? [String] ?? [])
        }
        return await inner.rpc(line, id: id)
    }

    func run(_ arguments: [String], stdin: Data?) async -> Data {
        runs.append(arguments)
        return await inner.run(arguments, stdin: stdin)
    }
}

@Suite struct FeederSyncTests {
    @Test func feederCommandsMatchRustCliSubcommands() {
        #expect(Feeder.shell.feedCommand == "feed-shell")
        #expect(Feeder.transcript.feedCommand == "feed-transcripts")
        #expect(Feeder.codex.feedCommand == "feed-codex")
        #expect(Feeder.cursor.feedCommand == "feed-cursor")
        #expect(Feeder.git.feedCommand == nil)
        #expect(Feeder.note.feedCommand == nil)
        #expect(Feeder.window.feedCommand == nil)
        #expect(Feeder.syncableFeeders == [.shell, .transcript, .codex, .cursor])
    }

    @Test func consentGateNeverRunsOffOrPausedFeeders() async {
        let backend = ScriptedSyncBackend(responses: [
            "feed-transcripts": Data(
                """
                {"v":1,"line":1,"status":"ok","id":"t1"}
                {"v":1,"line":2,"status":"dup","id":"t0"}
                {"v":1,"line":3,"status":"ok","id":"t2"}
                """.utf8),
            "feed-shell": Data(#"{"v":1,"line":1,"status":"ok","id":"s1"}"#.utf8),
            "feed-codex": Data(#"{"v":1,"line":1,"status":"ok","id":"c1"}"#.utf8),
            "feed-cursor": Data(#"{"v":1,"line":1,"status":"ok","id":"u1"}"#.utf8),
        ])
        let client = FatfishClient(backend: backend)

        // SyntheticFatfishData.status has:
        // - shell: paused (MUST NOT RUN)
        // - transcript: idle -> isOn == true (MUST RUN)
        // - codex: off (MUST NOT RUN)
        // - cursor: absent/unconfigured -> off (MUST NOT RUN)
        let stored = await client.syncEnabledFeeders(using: SyntheticFatfishData.status)
        #expect(stored == 2)
        #expect(await backend.runs == [["feed-transcripts", "--json"]])
    }

    @Test func syncEnabledFeedersRunsAllEnabledFileFeedersAndSkipsBusyGracefully() async {
        let busy = Data(#"{"v":1,"ok":false,"code":"journal_writer_already_open","retryable":true}"#.utf8 + [0x0A])
        let status = JournalStatus(
            captureEnabled: true,
            continuity: .healthy,
            sources: [
                SourceStatus(feeder: .git, state: .live),
                SourceStatus(feeder: .note, state: .live),
                SourceStatus(feeder: .window, state: .live),
                SourceStatus(feeder: .shell, state: .enabled),
                SourceStatus(feeder: .transcript, state: .live),
                SourceStatus(feeder: .codex, state: .idle),
                SourceStatus(feeder: .cursor, state: .paused),
            ]
        )
        let backend = ScriptedSyncBackend(responses: [
            "feed-shell": Data(#"{"v":1,"line":1,"status":"ok","id":"sh1"}"#.utf8),
            "feed-transcripts": busy,
            "feed-codex": Data(
                """
                {"v":1,"line":1,"status":"ok","id":"cx1"}
                {"v":1,"line":2,"status":"ok","id":"cx2"}
                {"v":1,"line":3,"status":"rejected","code":"secret_detected"}
                """.utf8),
        ])
        let client = FatfishClient(backend: backend)
        let stored = await client.syncEnabledFeeders(using: status)
        #expect(stored == 3)
        #expect(
            await backend.runs == [
                ["feed-shell", "--json"],
                ["feed-transcripts", "--json"],
                ["feed-codex", "--json"],
            ]
        )
    }

    @Test func syncFeederRejectsNonFileFeedersAndParsesReportLines() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
        await #expect(throws: FatfishError.usage) { _ = try await client.syncFeeder(.git) }
        await #expect(throws: FatfishError.usage) { _ = try await client.syncFeeder(.note) }
        await #expect(throws: FatfishError.usage) { _ = try await client.syncFeeder(.window) }

        // Consent refusal lines from SyntheticBackend map to typed errors.
        await #expect(throws: FatfishError.sourcePaused) { _ = try await client.syncFeeder(.shell) }
        await #expect(throws: FatfishError.sourceOff) { _ = try await client.syncFeeder(.codex) }
        await #expect(throws: FatfishError.sourceOff) { _ = try await client.syncFeeder(.cursor) }
        #expect(try await client.syncFeeder(.transcript) == FeedSyncResult())

        // Enabling shell allows syncFeeder(.shell) to succeed.
        try await client.setSource(.shell, .enable)
        #expect(try await client.syncFeeder(.shell) == FeedSyncResult())
    }

    @Test func feedSyncResultCodecHandlesEmptyMixedBusyAndRefusals() throws {
        #expect(try RPCCodec.feedSyncResult(stdout: Data()) == FeedSyncResult())
        #expect(try RPCCodec.feedSyncResult(stdout: Data("\n  \r\n".utf8)) == FeedSyncResult())

        let mixed = Data(
            """
            {"v":1,"line":1,"status":"ok","id":"a"}
            {"v":1,"line":2,"status":"dup","id":"b"}
            {"v":1,"line":3,"status":"rejected","code":"secret_detected"}
            {"v":1,"line":4,"status":"gap"}
            {"v":1,"line":5,"status":"ok","id":"c"}
            """.utf8
        )
        #expect(try RPCCodec.feedSyncResult(stdout: mixed) == FeedSyncResult(stored: 2, duplicates: 1, rejected: 1, gaps: 1))

        let busy = Data(#"{"v":1,"ok":false,"code":"journal_writer_already_open","retryable":true}"#.utf8)
        #expect(throws: FatfishError.busy) { _ = try RPCCodec.feedSyncResult(stdout: busy) }

        let disabled = Data(#"{"v":1,"line":1,"status":"rejected","code":"source_disabled"}"#.utf8)
        #expect(throws: FatfishError.sourceOff) { _ = try RPCCodec.feedSyncResult(stdout: disabled) }

        let paused = Data(#"{"v":1,"line":1,"status":"rejected","code":"source_paused"}"#.utf8)
        #expect(throws: FatfishError.sourcePaused) { _ = try RPCCodec.feedSyncResult(stdout: paused) }
    }

    @Test func gitGlobalHookStatusInstallAndUninstallRoundTrip() async throws {
        let absentBackend = SyntheticBackend(globalGitHookState: .absent)
        let client = FatfishClient(backend: absentBackend)
        #expect(try await client.status().globalGitHookInstalled == false)
        #expect(try await client.gitGlobalHookStatus() == .absent)

        #expect(try await client.installGitGlobalHook() == .installed)
        #expect(try await client.status().globalGitHookInstalled == true)
        #expect(try await client.gitGlobalHookStatus() == .installed)

        #expect(try await client.uninstallGitGlobalHook() == .absent)
        #expect(try await client.status().globalGitHookInstalled == false)

        // Foreign global core.hooksPath is preserved and reported as .foreign.
        let foreignClient = FatfishClient(backend: SyntheticBackend(globalGitHookState: .foreign))
        #expect(try await foreignClient.gitGlobalHookStatus() == .foreign)
        #expect(try await foreignClient.installGitGlobalHook() == .foreign)
        #expect(try await foreignClient.uninstallGitGlobalHook() == .foreign)
    }

    @Test func singleSliceWarmRpcSyncMakesOneRpcCallAndZeroSubprocesses() async {
        let status = JournalStatus(
            captureEnabled: true,
            continuity: .healthy,
            sources: [
                SourceStatus(feeder: .git, state: .live),
                SourceStatus(feeder: .note, state: .live),
                SourceStatus(feeder: .window, state: .live),
                SourceStatus(feeder: .shell, state: .enabled),
                SourceStatus(feeder: .transcript, state: .live),
                SourceStatus(feeder: .codex, state: .idle),
                SourceStatus(feeder: .cursor, state: .off),
            ]
        )
        let backend = WarmSyncBackend(replies: [
            { id in
                Data(
                    #"{"id":\#(id),"ok":true,"result":{"stored":3,"duplicates":12,"tombstoned":0,"skipped_secrets":0,"rejected":0,"complete":true,"dirty_files":2,"scanned_files":136}}"#
                        .utf8)
            }
        ])
        let client = FatfishClient(backend: backend)
        let stored = await client.syncEnabledFeeders(
            using: status,
            feeders: Feeder.syncableFeeders + [.note],
            budgetMs: 250
        )
        #expect(stored == 3)
        let calls = await backend.rpcCalls
        #expect(calls.count == 1)
        #expect(calls[0].cmd == "sync")
        #expect(calls[0].feeders == ["shell", "transcript", "codex", "note"])
        #expect(calls[0].budgetMs == 250)
        #expect(await backend.runs.isEmpty)
    }

    @Test func syntheticBackendHandlesWarmRpcSyncWithZeroSubprocesses() async throws {
        let counting = CountingSyntheticBackend()
        let client = FatfishClient(backend: counting)

        let direct = try await client.syncRPC(feeders: [.transcript, .note], budgetMs: 250)
        #expect(direct == RPCSyncResult(stored: 0, complete: true))

        let stored = await client.syncEnabledFeeders(
            using: SyntheticFatfishData.status,
            feeders: Feeder.syncableFeeders + [.note]
        )
        #expect(stored == 0)
        #expect(await counting.rpcFeeders == [["transcript", "note"], ["transcript", "note"]])
        #expect(await counting.runs.isEmpty)
    }

    @Test func multiSliceResumableRpcSyncAccumulatesStoredAndStopsOnComplete() async {
        let backend = WarmSyncBackend(replies: [
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":3,"complete":false}}"#.utf8) },
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":4,"complete":false}}"#.utf8) },
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":2,"complete":true}}"#.utf8) },
            // Must never be reached once complete == true.
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":99,"complete":true}}"#.utf8) },
        ])
        let client = FatfishClient(backend: backend)
        let stored = await client.syncEnabledFeeders(using: SyntheticFatfishData.status, budgetMs: 125)
        #expect(stored == 9)
        let calls = await backend.rpcCalls
        #expect(calls.count == 3)
        #expect(calls.allSatisfy { $0.cmd == "sync" && $0.feeders == ["transcript"] && $0.budgetMs == 125 })
        #expect(await backend.runs.isEmpty)
    }

    @Test func multiSliceRpcSyncStopsImmediatelyWhenCancelledMidLoop() async {
        let backend = WarmSyncBackend(replies: [
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":3,"complete":false}}"#.utf8) },
            { id in
                withUnsafeCurrentTask { $0?.cancel() }
                return Data(#"{"id":\#(id),"ok":true,"result":{"stored":4,"complete":false}}"#.utf8)
            },
            // Must never be reached after mid-loop cancellation.
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":99,"complete":true}}"#.utf8) },
        ])
        let client = FatfishClient(backend: backend)
        let midCancelled = await Task {
            await client.syncEnabledFeeders(using: SyntheticFatfishData.status)
        }.value
        #expect(midCancelled == 7)
        #expect(await backend.rpcCalls.count == 2)
        #expect(await backend.runs.isEmpty)

        // A pre-cancelled task issues zero RPC calls and zero subprocess runs.
        let preBackend = WarmSyncBackend()
        let preClient = FatfishClient(backend: preBackend)
        let preCancelled = await Task {
            // Cancel before entering sync, even if this task starts immediately on another worker.
            withUnsafeCurrentTask { $0?.cancel() }
            return await preClient.syncEnabledFeeders(using: SyntheticFatfishData.status)
        }.value
        #expect(preCancelled == 0)
        #expect(await preBackend.rpcCalls.isEmpty)
        #expect(await preBackend.runs.isEmpty)
    }

    @Test func multiSliceRpcSyncCapsAtMaxSyncSlices() async {
        let backend = WarmSyncBackend(defaultReply: { id in
            Data(#"{"id":\#(id),"ok":true,"result":{"stored":1,"complete":false}}"#.utf8)
        })
        let client = FatfishClient(backend: backend)
        let stored = await client.syncEnabledFeeders(using: SyntheticFatfishData.status)
        #expect(stored == FatfishClient.maxSyncSlices)
        #expect(await backend.rpcCalls.count == FatfishClient.maxSyncSlices)
        #expect(await backend.runs.isEmpty)
    }

    @Test func strictConsentGatingExcludesOffPausedAndNonSyncableFeeders() async {
        let allDisabledOrPaused = JournalStatus(
            captureEnabled: true,
            continuity: .healthy,
            sources: [
                SourceStatus(feeder: .git, state: .live),
                SourceStatus(feeder: .window, state: .live),
                SourceStatus(feeder: .note, state: .paused),
                SourceStatus(feeder: .shell, state: .paused),
                SourceStatus(feeder: .transcript, state: .off),
                SourceStatus(feeder: .codex, state: .off),
                SourceStatus(feeder: .cursor, state: .off),
            ]
        )
        let noneBackend = WarmSyncBackend()
        let noneClient = FatfishClient(backend: noneBackend)
        #expect(await noneClient.syncEnabledFeeders(using: allDisabledOrPaused, feeders: Feeder.allCases) == 0)
        #expect(await noneBackend.rpcCalls.isEmpty)
        #expect(await noneBackend.runs.isEmpty)

        // Only consented file feeders (and `.note` when requested and on) ever reach the wire.
        let noteOnly = JournalStatus(
            captureEnabled: true,
            continuity: .healthy,
            sources: [
                SourceStatus(feeder: .note, state: .live),
                SourceStatus(feeder: .shell, state: .paused),
                SourceStatus(feeder: .transcript, state: .off),
            ]
        )
        let noteBackend = WarmSyncBackend(replies: [
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":2,"complete":true}}"#.utf8) }
        ])
        let noteClient = FatfishClient(backend: noteBackend)
        #expect(await noteClient.syncEnabledFeeders(using: noteOnly, feeders: Feeder.syncableFeeders + [.note]) == 2)
        #expect(await noteBackend.rpcCalls.map(\.feeders) == [["note"]])
        #expect(await noteBackend.runs.isEmpty)
    }

    @Test func fallbackToLegacyFeedCommandsWhenRpcSyncReturnsUsageSkipsNote() async {
        let backend = WarmSyncBackend(
            replies: [
                { id in Data(#"{"id":\#(id),"ok":false,"code":"usage","retryable":false}"#.utf8) }
            ],
            runResponses: [
                "feed-transcripts": Data(
                    """
                    {"v":1,"line":1,"status":"ok","id":"t1"}
                    {"v":1,"line":2,"status":"ok","id":"t2"}
                    """.utf8)
            ]
        )
        let client = FatfishClient(backend: backend)
        let stored = await client.syncEnabledFeeders(
            using: SyntheticFatfishData.status,
            feeders: Feeder.syncableFeeders + [.note]
        )
        #expect(stored == 2)
        #expect(await backend.rpcCalls.map(\.feeders) == [["transcript", "note"]])
        #expect(await backend.runs == [["feed-transcripts", "--json"]])
    }

    @Test func midSyncBusyConsentOrLaterUsageReturnsStoredSoFarWithoutFallback() async {
        // Slice 0 stores 5, slice 1 hits retryable .busy -> returns 5, 0 subprocesses.
        let busyBackend = WarmSyncBackend(replies: [
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":5,"complete":false}}"#.utf8) },
            { id in Data(#"{"id":\#(id),"ok":false,"code":"journal_writer_already_open","retryable":true}"#.utf8) },
        ])
        #expect(await FatfishClient(backend: busyBackend).syncEnabledFeeders(using: SyntheticFatfishData.status) == 5)
        #expect(await busyBackend.rpcCalls.count == 2)
        #expect(await busyBackend.runs.isEmpty)

        // Slice 0 stores 3, slice 1 hits consent refusal -> returns 3, 0 subprocesses.
        let pausedBackend = WarmSyncBackend(replies: [
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":3,"complete":false}}"#.utf8) },
            { id in Data(#"{"id":\#(id),"ok":false,"code":"source_paused","retryable":false}"#.utf8) },
        ])
        #expect(await FatfishClient(backend: pausedBackend).syncEnabledFeeders(using: SyntheticFatfishData.status) == 3)
        #expect(await pausedBackend.rpcCalls.count == 2)
        #expect(await pausedBackend.runs.isEmpty)

        // Slice 0 stores 2, slice 1 hits .usage -> returns 2 without falling back to legacy CLI.
        let laterUsageBackend = WarmSyncBackend(replies: [
            { id in Data(#"{"id":\#(id),"ok":true,"result":{"stored":2,"complete":false}}"#.utf8) },
            { id in Data(#"{"id":\#(id),"ok":false,"code":"usage","retryable":false}"#.utf8) },
        ])
        #expect(await FatfishClient(backend: laterUsageBackend).syncEnabledFeeders(using: SyntheticFatfishData.status) == 2)
        #expect(await laterUsageBackend.rpcCalls.count == 2)
        #expect(await laterUsageBackend.runs.isEmpty)
    }
}
