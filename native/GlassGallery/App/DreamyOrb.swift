import FatfishCore
import SwiftUI

/// The fatfish orb: a Metal core (OrbShaders.metal) inside a Liquid Glass circle. A `time` pins the
/// frame for a still. Without one it runs live, holds a single frame under Reduce Motion, and
/// blends its state over half a second when the phase changes.
struct DreamyOrb: View {
    /// A representative moment, for every frame that does not move.
    static let still = 7.0

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme
    let direction: OrbDirection
    let phase: OrbPhase
    var diameter: CGFloat = 42
    var time: Double?
    @State private var start = Date.now
    @State private var change = (from: SIMD4<Float>.zero, at: Date.distantPast)

    var body: some View {
        Group {
            if let time {
                core(time: time, weights: phase.weights)
            } else {
                TimelineView(.animation(paused: reduceMotion)) { context in
                    core(
                        time: Self.still + context.date.timeIntervalSince(start),
                        weights: reduceMotion ? phase.weights : blend(toward: phase, at: context.date))
                }
            }
        }
        .frame(width: diameter, height: diameter)
        .overlay {
            if phase == .paused { PauseBars(diameter: diameter) }
        }
        .glassEffect(
            phase.glows ? .regular.tint(OrbPalette.dreamyBlue.core.color.opacity(0.16)).interactive() : .regular.interactive(),
            in: .circle)
        .onChange(of: phase) { old, _ in
            change = (blend(toward: old, at: .now), .now)
        }
        .accessibilityElement()
        .accessibilityLabel("fatfish orb, \(phase.label)")
    }

    private func blend(toward phase: OrbPhase, at date: Date) -> SIMD4<Float> {
        let k = Float(min(1, max(0, date.timeIntervalSince(change.at) / 0.5)))
        return change.from + (phase.weights - change.from) * (k * k * (3 - 2 * k))
    }

    private func core(time: Double, weights w: SIMD4<Float>) -> some View {
        let palette = OrbPalette.dreamyBlue
        // On a light screen the night lifts a little toward cerulean, so the orb stays dreamy, not a hole.
        let deep = scheme == .dark ? palette.deep.color : palette.deep.color.mix(with: palette.core.color, by: 0.28)
        return Rectangle().fill(.white).colorEffect(
            ShaderLibrary.default[dynamicMember: direction.shader](
                .float2(diameter, diameter), .float(time), .float4(w.x, w.y, w.z, w.w),
                .color(deep), .color(palette.core.color), .color(palette.glow.color), .color(palette.mist.color)))
    }
}

private struct PauseBars: View {
    @Environment(\.colorScheme) private var scheme
    let diameter: CGFloat

    var body: some View {
        HStack(spacing: diameter * 0.1) {
            ForEach(0..<2, id: \.self) { _ in
                Capsule().frame(width: max(1.5, diameter * 0.034), height: diameter * 0.26)
            }
        }
        .foregroundStyle(scheme == .dark ? Color.white.opacity(0.8) : Color.black.opacity(0.55))
        .allowsHitTesting(false)
    }
}

/// The screen's edge in the orb's blue, feathered inward. It fades out while the orb is paused.
struct DreamyEdgeHue: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme
    let phase: OrbPhase
    var time: Double?
    @State private var start = Date.now

    var body: some View {
        Group {
            if let time {
                field(time)
            } else {
                TimelineView(.animation(minimumInterval: 1.0 / 30, paused: reduceMotion)) { context in
                    field(DreamyOrb.still + context.date.timeIntervalSince(start))
                }
            }
        }
        .opacity(phase.edgeHue(dark: scheme == .dark))
        .animation(.easeInOut(duration: 0.8), value: phase)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private func field(_ time: Double) -> some View {
        let palette = OrbPalette.dreamyBlue
        return GeometryReader { proxy in
            Rectangle().fill(.white).colorEffect(
                ShaderLibrary.dreamyEdgeHue(
                    .float2(proxy.size), .float(time),
                    .color(palette.core.color), .color(palette.glow.color), .color(palette.mist.color)))
        }
    }
}
