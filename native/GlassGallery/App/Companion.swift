import FatfishCore
import SwiftUI

/// The `/onboard` companion: the brief as solid, calm prose, with its controls beside it in glass.
struct Companion: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(GalleryModel.self) private var model

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .trailing, spacing: 14) {
            HStack(alignment: .top, spacing: 12) {
                BriefCard(brief: model.brief, palette: palette) { model.brief.confirm($0) }
                ControlRail(palette: palette)
            }
            HStack(spacing: 10) {
                Button {
                    model.brief = SyntheticGalleryData.brief
                } label: {
                    Text("Not now").foregroundStyle(palette.ink.color)
                }
                .buttonStyle(.glass)
                .tint(palette.elevated.color.opacity(0.62))
                Button {
                } label: {
                    Text("Hand over what's confirmed").foregroundStyle(palette.onControl.color)
                }
                .buttonStyle(.glassProminent)
                .disabled(model.brief.confirmedProse.isEmpty)
            }
            .controlSize(.large)
        }
        .fixedSize()
    }
}

/// Confirmed sentences read in full ink. An unconfirmed one is quieter and dotted; clicking it confirms it.
private struct BriefCard: View {
    let brief: TaskBriefDraft
    let palette: AppPalette
    let confirm: (BriefSentence.ID) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("/onboard")
                .font(.mono)
                .foregroundStyle(palette.ink3.color)
            Text(brief.title)
                .font(.page)
                .foregroundStyle(palette.ink.color)
            Text(prose)
                .font(.pane)
                .lineSpacing(5)
                .tint(palette.ink3.color)
                .environment(\.openURL, OpenURLAction { url in
                    confirm(url.lastPathComponent)
                    return .handled
                })
            if !brief.unconfirmed.isEmpty {
                Text("Dotted sentences came from your captures. Click one to confirm it.")
                    .font(.meta)
                    .foregroundStyle(palette.ink3.color)
            }
        }
        .padding(22)
        .frame(width: 330, alignment: .leading)
        .background(palette.elevated.color, in: .rect(cornerRadius: 28))
        .overlay { RoundedRectangle(cornerRadius: 28).strokeBorder(palette.border.color, lineWidth: 1) }
    }

    private var prose: AttributedString {
        brief.sentences.reduce(into: AttributedString()) { prose, sentence in
            var run = AttributedString(sentence.text + " ")
            switch sentence.provenance {
            case .confirmed:
                run.foregroundColor = palette.ink.color
            case .unconfirmed:
                run.foregroundColor = palette.ink3.color
                run.underlineStyle = Text.LineStyle(pattern: .dot, color: palette.iconMuted.color)
                run.link = URL(string: "fatfish-brief:///\(sentence.id)")
            }
            prose += run
        }
    }
}

/// What the brief draws on, as one column of glass capsules: capture, each app, and masking.
private struct ControlRail: View {
    @Environment(GalleryModel.self) private var model
    let palette: AppPalette

    var body: some View {
        GlassEffectContainer(spacing: 2) {
            VStack(alignment: .leading, spacing: 8) {
                pill(model.fish.label, lit: model.fish.isCapturing) {
                    // Lime: capture is live.
                    Image(systemName: "circle.fill")
                        .font(.system(size: 8))
                        .foregroundStyle(model.fish.usesLiveAccent ? palette.live.color : palette.quietOnGlass)
                } action: {
                    model.fish = model.fish.isCapturing ? .paused : .live
                }
                ForEach(SyntheticGalleryData.briefApps, id: \.self) { app in
                    let included = model.briefApps.contains(app)
                    pill(app.name, lit: included) {
                        Text(app.name.prefix(1))
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(included ? palette.ink.color : palette.quietOnGlass)
                    } action: {
                        if included { model.briefApps.remove(app) } else { model.briefApps.insert(app) }
                    }
                }
                pill(model.masksSecrets ? "Masking" : nil, name: "Mask secrets", lit: model.masksSecrets) {
                    Image(systemName: "eye.slash")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(model.masksSecrets ? palette.ink.color : palette.quietOnGlass)
                } action: {
                    model.masksSecrets.toggle()
                }
            }
        }
    }

    /// A rail pill: its mark, and its words once it has something to say. On, it takes a steel cast.
    private func pill(
        _ text: String?, name: String? = nil, lit: Bool, @ViewBuilder mark: () -> some View, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 7) {
                mark().frame(width: 18, height: 18)
                if let text {
                    Text(text)
                        .font(.ui.weight(.medium))
                        .foregroundStyle(lit ? palette.ink.color : palette.quietOnGlass)
                        .lineLimit(1)
                }
            }
            .padding(.horizontal, text == nil ? 0 : 13)
            .frame(minWidth: 38, minHeight: 38)
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .glassCapsule(lit: lit)
        .accessibilityLabel(name ?? text ?? "")
        .accessibilityValue(lit ? "On" : "Off")
        .accessibilityAddTraits(.isToggle)
    }
}
