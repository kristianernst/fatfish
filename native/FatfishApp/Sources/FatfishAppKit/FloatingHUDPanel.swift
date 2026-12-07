import AppKit
import SwiftUI

/// The appshot HUD's window: borderless and clear, above normal windows on every Space. It never
/// becomes key and never activates fatfish, so the app the person is in keeps the keyboard.
public final class FloatingHUDPanel: NSPanel {
    public convenience init() {
        self.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        isFloatingPanel = true
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        hidesOnDeactivate = false
        // Swift ARC owns the panel via AppDelegate.hud; false avoids AppKit's unbalanced autorelease on close().
        isReleasedWhenClosed = false
    }

    public override var canBecomeKey: Bool { false }
    public override var canBecomeMain: Bool { false }

    /// Shows `content` in a clear box of `size`, centred under the menu bar.
    public func show(_ content: some View, size: NSSize) {
        contentView = ClickThroughHostingView(rootView: content)
        let screen = NSScreen.main?.visibleFrame ?? .zero
        setFrame(NSRect(x: screen.midX - size.width / 2, y: screen.maxY - size.height, width: size.width, height: size.height), display: true)
        orderFrontRegardless()
    }

    public func hide() {
        contentView = nil
        close()
    }
}

/// A window that is never key gets no second click, so the first one has to count.
private final class ClickThroughHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}
