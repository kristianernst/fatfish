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
        let palette = AppPalette.of(scheme)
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
                    .overlay { tile.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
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

struct StatusDot: View {
    let color: RGB

    var body: some View {
        Circle().fill(color.color).frame(width: Metric.dot, height: Metric.dot)
    }
}

/// A pill. Steel is for the one primary action on a surface, crimson for the one that deletes for
/// good; everything else is quiet.
struct PillButtonStyle: ButtonStyle {
    enum Kind {
        case primary, quiet, danger
    }

    @Environment(\.colorScheme) private var scheme
    @Environment(\.isEnabled) private var isEnabled
    var kind = Kind.quiet
    /// 24 pt instead of 28, in 12 pt type: for a pill beside prose or inside a card.
    var compact = false

    func makeBody(configuration: Configuration) -> some View {
        let palette = AppPalette.of(scheme)
        let (ink, fill): (Color, Color) = switch kind {
        case .primary: (palette.onControl.color, palette.control.color)
        case .quiet: (palette.ink.color, palette.panel.color)
        case .danger: (.white, palette.danger.color)
        }
        configuration.label
            .font(compact ? .compactControl : .controlStrong)
            .foregroundStyle(ink)
            .padding(.horizontal, compact ? 10 : 14)
            .frame(height: compact ? Metric.compactControlHeight : Metric.controlHeight)
            .background(fill, in: .rect(cornerRadius: Metric.pillRadius))
            .overlay {
                if kind == .quiet {
                    RoundedRectangle(cornerRadius: Metric.pillRadius).strokeBorder(palette.border.color.opacity(0.6), lineWidth: Metric.hairline)
                }
            }
            .opacity(isEnabled ? (configuration.isPressed ? 0.8 : 1) : 0.45)
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(Motion.press, value: configuration.isPressed)
    }
}

/// A switch drawn here, so it reads the same in a plate as in the window. Lime means on.
struct SwitchToggleStyle: ToggleStyle {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        let palette = AppPalette.of(scheme)
        Button {
            configuration.isOn.toggle()
        } label: {
            Capsule()
                .fill(configuration.isOn ? palette.live.color : palette.border.color)
                .frame(width: 30, height: 18)
                .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                    Circle().fill(Color.white).padding(2).shadow(color: .black.opacity(0.22), radius: 1, y: 0.5)
                }
                .animation(reduceMotion ? nil : Motion.quick, value: configuration.isOn)
        }
        .buttonStyle(.plain)
        .accessibilityRepresentation { Toggle(isOn: configuration.$isOn) { configuration.label } }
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
