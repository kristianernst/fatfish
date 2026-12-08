import AppKit
import FatfishCore
import SwiftUI

/// What a capture did, in a glass capsule floating over whatever was on screen. It says it in
/// words, never a result code. It follows a drag, springs home when let go, and leaves when
/// flicked or clicked. While the pointer rests on it, or VoiceOver is on, it stays.
struct AppshotHUDView: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isSnapshot) private var isSnapshot
    let preview: AppshotPreview
    let perform: (AppshotAction) -> Void
    let dismiss: () -> Void
    /// True while the capsule should outstay its linger: hovered, or read by VoiceOver.
    var hold: (Bool) -> Void = { _ in }
    @State private var arrived = false
    @State private var drag = CGSize.zero
    @State private var gone = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let shown = (arrived || isSnapshot) && !gone
        GlassEffectContainer {
            HStack(spacing: 8) {
                mark(palette)
                    .font(.controlStrong)
                    .frame(width: 16, height: 16)
                    .accessibilityHidden(true)
                Text(preview.outcome.sentence)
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
        .onHover { hovering in hold(hovering || NSWorkspace.shared.isVoiceOverEnabled) }
        .onAppear {
            withAnimation(reduceMotion ? Motion.reduced : Motion.settle) { arrived = true }
            guard !isSnapshot else { return }
            // The panel never takes focus, so VoiceOver would otherwise hear nothing.
            AccessibilityNotification.Announcement(preview.outcome.sentence).post()
            if NSWorkspace.shared.isVoiceOverEnabled { hold(true) }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(preview.outcome.sentence), \(preview.app.name)")
        .accessibilityAction(.escape) { leave() }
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

/// A word in the capsule that answers the press the moment it lands: a faint inner capsule, no
/// edge of its own inside the glass.
private struct HUDButtonStyle: ButtonStyle {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        let ink = AppPalette.of(scheme, contrast: contrast).ink.color
        configuration.label
            .font(.hudAction)
            .foregroundStyle(ink)
            .padding(.horizontal, 11)
            .frame(height: Metric.hudButtonHeight)
            .background(ink.opacity(configuration.isPressed ? 0.16 : 0.07), in: .capsule)
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.97 : 1)
            .animation(Motion.press, value: configuration.isPressed)
    }
}

/// Keeps a capsule up past the model's linger while it is hovered or VoiceOver is on, so whoever
/// needs longer than a few seconds still gets to act (WCAG 2.2.1). The model owns the linger; this
/// only holds on to the last capsule it showed.
@MainActor @Observable
final class HUDHold {
    private(set) var preview: AppshotPreview?
    @ObservationIgnored private var release: Task<Void, Never>?

    func hold(_ preview: AppshotPreview) {
        release?.cancel()
        self.preview = preview
    }

    /// Lets a held capsule go after a fresh linger, so it doesn't vanish from under the pointer.
    func letGo(_ id: String) {
        guard preview?.id == id else { return }
        release?.cancel()
        release = Task {
            try? await Task.sleep(for: Motion.hudLinger)
            if !Task.isCancelled, preview?.id == id { preview = nil }
        }
    }

    /// Dismissed, acted on, or replaced by a newer capture: it goes now.
    func drop(unless id: String? = nil) {
        guard preview != nil, preview?.id != id else { return }
        release?.cancel()
        preview = nil
    }
}

/// What the floating panel hosts: the capsule for the capture the model is showing, or the one
/// held past its linger.
struct AppshotHUDHost: View {
    @Environment(AppModel.self) private var model
    @Environment(HUDHold.self) private var held

    var body: some View {
        ZStack {
            if let preview = model.hud ?? held.preview {
                let id = preview.id
                AppshotHUDView(
                    preview: preview,
                    perform: { action in
                        held.drop()
                        Task { await model.perform(action) }
                    },
                    dismiss: {
                        held.drop()
                        model.dismissHUD(id: id)
                    },
                    hold: { holding in holding ? held.hold(preview) : held.letGo(id) }
                )
                .id(id)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onChange(of: model.hud?.id) { _, id in if let id { held.drop(unless: id) } }
    }
}
