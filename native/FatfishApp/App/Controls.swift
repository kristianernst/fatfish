import FatfishCore
import SwiftUI

/// A squircle icon: an app's own macOS icon, a first-class supported app/source vector mark,
/// an SF Symbol glyph, or an initial fallback for unknown apps.
struct ItemIcon: View {
    enum Mark {
        case app(String, bundleID: String? = nil)
        case glyph(SupportedAppGlyph)
        case symbol(String, scale: Image.Scale = .small)
    }

    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let mark: Mark
    var size = Metric.icon
    var label: String?

    init(item: MomentItem, size: CGFloat = Metric.icon) {
        self.size = size
        self.label = item.app.name
        self.mark = switch item.kind {
        case .appshot: .app(item.app.name, bundleID: item.app.bundleID)
        case .note: .glyph(.note)
        case .code:
            if let feeder = item.feeder {
                .glyph(SupportedApps.glyph(for: feeder))
            } else if let glyph = SupportedApps.glyph(forAppName: item.app.name, bundleID: item.app.bundleID) {
                .glyph(glyph)
            } else {
                .symbol("chevron.left.forwardslash.chevron.right", scale: .small)
            }
        }
    }

    init(mark: Mark, size: CGFloat = Metric.icon) {
        self.mark = mark
        self.size = size
        self.label = nil
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let tile = RoundedRectangle(cornerRadius: Metric.iconRadius(size), style: .continuous)
        Group {
            if let icon = appName.flatMap({ model.icons[$0] }) {
                Image(nsImage: icon).resizable().interpolation(.high)
            } else if let brandImage = officialBrandImage {
                Image(nsImage: brandImage)
                    .resizable()
                    .interpolation(.high)
                    .scaledToFit()
            } else {
                fallbackGlyph
                    .font(.tile(size))
                    .foregroundStyle(palette.icon.color)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.panel.color, in: tile)
            }
        }
        .frame(width: size, height: size)
        .task(id: appName) {
            if let appName { await model.ensureIcon(for: appName) }
        }
        .accessibilityHidden(label == nil)
        .accessibilityLabel(label ?? "")
    }

    private var appName: String? {
        switch mark {
        case .app(let name, _): name
        case .glyph(.cursor): "Cursor"
        case .glyph, .symbol: nil
        }
    }

    private var officialBrandImage: NSImage? {
        switch mark {
        case .app(let name, let bundleID):
            SupportedApps.glyph(forAppName: name, bundleID: bundleID)
                .flatMap(OfficialBrandIcon.image(for:))
        case .glyph(let supported):
            OfficialBrandIcon.image(for: supported)
        case .symbol:
            nil
        }
    }

    @ViewBuilder private var fallbackGlyph: some View {
        switch mark {
        case .app(let name, let bundleID):
            if let supported = SupportedApps.glyph(forAppName: name, bundleID: bundleID) {
                Image(systemName: supported.fallbackSymbol).imageScale(.small)
            } else {
                Text(name.prefix(1))
            }
        case .glyph(let supported):
            Image(systemName: supported.fallbackSymbol).imageScale(.small)
        case .symbol(let symbol, let scale):
            Image(systemName: symbol).imageScale(scale)
        }
    }
}

/// Up to three icons, each tucked under the one before. A ring in the row's own colour knocks each
/// tile out of the one beneath, so the stack reads as separate tiles.
struct IconStack: View {
    let items: [MomentItem]
    let ring: Color
    var size = Metric.icon

    /// Three tiles, overlapped: what a stack of any count is laid out in, so titles line up.
    static func width(_ size: CGFloat) -> CGFloat {
        CGFloat(Moment.maxStackedApps) * (size + 2 * Metric.iconRing) + CGFloat(Moment.maxStackedApps - 1) * Metric.iconOverlap
    }

    var body: some View {
        HStack(spacing: Metric.iconOverlap) {
            ForEach(items) { item in
                ItemIcon(item: item, size: size)
                    .padding(Metric.iconRing)
                    .background(ring, in: .rect(cornerRadius: Metric.iconRadius(size) + Metric.iconRing, style: .continuous))
            }
        }
    }
}

/// A 7 pt status dot. Decorative: the row it sits in says the state in words.
struct StatusDot: View {
    let color: RGB

    var body: some View {
        Circle().fill(color.color).frame(width: Metric.dot, height: Metric.dot).accessibilityHidden(true)
    }
}

/// A pill. The control colour is for the one primary action on a surface, crimson for the one
/// that deletes for good; everything else is quiet: a faint fill, no edge.
struct PillButtonStyle: ButtonStyle {
    enum Kind {
        case primary, quiet, danger
    }

    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var kind = Kind.quiet
    /// 24 pt instead of 28, in 12 pt type: for a pill beside prose or inside a card.
    var compact = false

    func makeBody(configuration: Configuration) -> some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let (ink, fill): (Color, Color) = switch kind {
        case .primary: (palette.onControl.color, palette.control.color)
        case .quiet: (palette.ink.color, palette.quietFill)
        case .danger: (.white, palette.danger.color)
        }
        configuration.label
            .font(compact ? .compactControl : .controlStrong)
            .foregroundStyle(ink)
            .padding(.horizontal, compact ? 10 : 14)
            .frame(height: compact ? Metric.compactControlHeight : Metric.controlHeight)
            .background(fill, in: .rect(cornerRadius: Metric.pillRadius))
            .opacity(isEnabled ? (configuration.isPressed ? 0.8 : 1) : 0.45)
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.97 : 1)
            .animation(Motion.press, value: configuration.isPressed)
    }
}

/// Draw the same switch in the window and in offscreen QA. The primary capture
/// switch uses the system selection colours, secondary preferences stay neutral.
struct SwitchToggleStyle: ToggleStyle {
    var accented = false

    func makeBody(configuration: Configuration) -> some View {
        SwitchToggleBody(configuration: configuration, accented: accented)
    }

    private struct SwitchToggleBody: View {
        @Environment(\.colorScheme) private var scheme
        @Environment(\.colorSchemeContrast) private var contrast
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        @Environment(\.isSnapshot) private var isSnapshot
        @FocusState private var focused: Bool
        let configuration: Configuration
        let accented: Bool

        var body: some View {
            let palette = AppPalette.of(scheme, contrast: contrast)
            let track = accented ? Color(nsColor: .selectedContentBackgroundColor) : palette.control.color
            let knob = accented ? Color(nsColor: .alternateSelectedControlTextColor) : palette.onControl.color
            Button {
                configuration.isOn.toggle()
            } label: {
                Capsule()
                    .fill(configuration.isOn ? track : palette.trackOff.color)
                    .frame(width: 30, height: 18)
                    .overlay {
                        Circle()
                            .fill(configuration.isOn ? knob : Color.white)
                            .frame(width: 14, height: 14)
                            .shadow(color: .black.opacity(0.18), radius: 1, y: 0.5)
                            .offset(x: configuration.isOn ? 6 : -6)
                    }
                    .overlay {
                        if focused && !isSnapshot {
                            Capsule()
                                .stroke(palette.ink2.color, lineWidth: 1.5)
                                .padding(-2)
                                .allowsHitTesting(false)
                        }
                    }
                    .animation(reduceMotion ? nil : Motion.quick, value: configuration.isOn)
            }
            .buttonStyle(.plain)
            .focused($focused)
            .accessibilityRepresentation { Toggle(isOn: configuration.$isOn) { configuration.label } }
        }
    }
}

/// An icon-only button: a 28 pt square, clear at rest, a faint fill on hover and a firmer one on
/// press. No edge, no scale.
struct IconButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        IconButtonBody(configuration: configuration)
    }

    private struct IconButtonBody: View {
        @Environment(\.colorScheme) private var scheme
        @Environment(\.colorSchemeContrast) private var contrast
        @Environment(\.isEnabled) private var isEnabled
        @State private var hovered = false
        let configuration: Configuration

        var body: some View {
            let palette = AppPalette.of(scheme, contrast: contrast)
            let fill = configuration.isPressed ? palette.quietFill : hovered ? palette.hoverFill : .clear
            configuration.label
                .font(.control)
                .foregroundStyle(hovered ? palette.ink.color : palette.icon.color)
                .frame(width: Metric.iconButton, height: Metric.iconButton)
                .background(fill, in: .rect(cornerRadius: Metric.rowRadius, style: .continuous))
                .contentShape(.rect)
                .opacity(isEnabled ? 1 : 0.45)
                .onHover { hovered = $0 }
        }
    }
}

/// A symbol that acts. VoiceOver reads its title; the pointer gets the title and its shortcut.
struct IconButton: View {
    let title: String
    let symbol: String
    var shortcut: String?
    let action: () -> Void

    init(title: String, symbol: String, shortcut: String? = nil, action: @escaping () -> Void) {
        self.title = title
        self.symbol = symbol
        self.shortcut = shortcut
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Label(title, systemImage: symbol).labelStyle(.iconOnly)
        }
        .buttonStyle(IconButtonStyle())
        .help(shortcut.map { "\(title) (\($0))" } ?? title)
    }
}

/// Circular macOS 26 Liquid Glass icon button (used for full-page detail close `(×)` and find controls).
struct LiquidGlassCircleButton: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovered = false

    let title: String
    let symbol: String
    var shortcut: String? = nil
    var size: CGFloat = 30
    let action: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        Button(action: action) {
            Image(systemName: symbol)
                .font(.control.weight(.semibold))
                .foregroundStyle(hovered ? palette.ink.color : palette.ink2.color)
                .frame(width: size, height: size)
                .background(hovered ? palette.hoverFill : .clear, in: .circle)
                .glassSurface(in: .circle, interactive: true, style: .standard)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .help(shortcut.map { "\(title) (\($0))" } ?? title)
        .accessibilityLabel(title)
    }
}

/// Right-aligned icon-only toolbar control with subtle hover indication and optional status badge dot.
struct ToolbarIconButton: View {
    enum BadgeTone {
        case live
        case attention
    }

    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isEnabled) private var isEnabled
    @State private var hovered = false

    let title: String
    let symbol: String
    var badge: BadgeTone? = nil
    var isActive: Bool = false
    let action: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let fill: Color = isActive
            ? palette.selection.color
            : hovered ? palette.hoverFill : .clear
        Button(action: action) {
            Image(systemName: symbol)
                .font(.control)
                .foregroundStyle((hovered || isActive) ? palette.ink.color : palette.icon.color)
                .overlay(alignment: .topTrailing) {
                    if let badge {
                        let dotColor = badge == .attention ? palette.attention.color : palette.live.color
                        Circle()
                            .fill(dotColor)
                            .frame(width: 6, height: 6)
                            .offset(x: 3, y: -2)
                            .accessibilityHidden(true)
                    }
                }
                .frame(width: Metric.iconButton, height: Metric.iconButton)
                .background(fill, in: .circle)
                .contentShape(.circle)
                .opacity(isEnabled ? 1 : 0.42)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .help(title)
        .accessibilityLabel(title)
    }
}

/// Compact quiet action pill for inline context actions (Copy link, Copy context).
struct QuietInlineActionButton<Icon: View>: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovered = false

    let title: String
    let tooltip: String
    let action: () -> Void
    @ViewBuilder let icon: () -> Icon

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        Button(action: action) {
            HStack(spacing: 5) {
                icon()
                Text(title)
                    .font(.compactControl)
                    .lineLimit(1)
            }
            .foregroundStyle(hovered ? palette.ink.color : palette.ink2.color)
            .padding(.horizontal, 9)
            .frame(height: Metric.compactControlHeight)
            .background(hovered ? palette.hoverFill : palette.quietFill, in: .capsule)
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .help(tooltip)
        .accessibilityLabel(title)
    }
}

/// A group's header, Linear style: small, quiet, and a heading to VoiceOver.
struct SectionLabel: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let text: String
    var inset: CGFloat = Metric.groupInset

    var body: some View {
        Text(text)
            .font(.sectionLabel)
            .foregroundStyle(AppPalette.of(scheme, contrast: contrast).ink3.color)
            .padding(.leading, inset)
            .accessibilityAddTraits(.isHeader)
    }
}

/// Progress through a few steps, as bars: lime for done, ink for the current one. `current` is 0-based.
struct StepBars: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let count: Int
    let current: Int

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        HStack(spacing: 4) {
            ForEach(0..<count, id: \.self) { i in
                Capsule()
                    .fill(i < current ? palette.live.color : i == current ? palette.ink.color : palette.trackOff.color)
                    .frame(width: 18, height: 3)
            }
        }
        .accessibilityElement()
        .accessibilityLabel("Step \(current + 1) of \(count)")
    }
}

/// Text a person can select and copy. A plate draws it plain: ImageRenderer cannot draw the
/// selectable kind.
struct SelectableText: ViewModifier {
    @Environment(\.isSnapshot) private var isSnapshot

    func body(content: Content) -> some View {
        if isSnapshot { content } else { content.textSelection(.enabled) }
    }
}
