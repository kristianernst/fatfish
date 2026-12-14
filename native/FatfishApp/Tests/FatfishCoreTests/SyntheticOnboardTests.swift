import CoreGraphics
import Foundation
import Testing

@testable import FatfishCore

/// Counts the runs a client asks a backend for.
private actor Runs: FatfishBackend {
    private let backend: SyntheticOnboardBackend
    private let supportsDesktop: Bool
    private(set) var arguments: [[String]] = []
    private(set) var stdin: [Data?] = []

    init(_ backend: SyntheticOnboardBackend, supportsDesktop: Bool = true) {
        self.backend = backend
        self.supportsDesktop = supportsDesktop
    }

    func rpc(_ line: Data, id: Int) async -> Data { await backend.rpc(line, id: id) }

    func run(_ arguments: [String], stdin: Data?) async -> Data {
        self.arguments.append(arguments)
        self.stdin.append(stdin)
        if !supportsDesktop && arguments.contains("--desktop") {
            return Data(#"{"v":1,"ok":false,"code":"usage","error":"unknown flag"}"#.utf8)
        }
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
    @Test func anOlderEngineRequiresManualReviewWithoutRetryingTheWrite() async throws {
        let runs = Runs(SyntheticOnboardBackend(), supportsDesktop: false)
        let link = try #require(OnboardLink(slug: "demo", sessionID: SyntheticOnboardData.sessionID))
        let client = OnboardClient(backend: runs, draft: link)
        let text = SyntheticOnboardData.brief.markdown
        #expect(await refusal { () async throws(FatfishError) in
            try await client.confirm(slug: link.slug, reviewing: text, desktop: true)
        } == .refused(code: "tty_required"))
        #expect(await refusal { () async throws(FatfishError) in
            try await client.discard(slug: link.slug, desktop: true)
        } == .refused(code: "tty_required"))
        let commands = await runs.arguments
        #expect(commands.count == 2 && commands.allSatisfy { $0.contains("--desktop") && $0.contains(link.sessionID) })
        #expect(commands.first?.contains(OnboardClient.briefDigest(text)) == true)
    }

    @Test func desktopReviewAndSavedTasksAreBoundToTheSameSession() async throws {
        let runs = Runs(SyntheticOnboardBackend())
        let unbound = OnboardClient(backend: runs)
        let session = try await unbound.start()
        let link = try #require(OnboardLink(slug: session.slug, sessionID: session.sessionUuid))
        let client = unbound.bound(to: link)
        let text = SyntheticOnboardData.brief.markdown
        #expect(try await client.savedTasks().isEmpty)
        try await client.endInterview()
        _ = try await client.brief(text, slug: link.slug)
        #expect(await refusal { () async throws(FatfishError) in
            try await unbound.confirm(slug: link.slug, reviewing: text, desktop: true)
        } == .usage)
        #expect(await refusal { () async throws(FatfishError) in
            try await client.confirm(slug: link.slug, desktop: true)
        } == .usage)
        _ = try await client.confirm(slug: link.slug, reviewing: text, desktop: true)
        let args = await runs.arguments
        #expect(args.last == ["onboard", "confirm", "--slug", link.slug, "--desktop", "--expect-sha256",
                              OnboardClient.briefDigest(text), "--session-id", link.sessionID, "--json"])
        #expect(try await client.poll(slug: link.slug).status == "committed")
        #expect(try await client.savedTasks().map(\.link) == [link])
        let saved = try await client.savedTask()
        #expect(saved.link == link && saved.brief == text && saved.frames.isEmpty)
        #expect(await refusal { () async throws(FatfishError) in try await client.review() } == .unreadable)
        let other = try #require(OnboardLink(slug: link.slug, sessionID: UUID().uuidString))
        #expect(await refusal { () async throws(FatfishError) in
            try await client.bound(to: other).savedTask()
        } == .notFound)
    }

    @Test func savedTaskDisplayHidesOnlyEmptyTemplateSections() throws {
        let text = """
        ## Goal
        Export the list

        ## Why
        - None specified.

        ## Decisions
        - None specified.
        - Only visible rows

        ## Open questions
        - None.

        ## Special
        - None.

        ## Anchors
        - None.
        """
        let sections = SavedTask.sections(in: text)
        #expect(sections.compactMap(\.heading) == ["Goal", "Decisions", "Special"])
        #expect(sections.map(\.text) == ["Export the list", "- None specified.\n- Only visible rows", "- None."])
        #expect(SavedTask.sections(in: "plain text").isEmpty)
        #expect(SavedTask.sections(in: String(repeating: "## Many\nText\n", count: 40)).isEmpty)
    }

    @Test func savedTaskRefusesDraftLinksDuplicateFrameIDsAndOtherSessions() throws {
        let id = SyntheticOnboardData.sessionID
        let link = "fatfish://onboard/example/\(id)"
        var object: [String: Any] = ["status": "committed", "slug": "example", "session_uuid": id,
            "app_link": link, "brief": "Only this approved text", "frame_refs": []]
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        func read() throws -> SavedTask {
            try decoder.decode(SavedTask.self, from: JSONSerialization.data(withJSONObject: object))
        }
        #expect(try read().link.string == link)
        object["status"] = "stopped"
        #expect(throws: FatfishError.unreadable) { try read() }
        object["status"] = "committed"
        object["app_link"] = link + "?other"
        #expect(throws: FatfishError.unreadable) { try read() }
        object["app_link"] = link
        let frame: [String: Any] = ["seq": 1, "height": 36, "width": 64, "caption": "First"]
        object["frame_refs"] = [frame, frame]
        #expect(throws: FatfishError.unreadable) { try read() }
    }

    /// The whole of `/onboard`, start to a committed brief, with nothing real behind it.
    @Test func aWalkthroughBecomesACommittedBrief() async throws {
        let backend = SyntheticOnboardBackend()
        let client = OnboardClient(backend: backend)
        #expect(try await client.sessionStatus().active)

        let session = try await client.start()
        #expect(session.initialGuess.repo == "checkout-web")
        let slug = session.slug
        #expect(OnboardClient.isValidSlug(slug))

        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { #expect(await recorder.send(message) == .sent) }
        var poll = try await client.poll(slug: slug)
        #expect(await backend.recordedFrames().map(\.tsMs) == SyntheticOnboardData.frames.map(\.tsMs))
        let events = await backend.recordedEvents()
        #expect(events.allSatisfy { $0.kind == "click" } && events.count == 4)
        #expect(await backend.recordedWords().joined(separator: " ") == "Apple Pay goes above the card form")

        #expect(try await client.say("Keep the shipping step as it is.", slug: slug).seq == poll.cursor + 1)
        let cursor = poll.cursor
        poll = try await client.poll(slug: slug, after: cursor)
        #expect(poll.turns.map(\.text) == ["Keep the shipping step as it is."])
        #expect(poll.cursor == cursor + 1)

        #expect(await recorder.send(.pin(tsMs: SyntheticOnboardData.frames[0].tsMs + 3, frameSeq: nil)) == .sent)
        #expect(await backend.recordedFrames().map(\.userPinned) == [true, false, false, false])

        let stats = try await recorder.finish()
        #expect(stats.stopped && stats.framesAccepted == 4 && stats.eventsAccepted == 4 && stats.wordsAccepted == 7)
        #expect(stats.keystrokeRejects == 0)
        // The pipe is closed: nothing more is taken.
        #expect(await recorder.send(.resume) == .broken)

        #expect(try await client.brief(SyntheticOnboardData.brief.markdown, slug: slug).slug == slug)
        let receipt = try await client.confirm(slug: slug).receipt
        #expect(receipt.briefItemId == "onboard-\(slug)")
        let committedBrief = await backend.committedBrief(for: slug)
        #expect(committedBrief == SyntheticOnboardData.brief.markdown)
        #expect(committedBrief?.contains("## Goal\nMove Apple Pay above the card form on the payment step.") == true)
        // A guess never reaches the committed brief.
        #expect(committedBrief?.contains("CVC hint") == false)
        #expect(await refusal { () async throws(FatfishError) in try await client.poll(slug: slug) } == .notFound)
    }

    @Test func theRecorderRefusesWhatTheRealOneRefuses() async throws {
        let backend = SyntheticOnboardBackend()
        let client = OnboardClient(backend: backend)
        _ = try await client.start(mode: .interview)
        let recorder = backend.recorder()
        let png = SyntheticOnboardData.pixel

        // A key press dressed as an event never gets as far as the pipe (dropped, not broken).
        #expect(await recorder.send(.event(.init(tsMs: 900, kind: "keydown"))) == .dropped)
        // Even if delivered straight to the backend, a keystroke event is refused and counted, and non-PNG data is dropped.
        #expect(await backend.record(.event(.init(tsMs: 900, kind: "keydown"))))
        #expect(await backend.record(.frame(.init(tsMs: 950, png: Data("not a png".utf8)))))

        #expect(await recorder.send(.frame(.init(tsMs: 1_000, png: png))) == .sent)
        #expect(await recorder.send(.event(.init(tsMs: 1_100, kind: "click"))) == .sent)
        var secret = OnboardWireMessage.Frame(tsMs: 1_200, png: png)
        secret.windowTitle = "export API_TOKEN=made-up"
        #expect(await recorder.send(.frame(secret)) == .sent)
        #expect(await recorder.send(.transcriptWord(startMs: 1_300, endMs: 1_400, word: "API_TOKEN=made-up", confidence: 0.9, pass: 2)) == .sent)

        #expect(await recorder.send(.pause) == .sent)
        #expect(await backend.sessionPaused())
        #expect(await recorder.send(.frame(.init(tsMs: 2_000, png: png))) == .sent)
        #expect(await recorder.send(.event(.init(tsMs: 2_100, kind: "click"))) == .sent)
        #expect(await recorder.send(.transcriptWord(startMs: 2_200, endMs: 2_300, word: "quiet", confidence: 0.9, pass: 1)) == .sent)
        #expect(await recorder.send(.resume) == .sent)

        #expect(await recorder.send(.frame(.init(tsMs: 5_000, png: png))) == .sent)
        #expect(await recorder.send(.event(.init(tsMs: 5_050, kind: "focus"))) == .sent)
        // A password field took the focus: everything from the 2.5 s before it goes.
        #expect(await recorder.send(.taint(tsMs: 5_100, windowMs: OnboardWireMessage.taintWindowMs, reason: .secureField)) == .sent)
        #expect(await recorder.send(.frame(.init(tsMs: 9_000, png: png))) == .sent)

        #expect(await backend.recordedFrames().map(\.tsMs) == [1_000, 9_000])
        #expect(await backend.recordedEvents().map(\.tsMs) == [1_100])
        #expect(await backend.recordedWords().isEmpty)

        let stats = try await recorder.finish()
        #expect(stats.keystrokeRejects == 1)
        #expect(stats.secretDrops == 2)
        #expect(stats.pausedDrops == 3)
        #expect(stats.taintEvents == 1)
        #expect(stats.framesAccepted == 2 && stats.eventsAccepted == 1)
    }

    /// Removing a frame from the draft is a taint of that frame's own instant.
    @Test func aRemovedFrameIsGoneFromTheRecorder() async throws {
        let backend = SyntheticOnboardBackend()
        _ = try await OnboardClient(backend: backend).start()
        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { _ = await recorder.send(message) }
        let gone = SyntheticOnboardData.frames[1].tsMs
        let word = OnboardWireMessage.transcriptWord(startMs: gone - 100, endMs: gone + 100, word: "Here", confidence: 1, pass: 2)
        #expect(await recorder.send(word) == .sent)
        #expect(await recorder.send(.taint(tsMs: gone, windowMs: 0, reason: .removed)) == .sent)
        #expect(await recorder.send(.frame(.init(tsMs: gone, png: SyntheticOnboardData.pixel))) == .sent)
        #expect(await backend.recordedWords().contains("Here"))
        let frames = await backend.recordedFrames()
        #expect(frames.map(\.tsMs) == SyntheticOnboardData.frames.map(\.tsMs).filter { $0 != gone })
    }

    @Test func discardLeavesNothingBehindAndTheJournalUntouched() async throws {
        let backend = SyntheticOnboardBackend()
        let client = OnboardClient(backend: backend)
        let journal = FatfishClient(backend: backend)
        let before = try await journal.moments()
        let slug = try await client.start().slug
        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { _ = await recorder.send(message) }
        _ = try await client.brief(SyntheticOnboardData.brief.markdown, slug: slug)
        #expect(try await client.discard(slug: slug).slug == slug)

        #expect(await backend.committedBrief(for: slug) == nil)
        #expect(await refusal { () async throws(FatfishError) in try await client.confirm(slug: slug) } == .notFound)
        #expect(await recorder.send(.frame(.init(tsMs: 1, png: SyntheticOnboardData.pixel))) == .broken)
        #expect(try await journal.moments() == before)
    }

    /// What an app meets when no person started a capture session in a terminal to confirm or discard.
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
        #expect(await backend.committedBrief(for: slug) == nil)
    }

    @Test func confirmationBindsTheExactReviewedText() async throws {
        #expect(OnboardClient.briefDigest(" abc\n") == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        let backend = SyntheticOnboardBackend(atTerminal: true)
        let client = OnboardClient(backend: backend)
        let slug = try await client.start().slug
        let reviewed = SyntheticOnboardData.brief.markdown
        let replacement = reviewed.replacingOccurrences(of: "Apple Pay", with: "Card")
        _ = try await client.brief(replacement, slug: slug)
        await #expect(throws: FatfishError.refused(code: "brief_changed")) {
            try await client.confirm(slug: slug, reviewing: reviewed)
        }
        #expect(await backend.committedBrief(for: slug) == nil)
        _ = try await client.confirm(slug: slug, reviewing: replacement)
        #expect(await backend.committedBrief(for: slug) == replacement)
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
        let validBrief = SyntheticOnboardData.brief.markdown
        _ = try await client.brief(validBrief, slug: slug)
        _ = try await client.confirm(slug: slug)
        _ = await refusal { () async throws(FatfishError) in try await client.discard(slug: slug) }
        #expect(await runs.arguments == [
            ["onboard", "start", "--mode", "interview", "--json"],
            ["session", "status", "--json"],
            ["onboard", "poll", "--slug", slug, "--after-seq", "7", "--json"],
            ["onboard", "say", "--slug", slug, "--role", "human", "--stdin", "--json"],
            ["onboard", "brief", "--slug", slug, "--stdin", "--json"],
            ["onboard", "confirm", "--slug", slug, "--json"],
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

@Suite struct WalkthroughLinkTests {
    @Test func onlyAnExactLocalDraftReferenceIsAccepted() throws {
        let slug = SyntheticOnboardData.slug
        let id = SyntheticOnboardData.sessionID
        let link = "fatfish://onboard/\(slug)/\(id)"
        #expect(OnboardLink(try #require(URL(string: link)))?.string == link)
        for bad in [link + "?capture=1", link + "#start", link + "/", link + "/record", "fatfish://onboard/\(slug)", "fatfish://onboard/../\(id)",
                    "fatfish://onboard/bad%2Fname/\(id)", "fatfish://onboard/a/invalid", "fatfish://user@onboard/a/\(id)", "https://onboard/a/\(id)"] {
            if let url = URL(string: bad) { #expect(OnboardLink(url) == nil) }
        }
    }

    @Test func interviewUsesTheAgentsDraftAndReviewsOnlyRetainedFrames() async throws {
        let backend = SyntheticOnboardBackend()
        let agent = OnboardClient(backend: backend)
        let session = try await agent.start(mode: .interview)
        let draft = try #require(OnboardLink(slug: session.slug, sessionID: session.sessionUuid))
        let runs = Runs(backend)
        let app = OnboardClient(backend: runs).bound(to: draft)
        _ = await backend.run(["onboard","say","--slug",draft.slug,"--role","agent","--text","Which step?"], stdin: nil)
        #expect(try await app.attach() == session)
        #expect(try await app.poll(slug: draft.slug).turns.first?.text == "Which step?")
        #expect(await backend.recordedFrames().isEmpty)
        _ = try await app.say("Payment", slug: draft.slug)
        #expect(try await agent.poll(slug: draft.slug).turns.last?.text == "Payment")
        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { _ = await recorder.send(message) }
        let removed = SyntheticOnboardData.frames[1].tsMs
        _ = await recorder.send(.taint(tsMs: removed, windowMs: 0, reason: .removed))
        _ = try await recorder.finish()
        let review = try await app.review()
        #expect(review.sequence(at: removed) == nil)
        #expect(review.sequence(at: SyntheticOnboardData.frames[0].tsMs) != nil)
        #expect(review.steps.first?.visible.contains("Apple Pay") == true)
        let arguments = await runs.arguments
        #expect(arguments.allSatisfy { $0.contains("--session-id") && $0.contains(draft.sessionID) })
        #expect(arguments[1].contains("--turns-only"))
        let stale = try #require(OnboardLink(slug: session.slug, sessionID: UUID().uuidString))
        await #expect(throws: FatfishError.notFound) { try await agent.bound(to: stale).attach() }
    }
}

@Suite struct WalkthroughReviewTests {
    @Test func aLiveTimestampCannotPickBetweenSimultaneousFrames() throws {
        let data = Data("""
        {"sessionUuid":"synthetic","slug":"one","status":"stopped","steps":[],"turns":[],
         "frameRefs":[[1000,1],[1100,2],[1000,3]]}
        """.utf8)
        let review = try JSONDecoder().decode(WalkthroughReview.self, from: data)
        #expect(review.timestamp(for: 1) == 1_000)
        #expect(review.timestamp(for: 3) == 1_000)
        #expect(review.sequence(at: 1_000) == nil)
        #expect(review.sequence(at: 1_100) == 2)
    }

    @Test func clickMarkersUseTheCorrectImageAndRespectLetterboxing() {
        let marker = WalkthroughReview.ClickPoint(frameSeq: 5, x: 10, y: 9, width: 100, height: 50)
        #expect(marker.position(in: CGSize(width: 200, height: 200), frame: 5) == CGPoint(x: 21, y: 69))
        #expect(marker.position(in: CGSize(width: 300, height: 100), frame: 5) == CGPoint(x: 71, y: 19))
        #expect(marker.position(in: CGSize(width: 200, height: 200), frame: 6) == nil)
        #expect(marker.position(in: .zero, frame: 5) == nil)
        let outside = WalkthroughReview.ClickPoint(frameSeq: 5, x: 100, y: 9, width: 100, height: 50)
        #expect(outside.position(in: CGSize(width: 200, height: 200), frame: 5) == nil)
    }


    @Test func evidenceAndCorrectionsStayBoundToTheSameStep() async throws {
        let backend = SyntheticOnboardBackend()
        let runs = Runs(backend)
        let agent = OnboardClient(backend: backend)
        let draft = try await agent.start()
        let link = try #require(OnboardLink(slug: draft.slug, sessionID: draft.sessionUuid))
        let app = OnboardClient(backend: runs).bound(to: link)
        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { _ = await recorder.send(message) }
        await #expect(throws: FatfishError.refused(code: "not_waiting")) { try await app.endInterview() }
        _ = try await recorder.finish()
        let review = try await app.review()
        let step = try #require(review.steps.first)
        let seq = try #require(step.afterFrame)
        let result = try #require(OnboardPrompt.opening.first { $0.section == .doneWhen })
        let focused = result.about(step)
        #expect(focused.frameSeq == seq && focused.turnSeq == nil)
        #expect(focused.text == "What should happen after this click?")
        #expect(result.about(review.steps[1]) == result)
        let agentQuestion = OnboardPrompt(id: "turn-9", section: .doneWhen, text: "Which layout?", turnSeq: 9)
        #expect(agentQuestion.about(step) == agentQuestion)
        let timestamp = try #require(review.timestamp(for: seq))
        #expect(step.visibleLabel == "New on screen")
        #expect(step.clickPoint?.frameSeq == step.beforeFrame && step.clickPoint != nil)
        #expect(review.steps.count == 2)
        #expect(try await app.preview(seq, at: timestamp) == SyntheticOnboardData.pixel)
        await #expect(throws: FatfishError.unreadable) { try await app.preview(seq, at: timestamp + 1) }
        let answer = OnboardAnswer(section: .doneWhen, frameSeq: seq)
        try await app.saveAnswer(answer, text: "Old payment wording")
        let original = try await app.poll(slug: draft.slug)
        try await app.saveAnswer(answer, text: "Show wallets above the card form")
        let update = try await app.poll(slug: draft.slug, after: original.cursor)
        #expect(update.turns.count == 1)
        #expect(update.turns[0].answer == answer)
        #expect(update.turns[0].text == "Show wallets above the card form")
        #expect(try await app.review().turns == update.turns)
        try await app.updateFrame(seq, keep: true)
        #expect(try await app.review().pinnedFrames.contains(seq))
        try await app.updateFrame(seq, keep: false)
        let removed = try await app.review()
        #expect(!removed.pinnedFrames.contains(seq) && removed.timestamp(for: seq) == nil)
        #expect(removed.turns.first?.answer?.id == answer.id)
        #expect(removed.turns.first?.answer?.frameSeq == nil)
        await #expect(throws: FatfishError.notFound) { try await app.preview(seq, at: timestamp) }
        await #expect(throws: FatfishError.refused(code: "frame_unavailable")) { try await app.saveAnswer(answer, text: "Stale") }
        try await app.saveAnswer(answer, text: nil)
        #expect(try await app.review().turns.isEmpty)
        let calls = await runs.arguments
        #expect(calls.allSatisfy { $0.contains("--session-id") && $0.contains(link.sessionID) })
        #expect(!calls.joined().contains { $0.contains("payment wording") || $0.contains("wallets above") })
        #expect(calls.contains { $0.contains("--remove") && !$0.contains("--stdin") })
        #expect(calls.filter { $0.contains("preview") }.allSatisfy { !$0.contains("--export") })
    }

    @Test func aDirectReplySettlesOnlyItsOwnQuestionAndWithdrawalReopensIt() async throws {
        let backend = SyntheticOnboardBackend()
        let client = OnboardClient(backend: backend)
        let draft = try await client.start()
        let app = client.bound(to: try #require(OnboardLink(slug: draft.slug, sessionID: draft.sessionUuid)))
        let recorder = backend.recorder()
        for message in SyntheticOnboardData.walkthrough { _ = await recorder.send(message) }
        _ = try await recorder.finish()
        let review = try await app.review()
        let seq = try #require(review.steps.first?.afterFrame)
        for (section, text) in [("why", "Why this change?"), ("done_when", "What should appear here?")] {
            _ = await backend.run(
                ["onboard", "say", "--slug", draft.slug, "--session-id", draft.sessionUuid,
                 "--role", "agent", "--section", section, "--frame", String(seq), "--stdin", "--json"],
                stdin: Data(text.utf8)
            )
        }
        let questions = OnboardPrompt.unanswered(in: try await app.review().turns)
        try #require(questions.count == 2)
        #expect(questions[1].section == .doneWhen && questions[1].frameSeq == seq)
        let reply = OnboardAnswer(section: .doneWhen, frameSeq: seq, replyTo: questions[1].turnSeq)
        try await app.saveAnswer(reply, text: "Wallets first")
        let answered = try await app.poll(slug: draft.slug)
        #expect(answered.turns.last?.answer == reply)
        #expect(OnboardPrompt.unanswered(in: answered.turns) == [questions[0]])
        try await app.saveAnswer(reply, text: nil)
        let delta = try await app.poll(slug: draft.slug, after: answered.cursor)
        #expect(delta.turns.count == 1 && delta.turns.first?.role == "withdrawn")
        #expect(delta.turns.first?.text == "" && delta.turns.first?.answer?.id == reply.id)
        let fresh = try await app.review()
        #expect(fresh.turns.count == 2 && OnboardPrompt.unanswered(in: fresh.turns) == questions)
    }

    @Test func writtenInterviewCanFinishWithAllCaptureOff() async throws {
        let backend = SyntheticOnboardBackend(atTerminal: false)
        let agent = OnboardClient(backend: backend)
        let draft = try await agent.start(mode: .interview)
        let app = agent.bound(to: try #require(OnboardLink(slug: draft.slug, sessionID: draft.sessionUuid)))
        let answer = OnboardAnswer(section: .doNotTouch)
        try await app.saveAnswer(answer, text: "Leave shipping alone")
        #expect(try await app.poll(slug: draft.slug).turns.first?.answer?.briefSection == .doNotTouch)
        try await app.endInterview()
        let review = try await app.review()
        #expect(review.status == "stopped" && review.steps.isEmpty && review.turns.count == 1)
        #expect(await backend.recordedFrames().isEmpty)
        #expect(await backend.recordedWords().isEmpty)
        #expect(await backend.recordedEvents().isEmpty)
        await #expect(throws: FatfishError.refused(code: "not_waiting")) { try await app.attach() }
        await #expect(throws: FatfishError.refused(code: "tty_required")) { try await app.confirm(slug: draft.slug) }
        await #expect(throws: FatfishError.usage) { try await agent.saveAnswer(answer, text: "Unbound") }
        await #expect(throws: FatfishError.usage) { try await app.saveAnswer(answer, text: String(repeating: "a", count: TaskBrief.maxBriefBytes + 1)) }
    }

    private struct Reply: FatfishBackend {
        let response: Data
        func rpc(_ line: Data, id: Int) async -> Data { Data() }
        func run(_ arguments: [String], stdin: Data?) async -> Data { response }
    }

    @Test func openingAFrameFailsClosedOnMismatchedMetadata() async throws {
        let link = try #require(OnboardLink(slug: "demo", sessionID: SyntheticOnboardData.sessionID))
        let valid: [String: Any] = ["v": 1, "ok": true, "session_uuid": link.sessionID, "seq": 7, "ts_ms": 24,
                                    "png": SyntheticOnboardData.pixel.base64EncodedString()]
        let invalid: [(String, Any)] = [("session_uuid", UUID().uuidString), ("seq", 9), ("ts_ms", 72),
                                        ("png", Data("not a PNG".utf8).base64EncodedString())]
        for (key, wrong) in invalid {
            var fields = valid
            fields[key] = wrong
            let client = OnboardClient(backend: Reply(response: try JSONSerialization.data(withJSONObject: fields))).bound(to: link)
            await #expect(throws: FatfishError.unreadable) { try await client.preview(7, at: 24) }
        }
    }
}
