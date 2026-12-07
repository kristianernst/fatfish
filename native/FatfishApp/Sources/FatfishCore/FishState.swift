/// What the fish in the menu bar says about capture.
public enum FishState: Hashable, Sendable {
    /// Capture is off or paused: the default until the person says go.
    case idle
    case live
    /// Something needs the person, in one sentence.
    case attention(String)

    /// `status` is nil until the first answer. A busy journal says nothing: it passes.
    public init(status: Result<JournalStatus, FatfishError>?, permissions: PermissionStatus) {
        switch status {
        case nil, .failure(.busy):
            self = .idle
        case .failure(let error):
            self = .attention(error.sentence)
        case .success(let status):
            let window = status.source(.window)
            if case .gap(_, let feeder) = status.continuity {
                self = .attention(feeder.map { "\($0.label) stopped" } ?? "Some capture may be missing")
            } else if let failed = status.sources.first(where: { $0.state == .failed }) {
                self = .attention("\(failed.feeder.label) stopped")
            } else if window.isOn, !permissions.accessibility {
                self = .attention(CaptureOutcome.permissionNeeded.sentence)
            } else if window.isOn, window.imagesEnabled, !permissions.screenRecording {
                self = .attention("Allow Screen Recording for window pictures")
            } else {
                self = status.sources.contains(where: \.isOn) ? .live : .idle
            }
        }
    }
}
