import FatfishCore
import SwiftUI

// Every colour, size, radius and curve the app's views use. A view reads a token, never a literal.
// The colour values themselves are FatfishCore's AppPalette, which the menu bar fish shares.

extension RGB {
    var color: Color { Color(.sRGB, red: red, green: green, blue: blue) }
}

extension AppPalette {
    static func of(_ scheme: ColorScheme) -> AppPalette { scheme == .dark ? .dark : .light }

    /// Quiet words on glass. A flat grey can vanish over a loud backdrop, so it is the ink, thinned.
    var quietOnGlass: Color { ink.color.opacity(0.72) }
}

extension Font {
    /// A timeline row: its title and its real time.
    static let rowTitle = Font.system(size: 13, weight: .medium)
    static let rowTime = Font.system(size: 11.5).monospacedDigit()
    static let dayHeader = Font.system(size: 12, weight: .medium)

    /// The reading column.
    static let readingTitle = Font.system(size: 18, weight: .semibold)
    static let readingBody = Font.system(size: 12.5)
    static let readingCode = Font.system(size: 12, design: .monospaced)
    static let entryTitle = Font.system(size: 13, weight: .medium)

    /// Controls, sheets and the HUD.
    static let control = Font.system(size: 13)
    static let controlStrong = Font.system(size: 13, weight: .medium)
    static let sheetTitle = Font.system(size: 15, weight: .semibold)
    /// Provenance, captions and anything else that should stay quiet.
    static let quiet = Font.system(size: 11)
    static let tile = Font.system(size: 10.5, weight: .semibold)
}

enum Metric {
    static let window = CGSize(width: 1040, height: 680)
    static let timelineWidth: CGFloat = 348
    static let rowHeight: CGFloat = 36
    static let rowRadius: CGFloat = 8
    static let rowInset: CGFloat = 10
    static let gutter: CGFloat = 12
    static let readingInset: CGFloat = 28
    static let readingWidth: CGFloat = 620

    static let icon: CGFloat = 18
    static let iconRadius: CGFloat = 5
    /// How far a stacked icon tucks under the one before it.
    static let iconOverlap: CGFloat = -5

    static let pillRadius: CGFloat = 28
    static let cardRadius: CGFloat = 12
    static let controlHeight: CGFloat = 28
    static let dot: CGFloat = 7

    static let hudHeight: CGFloat = 44
    /// The clear box the HUD floats in: room to follow a drag before it leaves.
    static let hudPanel = CGSize(width: 720, height: 132)
    static let sheet = CGSize(width: 580, height: 660)
    static let toolbarHeight: CGFloat = 52
}

enum Motion {
    static let quick = Animation.easeOut(duration: 0.16)
    static let press = Animation.easeOut(duration: 0.1)
    /// The HUD coming home after a drag: the small bounce a flick earns.
    static let settle = Animation.spring(response: 0.3, dampingFraction: 0.8)
    static let leave = Animation.spring(response: 0.4, dampingFraction: 1)
    /// What every motion becomes under Reduce Motion: a crossfade.
    static let reduced = Animation.easeOut(duration: 0.2)
    /// How long the HUD stays when nobody touches it.
    static let hudLinger = Duration.seconds(4)
}

extension EnvironmentValues {
    /// True while ImageRenderer draws a plate. It cannot draw a scroll view or anything AppKit
    /// owns, so content lays out flat and the toolbar is a stand-in.
    @Entry var isSnapshot = false
    /// Forces the solid stand-in for glass, as Reduce Transparency does.
    @Entry var solidSurfaces = false
}

private struct GlassSurface<S: Shape>: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.solidSurfaces) private var solidSurfaces
    let shape: S
    let interactive: Bool

    func body(content: Content) -> some View {
        let palette = AppPalette.of(scheme)
        if solidSurfaces || reduceTransparency || contrast == .increased {
            content
                .background(palette.elevated.color, in: shape)
                .overlay { shape.stroke(palette.border.color, lineWidth: 1).allowsHitTesting(false) }
        } else {
            // The tint is a floor under the words: whatever the glass is over, the ink keeps its contrast.
            content
                .glassEffect(.regular.tint(palette.elevated.color.opacity(0.62)).interactive(interactive), in: shape)
                .overlay {
                    // Glass over a white page has no edge of its own in light mode.
                    if scheme == .light { shape.stroke(Color.black.opacity(0.12), lineWidth: 0.75).allowsHitTesting(false) }
                }
        }
    }
}

extension View {
    /// Liquid Glass, or a solid surface with a clear edge when the person reduced transparency or
    /// raised contrast.
    func glassSurface(in shape: some Shape = .capsule, interactive: Bool = false) -> some View {
        modifier(GlassSurface(shape: shape, interactive: interactive))
    }
}
