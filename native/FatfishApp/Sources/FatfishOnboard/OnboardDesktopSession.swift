import AppKit

/// A successful stream start does not imply a usable desktop. The screen may be
/// locked while ScreenCaptureKit still reports success and the mic still has input.
/// Only an explicit Resume can clear an interruption, never a wake notification.
@MainActor
public final class OnboardDesktopSession {
    private let available: @MainActor () -> Bool
    private let onInterrupt: @MainActor () -> Void
    private var observers: [(NotificationCenter, any NSObjectProtocol)] = []
    public private(set) var interrupted = false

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
        return true
    }

    public func resume() -> Bool {
        guard available() else {
            interrupt()
            return false
        }
        interrupted = false
        return true
    }

    private func observe(_ name: Notification.Name, in center: NotificationCenter) {
        let token = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.interrupt() }
        }
        observers.append((center, token))
    }

    private func interrupt() {
        guard !interrupted else { return }
        interrupted = true
        onInterrupt()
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
