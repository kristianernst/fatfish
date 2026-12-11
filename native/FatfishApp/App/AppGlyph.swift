import AppKit
import FatfishCore
import SwiftUI

/// Loads authentic, official full-color brand icons bundled under `AppIcons/<slug>.png`
/// (rendered at crisp 64x64 Retina from official MIT/CC0 SVGs). Never draws fake app logos.
@MainActor
enum OfficialBrandIcon {
    private static var cache: [String: NSImage] = [:]

    static func image(for glyph: SupportedAppGlyph) -> NSImage? {
        guard let slug = glyph.bundledIconName else { return nil }
        if let cached = cache[slug] {
            return cached
        }
        guard let url = Bundle.main.url(forResource: slug, withExtension: "png", subdirectory: "AppIcons"),
            let image = NSImage(contentsOf: url)
        else {
            return nil
        }
        image.size = NSSize(width: 32, height: 32)
        cache[slug] = image
        return image
    }
}

/// Renders an official full-color brand icon when available for `glyph`, or an honest native
/// SF Symbol for generic concepts (`Windows`, `Notes`, `Shell`, etc.).
struct AppGlyphView: View {
    let glyph: SupportedAppGlyph
    var side: CGFloat = 15

    var body: some View {
        Group {
            if let brandImage = OfficialBrandIcon.image(for: glyph) {
                Image(nsImage: brandImage)
                    .resizable()
                    .interpolation(.high)
                    .scaledToFit()
            } else {
                Image(systemName: glyph.fallbackSymbol)
                    .resizable()
                    .scaledToFit()
                    .padding(side * 0.06)
            }
        }
        .frame(width: side, height: side)
    }
}

/// Companion agent mark matching Sidekicks (`sk.agents.svg`): a sculpted tilted orb in the current
/// foreground ink with two rounded-pill eyes cut out via even-odd fill so glass and backgrounds
/// show cleanly through.
private nonisolated struct AgentCompanionMarkShape: Shape {
    func path(in rect: CGRect) -> Path {
        let sx = rect.width / 24.0
        let sy = rect.height / 24.0
        func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + x * sx, y: rect.minY + y * sy)
        }

        var path = Path()
        // Sculpted outer orb (exact cubic Beziers from 24x24 viewBox).
        path.move(to: pt(10.94, 2.66))
        path.addCurve(to: pt(21.54, 10.91), control1: pt(16.42, 2.04), control2: pt(20.93, 5.54))
        path.addCurve(to: pt(13.06, 21.34), control1: pt(22.15, 16.28), control2: pt(18.55, 20.71))
        path.addCurve(to: pt(2.46, 13.09), control1: pt(7.58, 21.96), control2: pt(3.07, 18.46))
        path.addCurve(to: pt(10.94, 2.66), control1: pt(1.85, 7.72), control2: pt(5.45, 3.29))
        path.closeSubpath()

        // Two -6.5 deg tilted rounded-pill eye cutouts (even-odd fill knocks them out cleanly).
        let tilt = CGFloat(-6.5 * .pi / 180.0)
        func addEye(centerX: CGFloat, centerY: CGFloat, width: CGFloat, height: CGFloat) {
            let local = CGRect(x: -width / 2.0, y: -height / 2.0, width: width, height: height)
            let radius = width / 2.0
            var transform = CGAffineTransform(translationX: rect.minX + centerX * sx, y: rect.minY + centerY * sy)
            transform = transform.scaledBy(x: sx, y: sy)
            transform = transform.rotated(by: tilt)
            let pill = CGPath(roundedRect: local, cornerWidth: radius, cornerHeight: radius, transform: &transform)
            path.addPath(Path(pill))
        }

        // Left eye: top cap center (10.31, 8.965) -> bottom cap center (10.69, 12.235), r = 1.28.
        addEye(centerX: 10.50, centerY: 10.60, width: 2.56, height: 5.85)
        // Right eye: top cap center (15.245, 8.51) -> bottom cap center (15.595, 11.57), r = 1.215.
        addEye(centerX: 15.42, centerY: 10.04, width: 2.43, height: 5.51)

        return path
    }
}

struct AgentCompanionMark: View {
    var side: CGFloat = Metric.icon

    var body: some View {
        AgentCompanionMarkShape()
            .fill(style: FillStyle(eoFill: true))
            .frame(width: side, height: side)
    }
}
