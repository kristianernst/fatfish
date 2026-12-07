import AppKit
import ApplicationServices
import FatfishCore

/// What the pointer and the focus do during an `/onboard` capture: clicks, where the pointer rests,
/// and which window is in front. It decides the ShareGate each time the front app, its window or
/// its focus changes.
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
        /// What is in front may, or may no longer, be captured.
        case gate(ShareGate)
    }

    /// Browsers shared whole. A private window of one is in the frame even behind another window,
    /// so while one is open nothing is captured.
    public var sharedBrowsers: Set<String> = []
    public private(set) var gate = ShareGate.open
    /// The app in front, and its window's title when Accessibility could read it.
    public private(set) var front: (app: AppIdentity, windowTitle: String?) = (AppIdentity(name: ""), nil)

    private let emit: @MainActor (Signal) -> Void
    private var mouseMonitor: Any?
    private var activation: (any NSObjectProtocol)?
    private var observer: AXObserver?
    private var lastMove = ContinuousClock.now
    private var dwellTask: Task<Void, Never>?
    private var generation = 0

    public init(emit: @escaping @MainActor (Signal) -> Void) {
        self.emit = emit
    }

    // The Accessibility observer holds this object unretained.
    isolated deinit { stop() }

    public func start() {
        guard mouseMonitor == nil else { return }
        mouseMonitor = NSEvent.addGlobalMonitorForEvents(matching: Self.eventMask) { [weak self] event in
            // AppKit delivers a monitored event on the main thread.
            let (type, at) = (event.type, CGEvent(source: nil)?.location ?? .zero)
            MainActor.assumeIsolated { self?.pointer(type, at: at) }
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
        dwellTask?.cancel()
        dwellTask = nil
        unobserve()
        generation += 1
    }

    private func pointer(_ type: NSEvent.EventType, at point: CGPoint) {
        guard gate.isOpen else { return }
        switch type {
        case .leftMouseDown: emit(.click(at: point, right: false))
        case .rightMouseDown: emit(.click(at: point, right: true))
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
                if self.gate.isOpen { self.emit(.dwell(at: CGEvent(source: nil)?.location ?? point)) }
            }
        default: break
        }
    }

    /// Another app came to the front: watch its focus, and decide the gate.
    private func frontChanged() {
        unobserve()
        guard let app = NSWorkspace.shared.frontmostApplication, app.processIdentifier != getpid() else { return }
        let identity = AppIdentity(name: app.localizedName ?? "", bundleID: app.bundleIdentifier)
        // An excluded app is shut out at once, and Accessibility never touches it.
        guard !WindowExclusion.isExcludedApp(bundleID: identity.bundleID, appName: identity.name) else {
            generation += 1
            decide(identity, windowTitle: nil, secureFieldFocused: false, privateBrowser: nil)
            return
        }
        if AXIsProcessTrusted() { observe(app.processIdentifier) }
        read(identity, pid: app.processIdentifier)
    }

    /// Reads the focus and the window's title off the main thread: Accessibility blocks on the other app.
    private func read(_ identity: AppIdentity, pid: pid_t) {
        generation += 1
        let generation = generation
        guard AXIsProcessTrusted() else {
            // Accessibility was taken away: a password field can no longer be seen coming, so the gate shuts.
            decide(identity, windowTitle: nil, secureFieldFocused: true, privateBrowser: nil)
            return
        }
        let browsers = NSWorkspace.shared.runningApplications.compactMap { app in
            app.bundleIdentifier.flatMap { sharedBrowsers.contains($0) ? (pid: app.processIdentifier, bundleID: $0, name: app.localizedName ?? "") : nil }
        }
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let focus = Self.focus(of: pid)
            let privateBrowser = browsers.first { Self.hasPrivateWindow(pid: $0.pid, bundleID: $0.bundleID) }?.name
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    // A newer change is already being read.
                    guard let self, self.generation == generation else { return }
                    self.decide(identity, windowTitle: focus.windowTitle, secureFieldFocused: focus.secure, privateBrowser: privateBrowser)
                }
            }
        }
    }

    private func decide(_ identity: AppIdentity, windowTitle: String?, secureFieldFocused: Bool, privateBrowser: String?) {
        let frontGate = ShareGate(app: identity, windowTitle: windowTitle, secureFieldFocused: secureFieldFocused)
        let next = frontGate.isOpen ? privateBrowser.map { ShareGate.blocked(.privateWindow, app: $0) } ?? .open : frontGate
        let moved = front.app != identity || front.windowTitle != windowTitle
        front = (identity, windowTitle)
        if next != gate {
            gate = next
            emit(.gate(next))
        }
        if next.isOpen, moved { emit(.focus) }
    }

    // MARK: Accessibility

    /// Whether a password field has the focus, and the focused window's title. Roles and a title
    /// only: no value is asked for.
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
        return (secure, window.map { attribute($0, kAXTitleAttribute) as? String ?? "" })
    }

    /// Whether a window of this browser that is not minimised is a private one. True when its
    /// windows cannot be read: what cannot be checked is not captured.
    private nonisolated static func hasPrivateWindow(pid: pid_t, bundleID: String) -> Bool {
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 0.5)
        var value: AnyObject?
        guard AXUIElementCopyAttributeValue(application, kAXWindowsAttribute as CFString, &value) == .success, let windows = value as? [AXUIElement] else { return true }
        return windows.contains { window in
            var minimized: AnyObject?
            var title: AnyObject?
            AXUIElementCopyAttributeValue(window, kAXMinimizedAttribute as CFString, &minimized)
            AXUIElementCopyAttributeValue(window, kAXTitleAttribute as CFString, &title)
            return minimized as? Bool != true && WindowExclusion.checkWindowTitle(title as? String ?? "", bundleID: bundleID) == .privateWindow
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
        observer = created
    }

    private func unobserve() {
        guard let observer else { return }
        CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .defaultMode)
        self.observer = nil
    }

    private func focusChanged() {
        guard let app = NSWorkspace.shared.frontmostApplication, app.processIdentifier != getpid() else { return }
        read(AppIdentity(name: app.localizedName ?? "", bundleID: app.bundleIdentifier), pid: app.processIdentifier)
    }
}
