import FatfishCore
import SwiftUI

/// An item's icon: the app's own for a window, a glyph for a note or code. An app that isn't
/// installed on this Mac gets its initial on a grey tile.
struct ItemIcon: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let item: MomentItem
    var size = Metric.icon

    var body: some View {
        let palette = AppPalette.of(scheme)
        Group {
            if item.kind == .appshot, let icon = model.icon(for: item.app.name) {
                Image(nsImage: icon).resizable().interpolation(.high)
            } else {
                glyph
                    .foregroundStyle(palette.icon.color)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.panel.color, in: .rect(cornerRadius: Metric.iconRadius))
                    .overlay { RoundedRectangle(cornerRadius: Metric.iconRadius).strokeBorder(palette.border.color, lineWidth: 1) }
            }
        }
        .frame(width: size, height: size)
        .accessibilityLabel(item.app.name)
    }

    @ViewBuilder private var glyph: some View {
        switch item.kind {
        case .appshot: Text(item.app.name.prefix(1)).font(.tile)
        case .note: Image(systemName: "note.text").font(.tile)
        case .code: Image(systemName: "chevron.left.forwardslash.chevron.right").font(.tile)
        }
    }
}

/// Up to three icons, each tucked under the one before and ringed in the row's own colour so the
/// stack reads as separate tiles.
struct IconStack: View {
    let items: [MomentItem]
    let ring: Color
    var size = Metric.icon

    var body: some View {
        HStack(spacing: Metric.iconOverlap) {
            ForEach(items) { item in
                ItemIcon(item: item, size: size)
                    .padding(1.5)
                    .background(ring, in: .rect(cornerRadius: Metric.iconRadius + 1.5))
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

/// A pill. Steel is for the one primary action on a surface; everything else is quiet.
struct PillButtonStyle: ButtonStyle {
    enum Kind {
        case primary, quiet
    }

    @Environment(\.colorScheme) private var scheme
    @Environment(\.isEnabled) private var isEnabled
    var kind = Kind.quiet

    func makeBody(configuration: Configuration) -> some View {
        let palette = AppPalette.of(scheme)
        configuration.label
            .font(.controlStrong)
            .foregroundStyle(kind == .primary ? palette.onControl.color : palette.ink.color)
            .padding(.horizontal, 14)
            .frame(height: Metric.controlHeight)
            .background(kind == .primary ? palette.control.color : palette.panel.color, in: .rect(cornerRadius: Metric.pillRadius))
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
                .fill(configuration.isOn ? AppPalette.live.color : palette.border.color)
                .frame(width: 34, height: 20)
                .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                    Circle().fill(Color.white).padding(2).shadow(color: .black.opacity(0.2), radius: 1, y: 0.5)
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
