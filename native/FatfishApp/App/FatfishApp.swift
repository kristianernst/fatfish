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
    static let timelineID = "timeline"

    @NSApplicationDelegateAdaptor private var delegate: AppDelegate

    var body: some Scene {
        Window("fatfish", id: Self.timelineID) {
            TimelineWindowView().environment(delegate.model)
        }
        .defaultSize(Metric.window)
        // The window opens with the app every time, so the menu bar can always bring it back.
        .restorationBehavior(.disabled)
        .defaultLaunchBehavior(LaunchOptions.current.snapshotDirectory == nil ? .presented : .suppressed)
        .commands {
            CommandGroup(replacing: .appSettings) {
                Button("Settings…") { delegate.model.sheet = .settings }.keyboardShortcut(",")
            }
            CommandGroup(replacing: .newItem) {
                Button("New note") { delegate.model.sheet = .note }.keyboardShortcut("n")
            }
            CommandGroup(after: .textEditing) {
                Button("Search") { delegate.model.focusSearch() }.keyboardShortcut("k")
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
    private let hud = FloatingHUDPanel()
    private var hudShown = false

    func applicationDidFinishLaunching(_: Notification) {
        if let directory = LaunchOptions.current.snapshotDirectory {
            Task { exit(await Snapshot.write(to: directory)) }
            return
        }
        // The fish silhouette from the bundle, drawn in the menu bar's own colour.
        let fish = NSImage(named: "MenuBarIcon") ?? NSImage(systemSymbolName: "fish", accessibilityDescription: nil) ?? NSImage()
        statusBar = StatusBarController(fish: fish, open: { [weak self] in self?.showTimeline() }, capture: { [model] in Task { await model.capture() } })
        GlobalHotkey.register { [model] in Task { await model.capture() } }
        model.start()
        follow()
    }

    /// A menu bar app stays when its window closes.
    func applicationShouldTerminateAfterLastWindowClosed(_: NSApplication) -> Bool { false }

    func applicationShouldHandleReopen(_: NSApplication, hasVisibleWindows _: Bool) -> Bool {
        showTimeline()
        return false
    }

    private func showTimeline() {
        NSApp.activate()
        model.showTimeline?()
    }

    /// Keeps the fish and the HUD panel in step with the model.
    private func follow() {
        withObservationTracking {
            statusBar?.state = model.fishState
            let showing = model.hud != nil
            if showing, !hudShown { hud.show(AppshotHUDHost().environment(model), size: Metric.hudPanel) }
            if !showing, hudShown { hud.hide() }
            hudShown = showing
        } onChange: { [weak self] in
            Task { @MainActor in self?.follow() }
        }
    }
}
