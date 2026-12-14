import AppKit
import Darwin
import FatfishCore
import Foundation
import Testing

@testable import FatfishAppKit

/// A made-up `fatfish` in a temporary directory cleaned up when the test finishes.
private struct FakeFatfish {
    let folder: URL
    let executable: URL

    init(_ script: String) throws {
        folder = FileManager.default.temporaryDirectory.appending(path: "fatfish-transport-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        executable = folder.appending(path: "fatfish")
        try Data("#!/bin/sh\necho \"$1\" >> \"$0.spawns\"\n\(script)\n".utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
    }

    var spawns: [String] {
        (try? String(contentsOf: URL(fileURLWithPath: executable.path + ".spawns"), encoding: .utf8))?
            .split(separator: "\n").map(String.init) ?? []
    }

    func cleanup() {
        try? FileManager.default.removeItem(at: folder)
    }
}

/// A fatfish reads all of its stdin before it prints. This one prints it back.
private let runScript = #"""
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
    """# + "\n" + runScript

private struct Echo: Decodable {
    let pid: Int32
    let bytes: Int
}

private func line(_ id: Int, _ word: String = "status") -> Data {
    Data("{\"cmd\":\"\(word)\",\"id\":\(id)}\n".utf8)
}

private func waitForExit(pid: pid_t, timeout: Duration = .seconds(2)) async {
    let deadline = ContinuousClock.now + timeout
    while ContinuousClock.now < deadline {
        if Darwin.kill(pid, 0) != 0 { return }
        try? await Task.sleep(for: .milliseconds(15))
    }
}

private func waitForFile(at url: URL, timeout: Duration = .seconds(2)) async -> Bool {
    let deadline = ContinuousClock.now + timeout
    while ContinuousClock.now < deadline {
        if FileManager.default.fileExists(atPath: url.path) { return true }
        try? await Task.sleep(for: .milliseconds(5))
    }
    return FileManager.default.fileExists(atPath: url.path)
}

private func makeTinyPNG(width: Int = 16, height: Int = 12) throws -> Data {
    guard let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
    ), let png = rep.representation(using: .png, properties: [:]) else {
        throw FatfishError.unreadable
    }
    return png
}

@Suite struct FatfishTransportTests {
    @Test func oneChildAnswersEveryRequest() async throws {
        let fake = try FakeFatfish(withRPC)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let first = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(line(1), id: 1))
        let second = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(line(2), id: 2))
        #expect(first.pid == second.pid)
        #expect(first.bytes == line(1).count - 1)
        #expect(fake.spawns == ["rpc"])
    }

    @Test func aLargeRequestArrivesWhole() async throws {
        let fake = try FakeFatfish(withRPC)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let large = Data("{\"cmd\":\"\(String(repeating: "x", count: 1_000_000))\",\"id\":1}\n".utf8)
        let reply = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(large, id: 1))
        #expect(reply.bytes == large.count - 1)
    }

    @Test func aChildThatLeftWhileIdleIsReplaced() async throws {
        let fake = try FakeFatfish(withRPC)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let first = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(line(1), id: 1))
        kill(first.pid, SIGKILL)
        await waitForExit(pid: first.pid)
        let second = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(line(2), id: 2))
        #expect(second.pid != first.pid)
        #expect(fake.spawns == ["rpc", "rpc"])
    }

    @Test func aChildThatLeavesMidRequestFailsThatRequestOnly() async throws {
        let fake = try FakeFatfish(withRPC)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        // The request may have run, so it is not sent again.
        await #expect(throws: FatfishError.unreadable) { _ = try await transport.rpc(line(1, "die"), id: 1) }
        #expect(fake.spawns == ["rpc"])
        #expect(RPCCodec.replyID(try await transport.rpc(line(2), id: 2)) == 2)
        #expect(fake.spawns == ["rpc", "rpc"])
    }

    @Test func aReplyToAnotherRequestIsNotBelieved() async throws {
        let fake = try FakeFatfish(withRPC)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        await #expect(throws: FatfishError.unreadable) { _ = try await transport.rpc(line(1, "stranger"), id: 1) }
        #expect(RPCCodec.replyID(try await transport.rpc(line(2), id: 2)) == 2)
    }

    /// The child has left before the line is written: the write fails, and the app lives.
    @Test func writingToAChildThatLeftDoesNotEndTheApp() async throws {
        let unread = try FakeFatfish("exit 0")
        defer { unread.cleanup() }
        let transport = FatfishTransport(executable: unread.executable)
        let large = Data("{\"cmd\":\"\(String(repeating: "x", count: 1_000_000))\",\"id\":1}\n".utf8)
        await #expect(throws: FatfishError.unreadable) { _ = try await transport.rpc(large, id: 1) }
        #expect(try await transport.run(["capture"], stdin: large) == Data())
    }

    @Test func stdinReachesARun() async throws {
        let fake = try FakeFatfish(runScript)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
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
        let fake = try FakeFatfish(endless)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable, maxReplyBytes: 4096)
        defer { transport.shutdown() }
        await #expect(throws: FatfishError.unreadable) { try await transport.rpc(line(1), id: 1) }
        await #expect(throws: FatfishError.unreadable) { try await transport.run(["recent"], stdin: nil) }
    }

    /// A stalled child times out promptly, is terminated, and leaves the transport usable.
    @Test func stalledChildTimesOutAndRecovers() async throws {
        let script = #"""
            if [ "$1" = stall ]; then
              trap '' TERM
              sleep 60
              exit 0
            fi
            printf 'ok\n'
            """#
        let fake = try FakeFatfish(script)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable, requestTimeout: .milliseconds(250))
        defer { transport.shutdown() }
        await #expect(throws: FatfishError.busy) { try await transport.run(["stall"], stdin: nil) }
        #expect(try await transport.run(["status"], stdin: nil) == Data("ok\n".utf8))
    }

    /// Subprocesses run with CWD `/` and an explicit minimal environment allowlist, and reject NUL/surrogate hazards cleanly.
    @Test func subprocessHasSanitizedEnvironmentAndRootCwd() async throws {
        setenv("FATFISH_AUDIT_LEAK_CHECK", "must-not-inherit", 1)
        defer { unsetenv("FATFISH_AUDIT_LEAK_CHECK") }
        let fake = try FakeFatfish(#"printf '%s|%s|%s\n' "$PWD" "$PATH" "${FATFISH_AUDIT_LEAK_CHECK:-clean}""#)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        let out = String(decoding: try await transport.run(["env"], stdin: nil), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        #expect(out == "/|/usr/bin:/bin|clean")
        // NUL byte in argv throws `.usage` rather than crashing Process.run() with NSInvalidArgumentException.
        await #expect(throws: FatfishError.usage) { _ = try await transport.run(["bad\0arg"], stdin: nil) }
        // Lone UTF-16 surrogate in argv is UTF-8 normalized without crashing Process.run().
        let lone = NSString(characters: [0xD800], length: 1) as String
        _ = try await transport.run([lone], stdin: nil)
    }

    /// Closing and dropping `FloatingHUDPanel` under ARC never triggers AppKit's unbalanced autorelease.
    @MainActor
    @Test func floatingHUDPanelClosesCleanlyUnderARC() {
        autoreleasepool {
            let panel = FloatingHUDPanel()
            #expect(!panel.isReleasedWhenClosed)
            panel.hide()
        }
    }

    /// The client, the transport, a process and the codec together over `fatfish rpc`.
    @Test func statusReadsThroughARealProcess() async throws {
        let status = #"{"v":1,"generated_at":"2026-10-08T15:00:00+02:00","stored_on":"this_device","encrypted":true,"capture_enabled":true,"continuity":"healthy","continuous_since":"2026-10-01T09:12:00+02:00","gap":null,"sources":[{"id":"git","label":"Git","state":"live","detail":"3 repos","last_event_at":"2026-10-08T14:56:00+02:00","failed_at":null}]}"#
        let script = """
            if [ "$1" = rpc ]; then
              while IFS= read -r line; do
                id=${line#*\\"id\\":}; id=${id%%[,\\}]*}
                if printf '%s' "$line" | grep -q '"cmd":"status"'; then
                  printf '{"id":%s,"ok":true,"result":%s}\\n' "$id" '\(status)'
                else
                  printf '{"id":%s,"ok":false,"code":"usage","retryable":false}\\n' "$id"
                fi
              done
              exit 0
            fi
            echo '{"v":1,"ok":false,"code":"usage","retryable":false}'; exit 64
            """
        let fake = try FakeFatfish(script)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let client = FatfishClient(backend: transport)
        let read = try await client.status()
        #expect(read.source(.git).state == .live)
        #expect(read.continuity == .healthy)
        #expect(try await client.status() == read)
        #expect(fake.spawns == ["rpc"])
        await #expect(throws: FatfishError.self) { try await client.moments() }
    }

    /// One-shot runs execute off the serial rpc executor, so a slow run cannot block rpc.
    @Test @MainActor func slowOneShotRunDoesNotBlockRPC() async throws {
        let script = #"""
            if [ "$1" = rpc ]; then
              while IFS= read -r line; do
                id=${line#*\"id\":}; id=${id%%[,\}]*}
                printf '{"id":%s,"ok":true,"result":{}}\n' "$id"
              done
              exit 0
            fi
            : > "$0.started"
            waited=0
            while [ ! -f "$0.release" ] && [ "$waited" -lt 400 ]; do
              sleep 0.01
              waited=$((waited + 1))
            done
            [ -f "$0.release" ] || exit 1
            printf 'ok\n'
            """#
        let fake = try FakeFatfish(script)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        _ = try await transport.rpc(line(1), id: 1)

        // Require an actual overlap. Time the app's round trip on the main actor so a busy
        // cooperative pool can't add a worker scheduling delay to an already completed RPC.
        async let slow: Data = transport.run(["show"], stdin: nil)
        try #require(await waitForFile(at: fake.executable.appendingPathExtension("started")))
        let start = ContinuousClock.now
        _ = try await transport.rpc(line(2), id: 2)
        let waited = ContinuousClock.now - start
        try Data().write(to: fake.executable.appendingPathExtension("release"))
        #expect(try await slow == Data("ok\n".utf8))
        #expect(waited < .milliseconds(150))
    }

    /// Shutdown fails subsequent one-shot runs fast with `.busy`.
    @Test func runAfterShutdownFailsFastWithBusy() async throws {
        let fake = try FakeFatfish("printf 'ok\\n'")
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        transport.shutdown()
        await #expect(throws: FatfishError.busy) { _ = try await transport.run(["status"], stdin: nil) }
        #expect(fake.spawns.isEmpty)
    }

    /// Helper validation refuses symlinks, group/world-writable binaries, and group/world-writable parent dirs before exec.
    @Test func refusesUnsafeHelperBinaryAndParentDirectory() async throws {
        let fm = FileManager.default
        let fake = try FakeFatfish("printf 'ran\\n'")
        defer { fake.cleanup() }

        // 1. Symlink to a valid executable is refused without executing.
        let symlink = fake.folder.appending(path: "fatfish-link")
        try fm.createSymbolicLink(at: symlink, withDestinationURL: fake.executable)
        let symTransport = FatfishTransport(executable: symlink)
        await #expect(throws: FatfishError.refused(code: "unsafe_executable")) {
            _ = try await symTransport.run(["status"], stdin: nil)
        }
        #expect(fake.spawns.isEmpty)

        // 2. Group-writable (0775) executable is refused without executing.
        try fm.setAttributes([.posixPermissions: 0o775], ofItemAtPath: fake.executable.path)
        let groupWritableTransport = FatfishTransport(executable: fake.executable)
        await #expect(throws: FatfishError.refused(code: "unsafe_executable")) {
            _ = try await groupWritableTransport.run(["status"], stdin: nil)
        }
        await #expect(throws: FatfishError.refused(code: "unsafe_executable")) {
            _ = try await groupWritableTransport.rpc(line(1), id: 1)
        }
        #expect(fake.spawns.isEmpty)

        // 3. World-writable (0777) executable is refused without executing.
        try fm.setAttributes([.posixPermissions: 0o777], ofItemAtPath: fake.executable.path)
        await #expect(throws: FatfishError.refused(code: "unsafe_executable")) {
            _ = try await groupWritableTransport.run(["status"], stdin: nil)
        }
        #expect(fake.spawns.isEmpty)

        // 4. Safe executable (0755) inside a group-writable (0775) parent directory is refused without executing.
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: fake.executable.path)
        try fm.setAttributes([.posixPermissions: 0o775], ofItemAtPath: fake.folder.path)
        defer { try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: fake.folder.path) }
        await #expect(throws: FatfishError.refused(code: "unsafe_executable")) {
            _ = try await groupWritableTransport.run(["status"], stdin: nil)
        }
        #expect(fake.spawns.isEmpty)
    }

    /// Cancelling an in-flight RPC after the request line was written drains the late reply while
    /// preserving the exact same warm child PID, unlinks late `show_image` views inside `viewsDir`,
    /// and never unlinks files outside `viewsDir`.
    @Test func cancellingInFlightRPCKeepsWarmChildAliveAndUnlinksLateViewFile() async throws {
        let fm = FileManager.default
        let script = #"""
            if [ "$1" = rpc ]; then
              while IFS= read -r line; do
                id=${line#*\"id\":}; id=${id%%[,\}]*}
                if printf '%s' "$line" | grep -q '"cmd":"slow_show_image"'; then
                  : > "$0.started"
                  waited=0
                  while [ ! -f "$0.release" ] && [ "$waited" -lt 400 ]; do
                    sleep 0.01
                    waited=$((waited + 1))
                  done
                  cp "$0.fixture.png" "$0.views/late.png"
                  chmod 0600 "$0.views/late.png"
                  : > "$0.materialized"
                  printf '{"id":%s,"ok":true,"result":{"id":"late-1","image_path":"%s","mime_type":"image/png","width":16,"height":12}}\n' "$id" "$0.views/late.png"
                elif printf '%s' "$line" | grep -q '"cmd":"slow_outside_image"'; then
                  : > "$0.outside_started"
                  waited=0
                  while [ ! -f "$0.outside_release" ] && [ "$waited" -lt 400 ]; do
                    sleep 0.01
                    waited=$((waited + 1))
                  done
                  cp "$0.fixture.png" "$0.outside/secret.png"
                  chmod 0600 "$0.outside/secret.png"
                  : > "$0.outside_materialized"
                  printf '{"id":%s,"ok":true,"result":{"id":"out-1","image_path":"%s","mime_type":"image/png","width":16,"height":12}}\n' "$id" "$0.outside/secret.png"
                else
                  printf '{"id":%s,"ok":true,"result":{"pid":%s,"bytes":%d}}\n' "$id" "$$" "${#line}"
                fi
              done
              exit 0
            fi
            """#
        let fake = try FakeFatfish(script)
        defer { fake.cleanup() }

        let viewsDir = URL(fileURLWithPath: fake.executable.path + ".views", isDirectory: true)
        let outsideDir = URL(fileURLWithPath: fake.executable.path + ".outside", isDirectory: true)
        try fm.createDirectory(at: viewsDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try fm.createDirectory(at: outsideDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let fixturePNG = URL(fileURLWithPath: fake.executable.path + ".fixture.png")
        try makeTinyPNG().write(to: fixturePNG)

        let transport = FatfishTransport(executable: fake.executable, viewsDirectory: viewsDir)
        defer { transport.shutdown() }

        // 1. Warm up child and record its PID.
        let first = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(line(1, "status"), id: 1))
        #expect(fake.spawns == ["rpc"])

        // 2. Start an in-flight `show_image` RPC, wait until child has received the full request line, then cancel.
        let cancelledViewTask = Task { try await transport.rpc(line(2, "slow_show_image"), id: 2) }
        let started = await waitForFile(at: URL(fileURLWithPath: fake.executable.path + ".started"))
        #expect(started)
        cancelledViewTask.cancel()
        try? await Task.sleep(for: .milliseconds(30))
        try Data().write(to: URL(fileURLWithPath: fake.executable.path + ".release"))
        await #expect(throws: FatfishError.busy) { _ = try await cancelledViewTask.value }

        // Child materialized the view file and transport immediately unlinked it upon discarding the late reply.
        #expect(fm.fileExists(atPath: fake.executable.path + ".materialized"))
        #expect(!fm.fileExists(atPath: viewsDir.appending(path: "late.png").path))

        // 3. Follow-up RPC reuses the exact same warm child PID and stays aligned.
        let after = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(line(3, "status"), id: 3))
        #expect(after.pid == first.pid)
        #expect(fake.spawns == ["rpc"])

        // 4. A cancelled late reply pointing outside `viewsDir` NEVER unlinks that file, and keeps child alive.
        let cancelledOutsideTask = Task { try await transport.rpc(line(4, "slow_outside_image"), id: 4) }
        let outsideStarted = await waitForFile(at: URL(fileURLWithPath: fake.executable.path + ".outside_started"))
        #expect(outsideStarted)
        cancelledOutsideTask.cancel()
        try? await Task.sleep(for: .milliseconds(30))
        try Data().write(to: URL(fileURLWithPath: fake.executable.path + ".outside_release"))
        await #expect(throws: FatfishError.busy) { _ = try await cancelledOutsideTask.value }
        #expect(fm.fileExists(atPath: fake.executable.path + ".outside_materialized"))
        #expect(fm.fileExists(atPath: outsideDir.appending(path: "secret.png").path))

        let finalReply = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(line(5, "status"), id: 5))
        #expect(finalReply.pid == first.pid)
        #expect(fake.spawns == ["rpc"])
    }

    /// If a cancelled in-flight RPC hits the request deadline because the child is genuinely stalled,
    /// the stalled child is terminated and subsequent requests recover on a fresh child.
    @Test func cancellingStalledRPCKillsChildAtDeadlineAndRecovers() async throws {
        let script = #"""
            if [ "$1" = rpc ]; then
              while IFS= read -r line; do
                id=${line#*\"id\":}; id=${id%%[,\}]*}
                case "$line" in
                  *'"cmd":"stall"'*)
                    : > "$0.stalled"
                    sleep 60
                    ;;
                  *)
                    printf '{"id":%s,"ok":true,"result":{"pid":%s,"bytes":%d}}\n' "$id" "$$" "${#line}"
                    ;;
                esac
              done
              exit 0
            fi
            """#
        let fake = try FakeFatfish(script)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable, requestTimeout: .milliseconds(600))
        defer { transport.shutdown() }

        let first = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(line(1, "status"), id: 1))
        let stalledTask = Task { try await transport.rpc(line(2, "stall"), id: 2) }
        #expect(await waitForFile(at: URL(fileURLWithPath: fake.executable.path + ".stalled")))
        stalledTask.cancel()
        await #expect(throws: FatfishError.busy) { _ = try await stalledTask.value }

        let recovered = try RPCCodec.result(Echo.self, rpcReply: try await transport.rpc(line(3, "status"), id: 3))
        #expect(recovered.pid != first.pid)
        #expect(fake.spawns == ["rpc", "rpc"])
    }
}

@Suite struct SecureImageLoaderTests {
    private static func tinyPNG(width: Int = 16, height: Int = 12) throws -> Data {
        guard let rep = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ), let png = rep.representation(using: .png, properties: [:]) else {
            throw FatfishError.unreadable
        }
        return png
    }

    @Test func loadsDownsampledOwnerOnlyImageAndUnlinksImmediately() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "fatfish-img-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: dir) }

        let file = dir.appending(path: "view.png")
        try Self.tinyPNG(width: 64, height: 32).write(to: file)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)

        let image = SecureImageLoader.loadAndUnlinkThumbnailSync(atPath: file.path, viewsDirectory: dir, maxPixelSize: 32)
        #expect(image != nil)
        #expect(!FileManager.default.fileExists(atPath: file.path))
    }

    @Test func refusesAndDoesNotUnlinkOwnerOnlyFileOutsideViewsDirectory() throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appending(path: "fatfish-img-confine-\(UUID().uuidString)")
        let viewsDir = root.appending(path: "views")
        let outsideDir = root.appending(path: "outside")
        try fm.createDirectory(at: viewsDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try fm.createDirectory(at: outsideDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: root) }

        // A valid 0600 user-owned PNG outside viewsDirectory must be refused AND preserved.
        let outsidePNG = outsideDir.appending(path: "secret.png")
        try Self.tinyPNG().write(to: outsidePNG)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: outsidePNG.path)
        #expect(SecureImageLoader.loadAndUnlinkThumbnailSync(atPath: outsidePNG.path, viewsDirectory: viewsDir, maxPixelSize: 32) == nil)
        #expect(fm.fileExists(atPath: outsidePNG.path))

        // A 0600 user-owned non-image file (e.g. key file shape) outside viewsDirectory must never be unlinked.
        let outsideKey = outsideDir.appending(path: "synthetic-key.dat")
        try Data(repeating: 0xAB, count: 32).write(to: outsideKey)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: outsideKey.path)
        #expect(SecureImageLoader.loadAndUnlinkThumbnailSync(atPath: outsideKey.path, viewsDirectory: viewsDir, maxPixelSize: 32) == nil)
        #expect(fm.fileExists(atPath: outsideKey.path))

        // Even inside viewsDirectory, a non-image 0600 file is refused without unlinking.
        let nonImage = viewsDir.appending(path: "not-an-image.bin")
        try Data("not-png-or-webp".utf8).write(to: nonImage)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: nonImage.path)
        #expect(SecureImageLoader.loadAndUnlinkThumbnailSync(atPath: nonImage.path, viewsDirectory: viewsDir, maxPixelSize: 32) == nil)
        #expect(fm.fileExists(atPath: nonImage.path))
    }

    @Test func defaultViewsDirectoryMatchesCliResolution() {
        let home = URL(fileURLWithPath: "/tmp/synthetic-home", isDirectory: true)
        #expect(
            SecureImageLoader.defaultViewsDirectory(environment: ["FATFISH_HOME": "/tmp/custom-home"], homeDirectory: home).path
                == "/tmp/custom-home/cache/views"
        )
        #expect(
            SecureImageLoader.defaultViewsDirectory(environment: ["XDG_CACHE_HOME": "/tmp/xdg-cache"], homeDirectory: home).path
                == "/tmp/xdg-cache/fatfish/views"
        )
        #expect(
            SecureImageLoader.defaultViewsDirectory(environment: ["XDG_CACHE_HOME": "relative/cache"], homeDirectory: home).path
                == "/tmp/synthetic-home/.cache/fatfish/views"
        )
        #expect(
            SecureImageLoader.defaultViewsDirectory(environment: [:], homeDirectory: home).path
                == "/tmp/synthetic-home/.cache/fatfish/views"
        )
    }

    @Test func rejectsSymlinksOpenPermissionsAndTraversalPaths() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "fatfish-img-sec-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: dir) }

        let target = dir.appending(path: "real.png")
        try Self.tinyPNG().write(to: target)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: target.path)

        // Symlink rejected via O_NOFOLLOW without unlinking target.
        let link = dir.appending(path: "link.png")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: target)
        #expect(SecureImageLoader.loadAndUnlinkThumbnailSync(atPath: link.path, viewsDirectory: dir, maxPixelSize: 32) == nil)
        #expect(FileManager.default.fileExists(atPath: target.path))

        // World/group-readable file (0644) rejected without unlinking.
        let openFile = dir.appending(path: "open.png")
        try Self.tinyPNG().write(to: openFile)
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: openFile.path)
        #expect(SecureImageLoader.loadAndUnlinkThumbnailSync(atPath: openFile.path, viewsDirectory: dir, maxPixelSize: 32) == nil)
        #expect(FileManager.default.fileExists(atPath: openFile.path))

        // Traversal and relative paths rejected.
        #expect(SecureImageLoader.loadAndUnlinkThumbnailSync(atPath: "relative.png", viewsDirectory: dir, maxPixelSize: 32) == nil)
        #expect(SecureImageLoader.loadAndUnlinkThumbnailSync(atPath: "/tmp/../etc/passwd", viewsDirectory: dir, maxPixelSize: 32) == nil)

        // App name traversal guard.
        #expect(!SecureImageLoader.isSafeAppName(""))
        #expect(!SecureImageLoader.isSafeAppName("."))
        #expect(!SecureImageLoader.isSafeAppName(".."))
        #expect(!SecureImageLoader.isSafeAppName("../Applications/Safari"))
        #expect(!SecureImageLoader.isSafeAppName("a/b"))
        #expect(SecureImageLoader.isSafeAppName("TextEdit"))
    }

    @Test func unlinkViewIfSafeConfinesToViewsDirectoryAndChecksMagic() throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appending(path: "fatfish-unlink-safe-\(UUID().uuidString)")
        let viewsDir = root.appending(path: "views")
        let outsideDir = root.appending(path: "outside")
        try fm.createDirectory(at: viewsDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try fm.createDirectory(at: outsideDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: root) }

        let validView = viewsDir.appending(path: "valid.png")
        try Self.tinyPNG().write(to: validView)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: validView.path)
        #expect(SecureImageLoader.unlinkViewIfSafe(atPath: validView.path, viewsDirectory: viewsDir))
        #expect(!fm.fileExists(atPath: validView.path))

        let outsidePNG = outsideDir.appending(path: "outside.png")
        try Self.tinyPNG().write(to: outsidePNG)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: outsidePNG.path)
        #expect(!SecureImageLoader.unlinkViewIfSafe(atPath: outsidePNG.path, viewsDirectory: viewsDir))
        #expect(fm.fileExists(atPath: outsidePNG.path))

        let nonImage = viewsDir.appending(path: "plain.txt")
        try Data("not an image".utf8).write(to: nonImage)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: nonImage.path)
        #expect(!SecureImageLoader.unlinkViewIfSafe(atPath: nonImage.path, viewsDirectory: viewsDir))
        #expect(fm.fileExists(atPath: nonImage.path))
    }
}

/// The client and the transport against a real `fatfish`, in a journal made for the test and thrown
/// away after it. scripts/check.sh sets FATFISH_TEST_BIN to the fatfish it has just built. Use only
/// a build of this checkout: its `init` writes a key file under the test's own folder, nothing else.
@Suite(.enabled(if: ProcessInfo.processInfo.environment["FATFISH_TEST_BIN"] != nil))
struct RealFatfishTests {
    @Test func interviewFindsOneTaskAcrossUnfilteredJournalItems() async throws {
        let binary = try #require(ProcessInfo.processInfo.environment["FATFISH_TEST_BIN"])
        let fake = try FakeFatfish("""
            root="$(dirname "$0")"
            exec /usr/bin/env -i HOME="$root" PATH=/usr/bin:/bin '\(binary)' "$@" --home "$root/journal"
            """)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let client = FatfishClient(backend: transport)
        _ = try await client.initialize()
        try await client.setSource(.window, .enable)
        try await client.setSource(.note, .enable)
        for (app, title, body) in [
            ("Linear", "ENG-142 Keep wallets above the card form", "Buyers should see their preferred wallet immediately."),
            ("TextEdit", "BILL-77 Invoice retries", "Handle failed webhooks with exponential backoff."),
            ("Figma", "Checkout redesign", "ENG-142 Wallet buttons before card number, expiry and CVC."),
            ("Visual Studio Code", "PaymentStep.tsx", "// ENG-142 Render WalletButtons above CardForm.")
        ] {
            let payload = try #require(WindowCaptureBridge.encodePayload(
                app: AppIdentity(name: app, bundleID: nil), windowTitle: title, nodes: [
                    .init(depth: 0, role: "AXWindow", title: title),
                    .init(depth: 1, role: "AXTextArea", value: body)
                ], image: nil))
            guard case .saved = await client.capture(window: payload, app: app) else {
                Issue.record("Missing fixture for \(app)")
                return
            }
        }
        guard case .saved = await client.note("ENG-142 Verify the checkout placement on a narrow window.") else {
            Issue.record("Missing note fixture")
            return
        }
        #expect(try await client.moments(in: .pictures).isEmpty)
        let history = try await InterviewHistory.read(from: client)
        #expect(history.recent.count == 5)
        let suggestion = try #require(history.suggestions.first)
        #expect(suggestion.title.contains("ENG-142"))
        #expect(suggestion.moments.count >= 3)
        let items = suggestion.moments.flatMap(\.items)
        #expect(!items.contains { ($0.title + $0.body).contains("BILL-77") })
        #expect(items.contains { $0.feeder == .note })
        #expect(items.contains { $0.feeder == .window })
        #expect(fake.spawns.filter { $0 == "rpc" }.count == 1)
    }

    @Test func captureSwitchUpdatesWarmSyncAndPreservesSavedWork() async throws {
        let binary = try #require(ProcessInfo.processInfo.environment["FATFISH_TEST_BIN"])
        // Isolate both the journal and the collectors. --home alone only moves the journal.
        let fake = try FakeFatfish("""
            root="$(dirname "$0")"
            exec /usr/bin/env -i HOME="$root" PATH=/usr/bin:/bin '\(binary)' "$@" --home "$root/journal"
            """)
        defer { fake.cleanup() }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let client = FatfishClient(backend: transport)
        _ = try await client.initialize()
        let history = fake.folder.appending(path: ".zsh_history")
        try Data("cargo build --package sample\n".utf8).write(to: history)
        #expect(try await client.syncRPC(feeders: [.shell]).scannedFiles == 0)

        try await client.setAllCapture(true)
        let active = try await client.status()
        #expect(Feeder.allCases.allSatisfy { active.source($0).isOn })
        #expect(active.source(.window).imagesEnabled)
        #expect(try await client.enabledAgentAdapters() == Set(ExtraAgentAdapter.allCases))
        #expect(await client.syncEnabledFeeders(using: active) == 1)

        try await client.setAllCapture(false)
        #expect(try await !client.status().captureEnabled)
        #expect(try await client.enabledAgentAdapters().isEmpty)
        try Data("cargo test --package sample\n".utf8).write(to: history)
        // Even a sync request issued using stale UI state must stop at the backend.
        #expect(try await client.syncRPC(feeders: [.shell]).scannedFiles == 0)
        #expect(try await client.search("cargo build").count == 1)
        #expect(try await client.search("cargo test").isEmpty)
    }

    @Test func aJournalOfItsOwn() async throws {
        let binary = try #require(ProcessInfo.processInfo.environment["FATFISH_TEST_BIN"])
        let home = FileManager.default.temporaryDirectory.appending(path: "fatfish-home-\(UUID().uuidString)")
        let fake = try FakeFatfish("exec '\(binary)' \"$@\" --home '\(home.path)'")
        defer {
            fake.cleanup()
            try? FileManager.default.removeItem(at: home)
        }
        let transport = FatfishTransport(executable: fake.executable)
        defer { transport.shutdown() }
        let client = FatfishClient(backend: transport)

        await #expect(throws: FatfishError.notInitialized) { try await client.status() }
        let created = try await client.initialize()
        #expect(!created.alreadyInitialized)
        let again = try await client.initialize()
        #expect(again.alreadyInitialized)
        let fresh = try await client.status()
        #expect(fresh.continuity == .firstRun)
        #expect(!fresh.captureEnabled)
        #expect(fresh.sources.isEmpty)
        #expect(try await client.moments().isEmpty)

        // Nothing is stored until the person turns the source on.
        #expect(await client.note("Before consent") == .captureOff)
        try await client.setSource(.note, .enable)
        guard case .saved(let note?, "Notes", false, _, _) = await client.note("Swapped the sleep for a clock\nNext: watch CI") else {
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
        guard case .saved(let shot?, "TextEdit", _, _, _) = await client.capture(window: window, app: "TextEdit") else {
            Issue.record("the window was not stored")
            return
        }
        let empty = Data(#"{"v":1,"app":"TextEdit","nodes":[]}"#.utf8)
        #expect(await client.capture(window: empty, app: "TextEdit") == .emptyWindow)

        // End-to-end real window Pictures capture -> `fatfish capture --image --json` -> `moments()` -> `show --image`.
        try await client.setWindowImages(true)
        #expect(try await client.status().source(.window).imagesEnabled)
        let bitmapCtx = try #require(CGContext(
            data: nil, width: 160, height: 100, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        bitmapCtx.setFillColor(CGColor(red: 0.2, green: 0.4, blue: 0.8, alpha: 1))
        bitmapCtx.fill(CGRect(x: 0, y: 0, width: 160, height: 100))
        let syntheticCGImage = try #require(bitmapCtx.makeImage())
        let encodedPNG = try #require(StrippedPNGEncoder.png(syntheticCGImage))
        let imagePayload = WindowCaptureBridge.makeImagePayload(
            pngData: encodedPNG.data,
            width: encodedPNG.width,
            height: encodedPNG.height,
            originalWidth: 320,
            originalHeight: 200,
            pixelsPerUnit: 2.0)
        let picturedWindow = try #require(WindowCaptureBridge.encodePayload(
            app: AppIdentity(name: "TextEdit", bundleID: "com.apple.TextEdit"),
            windowTitle: "Screenshot note",
            nodes: [
                WindowCaptureBridge.CapturedNode(depth: 0, role: "AXWindow", title: "Screenshot note"),
                WindowCaptureBridge.CapturedNode(depth: 1, role: "AXTextArea", value: "Captured with real pixels"),
            ],
            image: imagePayload,
            ocr: OCRResult(status: .ok, lines: [])))
        guard case .saved(let picturedShot?, "TextEdit", true, _, _) = await client.captureWithImage(window: picturedWindow, app: "TextEdit") else {
            Issue.record("the window with picture was not stored")
            return
        }
        let materializedURL = try await client.image(of: picturedShot)
        let loadedThumbnail = SecureImageLoader.loadAndUnlinkThumbnailSync(
            atPath: materializedURL.path,
            viewsDirectory: home.appending(path: "cache/views"),
            maxPixelSize: 960)
        #expect(loadedThumbnail != nil)
        #expect(!FileManager.default.fileExists(atPath: materializedURL.path))
        // Non-image and missing items report typed errors over warm RPC.
        await #expect(throws: FatfishError.refused(code: "image_not_found")) { _ = try await client.image(of: note) }
        await #expect(throws: FatfishError.notFound) { _ = try await client.image(of: "nonexistent-id") }

        let listed = try await client.moments()
        let allItems = listed.flatMap(\.items)
        #expect(allItems.count == 3)
        #expect(Set(allItems.map(\.id)) == Set([shot, picturedShot, note]))
        let firstMoment = try #require(listed.first)
        // Server grouping scores the note title higher than the window title.
        #expect(["Release notes", "Screenshot note", "Swapped the sleep for a clock"].contains(firstMoment.title))
        let shotItem = try #require(allItems.first { $0.id == shot })
        let picturedItem = try #require(allItems.first { $0.id == picturedShot })
        let noteItem = try #require(allItems.first { $0.id == note })
        #expect(shotItem.app.name == "TextEdit")
        #expect(shotItem.kind == .appshot)
        #expect(picturedItem.hasImage)
        #expect(noteItem.title == "Swapped the sleep for a clock")
        #expect(noteItem.body == "Next: watch CI")

        try await client.setSource(.note, .pause)
        #expect(await client.note("While paused") == .capturePaused)
        let status = try await client.status()
        #expect(status.captureEnabled)
        #expect(status.source(.note).state == .paused)
        #expect(status.source(.window).isOn)
        #expect(status.source(.git).state == .off)
        #expect(FishState(status: .success(status), permissions: PermissionStatus(accessibility: true, screenRecording: true)) == .live)
        try await client.setWindowImages(false)
        let textOnlyStatus = try await client.status()
        #expect(!textOnlyStatus.source(.window).imagesEnabled)
        #expect(FishState(status: .success(textOnlyStatus), permissions: PermissionStatus(accessibility: true, screenRecording: false)) == .live)

        #expect(try await client.forgetPreview(.everything).items == 3)
        #expect(try await client.forget(.item(shot)) == 1)
        await #expect(throws: FatfishError.notFound) { try await client.text(of: shot) }
        #expect(try await client.forget(.everything) == 2)
        #expect(try await client.moments().isEmpty)
        // One `rpc` child serves the whole test, and `moments()` / `image(of:)` never spawn cold `recent` or `show` runs.
        #expect(fake.spawns.filter { $0 == "rpc" }.count == 1)
        #expect(!fake.spawns.contains("recent"))
        #expect(!fake.spawns.contains("show"))
    }
}
