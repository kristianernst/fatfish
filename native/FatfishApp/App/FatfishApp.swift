import AppKit
import Darwin
import FatfishAppKit
import FatfishCore
import FatfishOnboard
import SwiftUI

// fatfish.app: the timeline window, the fish in the menu bar, customizable global shortcuts
// (default Left ⌥ + Right ⌥ to capture the front window, ⌃⌥⌘O to explain a task). All of its
// data comes from the installed fatfish CLI (FatfishTransport). Unattended modes:
//   --ocr-stdin                           read a PNG from stdin, emit one JSON OCR line, then exit
//   --synthetic, or FATFISH_SYNTHETIC=1   made-up data; no fatfish, journal, key or window is read
//   --snapshot-dir <dir>                  write every surface as a PNG over synthetic data, then quit
//   --synthetic --bench-onboard           measure the interview offscreen without live inputs
@main
enum FatfishEntrypoint {
    static func main() {
        // Security Invariant #9: intercept `--ocr-stdin` BEFORE SwiftUI, NSApplication,
        // AppDelegate, AppModel, or FatfishTransport ever initialize.
        if CommandLine.arguments.contains("--ocr-stdin") {
            Darwin.exit(OCRCommand.runFromStdin())
        }
        if CommandLine.arguments.contains("--bench-onboard"), !LaunchOptions.current.synthetic {
            FileHandle.standardError.write(Data("bench-onboard requires --synthetic\n".utf8))
            Darwin.exit(2)
        }
        FatfishApp.main()
    }
}

struct FatfishApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate

    var body: some Scene {
        Settings { EmptyView() }
            .commands {
                CommandGroup(after: .appInfo) {
                    Button("Check for Updates…") {
                        delegate.openUpdates()
                    }
                }
                CommandGroup(replacing: .appSettings) {
                    Button("Settings…") {
                        delegate.openSettings()
                    }.keyboardShortcut(",")
                }
                CommandGroup(replacing: .appTermination) {
                    Button("Quit fatfish") {
                        delegate.quitApp()
                    }.keyboardShortcut("q")
                }
                CommandGroup(replacing: .newItem) {
                    Button("New note") {
                        delegate.showTimeline()
                        if !delegate.model.isNotInitialized {
                            delegate.model.sheet = .note
                        }
                    }.keyboardShortcut("n")
                }
                CommandGroup(after: .textEditing) {
                    Button("Search") {
                        delegate.showTimeline()
                        if !delegate.model.showsFirstRunSetup {
                            delegate.model.isShowingOnboard = false
                            delegate.model.focusSearch()
                        }
                    }.keyboardShortcut("k")
                    Button("Copy Link") {
                        delegate.model.copyCurrentLink()
                    }.keyboardShortcut("l", modifiers: [.command, .shift])
                }
                CommandMenu("Capture") {
                    captureCommandButton(
                        baseTitle: "Capture front window",
                        binding: delegate.model.captureShortcut
                    ) {
                        Task { await delegate.model.capture() }
                    }
                    captureCommandButton(
                        baseTitle: "Explain a task…",
                        binding: delegate.model.onboardShortcut
                    ) {
                        delegate.explainTask()
                    }
                    Button("Saved tasks…") {
                        delegate.showTimeline()
                        delegate.model.openSavedTasks()
                    }
                    .disabled(delegate.model.isNotInitialized)
                    Divider()
                    Button("Refresh") {
                        Task { await delegate.model.manualRefresh() }
                    }.keyboardShortcut("r")
                }
            }
    }

    @ViewBuilder
    private func captureCommandButton(
        baseTitle: String,
        binding: ShortcutBinding,
        action: @escaping () -> Void
    ) -> some View {
        switch binding {
        case .bothOptions:
            Button("\(baseTitle) (\(binding.displayLabel))", action: action)
        case .keyCombo(_, let modifiers):
            if let key = binding.menuKeyEquivalent, let char = key.first, key.count == 1 {
                Button(baseTitle, action: action)
                    .keyboardShortcut(KeyEquivalent(char), modifiers: modifiers.swiftUIEventModifiers)
            } else {
                Button("\(baseTitle) (\(binding.displayLabel))", action: action)
            }
        }
    }
}

private extension ShortcutModifiers {
    var swiftUIEventModifiers: EventModifiers {
        var result: EventModifiers = []
        if contains(.control) { result.insert(.control) }
        if contains(.option) { result.insert(.option) }
        if contains(.shift) { result.insert(.shift) }
        if contains(.command) { result.insert(.command) }
        return result
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    let model = AppModel(options: .current)
    private var statusBar: StatusBarController?
    private var timelineWindow: TimelineWindowController?
    private var hud: FloatingHUDPanel?
    private let hudHold = HUDHold()
    private var edgeGlow: OnboardEdgeGlowPanel?
    private var orb: OnboardHUDPanel?
    private var screenObserver: (any NSObjectProtocol)?
    private var wakeObserver: (any NSObjectProtocol)?
    private var accessibilityObserver: (any NSObjectProtocol)?
    private var orbShrinkTask: Task<Void, Never>?
    private var edgeGlowTeardownTask: Task<Void, Never>?

    func applicationDidFinishLaunching(_: Notification) {
        if CommandLine.arguments.contains("--bench-onboard") {
            NSApp.setActivationPolicy(.prohibited)
            Task { exit(await OnboardBenchmark.run()) }
            return
        }
        if let directory = LaunchOptions.current.snapshotDirectory {
            NSApp.setActivationPolicy(.prohibited)
            Task { exit(await Snapshot.write(to: directory)) }
            return
        }
        if let directory = LaunchOptions.current.qaDirectory {
            NSApp.setActivationPolicy(.prohibited)
            Task { exit(await QACapture.run(to: directory)) }
            return
        }
        if LaunchOptions.current.background {
            NSApp.setActivationPolicy(.accessory)
        }
        // Intercept kAEQuitApplication (including System Settings' "Quit & Reopen" after granting
        // Screen Recording) so open modal sheets (Settings / New note) are dismissed cleanly instead
        // of causing AppKit to veto quit with an error beep.
        NSAppleEventManager.shared().setEventHandler(
            self,
            andSelector: #selector(handleQuitAppleEvent(_:withReplyEvent:)),
            forEventClass: AEEventClass(kCoreEventClass),
            andEventID: AEEventID(kAEQuitApplication))

        wakeObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [model] _ in
            Task { @MainActor in
                model.schedulePermissionRefresh()
                await model.checkForUpdatesIfStale()
                await model.syncEnabledFeeders(force: false)
            }
        }
        if !LaunchOptions.current.synthetic {
            accessibilityObserver = DistributedNotificationCenter.default().addObserver(
                forName: PermissionProbe.accessibilityNotificationName, object: nil, queue: .main
            ) { [model] _ in
                Task { @MainActor in
                    model.schedulePermissionRefresh()
                }
            }
        }

        // The fish silhouette from the bundle, drawn in the menu bar's own colour.
        let fish = NSImage(named: "MenuBarIcon") ?? NSImage(systemSymbolName: "fish", accessibilityDescription: nil) ?? NSImage()
        statusBar = StatusBarController(
            fish: fish,
            open: { [weak self] in self?.showTimeline() },
            openSettings: { [weak self] in self?.openSettings(.sources) },
            setCapture: { [weak self] on in
                Task { @MainActor [weak self] in
                    guard let self, model.captureMenuState.canChange, on != model.captureOn else { return }
                    if !(await model.setAllCapture(on)), let message = model.notice {
                        showTimeline()
                        model.showToast(message)
                    }
                }
            },
            setWindowsPaused: { [model] paused in model.setWindowsPaused(paused) },
            capture: { [model] in Task { await model.capture() } },
            onboard: { [weak self] in self?.explainTask() },
            checkForUpdates: { [weak self] in self?.openUpdates() },
            quit: { [weak self] in self?.quitApp() }
        )
        model.installHotkeyRegistrar { [weak self] captureBinding, onboardBinding in
            guard let self else { return (false, false) }
            let captureRegistered = GlobalHotkey.register(.capture, binding: captureBinding) { [model = self.model] in
                Task { await model.capture() }
            }
            let onboardRegistered = GlobalHotkey.register(.onboard, binding: onboardBinding) { [weak self] in
                self?.explainTask()
            }
            return (captureRegistered, onboardRegistered)
        }
        model.start()
        if !LaunchOptions.current.synthetic {
            VisionOCR.warmUpInBackground()
        }
        follow()
        if !LaunchOptions.current.background {
            showTimeline()
        }
    }

    func applicationDockMenu(_ sender: NSApplication) -> NSMenu? {
        statusBar?.makeDockMenu()
    }

    func applicationDidBecomeActive(_: Notification) {
        model.schedulePermissionRefresh()
    }

    /// A quit that would lose an uncommitted draft is held once: the window says so, and asks.
    func applicationShouldTerminate(_: NSApplication) -> NSApplication.TerminateReply {
        guard !model.onboard.mayQuit() else { return .terminateNow }
        model.isShowingOnboard = true
        showTimeline()
        return .terminateCancel
    }

    func applicationWillTerminate(_: Notification) {
        GlobalHotkey.unregisterAll()
        if let wakeObserver {
            NSWorkspace.shared.notificationCenter.removeObserver(wakeObserver)
            self.wakeObserver = nil
        }
        if let accessibilityObserver {
            DistributedNotificationCenter.default().removeObserver(accessibilityObserver)
            self.accessibilityObserver = nil
        }
        hud?.hide()
        hud = nil
        hideOrb()
        timelineWindow?.close()
        timelineWindow = nil
        model.shutdown()
    }

    /// Dismisses non-blocking sheets (Settings / New note) before terminating so neither `⌘Q`,
    /// the menu bar Quit item, nor System Settings' "Quit & Reopen" ever plays a modal error beep.
    @discardableResult
    private func requestQuit() -> Bool {
        guard model.onboard.mayQuit() else {
            model.isShowingOnboard = true
            showTimeline()
            return false
        }
        model.sheet = nil
        RelaunchHelper.dismissModalSheets(in: NSApp.windows)
        NSApp.terminate(nil)
        return true
    }

    func quitApp() {
        requestQuit()
    }

    @objc private func handleQuitAppleEvent(_ event: NSAppleEventDescriptor, withReplyEvent reply: NSAppleEventDescriptor) {
        if !requestQuit() {
            reply.setParam(NSAppleEventDescriptor(int32: Int32(userCanceledErr)), forKeyword: AEKeyword(keyErrorNumber))
        }
    }

    func openSettings(_ tab: AppModel.SettingsTab = .sources) {
        showTimeline()
        model.openSettings(tab)
    }

    func openUpdates() {
        showTimeline()
        model.openSettings(.updates)
        if model.updateState.availableUpdate == nil {
            Task { await model.checkForUpdates(manual: true) }
        }
    }

    /// Stay running in the Dock and menu bar when the window closes so hotkeys keep working.
    func applicationShouldTerminateAfterLastWindowClosed(_: NSApplication) -> Bool { false }

    func applicationShouldHandleReopen(_: NSApplication, hasVisibleWindows _: Bool) -> Bool {
        showTimeline()
        return false
    }

    func application(_: NSApplication, open urls: [URL]) {
        guard let url = urls.first(where: { $0.scheme?.lowercased() == "fatfish" }) else { return }
        showTimeline()
        Task { await model.openFatfishURL(url) }
    }

    func showTimeline() {
        if NSApp.activationPolicy() != .regular {
            NSApp.setActivationPolicy(.regular)
        }
        NSApp.activate()
        if let existing = timelineWindow {
            existing.window?.makeKeyAndOrderFront(nil)
            return
        }
        let controller = TimelineWindowController(model: model) { [weak self] in
            self?.timelineWindow = nil
            self?.model.windowClosed()
        }
        timelineWindow = controller
        model.windowOpened()
        controller.showWindow(nil)
        controller.window?.makeKeyAndOrderFront(nil)
    }

    func explainTask() {
        // Pick the front app before activating our own window. A direct
        // hotkey launch should construct only the interview.
        Task {
            await model.explainTask()
            showTimeline()
        }
    }

    /// Resolves the display holding the shared window (in CG top-left points), falling back to main/first.
    private func targetScreen() -> NSScreen? {
        if let rect = model.onboard.sharedContentRect, !rect.isEmpty,
            let primaryHeight = NSScreen.screens.first?.frame.height
        {
            let center = NSPoint(x: rect.midX, y: primaryHeight - rect.midY)
            if let match = NSScreen.screens.first(where: { $0.frame.contains(center) }) {
                return match
            }
        }
        return NSScreen.main ?? NSScreen.screens.first
    }

    /// Keeps HUD and edge-glow panels aligned after display changes, Dock/menu bar shifts, or resolution changes.
    private func repositionOnboardPanels() {
        guard model.onboard.flow.showsHUD, let screen = targetScreen() else { return }
        edgeGlow?.setFrame(screen.frame, display: true)
        orb?.place(size: OrbHUD.size(of: model.onboard.surface), in: screen.visibleFrame, inset: Metric.orbInset)
        // Explicit z-order: orb must always stay above the full-screen edge glow panel.
        orb?.orderFrontRegardless()
    }

    /// Keep the orb available while paused. The edge only glows during capture.
    private func followOnboard() {
        guard model.onboard.flow.showsHUD, let screen = targetScreen() else { return hideOrb() }
        if screenObserver == nil {
            screenObserver = NotificationCenter.default.addObserver(
                forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.repositionOnboardPanels() }
            }
        }
        if model.onboard.showsCaptureGlow {
            edgeGlowTeardownTask?.cancel()
            edgeGlowTeardownTask = nil
            if edgeGlow == nil {
                let panel = OnboardEdgeGlowPanel()
                panel.show(EdgeGlowHost().environment(model), covering: screen.frame)
                edgeGlow = panel
                orb?.orderFrontRegardless()
            } else if edgeGlow?.frame != screen.frame {
                edgeGlow?.setFrame(screen.frame, display: true)
                orb?.orderFrontRegardless()
            }
        } else if edgeGlow != nil, edgeGlowTeardownTask == nil {
            // Reclaim the full-screen Retina backing IOSurface once the 0.8s fade-out completes during pause.
            edgeGlowTeardownTask = Task { [weak self] in
                try? await Task.sleep(for: .milliseconds(850))
                guard let self, !Task.isCancelled, !self.model.onboard.showsCaptureGlow else { return }
                self.edgeGlow?.hide()
                self.edgeGlow = nil
                self.edgeGlowTeardownTask = nil
            }
        }
        let size = OrbHUD.size(of: model.onboard.surface)
        guard let orb else {
            let panel = OnboardHUDPanel()
            panel.show(OrbHUDHost { [weak self] in self?.explainTask() }.environment(model), size: size, in: screen.visibleFrame, inset: Metric.orbInset)
            orb = panel
            return
        }
        let fitted = OnboardHUDPanel.frame(for: size, in: screen.visibleFrame, inset: Metric.orbInset)
        guard orb.frame != fitted else { return }
        orbShrinkTask?.cancel()
        orbShrinkTask = nil
        if fitted.width >= orb.frame.width, fitted.height >= orb.frame.height {
            orb.place(size: size, in: screen.visibleFrame, inset: Metric.orbInset)
            orb.orderFrontRegardless()
        } else {
            // Shrinking waits for what is folding away to finish.
            let surface = model.onboard.surface
            orbShrinkTask = Task { [weak self] in
                try? await Task.sleep(for: .milliseconds(450))
                guard let self, !Task.isCancelled,
                    self.model.onboard.flow.showsHUD,
                    self.model.onboard.surface == surface,
                    let currentScreen = self.targetScreen()
                else { return }
                self.orb?.place(size: size, in: currentScreen.visibleFrame, inset: Metric.orbInset)
                self.orb?.orderFrontRegardless()
                self.orbShrinkTask = nil
            }
        }
    }

    private func hideOrb() {
        orbShrinkTask?.cancel()
        orbShrinkTask = nil
        edgeGlowTeardownTask?.cancel()
        edgeGlowTeardownTask = nil
        if let screenObserver {
            NotificationCenter.default.removeObserver(screenObserver)
            self.screenObserver = nil
        }
        edgeGlow?.hide()
        edgeGlow = nil
        orb?.hide()
        orb = nil
    }

    /// Keeps the fish and the lazy panels in step with the model.
    private func follow() {
        withObservationTracking {
            followOnboard()
            statusBar?.state = model.fishState
            statusBar?.captureState = model.captureMenuState
            statusBar?.availableUpdate = model.updateState.availableUpdate
            statusBar?.captureShortcut = model.captureShortcut
            statusBar?.onboardShortcut = model.onboardShortcut
            if model.hud != nil || hudHold.preview != nil {
                if hud == nil {
                    let panel = FloatingHUDPanel()
                    panel.show(AppshotHUDHost().environment(model).environment(hudHold), size: Metric.hudPanel)
                    hud = panel
                }
            } else if let existing = hud {
                existing.hide()
                hud = nil
            }
        } onChange: { [weak self] in
            Task { @MainActor in self?.follow() }
        }
    }
}

/// Constructs the real timeline `NSWindow` shared by `TimelineWindowController` and `QACapture`
/// so QA invariants always exercise the exact production window configuration.
@MainActor
func makeTimelineWindow(model: AppModel) -> (window: NSWindow, sizingOptions: NSHostingSizingOptions) {
    let hosting = NSHostingController(rootView: TimelineWindowView().environment(model))
    // Keep NSWindow's explicit default content size (1080x720) rather than letting SwiftUI's
    // minSize shrink the initial window down to ~800pt.
    hosting.sizingOptions = []
    let window = NSWindow(contentViewController: hosting)
    window.title = "fatfish"
    window.titleVisibility = .hidden
    window.setContentSize(Metric.window)
    window.minSize = Metric.minWindow
    window.styleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
    window.toolbarStyle = .unified
    // Clear, so the behind-window vibrancy WindowBackdrop paints shows the desktop through.
    // WindowBackdrop paints the solid canvas itself under Reduce Transparency or Increase Contrast.
    window.isOpaque = false
    window.backgroundColor = .clear
    // Swift ARC owns the window via TimelineWindowController; false prevents unbalanced autorelease.
    window.isReleasedWhenClosed = false
    return (window, hosting.sizingOptions)
}

/// On-demand AppKit window controller hosting `TimelineWindowView`. Tears down the window,
/// `NSHostingController`, toolbar, and backing buffers completely on close so menu-bar idle
/// `phys_footprint` drops cleanly.
private final class TimelineWindowController: NSWindowController, NSWindowDelegate {
    private let onClose: () -> Void
    private var closed = false

    init(model: AppModel, onClose: @escaping () -> Void) {
        self.onClose = onClose
        let (window, _) = makeTimelineWindow(model: model)
        window.center()
        super.init(window: window)
        window.delegate = self
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is unavailable") }

    func windowWillClose(_: Notification) {
        guard !closed else { return }
        closed = true
        window?.delegate = nil
        window?.toolbar = nil
        window?.contentViewController = nil
        onClose()
    }
}
