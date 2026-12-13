/// What the fish in the menu bar says about capture.
public enum FishState: Hashable, Sendable {
    /// Capture is off or paused: the default until the person says go.
    case idle
    case live
    /// Something needs the person, in one sentence.
    case attention(String)

    /// `status` is nil until the first answer. A busy journal says nothing: it passes.
    public init(status: Result<JournalStatus, FatfishError>?, permissions: PermissionStatus) {
        if let message = Self.sourceMessage(status) {
            self = .attention(message)
        } else if case .success(let health) = status {
            if let message = Self.permissionMessage(window: health.source(.window), permissions: permissions) {
                self = .attention(message)
            } else {
                self = health.sources.contains(where: \.isOn) ? .live : .idle
            }
        } else {
            self = .idle
        }
    }

    /// Persistent issues belong in the toolbar even when a permission is missing too.
    public static func sourceMessage(_ status: Result<JournalStatus, FatfishError>?) -> String? {
        switch status {
        case nil, .failure(.busy): return nil
        case .failure(let error): return error.sentence
        case .success(let health):
            if case .gap(_, let feeder) = health.continuity {
                return feeder.map { "\($0.label) stopped" } ?? "Some capture may be missing"
            }
            return health.sources.first(where: { $0.state == .failed }).map { "\($0.feeder.label) stopped" }
        }
    }

    public static func permissionMessage(window: SourceStatus, permissions: PermissionStatus) -> String? {
        guard window.isOn else { return nil }
        if !permissions.accessibility { return CaptureOutcome.permissionNeeded.sentence }
        if window.imagesEnabled && !permissions.screenRecording {
            return "Allow Screen Recording for window pictures"
        }
        return nil
    }
}
