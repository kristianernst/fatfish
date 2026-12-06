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

    /// The tint an edge glow puts on the screen `inset` points in, at its strongest.
    static func tint(at inset: Double) -> Double {
        let i = Int(inset * EdgeGlow.resolution)
        return i < profile.count ? strongest * profile[i] : 0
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
