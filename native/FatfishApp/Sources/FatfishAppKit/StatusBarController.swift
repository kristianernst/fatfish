import AppKit
import FatfishCore

/// The fish in the menu bar. The bar never shows words or counts: capture's state is a dot on the
/// fish, lime while it runs and amber when something needs the person. Its menu says the rest.
@MainActor
public final class StatusBarController: NSObject {
    private let item: NSStatusItem?
    private let fish: NSImage
    private let open: () -> Void
    private let openSettings: () -> Void
    private let capture: () -> Void
    private let onboard: () -> Void
    private let checkForUpdates: () -> Void
    private let quit: () -> Void
    private let note = NSMenuItem()
    let menu: NSMenu
    let captureItem: NSMenuItem
    let onboardItem: NSMenuItem
    let settingsItem: NSMenuItem
    let updateItem: NSMenuItem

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
        capture: @escaping @MainActor () -> Void,
        onboard: @escaping @MainActor () -> Void,
        checkForUpdates: @escaping @MainActor () -> Void = {},
        quit: @escaping @MainActor () -> Void = { NSApp.terminate(nil) }
    ) {
        self.item = statusItem
        self.fish = fish
        self.open = open
        self.openSettings = openSettings
        self.capture = capture
        self.onboard = onboard
        self.checkForUpdates = checkForUpdates
        self.quit = quit
        self.menu = NSMenu()
        self.captureItem = NSMenuItem(title: "Capture front window", action: #selector(captureWindow), keyEquivalent: "")
        self.onboardItem = NSMenuItem(title: "Explain a task…", action: #selector(explainTask), keyEquivalent: "")
        self.settingsItem = NSMenuItem(title: "Settings…", action: #selector(openSettingsAction), keyEquivalent: ",")
        self.updateItem = NSMenuItem(title: "Check for updates…", action: #selector(checkUpdates), keyEquivalent: "")
        super.init()
        note.isEnabled = false
        menu.addItem(note)
        menu.addItem(withTitle: "Open fatfish", action: #selector(openApp), keyEquivalent: "").target = self
        captureItem.target = self
        menu.addItem(captureItem)
        onboardItem.target = self
        menu.addItem(onboardItem)
        menu.addItem(.separator())
        settingsItem.target = self
        menu.addItem(settingsItem)
        updateItem.target = self
        menu.addItem(updateItem)
        menu.addItem(.separator())
        let quitItem = menu.addItem(withTitle: "Quit fatfish", action: #selector(quitApp), keyEquivalent: "q")
        quitItem.target = self
        item?.menu = menu
        render()
        renderShortcuts()
        renderUpdateItem()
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
    @objc private func captureWindow() { capture() }
    @objc private func explainTask() { onboard() }
    @objc private func checkUpdates() { checkForUpdates() }
    @objc private func quitApp() { quit() }
}
