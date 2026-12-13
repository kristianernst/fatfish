import FatfishCore
import SwiftUI

/// The fatfish orb: a Metal sphere of sky and cloud (OrbShaders.metal) on clear Liquid Glass, or
/// on a solid disc with a quiet edge under Reduce Transparency. It runs live, holds a single frame
/// under Reduce Motion and in a plate, and blends its state over half a second when the phase changes.
struct DreamyOrb: View {
    /// A representative moment, for every frame that does not move.
    static let still = 7.0

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.solidSurfaces) private var solidSurfaces
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    let phase: OrbPhase
    var diameter = Metric.orb
    var stillImage = false
    @State private var start = Date.now
    @State private var change = (from: SIMD4<Float>.zero, at: Date.distantPast)
    @State private var pausedSettled = false

    var body: some View {
        Group {
            if isSnapshot || stillImage {
                orb(time: Self.still, weights: phase.weights)
            } else {
                TimelineView(.animation(minimumInterval: 1.0 / 30, paused: reduceMotion || pausedSettled)) { context in
                    orb(
                        time: Self.still + context.date.timeIntervalSince(start),
                        weights: (reduceMotion || pausedSettled) ? phase.weights : blend(toward: phase, at: context.date))
                }
            }
        }
        .onChange(of: phase) { old, next in
            change = (blend(toward: old, at: .now), .now)
            if next != .paused { pausedSettled = false }
        }
        .task(id: phase) {
            guard phase == .paused else {
                pausedSettled = false
                return
            }
            if !reduceMotion {
                try? await Task.sleep(for: .milliseconds(550))
            }
            if !Task.isCancelled, phase == .paused {
                pausedSettled = true
            }
        }
        .accessibilityElement()
        .accessibilityLabel("fatfish, \(phase.label)")
    }

    private func blend(toward phase: OrbPhase, at date: Date) -> SIMD4<Float> {
        let k = Float(min(1, max(0, date.timeIntervalSince(change.at) / 0.5)))
        return change.from + (phase.weights - change.from) * (k * k * (3 - 2 * k))
    }

    private func orb(time: Double, weights w: SIMD4<Float>) -> some View {
        let palette = OrbPalette.dreamyBlue
        return sphere(time: time, weights: w, palette: palette)
            // Listening: the sky glows past the sphere, breathing. Skipped completely when idle/capturing.
            .background {
                if w.y > 0.001 {
                    Circle().fill(palette.glow.color)
                        .blur(radius: diameter * 0.22)
                        .opacity(Double(w.y) * (0.3 + 0.25 * (0.5 + 0.5 * sin(time * 1.4))))
                }
            }
    }

    @ViewBuilder private func sphere(time: Double, weights w: SIMD4<Float>, palette: OrbPalette) -> some View {
        let shaded = Rectangle().fill(.white).colorEffect(
            ShaderLibrary.skyCloud(
                .float2(diameter, diameter), .float(time), .float4(w.x, w.y, w.z, w.w),
                .color(palette.deep.color), .color(palette.core.color), .color(palette.glow.color), .color(palette.mist.color)))
            .frame(width: diameter, height: diameter)
            .overlay {
                if phase == .paused { PauseBars(diameter: diameter) }
            }
        if reduceTransparency || solidSurfaces {
            let ground = AppPalette.of(scheme, contrast: contrast)
            shaded
                .background(Circle().fill(ground.elevated.color))
                .overlay { Circle().strokeBorder(ground.border.color, lineWidth: Metric.hairline(contrast: contrast)) }
        } else {
            // Under the sphere the glass shows only where the shader leaves the edge clear.
            shaded.glassEffect(.clear.interactive(), in: .circle)
        }
    }
}

/// Two hairline bars on the paused orb.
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

/// The screen's edge while capture runs: a sky-blue hairline and a short bloom (`EdgeGlow`), turned
/// on the same radius at all four corners.
///
/// Its opacity is bound to `isCaptureActive` and to nothing else. It is not told the orb's phase,
/// so it cannot follow it: it is off while capture is paused or stopped, whatever the orb shows.
struct DreamyEdgeHue: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot
    let isCaptureActive: Bool
    @State private var start = Date.now

    var body: some View {
        Group {
            if isSnapshot {
                field(DreamyOrb.still)
            } else {
                // Nothing is drawn again while the edge is dark. Under Reduce Transparency it holds
                // still: a steady edge, not a shifting veil over the screen.
                TimelineView(.animation(minimumInterval: 1.0 / 30, paused: reduceMotion || reduceTransparency || !isCaptureActive)) { context in
                    field(DreamyOrb.still + context.date.timeIntervalSince(start))
                }
            }
        }
        .opacity(EdgeGlow.opacity(isCaptureActive: isCaptureActive, dark: scheme == .dark))
        .animation(reduceMotion ? Motion.reduced : Motion.edge, value: isCaptureActive)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private func field(_ time: Double) -> some View {
        let palette = OrbPalette.dreamyBlue
        let r = Float(EdgeGlow.cornerRadius)
        let reach = CGFloat(EdgeGlow.reach)
        return GeometryReader { proxy in
            let size = proxy.size
            let topH = min(reach, size.height)
            let bottomH = min(reach, max(0, size.height - topH))
            let midH = max(0, size.height - topH - bottomH)
            let leftW = min(reach, size.width)
            let rightW = min(reach, max(0, size.width - leftW))
            VStack(spacing: 0) {
                strip(fullSize: size, origin: .zero, radii: r, time: time, palette: palette)
                    .frame(width: size.width, height: topH)
                if midH > 0 {
                    HStack(spacing: 0) {
                        strip(fullSize: size, origin: CGPoint(x: 0, y: topH), radii: r, time: time, palette: palette)
                            .frame(width: leftW, height: midH)
                        Spacer(minLength: 0)
                        if rightW > 0 {
                            strip(fullSize: size, origin: CGPoint(x: size.width - rightW, y: topH), radii: r, time: time, palette: palette)
                                .frame(width: rightW, height: midH)
                        }
                    }
                    .frame(width: size.width, height: midH)
                }
                if bottomH > 0 {
                    strip(fullSize: size, origin: CGPoint(x: 0, y: size.height - bottomH), radii: r, time: time, palette: palette)
                        .frame(width: size.width, height: bottomH)
                }
            }
        }
    }

    private func strip(fullSize: CGSize, origin: CGPoint, radii r: Float, time: Double, palette: OrbPalette) -> some View {
        Rectangle().fill(.white).colorEffect(
            ShaderLibrary.dreamyEdgeHue(
                .float2(fullSize), .float4(r, r, r, r), .float(time), .floatArray(EdgeGlow.profile), .float(EdgeGlow.resolution),
                .color(palette.core.color), .color(palette.glow.color), .float2(origin)))
    }
}
