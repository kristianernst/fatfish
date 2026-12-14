import AppKit
import FatfishCore
import SwiftUI

// Every colour, size, radius and curve the app's views use. A view reads a token, never a literal.
// The colour values themselves are FatfishCore's AppPalette, which the menu bar fish shares.

extension RGB {
    var color: Color { Color(.sRGB, red: red, green: green, blue: blue) }
}

extension AppPalette {
    static func of(_ scheme: ColorScheme) -> AppPalette { scheme == .dark ? .dark : .light }

    /// The scheme's palette, one step stronger on every edge and text tier under Increase Contrast.
    static func of(_ scheme: ColorScheme, contrast: ColorSchemeContrast) -> AppPalette {
        let base = of(scheme)
        return contrast == .increased ? base.increasedContrast : base
    }

    /// Dark by its ground, so a promoted Increase Contrast palette still counts as dark.
    private var isDark: Bool { canvas == AppPalette.dark.canvas }

    /// A quiet pill, chip, input or notice: the ink, barely there. No stroke.
    var quietFill: Color { ink.color.opacity(isDark ? 0.08 : 0.05) }
    /// Instant hover feedback on a row, tab or icon button.
    var hoverFill: Color { ink.color.opacity(isDark ? 0.05 : 0.035) }

    /// Quiet words on glass. A flat grey can vanish over a loud backdrop, so it is the ink, thinned.
    var quietOnGlass: Color { ink.color.opacity(0.72) }
}

extension Font {
    /// A timeline row: its title and its real time.
    static let rowTitle = Font.system(size: 13, weight: .regular)
    static let rowTitleSelected = Font.system(size: 13, weight: .medium)
    static let rowTime = Font.system(size: 11).monospacedDigit()
    static let dayHeader = Font.system(size: 11, weight: .medium)
    /// A group's header, Linear style, in ink3.
    static let sectionLabel = Font.system(size: 11, weight: .medium)

    /// The reading column.
    static let readingTitle = Font.system(size: 20, weight: .semibold)
    static let readingBody = Font.system(size: 13)
    static let readingCode = Font.system(size: 12, design: .monospaced)
    static let entryTitle = Font.system(size: 13, weight: .medium)

    /// Controls, sheets and the HUD.
    static let control = Font.system(size: 13)
    static let controlStrong = Font.system(size: 13, weight: .medium)
    /// Liquid Glass dropdown and context menu rows.
    static let menuItem = Font.system(size: 13)
    static let menuItemStrong = Font.system(size: 13, weight: .medium)
    static let menuShortcut = Font.system(size: 11.5, design: .monospaced).monospacedDigit()
    /// A compact pill set beside 12.5 pt prose or inside a card.
    static let compactControl = Font.system(size: 12, weight: .medium)
    static let hudAction = Font.system(size: 12, weight: .medium)
    static let sheetTitle = Font.system(size: 15, weight: .semibold)
    /// An empty state: its one line of title, and the glyph above it.
    static let emptyTitle = Font.system(size: 13, weight: .medium)
    static let emptySymbol = Font.system(size: 28, weight: .light)
    /// Provenance, captions and anything else that should stay quiet.
    static let quiet = Font.system(size: 11)
    /// Paths and technical captions in setup and metadata.
    static let quietCode = Font.system(size: 11, design: .monospaced)
    /// Quiet leading icons on settings, setup and list rows.
    static let rowIcon = Font.system(size: 13, weight: .medium)
    /// Quiet micro-icons beside timestamps and provenance.
    static let metaIcon = Font.system(size: 10, weight: .medium)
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
    static let minWindow = CGSize(width: 820, height: 520)
    static let timelineWidth: CGFloat = 320
    static let minTimelineWidth: CGFloat = 290
    static let maxTimelineWidth: CGFloat = 440
    static let minReadingWidth: CGFloat = 420

    /// Clamps a proposed sidebar width within comfortable bounds while reserving room for reading.
    static func clampedTimelineWidth(_ proposed: CGFloat, windowWidth: CGFloat) -> CGFloat {
        let maxAllowed = max(minTimelineWidth, min(maxTimelineWidth, windowWidth - minReadingWidth))
        return min(maxAllowed, max(minTimelineWidth, proposed.rounded()))
    }
    static let rowHeight: CGFloat = 36
    static let rowRadius: CGFloat = 8
    static let rowInset: CGFloat = 10
    static let gutter: CGFloat = 10
    static let readingInset: CGFloat = 44
    /// 13 pt body text on a ~1.5 line height.
    static let bodyLineSpacing: CGFloat = 4.5
    /// A window's picture in the reading column.
    static let pictureWidth: CGFloat = 480
    /// Where an item's body starts: past its icon, under its title.
    static let entryIndent: CGFloat = icon + 9
    static let hairline: CGFloat = 0.75
    /// A hairline that thickens to a full point under Increase Contrast.
    static func hairline(contrast: ColorSchemeContrast) -> CGFloat { contrast == .increased ? 1 : hairline }

    static let icon: CGFloat = 16
    static let headerIcon: CGFloat = 18
    /// The ring in the row's own colour that keeps stacked tiles apart.
    static let iconRing: CGFloat = 1.25
    /// How far a stacked icon tucks under the one before it.
    static let iconOverlap: CGFloat = -3.5

    static let pillRadius: CGFloat = 28
    static let cardRadius: CGFloat = 12
    static let groupRadius: CGFloat = 10
    static let menuWidth: CGFloat = 228
    static let submenuWidth: CGFloat = 240
    static let sourcesDropdownWidth: CGFloat = 280
    static let menuRowHeight: CGFloat = 30
    static let menuPadding: CGFloat = 4
    static let menuSubmenuGap: CGFloat = 4
    static let menuSearchHeight: CGFloat = 34
    static let controlHeight: CGFloat = 28
    static let compactControlHeight: CGFloat = 24
    static let dot: CGFloat = 7
    /// An icon-only button's square hit target.
    static let iconButton: CGFloat = 28
    /// A single-line setting row: all sources fit comfortably without scrolling.
    static let settingRowHeight: CGFloat = 34
    /// Leading icon column width inside a setting row so labels align cleanly.
    static let settingIconWidth: CGFloat = 18
    static let setupWidth: CGFloat = 520
    /// How far a group's rows and its section label sit in from the group's edge.
    static let groupInset: CGFloat = 10

    static let hudHeight: CGFloat = 36
    /// A button inside the capsule, inset evenly from its edge.
    static let hudButtonHeight: CGFloat = 26
    /// The clear box the HUD floats in: room to follow a drag before it leaves.
    static let hudPanel = CGSize(width: 720, height: 132)
    /// Fits under the toolbar of the smallest window with room to spare:
    /// `sheet.height <= minWindow.height - toolbarHeight - 16` and `sheet.width <= minWindow.width - 40`.
    static let sheet = CGSize(width: 580, height: 440)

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
    static let reduced = Animation.easeOut(duration: 0.15)
    /// How long the HUD stays when nobody touches it.
    static let hudLinger = Duration.seconds(4)
    /// The orb opening into its capsule and sheet, and a keyframe flying into the filmstrip.
    static let unfold = Animation.spring(response: 0.38, dampingFraction: 0.85)
    /// The screen's edge coming on and going off with capture.
    static let edge = Animation.easeInOut(duration: 0.8)

    /// `animation`, or a crossfade when the person reduced motion. For code outside a view, which
    /// cannot read the environment.
    @MainActor static func adaptive(_ animation: Animation) -> Animation {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? reduced : animation
    }
}

extension EnvironmentValues {
    /// True while ImageRenderer draws a plate. It cannot draw a scroll view or anything AppKit
    /// owns, so content lays out flat and the toolbar is a stand-in.
    @Entry var isSnapshot = false
    /// Forces the solid stand-in for glass, as Reduce Transparency does.
    @Entry var solidSurfaces = false
}

/// What sits behind a window's content. On a live desktop, macOS 26 vibrancy under a calm veil of
/// the palette's ground, so the desktop breathes through. A plate, Reduce Transparency or Increase
/// Contrast gets the solid ground.
struct WindowBackdrop: View {
    enum Surface {
        case canvas, sidebar, sheet
    }

    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.solidSurfaces) private var solidSurfaces
    @Environment(\.isSnapshot) private var isSnapshot
    let surface: Surface

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        if isSnapshot || solidSurfaces || reduceTransparency || contrast == .increased {
            surface == .sidebar ? palette.surface.color : palette.canvas.color
        } else {
            VisualEffectBackdrop(material: material).overlay { veil(palette) }
        }
    }

    private var material: NSVisualEffectView.Material {
        switch surface {
        case .canvas: .underWindowBackground
        case .sidebar: .sidebar
        case .sheet: .popover
        }
    }

    private func veil(_ palette: AppPalette) -> Color {
        let dark = scheme == .dark
        return switch surface {
        case .canvas: palette.canvas.color.opacity(dark ? 0.72 : 0.82)
        case .sidebar: palette.surface.color.opacity(dark ? 0.56 : 0.68)
        case .sheet: palette.canvas.color.opacity(dark ? 0.76 : 0.84)
        }
    }
}

/// Behind-window vibrancy that dims with the window when it is not key.
private struct VisualEffectBackdrop: NSViewRepresentable {
    let material: NSVisualEffectView.Material

    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.blendingMode = .behindWindow
        view.state = .followsWindowActiveState
        view.material = material
        return view
    }

    func updateNSView(_ view: NSVisualEffectView, context: Context) {
        view.material = material
    }
}

enum GlassStyle {
    case standard
    /// Liquid Glass over a denser elevated-grey floor with a 0.5 pt hairline, keeping ink legible
    /// over bright desktop backdrops.
    case floored
    /// Lighter, more translucent glass for navigation chrome: tabs, the scope bar, an empty
    /// state's medallion, icon chips.
    case subtle
    /// Primary Liquid Glass dropdown / right-click context menu panel.
    case menu
    /// Elevated cascading submenu panel lifted one tonal step beside a primary menu.
    case submenu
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
            // Under Increase Contrast the edge is ink3, which clears 5:1 on every ground.
            content
                .background(palette.elevated.color, in: shape)
                .overlay {
                    shape.strokeBorder(contrast == .increased ? palette.ink3.color : palette.border.color, lineWidth: 1)
                        .allowsHitTesting(false)
                }
        } else {
            switch style {
            case .standard:
                // The tint is a floor under the words: whatever the glass is over, the ink keeps its contrast.
                content
                    .glassEffect(.regular.tint(palette.elevated.color.opacity(0.62)).interactive(interactive), in: shape)
                    .overlay { rim(dark: (0.18, 0.04), light: 0.08).allowsHitTesting(false) }
            case .floored:
                content
                    .background(palette.elevated.color.opacity(scheme == .dark ? 0.9 : 0.84), in: shape)
                    .glassEffect(.regular.interactive(interactive), in: shape)
                    .overlay {
                        shape.strokeBorder(palette.ink.color.opacity(scheme == .dark ? 0.1 : 0.12), lineWidth: 0.5)
                            .allowsHitTesting(false)
                    }
            case .subtle:
                content
                    .glassEffect(
                        .regular.tint(palette.elevated.color.opacity(scheme == .dark ? 0.34 : 0.45)).interactive(interactive),
                        in: shape)
                    .overlay { rim(dark: (0.14, 0.03), light: 0.07).allowsHitTesting(false) }
            case .menu:
                content
                    .glassEffect(
                        .regular.tint(palette.elevated.color.opacity(scheme == .dark ? 0.76 : 0.74)).interactive(interactive),
                        in: shape)
                    .overlay { rim(dark: (0.20, 0.04), light: 0.11).allowsHitTesting(false) }
            case .submenu:
                content
                    .glassEffect(
                        .regular.tint((scheme == .dark ? palette.panel : palette.elevated).color.opacity(scheme == .dark ? 0.82 : 0.80)).interactive(interactive),
                        in: shape)
                    .overlay { rim(dark: (0.24, 0.05), light: 0.12).allowsHitTesting(false) }
            }
        }
    }

    /// Light glass over a white page has no edge of its own, so it gets a quiet dark one. Dark glass
    /// catches light along its top: a half-point specular edge that fades down the sides.
    @ViewBuilder private func rim(dark: (top: Double, bottom: Double), light: Double) -> some View {
        if scheme == .light {
            shape.strokeBorder(Color.black.opacity(light), lineWidth: Metric.hairline)
        } else {
            shape.strokeBorder(
                LinearGradient(colors: [.white.opacity(dark.top), .white.opacity(dark.bottom)], startPoint: .top, endPoint: .bottom),
                lineWidth: 0.5)
        }
    }
}

extension View {
    /// A hairline on the image itself, so a white screenshot remains legible on a white page.
    func pictureRim(in shape: some InsettableShape, color: Color, contrast: ColorSchemeContrast) -> some View {
        overlay {
            shape.strokeBorder(color, lineWidth: Metric.hairline(contrast: contrast))
                .allowsHitTesting(false)
        }
    }

    /// Liquid Glass, or a solid surface with a clear edge when the person reduced transparency or
    /// raised contrast.
    func glassSurface(
        in shape: some InsettableShape = .capsule, interactive: Bool = false, style: GlassStyle = .standard
    ) -> some View {
        modifier(GlassSurface(shape: shape, interactive: interactive, style: style))
    }
}
