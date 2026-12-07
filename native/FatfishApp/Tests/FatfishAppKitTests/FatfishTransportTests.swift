import Darwin
import FatfishCore
import Foundation
import Testing

@testable import FatfishAppKit

/// A made-up `fatfish`: a shell script in a folder of its own. It appends a line to `spawns`
/// beside it each time it starts.
private func fake(_ script: String) throws -> URL {
    let folder = FileManager.default.temporaryDirectory.appending(path: "fatfish-transport-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    let url = folder.appending(path: "fatfish")
    try Data("#!/bin/sh\necho \"$1\" >> \"$0.spawns\"\n\(script)\n".utf8).write(to: url)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
    return url
}

private func spawns(_ fatfish: URL) -> [String] {
    (try? String(contentsOf: URL(fileURLWithPath: fatfish.path + ".spawns"), encoding: .utf8))?.split(separator: "\n").map(String.init) ?? []
}

/// A fatfish reads all of its stdin before it prints. This one prints it back.
private let run = #"""
    if [ "$1" = capture ]; then input=$(cat); printf '%s' "$input"; else printf '%s\n' "$@"; fi
    """#

/// Answers each `rpc` line with its own pid and the line's length. A line that says `die` ends it
/// with no answer, and one that says `stranger` is answered as request 999.
private let withRPC = #"""
    if [ "$1" = rpc ]; then
      exec awk -v pid=$$ '{
        id = $0; sub(/.*"id":/, "", id); sub(/[,}].*/, "", id)
        if ($0 ~ /die/) exit 9
        if ($0 ~ /stranger/) id = 999
        printf "{\"id\":%s,\"ok\":true,\"result\":{\"pid\":%s,\"bytes\":%d}}\n", id, pid, length($0)
        fflush()
      }'
    fi
    """# + "\n" + run

/// What fatfish on `main` does today: `rpc` is an unknown command, exit 64.
private let withoutRPC = #"""
    if [ "$1" = rpc ]; then
      echo '{"v":1,"ok":false,"code":"usage","retryable":false}'
      exit 64
    fi
    """# + "\n" + run

private struct Echo: Decodable {
    let pid: Int32
    let bytes: Int
}

private func line(_ id: Int, _ word: String = "status") -> Data {
    Data("{\"cmd\":\"\(word)\",\"id\":\(id)}\n".utf8)
}

@Suite struct FatfishTransportTests {
    @Test func oneChildAnswersEveryRequest() async throws {
        let fatfish = try fake(withRPC)
        let transport = FatfishTransport(executable: fatfish)
        let first = try RPCCodec.result(Echo.self, rpcReply: try #require(try await transport.rpc(line(1), id: 1)))
        let second = try RPCCodec.result(Echo.self, rpcReply: try #require(try await transport.rpc(line(2), id: 2)))
        #expect(first.pid == second.pid)
        #expect(first.bytes == line(1).count - 1)
        #expect(spawns(fatfish) == ["rpc"])
    }

    @Test func aLargeRequestArrivesWhole() async throws {
        let transport = FatfishTransport(executable: try fake(withRPC))
        let large = Data("{\"cmd\":\"\(String(repeating: "x", count: 1_000_000))\",\"id\":1}\n".utf8)
        let reply = try RPCCodec.result(Echo.self, rpcReply: try #require(try await transport.rpc(large, id: 1)))
        #expect(reply.bytes == large.count - 1)
    }

    @Test func aChildThatLeftWhileIdleIsReplaced() async throws {
        let fatfish = try fake(withRPC)
        let transport = FatfishTransport(executable: fatfish)
        let first = try RPCCodec.result(Echo.self, rpcReply: try #require(try await transport.rpc(line(1), id: 1)))
        kill(first.pid, SIGKILL)
        try await Task.sleep(for: .milliseconds(200))
        let second = try RPCCodec.result(Echo.self, rpcReply: try #require(try await transport.rpc(line(2), id: 2)))
        #expect(second.pid != first.pid)
        #expect(spawns(fatfish) == ["rpc", "rpc"])
    }

    @Test func aChildThatLeavesMidRequestFailsThatRequestOnly() async throws {
        let fatfish = try fake(withRPC)
        let transport = FatfishTransport(executable: fatfish)
        // The request may have run, so it is not sent again.
        await #expect(throws: FatfishError.unreadable) { try await transport.rpc(line(1, "die"), id: 1) }
        #expect(spawns(fatfish) == ["rpc"])
        #expect(try await transport.rpc(line(2), id: 2) != nil)
        #expect(spawns(fatfish) == ["rpc", "rpc"])
    }

    @Test func aReplyToAnotherRequestIsNotBelieved() async throws {
        let transport = FatfishTransport(executable: try fake(withRPC))
        await #expect(throws: FatfishError.unreadable) { try await transport.rpc(line(1, "stranger"), id: 1) }
        #expect(try await transport.rpc(line(2), id: 2) != nil)
    }

    @Test func aFatfishWithoutRpcIsFoundOutOnce() async throws {
        let fatfish = try fake(withoutRPC)
        let transport = FatfishTransport(executable: fatfish)
        #expect(try await transport.rpc(line(1), id: 1) == nil)
        #expect(try await transport.rpc(line(2), id: 2) == nil)
        #expect(spawns(fatfish) == ["rpc"])
        #expect(try await transport.run(["status", "--json"], stdin: nil) == Data("status\n--json\n".utf8))
    }

    /// The child has left before the line is written: the write fails, and the app lives.
    @Test func writingToAChildThatLeftDoesNotEndTheApp() async throws {
        let transport = FatfishTransport(executable: try fake(withoutRPC))
        let large = Data("{\"cmd\":\"\(String(repeating: "x", count: 1_000_000))\",\"id\":1}\n".utf8)
        #expect(try await transport.rpc(large, id: 1) == nil)
        let unread = try fake("exit 0")
        #expect(try await FatfishTransport(executable: unread).run(["capture"], stdin: large) == Data())
    }

    @Test func stdinReachesARun() async throws {
        let transport = FatfishTransport(executable: try fake(withoutRPC))
        let window = Data(String(repeating: "{\"depth\":0}", count: 20_000).utf8)
        #expect(try await transport.run(["capture", "--json"], stdin: window) == window)
        #expect(try await transport.run(["capture", "--json"], stdin: nil) == Data())
    }

    @Test func noFatfishInstalled() async throws {
        let transport = FatfishTransport(executable: URL(fileURLWithPath: "/nonexistent/fatfish"))
        await #expect(throws: FatfishError.notInstalled) { try await transport.rpc(line(1), id: 1) }
        await #expect(throws: FatfishError.notInstalled) { try await transport.run(["status"], stdin: nil) }
        let client = FatfishClient(backend: transport)
        #expect(await client.note("A note") == .notInstalled)
        #expect(await client.capture(window: Data("{}".utf8), app: "Editor") == .notInstalled)
    }

    @Test func aReplyPastTheLimitIsDropped() async throws {
        let endless = #"""
            if [ "$1" = rpc ]; then read -r line; fi
            head -c 100000 /dev/zero | tr '\0' x
            echo
            """#
        let transport = FatfishTransport(executable: try fake(endless), maxReplyBytes: 4096)
        await #expect(throws: FatfishError.unreadable) { try await transport.rpc(line(1), id: 1) }
        await #expect(throws: FatfishError.unreadable) { try await transport.run(["recent"], stdin: nil) }
    }

    /// The client, the transport, a process and the codec together, over both kinds of fatfish.
    @Test(arguments: [true, false])
    func statusReadsThroughARealProcess(hasRPC: Bool) async throws {
        let status = #"{"v":1,"generated_at":"2026-10-08T15:00:00+02:00","stored_on":"this_device","encrypted":true,"capture_enabled":true,"continuity":"healthy","continuous_since":"2026-10-01T09:12:00+02:00","paused":null,"gap":null,"sources":[{"id":"git","label":"Git","state":"live","detail":"3 repos","last_event_at":"2026-10-08T14:56:00+02:00","failed_at":null}]}"#
        let script = """
            if [ "$1" = rpc ]; then
              \(hasRPC ? "" : "echo '{\"v\":1,\"ok\":false,\"code\":\"usage\",\"retryable\":false}'; exit 64")
              while IFS= read -r line; do
                id=${line#*\\"id\\":}; id=${id%%[,\\}]*}
                printf '{"id":%s,"ok":true,"result":%s}\\n' "$id" '\(status)'
              done
              exit 0
            fi
            if [ "$1" = status ]; then echo '\(status)'; else echo '{"v":1,"ok":false,"code":"usage","retryable":false}'; exit 64; fi
            """
        let fatfish = try fake(script)
        let client = FatfishClient(backend: FatfishTransport(executable: fatfish))
        let read = try await client.status()
        #expect(read.source(.git).state == .live)
        #expect(read.continuity == .healthy)
        #expect(try await client.status() == read)
        #expect(spawns(fatfish) == (hasRPC ? ["rpc"] : ["rpc", "status", "status"]))
        // This fatfish has no `recent --moments`, and no `recent` either.
        await #expect(throws: FatfishError.self) { try await client.moments() }
    }
}

/// The client and the transport against a real `fatfish`, in a journal made for the test and thrown
/// away after it. scripts/check.sh sets FATFISH_TEST_BIN to the fatfish it has just built. Use only
/// a build of this checkout: its `init` writes a key file under the test's own folder, nothing else.
@Suite(.enabled(if: ProcessInfo.processInfo.environment["FATFISH_TEST_BIN"] != nil))
struct RealFatfishTests {
    @Test func aJournalOfItsOwn() async throws {
        let binary = try #require(ProcessInfo.processInfo.environment["FATFISH_TEST_BIN"])
        let home = FileManager.default.temporaryDirectory.appending(path: "fatfish-home-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: home) }
        // Every run is pointed at the test's own folder: never at the journal of whoever runs this.
        let fatfish = try fake("exec '\(binary)' \"$@\" --home '\(home.path)'")
        let transport = FatfishTransport(executable: fatfish)
        let client = FatfishClient(backend: transport)

        await #expect(throws: FatfishError.journalUnavailable) { try await client.status() }
        #expect(String(decoding: try await transport.run(["init"], stdin: nil), as: UTF8.self).contains(#""ok":true"#))
        let fresh = try await client.status()
        #expect(fresh.continuity == .firstRun)
        #expect(!fresh.captureEnabled)
        #expect(fresh.sources.isEmpty)
        #expect(try await client.moments().isEmpty)

        // Nothing is stored until the person turns the source on.
        #expect(await client.note("Before consent") == .captureOff)
        try await client.setSource(.note, .enable)
        guard case .saved(let note?, "Notes", false) = await client.note("Swapped the sleep for a clock\nNext: watch CI") else {
            Issue.record("the note was not stored")
            return
        }
        #expect(try await client.text(of: note) == "Swapped the sleep for a clock\nNext: watch CI")
        #expect(try await client.search("sleep clock").first?.items.map(\.id) == [note])
        #expect(try await client.search("nothing-like-this").isEmpty)
        #expect(try await client.moments(in: .appshots).isEmpty)

        let window = Data(#"{"v":1,"app":"TextEdit","bundle":"com.apple.TextEdit","nodes":[{"depth":0,"role":"AXWindow","title":"Release notes"},{"depth":1,"role":"AXTextArea","value":"Ship the HUD"}]}"#.utf8)
        #expect(await client.capture(window: window, app: "TextEdit") == .captureOff)
        try await client.setSource(.window, .enable)
        guard case .saved(let shot?, "TextEdit", _) = await client.capture(window: window, app: "TextEdit") else {
            Issue.record("the window was not stored")
            return
        }
        let empty = Data(#"{"v":1,"app":"TextEdit","nodes":[]}"#.utf8)
        #expect(await client.capture(window: empty, app: "TextEdit") == .emptyWindow)

        let moment = try #require(try await client.moments().first)
        #expect(moment.items.map(\.id) == [shot, note])
        #expect(moment.title == "Release notes")
        #expect(moment.items[0].app.name == "TextEdit")
        #expect(moment.items[0].kind == .appshot)
        #expect(moment.items[1].title == "Swapped the sleep for a clock")
        #expect(moment.items[1].body == "Next: watch CI")

        try await client.setSource(.note, .pause)
        #expect(await client.note("While paused") == .capturePaused)
        let status = try await client.status()
        #expect(status.captureEnabled)
        #expect(status.source(.note).state == .paused)
        #expect(status.source(.window).isOn)
        #expect(status.source(.git).state == .off)
        #expect(FishState(status: .success(status), permissions: PermissionStatus(accessibility: true, screenRecording: false)) == .live)

        #expect(try await client.forgetPreview(.everything).items == 2)
        #expect(try await client.forget(.item(shot)) == 1)
        await #expect(throws: FatfishError.notFound) { try await client.text(of: shot) }
        #expect(try await client.forget(.everything) == 1)
        #expect(try await client.moments().isEmpty)
        // With `rpc` it is one child for the whole test. Without, it was asked for once.
        #expect(spawns(fatfish).filter { $0 == "rpc" }.count == 1)
    }
}
