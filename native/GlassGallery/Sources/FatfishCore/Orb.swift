import Foundation

/// What the orb says about capture. Each phase reads in one still frame, without motion.
public enum OrbPhase: String, CaseIterable, Hashable, Sendable {
    /// Capture running, nothing else happening: the orb at rest.
    case capturing
    case listening
    case writing
    /// Capture held: pale grey mist and two faint bars, no blue in the orb and none at the screen's edge.
    case paused

    public var label: String {
        switch self {
        case .capturing: "Capturing"
        case .listening: "Listening"
        case .writing: "Writing"
        case .paused: "Paused"
        }
    }

    public var note: String {
        switch self {
        case .capturing: "Sky and cloud drifting slowly."
        case .listening: "The clouds brighten and the orb breathes."
        case .writing: "A deeper azure, the clouds curling faster."
        case .paused: "Pale grey mist, no blue at all."
        }
    }

    public var glows: Bool { self != .paused }

    /// The shader's state weights: capturing, listening, writing, paused.
    public var weights: SIMD4<Float> {
        switch self {
        case .capturing: SIMD4(1, 0, 0, 0)
        case .listening: SIMD4(0, 1, 0, 0)
        case .writing: SIMD4(0, 0, 1, 0)
        case .paused: SIMD4(0, 0, 0, 1)
        }
    }

    /// The screen-edge glow's opacity: off while paused, a little quieter on a light screen.
    public func edgeHue(dark: Bool) -> Double { glows ? (dark ? 0.6 : 0.5) : 0 }
}

/// The screen's edge while capture runs, at the scale of ChatGPT's computer-use glow: a sky-blue
/// hairline at the display's edge and a short bloom inside it. Past `reach` the screen is untouched.
public enum EdgeGlow {
    /// Points in from the edge where the glow is gone.
    public static let reach = 20.0
    /// `profile` samples per point.
    public static let resolution = 2.0

    /// Alpha from the edge inward, `1 / resolution` pt apart, ending at `reach` with 0: a 1.5 pt
    /// hairline at full strength, then a bloom that halves about every 3.5 pt.
    public static let profile: [Float] = stride(from: 0, through: reach, by: 1 / resolution).map { inset in
        let line = 1 - smoothstep(1, 2, inset)
        let bloom = 0.4 * exp(-inset / 5) * (1 - smoothstep(reach - 8, reach, inset))
        return Float(line + (1 - line) * bloom)
    }

    /// Points in from the nearest edge of a `width` by `height` display whose corner nearest (x, y)
    /// is a circular arc of `cornerRadius`, negative outside it; with no radius, the distance to the
    /// nearest side. The glow is sampled by it, so the hairline follows a corner's arc as it follows a
    /// side. App/OrbShaders.metal's dreamyEdgeHue computes the same, with each corner's own radius.
    public static func inset(x: Double, y: Double, width: Double, height: Double, cornerRadius r: Double) -> Double {
        let qx = r - min(x, width - x), qy = r - min(y, height - y)
        return r - hypot(max(qx, 0), max(qy, 0)) - min(max(qx, qy), 0)
    }

    private static func smoothstep(_ from: Double, _ to: Double, _ x: Double) -> Double {
        let t = min(1, max(0, (x - from) / (to - from)))
        return t * t * (3 - 2 * t)
    }
}

/// Three calibrations of one look, a bright sky-and-cloud sphere: one stitchable function each in
/// App/OrbShaders.metal.
public enum OrbDirection: String, CaseIterable, Hashable, Sendable {
    case skyCloud
    case glassCloud
    case softMist

    /// The FAT-28 design review's pick.
    public static let recommended = OrbDirection.skyCloud

    public var number: Int {
        switch self {
        case .skyCloud: 1
        case .glassCloud: 2
        case .softMist: 3
        }
    }

    public var title: String {
        switch self {
        case .skyCloud: "Sky Cloud"
        case .glassCloud: "Glass Cloud"
        case .softMist: "Soft Mist"
        }
    }

    public var note: String {
        switch self {
        case .skyCloud: "Sky blue and crisp white cloud in a borderless sphere."
        case .glassCloud: "The same sky behind a 1.5 pt rim of native glass."
        case .softMist: "Paler and softer, drifting at half the pace."
        }
    }

    public var shader: String { rawValue }
}

/// The orb's sky, deep to pale. Blue leads every stop and red sits below green: never a purple,
/// never a neon cyan.
public struct OrbPalette: Hashable, Sendable {
    /// Azure, the bottom of the sphere.
    public let deep: RGB
    /// Blue sky; the edge glow's hairline.
    public let core: RGB
    /// Bright sky, the top of the sphere; the edge glow's bloom.
    public let glow: RGB
    /// Cloud.
    public let mist: RGB

    public static let dreamyBlue = OrbPalette(deep: RGB(0x2563EB), core: RGB(0x60A5FA), glow: RGB(0x38BDF8), mist: RGB(0xF0F9FF))
}
