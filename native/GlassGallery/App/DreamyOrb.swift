import FatfishCore
import SwiftUI

/// The fatfish orb: a Metal sphere of sky and cloud (OrbShaders.metal) on clear Liquid Glass. A
/// `time` pins the frame for a still. Without one it runs live, holds a single frame under Reduce
/// Motion, and blends its state over half a second when the phase changes.
struct DreamyOrb: View {
    /// A representative moment, for every frame that does not move.
    static let still = 7.0

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let direction: OrbDirection
    let phase: OrbPhase
    var diameter: CGFloat = 40
    var time: Double?
    @State private var start = Date.now
    @State private var change = (from: SIMD4<Float>.zero, at: Date.distantPast)

    var body: some View {
        Group {
            if let time {
                orb(time: time, weights: phase.weights)
            } else {
                TimelineView(.animation(paused: reduceMotion)) { context in
                    orb(
                        time: Self.still + context.date.timeIntervalSince(start),
                        weights: reduceMotion ? phase.weights : blend(toward: phase, at: context.date))
                }
            }
        }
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

    private func orb(time: Double, weights w: SIMD4<Float>) -> some View {
        let palette = OrbPalette.dreamyBlue
        return Rectangle().fill(.white).colorEffect(
            ShaderLibrary.default[dynamicMember: direction.shader](
                .float2(diameter, diameter), .float(time), .float4(w.x, w.y, w.z, w.w),
                .color(palette.deep.color), .color(palette.core.color), .color(palette.glow.color), .color(palette.mist.color)))
            .frame(width: diameter, height: diameter)
            .overlay {
                if phase == .paused { PauseBars(diameter: diameter) }
            }
            // Under the sphere the glass shows only where the shader leaves the edge clear: Glass Cloud's rim.
            .glassEffect(.clear.interactive(), in: .circle)
            // Listening: the sky glows past the sphere, breathing.
            .background {
                Circle().fill(palette.glow.color)
                    .blur(radius: diameter * 0.22)
                    .opacity(Double(w.y) * (0.3 + 0.25 * (0.5 + 0.5 * sin(time * 1.4))))
            }
    }
}

private struct PauseBars: View {
    let diameter: CGFloat

    var body: some View {
        HStack(spacing: diameter * 0.1) {
            ForEach(0..<2, id: \.self) { _ in
                Capsule().frame(width: max(1.5, diameter * 0.034), height: diameter * 0.22)
            }
        }
        .foregroundStyle(Color(white: 0.3).opacity(0.38))
        .allowsHitTesting(false)
    }
}

/// The screen's edge while capture runs: a sky-blue hairline and a short bloom (`EdgeGlow`). It
/// fades out while the orb is paused. `cornerRadii` are the screen's own, so the hairline runs round
/// its rounded corners and into its square ones.
struct DreamyEdgeHue: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme
    let phase: OrbPhase
    let cornerRadii: RectangleCornerRadii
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
        let r = cornerRadii
        return GeometryReader { proxy in
            Rectangle().fill(.white).colorEffect(
                ShaderLibrary.dreamyEdgeHue(
                    .float2(proxy.size), .float4(r.topLeading, r.topTrailing, r.bottomLeading, r.bottomTrailing),
                    .float(time), .floatArray(EdgeGlow.profile), .float(EdgeGlow.resolution),
                    .color(palette.core.color), .color(palette.glow.color)))
        }
    }
}
