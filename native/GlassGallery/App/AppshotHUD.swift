import FatfishCore
import SwiftUI

/// What an appshot did, floating over whatever was on screen. It follows a drag, springs back when
/// let go, and leaves when flicked.
struct AppshotHUD: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let preview: AppshotPreview
    let undo: () -> Void
    let mask: () -> Void
    let dismiss: () -> Void
    @State private var drag = CGSize.zero
    @State private var gone = false

    var body: some View {
        let palette = AppPalette.of(scheme)
        HStack(spacing: 10) {
            mark(palette)
                .frame(width: 18, height: 18)
                .accessibilityHidden(true)
            Text(preview.isMasked ? "Saved, masked" : preview.outcome.title)
                .font(.ui.weight(.medium))
                .foregroundStyle(palette.ink.color)
            Text(preview.app.name)
                .font(.ui)
                .foregroundStyle(palette.quietOnGlass)
            ForEach(preview.outcome.actions, id: \.self) { action in
                if action != .mask || !preview.isMasked {
                    Button(action.rawValue) { action == .undo ? undo() : mask() }
                        .buttonStyle(HUDButton(palette: palette))
                }
            }
        }
        .padding(.leading, 16)
        .padding(.trailing, preview.outcome.actions.isEmpty ? 18 : 8)
        .frame(height: 44)
        .contentShape(.capsule)
        .glassCapsule()
        .offset(drag)
        .opacity(gone ? 0 : 1)
        .gesture(flick)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(preview.outcome.title), \(preview.app.name)")
    }

    @ViewBuilder private func mark(_ palette: AppPalette) -> some View {
        switch preview.outcome {
        // Lime: the appshot is done.
        case .saved: Image(systemName: "checkmark.circle.fill").foregroundStyle(palette.live.color)
        case .looksLikeSecret: Image(systemName: "key.slash").foregroundStyle(palette.ink.color)
        case .excludedApp: Image(systemName: "nosign").foregroundStyle(palette.ink.color)
        case .noText, .permissionNeeded, .failed: Image(systemName: "exclamationmark.circle").foregroundStyle(palette.ink.color)
        }
    }

    /// The capsule tracks the pointer 1:1. Where the gesture was heading decides it: far enough and the
    /// capsule leaves that way, otherwise it springs home with the small bounce a flick earns.
    private var flick: some Gesture {
        DragGesture(minimumDistance: 4)
            .onChanged { drag = $0.translation }
            .onEnded { value in
                let landing = value.predictedEndTranslation
                guard abs(landing.width) > 220 || abs(landing.height) > 140 else {
                    withAnimation(reduceMotion ? .easeOut(duration: 0.2) : .spring(response: 0.3, dampingFraction: 0.8)) { drag = .zero }
                    return
                }
                withAnimation(reduceMotion ? .easeOut(duration: 0.2) : .spring(response: 0.4, dampingFraction: 1)) {
                    if !reduceMotion { drag = landing }
                    gone = true
                } completion: {
                    dismiss()
                }
            }
    }
}

/// A word in the capsule that answers the press the moment it lands.
private struct HUDButton: ButtonStyle {
    let palette: AppPalette

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.ui.weight(.medium))
            .foregroundStyle(palette.ink.color)
            .padding(.horizontal, 10)
            .frame(height: 28)
            .background(palette.ink.color.opacity(configuration.isPressed ? 0.18 : 0.08), in: .capsule)
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(.easeOut(duration: 0.1), value: configuration.isPressed)
    }
}
