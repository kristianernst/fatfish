import AppKit
import SwiftUI

/// A Finder-grade draggable `fatfish.app` handle backed by AppKit `NSDraggingSource`.
///
/// Writes `appURL as NSURL` directly to the dragging pasteboard (`public.file-url`), so macOS
/// System Settings' Privacy & Security lists (Accessibility, Screen Recording) accept a direct
/// drag-and-drop from the permission card without hunting through Finder.
public struct DraggableAppBundleSurface: NSViewRepresentable {
    public let appURL: URL
    public let icon: NSImage
    public let onClick: (() -> Void)?

    public init(appURL: URL, icon: NSImage, onClick: (() -> Void)? = nil) {
        self.appURL = appURL
        self.icon = icon
        self.onClick = onClick
    }

    public func makeNSView(context: Context) -> AppBundleDragView {
        AppBundleDragView(appURL: appURL, icon: icon, onClick: onClick)
    }

    public func updateNSView(_ nsView: AppBundleDragView, context: Context) {
        nsView.appURL = appURL
        nsView.dragIcon = icon
        nsView.onClick = onClick
    }
}

@MainActor
public final class AppBundleDragView: NSView, NSDraggingSource {
    var appURL: URL
    var dragIcon: NSImage
    var onClick: (() -> Void)?

    private var mouseDownPoint: NSPoint?
    private var didStartDrag = false
    private var cursorPushed = false

    init(appURL: URL, icon: NSImage, onClick: (() -> Void)?) {
        self.appURL = appURL
        self.dragIcon = icon
        self.onClick = onClick
        super.init(frame: .zero)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) is not supported")
    }

    public override func resetCursorRects() {
        addCursorRect(bounds, cursor: .openHand)
    }

    public override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil { popCursor() }
    }

    public override func acceptsFirstMouse(for event: NSEvent?) -> Bool {
        true
    }

    public override func mouseDown(with event: NSEvent) {
        mouseDownPoint = convert(event.locationInWindow, from: nil)
        didStartDrag = false
        if !cursorPushed {
            NSCursor.closedHand.push()
            cursorPushed = true
        }
    }

    public override func mouseDragged(with event: NSEvent) {
        guard !didStartDrag, let start = mouseDownPoint else { return }
        let current = convert(event.locationInWindow, from: nil)
        let dx = current.x - start.x
        let dy = current.y - start.y
        guard dx * dx + dy * dy >= 9 else { return }

        didStartDrag = true
        let dragSize = NSSize(width: 44, height: 44)
        let preview = Self.rasterize(dragIcon, size: dragSize)
        let origin = NSPoint(x: current.x - dragSize.width / 2, y: current.y - dragSize.height / 2)
        let item = NSDraggingItem(pasteboardWriter: Self.makePasteboardWriter(for: appURL))
        item.setDraggingFrame(NSRect(origin: origin, size: dragSize), contents: preview)
        beginDraggingSession(with: [item], event: event, source: self)
    }

    /// Standardized file `NSURL` writer so AppKit publishes `public.file-url` and bridges legacy
    /// filename pasteboard types for macOS System Settings privacy lists.
    public static func makePasteboardWriter(for appURL: URL) -> NSURL {
        appURL.standardizedFileURL as NSURL
    }

    public override func mouseUp(with event: NSEvent) {
        popCursor()
        let shouldClick = !didStartDrag && mouseDownPoint != nil
        mouseDownPoint = nil
        didStartDrag = false
        if shouldClick {
            onClick?()
        }
    }

    public func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        [.copy, .generic]
    }

    public func draggingSession(_ session: NSDraggingSession, endedAt screenPoint: NSPoint, operation: NSDragOperation) {
        popCursor()
        mouseDownPoint = nil
        didStartDrag = false
    }

    private func popCursor() {
        if cursorPushed {
            NSCursor.pop()
            cursorPushed = false
        }
    }

    private static func rasterize(_ image: NSImage, size: NSSize) -> NSImage {
        NSImage(size: size, flipped: false) { rect in
            image.draw(in: rect)
            return true
        }
    }
}
