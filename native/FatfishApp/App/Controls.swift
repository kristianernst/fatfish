import FatfishCore
import SwiftUI

/// A squircle icon: an app's own icon (or its initial until loaded) or an SF Symbol glyph.
struct ItemIcon: View {
    enum Mark {
        case app(String)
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
        case .appshot: .app(item.app.name)
        case .note: .symbol("note.text", scale: .medium)
        case .code: .symbol("chevron.left.forwardslash.chevron.right", scale: .small)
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
            } else {
                glyph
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
        if case .app(let name) = mark { name } else { nil }
    }

    @ViewBuilder private var glyph: some View {
        switch mark {
        case .app(let name): Text(name.prefix(1))
        case .symbol(let symbol, let scale): Image(systemName: symbol).imageScale(scale)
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

/// A switch drawn here, so it reads the same in a plate as in the window. Monochrome: on is the
/// control colour with its own knob, off is a grey track with a white knob. Both clear 3:1.
struct SwitchToggleStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        SwitchToggleBody(configuration: configuration)
    }

    private struct SwitchToggleBody: View {
        @Environment(\.colorScheme) private var scheme
        @Environment(\.colorSchemeContrast) private var contrast
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        @Environment(\.isSnapshot) private var isSnapshot
        @FocusState private var focused: Bool
        let configuration: Configuration

        var body: some View {
            let palette = AppPalette.of(scheme, contrast: contrast)
            Button {
                configuration.isOn.toggle()
            } label: {
                Capsule()
                    .fill(configuration.isOn ? palette.control.color : palette.trackOff.color)
                    .frame(width: 30, height: 18)
                    .overlay {
                        Circle()
                            .fill(configuration.isOn ? palette.onControl.color : Color.white)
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

/// An icon button that shows itself on hover or keyboard focus, or when its row says so. It is
/// always laid out, so revealing it never moves a neighbour; only its opacity changes.
struct IconAction: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @FocusState private var focused: Bool
    @State private var hovered = false
    let symbol: String
    let title: String
    var shortcut: String?
    /// The row is hovered or selected.
    var revealed: Bool
    let action: () -> Void

    init(symbol: String, title: String, shortcut: String? = nil, revealed: Bool = false, action: @escaping () -> Void) {
        self.symbol = symbol
        self.title = title
        self.shortcut = shortcut
        self.revealed = revealed
        self.action = action
    }

    var body: some View {
        let shown = revealed || hovered || focused
        Button(action: action) {
            Label(title, systemImage: symbol).labelStyle(.iconOnly)
        }
        .buttonStyle(IconButtonStyle())
        .focused($focused)
        .opacity(shown ? 1 : 0)
        .animation(reduceMotion ? nil : Motion.quick, value: shown)
        .frame(width: Metric.iconButton, height: Metric.iconButton)
        .contentShape(.rect)
        .onHover { hovered = $0 }
        .accessibilityLabel(title)
        .help(shortcut.map { "\(title) (\($0))" } ?? title)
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

/// The 2 pt bar at a selected row's or tab's leading edge, in ink2: the selection's 3:1 edge,
/// since the selection fill alone is too faint.
struct SelectionBar: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let visible: Bool

    var body: some View {
        Capsule()
            .fill(AppPalette.of(scheme, contrast: contrast).ink2.color)
            .frame(width: 2, height: 14)
            .padding(.leading, 3)
            .opacity(visible ? 1 : 0)
            .accessibilityHidden(true)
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
