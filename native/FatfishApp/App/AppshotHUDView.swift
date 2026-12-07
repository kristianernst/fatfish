import FatfishCore
import SwiftUI

/// What a capture did, in a glass capsule floating over whatever was on screen. It says it in
/// words, never a result code. It follows a drag, springs home when let go, and leaves when
/// flicked or clicked.
struct AppshotHUDView: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isSnapshot) private var isSnapshot
    let preview: AppshotPreview
    let perform: (AppshotAction) -> Void
    let dismiss: () -> Void
    @State private var arrived = false
    @State private var drag = CGSize.zero
    @State private var gone = false

    var body: some View {
        let palette = AppPalette.of(scheme)
        let shown = (arrived || isSnapshot) && !gone
        GlassEffectContainer {
            HStack(spacing: 8) {
                mark(palette)
                    .font(.system(size: 13, weight: .medium))
                    .frame(width: 16, height: 16)
                    .accessibilityHidden(true)
                Text(preview.isMasked ? "Saved, masked" : preview.outcome.sentence)
                    .font(.controlStrong)
                    .foregroundStyle(palette.ink.color)
                if preview.outcome.isStored {
                    Text(preview.app.name).font(.control).foregroundStyle(palette.quietOnGlass)
                }
                if !preview.actions.isEmpty {
                    HStack(spacing: 4) {
                        ForEach(preview.actions, id: \.self) { action in
                            Button(action.rawValue) { perform(action) }.buttonStyle(HUDButtonStyle())
                        }
                    }
                    .padding(.leading, 4)
                }
            }
            // A button sits as far from the capsule's edge as from its top and bottom.
            .padding(.leading, 12)
            .padding(.trailing, preview.actions.isEmpty ? 15 : (Metric.hudHeight - Metric.hudButtonHeight) / 2)
            .frame(height: Metric.hudHeight)
            .contentShape(.capsule)
            .glassSurface(in: .capsule, interactive: true)
        }
        .scaleEffect(shown || reduceMotion ? 1 : 0.94)
        .opacity(shown ? 1 : 0)
        .offset(drag)
        .gesture(flick)
        .onTapGesture(perform: leave)
        .onAppear { withAnimation(reduceMotion ? Motion.reduced : Motion.settle) { arrived = true } }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(preview.outcome.sentence), \(preview.app.name)")
    }

    @ViewBuilder private func mark(_ palette: AppPalette) -> some View {
        switch preview.outcome {
        // Lime: the capture is done.
        case .saved: StatusDot(color: palette.live)
        case .looksLikeSecret: Image(systemName: "key.slash").foregroundStyle(palette.ink.color)
        case .excludedApp: Image(systemName: "nosign").foregroundStyle(palette.ink.color)
        case .emptyWindow: Image(systemName: "rectangle.dashed").foregroundStyle(palette.ink.color)
        case .permissionNeeded: Image(systemName: "lock").foregroundStyle(palette.ink.color)
        case .captureOff, .capturePaused: Image(systemName: "pause.circle").foregroundStyle(palette.ink.color)
        case .notInstalled, .failed: Image(systemName: "exclamationmark.circle").foregroundStyle(palette.ink.color)
        }
    }

    /// The capsule tracks the pointer 1:1. Where the gesture was heading decides it: far enough
    /// and the capsule leaves that way, otherwise it springs home.
    private var flick: some Gesture {
        DragGesture(minimumDistance: 4)
            .onChanged { drag = $0.translation }
            .onEnded { value in
                let landing = value.predictedEndTranslation
                guard abs(landing.width) > 220 || abs(landing.height) > 90 else {
                    withAnimation(reduceMotion ? Motion.reduced : Motion.settle) { drag = .zero }
                    return
                }
                leave(toward: landing)
            }
    }

    private func leave() { leave(toward: .zero) }

    private func leave(toward landing: CGSize) {
        withAnimation(reduceMotion ? Motion.reduced : Motion.leave) {
            if !reduceMotion { drag = landing }
            gone = true
        } completion: {
            dismiss()
        }
    }
}

/// A word in the capsule that answers the press the moment it lands: a crisp inner capsule, its
/// own hairline keeping it clear of whatever the glass is over.
private struct HUDButtonStyle: ButtonStyle {
    @Environment(\.colorScheme) private var scheme

    func makeBody(configuration: Configuration) -> some View {
        let ink = AppPalette.of(scheme).ink.color
        configuration.label
            .font(.hudAction)
            .foregroundStyle(ink)
            .padding(.horizontal, 11)
            .frame(height: Metric.hudButtonHeight)
            .background(ink.opacity(configuration.isPressed ? 0.16 : 0.07), in: .capsule)
            .overlay { Capsule().strokeBorder(ink.opacity(0.1), lineWidth: Metric.hairline) }
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(Motion.press, value: configuration.isPressed)
    }
}

/// What the floating panel hosts: the capsule for the capture the model is showing, if any.
struct AppshotHUDHost: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        ZStack {
            if let preview = model.hud {
                let id = preview.id
                AppshotHUDView(
                    preview: preview,
                    perform: { action in Task { await model.perform(action) } },
                    dismiss: { model.dismissHUD(id: id) }
                )
                .id(id)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
