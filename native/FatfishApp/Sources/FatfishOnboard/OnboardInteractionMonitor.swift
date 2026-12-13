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
    /// True while an app-switch or focus AX check is in flight.
    public private(set) var isGatePending = false
    /// Fail-closed capture permission: true only once evaluated, not pending, and gate is open.
    public var isCaptureAllowed: Bool { hasEvaluatedGate && !isGatePending && gate.isOpen }
    /// The app in front, and its window's title when Accessibility could read it.
    public private(set) var front: (app: AppIdentity, windowTitle: String?) = (AppIdentity(name: ""), nil)

    private let emit: @MainActor (Signal) -> Void
    private let axQueue = DispatchQueue(label: "org.fatfish.onboard.ax", qos: .userInitiated)
    private nonisolated let latestGeneration = Mutex(0)
    private nonisolated let manualAXPIDs = Mutex<Set<pid_t>>([])
    private nonisolated let probingControl = Mutex(false)
    private var mouseMonitor: Any?
    private var activation: (any NSObjectProtocol)?
    private var unhideObserver: (any NSObjectProtocol)?
    private var observers: [AXObserver] = []
    private var lastMove = ContinuousClock.now
    private var dwellTask: Task<Void, Never>?
    private var deferredClicks: [DeferredClick] = []
    private var generation = 0

    public init(emit: @escaping @MainActor (Signal) -> Void) {
        self.emit = emit
    }

    // The Accessibility observers hold this object unretained.
    isolated deinit { stop() }

    public func start() {
        guard mouseMonitor == nil else { return }
        hasEvaluatedGate = false
        isGatePending = true
        deferredClicks.removeAll(keepingCapacity: true)
        mouseMonitor = NSEvent.addGlobalMonitorForEvents(matching: Self.eventMask) { [weak self] event in
            // AppKit delivers a monitored event on the main thread. Avoid CGEvent Mach IPC on mouseMoved.
            MainActor.assumeIsolated { self?.pointer(event) }
        }
        activation = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.frontChanged() }
        }
        unhideObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didUnhideApplicationNotification, object: nil, queue: .main
        ) { [weak self] notification in
            let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            MainActor.assumeIsolated { self?.applicationUnhidden(app) }
        }
        frontChanged()
    }

    public func stop() {
        if let mouseMonitor { NSEvent.removeMonitor(mouseMonitor) }
        if let activation { NSWorkspace.shared.notificationCenter.removeObserver(activation) }
        if let unhideObserver { NSWorkspace.shared.notificationCenter.removeObserver(unhideObserver) }
        mouseMonitor = nil
        activation = nil
        unhideObserver = nil
        deferredClicks.removeAll(keepingCapacity: true)
        cancelDwell()
        unobserve()
        manualAXPIDs.withLock { $0.removeAll() }
        hasEvaluatedGate = false
        isGatePending = false
        bumpGeneration()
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

    private func applicationUnhidden(_ app: NSRunningApplication?) {
        guard let app, app.processIdentifier != getpid() else { return }
        let bundle = app.bundleIdentifier
        let name = app.localizedName ?? ""
        let relevant = WindowExclusion.isExcludedApp(bundleID: bundle, appName: name)
            || app.processIdentifier == sharedTargetPID
            || bundle.map { sharedBundleIDs.contains($0) || sharedBrowsers.contains($0) } == true
        guard relevant else { return }
        evaluateFront(reobserve: true)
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

    private func pointer(_ event: NSEvent) {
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
            let signal = Signal.click(
                at: resolved.cg, right: right, count: max(1, min(3, event.clickCount)),
                tsMs: tsMs, windowTitle: front.windowTitle, windowNumber: isCaptureAllowed ? event.windowNumber : nil
            )
            if isCaptureAllowed {
                emit(signal)
            } else if hasEvaluatedGate && gate.isOpen && isGatePending {
                // App activation clears these. A same-app retitle can be the result of the
                // click itself, so keep its original title and hardware time through the check.
                if deferredClicks.count == 3 { deferredClicks.removeFirst() }
                deferredClicks.append(DeferredClick(signal: signal, source: front.app, atTime: .now))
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
                guard self.isCaptureAllowed, let resolved = Self.resolveCurrentCGPoint() else { return }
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
        unobserve()
        cancelDwell()
        deferredClicks.removeAll(keepingCapacity: true)
        isGatePending = true
        emit(.gatePending)
        evaluateFront(reobserve: true)
    }

    private func evaluateFront(reobserve: Bool) {
        // Hold capture closed on same-app AX notifications as well as app switches until
        // the off-main AX query settles, preventing fail-open windows during slow AX IPC.
        if !isGatePending {
            isGatePending = true
            emit(.gatePending)
        }
        let frontApp = NSWorkspace.shared.frontmostApplication
        guard let app = frontApp, app.processIdentifier != getpid() else {
            let generation = bumpGeneration()
            if reobserve, frontApp?.processIdentifier == getpid() {
                front = (AppIdentity(name: ""), nil)
            }
            guard AXIsProcessTrusted() else {
                applyGate(.blocked(.secureField, app: ""), moved: false)
                return
            }
            let shared = sharedSnapshots()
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
            decide(identity, windowTitle: nil, secureFieldFocused: false, sheetBlock: nil, sharedBlock: nil, recordFront: true)
            return
        }
        let generation = bumpGeneration()
        guard AXIsProcessTrusted() else {
            // Accessibility was taken away: a password field can no longer be seen coming, so the gate shuts.
            decide(identity, windowTitle: nil, secureFieldFocused: true, sheetBlock: nil, sharedBlock: nil, recordFront: true)
            return
        }
        let shared = sharedSnapshots()
        if reobserve {
            observeSharedTargets(shared, including: app.processIdentifier)
        }
        read(identity, pid: app.processIdentifier, shared: shared, generation: generation)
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
        var pids: Set<pid_t> = []
        if let extraPID { pids.insert(extraPID) }
        for target in shared.targets { pids.insert(target.pid) }
        for browser in shared.browsers { pids.insert(browser.pid) }
        for pid in pids { observe(pid) }
    }

    /// Evaluates shared target windows & shared browsers when `fatfish.app` itself is frontmost.
    private func readSharedTargets(_ shared: SharedSnapshots, generation: Int) {
        axQueue.async { [weak self] in
            guard let self, self.latestGeneration.withLock({ $0 }) == generation else { return }
            let resolved = Self.evaluateSharedContext(
                targets: shared.targets,
                browsers: shared.browsers,
                skipFocusPID: nil,
                enableManualAX: { self.ensureManualAccessibility(for: $0, application: $1) }
            ) { self.latestGeneration.withLock({ $0 }) == generation }
            guard let resolved else { return }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    guard self.generation == generation else { return }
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
            let focus = Self.focus(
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
                enableManualAX: { self.ensureManualAccessibility(for: $0, application: $1) }
            ) { self.latestGeneration.withLock({ $0 }) == generation }
            guard let sharedGate else { return }
            let sharedBlock: ShareGate? = sharedGate.isOpen ? nil : sharedGate
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    // A newer change is already being read.
                    guard self.generation == generation else { return }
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
        isGatePending = false
        if !next.isOpen { cancelDwell() }
        if wasFirst || wasPending || next != gate {
            gate = next
            emit(.gate(next))
        }
        if next.isOpen {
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
        guard let windowNumber, isCaptureAllowed, let epoch = screen.beginCaptureGateEpoch(),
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
                    screen?.isCaptureGateEpochStillOpen(epoch) == true
            }
            if let detail { result.yield(detail) }
        }
        return Task { [weak self, weak screen] in
            for await detail in stream {
                guard let self, self.generation == revision, self.isCaptureAllowed,
                    screen?.isCaptureGateEpochStillOpen(epoch) == true,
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
        enableManualAX: (pid_t, AXUIElement) -> Void,
        stillCurrent: () -> Bool
    ) -> ShareGate? {
        var checkedWindowPIDs: Set<pid_t> = []
        for browser in browsers {
            guard stillCurrent() else { return nil }
            let browserApp = AppIdentity(name: browser.name, bundleID: browser.bundleID)
            checkedWindowPIDs.insert(browser.pid)
            guard let browserGate = checkNonMinimizedWindows(pid: browser.pid, app: browserApp, stillCurrent: stillCurrent) else {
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
            if target.pid != skipFocusPID {
                let focus = Self.focus(of: target.pid, app: target.identity, includeFrame: false, enableManualAX: enableManualAX)
                let focusGate = ShareGate(app: target.identity, windowTitle: focus.windowTitle, secureFieldFocused: focus.secure)
                if !focusGate.isOpen { return focusGate }
                if let sheetBlock = focus.sheetBlock, !sheetBlock.isOpen { return sheetBlock }
            }
            if checkedWindowPIDs.insert(target.pid).inserted {
                guard let secondaryGate = checkNonMinimizedWindows(pid: target.pid, app: target.identity, stillCurrent: stillCurrent) else {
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
            let sheetGate = checkWindowSheets(window, app: app)
            if !sheetGate.isOpen { return sheetGate }
            titles.append(AXHelper.attribute(window, kAXTitleAttribute) as? String)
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
        let focus = Self.focus(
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
        let windowsGate = checkNonMinimizedWindows(pid: pid, app: app, stillCurrent: { true }) ?? .blocked(.secureField, app: app.name)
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
    private nonisolated static func focus(
        of pid: pid_t,
        app: AppIdentity,
        includeFrame: Bool,
        enableManualAX: (pid_t, AXUIElement) -> Void
    ) -> FocusSnapshot {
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
        return FocusSnapshot(secure: secure, windowTitle: title, windowFrame: frame, sheetBlock: sheetBlock)
    }

    private func observe(_ pid: pid_t) {
        var created: AXObserver?
        let callback: AXObserverCallback = { _, _, _, context in
            guard let context else { return }
            // The observer's source is on the main run loop.
            MainActor.assumeIsolated { Unmanaged<OnboardInteractionMonitor>.fromOpaque(context).takeUnretainedValue().evaluateFront(reobserve: false) }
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
        observers.append(created)
    }

    private func unobserve() {
        for observer in observers {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .commonModes)
        }
        observers.removeAll()
    }
}
