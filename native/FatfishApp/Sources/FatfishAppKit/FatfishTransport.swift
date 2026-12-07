import Darwin
import FatfishCore
import Foundation

/// The `fatfish` installed on this Mac, reached only by running it: one `fatfish rpc` child kept
/// open over anonymous pipes, and one run per request for what `rpc` doesn't carry or for a fatfish
/// that has no `rpc`. It never opens the key or the journal itself, and never a socket.
///
/// Its work blocks on a child, so it runs on a queue of its own, not on the shared pool.
public actor FatfishTransport: FatfishBackend {
    private let executable: URL
    private let maxReplyBytes: Int
    private let queue = DispatchSerialQueue(label: "org.fatfish.transport")
    private var child: Child?
    private var hasRPC = true
    private var answered = false

    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }

    /// `maxReplyBytes` is more than any reply the app asks for. A longer one is dropped, not buffered.
    public init(
        executable: URL = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".local/bin/fatfish"),
        maxReplyBytes: Int = 16 * 1024 * 1024
    ) {
        self.executable = executable
        self.maxReplyBytes = maxReplyBytes
    }

    public func rpc(_ line: Data, id: Int) throws(FatfishError) -> Data? {
        guard hasRPC else { return nil }
        var retried = false
        while true {
            // A child that left while idle is replaced before anything is sent.
            if child?.process.isRunning != true {
                stop()
                child = try Child(executable, ["rpc"])
            }
            let sent = child?.write(line) ?? false
            if sent, let reply = child?.readLine(limit: maxReplyBytes), RPCCodec.replyID(reply) == id {
                answered = true
                return reply
            }
            // The child is gone, or printed what answers nothing asked. A fatfish without `rpc`
            // prints a usage line and exits 64: from then on every request is a run of its own.
            if stop() == 64, !answered {
                hasRPC = false
                return nil
            }
            // A line the child never took in full was never run, so it goes to a new child once.
            // One it took may have been run: that is not sent twice.
            guard !sent, !retried else { throw .unreadable }
            retried = true
        }
    }

    public func run(_ arguments: [String], stdin: Data?) throws(FatfishError) -> Data {
        let child = try Child(executable, arguments)
        // fatfish reads all of its stdin before it prints, so writing first cannot fill both pipes.
        if let stdin { _ = child.write(stdin) }
        try? child.input.close()
        var printed = Data()
        while let chunk = child.read() {
            printed.append(chunk)
            guard printed.count <= maxReplyBytes else {
                child.finish()
                throw .unreadable
            }
        }
        child.finish()
        return printed
    }

    /// Ends the rpc child and says how it exited. Closing its stdin is how `fatfish rpc` is asked to leave.
    @discardableResult
    private func stop() -> Int32? {
        guard let child else { return nil }
        self.child = nil
        return child.finish()
    }
}

/// One `fatfish` process with pipes on its stdin and stdout. What it prints on stderr is a line
/// for a person at a terminal, and is dropped.
private final class Child {
    let process = Process()
    let input: FileHandle
    private let output: FileHandle
    private var pending = Data()

    init(_ executable: URL, _ arguments: [String]) throws(FatfishError) {
        let stdin = Pipe(), stdout = Pipe()
        process.executableURL = executable
        process.arguments = arguments
        process.standardInput = stdin
        process.standardOutput = stdout
        process.standardError = FileHandle.nullDevice
        input = stdin.fileHandleForWriting
        output = stdout.fileHandleForReading
        // A write to a child that has left fails with EPIPE. It does not end this app with SIGPIPE.
        _ = fcntl(input.fileDescriptor, F_SETNOSIGPIPE, 1)
        do {
            try process.run()
        } catch {
            throw .notInstalled
        }
    }

    /// Foundation keeps a running Process alive, and its pipes with it, so the child's stdin is
    /// closed here: that is its cue to leave.
    deinit { try? input.close() }

    /// False when the child left before taking all of `data`.
    func write(_ data: Data) -> Bool {
        data.withUnsafeBytes { bytes in
            var sent = 0
            while sent < bytes.count {
                let count = Darwin.write(input.fileDescriptor, bytes.baseAddress! + sent, bytes.count - sent)
                if count > 0 {
                    sent += count
                } else if errno != EINTR {
                    return false
                }
            }
            return true
        }
    }

    /// What the child printed next, or nil once it has closed its stdout.
    func read() -> Data? {
        var chunk = [UInt8](repeating: 0, count: 65_536)
        while true {
            let count = Darwin.read(output.fileDescriptor, &chunk, chunk.count)
            if count > 0 { return Data(chunk[..<count]) }
            if count == 0 || errno != EINTR { return nil }
        }
    }

    /// The next line the child prints, without its newline. Nil when the child closes its stdout
    /// first, or when the line runs past `limit`.
    func readLine(limit: Int) -> Data? {
        var scanned = 0
        while true {
            if let newline = pending[scanned...].firstIndex(of: 0x0A) {
                let line = Data(pending[..<newline])
                pending.removeSubrange(...newline)
                return line
            }
            scanned = pending.count
            guard scanned <= limit, let chunk = read() else { return nil }
            pending.append(chunk)
        }
    }

    /// Closes both pipes, waits for the child, and gives its exit status, or nil for a signal.
    @discardableResult
    func finish() -> Int32? {
        try? input.close()
        try? output.close()
        process.waitUntilExit()
        return process.terminationReason == .exit ? process.terminationStatus : nil
    }
}
