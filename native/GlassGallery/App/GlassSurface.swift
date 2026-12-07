import FatfishCore
import SwiftUI

extension RGB {
    var color: Color { Color(.sRGB, red: Double(red) / 255, green: Double(green) / 255, blue: Double(blue) / 255) }
}

extension AppPalette {
    static func of(_ scheme: ColorScheme) -> AppPalette { scheme == .dark ? .dark : .light }

    /// Quiet words and marks on glass. The grey tokens are for solid ground: on glass over a loud
    /// backdrop a flat grey can vanish, so the quiet tone is the ink itself, thinned.
    var quietOnGlass: Color { ink.color.opacity(0.72) }
}

extension EnvironmentValues {
    /// The gallery's own switch for the solid stand-in, beside the system's Reduce Transparency and Increase Contrast.
    @Entry var forcesSolid = false
    /// True while ImageRenderer draws the gallery. It cannot draw a scroll view, so the timeline lays its rows out flat.
    @Entry var drawnByImageRenderer = false
}

/// The type scale of ui/space/tokens.css, in the system font.
extension Font {
    static let meta = Font.system(size: 11)
    static let ui = Font.system(size: 13)
    static let pane = Font.system(size: 15)
    static let page = Font.system(size: 20, weight: .semibold)
    static let mono = Font.system(size: 12, design: .monospaced)

    /// The orb's surfaces are set tighter, Linear-style: 12 pt body, 12.5 pt titles, 10.5–11 pt quiet words.
    static let orbBody = Font.system(size: 12)
    static let orbTitle = Font.system(size: 12.5, weight: .semibold)
    static let orbMeta = Font.system(size: 10.5)
    static let orbAction = Font.system(size: 11, weight: .medium)
    static let orbIcon = Font.system(size: 12.5)
}

private struct GlassCapsule: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.forcesSolid) private var forcesSolid
    let lit: Bool

    func body(content: Content) -> some View {
        let palette = AppPalette.of(scheme)
        if forcesSolid || reduceTransparency || contrast == .increased {
            let edge = forcesSolid || contrast == .increased ? palette.ink3 : palette.border
            content
                .background(palette.elevated.color, in: .capsule)
                .overlay { Capsule().strokeBorder(edge.color, lineWidth: 1).allowsHitTesting(false) }
        } else {
            // The tint is a floor under the words: whatever the glass is over, the ink keeps its contrast.
            let ground = lit ? palette.elevated.color.mix(with: palette.control.color, by: 0.3) : palette.elevated.color
            content
                .glassEffect(.regular.tint(ground.opacity(0.62)).interactive(), in: .capsule)
                .overlay {
                    // Glass over a white page has no edge of its own in light mode.
                    if scheme == .light {
                        Capsule().strokeBorder(Color.black.opacity(0.12), lineWidth: 0.75).allowsHitTesting(false)
                    }
                }
        }
    }
}

extension View {
    /// Liquid Glass in a capsule, hairline-framed in light mode; a solid capsule with a clear edge when
    /// the person reduced transparency or raised contrast. `lit` adds a steel cast for a control that is on.
    func glassCapsule(lit: Bool = false) -> some View {
        modifier(GlassCapsule(lit: lit))
    }
}
