/// What the fish in the menu bar and the toolbar says about capture.
public enum FishState: Hashable, Sendable {
    /// Capture is off: the default until the person says go.
    case idle
    case live
    case paused
    /// Something needs the person, in one sentence.
    case attention(String)

    public var label: String {
        switch self {
        case .idle: "Off"
        case .live: "Live"
        case .paused: "Paused"
        case .attention(let reason): reason
        }
    }

    /// Lime means capture is running, and nothing else.
    public var usesLiveAccent: Bool { self == .live }

    public var isCapturing: Bool { self == .live }
}
