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

    private init(transport: FatfishTransport, draft: OnboardLink) throws(FatfishError) {
        sendTimeout = .seconds(5)
        child = try transport.spawn(["onboard", "record", "--slug", draft.slug, "--session-id", draft.sessionID, "--desktop", "--json"])
    }

    /// The caller keeps every input gate closed until this pipe has been approved.
    public static func open(transport: FatfishTransport, draft: OnboardLink) async throws(FatfishError) -> (OnboardPipeSession, Int, String?) {
        let pipe = try OnboardPipeSession(transport: transport, draft: draft)
        let approval = try await pipe.waitForConsent(to: draft)
        return (pipe, approval.remainingSecs, approval.terminalSession)
    }

    private struct Approval: Decodable {
        let sessionUuid: String
        let remainingSecs: Int
        let terminalSession: String?
    }

    private func waitForConsent(to draft: OnboardLink) async throws(FatfishError) -> Approval {
        guard let child else { throw .unreadable }
        var approved = false
        defer {
            if !approved {
                self.child = nil
                child.finish(graceful: false)
            }
        }
        let cancel = CancelFlag()
        let response = await withTaskCancellationHandler {
            child.readLine(limit: 4096, deadline: .now + .seconds(70), cancel: cancel)
        } onCancel: { cancel.cancel() }
        guard let response, !cancel.isCancelled else { throw .unreadable }
        let grant = try RPCCodec.result(Approval.self, stdout: response)
        guard grant.sessionUuid == draft.sessionID, (1...7200).contains(grant.remainingSecs) else { throw .unreadable }
        approved = true
        return grant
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
