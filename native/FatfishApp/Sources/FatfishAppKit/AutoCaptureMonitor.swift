import AppKit
import CoreGraphics
import FatfishCore
import Foundation

/// Calm, opt-in macOS window auto-capture monitor.
///
/// Observes active app switches (`NSWorkspace.didActivateApplicationNotification`), display sleep,
/// and screen lock events, settling briefly before evaluating `AutoCaptureGateState` so rapid
/// `⌘Tab` hops, idle screens, locked screens, password managers, private windows, and unchanged
/// tabs never spam captures or waste battery.
///
/// Strictly off by default; callers start it only when the user explicitly opts in AND the
/// `window` source is enabled with Accessibility permission granted.
@MainActor
public final class AutoCaptureMonitor {
    public struct Context: Sendable {
        public let windowSourceOn: Bool
        public let autoCaptureEnabled: Bool
        public let onboardRecording: Bool
        public let pausedUntil: Date?
        public let userExcludedApps: Set<String>

        public init(
            windowSourceOn: Bool,
            autoCaptureEnabled: Bool,
            onboardRecording: Bool,
            pausedUntil: Date? = nil,
            userExcludedApps: Set<String> = []
        ) {
            self.windowSourceOn = windowSourceOn
            self.autoCaptureEnabled = autoCaptureEnabled
            self.onboardRecording = onboardRecording
            self.pausedUntil = pausedUntil
            self.userExcludedApps = userExcludedApps
        }
    }

    private let policy: AutoCapturePolicy
    private let readContext: @MainActor () -> Context
    private let onCapture: @MainActor () async -> CaptureOutcome?

    private var gateState: AutoCaptureGateState
    private var isRunning = false
    private var isScreenLocked = false
    private var isDisplayAsleep = false
    private var activateObserver: (any NSObjectProtocol)?
    private var sleepObserver: (any NSObjectProtocol)?
    private var wakeObserver: (any NSObjectProtocol)?
    private var lockObserver: (any NSObjectProtocol)?
    private var unlockObserver: (any NSObjectProtocol)?
    private var dwellTask: Task<Void, Never>?
    private var pollTask: Task<Void, Never>?

    public init(
        policy: AutoCapturePolicy = .default,
        readContext: @escaping @MainActor () -> Context,
        onCapture: @escaping @MainActor () async -> CaptureOutcome?
    ) {
        self.policy = policy
        self.readContext = readContext
        self.onCapture = onCapture
        self.gateState = AutoCaptureGateState(policy: policy)
    }

    isolated deinit {
        stop()
    }

    public func start() {
        guard !isRunning else { return }
        isRunning = true

        let ws = NSWorkspace.shared.notificationCenter
        activateObserver = ws.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.scheduleDwellCheck()
            }
        }
        sleepObserver = ws.addObserver(
            forName: NSWorkspace.screensDidSleepNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.isDisplayAsleep = true
                self?.dwellTask?.cancel()
            }
        }
        wakeObserver = ws.addObserver(
            forName: NSWorkspace.screensDidWakeNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.isDisplayAsleep = false
                self?.scheduleDwellCheck()
            }
        }

        let dnc = DistributedNotificationCenter.default()
        lockObserver = dnc.addObserver(
            forName: Notification.Name("com.apple.screenIsLocked"),
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.isScreenLocked = true
                self?.dwellTask?.cancel()
            }
        }
        unlockObserver = dnc.addObserver(
            forName: Notification.Name("com.apple.screenIsUnlocked"),
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.isScreenLocked = false
                self?.scheduleDwellCheck()
            }
        }

        let pollSeconds = max(5.0, policy.pollIntervalSeconds)
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(pollSeconds))
                guard let self, !Task.isCancelled else { break }
                await self.evaluateAndCaptureIfNeeded()
            }
        }
        scheduleDwellCheck()
    }

    public func stop() {
        guard isRunning else { return }
        isRunning = false
        dwellTask?.cancel()
        dwellTask = nil
        pollTask?.cancel()
        pollTask = nil
        let ws = NSWorkspace.shared.notificationCenter
        if let activateObserver { ws.removeObserver(activateObserver); self.activateObserver = nil }
        if let sleepObserver { ws.removeObserver(sleepObserver); self.sleepObserver = nil }
        if let wakeObserver { ws.removeObserver(wakeObserver); self.wakeObserver = nil }
        let dnc = DistributedNotificationCenter.default()
        if let lockObserver { dnc.removeObserver(lockObserver); self.lockObserver = nil }
        if let unlockObserver { dnc.removeObserver(unlockObserver); self.unlockObserver = nil }
        gateState.reset()
    }

    /// Lets manual hotkey captures update the auto-capture cooldown so we never immediately
    /// re-capture a window the user just captured by hand.
    public func noteManualCapture(bundleID: String?, appName: String, windowTitle: String, at now: Date = .now) {
        gateState.recordCaptured(
            AutoCaptureCandidate(bundleID: bundleID, appName: appName, windowTitle: windowTitle),
            at: now
        )
    }

    private func scheduleDwellCheck() {
        guard isRunning else { return }
        dwellTask?.cancel()
        let dwell = max(0.5, policy.dwellSeconds)
        dwellTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(dwell))
            guard let self, !Task.isCancelled else { return }
            await self.evaluateAndCaptureIfNeeded()
        }
    }

    private func evaluateAndCaptureIfNeeded() async {
        guard isRunning, !isScreenLocked, !isDisplayAsleep else { return }
        let context = readContext()
        guard context.autoCaptureEnabled, context.windowSourceOn, !context.onboardRecording else { return }
        if let pausedUntil = context.pausedUntil, Date() < pausedUntil {
            return
        }

        guard let candidate = await WindowCaptureBridge.peekFrontWindowCandidate() else { return }
        let idle = Self.systemIdleSeconds()
        let now = Date()
        let decision = gateState.evaluate(
            candidate: candidate,
            now: now,
            idleSeconds: idle,
            screenLocked: isScreenLocked || isDisplayAsleep,
            windowSourceOn: context.windowSourceOn,
            autoCaptureEnabled: context.autoCaptureEnabled,
            onboardRecording: context.onboardRecording,
            userExcludedApps: context.userExcludedApps,
            pausedUntil: context.pausedUntil
        )
        guard decision == .capture else { return }

        guard let outcome = await onCapture() else { return }
        let finishedAt = Date()
        switch outcome {
        case .saved:
            gateState.recordCaptured(candidate, at: finishedAt)
        case .excludedApp, .looksLikeSecret, .emptyWindow, .failed:
            gateState.recordRefused(candidate, at: finishedAt)
        case .captureOff, .capturePaused, .permissionNeeded, .notInstalled:
            break
        }
    }

    private static func systemIdleSeconds() -> TimeInterval {
        let anyEvent = CGEventType(rawValue: ~0) ?? .null
        let seconds = CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: anyEvent)
        return seconds.isFinite && seconds >= 0 ? seconds : 0
    }
}
