import Foundation
import Testing

@testable import FatfishCore

@Suite struct OrbPhaseTests {
    @Test func onlyPausedGoesQuiet() {
        for phase in OrbPhase.allCases { #expect(phase.glows == (phase != .paused)) }
    }

    @Test func eachPhaseLightsItsOwnShaderWeight() {
        for (index, phase) in OrbPhase.allCases.enumerated() {
            #expect(phase.weights.sum() == 1)
            #expect(phase.weights[index] == 1, "\(phase) is not in the shader's order")
        }
    }
}

@Suite struct EdgeGlowTests {
    static let profile = EdgeGlow.profile.map(Double.init)
    static let strongest = EdgeGlow.opacity(isCaptureActive: true, dark: true)

    /// The tint an edge glow puts on the screen `inset` points in, at its strongest. Like the shader,
    /// it holds full strength to the edge and is gone half a point past it.
    static func tint(at inset: Double) -> Double {
        let i = Int(max(inset, 0) * EdgeGlow.resolution)
        return i < profile.count - 1 ? strongest * profile[i] * min(1, max(0, 1 + 2 * inset)) : 0
    }

    @Test func theProfileIsExactlyZeroFromTwentyPointsIn() {
        #expect(EdgeGlow.reach == 20)
        #expect(Self.profile.count == Int(EdgeGlow.reach * EdgeGlow.resolution) + 1)
        #expect(EdgeGlow.profile.last == 0)
        for inset in stride(from: 20.0, through: 400, by: 0.25) { #expect(Self.tint(at: inset) == 0) }
        #expect(Self.tint(at: 19) > 0)
    }

    @Test func itOnlyFadesInward() {
        #expect(zip(Self.profile, Self.profile.dropFirst()).allSatisfy { $0 >= $1 })
    }

    @Test func aHairlineUnderTwoPointsThenAFaintBloom() {
        #expect(Self.profile[0] == 1)
        #expect(Self.profile[Int(1.0 * EdgeGlow.resolution)] == 1)
        #expect(Self.tint(at: 1) > 0.55)
        #expect(Self.tint(at: 2) < 0.2)
        #expect(Self.tint(at: 10) < 0.04)
        #expect(Self.tint(at: 16) < 0.01)
    }

    /// The glow is bound to capture, never to what the orb shows.
    @Test(arguments: [true, false])
    func theGlowFollowsCaptureAndNothingElse(dark: Bool) {
        #expect(EdgeGlow.opacity(isCaptureActive: false, dark: dark) == 0)
        #expect(EdgeGlow.opacity(isCaptureActive: true, dark: dark) > 0.45)
        #expect(EdgeGlow.opacity(isCaptureActive: true, dark: false) < EdgeGlow.opacity(isCaptureActive: true, dark: true))
    }
}

/// The glow on a display with rounded corners: the top left corner of a 1280 x 800 pt screen.
@Suite struct EdgeGlowCornerTests {
    static func inset(_ x: Double, _ y: Double, _ r: Double) -> Double {
        EdgeGlow.inset(x: x, y: y, width: 1280, height: 800, cornerRadius: r)
    }

    /// The same distance, the long way: to the nearest of many points along the corner's arc, or to
    /// one of the two sides leaving it; negative outside the arc.
    static func measured(_ x: Double, _ y: Double, _ r: Double) -> Double {
        let arc = stride(from: 0.0, through: .pi / 2, by: .pi / 4000).map { hypot(x - r + r * cos($0), y - r + r * sin($0)) }.min()!
        let top = x >= r ? y : hypot(x - r, y), left = y >= r ? x : hypot(x, y - r)
        let d = min(arc, top, left)
        return x < r && y < r && hypot(x - r, y - r) > r ? -d : d
    }

    /// Where the arc crosses the corner's diagonal.
    static func diagonal(_ r: Double) -> Double { r * (1 - cos(.pi / 4)) }

    @Test func everyCornerTurnsOnSixteenPoints() {
        let r = EdgeGlow.cornerRadius
        #expect(r == 16)
        let d = Self.diagonal(r)
        for (x, y) in [(d, d), (1280 - d, d), (d, 800 - d), (1280 - d, 800 - d)] {
            #expect(abs(Self.inset(x, y, r)) < 1e-9, "(\(x), \(y)) is not on the arc")
        }
        for (x, y) in [(0.0, 0.0), (1280, 0), (0, 800), (1280, 800)] {
            #expect(EdgeGlowTests.tint(at: Self.inset(x, y, r)) == 0, "the square corner at (\(x), \(y)) glows")
        }
    }

    @Test func onTheArcTheHairlineIsAsStrongAsAlongASide() {
        let r = EdgeGlow.cornerRadius
        let onArc = Self.inset(Self.diagonal(r), Self.diagonal(r), r)
        #expect(abs(EdgeGlowTests.tint(at: onArc) - EdgeGlowTests.tint(at: Self.inset(0, 400, r))) < 1e-9)
        #expect(EdgeGlowTests.tint(at: onArc) > 0.55)
    }

    @Test(arguments: [12.0, 16])
    func theInsetIsTheDistanceToTheRoundedEdge(r: Double) {
        for x in stride(from: 0.0, through: 48, by: 1.5) {
            for y in stride(from: 0.0, through: 48, by: 1.5) {
                #expect(abs(Self.inset(x, y, r) - Self.measured(x, y, r)) < 0.01, "(\(x), \(y))")
            }
        }
    }

    @Test func theGlowIsGoneTwentyPointsInAlongTheDiagonalToo() {
        let r = EdgeGlow.cornerRadius
        for step in stride(from: 0.0, through: 40, by: 0.25) {
            let p = Self.diagonal(r) + step / 2.squareRoot()
            let inset = Self.inset(p, p, r)
            if step <= r { #expect(abs(inset - step) < 1e-9) }
            if inset >= EdgeGlow.reach { #expect(EdgeGlowTests.tint(at: inset) == 0) }
        }
    }

    @Test func withNoCornerRadiusTheDistanceToTheNearestSide() {
        for x in stride(from: 0.0, through: 1280, by: 40) {
            for y in stride(from: 0.0, through: 800, by: 25) {
                #expect(Self.inset(x, y, 0) == min(x, y, 1280 - x, 800 - y))
            }
        }
    }
}

@Suite struct OrbShaderTests {
    static let source = try! String(
        contentsOf: URL(filePath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "App/Onboard/OrbShaders.metal"),
        encoding: .utf8)

    /// A name with no function behind it draws nothing, silently.
    @Test(arguments: OrbDirection.allCases)
    func everyDirectionHasItsMetalFunction(direction: OrbDirection) {
        #expect(Self.source.contains("[[ stitchable ]] half4 \(direction.shader)(float2 position, half4 color,"))
    }

    @Test func skyCloudIsTheDefault() {
        #expect(OrbDirection.recommended == .skyCloud)
    }

    /// The shader stops at the profile's last sample, which is 0: nothing is drawn past the reach.
    @Test func theEdgeShaderDrawsNothingPastTheProfile() {
        #expect(Self.source.contains("[[ stitchable ]] half4 dreamyEdgeHue(float2 position, half4 color,"))
        #expect(Self.source.contains("if (i >= float(count - 1)) return half4(0.0);"))
    }
}

@Suite struct OrbPaletteTests {
    static let stops = Mirror(reflecting: OrbPalette.dreamyBlue).children.compactMap { $0.value as? RGB }

    @Test func everyStopIsASkyBlue() {
        #expect(Self.stops.count == 4)
        for stop in Self.stops {
            #expect(stop.red < stop.green && stop.green < stop.blue, "\(String(stop.hex, radix: 16)) leans purple")
            let hue = 240 + 60 * (stop.red - stop.green) / (stop.blue - stop.red)
            #expect((195...230).contains(hue), "\(String(stop.hex, radix: 16)) has hue \(hue)")
        }
    }

    @Test func theHairlineIsTheLockedBlue() {
        #expect(OrbPalette.dreamyBlue.core == RGB(0x60A5FA))
    }

    @Test func stopsRunFromDeepToPale() {
        let luminance = Self.stops.map { 0.2126 * $0.red + 0.7152 * $0.green + 0.0722 * $0.blue }
        #expect(luminance == luminance.sorted())
    }
}
