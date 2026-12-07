import AppKit
import SwiftUI

/// The screen-edge glow's window: the whole display, above the person's windows on every Space,
/// and not there for the pointer. It never takes a click, the keyboard or the focus.
public final class OnboardEdgeGlowPanel: NSPanel {
    public convenience init() {
        self.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        ignoresMouseEvents = true
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        hidesOnDeactivate = false
        // Swift ARC owns the panel; false avoids AppKit's unbalanced autorelease on close().
        isReleasedWhenClosed = false
    }

    public override var canBecomeKey: Bool { false }
    public override var canBecomeMain: Bool { false }

    /// Covers `frame`, a display's whole frame.
    public func show(_ content: some View, covering frame: NSRect) {
        contentView = NSHostingView(rootView: content)
        setFrame(frame, display: true)
        orderFrontRegardless()
    }

    public func hide() {
        contentView = nil
        close()
    }
}

/// The orb's window, with the note capsule and the notes sheet it opens into. It floats over
/// every Space without activating fatfish: the app the person is in stays in front, and the panel
/// takes the keyboard only while they type a note into it.
public final class OnboardHUDPanel: NSPanel {
    public convenience init() {
        self.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        isFloatingPanel = true
        becomesKeyOnlyIfNeeded = true
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        hidesOnDeactivate = false
        isReleasedWhenClosed = false
    }

    public override var canBecomeKey: Bool { true }
    public override var canBecomeMain: Bool { false }

    /// Shows `content` in a clear box of `size`, its top right corner `inset` in from `area`'s.
    public func show(_ content: some View, size: NSSize, in area: NSRect, inset: CGFloat) {
        contentView = FirstClickHostingView(rootView: content)
        place(size: size, in: area, inset: inset)
        orderFrontRegardless()
    }

    /// Resizes the box, keeping its top right corner where it is.
    public func place(size: NSSize, in area: NSRect, inset: CGFloat) {
        setFrame(NSRect(x: area.maxX - inset - size.width, y: area.maxY - inset - size.height, width: size.width, height: size.height), display: true)
    }

    public func hide() {
        contentView = nil
        close()
    }
}

/// A panel that is not key gets no second click, so the first one has to count.
private final class FirstClickHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}
