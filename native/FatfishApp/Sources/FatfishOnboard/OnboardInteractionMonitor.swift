import AppKit
import ApplicationServices
import FatfishCore
import Synchronization

/// What the pointer and the focus do during an `/onboard` capture: clicks, where the pointer rests,
/// and which window is in front. It decides the ShareGate each time the front app, its window or
/// its focus changes — including while `fatfish.app` itself is frontmost next to shared windows.
///
/// It never sees a key. `eventMask` is the only mask an event monitor is installed with, and it
/// holds mouse events alone; Accessibility is asked which element has the focus and what a window
/// is called, never for a value.
@MainActor
public final class OnboardInteractionMonitor {
    /// Mouse buttons and movement. No key event, no flags: nothing typed is ever monitored.
    public nonisolated static let eventMask: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .mouseMoved]
    /// How long the pointer rests before it counts as pointing at something.
    public nonisolated static let dwell = Duration.milliseconds(800)

    public enum Signal: Hashable, Sendable {
        /// Global screen points, origin at the top left.
        case click(at: CGPoint, right: Bool)
        case dwell(at: CGPoint)
        /// A shareable window came to the front.
        case focus
        /// Gate evaluation is in flight (e.g. during an app switch): hold capture closed until resolved.
        case gatePending
        /// What is in front (or shared) may, or may no longer, be captured.
        case gate(ShareGate)
    }

    private struct TargetSnapshot: Sendable {
        let pid: pid_t
        let identity: AppIdentity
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
    /// True while an app-switch AX check is in flight.
    public private(set) var isGatePending = false
    /// Fail-closed capture permission: true only once evaluated, not pending, and gate is open.
    public var isCaptureAllowed: Bool { hasEvaluatedGate && !isGatePending && gate.isOpen }
    /// The app in front, and its window's title when Accessibility could read it.
    public private(set) var front: (app: AppIdentity, windowTitle: String?) = (AppIdentity(name: ""), nil)

    private let emit: @MainActor (Signal) -> Void
    private let axQueue = DispatchQueue(label: "org.fatfish.onboard.ax", qos: .userInitiated)
    private nonisolated let latestGeneration = Mutex(0)
    private var mouseMonitor: Any?
    private var activation: (any NSObjectProtocol)?
    private var observers: [AXObserver] = []
    private var lastMove = ContinuousClock.now
    private var dwellTask: Task<Void, Never>?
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
        mouseMonitor = NSEvent.addGlobalMonitorForEvents(matching: Self.eventMask) { [weak self] event in
            // AppKit delivers a monitored event on the main thread. Avoid CGEvent Mach IPC on mouseMoved.
            let type = event.type
            MainActor.assumeIsolated { self?.pointer(type) }
        }
        activation = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.frontChanged() }
        }
        frontChanged()
    }

    public func stop() {
        if let mouseMonitor { NSEvent.removeMonitor(mouseMonitor) }
        if let activation { NSWorkspace.shared.notificationCenter.removeObserver(activation) }
        mouseMonitor = nil
        activation = nil
        cancelDwell()
        unobserve()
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

    private func pointer(_ type: NSEvent.EventType) {
        guard isCaptureAllowed else { return }
        switch type {
        case .leftMouseDown:
            emit(.click(at: CGEvent(source: nil)?.location ?? .zero, right: false))
        case .rightMouseDown:
            emit(.click(at: CGEvent(source: nil)?.location ?? .zero, right: true))
        case .mouseMoved:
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
                if self.isCaptureAllowed { self.emit(.dwell(at: CGEvent(source: nil)?.location ?? .zero)) }
            }
        default: break
        }
    }

    /// Another app (or `fatfish.app` itself) came to the front: watch focus and decide the gate.
    private func frontChanged() {
        unobserve()
        cancelDwell()
        isGatePending = true
        emit(.gatePending)
        guard let app = NSWorkspace.shared.frontmostApplication else {
            let gen = bumpGeneration()
            readSharedTargets(generation: gen)
            return
        }
        if app.processIdentifier == getpid() {
            // While fatfish.app is frontmost (e.g. typing into OnboardView beside a shared window),
            // keep observing and evaluating the shared target PID(s) and shared browsers.
            front = (AppIdentity(name: ""), nil)
            observeSharedTargets()
            let gen = bumpGeneration()
            readSharedTargets(generation: gen)
            return
        }
        let identity = AppIdentity(name: app.localizedName ?? "", bundleID: app.bundleIdentifier)
        // An excluded app is shut out at once, and Accessibility never touches it.
        guard !WindowExclusion.isExcludedApp(bundleID: identity.bundleID, appName: identity.name) else {
            _ = bumpGeneration()
            decide(identity, windowTitle: nil, secureFieldFocused: false, sharedBlock: nil, recordFront: true)
            return
        }
        if AXIsProcessTrusted() {
            var pids: Set<pid_t> = [app.processIdentifier]
            for target in sharedTargetSnapshots() { pids.insert(target.pid) }
            for browser in sharedBrowserSnapshots() { pids.insert(browser.pid) }
            for pid in pids { observe(pid) }
        }
        read(identity, pid: app.processIdentifier)
    }

    private func sharedBrowserSnapshots() -> [(pid: pid_t, bundleID: String, name: String)] {
        var result: [(pid: pid_t, bundleID: String, name: String)] = []
        var seen: Set<pid_t> = []
        for app in NSWorkspace.shared.runningApplications {
            guard let bundleID = app.bundleIdentifier, sharedBrowsers.contains(bundleID) else { continue }
            if seen.insert(app.processIdentifier).inserted {
                result.append((pid: app.processIdentifier, bundleID: bundleID, name: app.localizedName ?? ""))
            }
        }
        if let pid = sharedTargetPID, let app = NSRunningApplication(processIdentifier: pid),
            let bundleID = app.bundleIdentifier, WindowExclusion.isBrowserBundle(bundleID),
            seen.insert(pid).inserted
        {
            result.append((pid: pid, bundleID: bundleID, name: app.localizedName ?? ""))
        }
        return result
    }

    private func sharedTargetSnapshots() -> [TargetSnapshot] {
        var targets: [TargetSnapshot] = []
        var seen: Set<pid_t> = []
        if let pid = sharedTargetPID, let app = NSRunningApplication(processIdentifier: pid) {
            seen.insert(pid)
            targets.append(TargetSnapshot(pid: pid, identity: AppIdentity(name: app.localizedName ?? "", bundleID: app.bundleIdentifier)))
        }
        for app in NSWorkspace.shared.runningApplications {
            guard let bundleID = app.bundleIdentifier, sharedBundleIDs.contains(bundleID) else { continue }
            guard app.processIdentifier != getpid(), seen.insert(app.processIdentifier).inserted else { continue }
            targets.append(TargetSnapshot(pid: app.processIdentifier, identity: AppIdentity(name: app.localizedName ?? "", bundleID: bundleID)))
        }
        return targets
    }

    private func observeSharedTargets() {
        guard AXIsProcessTrusted() else { return }
        var pids: Set<pid_t> = []
        for target in sharedTargetSnapshots() { pids.insert(target.pid) }
        for browser in sharedBrowserSnapshots() { pids.insert(browser.pid) }
        for pid in pids { observe(pid) }
    }

    /// Evaluates shared target windows & shared browsers when `fatfish.app` itself is frontmost.
    private func readSharedTargets(generation: Int) {
        guard AXIsProcessTrusted() else {
            applyGate(.blocked(.secureField, app: ""), moved: false)
            return
        }
        let targets = sharedTargetSnapshots()
        let browsers = sharedBrowserSnapshots()
        axQueue.async { [weak self] in
            guard let self, self.latestGeneration.withLock({ $0 }) == generation else { return }
            let resolved = Self.evaluateSharedContext(
                targets: targets, browsers: browsers, skipFocusPID: nil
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
    private func read(_ identity: AppIdentity, pid: pid_t) {
        let generation = bumpGeneration()
        guard AXIsProcessTrusted() else {
            // Accessibility was taken away: a password field can no longer be seen coming, so the gate shuts.
            decide(identity, windowTitle: nil, secureFieldFocused: true, sharedBlock: nil, recordFront: true)
            return
        }
        let targets = sharedTargetSnapshots()
        let browsers = sharedBrowserSnapshots()
        axQueue.async { [weak self] in
            guard let self, self.latestGeneration.withLock({ $0 }) == generation else { return }
            let focus = Self.focus(of: pid)
            guard self.latestGeneration.withLock({ $0 }) == generation else { return }
            let sharedGate = Self.evaluateSharedContext(
                targets: targets, browsers: browsers, skipFocusPID: pid
            ) { self.latestGeneration.withLock({ $0 }) == generation }
            guard let sharedGate else { return }
            let sharedBlock: ShareGate? = sharedGate.isOpen ? nil : sharedGate
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    // A newer change is already being read.
                    guard self.generation == generation else { return }
                    self.decide(identity, windowTitle: focus.windowTitle, secureFieldFocused: focus.secure, sharedBlock: sharedBlock, recordFront: true)
                }
            }
        }
    }

    private func decide(_ identity: AppIdentity, windowTitle: String?, secureFieldFocused: Bool, sharedBlock: ShareGate?, recordFront: Bool) {
        let frontGate = ShareGate(app: identity, windowTitle: windowTitle, secureFieldFocused: secureFieldFocused)
        let next = frontGate.isOpen ? (sharedBlock ?? .open) : frontGate
        let moved = recordFront && (front.app != identity || front.windowTitle != windowTitle)
        if recordFront { front = (identity, windowTitle) }
        applyGate(next, moved: moved)
    }

    private func applyGate(_ next: ShareGate, moved: Bool) {
        let wasFirst = !hasEvaluatedGate
        let wasPending = isGatePending
        hasEvaluatedGate = true
        isGatePending = false
        if !next.isOpen { cancelDwell() }
        if wasFirst || wasPending || next != gate {
            gate = next
            emit(.gate(next))
        }
        if next.isOpen, moved { emit(.focus) }
    }

    // MARK: Accessibility

    /// Evaluates shared browsers and shared targets (both focused element and all non-minimized
    /// windows, so background auth/vault/private windows in a shared app never leak while another
    /// app is frontmost). Returns nil if superseded (`stillCurrent()` becomes false).
    private nonisolated static func evaluateSharedContext(
        targets: [TargetSnapshot],
        browsers: [(pid: pid_t, bundleID: String, name: String)],
        skipFocusPID: pid_t?,
        stillCurrent: () -> Bool
    ) -> ShareGate? {
        for browser in browsers {
            guard stillCurrent() else { return nil }
            if hasPrivateWindow(pid: browser.pid, bundleID: browser.bundleID) {
                return .blocked(.privateWindow, app: browser.name)
            }
        }
        for target in targets {
            guard stillCurrent() else { return nil }
            if target.pid != skipFocusPID {
                let focus = Self.focus(of: target.pid)
                let focusGate = ShareGate(app: target.identity, windowTitle: focus.windowTitle, secureFieldFocused: focus.secure)
                if !focusGate.isOpen { return focusGate }
            }
            let secondaryGate = checkNonMinimizedWindows(pid: target.pid, app: target.identity)
            if !secondaryGate.isOpen { return secondaryGate }
        }
        return .open
    }

    /// Checks a list of non-minimized window titles for a shared app. Browsers fail closed on nil
    /// or empty titles; non-browsers reject any private or auth-prompt title (e.g. secondary passkey
    /// or vault dialogs in a multi-window capture).
    nonisolated static func checkSecondaryWindowTitles(_ titles: [String?], app: AppIdentity) -> ShareGate {
        let isBrowser = WindowExclusion.isBrowserBundle(app.bundleID)
        for title in titles {
            if isBrowser {
                guard let bundleID = app.bundleID else { return .blocked(.privateWindow, app: app.name) }
                if isBlockedBrowserTitle(title, bundleID: bundleID) {
                    let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    if !trimmed.isEmpty, WindowExclusion.checkWindowTitle(trimmed, bundleID: bundleID) == .excludedApp {
                        return .blocked(.excludedApp, app: app.name)
                    }
                    return .blocked(.privateWindow, app: app.name)
                }
            } else if let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
                switch WindowExclusion.checkWindowTitle(trimmed, bundleID: app.bundleID) {
                case .privateWindow: return .blocked(.privateWindow, app: app.name)
                case .excludedApp: return .blocked(.excludedApp, app: app.name)
                case nil: break
                }
            }
        }
        return .open
    }

    private nonisolated static func checkNonMinimizedWindows(pid: pid_t, app: AppIdentity) -> ShareGate {
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 0.5)
        var value: AnyObject?
        guard AXUIElementCopyAttributeValue(application, kAXWindowsAttribute as CFString, &value) == .success,
            let windows = value as? [AXUIElement]
        else {
            return WindowExclusion.isBrowserBundle(app.bundleID) ? .blocked(.privateWindow, app: app.name) : .open
        }
        var titles: [String?] = []
        for window in windows {
            var minimized: AnyObject?
            AXUIElementCopyAttributeValue(window, kAXMinimizedAttribute as CFString, &minimized)
            guard minimized as? Bool != true else { continue }
            var title: AnyObject?
            if AXUIElementCopyAttributeValue(window, kAXTitleAttribute as CFString, &title) == .success {
                titles.append(title as? String)
            } else {
                titles.append(nil)
            }
        }
        return checkSecondaryWindowTitles(titles, app: app)
    }

    /// Synchronous off-main AX focus and browser-window check used before starting capture.
    package nonisolated static func evaluateFocus(app: AppIdentity, pid: pid_t) -> ShareGate {
        guard AXIsProcessTrusted() else { return .blocked(.secureField, app: app.name) }
        if WindowExclusion.isExcludedApp(bundleID: app.bundleID, appName: app.name) {
            return .blocked(.excludedApp, app: app.name)
        }
        let focus = Self.focus(of: pid)
        let gate = ShareGate(app: app, windowTitle: focus.windowTitle, secureFieldFocused: focus.secure)
        guard gate.isOpen else { return gate }
        return checkNonMinimizedWindows(pid: pid, app: app)
    }

    /// Whether a non-minimized browser window title fails closed (nil/empty/private/auth prompt).
    nonisolated static func isBlockedBrowserTitle(_ title: String?, bundleID: String) -> Bool {
        guard let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return true }
        return WindowExclusion.checkWindowTitle(trimmed, bundleID: bundleID) != nil
    }

    /// Whether a password field has the focus, and the focused window's title. Roles and a title
    /// only: no value is asked for. Nil when the title cannot be read (never coalesced to "").
    private nonisolated static func focus(of pid: pid_t) -> (secure: Bool, windowTitle: String?) {
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 0.5)
        func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
            var value: AnyObject?
            return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
        }
        func element(_ object: AnyObject?) -> AXUIElement? {
            guard let object, CFGetTypeID(object) == AXUIElementGetTypeID() else { return nil }
            return unsafeDowncast(object, to: AXUIElement.self)
        }
        let focused = element(attribute(application, kAXFocusedUIElementAttribute))
        let secure = focused.map {
            attribute($0, kAXSubroleAttribute) as? String == kAXSecureTextFieldSubrole || attribute($0, kAXRoleAttribute) as? String == "AXSecureTextField"
        } ?? false
        let window = element(attribute(application, kAXFocusedWindowAttribute)) ?? element(attribute(application, kAXMainWindowAttribute))
        let title = window.flatMap { attribute($0, kAXTitleAttribute) as? String }
        return (secure, title)
    }

    /// Whether any non-minimized window of this browser is private, an auth prompt, or unreadable/empty.
    /// True when its windows cannot be read: what cannot be checked is not captured.
    private nonisolated static func hasPrivateWindow(pid: pid_t, bundleID: String) -> Bool {
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 0.5)
        var value: AnyObject?
        guard AXUIElementCopyAttributeValue(application, kAXWindowsAttribute as CFString, &value) == .success, let windows = value as? [AXUIElement] else { return true }
        return windows.contains { window in
            var minimized: AnyObject?
            AXUIElementCopyAttributeValue(window, kAXMinimizedAttribute as CFString, &minimized)
            guard minimized as? Bool != true else { return false }
            var title: AnyObject?
            guard AXUIElementCopyAttributeValue(window, kAXTitleAttribute as CFString, &title) == .success else { return true }
            return isBlockedBrowserTitle(title as? String, bundleID: bundleID)
        }
    }

    private func observe(_ pid: pid_t) {
        var created: AXObserver?
        let callback: AXObserverCallback = { _, _, _, context in
            guard let context else { return }
            // The observer's source is on the main run loop.
            MainActor.assumeIsolated { Unmanaged<OnboardInteractionMonitor>.fromOpaque(context).takeUnretainedValue().focusChanged() }
        }
        guard AXObserverCreate(pid, callback, &created) == .success, let created else { return }
        let application = AXUIElementCreateApplication(pid)
        let context = Unmanaged.passUnretained(self).toOpaque()
        for notification in [kAXFocusedUIElementChangedNotification, kAXFocusedWindowChangedNotification, kAXMainWindowChangedNotification, kAXTitleChangedNotification] {
            AXObserverAddNotification(created, application, notification as CFString, context)
        }
        CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(created), .defaultMode)
        observers.append(created)
    }

    private func unobserve() {
        for observer in observers {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .defaultMode)
        }
        observers.removeAll()
    }

    private func focusChanged() {
        guard let app = NSWorkspace.shared.frontmostApplication else {
            let gen = bumpGeneration()
            readSharedTargets(generation: gen)
            return
        }
        if app.processIdentifier == getpid() {
            let gen = bumpGeneration()
            readSharedTargets(generation: gen)
            return
        }
        let identity = AppIdentity(name: app.localizedName ?? "", bundleID: app.bundleIdentifier)
        guard !WindowExclusion.isExcludedApp(bundleID: identity.bundleID, appName: identity.name) else {
            _ = bumpGeneration()
            decide(identity, windowTitle: nil, secureFieldFocused: false, sharedBlock: nil, recordFront: true)
            return
        }
        read(identity, pid: app.processIdentifier)
    }
}
