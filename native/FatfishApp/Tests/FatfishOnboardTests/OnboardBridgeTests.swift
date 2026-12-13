import FatfishAppKit
import FatfishCore
import Foundation
import Testing

/// Exercise the Mac client's wire format against the exact CLI built by scripts/check.sh.
/// A disposable home and a written interview keep the test independent of sensors and user data.
@Suite struct OnboardBridgeTests {
    @Test(.enabled(if: ProcessInfo.processInfo.environment["FATFISH_TEST_BIN"] != nil))
    func aRealInterviewSurvivesReopeningAndRevokesAnOldProposal() async throws {
        let binary = try #require(ProcessInfo.processInfo.environment["FATFISH_TEST_BIN"])
        let files = FileManager.default
        let root = files.temporaryDirectory.appending(path: "walkthrough-\(UUID().uuidString)")
        try files.createDirectory(at: root, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? files.removeItem(at: root) }
        try files.createSymbolicLink(at: root.appending(path: "cli"), withDestinationURL: URL(fileURLWithPath: binary))
        let executable = root.appending(path: "fatfish")
        let wrapper = #"""
            #!/bin/sh
            set -eu
            cd "${0%/*}"
            export HOME="$PWD"
            unset FATFISH_HOME XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME
            exec ./cli --home "$PWD/state" "$@"
            """#
        try Data(wrapper.utf8).write(to: executable)
        try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: executable.path)
        let transport = FatfishTransport(executable: executable, viewsDirectory: root.appending(path: "views"))
        defer { transport.shutdown() }
        _ = try await FatfishClient(backend: transport).initialize()

        let mac = OnboardClient(backend: transport)
        let start = try await mac.start(mode: .interview)
        let link = try #require(OnboardLink(slug: start.slug, sessionID: start.sessionUuid))
        let session = mac.bound(to: link)
        let attached = try await session.attach()
        #expect(attached.sessionUuid == start.sessionUuid)
        let flags = ["--slug", link.slug, "--session-id", link.sessionID, "--json"]
        let ask = ["onboard", "say", "--role", "agent", "--section", "done_when", "--stdin"] + flags
        _ = try await transport.run(ask, stdin: Data("What should be visible?".utf8))
        let waiting = try await session.poll(slug: link.slug)
        let prompt = try #require(OnboardPrompt.unanswered(in: waiting.turns).first)
        #expect(prompt.section == .doneWhen)
        let answer = OnboardAnswer(section: prompt.section, replyTo: prompt.turnSeq)
        try await session.saveAnswer(answer, text: "All invoices")
        try await session.endInterview()
        let review = try await mac.bound(to: link).review()
        #expect(review.turns.last?.answer == answer)
        #expect(OnboardPrompt.unanswered(in: review.turns).isEmpty)
        #expect(review.steps.isEmpty)

        struct Preview: Decodable { let briefSha256: String }
        var brief = TaskBrief(title: "Invoices")
        brief.add("Review café invoices", to: .goal, state: .confirmed)
        brief.add("All invoices", to: .doneWhen, state: .confirmed)
        let body = brief.markdown + "\n"
        _ = try await session.brief(body, slug: link.slug)
        let preview = try await transport.run(["onboard", "finish"] + flags, stdin: nil)
        let digest = try RPCCodec.result(Preview.self, stdout: preview).briefSha256
        #expect(digest == OnboardClient.briefDigest(body))
        let proposed = try await session.poll(slug: link.slug, after: waiting.cursor)
        #expect(proposed.proposal == brief.markdown)
        await #expect(throws: FatfishError.refused(code: "tty_required")) {
            try await session.confirm(slug: link.slug, reviewing: body)
        }

        try await session.saveAnswer(answer, text: "Only unpaid invoices")
        let edited = try await session.poll(slug: link.slug, after: proposed.cursor)
        #expect(edited.status == "stopped")
        #expect(edited.proposal == nil)
        #expect(edited.turns.map(\.text) == ["Only unpaid invoices"])
        try await session.saveAnswer(answer, text: nil)
        let delta = try await session.poll(slug: link.slug, after: edited.cursor)
        #expect(delta.turns.map(\.role) == ["withdrawn"])
        #expect(delta.turns.first?.answer?.id == answer.id)
        let reopened = try await mac.bound(to: link).review()
        #expect(reopened.turns == waiting.turns)
        #expect(reopened.proposal == nil)
    }
}
