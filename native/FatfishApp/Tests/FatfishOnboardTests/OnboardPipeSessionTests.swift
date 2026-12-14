import Darwin
import FatfishAppKit
import FatfishCore
import Foundation
import Testing

@testable import FatfishOnboard

/// A made-up `fatfish` in a temporary directory, cleaned up when the test finishes. It keeps what
/// it was run with and what it read beside itself.
private struct FakeFatfish {
    let folder: URL
    let executable: URL

    init(_ script: String) throws {
        folder = FileManager.default.temporaryDirectory.appending(path: "fatfish-onboard-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        executable = folder.appending(path: "fatfish")
        try Data("#!/bin/sh\necho \"$$\" > \"$0.pid\"\necho \"$@\" > \"$0.args\"\npwd > \"$0.cwd\"\nenv > \"$0.env\"\n\(script)\n".utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
    }

    func read(_ suffix: String) -> String {
        (try? String(contentsOf: URL(fileURLWithPath: executable.path + suffix), encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    }

    var lines: [String] { read(".stdin").split(separator: "\n").map(String.init) }

    func cleanup() { try? FileManager.default.removeItem(at: folder) }
}

/// `onboard record` as the app sees it: it reads lines until stdin ends, then prints what it counted.
private let recorder = #"""
    cat > "$0.stdin"
    echo '{"v":1,"ok":true,"slug":"s","stats":{"lines_read":'"$(wc -l < "$0.stdin" | tr -d ' ')"',"malformed_lines":0,"frames_accepted":1,"frames_dropped_visual":0,"events_accepted":1,"words_accepted":0,"audio_chunks_accepted":0,"keystroke_rejects":0,"secret_drops":0,"taint_events":1,"paused_drops":0,"stopped":true}}'
    """#

private func waitForExit(pid: pid_t, timeout: Duration = .seconds(2)) async -> Bool {
    let deadline = ContinuousClock.now + timeout
    while ContinuousClock.now < deadline {
        if Darwin.kill(pid, 0) != 0 { return true }
        try? await Task.sleep(for: .milliseconds(15))
    }
    return false
}

/// Take both timestamps on the pipe's own executor. Other tests can delay the caller
/// collecting the result long after the non-blocking writer has stopped.
private func sendLargeFrame(to session: isolated OnboardPipeSession) async -> (
    result: OnboardSendResult, started: ContinuousClock.Instant, finished: ContinuousClock.Instant
) {
    let started = ContinuousClock.now
    let result = await session.send(.frame(.init(tsMs: 1, png: Data(count: 512 * 1024))))
    return (result, started, .now)
}

@Suite(.serialized) struct OnboardPipeSessionTests {
    @Test func everyMessageIsOneLineOnTheRecordersStdin() async throws {
        let fake = try FakeFatfish(recorder)
        defer { fake.cleanup() }
        let session = try OnboardPipeSession(transport: FatfishTransport(executable: fake.executable), slug: "payment-step-5d02c1")
        var frame = OnboardWireMessage.Frame(tsMs: 1_000, png: Data([0x89, 0x50, 0x4E, 0x47]))
        frame.app = "Design"
        #expect(await session.send(.frame(frame)) == .sent)
        #expect(await session.send(.event(.init(tsMs: 1_100, kind: "click"))) == .sent)
        #expect(await session.send(.taint(tsMs: 1_200, windowMs: 2_500, reason: .secureField)) == .sent)
        let stats = try await session.finish()

        #expect(fake.read(".args") == "onboard record --slug payment-step-5d02c1 --json")
        #expect(fake.lines == [
            #"{"app":"Design","png_b64":"iVBORw==","trigger":"visual","ts_ms":1000,"type":"frame"}"#,
            #"{"kind":"click","ts_ms":1100,"type":"event"}"#,
            #"{"reason":"secure_field","ts_ms":1200,"type":"taint","window_ms":2500}"#,
            #"{"type":"stop"}"#,
        ])
        #expect(stats.linesRead == 4 && stats.stopped && stats.taintEvents == 1)
        // The pipe is closed: nothing more is taken, and there is nothing more to finish.
        #expect(await session.send(.resume) == .broken)
        await #expect(throws: FatfishError.unreadable) { try await session.finish() }
    }

    /// The recorder is run as FatfishTransport runs everything: from `/`, with a bare environment.
    @Test func theRecorderGetsABareEnvironmentAndTheRootDirectory() async throws {
        setenv("FATFISH_ONBOARD_TEST_SECRET", "made-up", 1)
        setenv("DYLD_INSERT_LIBRARIES", "/nonexistent.dylib", 1)
        defer {
            unsetenv("FATFISH_ONBOARD_TEST_SECRET")
            unsetenv("DYLD_INSERT_LIBRARIES")
        }
        let fake = try FakeFatfish(recorder)
        defer { fake.cleanup() }
        let session = try OnboardPipeSession(transport: FatfishTransport(executable: fake.executable), slug: "s")
        _ = try await session.finish()
        #expect(fake.read(".cwd") == "/")
        let names = Set(fake.read(".env").split(separator: "\n").compactMap { $0.split(separator: "=").first.map(String.init) })
        #expect(names.isSubset(of: ["HOME", "PATH", "TZ", "LANG", "FATFISH_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "PWD", "SHLVL", "_", "OLDPWD"]))
        #expect(fake.read(".env").contains("PATH=/usr/bin:/bin"))
    }

    /// No keystroke reaches the pipe, and dropping one never kills a healthy session.
    @Test func aKeystrokeIsDroppedWithoutBreakingTheSession() async throws {
        let fake = try FakeFatfish(recorder)
        defer { fake.cleanup() }
        let session = try OnboardPipeSession(transport: FatfishTransport(executable: fake.executable), slug: "s")
        for kind in ["keydown", "keyup", "text_input", "key_event"] {
            #expect(await session.send(.event(.init(tsMs: 1, kind: kind))) == .dropped)
        }
        // Session is still healthy after dropped messages.
        #expect(await session.send(.event(.init(tsMs: 2, kind: "click"))) == .sent)
        _ = try await session.finish()
        #expect(fake.lines == [#"{"kind":"click","ts_ms":2,"type":"event"}"#, #"{"type":"stop"}"#])
    }

    /// What `onboard record` answers when no person started a capture session in a terminal.
    @Test func aRecorderThatRefusesSaysWhy() async throws {
        let fake = try FakeFatfish(#"echo '{"v":1,"ok":false,"code":"session_not_active","error":"No active bounded capture session."}'; exit 1"#)
        defer { fake.cleanup() }
        let session = try OnboardPipeSession(transport: FatfishTransport(executable: fake.executable), slug: "s")
        await #expect(throws: FatfishError.refused(code: "session_not_active")) { try await session.finish() }
    }

    @Test func aRecorderThatLeftTakesNothing() async throws {
        let fake = try FakeFatfish("exit 1")
        defer { fake.cleanup() }
        let session = try OnboardPipeSession(transport: FatfishTransport(executable: fake.executable), slug: "s")
        let pid = try #require(await pid(of: fake))
        #expect(await waitForExit(pid: pid))
        #expect(await session.send(.frame(.init(tsMs: 1, png: Data(count: 256 * 1024)))) == .broken)
        await #expect(throws: FatfishError.unreadable) { try await session.finish() }
    }

    /// A recorder that stops reading fails fast on send AND fails fast on finish without stalling 10s.
    @Test func aStalledRecorderDoesNotHoldTheSenderOrFinish() async throws {
        let fake = try FakeFatfish("exec sleep 30")
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let session = try OnboardPipeSession(transport: transport, slug: "s", sendTimeout: .milliseconds(250))
        // More than a pipe holds: the write cannot finish until the recorder reads.
        let write = await sendLargeFrame(to: session)
        #expect(write.result == .broken)
        #expect(write.finished - write.started < .seconds(2))
        // Subsequent send returns broken immediately, and finish() does NOT stall 10s writing `stop`.
        #expect(await session.send(.pause) == .broken)
        let finishBegan = ContinuousClock.now
        await #expect(throws: FatfishError.unreadable) { try await session.finish() }
        #expect(ContinuousClock.now - finishBegan < .seconds(2))
    }

    /// Cancelling the caller Task interrupts a blocked write promptly via CancelFlag.
    @Test func cancellingTheTaskInterruptsAStalledSend() async throws {
        // Read a single byte to prove the write is in flight, then stop draining stdin.
        let fake = try FakeFatfish(#"""
            dd bs=1 count=1 of="$0.first" 2>/dev/null || exit 1
            exec sleep 30
            """#)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let timeout = Duration.seconds(10)
        let session = try OnboardPipeSession(transport: transport, slug: "s", sendTimeout: timeout)
        let task = Task { await sendLargeFrame(to: session) }
        defer { task.cancel() }
        let deadline = ContinuousClock.now + timeout
        while fake.read(".first").isEmpty && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        try #require(fake.read(".first") == "{")
        let cancelled = ContinuousClock.now
        task.cancel()
        let write = await task.value
        #expect(write.result == .broken)
        #expect(write.finished >= cancelled)
        #expect(write.finished - cancelled < .seconds(2))
        #expect(write.finished - write.started < timeout)
        #expect(await session.send(.pause) == .broken)
    }

    /// Quitting the app ends the recorder: it is in the transport's registry.
    @Test func shutdownEndsTheRecorder() async throws {
        let fake = try FakeFatfish("exec sleep 30")
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let session = try OnboardPipeSession(transport: transport, slug: "s")
        let pid = try #require(await pid(of: fake))
        #expect(Darwin.kill(pid, 0) == 0)
        transport.shutdown()
        #expect(await waitForExit(pid: pid))
        _ = session
    }

    @Test(arguments: ["", "-rf", "Main", "a b", "../x", "a\0b"])
    func aBadSlugRunsNothing(slug: String) throws {
        let fake = try FakeFatfish(recorder)
        defer { fake.cleanup() }
        #expect(throws: FatfishError.usage) { try OnboardPipeSession(transport: FatfishTransport(executable: fake.executable), slug: slug) }
        #expect(fake.read(".args").isEmpty)
    }

    @Test func aMissingFatfishIsNotInstalled() {
        let transport = FatfishTransport(executable: URL(fileURLWithPath: "/nonexistent/fatfish"))
        #expect(throws: FatfishError.notInstalled) { try OnboardPipeSession(transport: transport, slug: "s") }
    }

    private func pid(of fake: FakeFatfish) async -> pid_t? {
        for _ in 0..<100 {
            if let pid = pid_t(fake.read(".pid")) { return pid }
            try? await Task.sleep(for: .milliseconds(15))
        }
        return nil
    }
}

extension OnboardPipeSessionTests {
    @Test func desktopHandshakeRequiresAnExactApprovalBeforeWriting() async throws {
        let draft = try #require(OnboardLink(slug: "demo", sessionID: SyntheticOnboardData.sessionID))
        let fake = try FakeFatfish("""
            echo '{"v":1,"ok":true,"session_uuid":"\(draft.sessionID)","remaining_secs":1800}'
            \(recorder)
            """)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        let (pipe, seconds, terminal) = try await OnboardPipeSession.open(transport: transport, draft: draft)
        #expect(seconds == 1800 && terminal == nil)
        #expect(fake.read(".args") == "onboard record --slug demo --session-id \(draft.sessionID) --desktop --json")
        #expect(fake.lines.isEmpty)
        _ = try await pipe.finish()
        #expect(fake.lines == [#"{"type":"stop"}"#])
    }

    @Test func rejectedOrMismatchedDesktopGrantReceivesNoMedia() async throws {
        let draft = try #require(OnboardLink(slug: "demo", sessionID: SyntheticOnboardData.sessionID))
        for reply in [
            #"{"v":1,"ok":false,"code":"confirmation_declined","error":"Cancelled"}"#,
            #"{"v":1,"ok":true,"session_uuid":"different","remaining_secs":1800}"#,
            #"{"v":1,"ok":true,"session_uuid":"\#(draft.sessionID)","remaining_secs":0}"#,
        ] {
            let fake = try FakeFatfish("echo '\(reply)'\ncat > \"$0.stdin\"")
            defer { fake.cleanup() }
            let transport = FatfishTransport(executable: fake.executable)
            await #expect(throws: FatfishError.self) { try await OnboardPipeSession.open(transport: transport, draft: draft) }
            #expect(fake.lines.isEmpty)
        }
    }
}
