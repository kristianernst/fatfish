import FatfishCore
import SwiftUI

/// The fatfish orb: a Metal sphere of sky and cloud (OrbShaders.metal) on clear Liquid Glass, or
/// on a solid disc with a quiet edge under Reduce Transparency. It runs live, holds a single frame
/// under Reduce Motion and in a plate, and blends its state over half a second when the phase changes.
///
/// It draws only as often as its phase needs: a dozen frames a second at rest, where the sky drifts
/// about a point a second, more while it listens or writes, full rate only while a change blends,
/// and none once it has settled into Paused.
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
    var heldForPrivacy = false
    @State private var start = Date.now
    @State private var change = (from: SIMD4<Float>.zero, at: Date.distantPast)
    /// From a phase change until its blend is done.
    @State private var blending = false
    @State private var pausedSettled = false

    var body: some View {
        Group {
            if isSnapshot || stillImage {
                orb(time: Self.still, weights: phase.weights)
            } else {
                let frozen = reduceMotion || pausedSettled
                TimelineView(.animation(minimumInterval: blending ? OrbPhase.blendInterval : phase.frameInterval, paused: frozen)) { context in
                    orb(
                        time: Self.still + context.date.timeIntervalSince(start),
                        weights: frozen ? phase.weights : blend(toward: phase, at: context.date))
                }
            }
        }
        .onChange(of: phase) { old, _ in
            guard !isSnapshot, !stillImage, !reduceMotion else { return }
            change = (blend(toward: old, at: .now), .now)
            blending = true
            pausedSettled = false
        }
        .task(id: phase) {
            if !isSnapshot, !stillImage, !reduceMotion {
                try? await Task.sleep(for: .milliseconds(550))
            }
            guard !Task.isCancelled else { return }
            blending = false
            pausedSettled = phase == .paused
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
        // Listening: the sky glows just past the sphere, breathing. A drawn falloff rather than a
        // blur, so it ends a fixed few points out and the orb's panel, 8 pt round it, never cuts it.
        let reach = (diameter * 0.18).rounded()
        return sphere(time: time, weights: w, palette: palette)
            .background {
                if w.y > 0.001 {
                    Circle()
                        .fill(
                            RadialGradient(
                                stops: [
                                    .init(color: palette.glow.color, location: 0),
                                    .init(color: palette.glow.color.opacity(0.42), location: 0.35),
                                    .init(color: palette.glow.color.opacity(0.12), location: 0.7),
                                    .init(color: palette.glow.color.opacity(0), location: 1),
                                ],
                                center: .center, startRadius: diameter * 0.5 - 1, endRadius: diameter * 0.5 + reach))
                        .frame(width: diameter + 2 * reach, height: diameter + 2 * reach)
                        .opacity(Double(w.y) * (0.5 + 0.3 * (0.5 + 0.5 * sin(time * 1.4))))
                        .allowsHitTesting(false)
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
                if heldForPrivacy {
                    Image(systemName: "lock.fill")
                        .font(.orbTitle)
                        .foregroundStyle(Color(white: 0.25).opacity(0.8))
                        .allowsHitTesting(false)
                } else if phase == .paused { PauseBars(diameter: diameter) }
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

private extension OrbPhase {
    /// While one phase blends into the next.
    static let blendInterval = 1.0 / 30

    /// How often the orb draws once a phase has settled. At rest the sky drifts about a point a
    /// second, a fifth of a pixel a frame at twelve: no step can be seen. Listening breathes over
    /// four and a half seconds; writing curls the middle for a second at a time.
    var frameInterval: Double {
        switch self {
        case .capturing, .paused: 1.0 / 12
        case .listening: 1.0 / 20
        case .writing: Self.blendInterval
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

/// The screen's edge while capture runs: soft sky light at the display's edge and a bloom inside
/// it (`EdgeGlow.profile`), turned on the same radius at all four corners.
///
/// Its opacity is bound to `isCaptureActive` and to nothing else. It is not told the orb's phase,
/// so it cannot follow it: it is off while capture is paused or stopped, whatever the orb shows.
/// It fades in over `Motion.edge`, including the first time it is put on screen with capture
/// already running, and goes out faster, so a pause reads as a pause at once.
struct DreamyEdgeHue: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    let isCaptureActive: Bool
    @State private var start = Date.now
    /// False until the edge has been on screen for a frame.
    @State private var arrived = false

    var body: some View {
        let lit = isCaptureActive && (arrived || isSnapshot)
        let strength = EdgeGlow.opacity(isCaptureActive: true, dark: scheme == .dark) * (contrast == .increased ? 1.3 : 1)
        Group {
            if isSnapshot {
                field(DreamyOrb.still)
            } else {
                // Nothing is drawn again while the edge is dark. Under Reduce Transparency it holds
                // still: a steady edge, not a shifting veil over the screen. The swell is slow
                // enough that a dozen frames a second carry it.
                TimelineView(.animation(minimumInterval: 1.0 / 12, paused: reduceMotion || reduceTransparency || !lit)) { context in
                    field(DreamyOrb.still + context.date.timeIntervalSince(start))
                }
            }
        }
        .opacity(lit ? min(1, strength) : 0)
        .animation(reduceMotion ? Motion.reduced : lit ? Motion.edge : Motion.leave, value: lit)
        // A turn after the first frame, so the change animates rather than landing with it.
        .task {
            await Task.yield()
            arrived = true
        }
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
