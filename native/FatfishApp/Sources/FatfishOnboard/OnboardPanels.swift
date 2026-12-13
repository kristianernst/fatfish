import AppKit
import FatfishAppKit
import SwiftUI

/// The screen-edge glow's window: the whole display, above the person's windows on every Space,
/// and not there for the pointer. It never takes a click, the keyboard or the focus.
public final class OnboardEdgeGlowPanel: NSPanel {
    public convenience init() {
        self.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        configureOverlay(ignoresMouse: true)
        // The glow fades itself in and out with capture; AppKit adds no animation of its own.
        animationBehavior = .none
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

/// The orb's window, with the capsule and the brief it opens into. It floats over every Space
/// without activating fatfish: the app the person is in stays in front, and the panel takes the
/// keyboard only while they type a note into it, and gives it back when they are done.
public final class OnboardHUDPanel: NSPanel {
    public convenience init() {
        self.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        // `configureOverlay(floating: true, becomesKeyOnlyIfNeeded: true)`, less one line:
        // `ignoresMouseEvents` is never set. Left alone, the window server passes a click on a clear
        // pixel through to the window below, so the clear box the orb, its capsule and its brief sit
        // in does not swallow clicks meant for the person's app. Setting it, even to false, makes
        // the whole box catch every click.
        isFloatingPanel = true
        becomesKeyOnlyIfNeeded = true
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        hidesOnDeactivate = false
        // Swift ARC owns the panel; false avoids AppKit's unbalanced autorelease on close().
        isReleasedWhenClosed = false
        // It steps off screen and back to return the keyboard; nothing may be seen to happen.
        animationBehavior = .none
        // Never drawn; VoiceOver's window chooser reads it.
        title = "fatfish walkthrough"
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
        let target = Self.frame(for: size, in: area, inset: inset)
        guard frame != target else { return }
        setFrame(target, display: true)
    }

    /// Where a box of `size` goes in `area`, a display's visible frame: its top right corner `inset`
    /// in from the area's, and never larger than the area less that inset on every side. On a small
    /// display the box gives up clear space at its bottom and left, and the brief inside it scrolls,
    /// rather than reaching past the display's edge onto its neighbour.
    public nonisolated static func frame(for size: NSSize, in area: NSRect, inset: CGFloat) -> NSRect {
        let width = max(0, min(size.width, area.width - 2 * inset))
        let height = max(0, min(size.height, area.height - 2 * inset))
        return NSRect(x: area.maxX - inset - width, y: area.maxY - inset - height, width: width, height: height)
    }

    /// Gives the keyboard back to the app the person was in, if the note field has it. A
    /// nonactivating panel cannot hand key status to another app's window, but the window server
    /// returns it to the active app when the key window leaves the screen. So the panel steps off
    /// and straight back on in one turn of the run loop, which draws nothing in between.
    public func returnKeyboard() {
        guard isKeyWindow, isVisible else { return }
        makeFirstResponder(nil)
        orderOut(nil)
        orderFrontRegardless()
    }

    public func hide() {
        hideOverlay()
    }
}
