import AppKit
import ApplicationServices
import FatfishAppKit
import FatfishCore
import Synchronization

/// What the pointer and the focus do during an `/onboard` capture: clicks, where the pointer rests,
/// and which window is in front. It decides the ShareGate each time the front app, its window or
/// its focus changes — including while `fatfish.app` itself is frontmost next to shared windows.
///
/// It never sees a key. `eventMask` is the only mask an event monitor is installed with, and it
/// holds mouse events alone. Accessibility supplies focus, window titles and the role and
/// short title of a clicked control in the share. Field values are never requested.
@MainActor
public final class OnboardInteractionMonitor {
    /// Mouse buttons and movement. No key event, no flags: nothing typed is ever monitored.
    public nonisolated static let eventMask: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .mouseMoved]
    /// How long the pointer rests before it counts as pointing at something.
    public nonisolated static let dwell = Duration.milliseconds(800)
    /// Maximum age of a click held during a transient `.gatePending` AX verification.
    private nonisolated static let maxDeferredClickAge = Duration.milliseconds(650)
    /// Bound on direct window children inspected for attached `AXSheet` prompts.
    private nonisolated static let maxInspectedWindowChildren = 64

    public enum Signal: Hashable, Sendable {
        /// Global screen points, origin at the top left.
        case click(at: CGPoint, right: Bool, count: Int, tsMs: Int64, windowTitle: String?, windowNumber: Int?)
        case dwell(at: CGPoint)
        /// A shareable window came to the front.
        case focus
        /// Gate evaluation is in flight (e.g. during an app switch): hold capture closed until resolved.
        case gatePending
        /// What is in front (or shared) may, or may no longer, be captured.
        case gate(ShareGate)
    }

    package struct OwnWindowDescriptor: Equatable, Sendable {
        package let frame: CGRect
        package let isVisible: Bool
        package let ignoresMouseEvents: Bool
        package let number: Int

        package init(frame: CGRect, isVisible: Bool, ignoresMouseEvents: Bool, number: Int = 0) {
            self.number = number
            self.frame = frame
            self.isVisible = isVisible
            self.ignoresMouseEvents = ignoresMouseEvents
        }
    }

    private struct TargetSnapshot: Sendable {
        let pid: pid_t
        let identity: AppIdentity
    }

    private struct BrowserSnapshot: Sendable {
        let pid: pid_t
        let bundleID: String
        let name: String
    }

    private struct SharedSnapshots: Sendable {
        let targets: [TargetSnapshot]
        let browsers: [BrowserSnapshot]
    }

    private struct FocusSnapshot: Sendable {
        let secure: Bool
        let windowTitle: String?
        let windowFrame: CGRect?
        let sheetBlock: ShareGate?
    }

    private struct DeferredClick {
        let signal: Signal
        let source: AppIdentity
        let atTime: ContinuousClock.Instant
    }

    /// Browsers shared whole. A private window of one is in the frame even behind another window,
    /// so while one is open nothing is captured.
    public var sharedBrowsers: Set<String> = []
    /// All shared bundle IDs, checked even while `fatfish.app` itself is frontmost.
    public var sharedBundleIDs: Set<String> = []
    /// Specific shared target PID for one-click window share.
    public var sharedTargetPID: pid_t?
    public private(set) var gate = ShareGate.open
    /// False until the first AX check has resolved.
    public private(set) var hasEvaluatedGate = false
    private var checkingFocus = false
    /// Hold frames and the stop-time privacy check through queued system notifications too.
    public var isGatePending: Bool {
        checkingFocus || (!isPaused && notifications.pending.withLock { $0 > 0 })
    }
    /// Last observed Accessibility trust state (updated on notifications and every gate check).
    public private(set) var isAccessibilityTrusted = true
    /// True while capture is paused and monitor AX/pointer work is suspended.
    public private(set) var isPaused = false
    /// Fail-closed capture permission: true only once evaluated, not pending, not paused, and gate is open.
    public var isCaptureAllowed: Bool { !isPaused && hasEvaluatedGate && !isGatePending && gate.isOpen }
    /// The app in front, and its window's title when Accessibility could read it.
    public private(set) var front: (app: AppIdentity, windowTitle: String?) = (AppIdentity(name: ""), nil)

    private let emit: @MainActor (Signal) -> Void
    private let workspaceCenter: NotificationCenter
    private let distributedCenter: NotificationCenter
    private let checkAccessibilityTrusted: @MainActor () -> Bool
    private let trustRecheckDelays: [Duration]
    private let evaluateOverride: (@MainActor (_ reobserve: Bool) -> Void)?
    private let installGlobalEventMonitor: Bool
    private let axQueue = DispatchQueue(label: "org.fatfish.onboard.ax", qos: .userInitiated)
    private nonisolated let latestGeneration = Mutex(0)
    private nonisolated let manualAXPIDs = Mutex<Set<pid_t>>([])
    private nonisolated let probingControl = Mutex(false)
    private var isStarted = false
    private var isPointerPaused = false
    private var mouseMonitor: Any?
    private final class NotificationSession: Sendable {
        let pending = Mutex(0)
    }
    private var notifications = NotificationSession()
    private var notificationObservers: [(NotificationCenter, any NSObjectProtocol)] = []
    private var accessibilityRecheckTask: Task<Void, Never>?
    private var observersByPID: [pid_t: AXObserver] = [:]
    private var cachedSharedSnapshots: SharedSnapshots?
    private var coalescedEvalScheduled = false
    private var coalescedEvalToken: UInt64 = 0
    private var lastMove = ContinuousClock.now
    private var dwellTask: Task<Void, Never>?
    private var deferredClicks: [DeferredClick] = []
    private var generation = 0

    public init(emit: @escaping @MainActor (Signal) -> Void) {
        self.emit = emit
        self.workspaceCenter = NSWorkspace.shared.notificationCenter
        self.distributedCenter = DistributedNotificationCenter.default()
        self.checkAccessibilityTrusted = { AXIsProcessTrusted() }
        self.trustRecheckDelays = [.milliseconds(250), .milliseconds(750)]
        self.evaluateOverride = nil
        self.installGlobalEventMonitor = true
    }

    package init(
        workspace: NotificationCenter,
        distributed: NotificationCenter,
        isAccessibilityTrusted: @escaping @MainActor () -> Bool,
        trustRecheckDelays: [Duration] = [.milliseconds(20), .milliseconds(60)],
        evaluateOverride: (@MainActor (_ reobserve: Bool) -> Void)? = nil,
        emit: @escaping @MainActor (Signal) -> Void
    ) {
        self.emit = emit
        self.workspaceCenter = workspace
        self.distributedCenter = distributed
        self.checkAccessibilityTrusted = isAccessibilityTrusted
        self.trustRecheckDelays = trustRecheckDelays
        self.evaluateOverride = evaluateOverride
        self.installGlobalEventMonitor = false
    }

    // The Accessibility observers hold this object unretained.
    isolated deinit { stop() }

    public func start() {
        guard !isStarted else { return }
        isStarted = true
        isPaused = false
        isPointerPaused = false
        hasEvaluatedGate = false
        checkingFocus = true
        isAccessibilityTrusted = checkAccessibilityTrusted()
        cachedSharedSnapshots = nil
        deferredClicks.removeAll(keepingCapacity: true)
        if installGlobalEventMonitor, !sharedBundleIDs.isEmpty || sharedTargetPID != nil {
            mouseMonitor = NSEvent.addGlobalMonitorForEvents(matching: Self.eventMask) { [weak self] event in
                // AppKit delivers a monitored event on the main thread. Avoid CGEvent Mach IPC on mouseMoved.
                MainActor.assumeIsolated { self?.pointer(event) }
            }
        }
        observe(NSWorkspace.didActivateApplicationNotification, in: workspaceCenter) { monitor, _ in
            monitor.frontChanged()
        }
        observe(NSWorkspace.didUnhideApplicationNotification, in: workspaceCenter) { monitor, app in
            monitor.applicationUnhidden(app)
        }
        observe(NSWorkspace.didLaunchApplicationNotification, in: workspaceCenter) { monitor, app in
            monitor.applicationLaunched(app)
        }
        observe(NSWorkspace.didTerminateApplicationNotification, in: workspaceCenter) { monitor, app in
            monitor.applicationTerminated(app)
        }
        observe(PermissionProbe.accessibilityNotificationName, in: distributedCenter) { monitor, _ in
            monitor.handleAccessibilityNotification()
        }
        frontChanged()
    }

    /// NotificationCenter can synchronously wait for a specified operation queue. A service
    /// posting from a worker must be able to return while the main thread waits for that service.
    /// Hold capture closed until the main thread has handled all posts from this session.
    private func observe(
        _ name: Notification.Name, in center: NotificationCenter,
        handle: @escaping @MainActor @Sendable (OnboardInteractionMonitor, NSRunningApplication?) -> Void
    ) {
        let token = center.addObserver(forName: name, object: nil, queue: nil) { [weak self, notifications] note in
            let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            if Thread.isMainThread {
                MainActor.assumeIsolated {
                    guard let self, self.notifications === notifications else { return }
                    handle(self, app)
                }
            } else {
                notifications.pending.withLock { $0 += 1 }
                DispatchQueue.main.async { [weak self] in
                    notifications.pending.withLock { $0 -= 1 }
                    guard let self, self.notifications === notifications else { return }
                    handle(self, app)
                    // A previously started AX decision may have finished while the post was queued.
                    // Resume held work only after the last post and any new check have cleared.
                    if self.isCaptureAllowed { self.emit(.gate(.open)) }
                }
            }
        }
        notificationObservers.append((center, token))
    }

    public func stop() {
        isStarted = false
        isPaused = false
        isPointerPaused = false
        if let mouseMonitor { NSEvent.removeMonitor(mouseMonitor) }
        mouseMonitor = nil
        notifications = NotificationSession()
        for (center, observer) in notificationObservers { center.removeObserver(observer) }
        notificationObservers.removeAll()
        accessibilityRecheckTask?.cancel()
        accessibilityRecheckTask = nil
        cachedSharedSnapshots = nil
        coalescedEvalScheduled = false
        coalescedEvalToken &+= 1
        deferredClicks.removeAll(keepingCapacity: true)
        cancelDwell()
        unobserve()
        manualAXPIDs.withLock { $0.removeAll() }
        hasEvaluatedGate = false
        checkingFocus = false
        bumpGeneration()
    }

    /// Suspends or resumes pointer and Accessibility monitoring while capture is paused, avoiding
    /// idle AX IPC and spurious pause-time taints while enforcing a fresh fail-closed check on resume.
    public func setPaused(_ paused: Bool) {
        guard isStarted, isPaused != paused else { return }
        isPaused = paused
        isPointerPaused = paused
        coalescedEvalScheduled = false
        coalescedEvalToken &+= 1
        deferredClicks.removeAll(keepingCapacity: true)
        cancelDwell()
        if paused {
            unobserve()
            cachedSharedSnapshots = nil
            hasEvaluatedGate = false
            checkingFocus = false
            _ = bumpGeneration()
        } else {
            hasEvaluatedGate = false
            checkingFocus = true
            isAccessibilityTrusted = checkAccessibilityTrusted()
            cachedSharedSnapshots = nil
            frontChanged()
        }
    }

    /// Suppresses pointer/dwell callbacks without suspending Accessibility privacy monitoring
    /// (used briefly while a post-pause speech lookback window finishes draining).
    public func setPointerPaused(_ paused: Bool) {
        isPointerPaused = paused
        if paused {
            cancelDwell()
            deferredClicks.removeAll(keepingCapacity: true)
        }
    }

    /// Immediately re-evaluates Accessibility trust (failing closed on revocation and
    /// re-observing + reopening automatically on regrant without disrupting steady trusted capture).
    public func recheckAccessibility() {
        guard isStarted else { return }
        let trusted = checkAccessibilityTrusted()
        if !trusted {
            let wasTrusted = isAccessibilityTrusted
            isAccessibilityTrusted = false
            guard !isPaused else { return }
            if wasTrusted || !hasEvaluatedGate || gate.isOpen || isGatePending {
                unobserve()
                manualAXPIDs.withLock { $0.removeAll() }
                cachedSharedSnapshots = nil
                coalescedEvalScheduled = false
                coalescedEvalToken &+= 1
                _ = bumpGeneration()
                applyGate(.blocked(.secureField, app: front.app.name), moved: false)
            }
        } else {
            let wasUntrusted = !isAccessibilityTrusted
            isAccessibilityTrusted = true
            if wasUntrusted && !isPaused {
                cachedSharedSnapshots = nil
                evaluateFront(reobserve: true)
            }
        }
    }

    private func handleAccessibilityNotification() {
        guard isStarted else { return }
        recheckAccessibility()
        accessibilityRecheckTask?.cancel()
        let delays = trustRecheckDelays
        accessibilityRecheckTask = Task { [weak self] in
            for delay in delays {
                try? await Task.sleep(for: delay)
                guard let self, !Task.isCancelled, self.isStarted else { return }
                self.recheckAccessibility()
            }
            self?.accessibilityRecheckTask = nil
        }
    }

    @discardableResult
    private func bumpGeneration() -> Int {
        generation += 1
        let next = generation
        latestGeneration.withLock { $0 = next }
        return next
    }

    private func cancelDwell() {
        dwellTask?.cancel()
        dwellTask = nil
    }

    private func isRelevantApplication(_ app: NSRunningApplication) -> Bool {
        guard app.processIdentifier != getpid() else { return false }
        let bundle = app.bundleIdentifier
        let name = app.localizedName ?? ""
        return WindowExclusion.isExcludedApp(bundleID: bundle, appName: name)
            || app.processIdentifier == sharedTargetPID
            || bundle.map { sharedBundleIDs.contains($0) || sharedBrowsers.contains($0) } == true
    }

    private func applicationUnhidden(_ app: NSRunningApplication?) {
        guard isStarted, !isPaused, let app, isRelevantApplication(app) else { return }
        cachedSharedSnapshots = nil
        evaluateFront(reobserve: true)
    }

    private func applicationLaunched(_ app: NSRunningApplication?) {
        guard isStarted, let app, isRelevantApplication(app) else { return }
        cachedSharedSnapshots = nil
        guard !isPaused else { return }
        evaluateFront(reobserve: true)
    }

    private func applicationTerminated(_ app: NSRunningApplication?) {
        guard isStarted, let app else { return }
        let pid = app.processIdentifier
        removeObserver(for: pid)
        manualAXPIDs.withLock { _ = $0.remove(pid) }
        if isRelevantApplication(app) {
            cachedSharedSnapshots = nil
        }
    }

    /// True if `cocoaPoint` lands inside one of Fatfish's own visible interactive windows
    /// (Orb HUD, NoteCapsule, NotesSheet, or main window), ignoring mouse-transparent overlays
    /// such as `OnboardEdgeGlowPanel`.
    package nonisolated static func isPointInOwnInteractiveWindow(
        _ cocoaPoint: CGPoint,
        windows: [OwnWindowDescriptor],
        target: Int? = nil
    ) -> Bool {
        guard cocoaPoint.x.isFinite, cocoaPoint.y.isFinite else { return false }
        // An app behind the shared window or the transparent margin around
        // the orb may overlap this point without receiving the event.
        return windows.contains { window in
            (target == nil || window.number == target) && window.isVisible && !window.ignoresMouseEvents
                && window.frame.contains(cocoaPoint)
        }
    }

    private static func ownWindowDescriptors() -> [OwnWindowDescriptor] {
        NSApp.windows.map {
            OwnWindowDescriptor(frame: $0.frame, isVisible: $0.isVisible, ignoresMouseEvents: $0.ignoresMouseEvents, number: $0.windowNumber)
        }
    }

    private static func primaryScreenHeight() -> CGFloat {
        NSScreen.screens.first?.frame.height ?? 0
    }

    private static func resolveCGPoint(for event: NSEvent) -> (cg: CGPoint, cocoa: CGPoint)? {
        let cocoa = event.locationInWindow
        if let cgLoc = event.cgEvent?.location, cgLoc.x.isFinite, cgLoc.y.isFinite {
            return (cgLoc, cocoa)
        }
        if let converted = OnboardFrameGeometry.screenPointFromCocoa(cocoa, primaryScreenHeight: primaryScreenHeight()) {
            return (converted, cocoa)
        }
        return nil
    }

    private static func resolveCurrentCGPoint() -> (cg: CGPoint, cocoa: CGPoint)? {
        let cocoa = NSEvent.mouseLocation
        if let converted = OnboardFrameGeometry.screenPointFromCocoa(cocoa, primaryScreenHeight: primaryScreenHeight()) {
            return (converted, cocoa)
        }
        if let cgLoc = CGEvent(source: nil)?.location, cgLoc.x.isFinite, cgLoc.y.isFinite {
            return (cgLoc, cocoa)
        }
        return nil
    }

    /// Resolves the app identity and window title to associate with a click deferred during `.gatePending`.
    /// When the frontmost app has just switched (e.g. clicking directly from fatfish into a shared window),
    /// bind to the newly activated app and omit the stale previous app's title so the click replays cleanly
    /// once AX approves the new app.
    package nonisolated static func resolveDeferredClickContext(
        frontApp: AppIdentity,
        frontWindowTitle: String?,
        activeApp: AppIdentity?
    ) -> (source: AppIdentity, windowTitle: String?) {
        if let activeApp {
            return (activeApp, activeApp == frontApp ? frontWindowTitle : nil)
        }
        return (frontApp, frontWindowTitle)
    }

    private func pointer(_ event: NSEvent) {
        guard isStarted, !isPaused, !isPointerPaused else { return }
        let type = event.type
        switch type {
        case .leftMouseDown, .rightMouseDown:
            cancelDwell()
            let right = type == .rightMouseDown
            guard let resolved = Self.resolveCGPoint(for: event) else { return }
            guard !Self.isPointInOwnInteractiveWindow(resolved.cocoa, windows: Self.ownWindowDescriptors(), target: event.windowNumber) else {
                return
            }
            guard let tsMs = OnboardSampleTiming.timestamp(
                wallMs: Int64(Date.now.timeIntervalSince1970 * 1000),
                hostSeconds: ProcessInfo.processInfo.systemUptime, sampleSeconds: event.timestamp
            ) else { return }
            if isCaptureAllowed {
                let signal = Signal.click(
                    at: resolved.cg, right: right, count: max(1, min(3, event.clickCount)),
                    tsMs: tsMs, windowTitle: front.windowTitle, windowNumber: event.windowNumber
                )
                emit(signal)
            } else if hasEvaluatedGate && gate.isOpen && isGatePending {
                let activeApp: AppIdentity? = if let active = NSWorkspace.shared.frontmostApplication,
                    active.processIdentifier != getpid()
                {
                    AppIdentity(name: active.localizedName ?? "", bundleID: active.bundleIdentifier)
                } else {
                    nil
                }
                let context = Self.resolveDeferredClickContext(
                    frontApp: front.app,
                    frontWindowTitle: front.windowTitle,
                    activeApp: activeApp
                )
                let signal = Signal.click(
                    at: resolved.cg, right: right, count: max(1, min(3, event.clickCount)),
                    tsMs: tsMs, windowTitle: context.windowTitle, windowNumber: nil
                )
                // App activation clears stale clicks from older apps; keep clicks targeting the
                // current or newly-activated app through its pending AX check.
                if deferredClicks.count == 3 { deferredClicks.removeFirst() }
                deferredClicks.append(DeferredClick(signal: signal, source: context.source, atTime: .now))
            }
        case .mouseMoved:
            guard isCaptureAllowed else { return }
            lastMove = .now
            guard dwellTask == nil else { return }
            dwellTask = Task { [weak self] in
                // One timer at a time: it sleeps out whatever is left of the rest, then looks again.
                while let self, !Task.isCancelled {
                    let rested = ContinuousClock.now - self.lastMove
                    if rested >= Self.dwell { break }
                    try? await Task.sleep(for: Self.dwell - rested)
                }
                guard let self, !Task.isCancelled else { return }
                self.dwellTask = nil
                guard self.isCaptureAllowed, !self.isPointerPaused, let resolved = Self.resolveCurrentCGPoint() else { return }
                let target = NSWindow.windowNumber(at: resolved.cocoa, belowWindowWithWindowNumber: 0)
                guard !Self.isPointInOwnInteractiveWindow(resolved.cocoa, windows: Self.ownWindowDescriptors(), target: target) else {
                    return
                }
                self.emit(.dwell(at: resolved.cg))
            }
        default:
            break
        }
    }

    /// Another app (or `fatfish.app` itself) came to the front: watch focus and decide the gate.
    private func frontChanged() {
        guard isStarted, !isPaused else { return }
        coalescedEvalScheduled = false
        coalescedEvalToken &+= 1
        cachedSharedSnapshots = nil
        cancelDwell()
        deferredClicks.removeAll(keepingCapacity: true)
        checkingFocus = true
        emit(.gatePending)
        evaluateFront(reobserve: true)
    }

    /// Coalesces bursts of same-turn AX observer callbacks into a single off-main AX walk while
    /// still closing the gate (`checkingFocus = true`) synchronously on the very first callback.
    package func handleAXNotification() {
        guard isStarted, !isPaused else { return }
        if !checkingFocus {
            checkingFocus = true
            emit(.gatePending)
        }
        guard !coalescedEvalScheduled else { return }
        coalescedEvalScheduled = true
        coalescedEvalToken &+= 1
        let token = coalescedEvalToken
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.coalescedEvalToken == token else { return }
                self.coalescedEvalScheduled = false
                guard self.isStarted, !self.isPaused else { return }
                self.evaluateFront(reobserve: false)
            }
        }
    }

    package func recordDeferredClickForTesting(
        signal: Signal,
        activeApp: AppIdentity?,
        atTime: ContinuousClock.Instant = .now
    ) {
        guard hasEvaluatedGate && gate.isOpen && isGatePending else { return }
        let context = Self.resolveDeferredClickContext(
            frontApp: front.app,
            frontWindowTitle: front.windowTitle,
            activeApp: activeApp
        )
        let adjusted: Signal = switch signal {
        case .click(let at, let right, let count, let tsMs, _, _):
            .click(at: at, right: right, count: count, tsMs: tsMs, windowTitle: context.windowTitle, windowNumber: nil)
        default:
            signal
        }
        if deferredClicks.count == 3 { deferredClicks.removeFirst() }
        deferredClicks.append(DeferredClick(signal: adjusted, source: context.source, atTime: atTime))
    }

    package func finishSyntheticDecision(
        app: AppIdentity,
        windowTitle: String?,
        secureFieldFocused: Bool = false,
        sheetBlock: ShareGate? = nil,
        sharedBlock: ShareGate? = nil
    ) {
        decide(
            app,
            windowTitle: windowTitle,
            secureFieldFocused: secureFieldFocused,
            sheetBlock: sheetBlock,
            sharedBlock: sharedBlock,
            recordFront: true
        )
    }

    private func evaluateFront(reobserve: Bool) {
        guard isStarted, !isPaused else { return }
        coalescedEvalScheduled = false
        coalescedEvalToken &+= 1
        // Hold capture closed on same-app AX notifications as well as app switches until
        // the off-main AX query settles, preventing fail-open windows during slow AX IPC.
        if !checkingFocus {
            checkingFocus = true
            emit(.gatePending)
        }
        if let evaluateOverride {
            guard checkAccessibilityTrusted() else {
                isAccessibilityTrusted = false
                unobserve()
                manualAXPIDs.withLock { $0.removeAll() }
                _ = bumpGeneration()
                applyGate(.blocked(.secureField, app: front.app.name), moved: false)
                return
            }
            isAccessibilityTrusted = true
            evaluateOverride(reobserve)
            return
        }
        let frontApp = NSWorkspace.shared.frontmostApplication
        guard let app = frontApp, app.processIdentifier != getpid() else {
            let generation = bumpGeneration()
            if reobserve, frontApp?.processIdentifier == getpid() {
                front = (AppIdentity(name: ""), nil)
            }
            guard checkAccessibilityTrusted() else {
                isAccessibilityTrusted = false
                unobserve()
                manualAXPIDs.withLock { $0.removeAll() }
                applyGate(.blocked(.secureField, app: ""), moved: false)
                return
            }
            isAccessibilityTrusted = true
            let shared = currentSharedSnapshots(forceRefresh: reobserve)
            if reobserve, frontApp?.processIdentifier == getpid() {
                // While fatfish.app is frontmost (e.g. typing into OnboardView beside a shared window),
                // keep observing and evaluating the shared target PID(s) and shared browsers.
                observeSharedTargets(shared)
            }
            readSharedTargets(shared, generation: generation)
            return
        }
        let identity = AppIdentity(name: app.localizedName ?? "", bundleID: app.bundleIdentifier)
        // An excluded app is shut out at once, and Accessibility never touches it.
        guard !WindowExclusion.isExcludedApp(bundleID: identity.bundleID, appName: identity.name) else {
            _ = bumpGeneration()
            if reobserve { observeSharedTargets(SharedSnapshots(targets: [], browsers: [])) }
            decide(identity, windowTitle: nil, secureFieldFocused: false, sheetBlock: nil, sharedBlock: nil, recordFront: true)
            return
        }
        let generation = bumpGeneration()
        guard checkAccessibilityTrusted() else {
            // Accessibility was taken away: a password field can no longer be seen coming, so the gate shuts.
            isAccessibilityTrusted = false
            unobserve()
            manualAXPIDs.withLock { $0.removeAll() }
            decide(identity, windowTitle: nil, secureFieldFocused: true, sheetBlock: nil, sharedBlock: nil, recordFront: true)
            return
        }
        isAccessibilityTrusted = true
        let shared = currentSharedSnapshots(forceRefresh: reobserve)
        if reobserve {
            observeSharedTargets(shared, including: app.processIdentifier)
        }
        read(identity, pid: app.processIdentifier, shared: shared, generation: generation)
    }

    private func currentSharedSnapshots(forceRefresh: Bool) -> SharedSnapshots {
        if !forceRefresh, let cachedSharedSnapshots {
            return cachedSharedSnapshots
        }
        let fresh = sharedSnapshots()
        cachedSharedSnapshots = fresh
        return fresh
    }

    private func sharedSnapshots() -> SharedSnapshots {
        var targets: [TargetSnapshot] = []
        var seenTargets: Set<pid_t> = []
        var browsers: [BrowserSnapshot] = []
        var seenBrowsers: Set<pid_t> = []
        let selfPID = getpid()

        let targetApp = sharedTargetPID.flatMap { NSRunningApplication(processIdentifier: $0) }
        if let pid = sharedTargetPID, let app = targetApp {
            seenTargets.insert(pid)
            targets.append(TargetSnapshot(pid: pid, identity: AppIdentity(name: app.localizedName ?? "", bundleID: app.bundleIdentifier)))
        }

        if !sharedBundleIDs.isEmpty || !sharedBrowsers.isEmpty {
            for app in NSWorkspace.shared.runningApplications {
                guard let bundleID = app.bundleIdentifier else { continue }
                let pid = app.processIdentifier
                let appName = app.localizedName ?? ""
                if sharedBrowsers.contains(bundleID) || (sharedBundleIDs.contains(bundleID) && WindowExclusion.isBrowser(bundleID: bundleID, appName: appName)),
                    seenBrowsers.insert(pid).inserted
                {
                    browsers.append(BrowserSnapshot(pid: pid, bundleID: bundleID, name: appName))
                }
                if sharedBundleIDs.contains(bundleID), pid != selfPID, seenTargets.insert(pid).inserted {
                    targets.append(TargetSnapshot(pid: pid, identity: AppIdentity(name: appName, bundleID: bundleID)))
                }
            }
        }

        if let pid = sharedTargetPID, let app = targetApp,
            let bundleID = app.bundleIdentifier,
            WindowExclusion.isBrowser(bundleID: bundleID, appName: app.localizedName ?? ""),
            seenBrowsers.insert(pid).inserted
        {
            browsers.append(BrowserSnapshot(pid: pid, bundleID: bundleID, name: app.localizedName ?? ""))
        }
        return SharedSnapshots(targets: targets, browsers: browsers)
    }

    private func observeSharedTargets(_ shared: SharedSnapshots, including extraPID: pid_t? = nil) {
        var desiredPIDs: Set<pid_t> = []
        if let extraPID { desiredPIDs.insert(extraPID) }
        for target in shared.targets { desiredPIDs.insert(target.pid) }
        for browser in shared.browsers { desiredPIDs.insert(browser.pid) }
        for existingPID in Array(observersByPID.keys) where !desiredPIDs.contains(existingPID) {
            removeObserver(for: existingPID)
        }
        for pid in desiredPIDs where observersByPID[pid] == nil {
            observe(pid)
        }
    }

    /// Evaluates shared target windows & shared browsers when `fatfish.app` itself is frontmost.
    private func readSharedTargets(_ shared: SharedSnapshots, generation: Int) {
        axQueue.async { [weak self] in
            guard let self, self.latestGeneration.withLock({ $0 }) == generation else { return }
            let resolved = Self.evaluateSharedContext(
                targets: shared.targets,
                browsers: shared.browsers,
                skipFocusPID: nil,
                skipSheetWindow: nil,
                enableManualAX: { self.ensureManualAccessibility(for: $0, application: $1) }
            ) { self.latestGeneration.withLock({ $0 }) == generation }
            guard let resolved else { return }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    guard self.generation == generation, self.isStarted, !self.isPaused else { return }
                    self.applyGate(resolved, moved: false)
                }
            }
        }
    }

    /// Reads the focus and window titles of the frontmost app AND all shared targets/browsers
    /// on a dedicated serial AX queue, skipping stale bursts.
    private func read(_ identity: AppIdentity, pid: pid_t, shared: SharedSnapshots, generation: Int) {
        axQueue.async { [weak self] in
            guard let self, self.latestGeneration.withLock({ $0 }) == generation else { return }
            let (focus, focusedWindow) = Self.focusInternal(
                of: pid,
                app: identity,
                includeFrame: false,
                enableManualAX: { self.ensureManualAccessibility(for: $0, application: $1) }
            )
            guard self.latestGeneration.withLock({ $0 }) == generation else { return }
            let sharedGate = Self.evaluateSharedContext(
                targets: shared.targets,
                browsers: shared.browsers,
                skipFocusPID: pid,
                skipSheetWindow: focusedWindow.map { (pid: pid, window: $0) },
                enableManualAX: { self.ensureManualAccessibility(for: $0, application: $1) }
            ) { self.latestGeneration.withLock({ $0 }) == generation }
            guard let sharedGate else { return }
            let sharedBlock: ShareGate? = sharedGate.isOpen ? nil : sharedGate
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    // A newer change is already being read.
                    guard self.generation == generation, self.isStarted, !self.isPaused else { return }
                    self.decide(
                        identity,
                        windowTitle: focus.windowTitle,
                        secureFieldFocused: focus.secure,
                        sheetBlock: focus.sheetBlock,
                        sharedBlock: sharedBlock,
                        recordFront: true
                    )
                }
            }
        }
    }

    private func decide(
        _ identity: AppIdentity,
        windowTitle: String?,
        secureFieldFocused: Bool,
        sheetBlock: ShareGate?,
        sharedBlock: ShareGate?,
        recordFront: Bool
    ) {
        let frontGate = ShareGate(app: identity, windowTitle: windowTitle, secureFieldFocused: secureFieldFocused)
        let next: ShareGate
        if !frontGate.isOpen {
            next = frontGate
        } else if let sheetBlock, !sheetBlock.isOpen {
            next = sheetBlock
        } else {
            next = sharedBlock ?? .open
        }
        let moved = recordFront && (front.app != identity || front.windowTitle != windowTitle)
        if recordFront { front = (identity, windowTitle) }
        applyGate(next, moved: moved)
    }

    private func applyGate(_ next: ShareGate, moved: Bool) {
        let wasFirst = !hasEvaluatedGate
        let wasPending = isGatePending
        let pendingClicks = deferredClicks
        deferredClicks.removeAll(keepingCapacity: true)
        hasEvaluatedGate = true
        checkingFocus = false
        if !next.isOpen { cancelDwell() }
        if wasFirst || wasPending || next != gate {
            gate = next
            if !next.isOpen || !isGatePending { emit(.gate(next)) }
        }
        if next.isOpen && !isGatePending {
            for click in pendingClicks where click.source == front.app
                && ContinuousClock.now - click.atTime <= Self.maxDeferredClickAge {
                emit(click.signal)
            }
            if moved { emit(.focus) }
        }
    }

    // MARK: Accessibility

    /// Begin at mouse-down, never when replaying a click after a pending check.
    /// Only the ordered pipe writer awaits the result. No AX call can stall the
    /// screen, the privacy monitor or a second click. An uncertain hit stays a click.
    public func clickedControl(
        at point: CGPoint, windowNumber: Int?, screen: OnboardScreenCapture
    ) -> Task<[String: String], Never>? {
        guard let windowNumber, isCaptureAllowed, let epoch = screen.openGateEpoch(),
            let app = NSWorkspace.shared.frontmostApplication, app.processIdentifier != getpid(),
            let bundle = app.bundleIdentifier, bundle == front.app.bundleID,
            sharedBundleIDs.contains(bundle), screen.sharedBundleIDs.contains(bundle),
            let title = front.windowTitle, !title.isEmpty,
            let scope = OnboardControlScope(
                pid: app.processIdentifier, targetPID: sharedTargetPID,
                windowNumber: windowNumber, windowID: screen.sharedWindowID,
                rect: screen.sharedContentRect, point: point, title: title),
            probingControl.withLock({ if $0 { return false }; $0 = true; return true })
        else { return nil }
        let revision = generation
        let deadline = ContinuousClock.now + .milliseconds(65)
        let (stream, result) = AsyncStream<[String: String]>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let queue = DispatchQueue.global(qos: .userInitiated)
        queue.asyncAfter(deadline: .now() + .milliseconds(65)) { result.finish() }
        queue.async { [weak self, weak screen] in
            defer { result.finish() }
            guard let self else { return }
            defer { self.probingControl.withLock { $0 = false } }
            let detail = scope.read {
                ContinuousClock.now < deadline &&
                    self.latestGeneration.withLock { $0 } == revision &&
                    screen?.isGateEpochStillOpen(epoch) == true
            }
            if let detail { result.yield(detail) }
        }
        return Task { [weak self, weak screen] in
            for await detail in stream {
                guard let self, self.generation == revision, self.isCaptureAllowed,
                    screen?.isGateEpochStillOpen(epoch) == true,
                    NSWorkspace.shared.frontmostApplication?.processIdentifier == scope.pid
                else { break }
                return detail
            }
            return [:]
        }
    }

    private nonisolated func ensureManualAccessibility(for pid: pid_t, application: AXUIElement) {
        let needsEnable = manualAXPIDs.withLock { $0.insert(pid).inserted }
        if needsEnable {
            // Chromium and Electron browsers/apps only materialize web DOM accessibility trees
            // (including `<input type="password">` -> `AXSecureTextField`) when requested.
            AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, true as CFTypeRef)
        }
    }

    /// Evaluates shared browsers and shared targets (both focused element and all non-minimized
    /// windows, so background auth/vault/private windows in a shared app never leak while another
    /// app is frontmost). Deduplicates per-PID window walks and returns nil if superseded.
    private nonisolated static func evaluateSharedContext(
        targets: [TargetSnapshot],
        browsers: [BrowserSnapshot],
        skipFocusPID: pid_t?,
        skipSheetWindow: (pid: pid_t, window: AXUIElement)?,
        enableManualAX: (pid_t, AXUIElement) -> Void,
        stillCurrent: () -> Bool
    ) -> ShareGate? {
        var checkedWindowPIDs: Set<pid_t> = []
        for browser in browsers {
            guard stillCurrent() else { return nil }
            let browserApp = AppIdentity(name: browser.name, bundleID: browser.bundleID)
            checkedWindowPIDs.insert(browser.pid)
            let skipWindow = (skipSheetWindow?.pid == browser.pid) ? skipSheetWindow?.window : nil
            guard let browserGate = checkNonMinimizedWindows(
                pid: browser.pid, app: browserApp, skipSheetWindow: skipWindow, stillCurrent: stillCurrent
            ) else {
                return nil
            }
            if !browserGate.isOpen {
                return browserGate
            }
        }
        for target in targets {
            guard stillCurrent() else { return nil }
            if WindowExclusion.isExcludedApp(bundleID: target.identity.bundleID, appName: target.identity.name) {
                return .blocked(.excludedApp, app: target.identity.name)
            }
            var targetCheckedWindow: AXUIElement? = (skipSheetWindow?.pid == target.pid) ? skipSheetWindow?.window : nil
            if target.pid != skipFocusPID {
                let (focus, focusedWin) = Self.focusInternal(
                    of: target.pid, app: target.identity, includeFrame: false, enableManualAX: enableManualAX
                )
                let focusGate = ShareGate(app: target.identity, windowTitle: focus.windowTitle, secureFieldFocused: focus.secure)
                if !focusGate.isOpen { return focusGate }
                if let sheetBlock = focus.sheetBlock, !sheetBlock.isOpen { return sheetBlock }
                targetCheckedWindow = focusedWin
            }
            if checkedWindowPIDs.insert(target.pid).inserted {
                guard let secondaryGate = checkNonMinimizedWindows(
                    pid: target.pid, app: target.identity, skipSheetWindow: targetCheckedWindow, stillCurrent: stillCurrent
                ) else {
                    return nil
                }
                if !secondaryGate.isOpen { return secondaryGate }
            }
        }
        return .open
    }

    /// Evaluates the result of reading `kAXWindowsAttribute`: nil means the AX query itself failed,
    /// which fails closed conservatively rather than assuming the app has no private/auth windows.
    nonisolated static func checkWindowsAttribute(_ titles: [String?]?, app: AppIdentity) -> ShareGate {
        guard let titles else {
            return WindowExclusion.isBrowser(bundleID: app.bundleID, appName: app.name)
                ? .blocked(.privateWindow, app: app.name)
                : .blocked(.secureField, app: app.name)
        }
        return checkSecondaryWindowTitles(titles, app: app)
    }

    /// Evaluates attached `AXSheet` titles on a window for private/auth/vault prompts.
    package nonisolated static func checkSheetTitles(_ sheetTitles: [String?], app: AppIdentity) -> ShareGate {
        for title in sheetTitles {
            guard let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { continue }
            switch WindowExclusion.checkWindowTitle(trimmed, bundleID: app.bundleID, appName: app.name) {
            case .privateWindow: return .blocked(.privateWindow, app: app.name)
            case .excludedApp: return .blocked(.excludedApp, app: app.name)
            case nil: break
            }
        }
        return .open
    }

    /// Checks a list of non-minimized window titles for a shared app. Browsers fail closed on nil
    /// or empty titles; non-browsers reject any private or auth-prompt title (e.g. secondary passkey
    /// or vault dialogs in a multi-window capture).
    nonisolated static func checkSecondaryWindowTitles(_ titles: [String?], app: AppIdentity) -> ShareGate {
        let isBrowser = WindowExclusion.isBrowser(bundleID: app.bundleID, appName: app.name)
        for title in titles {
            if isBrowser {
                guard let bundleID = app.bundleID else { return .blocked(.privateWindow, app: app.name) }
                if isBlockedBrowserTitle(title, bundleID: bundleID) {
                    let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    if !trimmed.isEmpty, WindowExclusion.checkWindowTitle(trimmed, bundleID: bundleID, appName: app.name) == .excludedApp {
                        return .blocked(.excludedApp, app: app.name)
                    }
                    return .blocked(.privateWindow, app: app.name)
                }
            } else if let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
                switch WindowExclusion.checkWindowTitle(trimmed, bundleID: app.bundleID, appName: app.name) {
                case .privateWindow: return .blocked(.privateWindow, app: app.name)
                case .excludedApp: return .blocked(.excludedApp, app: app.name)
                case nil: break
                }
            }
        }
        return .open
    }

    private nonisolated static func checkWindowSheets(_ window: AXUIElement, app: AppIdentity) -> ShareGate {
        guard let children = AXHelper.attribute(window, kAXChildrenAttribute) as? [AnyObject] else {
            return .open
        }
        var sheetTitles: [String?] = []
        for child in children.prefix(maxInspectedWindowChildren).compactMap(AXHelper.element) {
            guard AXHelper.attribute(child, kAXRoleAttribute) as? String == kAXSheetRole else { continue }
            if let focusedInSheet = AXHelper.element(AXHelper.attribute(child, kAXFocusedUIElementAttribute)),
                AXHelper.isSecure(focusedInSheet)
            {
                return .blocked(.secureField, app: app.name)
            }
            sheetTitles.append(AXHelper.attribute(child, kAXTitleAttribute) as? String)
        }
        return checkSheetTitles(sheetTitles, app: app)
    }

    private nonisolated static func checkNonMinimizedWindows(
        pid: pid_t,
        app: AppIdentity,
        skipSheetWindow: AXUIElement? = nil,
        stillCurrent: () -> Bool
    ) -> ShareGate? {
        guard stillCurrent() else { return nil }
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 0.5)
        guard let windows = AXHelper.attribute(application, kAXWindowsAttribute) as? [AXUIElement] else {
            return checkWindowsAttribute(nil, app: app)
        }
        var titles: [String?] = []
        for window in windows {
            guard stillCurrent() else { return nil }
            guard AXHelper.attribute(window, kAXMinimizedAttribute) as? Bool != true else { continue }
            guard stillCurrent() else { return nil }
            let title = AXHelper.attribute(window, kAXTitleAttribute) as? String
            let titleGate = checkSecondaryWindowTitles([title], app: app)
            if !titleGate.isOpen { return titleGate }
            titles.append(title)
            if let skipSheetWindow, CFEqual(window, skipSheetWindow) {
                continue
            }
            let sheetGate = checkWindowSheets(window, app: app)
            if !sheetGate.isOpen { return sheetGate }
        }
        return checkWindowsAttribute(titles, app: app)
    }

    /// Synchronous off-main AX focus and browser-window check used before starting capture.
    package nonisolated static func evaluateFocus(app: AppIdentity, pid: pid_t) -> ShareGate {
        evaluateFocusWithWindow(app: app, pid: pid).gate
    }

    /// Synchronous off-main AX focus check that also returns the focused window's geometry & title
    /// (never values) so `shareFrontWindow` matches the exact focused window over tiny helpers.
    package nonisolated static func evaluateFocusWithWindow(
        app: AppIdentity,
        pid: pid_t
    ) -> (gate: ShareGate, windowFrame: CGRect?, windowTitle: String?) {
        guard AXIsProcessTrusted() else { return (.blocked(.secureField, app: app.name), nil, nil) }
        if WindowExclusion.isExcludedApp(bundleID: app.bundleID, appName: app.name) {
            return (.blocked(.excludedApp, app: app.name), nil, nil)
        }
        let (focus, focusedWindow) = Self.focusInternal(
            of: pid,
            app: app,
            includeFrame: true,
            enableManualAX: { _, application in
                AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, true as CFTypeRef)
            }
        )
        let gate = ShareGate(app: app, windowTitle: focus.windowTitle, secureFieldFocused: focus.secure)
        guard gate.isOpen else { return (gate, focus.windowFrame, focus.windowTitle) }
        if let sheetBlock = focus.sheetBlock, !sheetBlock.isOpen {
            return (sheetBlock, focus.windowFrame, focus.windowTitle)
        }
        let windowsGate = checkNonMinimizedWindows(
            pid: pid, app: app, skipSheetWindow: focusedWindow, stillCurrent: { true }
        ) ?? .blocked(.secureField, app: app.name)
        return (windowsGate, focus.windowFrame, focus.windowTitle)
    }

    /// Whether a non-minimized browser window title fails closed (nil/empty/private/auth prompt).
    nonisolated static func isBlockedBrowserTitle(_ title: String?, bundleID: String) -> Bool {
        guard let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return true }
        return WindowExclusion.checkWindowTitle(trimmed, bundleID: bundleID) != nil
    }

    nonisolated static func axWindowFrame(_ window: AXUIElement) -> CGRect? {
        guard let posObj = AXHelper.attribute(window, kAXPositionAttribute),
            CFGetTypeID(posObj) == AXValueGetTypeID(),
            let sizeObj = AXHelper.attribute(window, kAXSizeAttribute),
            CFGetTypeID(sizeObj) == AXValueGetTypeID()
        else { return nil }
        let posVal = unsafeDowncast(posObj, to: AXValue.self)
        let sizeVal = unsafeDowncast(sizeObj, to: AXValue.self)
        var origin = CGPoint.zero
        var size = CGSize.zero
        guard AXValueGetValue(posVal, .cgPoint, &origin),
            AXValueGetValue(sizeVal, .cgSize, &size),
            size.width.isFinite, size.height.isFinite,
            size.width > 0, size.height > 0
        else { return nil }
        return CGRect(origin: origin, size: size)
    }

    /// Whether a password field has the focus, the focused window's title, attached sheet blocks,
    /// and optionally window frame geometry. Roles, titles, and frame only: no value is asked for.
    private nonisolated static func focusInternal(
        of pid: pid_t,
        app: AppIdentity,
        includeFrame: Bool,
        enableManualAX: (pid_t, AXUIElement) -> Void
    ) -> (snapshot: FocusSnapshot, focusedWindow: AXUIElement?) {
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 0.5)
        enableManualAX(pid, application)
        var focused = AXHelper.element(AXHelper.attribute(application, kAXFocusedUIElementAttribute))
        if focused == nil {
            AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, true as CFTypeRef)
            focused = AXHelper.element(AXHelper.attribute(application, kAXFocusedUIElementAttribute))
        }
        var secure = focused.map(AXHelper.isSecure) ?? false
        let window = AXHelper.element(AXHelper.attribute(application, kAXFocusedWindowAttribute))
            ?? AXHelper.element(AXHelper.attribute(application, kAXMainWindowAttribute))
        var sheetBlock: ShareGate?
        if let window {
            if !secure,
                let focusedInWindow = AXHelper.element(AXHelper.attribute(window, kAXFocusedUIElementAttribute)),
                AXHelper.isSecure(focusedInWindow)
            {
                secure = true
            }
            let sheetGate = checkWindowSheets(window, app: app)
            if !sheetGate.isOpen {
                sheetBlock = sheetGate
            }
        }
        let title = window.flatMap { AXHelper.attribute($0, kAXTitleAttribute) as? String }
        let frame = includeFrame ? window.flatMap(axWindowFrame) : nil
        return (FocusSnapshot(secure: secure, windowTitle: title, windowFrame: frame, sheetBlock: sheetBlock), window)
    }

    private func observe(_ pid: pid_t) {
        guard observersByPID[pid] == nil else { return }
        var created: AXObserver?
        let callback: AXObserverCallback = { _, _, _, context in
            guard let context else { return }
            // The observer's source is on the main run loop.
            MainActor.assumeIsolated { Unmanaged<OnboardInteractionMonitor>.fromOpaque(context).takeUnretainedValue().handleAXNotification() }
        }
        guard AXObserverCreate(pid, callback, &created) == .success, let created else { return }
        let application = AXUIElementCreateApplication(pid)
        let context = Unmanaged.passUnretained(self).toOpaque()
        let notifications = [
            kAXFocusedUIElementChangedNotification,
            kAXFocusedWindowChangedNotification,
            kAXMainWindowChangedNotification,
            kAXTitleChangedNotification,
            kAXWindowCreatedNotification,
            kAXSheetCreatedNotification,
            kAXWindowMiniaturizedNotification,
            kAXWindowDeminiaturizedNotification,
        ]
        for notification in notifications {
            AXObserverAddNotification(created, application, notification as CFString, context)
        }
        CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(created), .commonModes)
        observersByPID[pid] = created
    }

    private func removeObserver(for pid: pid_t) {
        guard let observer = observersByPID.removeValue(forKey: pid) else { return }
        CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .commonModes)
    }

    private func unobserve() {
        for observer in observersByPID.values {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .commonModes)
        }
        observersByPID.removeAll()
    }
}
