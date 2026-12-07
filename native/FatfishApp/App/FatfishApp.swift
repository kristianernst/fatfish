import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

// fatfish.app: the timeline window, the fish in the menu bar, and ⌃⌥⌘F to capture the front
// window. All of its data comes from the installed fatfish CLI (FatfishTransport). Unattended modes:
//   --synthetic, or FATFISH_SYNTHETIC=1   made-up data; no fatfish, journal, key or window is read
//   --snapshot-dir <dir>                  write every surface as a PNG over synthetic data, then quit
@main
struct FatfishApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate

    var body: some Scene {
        Settings { EmptyView() }
            .commands {
                CommandGroup(replacing: .appSettings) {
                    Button("Settings…") {
                        delegate.showTimeline()
                        delegate.model.sheet = .settings
                    }.keyboardShortcut(",")
                }
                CommandGroup(replacing: .newItem) {
                    Button("New note") {
                        delegate.showTimeline()
                        delegate.model.sheet = .note
                    }.keyboardShortcut("n")
                }
                CommandGroup(after: .textEditing) {
                    Button("Search") {
                        delegate.showTimeline()
                        delegate.model.focusSearch()
                    }.keyboardShortcut("k")
                }
                CommandMenu("Capture") {
                    Button("Capture front window") { Task { await delegate.model.capture() } }
                        .keyboardShortcut("f", modifiers: [.control, .option, .command])
                }
            }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    let model = AppModel(options: .current)
    private var statusBar: StatusBarController?
    private var timelineWindow: TimelineWindowController?
    private var hud: FloatingHUDPanel?

    func applicationDidFinishLaunching(_: Notification) {
        if let directory = LaunchOptions.current.snapshotDirectory {
            Task { exit(await Snapshot.write(to: directory)) }
            return
        }
        // The fish silhouette from the bundle, drawn in the menu bar's own colour.
        let fish = NSImage(named: "MenuBarIcon") ?? NSImage(systemSymbolName: "fish", accessibilityDescription: nil) ?? NSImage()
        statusBar = StatusBarController(
            fish: fish,
            open: { [weak self] in self?.showTimeline() },
            capture: { [model] in Task { await model.capture() } }
        )
        GlobalHotkey.register { [model] in Task { await model.capture() } }
        model.start()
        follow()
        if !LaunchOptions.current.background {
            showTimeline()
        }
    }

    func applicationWillTerminate(_: Notification) {
        hud?.hide()
        hud = nil
        timelineWindow?.close()
        timelineWindow = nil
        model.shutdown()
    }

    /// A menu bar app stays when its window closes.
    func applicationShouldTerminateAfterLastWindowClosed(_: NSApplication) -> Bool { false }

    func applicationShouldHandleReopen(_: NSApplication, hasVisibleWindows _: Bool) -> Bool {
        showTimeline()
        return false
    }

    func showTimeline() {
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

    /// Keeps the fish and the lazy HUD panel in step with the model.
    private func follow() {
        withObservationTracking {
            statusBar?.state = model.fishState
            if model.hud != nil {
                if hud == nil {
                    let panel = FloatingHUDPanel()
                    panel.show(AppshotHUDHost().environment(model), size: Metric.hudPanel)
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

/// On-demand AppKit window controller hosting `TimelineWindowView`. Tears down the window,
/// `NSHostingController`, toolbar, and backing buffers completely on close so menu-bar idle
/// `phys_footprint` drops cleanly.
private final class TimelineWindowController: NSWindowController, NSWindowDelegate {
    private let onClose: () -> Void
    private var closed = false

    init(model: AppModel, onClose: @escaping () -> Void) {
        self.onClose = onClose
        let hosting = NSHostingController(rootView: TimelineWindowView().environment(model))
        let window = NSWindow(contentViewController: hosting)
        window.title = "fatfish"
        window.setContentSize(Metric.window)
        window.minSize = NSSize(width: 820, height: 520)
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
        window.toolbarStyle = .unified
        // Swift ARC owns the window via TimelineWindowController; false prevents unbalanced autorelease.
        window.isReleasedWhenClosed = false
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
