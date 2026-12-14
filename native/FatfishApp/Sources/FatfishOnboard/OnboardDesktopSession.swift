import AppKit
import os

/// A successful stream start does not imply a usable desktop. The screen may be
/// locked while ScreenCaptureKit still reports success and the mic still has input.
/// Only an explicit Resume can clear an interruption, never a wake notification.
@MainActor
public final class OnboardDesktopSession {
    private let available: @MainActor () -> Bool
    private let onInterrupt: @MainActor () -> Void
    private var observers: [(NotificationCenter, any NSObjectProtocol)] = []
    // Close the gate on the posting thread. The UI can be waiting on that
    // thread, so delivering the pause must never require a synchronous hop.
    private enum State: Sendable { case open, pending, paused }
    private nonisolated let state = OSAllocatedUnfairLock(initialState: State.open)
    public var interrupted: Bool { state.withLock { $0 != .open } }

    public convenience init(onInterrupt: @escaping @MainActor () -> Void) {
        self.init(
            workspace: NSWorkspace.shared.notificationCenter,
            distributed: DistributedNotificationCenter.default(),
            available: Self.desktopAvailable,
            onInterrupt: onInterrupt
        )
    }

    init(
        workspace: NotificationCenter, distributed: NotificationCenter,
        available: @escaping @MainActor () -> Bool, onInterrupt: @escaping @MainActor () -> Void
    ) {
        self.available = available
        self.onInterrupt = onInterrupt
        for name in [NSWorkspace.willSleepNotification, NSWorkspace.screensDidSleepNotification, NSWorkspace.sessionDidResignActiveNotification] {
            observe(name, in: workspace)
        }
        observe(Notification.Name("com.apple.screenIsLocked"), in: distributed)
    }

    isolated deinit {
        for (center, observer) in observers { center.removeObserver(observer) }
    }

    /// Check only on a user action or when completing an asynchronous start.
    public func check() -> Bool {
        guard !interrupted else { return false }
        guard available() else {
            interrupt()
            return false
        }
        return !interrupted
    }

    public func resume() -> Bool {
        guard available() else {
            interrupt()
            return false
        }
        return state.withLock { value in
            guard value != .pending else { return false }
            value = .open
            return true
        }
    }

    private func observe(_ name: Notification.Name, in center: NotificationCenter) {
        let token = center.addObserver(forName: name, object: nil, queue: nil) { [weak self] _ in
            if Thread.isMainThread {
                MainActor.assumeIsolated { self?.interrupt() }
            } else {
                self?.queueInterruption()
            }
        }
        observers.append((center, token))
    }

    private nonisolated func queueInterruption() {
        let queued = state.withLock { value in
            guard value == .open else { return false }
            value = .pending
            return true
        }
        guard queued else { return }
        DispatchQueue.main.async { [weak self] in self?.interrupt(queued: true) }
    }

    private func interrupt(queued: Bool = false) {
        let changed = state.withLock { value in
            // A synchronous notification may already have delivered this
            // pause and the person may have resumed before this block ran.
            guard value != .paused, !queued || value == .pending else { return false }
            value = .paused
            return true
        }
        if changed { onInterrupt() }
    }

    private static func desktopAvailable() -> Bool {
        guard let session = CGSessionCopyCurrentDictionary() as? [String: Any],
            session[kCGSessionOnConsoleKey as String] as? Bool == true,
            session["CGSSessionScreenIsLocked"] as? Bool != true
        else { return false }
        let display = CGMainDisplayID()
        return CGDisplayIsActive(display) != 0 && CGDisplayIsAsleep(display) == 0
    }
}
