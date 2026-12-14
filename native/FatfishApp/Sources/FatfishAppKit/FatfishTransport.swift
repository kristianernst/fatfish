import Darwin
import FatfishCore
import Foundation
import os

/// The `fatfish` installed on this Mac, reached only by running it: one `fatfish rpc` child kept
/// open over anonymous pipes, and one run per request for what `rpc` doesn't carry. It never opens
/// the key or the journal itself, and never a socket.
///
/// Its work performs bounded non-blocking `poll()` I/O on a queue of its own, never blocking the
/// cooperative pool and never wedging indefinitely on a stalled child.
public actor FatfishTransport: FatfishBackend {
    private let executable: URL
    private let maxReplyBytes: Int
    private let requestTimeout: Duration
    private let viewsDirectory: URL
    private let queue = DispatchSerialQueue(label: "org.fatfish.transport")
    private let runQueue = DispatchQueue(label: "org.fatfish.transport.run", qos: .userInitiated, attributes: .concurrent)
    private let runSlots = RunSlotLimiter(limit: 4)
    private let registry = ActiveChildRegistry()
    private var child: Child?
    private var lastExecutableStamp: ExecutableStamp?
    private var consecutiveRPCFailures = 0
    private var rpcBackoffUntil: ContinuousClock.Instant?

    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }

    /// `maxReplyBytes` is more than any reply the app asks for. A longer one is dropped, not buffered.
    public init(
        executable: URL = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".local/bin/fatfish"),
        maxReplyBytes: Int = 16 * 1024 * 1024,
        requestTimeout: Duration = .seconds(15),
        viewsDirectory: URL = SecureImageLoader.defaultViewsDirectory()
    ) {
        self.executable = executable
        self.maxReplyBytes = maxReplyBytes
        self.requestTimeout = requestTimeout
        self.viewsDirectory = viewsDirectory
    }

    /// Bounded synchronous teardown safe to call from `applicationWillTerminate(_:)` without
    /// waiting behind a wedged request on the transport queue.
    public nonisolated func shutdown() {
        registry.terminateAll(gracePeriodMs: 200)
    }

    /// A `fatfish <arguments>` whose stdin stays open for its caller to write, as `onboard record`
    /// reads. It is in the same registry, so `shutdown()` ends it too.
    package nonisolated func spawn(_ arguments: [String]) throws(FatfishError) -> Child {
        try Child(executable, arguments, registry: registry)
    }

    public func rpc(_ line: Data, id: Int) async throws(FatfishError) -> Data {
        refreshIfBinaryChanged()
        if let until = rpcBackoffUntil, ContinuousClock.now < until {
            throw .busy
        }
        let cancel = CancelFlag()
        let deadline = ContinuousClock.now + requestTimeout
        let result: Result<Data, FatfishError> = await withTaskCancellationHandler {
            Result { () throws(FatfishError) in
                try self.rpcLocked(line, id: id, deadline: deadline, cancel: cancel)
            }
        } onCancel: {
            cancel.cancel()
        }
        return try result.get()
    }

    public nonisolated func run(_ arguments: [String], stdin: Data?) async throws(FatfishError) -> Data {
        let cancel = CancelFlag()
        let showsReview = arguments.first == "onboard" && arguments.contains("--desktop")
            && ["confirm", "discard"].contains(arguments.dropFirst().first ?? "")
        // Give the person the native panel's three minutes, then allow time for the write.
        let deadline = ContinuousClock.now + requestTimeout + (showsReview ? .seconds(180) : .zero)
        let acquired = await withTaskCancellationHandler {
            await runSlots.acquire(deadline: deadline, cancel: cancel, registry: registry)
        } onCancel: {
            cancel.cancel()
        }
        guard acquired else { throw .busy }
        let result: Result<Data, FatfishError> = await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                runQueue.async { [self] in
                    let outcome = Result { () throws(FatfishError) in
                        try self.runSync(arguments, stdin: stdin, deadline: deadline, cancel: cancel)
                    }
                    continuation.resume(returning: outcome)
                }
            }
        } onCancel: {
            cancel.cancel()
        }
        await runSlots.release()
        return try result.get()
    }

    private func rpcLocked(_ line: Data, id: Int, deadline: ContinuousClock.Instant, cancel: CancelFlag) throws(FatfishError) -> Data {
        var retried = false
        while true {
            if cancel.isCancelled { throw .busy }
            // A child that left while idle is replaced before anything is sent.
            if child?.process.isRunning != true {
                stop(graceful: true)
                child = try Child(executable, ["rpc"], registry: registry)
            }
            guard let active = child else { throw .unreadable }

            switch active.writeDetailed(line, deadline: deadline, cancel: cancel) {
            case .cancelledBeforeWrite:
                // Nothing was written to stdin: keep the warm child alive.
                throw .busy
            case .cancelledPartial:
                // Partial request line left stdin framing desynchronized: kill the child.
                stop(graceful: false)
                throw .busy
            case .timedOut:
                stop(graceful: false)
                recordRPCFailure()
                throw .busy
            case .failed(let wroteAny):
                stop(graceful: !wroteAny)
                // A line the child never took in full was never run, so it goes to a new child once.
                guard !retried else {
                    recordRPCFailure()
                    throw .unreadable
                }
                retried = true
                continue
            case .completed:
                break
            }

            // Full request line was written to stdin. Read its reply; if the Swift caller cancels
            // while waiting, drain incoming replies up to `deadline` until `id` arrives so the
            // warm `fatfish rpc` child stays alive and aligned, unlinking any late `image_path`.
            switch active.readLineDetailed(limit: maxReplyBytes, deadline: deadline, cancel: cancel) {
            case .line(var reply):
                if RPCCodec.replyID(reply) == id {
                    consecutiveRPCFailures = 0
                    rpcBackoffUntil = nil
                    if cancel.isCancelled {
                        discardCancelledReply(&reply)
                        throw .busy
                    }
                    return reply
                }
                // Wrong reply ID while uncancelled: child stream is desynchronized.
                scrubData(&reply)
                stop(graceful: true)
                recordRPCFailure()
                throw .unreadable
            case .cancelled:
                drainCancelledReply(from: active, id: id, deadline: deadline)
                throw .busy
            case .timedOut:
                stop(graceful: false)
                recordRPCFailure()
                throw .busy
            case .oversized:
                stop(graceful: false)
                recordRPCFailure()
                throw .unreadable
            case .eofOrError:
                stop(graceful: true)
                recordRPCFailure()
                throw .unreadable
            }
        }
    }

    /// Drains replies after a fully-written RPC was cancelled by its Swift caller, discarding each
    /// reply (and unlinking any materialized `image_path` confined to `viewsDirectory`) until the
    /// matching `id` arrives so the warm `fatfish rpc` child stays alive and synchronized.
    /// Kills the child only on genuine timeout, oversized line, or EOF/pipe error.
    private func drainCancelledReply(from active: Child, id: Int, deadline: ContinuousClock.Instant) {
        while true {
            switch active.readLineDetailed(limit: maxReplyBytes, deadline: deadline, cancel: nil) {
            case .line(var reply):
                let matched = RPCCodec.replyID(reply) == id
                discardCancelledReply(&reply)
                if matched {
                    consecutiveRPCFailures = 0
                    rpcBackoffUntil = nil
                    return
                }
            case .timedOut:
                stop(graceful: false)
                recordRPCFailure()
                return
            case .oversized:
                stop(graceful: false)
                recordRPCFailure()
                return
            case .eofOrError:
                stop(graceful: true)
                return
            case .cancelled:
                stop(graceful: false)
                return
            }
        }
    }

    private func discardCancelledReply(_ reply: inout Data) {
        defer { scrubData(&reply) }
        struct ImagePathResult: Decodable {
            let imagePath: String?
        }
        if let result = try? RPCCodec.result(ImagePathResult.self, rpcReply: reply),
            let rawPath = result.imagePath
        {
            SecureImageLoader.unlinkViewIfSafe(atPath: rawPath, viewsDirectory: viewsDirectory)
        }
    }

    private nonisolated func runSync(
        _ arguments: [String], stdin: Data?, deadline: ContinuousClock.Instant, cancel: CancelFlag
    ) throws(FatfishError) -> Data {
        if cancel.isCancelled { throw .busy }
        let processChild = try Child(executable, arguments, registry: registry)
        let outcome = processChild.exchange(stdin: stdin, maxReplyBytes: maxReplyBytes, deadline: deadline, cancel: cancel)
        switch outcome {
        case .completed(let data):
            processChild.finish(graceful: true)
            return data
        case .oversized:
            processChild.finish(graceful: false)
            throw .unreadable
        case .timedOut, .cancelled:
            processChild.finish(graceful: false)
            throw .busy
        }
    }

    private func recordRPCFailure() {
        consecutiveRPCFailures += 1
        if consecutiveRPCFailures >= 2 {
            let delaySeconds = min(8.0, 0.5 * pow(2.0, Double(consecutiveRPCFailures - 2)))
            rpcBackoffUntil = ContinuousClock.now + .milliseconds(Int(delaySeconds * 1000))
        }
    }

    private func refreshIfBinaryChanged() {
        let stamp = ExecutableStamp.of(executable)
        if let last = lastExecutableStamp, stamp != last {
            consecutiveRPCFailures = 0
            rpcBackoffUntil = nil
            stop(graceful: true)
        }
        lastExecutableStamp = stamp
    }

    /// Ends the rpc child. Closing its stdin is how `fatfish rpc` is asked to leave.
    private func stop(graceful: Bool) {
        guard let child else { return }
        self.child = nil
        child.finish(graceful: graceful)
    }
    /// Validates the helper executable before spawning: must be a regular file owned by the
    /// current user (`getuid()`) with no group/other write bits (`mode & 0o022 == 0`), residing in
    /// a non-symlink directory owned by the current user with no group/other write bits.
    package static func validateExecutable(_ url: URL) throws(FatfishError) {
        guard url.isFileURL, FatfishClient.isSafeAbsolutePath(url.path) else {
            throw .refused(code: "unsafe_executable")
        }
        let parent = url.deletingLastPathComponent()
        var parentSt = stat()
        guard Darwin.lstat(parent.path, &parentSt) == 0 else {
            if errno == ENOENT || errno == ENOTDIR { throw .notInstalled }
            throw .refused(code: "unsafe_executable")
        }
        guard (parentSt.st_mode & S_IFMT) == S_IFDIR,
            parentSt.st_uid == getuid(),
            (parentSt.st_mode & 0o022) == 0
        else {
            throw .refused(code: "unsafe_executable")
        }

        var st = stat()
        guard Darwin.lstat(url.path, &st) == 0 else {
            if errno == ENOENT || errno == ENOTDIR { throw .notInstalled }
            throw .refused(code: "unsafe_executable")
        }
        guard (st.st_mode & S_IFMT) == S_IFREG,
            st.st_uid == getuid(),
            (st.st_mode & 0o022) == 0,
            (st.st_mode & 0o100) != 0
        else {
            throw .refused(code: "unsafe_executable")
        }
    }
}

/// Async concurrency limiter for one-shot subprocess runs (avoids blocking libdispatch threads).
private actor RunSlotLimiter {
    private var available: Int
    private var waiters: [(id: UInt64, continuation: CheckedContinuation<Bool, Never>)] = []
    private var nextWaiterID: UInt64 = 1

    init(limit: Int) {
        self.available = limit
    }

    func acquire(
        deadline: ContinuousClock.Instant,
        cancel: CancelFlag,
        registry: ActiveChildRegistry
    ) async -> Bool {
        if cancel.isCancelled || registry.isShutDown || ContinuousClock.now >= deadline {
            return false
        }
        if available > 0 {
            available -= 1
            return true
        }
        let id = nextWaiterID
        nextWaiterID &+= 1
        let timeoutTask = Task { [weak self] in
            let remaining = deadline - ContinuousClock.now
            if remaining > .zero {
                try? await Task.sleep(for: remaining)
            }
            await self?.cancelWaiter(id: id)
        }
        let acquired = await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                if cancel.isCancelled || registry.isShutDown || ContinuousClock.now >= deadline {
                    continuation.resume(returning: false)
                } else if available > 0 {
                    available -= 1
                    continuation.resume(returning: true)
                } else {
                    waiters.append((id, continuation))
                }
            }
        } onCancel: {
            Task { [weak self] in await self?.cancelWaiter(id: id) }
        }
        timeoutTask.cancel()
        if acquired, cancel.isCancelled || registry.isShutDown {
            release()
            return false
        }
        return acquired
    }

    private func cancelWaiter(id: UInt64) {
        guard let idx = waiters.firstIndex(where: { $0.id == id }) else { return }
        let waiter = waiters.remove(at: idx)
        waiter.continuation.resume(returning: false)
    }

    func release() {
        if !waiters.isEmpty {
            let waiter = waiters.removeFirst()
            waiter.continuation.resume(returning: true)
        } else {
            available += 1
        }
    }
}

private struct ExecutableStamp: Equatable {
    let device: dev_t
    let inode: ino_t
    let mtimeSec: Int
    let mtimeNsec: Int
    let size: off_t

    static func of(_ url: URL) -> ExecutableStamp? {
        var st = stat()
        guard Darwin.lstat(url.path, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else { return nil }
        return ExecutableStamp(
            device: st.st_dev,
            inode: st.st_ino,
            mtimeSec: st.st_mtimespec.tv_sec,
            mtimeNsec: st.st_mtimespec.tv_nsec,
            size: st.st_size
        )
    }
}

package final class CancelFlag: Sendable {
    private let state = OSAllocatedUnfairLock(initialState: false)
    package init() {}
    package var isCancelled: Bool { state.withLock { $0 } }
    package func cancel() { state.withLock { $0 = true } }
}

private final class ActiveChildRegistry: Sendable {
    private struct State {
        var isShutDown = false
        var nextToken: UInt64 = 1
        var processes: [UInt64: Process] = [:]
    }

    private let state = OSAllocatedUnfairLock(initialState: State())

    var isShutDown: Bool { state.withLock(\.isShutDown) }

    func allocateToken() -> UInt64 {
        state.withLock { s in
            let token = s.nextToken
            s.nextToken &+= 1
            return token
        }
    }

    /// Returns `false` if shutdown has already begun (caller must terminate and fail fast).
    /// Skips inserting if the process already exited before registration.
    func register(token: UInt64, process: Process) -> Bool {
        state.withLock { s in
            guard !s.isShutDown else { return false }
            if process.isRunning {
                s.processes[token] = process
            }
            return true
        }
    }

    func unregister(token: UInt64) {
        state.withLock { _ = $0.processes.removeValue(forKey: token) }
    }

    func terminateAll(gracePeriodMs: Int) {
        let snapshot = state.withLock { s -> [Process] in
            s.isShutDown = true
            let list = Array(s.processes.values)
            s.processes.removeAll()
            return list
        }
        guard !snapshot.isEmpty else { return }
        for process in snapshot where process.isRunning {
            process.terminate()
        }
        let deadline = ContinuousClock.now + .milliseconds(gracePeriodMs)
        while ContinuousClock.now < deadline {
            if !snapshot.contains(where: \.isRunning) { break }
            usleep(10_000)
        }
        for process in snapshot where process.isRunning {
            let pid = process.processIdentifier
            if pid > 0 {
                _ = Darwin.kill(pid, SIGKILL)
            }
        }
    }
}

/// Minimal subprocess environment allowlist: strips ambient secrets and `DYLD_*`/`LD_*` injectors,
/// normalizes UTF-8, and drops any value containing NUL bytes before `Process.run()`.
private let sanitizedEnvironment: [String: String] = {
    func clean(_ value: String) -> String? {
        let utf8 = String(decoding: value.utf8, as: UTF8.self)
        return utf8.contains("\0") ? nil : utf8
    }
    let inherited = ProcessInfo.processInfo.environment
    var env: [String: String] = [
        "HOME": clean(inherited["HOME"] ?? FileManager.default.homeDirectoryForCurrentUser.path)
            ?? FileManager.default.homeDirectoryForCurrentUser.path,
        "PATH": "/usr/bin:/bin",
    ]
    for key in ["TZ", "LANG", "FATFISH_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
        if let raw = inherited[key], !raw.isEmpty, let safe = clean(raw) {
            env[key] = safe
        }
    }
    return env
}()

private func setNonBlocking(_ fd: Int32) {
    let flags = fcntl(fd, F_GETFL)
    if flags >= 0 {
        _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK)
    }
}

private func pollSliceMs(until deadline: ContinuousClock.Instant) -> Int32 {
    let remaining = deadline - ContinuousClock.now
    let (sec, atto) = remaining.components
    if sec < 0 || (sec == 0 && atto <= 0) { return 0 }
    let ms = sec * 1000 + atto / 1_000_000_000_000_000
    return Int32(max(1, min(50, ms)))
}

/// One `fatfish` process with non-blocking pipes on its stdin and stdout. What it prints on stderr
/// is for a person at a terminal, and is dropped.
package final class Child {
    enum ExchangeOutcome {
        case completed(Data)
        case oversized
        case timedOut
        case cancelled
    }

    let process = Process()
    private let input: FileHandle
    private let output: FileHandle
    private let registry: ActiveChildRegistry
    private let registryToken: UInt64
    private let exited = DispatchGroup()
    private var inputClosed = false
    private var outputClosed = false
    private var finished = false
    private var pending = Data()

    fileprivate init(_ executable: URL, _ arguments: [String], registry: ActiveChildRegistry) throws(FatfishError) {
        try FatfishTransport.validateExecutable(executable)
        // Normalize UTF-8 and reject NUL bytes before Foundation bridges strings to C argv
        // (preventing uncaught ObjC NSInvalidArgumentException in `Process.run()`).
        var safeArgs: [String] = []
        safeArgs.reserveCapacity(arguments.count)
        for arg in arguments {
            let normalized = String(decoding: arg.utf8, as: UTF8.self)
            guard !normalized.contains("\0") else { throw .usage }
            safeArgs.append(normalized)
        }
        self.registry = registry
        let token = registry.allocateToken()
        self.registryToken = token
        let stdin = Pipe(), stdout = Pipe()
        process.executableURL = executable
        process.arguments = safeArgs
        process.currentDirectoryURL = URL(fileURLWithPath: "/")
        // The separate, optional helper has no use for journal directories,
        // CLI configuration or inherited shell state.
        process.environment = executable.lastPathComponent == "fatfish-interview"
            ? sanitizedEnvironment.filter { ["HOME", "PATH", "LANG"].contains($0.key) }
            : sanitizedEnvironment
        process.standardInput = stdin
        process.standardOutput = stdout
        process.standardError = FileHandle.nullDevice
        input = stdin.fileHandleForWriting
        output = stdout.fileHandleForReading
        // A write to a child that has left fails with EPIPE. It does not end this app with SIGPIPE.
        _ = fcntl(input.fileDescriptor, F_SETNOSIGPIPE, 1)
        setNonBlocking(input.fileDescriptor)
        setNonBlocking(output.fileDescriptor)
        guard !registry.isShutDown else {
            try? input.close()
            try? output.close()
            inputClosed = true
            outputClosed = true
            finished = true
            throw .busy
        }
        let exited = self.exited
        exited.enter()
        process.terminationHandler = { [registry, exited] _ in
            registry.unregister(token: token)
            exited.leave()
        }
        do {
            try process.run()
        } catch {
            process.terminationHandler = nil
            exited.leave()
            try? input.close()
            try? output.close()
            inputClosed = true
            outputClosed = true
            finished = true
            throw .notInstalled
        }
        if !registry.register(token: token, process: process) {
            finish(graceful: false)
            throw .busy
        }
    }

    deinit {
        if !finished {
            finish(graceful: true)
        }
    }

    package func closeInput() {
        guard !inputClosed else { return }
        inputClosed = true
        try? input.close()
    }

    private func closeOutput() {
        guard !outputClosed else { return }
        outputClosed = true
        try? output.close()
    }

    enum WriteOutcome {
        case completed
        case cancelledBeforeWrite
        case cancelledPartial
        case timedOut(wroteAny: Bool)
        case failed(wroteAny: Bool)
    }

    enum ReadLineOutcome {
        case line(Data)
        case cancelled
        case timedOut
        case oversized
        case eofOrError
    }

    private enum ReadChunkOutcome {
        case data(Data)
        case cancelled
        case timedOut
        case eofOrError
    }

    /// False when the child left, timed out, or was cancelled before taking all of `data`.
    package func write(_ data: Data, deadline: ContinuousClock.Instant, cancel: CancelFlag) -> Bool {
        if case .completed = writeDetailed(data, deadline: deadline, cancel: cancel) {
            return true
        }
        return false
    }

    /// Writes `data` to stdin, distinguishing pre-write cancellation from partial writes and pipe errors.
    func writeDetailed(_ data: Data, deadline: ContinuousClock.Instant, cancel: CancelFlag) -> WriteOutcome {
        guard !inputClosed else { return .failed(wroteAny: false) }
        let fd = input.fileDescriptor
        return data.withUnsafeBytes { bytes in
            guard let base = bytes.baseAddress else { return .completed }
            var sent = 0
            while sent < bytes.count {
                if cancel.isCancelled {
                    return sent == 0 ? .cancelledBeforeWrite : .cancelledPartial
                }
                if registry.isShutDown {
                    return .failed(wroteAny: sent > 0)
                }
                if ContinuousClock.now >= deadline {
                    return .timedOut(wroteAny: sent > 0)
                }
                let count = Darwin.write(fd, base + sent, bytes.count - sent)
                if count > 0 {
                    sent += count
                } else if count < 0 && errno == EINTR {
                    continue
                } else if count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) {
                    var pfd = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
                    let slice = pollSliceMs(until: deadline)
                    if slice <= 0 { return .timedOut(wroteAny: sent > 0) }
                    let ready = Darwin.poll(&pfd, 1, slice)
                    if ready < 0 && errno != EINTR { return .failed(wroteAny: sent > 0) }
                    if (pfd.revents & Int16(POLLERR | POLLHUP | POLLNVAL)) != 0 {
                        return .failed(wroteAny: sent > 0)
                    }
                } else {
                    return .failed(wroteAny: sent > 0)
                }
            }
            return .completed
        }
    }

    /// Multiplexes stdin writes and stdout reads via `poll()` so a >64 KiB payload can never
    /// deadlock both pipes.
    func exchange(stdin: Data?, maxReplyBytes: Int, deadline: ContinuousClock.Instant, cancel: CancelFlag) -> ExchangeOutcome {
        let stdinData = stdin ?? Data()
        var sent = 0
        if stdinData.isEmpty {
            closeInput()
        }
        var printed = Data()
        var chunk = [UInt8](repeating: 0, count: 65_536)
        defer { scrubBytes(&chunk) }
        let outFD = output.fileDescriptor

        while true {
            if cancel.isCancelled { return .cancelled }
            if ContinuousClock.now >= deadline { return .timedOut }

            var pfds: [pollfd] = [pollfd(fd: outFD, events: Int16(POLLIN), revents: 0)]
            let writing = !inputClosed && sent < stdinData.count
            if writing {
                pfds.append(pollfd(fd: input.fileDescriptor, events: Int16(POLLOUT), revents: 0))
            }

            let slice = pollSliceMs(until: deadline)
            if slice <= 0 { return .timedOut }
            let ready = pfds.withUnsafeMutableBufferPointer { buf in
                Darwin.poll(buf.baseAddress, nfds_t(buf.count), slice)
            }
            if ready < 0 {
                if errno == EINTR { continue }
                return .completed(printed)
            }
            if ready == 0 { continue }

            // Drain stdout whenever readable.
            let outEvents = pfds[0].revents
            if (outEvents & Int16(POLLIN | POLLHUP | POLLERR | POLLNVAL)) != 0 {
                var eof = false
                while true {
                    let count = Darwin.read(outFD, &chunk, chunk.count)
                    if count > 0 {
                        if printed.count + count > maxReplyBytes {
                            return .oversized
                        }
                        printed.append(contentsOf: chunk[..<count])
                    } else if count == 0 {
                        eof = true
                        break
                    } else if errno == EINTR {
                        continue
                    } else if errno == EAGAIN || errno == EWOULDBLOCK {
                        break
                    } else {
                        eof = true
                        break
                    }
                }
                if eof {
                    closeInput()
                    return .completed(printed)
                }
            }

            // Push stdin whenever writable.
            if writing, pfds.count > 1 {
                let inEvents = pfds[1].revents
                if (inEvents & Int16(POLLERR | POLLHUP | POLLNVAL)) != 0 {
                    closeInput()
                } else if (inEvents & Int16(POLLOUT)) != 0 {
                    let inFD = input.fileDescriptor
                    stdinData.withUnsafeBytes { bytes in
                        guard let base = bytes.baseAddress else { return }
                        while sent < bytes.count {
                            let count = Darwin.write(inFD, base + sent, bytes.count - sent)
                            if count > 0 {
                                sent += count
                            } else if count < 0 && errno == EINTR {
                                continue
                            } else if count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) {
                                break
                            } else {
                                closeInput()
                                break
                            }
                        }
                    }
                    if sent >= stdinData.count {
                        closeInput()
                    }
                }
            }
        }
    }

    /// Reads one non-blocking chunk from stdout within `deadline`, preserving EOF/timeout/cancel distinction.
    private func readChunkDetailed(deadline: ContinuousClock.Instant, cancel: CancelFlag?) -> ReadChunkOutcome {
        guard !outputClosed else { return .eofOrError }
        let fd = output.fileDescriptor
        var chunk = [UInt8](repeating: 0, count: 65_536)
        defer { scrubBytes(&chunk) }
        while true {
            if let cancel, cancel.isCancelled { return .cancelled }
            if registry.isShutDown { return .eofOrError }
            if ContinuousClock.now >= deadline { return .timedOut }
            let count = Darwin.read(fd, &chunk, chunk.count)
            if count > 0 { return .data(Data(chunk[..<count])) }
            if count == 0 { return .eofOrError }
            if errno == EINTR { continue }
            if errno == EAGAIN || errno == EWOULDBLOCK {
                var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                let slice = pollSliceMs(until: deadline)
                if slice <= 0 { return .timedOut }
                let ready = Darwin.poll(&pfd, 1, slice)
                if ready < 0 && errno != EINTR { return .eofOrError }
                continue
            }
            return .eofOrError
        }
    }

    /// Reads the next `\n`-delimited line without discarding buffered partial bytes on `.cancelled`
    /// so a caller can drain the rest of the reply after task cancellation without desynchronizing
    /// the child's stdout framing.
    func readLineDetailed(limit: Int, deadline: ContinuousClock.Instant, cancel: CancelFlag?) -> ReadLineOutcome {
        var scanned = pending.startIndex
        while true {
            if let newline = pending[scanned...].firstIndex(of: 0x0A) {
                let lineLength = pending.distance(from: pending.startIndex, to: newline)
                guard lineLength <= limit else {
                    scrubData(&pending)
                    pending = Data()
                    return .oversized
                }
                let line = Data(pending[pending.startIndex..<newline])
                pending.removeSubrange(pending.startIndex...newline)
                if pending.isEmpty { pending = Data() }
                return .line(line)
            }
            scanned = pending.endIndex
            guard pending.count <= limit else {
                scrubData(&pending)
                pending = Data()
                return .oversized
            }
            switch readChunkDetailed(deadline: deadline, cancel: cancel) {
            case .data(let chunk):
                pending.append(chunk)
            case .cancelled:
                return .cancelled
            case .timedOut:
                scrubData(&pending)
                pending = Data()
                return .timedOut
            case .eofOrError:
                scrubData(&pending)
                pending = Data()
                return .eofOrError
            }
        }
    }

    /// The next line the child prints, without its newline. Nil when the child closes its stdout
    /// first, times out, is cancelled, or when the line runs past `limit`.
    package func readLine(limit: Int, deadline: ContinuousClock.Instant, cancel: CancelFlag) -> Data? {
        switch readLineDetailed(limit: limit, deadline: deadline, cancel: cancel) {
        case .line(let data):
            return data
        case .cancelled:
            scrubData(&pending)
            pending = Data()
            return nil
        case .timedOut, .oversized, .eofOrError:
            return nil
        }
    }

    /// Closes both pipes, waits with bounded `SIGTERM` -> `SIGKILL` escalation, and returns exit
    /// status (or nil if terminated by signal).
    @discardableResult
    package func finish(graceful: Bool) -> Int32? {
        guard !finished else {
            return process.terminationReason == .exit ? process.terminationStatus : nil
        }
        finished = true
        closeInput()
        closeOutput()
        scrubData(&pending)
        pending = Data()

        let pid = process.processIdentifier
        if graceful {
            waitForExit(upToMs: 300)
        }
        if process.isRunning {
            process.terminate()
            waitForExit(upToMs: 300)
        }
        if process.isRunning, pid > 0 {
            _ = Darwin.kill(pid, SIGKILL)
        }
        registry.unregister(token: registryToken)
        process.waitUntilExit()
        return process.terminationReason == .exit ? process.terminationStatus : nil
    }

    private func waitForExit(upToMs: Int) {
        _ = exited.wait(timeout: .now() + .milliseconds(upToMs))
    }
}
