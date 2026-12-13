import AppKit
import FatfishCore
import Testing

@testable import FatfishAppKit

@Suite @MainActor struct StatusBarControllerTests {
    @Test func updateMenuItemUpdatesDynamicallyAndInvokesCallbacks() throws {
        _ = NSApplication.shared
        var settingsClicks = 0
        var updateClicks = 0
        var quitClicks = 0

        let controller = StatusBarController(
            fish: NSImage(),
            statusItem: nil,
            open: {},
            openSettings: { settingsClicks += 1 },
            setCapture: { _ in },
            setWindowsPaused: { _ in },
            capture: {},
            onboard: {},
            checkForUpdates: { updateClicks += 1 },
            quit: { quitClicks += 1 })

        let settingsIndex = controller.menu.index(of: controller.settingsItem)
        #expect(settingsIndex >= 0)
        #expect(controller.settingsItem.title == "Capture settings…")
        controller.menu.performActionForItem(at: settingsIndex)
        #expect(settingsClicks == 1)

        #expect(controller.updateItem.title == "Check for updates…")
        let updateIndex = controller.menu.index(of: controller.updateItem)
        #expect(updateIndex >= 0)
        controller.menu.performActionForItem(at: updateIndex)
        #expect(updateClicks == 1)

        let update = ReleaseUpdate(version: try #require(AppVersion(parsing: "0.2.1")))
        controller.availableUpdate = update
        #expect(controller.updateItem.title == "Update available (v0.2.1)…")
        controller.menu.performActionForItem(at: updateIndex)
        #expect(updateClicks == 2)

        controller.availableUpdate = nil
        #expect(controller.updateItem.title == "Check for updates…")

        let quitIndex = controller.menu.indexOfItem(withTitle: "Quit fatfish")
        #expect(quitIndex >= 0)
        controller.menu.performActionForItem(at: quitIndex)
        #expect(quitClicks == 1)

        // Default shortcuts: Left ⌥ + Right ⌥ for capture, ⌃⌥⌘O for onboard.
        #expect(controller.captureItem.title == "Capture front window (Left ⌥ + Right ⌥)")
        #expect(controller.captureItem.keyEquivalent.isEmpty)
        #expect(controller.onboardItem.title == "Explain a task…")
        #expect(controller.onboardItem.keyEquivalent == "o")
        #expect(controller.onboardItem.keyEquivalentModifierMask == [.control, .option, .command])

        // Switching bindings updates titles and key equivalents dynamically.
        controller.captureShortcut = .classicCapture
        #expect(controller.captureItem.title == "Capture front window")
        #expect(controller.captureItem.keyEquivalent == "f")
        #expect(controller.captureItem.keyEquivalentModifierMask == [.control, .option, .command])

        controller.onboardShortcut = .bothOptions
        #expect(controller.onboardItem.title == "Explain a task… (Left ⌥ + Right ⌥)")
        #expect(controller.onboardItem.keyEquivalent.isEmpty)
        #expect(controller.onboardItem.keyEquivalentModifierMask.isEmpty)
    }

    @Test func fishAndDockShareCaptureActionsAndRespectChangesWhileOpen() throws {
        _ = NSApplication.shared
        var switches: [Bool] = []
        var pauses: [Bool] = []
        var actions: [String] = []
        let controller = StatusBarController(
            fish: NSImage(), statusItem: nil, open: {},
            openSettings: { actions.append("settings") },
            setCapture: { switches.append($0) },
            setWindowsPaused: { pauses.append($0) },
            capture: { actions.append("window") },
            onboard: { actions.append("onboard") })
        let menu = controller.menu
        menu.update()
        #expect(!controller.captureToggleItem.isEnabled)
        #expect(controller.pauseItem.isHidden)
        let off = CaptureMenuState(isOn: false, canChange: true, canPause: false)
        controller.captureState = off
        #expect(controller.captureToggleItem.state == .off)
        #expect(controller.captureToggleItem.subtitle?.contains("screenshots") == true)
        menu.performActionForItem(at: menu.index(of: controller.captureToggleItem))
        #expect(switches == [true])

        controller.captureState = CaptureMenuState(isOn: true, canChange: true, canPause: true)
        controller.state = .attention("Allow Screen Recording for window pictures")
        #expect(controller.captureToggleItem.state == .on)
        #expect(!controller.pauseItem.isHidden)
        #expect(controller.pauseItem.title == "Pause windows for 30 min")
        let dock = controller.makeDockMenu()
        #expect(dock.items.map(\.title) == [
            "Capture", "Pause windows for 30 min", controller.captureItem.title,
            "Explain a task…", "Capture settings…",
        ])
        #expect(controller.captureItem.menu === menu)
        for index in 0..<dock.items.count {
            dock.performActionForItem(at: index)
        }
        #expect(switches == [true, false])
        #expect(pauses == [true])
        #expect(actions == ["window", "onboard", "settings"])

        controller.captureState = CaptureMenuState(
            isOn: true, canChange: true, canPause: true, pausedUntil: Date.now.addingTimeInterval(1795))
        #expect(controller.pauseItem.title == "Resume window capture (30m left)")
        menu.performActionForItem(at: menu.index(of: controller.pauseItem))
        #expect(pauses == [true, false])
        controller.captureState = off
        dock.performActionForItem(at: 0)
        dock.performActionForItem(at: 1)
        #expect(switches == [true, false])
        #expect(pauses == [true, false])
        #expect(controller.makeDockMenu().items.count == 4)
    }

    @Test func dismissModalSheetsReturnsZeroWhenNoSheetsAttached() {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 120), styleMask: .titled, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        #expect(RelaunchHelper.dismissModalSheets(in: [window]) == 0)
    }
}
