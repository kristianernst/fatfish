import AppKit
import FatfishCore

/// The fish in the menu bar. The bar never shows words or counts: capture's state is a dot on the
/// fish, lime while it runs and amber when something needs the person. Its menu says the rest.
@MainActor
public final class StatusBarController: NSObject, NSMenuDelegate {
    private let item: NSStatusItem?
    private let fish: NSImage
    private let open: () -> Void
    private let openSettings: () -> Void
    private let setCapture: (Bool) -> Void
    private let setWindowsPaused: (Bool) -> Void
    private let capture: () -> Void
    private let onboard: () -> Void
    private let checkForUpdates: () -> Void
    private let quit: () -> Void
    private let note = NSMenuItem()
    let menu: NSMenu
    let captureToggleItem: NSMenuItem
    let pauseItem: NSMenuItem
    let captureItem: NSMenuItem
    let onboardItem: NSMenuItem
    let settingsItem: NSMenuItem
    let updateItem: NSMenuItem

    public var captureState = CaptureMenuState(isOn: false, canChange: false, canPause: false) {
        didSet {
            if captureState != oldValue { renderCapture() }
        }
    }

    public var captureShortcut: ShortcutBinding = .defaultCapture {
        didSet {
            guard captureShortcut != oldValue else { return }
            renderShortcuts()
        }
    }

    public var onboardShortcut: ShortcutBinding = .defaultOnboard {
        didSet {
            guard onboardShortcut != oldValue else { return }
            renderShortcuts()
        }
    }

    public var state = FishState.idle {
        didSet {
            guard state != oldValue else { return }
            render()
        }
    }

    public var availableUpdate: ReleaseUpdate? {
        didSet {
            guard availableUpdate != oldValue else { return }
            renderUpdateItem()
        }
    }

    /// `fish` is the template silhouette from the bundle.
    public convenience init(
        fish: NSImage,
        open: @escaping @MainActor () -> Void,
        openSettings: @escaping @MainActor () -> Void = {},
        setCapture: @escaping @MainActor (Bool) -> Void,
        setWindowsPaused: @escaping @MainActor (Bool) -> Void,
        capture: @escaping @MainActor () -> Void,
        onboard: @escaping @MainActor () -> Void,
        checkForUpdates: @escaping @MainActor () -> Void = {},
        quit: @escaping @MainActor () -> Void = { NSApp.terminate(nil) }
    ) {
        self.init(
            fish: fish,
            statusItem: NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength),
            open: open,
            openSettings: openSettings,
            setCapture: setCapture,
            setWindowsPaused: setWindowsPaused,
            capture: capture,
            onboard: onboard,
            checkForUpdates: checkForUpdates,
            quit: quit)
    }

    init(
        fish: NSImage,
        statusItem: NSStatusItem?,
        open: @escaping @MainActor () -> Void,
        openSettings: @escaping @MainActor () -> Void = {},
        setCapture: @escaping @MainActor (Bool) -> Void,
        setWindowsPaused: @escaping @MainActor (Bool) -> Void,
        capture: @escaping @MainActor () -> Void,
        onboard: @escaping @MainActor () -> Void,
        checkForUpdates: @escaping @MainActor () -> Void = {},
        quit: @escaping @MainActor () -> Void = { NSApp.terminate(nil) }
    ) {
        self.item = statusItem
        self.fish = fish
        self.open = open
        self.openSettings = openSettings
        self.setCapture = setCapture
        self.setWindowsPaused = setWindowsPaused
        self.capture = capture
        self.onboard = onboard
        self.checkForUpdates = checkForUpdates
        self.quit = quit
        self.menu = NSMenu()
        self.captureToggleItem = NSMenuItem(title: "Capture", action: #selector(toggleCapture(_:)), keyEquivalent: "")
        self.pauseItem = NSMenuItem(title: "", action: #selector(togglePause(_:)), keyEquivalent: "")
        self.captureItem = NSMenuItem(title: "Capture front window", action: #selector(captureWindow), keyEquivalent: "")
        self.onboardItem = NSMenuItem(title: "Explain a task…", action: #selector(explainTask), keyEquivalent: "")
        self.settingsItem = NSMenuItem(title: "Capture settings…", action: #selector(openSettingsAction), keyEquivalent: ",")
        self.updateItem = NSMenuItem(title: "Check for updates…", action: #selector(checkUpdates), keyEquivalent: "")
        super.init()
        menu.delegate = self
        menu.autoenablesItems = false
        note.isEnabled = false
        menu.addItem(note)
        captureItem.image = NSImage(systemSymbolName: "viewfinder", accessibilityDescription: nil)
        onboardItem.image = NSImage(systemSymbolName: "text.bubble", accessibilityDescription: nil)
        settingsItem.image = NSImage(systemSymbolName: "slider.horizontal.3", accessibilityDescription: nil)
        for command in captureCommands {
            command.target = self
            menu.addItem(command)
        }
        menu.addItem(.separator())
        menu.addItem(withTitle: "Open fatfish", action: #selector(openApp), keyEquivalent: "").target = self
        updateItem.target = self
        menu.addItem(updateItem)
        menu.addItem(.separator())
        let quitItem = menu.addItem(withTitle: "Quit fatfish", action: #selector(quitApp), keyEquivalent: "q")
        quitItem.target = self
        item?.menu = menu
        renderCapture()
        render()
        renderShortcuts()
        renderUpdateItem()
    }

    private var captureCommands: [NSMenuItem] {
        [captureToggleItem, pauseItem, captureItem, onboardItem, settingsItem]
    }

    /// Dock menus are snapshots. Never reparent the live menu bar items.
    public func makeDockMenu() -> NSMenu {
        renderCapture()
        let dock = NSMenu()
        dock.autoenablesItems = false
        for command in captureCommands where !command.isHidden {
            guard let copy = command.copy() as? NSMenuItem else { continue }
            copy.target = self
            dock.addItem(copy)
        }
        return dock
    }

    public func menuNeedsUpdate(_ menu: NSMenu) {
        // Refresh the countdown when opened, without a polling timer.
        renderCapture()
    }

    private func renderCapture() {
        let now = Date.now
        captureToggleItem.state = captureState.isOn ? .on : .off
        captureToggleItem.isEnabled = captureState.canChange
        captureToggleItem.subtitle = captureState.isOn && !captureState.isPartial
            ? nil : captureState.detail.replacingOccurrences(of: "screenshots, ", with: "screenshots,\n")
        pauseItem.isHidden = !captureState.canPause
        pauseItem.isEnabled = captureState.canChange && captureState.canPause
        let paused = (captureState.pausedUntil ?? .distantPast) > now
        pauseItem.representedObject = paused
        pauseItem.title = captureState.pauseTitle(at: now)
        pauseItem.image = NSImage(systemSymbolName: paused ? "play.circle" : "pause.circle", accessibilityDescription: nil)
    }

    private func render() {
        let (dot, label): ((dark: RGB, light: RGB)?, String) = switch state {
        case .idle: (nil, "fatfish: capture is off")
        case .live: ((AppPalette.dark.live, AppPalette.light.live), "fatfish: capturing")
        case .attention(let sentence): ((AppPalette.attention(dark: true), AppPalette.attention(dark: false)), "fatfish: \(sentence)")
        }
        item?.button?.image = Self.image(fish: fish, dot: dot)
        item?.button?.setAccessibilityLabel(label)
        // A healthy fish's menu has no status line.
        if case .attention(let sentence) = state {
            note.title = sentence
            note.isHidden = false
        } else {
            note.isHidden = true
        }
    }

    private func renderShortcuts() {
        Self.applyShortcut(captureShortcut, baseTitle: "Capture front window", to: captureItem)
        Self.applyShortcut(onboardShortcut, baseTitle: "Explain a task…", to: onboardItem)
    }

    private static func applyShortcut(_ binding: ShortcutBinding, baseTitle: String, to item: NSMenuItem) {
        switch binding {
        case .bothOptions:
            item.title = "\(baseTitle) (\(binding.displayLabel))"
            item.keyEquivalent = ""
            item.keyEquivalentModifierMask = []
        case .keyCombo:
            if let key = binding.menuKeyEquivalent {
                item.title = baseTitle
                item.keyEquivalent = key
                item.keyEquivalentModifierMask = binding.nsModifierFlags
            } else {
                item.title = "\(baseTitle) (\(binding.displayLabel))"
                item.keyEquivalent = ""
                item.keyEquivalentModifierMask = []
            }
        }
    }

    private func renderUpdateItem() {
        if let update = availableUpdate {
            updateItem.title = "Update available (\(update.tag))…"
        } else {
            updateItem.title = "Check for updates…"
        }
    }

    /// The silhouette in the menu bar's own colour, with the dot at its lower right when there is one,
    /// in the shade that reads on the menu bar's appearance.
    static func image(fish: NSImage, dot: (dark: RGB, light: RGB)?) -> NSImage {
        fish.isTemplate = true
        guard let dot else { return fish }
        let image = NSImage(size: fish.size, flipped: false) { bounds in
            fish.draw(in: bounds)
            NSColor.labelColor.set()
            bounds.fill(using: .sourceAtop)
            let spot = NSRect(x: bounds.maxX - 6.5, y: bounds.minY + 0.5, width: 6, height: 6)
            // A clear ring keeps the dot off the fish.
            NSGraphicsContext.current?.compositingOperation = .clear
            NSBezierPath(ovalIn: spot.insetBy(dx: -1.5, dy: -1.5)).fill()
            NSGraphicsContext.current?.compositingOperation = .sourceOver
            let shade = NSAppearance.currentDrawing().bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dot.dark : dot.light
            NSColor(srgbRed: shade.red, green: shade.green, blue: shade.blue, alpha: 1).setFill()
            NSBezierPath(ovalIn: spot).fill()
            return true
        }
        image.isTemplate = false
        return image
    }

    @objc private func openApp() { open() }
    @objc private func openSettingsAction() { openSettings() }
    @objc private func toggleCapture(_ sender: NSMenuItem) {
        // A stale Dock action to turn capture off must never turn it back on.
        guard captureState.canChange, (sender.state == .on) == captureState.isOn else { return }
        setCapture(sender.state != .on)
    }

    @objc private func togglePause(_ sender: NSMenuItem) {
        guard captureState.canChange, captureState.canPause, let paused = sender.representedObject as? Bool else { return }
        setWindowsPaused(!paused)
    }

    @objc private func captureWindow() { capture() }
    @objc private func explainTask() { onboard() }
    @objc private func checkUpdates() { checkForUpdates() }
    @objc private func quitApp() { quit() }
}
