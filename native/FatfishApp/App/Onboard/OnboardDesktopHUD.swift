import FatfishCore
import SwiftUI

/// The orb on the desktop while `/onboard` captures, and what it opens into, in one
/// GlassEffectContainer: the note capsule to its left, the notes sheet below. Clicking the orb
/// opens and closes the capsule. It shows no gauge, no clock and no count.
struct OrbHUD: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Brings fatfish's window forward on `/onboard`.
    let openApp: () -> Void
    @Namespace private var glass

    var body: some View {
        let onboard = model.onboard
        GlassEffectContainer(spacing: 10) {
            VStack(alignment: .trailing, spacing: Metric.orbGap) {
                HStack(spacing: Metric.orbGap) {
                    if onboard.surface != .orb {
                        NoteCapsule(openApp: openApp).glassEffectID("capsule", in: glass)
                    }
                    DreamyOrb(phase: onboard.flow.phase)
                        .glassEffectID("orb", in: glass)
                        .onTapGesture { set(onboard.surface == .orb ? .capsule : .orb) }
                        .accessibilityAddTraits(.isButton)
                        .accessibilityHint(onboard.surface == .orb ? "Opens the note field" : "Closes the note field")
                }
                if onboard.surface == .sheet {
                    NotesSheet(openApp: openApp).glassEffectID("sheet", in: glass)
                }
            }
        }
    }

    private func set(_ surface: OrbSurface) {
        withAnimation(reduceMotion ? Motion.reduced : Motion.unfold) { model.onboard.surface = surface }
    }

    /// The clear box a surface needs: what the orb's panel is sized to.
    static func size(of surface: OrbSurface) -> CGSize {
        switch surface {
        case .orb: CGSize(width: Metric.orb + 16, height: Metric.orb + 16)
        case .capsule: CGSize(width: Metric.orbCapsule.width + Metric.orbGap + Metric.orb + 16, height: Metric.orb + 16)
        case .sheet: CGSize(width: Metric.orbCapsule.width + Metric.orbGap + Metric.orb + 16, height: 460)
        }
    }
}

/// A one-line note, then the orb's controls as hairline icons.
private struct NoteCapsule: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let openApp: () -> Void
    @State private var note = ""

    var body: some View {
        let palette = AppPalette.of(scheme)
        let onboard = model.onboard
        let paused = onboard.flow.capture == .paused
        HStack(spacing: 4) {
            Group {
                // ImageRenderer cannot draw an AppKit text field, so a plate shows its placeholder.
                if isSnapshot {
                    Text("Add a note…").foregroundStyle(palette.ink.color.opacity(0.45))
                } else {
                    TextField("Add a note…", text: $note)
                        .textFieldStyle(.plain)
                        .onSubmit {
                            onboard.submit(note)
                            note = ""
                        }
                }
            }
            .font(.orbBody)
            .frame(maxWidth: .infinity, alignment: .leading)
            palette.ink.color.opacity(0.16).frame(width: 0.5, height: 14).padding(.horizontal, 2)
            OrbIcon(symbol: onboard.isMicOn ? "mic.fill" : "mic", name: onboard.isMicOn ? "Stop listening" : "Talk instead", on: onboard.isMicOn) {
                Task { await onboard.toggleMic() }
            }
            OrbIcon(symbol: paused ? "play" : "pause", name: paused ? "Resume" : "Pause") { onboard.togglePause() }
            OrbIcon(symbol: "sidebar.right", name: "Notes", on: onboard.surface == .sheet) {
                withAnimation(reduceMotion ? Motion.reduced : Motion.unfold) { onboard.surface = onboard.surface == .sheet ? .capsule : .sheet }
            }
            OrbIcon(symbol: "arrow.up.right", name: "Open in fatfish", action: openApp)
        }
        .padding(.leading, 14)
        .padding(.trailing, 5)
        .frame(width: Metric.orbCapsule.width, height: Metric.orbCapsule.height)
        .orbGlass(in: .capsule, interactive: true)
    }
}

private struct OrbIcon: View {
    @Environment(\.colorScheme) private var scheme
    let symbol: String
    let name: String
    var on = false
    let action: () -> Void

    var body: some View {
        let ink = AppPalette.of(scheme).ink.color
        Button(action: action) {
            Image(systemName: symbol)
                .font(.orbControl)
                .frame(width: 24, height: 24)
                .background(on ? ink.opacity(0.1) : .clear, in: .circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .foregroundStyle(ink.opacity(on ? 0.92 : 0.6))
        .help(name)
        .accessibilityLabel(name)
    }
}

/// The living brief, compact: confirmed sentences in full ink, guesses quieter and dotted (click
/// one to confirm it), then pause and open. It says what state capture is in, and no number.
private struct NotesSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let openApp: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme)
        let onboard = model.onboard
        let phase = onboard.flow.phase
        let quiet = palette.ink.color.opacity(0.58)
        let hairline = palette.ink.color.opacity(scheme == .dark ? 0.1 : 0.12)
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline) {
                Text(onboard.brief.title).font(.orbTitle).lineLimit(1)
                Spacer(minLength: 8)
                HStack(spacing: 5) {
                    Circle().fill(phase.glows ? OrbPalette.dreamyBlue.core.color : quiet).frame(width: 5, height: 5)
                    Text(phase.label)
                }
                .font(.orbControl)
                .foregroundStyle(quiet)
            }
            Text("/onboard").font(.orbControl).foregroundStyle(quiet).padding(.top, 2)
            hairline.frame(height: 0.5).padding(.vertical, 11)
            Text(prose(onboard.brief, quiet: quiet))
                .font(.orbBody)
                .lineSpacing(3)
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.openURL, OpenURLAction { url in
                    onboard.confirm(url.lastPathComponent)
                    return .handled
                })
            hairline.frame(height: 0.5).padding(.vertical, 11)
            HStack {
                Button {
                    onboard.togglePause()
                } label: {
                    Label(phase == .paused ? "Resume" : "Pause", systemImage: phase == .paused ? "play" : "pause")
                }
                Spacer()
                Button("Open in fatfish ↗", action: openApp)
            }
            .font(.orbControl.weight(.medium))
            .buttonStyle(.plain)
            .foregroundStyle(quiet)
        }
        .foregroundStyle(palette.ink.color)
        .padding(14)
        .frame(width: Metric.orbSheetWidth, alignment: .leading)
        .orbGlass(in: .rect(cornerRadius: 20))
    }

    /// The brief as one paragraph. A redacted sentence is not in it.
    private func prose(_ brief: TaskBrief, quiet: Color) -> AttributedString {
        let sentences = brief.sentences.filter { $0.state != .redacted }
        guard !sentences.isEmpty else {
            var empty = AttributedString("Nothing yet. Say or type what you are working on.")
            empty.foregroundColor = quiet
            return empty
        }
        return sentences.reduce(into: AttributedString()) { prose, sentence in
            var run = AttributedString(sentence.text + " ")
            if sentence.state == .inferred {
                run.foregroundColor = quiet
                run.underlineStyle = Text.LineStyle(pattern: .dot, color: quiet.opacity(0.6))
                run.link = URL(string: "fatfish-brief:///\(sentence.id)")
            }
            prose += run
        }
    }
}

extension View {
    /// Liquid Glass over a floor of the elevated grey, with a 0.5 pt hairline. Glass turns light
    /// over a white page and a tint does not hold it, so without the floor the ink would sit on
    /// its own colour. The dark floor is denser: black type on a white page would otherwise show
    /// through it. A solid surface when the person reduced transparency or raised contrast.
    func orbGlass(in shape: some InsettableShape, interactive: Bool = false) -> some View {
        modifier(OrbGlass(shape: shape, interactive: interactive))
    }
}

private struct OrbGlass<S: InsettableShape>: ViewModifier {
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
                .overlay { shape.strokeBorder(palette.border.color, lineWidth: 1).allowsHitTesting(false) }
        } else {
            content
                .background(palette.elevated.color.opacity(scheme == .dark ? 0.9 : 0.84), in: shape)
                .glassEffect(.regular.interactive(interactive), in: shape)
                .overlay { shape.strokeBorder(palette.ink.color.opacity(scheme == .dark ? 0.1 : 0.12), lineWidth: 0.5).allowsHitTesting(false) }
        }
    }
}

/// What the orb's panel hosts: the orb at its box's top right corner.
struct OrbHUDHost: View {
    let openApp: () -> Void

    var body: some View {
        OrbHUD(openApp: openApp)
            .padding(8)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
    }
}

/// What the edge glow's panel hosts. It reads `isCaptureActive` and nothing else from the model.
struct EdgeGlowHost: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        DreamyEdgeHue(isCaptureActive: model.onboard.flow.isCaptureActive)
    }
}
