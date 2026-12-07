import Foundation
import Testing

@testable import FatfishCore

/// Counts the runs a client asks a backend for.
private actor Runs: FatfishBackend {
    private let backend: SyntheticOnboardBackend
    private(set) var arguments: [[String]] = []
    private(set) var stdin: [Data?] = []

    init(_ backend: SyntheticOnboardBackend) { self.backend = backend }

    func rpc(_ line: Data, id: Int) async -> Data? { await backend.rpc(line, id: id) }

    func run(_ arguments: [String], stdin: Data?) async -> Data {
        self.arguments.append(arguments)
        self.stdin.append(stdin)
        return await backend.run(arguments, stdin: stdin)
    }
}

private func refusal<T>(_ work: () async throws(FatfishError) -> T) async -> FatfishError? {
    do {
        _ = try await work()
        return nil
    } catch {
        return error
    }
}

@Suite struct SyntheticOnboardTests {
    /// The whole of `/onboard`, start to a committed brief, with nothing real behind it.
    @Test func aWalkthroughBecomesACommittedBrief() async throws {
        let backend = SyntheticOnboardBackend()
        let client = OnboardClient(backend: backend)
        #expect(try await client.sessionStatus().active)

        let session = try await client.start()
        #expect(session.status == "waiting_for_person")
        #expect(session.initialGuess.repo == "checkout-web")
        let slug = session.slug
        #expect(OnboardClient.isValidSlug(slug))

        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { #expect(await recorder.send(message) == .sent) }
        var poll = try await client.poll(slug: slug)
        #expect(poll.status == "active")
        #expect(poll.frames.map(\.tsMs) == SyntheticOnboardData.frames.map(\.tsMs))
        #expect(poll.events.allSatisfy { $0.kind == "click" } && poll.events.count == 4)
        #expect(poll.transcriptWords.map(\.word).joined(separator: " ") == "Apple Pay goes above the card form")

        #expect(try await client.say("Keep the shipping step as it is.", slug: slug).role == "human")
        let cursor = poll.cursor
        poll = try await client.poll(slug: slug, after: cursor)
        #expect(poll.frames.isEmpty && poll.turns.map(\.text) == ["Keep the shipping step as it is."])
        #expect(poll.cursor == cursor + 1)

        #expect(await recorder.send(.pin(tsMs: SyntheticOnboardData.frames[0].tsMs + 3, frameSeq: nil)) == .sent)
        #expect(try await client.poll(slug: slug).frames.map(\.userPinned) == [true, false, false, false])

        let stats = try await recorder.finish()
        #expect(stats.stopped && stats.framesAccepted == 4 && stats.eventsAccepted == 4 && stats.wordsAccepted == 7)
        #expect(stats.keystrokeRejects == 0 && stats.malformedLines == 0)
        // The pipe is closed: nothing more is taken.
        #expect(await recorder.send(.resume) == .broken)

        #expect(try await client.brief(SyntheticOnboardData.brief.markdown, slug: slug).bytes > 0)
        let receipt = try await client.confirm(slug: slug).receipt
        #expect(receipt.slug == slug && receipt.framesCommitted == 4 && receipt.hotShredded)
        let shown = try await client.show(slug: slug).session
        #expect(shown.status == "committed")
        #expect(shown.briefMarkdown == SyntheticOnboardData.brief.markdown)
        #expect(shown.briefMarkdown?.contains("## Goal\nMove Apple Pay above the card form on the payment step.") == true)
        // A guess never reaches the committed brief.
        #expect(shown.briefMarkdown?.contains("CVC hint") == false)
        #expect(await refusal { () async throws(FatfishError) in try await client.poll(slug: slug) } == .notFound)
    }

    @Test func theRecorderRefusesWhatTheRealOneRefuses() async throws {
        let backend = SyntheticOnboardBackend()
        let client = OnboardClient(backend: backend)
        let slug = try await client.start(mode: .interview).slug
        let recorder = backend.recorder()
        let png = SyntheticOnboardData.pixel

        // A key press dressed as an event never gets as far as the pipe (dropped, not broken).
        #expect(await recorder.send(.event(.init(tsMs: 900, kind: "keydown"))) == .dropped)
        // A hand-written one that does is refused and counted, as record.rs does.
        #expect(await backend.record(Data(#"{"type":"event","ts_ms":900,"kind":"keydown","detail":{"char":"p"}}"#.utf8)))
        #expect(await backend.record(Data("not json\n".utf8)))
        #expect(await backend.record(Data(#"{"type":"frame","ts_ms":950,"png_b64":"bm90IGEgcG5n"}"#.utf8)))

        #expect(await recorder.send(.frame(.init(tsMs: 1_000, png: png))) == .sent)
        #expect(await recorder.send(.event(.init(tsMs: 1_100, kind: "click"))) == .sent)
        var secret = OnboardWireMessage.Frame(tsMs: 1_200, png: png)
        secret.windowTitle = "export API_TOKEN=made-up"
        #expect(await recorder.send(.frame(secret)) == .sent)
        #expect(await recorder.send(.transcriptWord(startMs: 1_300, endMs: 1_400, word: "API_TOKEN=made-up", confidence: 0.9, pass: 2)) == .sent)

        #expect(await recorder.send(.pause) == .sent)
        #expect(try await client.poll(slug: slug).status == "paused")
        #expect(await recorder.send(.frame(.init(tsMs: 2_000, png: png))) == .sent)
        #expect(await recorder.send(.event(.init(tsMs: 2_100, kind: "click"))) == .sent)
        #expect(await recorder.send(.transcriptWord(startMs: 2_200, endMs: 2_300, word: "quiet", confidence: 0.9, pass: 1)) == .sent)
        #expect(await recorder.send(.audioChunk(startMs: 2_200, endMs: 2_300, sampleRate: 16_000, pcm: Data(count: 8))) == .sent)
        #expect(await recorder.send(.resume) == .sent)

        #expect(await recorder.send(.frame(.init(tsMs: 5_000, png: png))) == .sent)
        #expect(await recorder.send(.event(.init(tsMs: 5_050, kind: "focus"))) == .sent)
        // A password field took the focus: everything from the 2.5 s before it goes.
        #expect(await recorder.send(.taint(tsMs: 5_100, windowMs: OnboardWireMessage.taintWindowMs, reason: .secureField)) == .sent)
        #expect(await recorder.send(.frame(.init(tsMs: 9_000, png: png))) == .sent)

        let poll = try await client.poll(slug: slug)
        #expect(poll.frames.map(\.tsMs) == [1_000, 9_000])
        #expect(poll.events.map(\.tsMs) == [1_100])
        #expect(poll.transcriptWords.isEmpty)

        let stats = try await recorder.finish()
        #expect(stats.keystrokeRejects == 1)
        #expect(stats.malformedLines == 2)
        #expect(stats.secretDrops == 2)
        #expect(stats.pausedDrops == 4)
        #expect(stats.taintEvents == 1)
        #expect(stats.framesAccepted == 2 && stats.eventsAccepted == 1 && stats.audioChunksAccepted == 0)
    }

    /// Removing a frame from the draft is a taint of that frame's own instant.
    @Test func aRemovedFrameIsGoneFromTheRecorder() async throws {
        let backend = SyntheticOnboardBackend()
        let slug = try await OnboardClient(backend: backend).start().slug
        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { _ = await recorder.send(message) }
        let gone = SyntheticOnboardData.frames[1].tsMs
        #expect(await recorder.send(.taint(tsMs: gone, windowMs: 0, reason: .removed)) == .sent)
        let frames = try await OnboardClient(backend: backend).poll(slug: slug).frames
        #expect(frames.map(\.tsMs) == SyntheticOnboardData.frames.map(\.tsMs).filter { $0 != gone })
    }

    @Test func discardLeavesNothingBehindAndTheJournalUntouched() async throws {
        let backend = SyntheticOnboardBackend()
        let client = OnboardClient(backend: backend)
        let recent = ["recent", "--json", "--limit", "50"]
        let before = await backend.run(recent, stdin: nil)
        let slug = try await client.start().slug
        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { _ = await recorder.send(message) }
        _ = try await client.brief(SyntheticOnboardData.brief.markdown, slug: slug)
        #expect(try await client.discard(slug: slug).shred.filesRemoved > 0)

        #expect(await refusal { () async throws(FatfishError) in try await client.show(slug: slug) } == .notFound)
        #expect(await refusal { () async throws(FatfishError) in try await client.confirm(slug: slug) } == .notFound)
        #expect(await recorder.send(.frame(.init(tsMs: 1, png: SyntheticOnboardData.pixel))) == .broken)
        #expect(await backend.run(recent, stdin: nil) == before)
    }

    /// What an app meets today: FAT-31 wants a person at a terminal to start a capture session, to
    /// confirm and to discard.
    @Test func withoutATerminalNothingIsStoredAndNothingIsCommitted() async throws {
        let backend = SyntheticOnboardBackend(atTerminal: false)
        let client = OnboardClient(backend: backend)
        #expect(try await client.sessionStatus().active == false)
        let slug = try await client.start().slug
        let recorder = backend.recorder()
        #expect(await recorder.send(.frame(.init(tsMs: 1, png: SyntheticOnboardData.pixel))) == .broken)
        #expect(await refusal { () async throws(FatfishError) in try await recorder.finish() } == .refused(code: "session_not_active"))
        _ = try await client.brief(SyntheticOnboardData.brief.markdown, slug: slug)
        #expect(await refusal { () async throws(FatfishError) in try await client.confirm(slug: slug) } == .refused(code: "tty_required"))
        #expect(await refusal { () async throws(FatfishError) in try await client.discard(slug: slug) } == .refused(code: "tty_required"))
        #expect(await refusal { () async throws(FatfishError) in try await client.show(slug: slug) } == .notFound)
    }

    @Test func aSecretOrIncompleteBriefIsRefused() async throws {
        let client = OnboardClient(backend: SyntheticOnboardBackend())
        let slug = try await client.start().slug
        #expect(await refusal { () async throws(FatfishError) in try await client.say("API_TOKEN=made-up", slug: slug) } == .refused(code: "secret_detected"))
        #expect(await refusal { () async throws(FatfishError) in try await client.brief("## Goal\nAPI_TOKEN=made-up", slug: slug) } == .refused(code: "secret_detected"))
        #expect(await refusal { () async throws(FatfishError) in try await client.brief("## Goal\nMissing five sections.", slug: slug) } == .refused(code: "invalid_brief"))
        #expect(await refusal { () async throws(FatfishError) in try await client.confirm(slug: slug) } == .refused(code: "rejected"))
    }

    /// Every command is one `fatfish … --json` run. Both `say` and `brief` travel on stdin, never argv.
    @Test func theClientRunsTheCommandsOnboardRsTakes() async throws {
        let runs = Runs(SyntheticOnboardBackend())
        let client = OnboardClient(backend: runs)
        let slug = try await client.start(mode: .interview).slug
        _ = try await client.sessionStatus()
        _ = try await client.poll(slug: slug, after: 7)
        _ = try await client.say("--not an option", slug: slug)
        _ = try await client.stop(slug: slug)
        let validBrief = SyntheticOnboardData.brief.markdown
        _ = try await client.brief(validBrief, slug: slug)
        _ = try await client.confirm(slug: slug)
        _ = try await client.show(slug: slug)
        _ = await refusal { () async throws(FatfishError) in try await client.discard(slug: slug) }
        #expect(await runs.arguments == [
            ["onboard", "start", "--mode", "interview", "--json"],
            ["session", "status", "--json"],
            ["onboard", "poll", "--slug", slug, "--after-seq", "7", "--json"],
            ["onboard", "say", "--slug", slug, "--role", "human", "--stdin", "--json"],
            ["onboard", "stop", "--slug", slug, "--json"],
            ["onboard", "brief", "--slug", slug, "--stdin", "--json"],
            ["onboard", "confirm", "--slug", slug, "--json"],
            ["onboard", "show", "--slug", slug, "--json"],
            ["onboard", "discard", "--slug", slug, "--json"],
        ])
        #expect(await runs.stdin.compactMap { $0 } == [Data("--not an option".utf8), Data(validBrief.utf8)])
    }

    @Test(arguments: ["", "-rf", "_x", "Main", "a b", "a/b", "a\0b", "../x", String(repeating: "a", count: 65)])
    func aSlugThatIsNotOneNeverReachesFatfish(slug: String) async {
        let runs = Runs(SyntheticOnboardBackend())
        let client = OnboardClient(backend: runs)
        #expect(!OnboardClient.isValidSlug(slug))
        #expect(await refusal { () async throws(FatfishError) in try await client.confirm(slug: slug) } == .usage)
        #expect(await refusal { () async throws(FatfishError) in try await client.poll(slug: slug) } == .usage)
        #expect(await runs.arguments.isEmpty)
    }

    @Test func emptyTextIsNotSaid() async throws {
        let runs = Runs(SyntheticOnboardBackend())
        let client = OnboardClient(backend: runs)
        #expect(await refusal { () async throws(FatfishError) in try await client.say("\0", slug: "s") } == .usage)
        #expect(await runs.arguments.isEmpty)
    }

    /// What is not `/onboard` still reaches the made-up journal.
    @Test func theTimelineIsStillThere() async throws {
        let client = FatfishClient(backend: SyntheticOnboardBackend())
        #expect(try await client.status() == SyntheticFatfishData.status)
        #expect(try await client.moments().count == SyntheticFatfishData.moments.count)
    }
}
