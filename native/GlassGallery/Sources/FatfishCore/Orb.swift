/// What the orb says about capture. Each phase reads in one still frame, without motion.
public enum OrbPhase: String, CaseIterable, Hashable, Sendable {
    case listening
    case capturing
    case writing
    /// Capture held: frosted glass and two bars, no blue in the orb and none at the screen's edge.
    case paused

    public var label: String {
        switch self {
        case .listening: "Listening"
        case .capturing: "Capturing"
        case .writing: "Writing"
        case .paused: "Paused"
        }
    }

    public var note: String {
        switch self {
        case .listening: "A wide luminous core and a slow acoustic bloom."
        case .capturing: "An iris ring closes softly around the core."
        case .writing: "The light gathers; an arc traces the inner rim."
        case .paused: "Neutral frosted glass and two hairline bars."
        }
    }

    public var glows: Bool { self != .paused }

    /// The shader's state weights: listening, capturing, writing, paused.
    public var weights: SIMD4<Float> {
        switch self {
        case .listening: SIMD4(1, 0, 0, 0)
        case .capturing: SIMD4(0, 1, 0, 0)
        case .writing: SIMD4(0, 0, 1, 0)
        case .paused: SIMD4(0, 0, 0, 1)
        }
    }

    /// How strongly the screen's edge takes the orb's blue: off while paused, quieter on a light screen.
    public func edgeHue(dark: Bool) -> Double { glows ? (dark ? 0.55 : 0.34) : 0 }
}

/// The four looks tried for the orb's Metal core, one stitchable function each in App/OrbShaders.metal.
public enum OrbDirection: String, CaseIterable, Hashable, Sendable {
    case tidalCaustic
    case atmosphericNebula
    case acousticHorizon
    case bioluminescentDrop

    /// The FAT-28 design review's pick.
    public static let recommended = OrbDirection.acousticHorizon

    public var number: Int {
        switch self {
        case .tidalCaustic: 1
        case .atmosphericNebula: 2
        case .acousticHorizon: 3
        case .bioluminescentDrop: 4
        }
    }

    public var title: String {
        switch self {
        case .tidalCaustic: "Tidal Caustic"
        case .atmosphericNebula: "Atmospheric Nebula"
        case .acousticHorizon: "Acoustic Horizon"
        case .bioluminescentDrop: "Bioluminescent Drop"
        }
    }

    public var note: String {
        switch self {
        case .tidalCaustic: "Caustic light filaments drift through deep sapphire water."
        case .atmosphericNebula: "Layered blue mist with depth parallax."
        case .acousticHorizon: "A glass marble holding one luminous horizon."
        case .bioluminescentDrop: "A liquid core held by surface tension."
        }
    }

    public var shader: String { rawValue }
}

/// The orb's dreamy blue, deep to pale. Blue leads every stop and red sits below green: never a
/// purple, never a neon cyan.
public struct OrbPalette: Hashable, Sendable {
    /// Sapphire night.
    public let deep: RGB
    /// Luminous cerulean.
    public let core: RGB
    /// Pale sky.
    public let glow: RGB
    /// Ice mist.
    public let mist: RGB

    public static let dreamyBlue = OrbPalette(deep: RGB(0x0B1E3D), core: RGB(0x3B82F6), glow: RGB(0x93C5FD), mist: RGB(0xE0F2FE))
}
