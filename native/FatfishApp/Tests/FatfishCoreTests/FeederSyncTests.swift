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
}
