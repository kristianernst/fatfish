import FatfishAppKit
import FatfishCore
import Foundation

/// `fatfish onboard record --slug <slug>`, kept open for one capture: each message is one line
/// on its stdin, over an anonymous pipe. The child is FatfishTransport's, so it gets the same
/// bare environment and working directory, the same non-blocking writes with a deadline, and the
/// same end when the app quits. Nothing here opens hot.db, the key or a socket.
///
/// Its writes run on a queue of its own, never on the cooperative pool.
public actor OnboardPipeSession: OnboardRecorder {
    private let queue = DispatchSerialQueue(label: "org.fatfish.onboard.pipe")
    private let sendTimeout: Duration
    private var child: Child?
    /// Set once a partial/timed-out/cancelled write leaves stdin framed mid-line or stalled.
    private var pipeCorrupted = false

    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }

    /// `sendTimeout` is how long one line may wait on a recorder that has stopped reading.
    public init(transport: FatfishTransport, slug: String, sendTimeout: Duration = .seconds(5)) throws(FatfishError) {
        guard OnboardClient.isValidSlug(slug) else { throw .usage }
        self.sendTimeout = sendTimeout
        child = try transport.spawn(["onboard", "record", "--slug", slug, "--json"])
    }

    public func send(_ message: OnboardWireMessage) async -> OnboardSendResult {
        guard let child, !pipeCorrupted else { return .broken }
        guard let line = message.line() else { return .dropped }
        let cancel = CancelFlag()
        let timeout = sendTimeout
        let wrote = await withTaskCancellationHandler {
            child.write(line, deadline: .now + timeout, cancel: cancel)
        } onCancel: {
            cancel.cancel()
        }
        guard wrote else {
            pipeCorrupted = true
            child.closeInput()
            return .broken
        }
        return .sent
    }

    public func finish() async throws(FatfishError) -> OnboardRecordStats {
        guard let child else { throw .unreadable }
        self.child = nil
        let corrupted = pipeCorrupted
        pipeCorrupted = false
        if corrupted {
            child.closeInput()
            child.finish(graceful: false)
            throw .unreadable
        }
        let deadline = ContinuousClock.now + .seconds(10)
        let cancel = CancelFlag()
        let printed: Data? = await withTaskCancellationHandler {
            if let stop = OnboardWireMessage.stop(tsMs: nil).line() {
                _ = child.write(stop, deadline: deadline, cancel: cancel)
            }
            // The recorder prints what it counted once its stdin ends.
            child.closeInput()
            let output = child.readLine(limit: 64 * 1024, deadline: deadline, cancel: cancel)
            child.finish(graceful: output != nil && !cancel.isCancelled)
            return output
        } onCancel: {
            cancel.cancel()
        }
        guard let printed, !cancel.isCancelled else { throw .unreadable }
        return try OnboardRecordStats.read(printed)
    }
}
