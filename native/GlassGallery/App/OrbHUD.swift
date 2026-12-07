import FatfishCore
import SwiftUI

/// How far the orb has opened: on its own, with the note capsule, or with the notes sheet as well.
enum OrbSurface: String, CaseIterable, Identifiable {
    case orb = "Orb"
    case capsule = "Widget"
    case sheet = "Sheet"

    var id: Self { self }
}

/// The orb and what it grows into, in one GlassEffectContainer: the note capsule to its left, the
/// notes sheet below. Clicking the orb opens and closes the capsule.
struct OrbHUD: View {
    let direction: OrbDirection
    @Binding var phase: OrbPhase
    @Binding var surface: OrbSurface
    @Binding var brief: TaskBriefDraft
    var time: Double?
    @Namespace private var glass

    var body: some View {
        GlassEffectContainer(spacing: 10) {
            VStack(alignment: .trailing, spacing: 8) {
                HStack(spacing: 8) {
                    if surface != .orb {
                        NoteCapsule(phase: $phase, surface: $surface)
                            .glassEffectID("capsule", in: glass)
                    }
                    DreamyOrb(direction: direction, phase: phase, time: time)
                        .glassEffectID("orb", in: glass)
                        .onTapGesture {
                            withAnimation(.spring(response: 0.38, dampingFraction: 0.85)) { surface = surface == .orb ? .capsule : .orb }
                        }
                }
                if surface == .sheet {
                    NotesSheet(brief: $brief, phase: $phase)
                        .glassEffectID("sheet", in: glass)
                }
            }
        }
    }
}

/// A one-line note, then the orb's controls as hairline icons.
private struct NoteCapsule: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.drawnByImageRenderer) private var drawnByImageRenderer
    @Binding var phase: OrbPhase
    @Binding var surface: OrbSurface
    @State private var note = ""

    var body: some View {
        let palette = AppPalette.of(scheme)
        HStack(spacing: 6) {
            Group {
                // ImageRenderer cannot draw an AppKit text field, so a still shows its placeholder.
                if drawnByImageRenderer {
                    Text("Add a note…").foregroundStyle(palette.ink.color.opacity(0.45))
                } else {
                    TextField("Add a note…", text: $note).textFieldStyle(.plain)
                }
            }
            .font(.orbBody)
            .tracking(-0.12)
            .frame(width: 150, alignment: .leading)
            palette.ink.color.opacity(0.16).frame(width: 0.5, height: 14)
            OrbIcon(symbol: "mic", name: "Dictate a note") {}
            OrbIcon(symbol: phase == .paused ? "play" : "pause", name: phase == .paused ? "Resume" : "Pause") {
                withAnimation { phase = phase == .paused ? .capturing : .paused }
            }
            OrbIcon(symbol: "sidebar.right", name: "Notes", on: surface == .sheet) {
                withAnimation(.spring(response: 0.38, dampingFraction: 0.85)) { surface = surface == .sheet ? .capsule : .sheet }
            }
            OrbIcon(symbol: "arrow.up.right", name: "Open in fatfish") {}
        }
        .padding(.leading, 14)
        .padding(.trailing, 5)
        .frame(height: 34)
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
                .font(.orbIcon)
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

/// The living brief, compact: confirmed sentences in full ink, guesses quieter and dotted (click one
/// to confirm it), today's moments, then pause and open.
private struct NotesSheet: View {
    @Environment(\.colorScheme) private var scheme
    @Binding var brief: TaskBriefDraft
    @Binding var phase: OrbPhase

    var body: some View {
        let palette = AppPalette.of(scheme)
        let quiet = palette.ink.color.opacity(0.58)
        let hairline = palette.ink.color.opacity(scheme == .dark ? 0.1 : 0.12)
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline) {
                Text(brief.title).font(.orbTitle)
                Spacer()
                HStack(spacing: 5) {
                    Circle()
                        .fill(phase.glows ? OrbPalette.dreamyBlue.core.color : quiet)
                        .frame(width: 5, height: 5)
                    Text(phase.label)
                }
                .font(.orbMeta)
                .foregroundStyle(quiet)
            }
            Text("/onboard")
                .font(.orbMeta)
                .foregroundStyle(quiet)
                .padding(.top, 2)
            hairline.frame(height: 0.5).padding(.vertical, 11)
            Text(prose(palette, quiet: quiet))
                .font(.orbBody)
                .tracking(-0.12)
                .lineSpacing(3)
                .tint(quiet)
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.openURL, OpenURLAction { url in
                    brief.confirm(url.lastPathComponent)
                    return .handled
                })
            hairline.frame(height: 0.5).padding(.vertical, 11)
            Text("Today").font(.orbMeta.weight(.medium)).foregroundStyle(quiet).padding(.bottom, 3)
            ForEach(SyntheticGalleryData.moments.prefix(4)) { moment in
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Text(Clock.time(moment.startedAt)).font(.orbMeta.monospacedDigit()).foregroundStyle(quiet)
                    Text(moment.title).font(.orbBody).tracking(-0.12).lineLimit(1)
                }
                .padding(.vertical, 3)
            }
            hairline.frame(height: 0.5).padding(.vertical, 11)
            HStack {
                Button {
                    withAnimation { phase = phase == .paused ? .capturing : .paused }
                } label: {
                    Label(phase == .paused ? "Resume" : "Pause", systemImage: phase == .paused ? "play" : "pause")
                }
                Spacer()
                Button("Open in fatfish ↗") {}
            }
            .font(.orbAction)
            .buttonStyle(.plain)
            .foregroundStyle(quiet)
        }
        .foregroundStyle(palette.ink.color)
        .padding(14)
        .frame(width: 288, alignment: .leading)
        .orbGlass(in: .rect(cornerRadius: 20))
    }

    private func prose(_ palette: AppPalette, quiet: Color) -> AttributedString {
        brief.sentences.reduce(into: AttributedString()) { prose, sentence in
            var run = AttributedString(sentence.text + " ")
            if sentence.provenance == .unconfirmed {
                run.foregroundColor = quiet
                run.underlineStyle = Text.LineStyle(pattern: .dot, color: quiet.opacity(0.6))
                run.link = URL(string: "fatfish-brief:///\(sentence.id)")
            }
            prose += run
        }
    }
}

extension View {
    /// Liquid Glass over a floor of the elevated grey, with a 0.5 pt hairline. Glass turns light over a
    /// white page and a tint does not hold it, so without the floor the ink would sit on its own colour.
    /// The dark floor is denser: black type on a white page would otherwise show through it.
    func orbGlass(in shape: some Shape, interactive: Bool = false) -> some View {
        modifier(OrbGlass(shape: shape, interactive: interactive))
    }
}

private struct OrbGlass<S: Shape>: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    let shape: S
    let interactive: Bool

    func body(content: Content) -> some View {
        let palette = AppPalette.of(scheme)
        content
            .background(palette.elevated.color.opacity(scheme == .dark ? 0.9 : 0.84), in: shape)
            .glassEffect(.regular.interactive(interactive), in: shape)
            .overlay { shape.stroke(palette.ink.color.opacity(scheme == .dark ? 0.1 : 0.12), lineWidth: 0.5).allowsHitTesting(false) }
    }
}
