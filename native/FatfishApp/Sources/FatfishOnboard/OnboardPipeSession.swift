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

    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }

    /// `sendTimeout` is how long one line may wait on a recorder that has stopped reading.
    public init(transport: FatfishTransport, slug: String, sendTimeout: Duration = .seconds(5)) throws(FatfishError) {
        guard OnboardClient.isValidSlug(slug) else { throw .usage }
        self.sendTimeout = sendTimeout
        child = try transport.spawn(["onboard", "record", "--slug", slug, "--json"])
    }

    public func send(_ message: OnboardWireMessage) -> Bool {
        guard let child, let line = message.line() else { return false }
        return child.write(line, deadline: .now + sendTimeout, cancel: CancelFlag())
    }

    public func finish() throws(FatfishError) -> OnboardRecordStats {
        guard let child else { throw .unreadable }
        self.child = nil
        let deadline = ContinuousClock.now + .seconds(10)
        let cancel = CancelFlag()
        if let stop = OnboardWireMessage.stop(tsMs: nil).line() {
            _ = child.write(stop, deadline: deadline, cancel: cancel)
        }
        // The recorder prints what it counted once its stdin ends.
        child.closeInput()
        let printed = child.readLine(limit: 64 * 1024, deadline: deadline, cancel: cancel)
        child.finish(graceful: printed != nil)
        guard let printed else { throw .unreadable }
        return try OnboardRecordStats.read(printed)
    }
}
