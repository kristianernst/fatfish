import AppKit
import FatfishAppKit
import SwiftUI

/// The screen-edge glow's window: the whole display, above the person's windows on every Space,
/// and not there for the pointer. It never takes a click, the keyboard or the focus.
public final class OnboardEdgeGlowPanel: NSPanel {
    public convenience init() {
        self.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        configureOverlay(ignoresMouse: true)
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
        hideOverlay()
    }
}

/// The orb's window, with the note capsule and the notes sheet it opens into. It floats over
/// every Space without activating fatfish: the app the person is in stays in front, and the panel
/// takes the keyboard only while they type a note into it.
public final class OnboardHUDPanel: NSPanel {
    public convenience init() {
        self.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        configureOverlay(floating: true, becomesKeyOnlyIfNeeded: true)
    }

    public override var canBecomeKey: Bool { true }
    public override var canBecomeMain: Bool { false }

    /// Respect explicit placement inside the caller's target display `area` (including secondary
    /// displays and headless test frames) instead of letting AppKit clamp to `NSScreen.main`.
    public override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect {
        frameRect
    }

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
        hideOverlay()
    }
}
