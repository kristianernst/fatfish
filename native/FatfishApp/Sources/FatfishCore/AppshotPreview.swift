import Foundation

/// What the HUD shows right after an appshot: which window, when, and what became of it.
public struct AppshotPreview: Identifiable, Hashable, Sendable {
    public let id: String
    public let app: AppIdentity
    public let windowTitle: String
    public let capturedAt: Date
    public let outcome: CaptureOutcome
    public private(set) var isMasked = false

    public init(id: String, app: AppIdentity, windowTitle: String, capturedAt: Date, outcome: CaptureOutcome) {
        self.id = id
        self.app = app
        self.windowTitle = windowTitle
        self.capturedAt = capturedAt
        self.outcome = outcome
    }

    public var actions: [AppshotAction] { outcome.actions.filter { $0 != .mask || !isMasked } }

    /// Returns false, changing nothing, when there are no pixels to mask.
    @discardableResult
    public mutating func mask() -> Bool {
        guard actions.contains(.mask) else { return false }
        isMasked = true
        return true
    }
}
