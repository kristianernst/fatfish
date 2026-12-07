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
    /// A compact pill set beside 12.5 pt prose or inside a card.
    static let compactControl = Font.system(size: 12, weight: .medium)
    static let hudAction = Font.system(size: 12, weight: .medium)
    static let sheetTitle = Font.system(size: 15, weight: .semibold)
    /// Provenance, captions and anything else that should stay quiet.
    static let quiet = Font.system(size: 11)
    /// Compact icon glyphs inside chips and badges.
    static let badge = Font.system(size: 9, weight: .semibold)
    /// The desktop orb's surfaces, set tighter: a 13 pt title, 12 pt prose and input, 11 pt controls.
    static let orbTitle = Font.system(size: 13, weight: .semibold)
    static let orbBody = Font.system(size: 12)
    static let orbControl = Font.system(size: 11)

    /// An app's initial or a glyph on a tile, in proportion to the tile.
    static func tile(_ side: CGFloat) -> Font { .system(size: (side * 0.56).rounded(), weight: .semibold) }
}

enum Metric {
    static let window = CGSize(width: 1080, height: 720)
    static let timelineWidth: CGFloat = 384
    static let rowHeight: CGFloat = 36
    static let rowRadius: CGFloat = 8
    static let rowInset: CGFloat = 10
    static let gutter: CGFloat = 10
    static let readingInset: CGFloat = 40
    static let readingWidth: CGFloat = 640
    /// 12.5 pt body text on a 1.45 line height.
    static let bodyLineSpacing: CGFloat = 3.2
    /// A window's picture in the reading column.
    static let pictureWidth: CGFloat = 480
    /// Where an item's body starts: past its icon, under its title.
    static let entryIndent: CGFloat = icon + 9
    static let hairline: CGFloat = 0.75

    static let icon: CGFloat = 16
    static let headerIcon: CGFloat = 18
    /// The ring in the row's own colour that keeps stacked tiles apart.
    static let iconRing: CGFloat = 1.25
    /// How far a stacked icon tucks under the one before it.
    static let iconOverlap: CGFloat = -6

    static let pillRadius: CGFloat = 28
    static let cardRadius: CGFloat = 12
    static let groupRadius: CGFloat = 10
    static let controlHeight: CGFloat = 28
    static let compactControlHeight: CGFloat = 24
    static let dot: CGFloat = 7

    static let hudHeight: CGFloat = 36
    /// A button inside the capsule, inset evenly from its edge.
    static let hudButtonHeight: CGFloat = 26
    /// The clear box the HUD floats in: room to follow a drag before it leaves.
    static let hudPanel = CGSize(width: 720, height: 132)
    static let sheet = CGSize(width: 640, height: 780)

    /// The desktop orb, its note capsule and its notes sheet.
    static let orb: CGFloat = 40
    static let orbCapsule = CGSize(width: 300, height: 34)
    static let orbSheetWidth: CGFloat = 288
    static let orbGap: CGFloat = 8
    /// How far the orb sits in from the screen's top right corner.
    static let orbInset: CGFloat = 12
    /// A keyframe in the brief's filmstrip.
    static let evidence = CGSize(width: 136, height: 85)
    static let toolbarHeight: CGFloat = 52

    /// The corner of a tile `side` points wide: a squircle at every size.
    static func iconRadius(_ side: CGFloat) -> CGFloat { side * 0.28 }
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
    /// The orb opening into its capsule and sheet, and a keyframe flying into the filmstrip.
    static let unfold = Animation.spring(response: 0.38, dampingFraction: 0.85)
    /// The screen's edge coming on and going off with capture.
    static let edge = Animation.easeInOut(duration: 0.8)
}

extension EnvironmentValues {
    /// True while ImageRenderer draws a plate. It cannot draw a scroll view or anything AppKit
    /// owns, so content lays out flat and the toolbar is a stand-in.
    @Entry var isSnapshot = false
    /// Forces the solid stand-in for glass, as Reduce Transparency does.
    @Entry var solidSurfaces = false
}

enum GlassStyle {
    case standard
    /// Liquid Glass over a denser elevated-grey floor with a 0.5 pt hairline, keeping ink legible
    /// over bright desktop backdrops.
    case floored
}

private struct GlassSurface<S: InsettableShape>: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.solidSurfaces) private var solidSurfaces
    let shape: S
    let interactive: Bool
    let style: GlassStyle

    func body(content: Content) -> some View {
        let palette = AppPalette.of(scheme)
        if solidSurfaces || reduceTransparency || contrast == .increased {
            content
                .background(palette.elevated.color, in: shape)
                .overlay { shape.strokeBorder(palette.border.color, lineWidth: 1).allowsHitTesting(false) }
        } else {
            switch style {
            case .standard:
                // The tint is a floor under the words: whatever the glass is over, the ink keeps its contrast.
                content
                    .glassEffect(.regular.tint(palette.elevated.color.opacity(0.62)).interactive(interactive), in: shape)
                    .overlay { standardRim.allowsHitTesting(false) }
            case .floored:
                content
                    .background(palette.elevated.color.opacity(scheme == .dark ? 0.9 : 0.84), in: shape)
                    .glassEffect(.regular.interactive(interactive), in: shape)
                    .overlay {
                        shape.strokeBorder(palette.ink.color.opacity(scheme == .dark ? 0.1 : 0.12), lineWidth: 0.5)
                            .allowsHitTesting(false)
                    }
            }
        }
    }

    /// Light glass over a white page has no edge of its own, so it gets a quiet dark one. Dark glass
    /// catches light along its top: a half-point specular edge that fades down the sides.
    @ViewBuilder private var standardRim: some View {
        if scheme == .light {
            shape.strokeBorder(Color.black.opacity(0.11), lineWidth: Metric.hairline)
        } else {
            shape.strokeBorder(LinearGradient(colors: [.white.opacity(0.22), .white.opacity(0.05)], startPoint: .top, endPoint: .bottom), lineWidth: 0.5)
        }
    }
}

extension View {
    /// Liquid Glass, or a solid surface with a clear edge when the person reduced transparency or
    /// raised contrast.
    func glassSurface(
        in shape: some InsettableShape = .capsule, interactive: Bool = false, style: GlassStyle = .standard
    ) -> some View {
        modifier(GlassSurface(shape: shape, interactive: interactive, style: style))
    }
}
