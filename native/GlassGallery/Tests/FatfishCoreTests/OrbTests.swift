import Foundation
import Testing

@testable import FatfishCore

struct OrbPhaseTests {
    @Test(arguments: OrbPhase.allCases)
    func `only paused goes quiet, at the orb and at the edge`(phase: OrbPhase) {
        #expect(phase.glows == (phase != .paused))
        #expect((phase.edgeHue(dark: true) == 0) == (phase == .paused))
        #expect((phase.edgeHue(dark: false) == 0) == (phase == .paused))
    }

    @Test(arguments: OrbPhase.allCases.filter(\.glows))
    func `the edge glow is quieter on a light screen`(phase: OrbPhase) {
        #expect(phase.edgeHue(dark: false) < phase.edgeHue(dark: true))
        #expect((0.55...0.65).contains(phase.edgeHue(dark: true)))
        #expect((0.45...0.55).contains(phase.edgeHue(dark: false)))
    }

    @Test func `each phase lights its own shader weight`() {
        for (index, phase) in OrbPhase.allCases.enumerated() {
            #expect(phase.weights.sum() == 1)
            #expect(phase.weights[index] == 1, "\(phase) is not in the shader's order")
        }
    }
}

struct EdgeGlowTests {
    static let profile = EdgeGlow.profile.map(Double.init)
    static let strongest = OrbPhase.allCases.map { $0.edgeHue(dark: true) }.max()!

    /// The tint an edge glow puts on the screen `inset` points in, at its strongest. Like the shader,
    /// it holds full strength to the edge and is gone half a point past it.
    static func tint(at inset: Double) -> Double {
        let i = Int(max(inset, 0) * EdgeGlow.resolution)
        return i < profile.count ? strongest * profile[i] * min(1, max(0, 1 + 2 * inset)) : 0
    }

    @Test func `the profile ends at its reach, with nothing left`() {
        #expect(Self.profile.count == Int(EdgeGlow.reach * EdgeGlow.resolution) + 1)
        #expect(Self.profile.last == 0)
        #expect(EdgeGlow.reach <= 22)
        for inset in stride(from: 22.0, through: 400, by: 1) { #expect(Self.tint(at: inset) == 0) }
    }

    @Test func `it only fades inward`() {
        #expect(zip(Self.profile, Self.profile.dropFirst()).allSatisfy { $0 >= $1 })
    }

    @Test func `a hairline under 2 pt, then a faint bloom`() {
        #expect(Self.profile[0] == 1)
        #expect(Self.tint(at: 1) > 0.55)
        #expect(Self.tint(at: 2) < 0.2)
        #expect(Self.tint(at: 10) < 0.04)
        #expect(Self.tint(at: 16) < 0.01)
    }
}

/// The glow on a display with rounded corners: the top left corner of a 1280 x 800 pt screen.
struct EdgeGlowCornerTests {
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

    @Test func `outside a rounded corner there is no glow`() {
        #expect(Self.inset(0, 0, 16) < 0)
        #expect(EdgeGlowTests.tint(at: Self.inset(0, 0, 16)) == 0)
        #expect(EdgeGlowTests.tint(at: Self.inset(2, 2, 16)) == 0)
    }

    @Test(arguments: [12.0, 16])
    func `on the corner's arc the hairline is as strong as along a side`(r: Double) {
        let onArc = Self.inset(Self.diagonal(r), Self.diagonal(r), r)
        #expect(abs(onArc) < 1e-9)
        #expect(abs(EdgeGlowTests.tint(at: onArc) - EdgeGlowTests.tint(at: Self.inset(0, 400, r))) < 1e-9)
        #expect(EdgeGlowTests.tint(at: onArc) > 0.55)
    }

    @Test(arguments: [12.0, 16])
    func `the inset is the distance to the rounded edge, all round the corner`(r: Double) {
        for x in stride(from: 0.0, through: 48, by: 1.5) {
            for y in stride(from: 0.0, through: 48, by: 1.5) {
                #expect(abs(Self.inset(x, y, r) - Self.measured(x, y, r)) < 0.01, "(\(x), \(y))")
            }
        }
    }

    @Test(arguments: [16.0, 24])
    func `the glow is gone 20 pt in from a rounded edge, along the corner's diagonal too`(r: Double) {
        for step in stride(from: 0.0, through: 40, by: 0.25) {
            let p = Self.diagonal(r) + step / 2.squareRoot()
            let inset = Self.inset(p, p, r)
            // Inside the arc's own circle, the way in from the arc is the shortest way out.
            if step <= r { #expect(abs(inset - step) < 1e-9) }
            if inset >= EdgeGlow.reach { #expect(EdgeGlowTests.tint(at: inset) == 0) }
        }
        // A corner rounder than the glow's reach: 20 pt in from the arc itself, and nothing left.
        if r > EdgeGlow.reach {
            let p = Self.diagonal(r) + EdgeGlow.reach / 2.squareRoot()
            #expect(EdgeGlowTests.tint(at: Self.inset(p, p, r)) == 0)
            #expect(EdgeGlowTests.tint(at: Self.inset(p - 1, p - 1, r)) > 0)
        }
    }

    @Test func `with no corner radius, the distance to the nearest side`() {
        for x in stride(from: 0.0, through: 1280, by: 40) {
            for y in stride(from: 0.0, through: 800, by: 25) {
                #expect(Self.inset(x, y, 0) == min(x, y, 1280 - x, 800 - y))
            }
        }
    }
}

struct OrbDirectionTests {
    static let shaders = URL(filePath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appending(path: "App/OrbShaders.metal")

    /// A name with no function behind it draws nothing, silently.
    @Test(arguments: OrbDirection.allCases)
    func `every direction has its Metal function`(direction: OrbDirection) throws {
        let source = try String(contentsOf: Self.shaders, encoding: .utf8)
        #expect(source.contains("[[ stitchable ]] half4 \(direction.shader)(float2 position, half4 color,"))
    }

    @Test func `three directions, numbered as shown, Sky Cloud first`() {
        #expect(OrbDirection.allCases.map(\.number) == [1, 2, 3])
        #expect(Set(OrbDirection.allCases.map(\.title)).count == 3)
        #expect(OrbDirection.recommended == .skyCloud)
    }
}

struct OrbPaletteTests {
    static let stops = Mirror(reflecting: OrbPalette.dreamyBlue).children.compactMap { $0.value as? RGB }

    @Test func `every stop is a sky blue, never purple or neon cyan`() {
        #expect(Self.stops.count == 4)
        for stop in Self.stops {
            let (red, green, blue) = (Double(stop.red), Double(stop.green), Double(stop.blue))
            #expect(red < green && green < blue, "\(String(stop.hex, radix: 16)) leans purple")
            let hue = 240 + 60 * (red - green) / (blue - red)
            #expect((195...230).contains(hue), "\(String(stop.hex, radix: 16)) has hue \(hue)")
        }
    }

    @Test func `stops run from deep to pale`() {
        let luminance = Self.stops.map { 0.2126 * Double($0.red) + 0.7152 * Double($0.green) + 0.0722 * Double($0.blue) }
        #expect(luminance == luminance.sorted())
    }
}
