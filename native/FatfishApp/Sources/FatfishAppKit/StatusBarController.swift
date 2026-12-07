import AppKit
import FatfishCore

/// The fish in the menu bar. The bar never shows words or counts: capture's state is a dot on the
/// fish, lime while it runs and amber when something needs the person. Its menu says the rest.
@MainActor
public final class StatusBarController: NSObject {
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    private let fish: NSImage
    private let open: () -> Void
    private let capture: () -> Void
    private let onboard: () -> Void
    private let note = NSMenuItem()

    public var state = FishState.idle {
        didSet {
            guard state != oldValue else { return }
            render()
        }
    }

    /// `fish` is the template silhouette from the bundle.
    public init(
        fish: NSImage, open: @escaping @MainActor () -> Void, capture: @escaping @MainActor () -> Void, onboard: @escaping @MainActor () -> Void
    ) {
        self.fish = fish
        self.open = open
        self.capture = capture
        self.onboard = onboard
        super.init()
        let menu = NSMenu()
        note.isEnabled = false
        menu.addItem(note)
        menu.addItem(withTitle: "Open fatfish", action: #selector(openApp), keyEquivalent: "").target = self
        let shot = menu.addItem(withTitle: "Capture front window", action: #selector(captureWindow), keyEquivalent: "f")
        shot.keyEquivalentModifierMask = [.control, .option, .command]
        shot.target = self
        let explain = menu.addItem(withTitle: "Explain a task…", action: #selector(explainTask), keyEquivalent: "o")
        explain.keyEquivalentModifierMask = [.control, .option, .command]
        explain.target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "Quit fatfish", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        item.menu = menu
        render()
    }

    private func render() {
        let (dot, label): ((dark: RGB, light: RGB)?, String) = switch state {
        case .idle: (nil, "fatfish: capture is off")
        case .live: ((AppPalette.dark.live, AppPalette.light.live), "fatfish: capturing")
        case .attention(let sentence): ((AppPalette.attention, AppPalette.attention), "fatfish: \(sentence)")
        }
        item.button?.image = Self.image(fish: fish, dot: dot)
        item.button?.setAccessibilityLabel(label)
        // A healthy fish's menu has no status line.
        if case .attention(let sentence) = state {
            note.title = sentence
            note.isHidden = false
        } else {
            note.isHidden = true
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
    @objc private func captureWindow() { capture() }
    @objc private func explainTask() { onboard() }
}
