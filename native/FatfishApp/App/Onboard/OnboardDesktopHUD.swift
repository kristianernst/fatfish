import AppKit
import FatfishCore
import FatfishOnboard
import SwiftUI

/// The orb on the desktop while `/onboard` captures, and what it opens into, in one
/// GlassEffectContainer: the capsule to its left, the brief below both, one column wide. Clicking
/// the orb opens and closes the capsule; right-clicking it offers every control. It shows no
/// gauge, no clock and no count.
///
/// The panel never activates fatfish. It takes the keyboard only while the note field is in use,
/// and Esc, or closing the capsule, hands it back to the app the person was in.
struct OrbHUD: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Brings fatfish's window forward on `/onboard`.
    let openApp: () -> Void
    @Namespace private var glass
    private var note: Binding<String> {
        let onboard = model.onboard
        return Binding(
            get: { onboard.workspace.orbNote },
            set: { onboard.workspace.updateOrbNote($0, prompt: onboard.orbPrompt, evidence: onboard.nearbyPicture) }
        )
    }
    @FocusState private var typing: Bool
    /// Only fold back a brief the app opened. An explicit choice always wins.
    @State private var openedAutomaticallyFrom: OrbSurface?

    var body: some View {
        let onboard = model.onboard
        let transition: GlassEffectTransition = reduceMotion ? .materialize : .matchedGeometry
        GlassEffectContainer(spacing: HUDMetric.glassBlend) {
            VStack(alignment: .trailing, spacing: Metric.orbGap) {
                HStack(spacing: Metric.orbGap) {
                    if onboard.surface != .orb {
                        NoteCapsule(
                            note: note, typing: $typing, submit: submitNote, escape: escape,
                            toggleBrief: toggleBrief, finish: finish
                        )
                        .glassEffectID("capsule", in: glass)
                        .glassEffectTransition(transition)
                    }
                    orb(onboard)
                }
                if onboard.surface == .sheet {
                    NotesSheet(openApp: openApp)
                        .glassEffectID("sheet", in: glass)
                        .glassEffectTransition(transition)
                }
            }
        }
        // Initial too: a share can say "clicks, not pixels" a moment before the orb is put on screen.
        .onChange(of: onboard.notice, initial: true) { _, _ in followAttention() }
        .onChange(of: onboard.orbPrompt?.id, initial: true) { _, _ in followAttention() }
        .onChange(of: typing) { _, now in
            if now { openedAutomaticallyFrom = nil }
        }
    }

    private func orb(_ onboard: OnboardModel) -> some View {
        let open = onboard.surface != .orb
        return Button {
            set(open ? .orb : .capsule)
        } label: {
            DreamyOrb(phase: onboard.heldForPrivacy ? .paused : onboard.flow.phase, heldForPrivacy: onboard.heldForPrivacy)
                .glassEffectID("orb", in: glass)
                .overlay(alignment: .topTrailing) {
                    if !open, onboard.orbPrompt != nil { AttentionDot().offset(x: -1, y: 1) }
                }
        }
        .buttonStyle(OrbPressStyle())
        .help(open ? "Hide controls" : "Show controls")
        .accessibilityLabel(open ? "Hide walkthrough controls" : "Show walkthrough controls")
        .accessibilityValue(onboard.heldForPrivacy ? "Capture paused for privacy" : (onboard.orbPrompt == nil ? "" : "A question is waiting"))
        .accessibilityHint(open ? "Hides the walkthrough controls" : "Shows the walkthrough controls")
        .contextMenu { menu(onboard) }
    }

    /// Every control, a right-click away even when the orb is on its own.
    @ViewBuilder private func menu(_ onboard: OnboardModel) -> some View {
        let paused = onboard.flow.capture == .paused
        Button(paused ? "Resume Capture" : "Pause Capture", systemImage: paused ? "play" : "pause") { onboard.togglePause() }
            .disabled(!onboard.canTogglePause)
        Button(onboard.isMicOn ? "Stop Listening" : "Start Listening", systemImage: onboard.isMicOn ? "mic.slash" : "mic") {
            Task { await onboard.toggleMic() }
        }
        .disabled(onboard.isBusy || onboard.isStartingMic || (!onboard.isMicOn && onboard.hasChatGPTPanel))
        Button(onboard.surface == .sheet ? "Hide Brief" : "Show Brief", systemImage: "text.alignleft", action: toggleBrief)
        Button("Ask ChatGPT…", systemImage: "bubble.left") {
            openApp()
            onboard.workspace.showsChatGPT = true
        }
        .disabled(!onboard.canAskChatGPT)
        Section {
            Button("Copy Link", systemImage: "link", action: model.copyWalkthroughLink)
                .disabled(onboard.draft == nil || onboard.isBusy)
            Button("Open fatfish", systemImage: "arrow.up.right", action: openApp)
            Button("Stop and Review", systemImage: "stop", action: finish)
                .disabled(onboard.isBusy)
        }
    }

    private func set(_ surface: OrbSurface) {
        openedAutomaticallyFrom = nil
        if surface == .orb, typing {
            typing = false
            returnKeyboard()
        }
        withAnimation(reduceMotion ? Motion.reduced : Motion.unfold) { model.onboard.surface = surface }
    }

    private func toggleBrief() {
        set(model.onboard.surface == .sheet ? .capsule : .sheet)
    }

    /// Return: the note goes into the brief, and the field stays ready for the next one.
    private func submitNote() {
        let text = note.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !model.onboard.isBusy else { return }
        let state = model.onboard.workspace
        if model.onboard.submit(text, respondingTo: state.orbQuestion, evidence: state.orbEvidence) {
            note.wrappedValue = ""
        }
    }

    /// Esc: first clears what is typed, then gives the keyboard back.
    private func escape() {
        if !note.wrappedValue.isEmpty {
            note.wrappedValue = ""
        } else {
            typing = false
            returnKeyboard()
        }
    }

    /// Done: a note still in the field goes in first, then capture stops and fatfish opens on the review.
    private func finish() {
        submitNote()
        typing = false
        let onboard = model.onboard
        openApp()
        Task { await onboard.stopAndReview() }
    }

    /// Show a new question without taking focus, expanding a deliberately collapsed
    /// orb or changing the destination of a note already in progress.
    private func followAttention() {
        let onboard = model.onboard
        let surface = onboard.surface
        let needsAction = onboard.notice?.opensBrief == true
        let showQuestion = onboard.orbPrompt != nil && surface == .capsule && onboard.workspace.orbNote.isEmpty
        if (needsAction || showQuestion) && !typing {
            guard surface != .sheet else { return }
            set(.sheet)
            openedAutomaticallyFrom = surface
        } else if !needsAction, onboard.orbPrompt == nil, let back = openedAutomaticallyFrom, surface == .sheet {
            set(back)
        }
    }

    /// The clear box a surface needs: what the orb's panel is sized to.
    static func size(of surface: OrbSurface) -> CGSize {
        let margin = 2 * HUDMetric.margin
        return switch surface {
        case .orb: CGSize(width: Metric.orb + margin, height: Metric.orb + margin)
        case .capsule: CGSize(width: HUDMetric.column + margin, height: Metric.orb + margin)
        case .sheet: CGSize(width: HUDMetric.column + margin, height: 460)
        }
    }
}

/// The orb's sizes, read from the design tokens where they have one.
private enum HUDMetric {
    /// The capsule, the gap and the orb: the width the brief below them spans.
    static let column = Metric.orbCapsule.width + Metric.orbGap + Metric.orb
    /// How near two glass shapes come before they run together: under the gap, so the orb, the
    /// capsule and the brief are three shapes at rest and only meet while one grows out of another.
    static let glassBlend = Metric.orbGap - 2
    /// The clear margin round the HUD in its panel: room for the listening halo and a pressed orb.
    static let margin: CGFloat = 8
    /// A control in the capsule: 5 pt in from its 34 pt height, so the Done pill is concentric.
    static let control: CGFloat = 24
    static let sheetRadius: CGFloat = 20
    static let sheetPadding: CGFloat = 14
    /// The most prose the brief shows before it scrolls.
    static let prose: CGFloat = 240
}

/// Hands the keyboard back to the person's app, if the orb's panel has it.
private func returnKeyboard() {
    for case let panel as OnboardHUDPanel in NSApp.windows {
        panel.returnKeyboard()
    }
}

private extension OnboardNotice {
    /// Everything but Paused, which the orb and the brief's own state line already say.
    var showsOnDesktop: Bool { self != .paused }

    /// Needs the person, so it opens the brief. What the share gate says while a private window or
    /// a password field is in front comes and goes with the focus, so it waits in the brief instead
    /// and marks the brief's button.
    var opensBrief: Bool {
        switch self {
        case .paused, .privacyHold: false
        default: true
        }
    }
}

// MARK: The capsule

/// A one-line note, then the capture controls: talk, pause, the brief, and Done.
private struct NoteCapsule: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @Binding var note: String
    var typing: FocusState<Bool>.Binding
    let submit: () -> Void
    let escape: () -> Void
    let toggleBrief: () -> Void
    let finish: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        let paused = onboard.flow.capture == .paused
        let open = onboard.surface == .sheet
        let question = onboard.orbPrompt?.text
        let listening = onboard.isMicOn && !paused && !onboard.heldForPrivacy
        HStack(spacing: 2) {
            field(question: question, palette: palette)
                .padding(.trailing, 6)
            OrbIcon(
                symbol: onboard.isMicOn ? (listening ? "mic.fill" : "mic.slash") : "mic",
                name: onboard.isMicOn ? "Stop listening" : "Talk instead",
                on: onboard.isMicOn, tint: listening ? micTint : nil
            ) {
                Task { await onboard.toggleMic() }
            }
            .disabled(onboard.isStartingMic || onboard.isBusy || (!onboard.isMicOn && onboard.hasChatGPTPanel))
            OrbIcon(symbol: paused ? "play" : "pause", name: paused ? "Resume capture" : "Pause capture", on: paused) {
                onboard.togglePause()
            }
            .disabled(!onboard.canTogglePause)
            OrbIcon(
                symbol: "chevron.down", name: open ? "Hide brief" : "Show brief", on: open, turned: open,
                attention: !open && (question != nil || onboard.notice?.showsOnDesktop == true), action: toggleBrief)
            Button("Done", action: finish)
                .buttonStyle(DonePillStyle())
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(onboard.isBusy)
                .help("Stop capturing and review the walkthrough (⌘↩)")
                .accessibilityHint("Stops capture and opens the walkthrough in fatfish for review")
                .padding(.leading, 4)
        }
        .padding(.leading, 14)
        .padding(.trailing, 5)
        .frame(width: Metric.orbCapsule.width, height: Metric.orbCapsule.height)
        .glassSurface(in: .capsule, interactive: true, style: .floored)
        // The panel never looks key, so the capsule says when the keyboard is in it.
        .shadow(color: .accentColor.opacity(typing.wrappedValue ? 0.35 : 0), radius: 5)
        .animation(Motion.quick, value: typing.wrappedValue)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Walkthrough controls")
    }

    @ViewBuilder private func field(question: String?, palette: AppPalette) -> some View {
        let placeholder = question.map { $0.count > 20 ? "Type a reply…" : $0 } ?? "Add a note…"
        Group {
            // ImageRenderer cannot draw an AppKit text field, so a plate shows its placeholder.
            if isSnapshot {
                Text(placeholder).foregroundStyle(palette.ink.color.opacity(0.45)).lineLimit(1)
            } else {
                TextField(placeholder, text: $note)
                    .textFieldStyle(.plain)
                    .lineLimit(1)
                    .focused(typing)
                    .onSubmit(submit)
                    .onExitCommand(perform: escape)
                    .accessibilityLabel(question ?? "Note")
                    .accessibilityHint("Return adds it to the brief. Escape gives the keyboard back.")
                    .help(question ?? "Add a note to the brief")
            }
        }
        .font(.orbBody)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// A live microphone in the sky's own blue, deep enough to read on light glass.
    private var micTint: Color {
        (scheme == .dark ? OrbPalette.dreamyBlue.core : OrbPalette.dreamyBlue.deep).color
    }
}

/// A hairline control in the capsule.
private struct OrbIcon: View {
    let symbol: String
    let name: String
    var on = false
    var tint: Color?
    /// Turned half round: the brief's chevron points up while the brief is open.
    var turned = false
    /// Something in the brief wants a look.
    var attention = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .contentTransition(.symbolEffect(.replace))
                .rotationEffect(.degrees(turned ? 180 : 0))
        }
        .buttonStyle(OrbIconStyle(on: on, tint: tint))
        .overlay(alignment: .topTrailing) {
            if attention {
                AttentionDot().offset(x: -3, y: 3).transition(.opacity)
            }
        }
        .help(name)
        .accessibilityLabel(name)
        .accessibilityValue(attention ? "Has a notice" : "")
    }
}

/// A 24 pt circle: clear at rest, a faint fill on hover, firmer when on, firmest pressed.
private struct OrbIconStyle: ButtonStyle {
    var on = false
    var tint: Color?

    func makeBody(configuration: Configuration) -> some View {
        OrbIconBody(configuration: configuration, on: on, tint: tint)
    }

    private struct OrbIconBody: View {
        @Environment(\.colorScheme) private var scheme
        @Environment(\.colorSchemeContrast) private var contrast
        @Environment(\.isEnabled) private var isEnabled
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        @State private var hovered = false
        let configuration: Configuration
        let on: Bool
        let tint: Color?

        var body: some View {
            let ink = AppPalette.of(scheme, contrast: contrast).ink.color
            let rest = contrast == .increased ? 0.85 : 0.62
            let fill = configuration.isPressed ? 0.15 : on ? 0.1 : hovered ? 0.06 : 0
            configuration.label
                .font(.orbBody)
                .foregroundStyle(tint ?? ink.opacity(on || hovered ? 0.92 : rest))
                .frame(width: HUDMetric.control, height: HUDMetric.control)
                .background(ink.opacity(fill), in: .circle)
                .contentShape(.circle)
                .opacity(isEnabled ? 1 : 0.4)
                .scaleEffect(configuration.isPressed && !reduceMotion ? 0.9 : 1)
                .animation(Motion.press, value: configuration.isPressed)
                .animation(Motion.quick, value: on)
                .onHover { hovered = $0 }
        }
    }
}

/// Done: the one worded control, so ending the walkthrough never has to be guessed at.
private struct DonePillStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        DonePillBody(configuration: configuration)
    }

    private struct DonePillBody: View {
        @Environment(\.colorScheme) private var scheme
        @Environment(\.colorSchemeContrast) private var contrast
        @Environment(\.isEnabled) private var isEnabled
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        @State private var hovered = false
        let configuration: Configuration

        var body: some View {
            let ink = AppPalette.of(scheme, contrast: contrast).ink.color
            let fill = configuration.isPressed ? 0.18 : hovered ? 0.13 : contrast == .increased ? 0.14 : 0.09
            configuration.label
                .font(.orbControl.weight(.semibold))
                .foregroundStyle(ink.opacity(0.92))
                .padding(.horizontal, 10)
                .frame(height: HUDMetric.control)
                .background(ink.opacity(fill), in: .capsule)
                .contentShape(.capsule)
                .opacity(isEnabled ? 1 : 0.45)
                .scaleEffect(configuration.isPressed && !reduceMotion ? 0.96 : 1)
                .animation(Motion.press, value: configuration.isPressed)
                .onHover { hovered = $0 }
        }
    }
}

/// The orb gives a little under the pointer, whatever it is drawn on.
private struct OrbPressStyle: ButtonStyle {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .contentShape(.circle)
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.94 : 1)
            .animation(Motion.press, value: configuration.isPressed)
    }
}

private struct AttentionDot: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        Circle()
            .fill(AppPalette.of(scheme, contrast: contrast).ink.color.opacity(0.8))
            .frame(width: 5, height: 5)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

// MARK: The brief

/// The living brief, compact: confirmed sentences in full ink, guesses quieter and dotted (click
/// one to confirm it), anything fatfish could not do, then pause and open. It says what state
/// capture is in, and no number.
private struct NotesSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    let openApp: () -> Void

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        let paused = onboard.flow.capture == .paused
        // 0.64 keeps quiet words above 4.5:1 on light glass.
        let quiet = palette.ink.color.opacity(contrast == .increased ? 0.85 : 0.64)
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(onboard.brief.title).font(.orbTitle).lineLimit(1)
                Spacer(minLength: 8)
                CaptureState(phase: onboard.flow.phase, heldForPrivacy: onboard.heldForPrivacy, quiet: quiet)
            }
            .padding(.bottom, 10)
            if let notice = onboard.notice, notice.showsOnDesktop {
                OnboardNoticeCard(notice: notice, perform: { onboard.perform($0) }, dismiss: { onboard.dismissNotice() })
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.bottom, 10)
                    .transition(.opacity)
            }
            if let prompt = onboard.orbPrompt {
                HStack {
                    Text(prompt.isChatGPTQuestion ? "ChatGPT asks" : (prompt.turnSeq == nil ? "About this step" : "Your agent asks"))
                        .font(.sectionLabel).foregroundStyle(quiet)
                    Spacer()
                    Button("Skip") { onboard.skipPrompt(prompt.id) }
                        .buttonStyle(QuietLinkStyle())
                        .disabled(onboard.isBusy || !onboard.workspace.orbNote.isEmpty)
                        .accessibilityLabel("Skip this question")
                }
                .padding(.bottom, 4)
                let question = Text(verbatim: prompt.text)
                    .font(.orbBody.weight(.medium))
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityLabel(prompt.text)
                CappedHeight(cap: 96) {
                    ViewThatFits(in: .vertical) {
                        question
                        ScrollView { question }
                            .scrollEdgeEffectStyle(.soft, for: .vertical)
                            .id(prompt.id)
                    }
                }
                .layoutPriority(1)
                .padding(.bottom, 8)
            }
            prose(onboard, quiet: quiet)
            HStack {
                Button {
                    onboard.togglePause()
                } label: {
                    Label(paused ? "Resume" : "Pause", systemImage: paused ? "play" : "pause")
                        .contentTransition(.symbolEffect(.replace))
                }
                .disabled(!onboard.canTogglePause)
                Spacer()
                Button("Open in fatfish ↗", action: openApp)
            }
            .buttonStyle(QuietLinkStyle())
            // The links' hover fill reaches past the text; the text lines up with the prose.
            .padding(.horizontal, -QuietLinkStyle.inset)
            .padding(.top, 12)
        }
        .foregroundStyle(palette.ink.color)
        .padding(HUDMetric.sheetPadding)
        .frame(width: HUDMetric.column, alignment: .leading)
        .glassSurface(in: .rect(cornerRadius: HUDMetric.sheetRadius), style: .floored)
        .animation(Motion.adaptive(Motion.quick), value: onboard.notice)
    }

    @ViewBuilder private func prose(_ onboard: OnboardModel, quiet: Color) -> some View {
        let text = Text(prose(onboard.brief, quiet: quiet))
            .font(.orbBody)
            .lineSpacing(3.5)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .environment(\.openURL, OpenURLAction { url in
                onboard.confirm(url.lastPathComponent)
                return .handled
            })
            .accessibilityHint("Underlined sentences are guesses. Choose one to confirm it.")
        if isSnapshot {
            text
        } else {
            // A short draft as it is; a long one scrolls, newest at the bottom.
            CappedHeight(cap: HUDMetric.prose) {
                ViewThatFits(in: .vertical) {
                    text
                    ScrollView { text }
                        .scrollEdgeEffectStyle(.soft, for: .vertical)
                        .defaultScrollAnchor(.bottom)
                        .defaultScrollAnchor(.bottom, for: .sizeChanges)
                }
            }
        }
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

/// Offers its one child no more than `cap` and takes the child's own height, so the brief hugs a
/// short draft, stops growing at the cap, and gives way on a display too short for either.
private struct CappedHeight: Layout {
    let cap: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache _: inout ()) -> CGSize {
        guard let child = subviews.first else { return .zero }
        return child.sizeThatFits(ProposedViewSize(width: proposal.width, height: min(proposal.height ?? cap, cap)))
    }

    func placeSubviews(in bounds: CGRect, proposal _: ProposedViewSize, subviews: Subviews, cache _: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

/// What capture is doing, as a dot and a word: blue while it runs, grey while it is paused.
private struct CaptureState: View {
    let phase: OrbPhase
    let heldForPrivacy: Bool
    let quiet: Color
    private var label: String { heldForPrivacy ? "Private" : phase.label }

    var body: some View {
        HStack(spacing: 5) {
            if heldForPrivacy {
                Image(systemName: "lock.fill")
            } else {
                Circle()
                    .fill(phase.glows ? OrbPalette.dreamyBlue.core.color : quiet)
                    .frame(width: 6, height: 6)
            }
            Text(label).contentTransition(.opacity)
        }
        .font(.orbControl)
        .foregroundStyle(quiet)
        .animation(Motion.adaptive(Motion.quick), value: phase)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(heldForPrivacy ? "Capture suspended for privacy" : label)
    }
}

/// The brief's footer links: quiet ink that firms up under the pointer, on a faint pill.
private struct QuietLinkStyle: ButtonStyle {
    static let inset: CGFloat = 6

    func makeBody(configuration: Configuration) -> some View {
        QuietLinkBody(configuration: configuration)
    }

    private struct QuietLinkBody: View {
        @Environment(\.colorScheme) private var scheme
        @Environment(\.colorSchemeContrast) private var contrast
        @Environment(\.isEnabled) private var isEnabled
        @State private var hovered = false
        let configuration: Configuration

        var body: some View {
            let ink = AppPalette.of(scheme, contrast: contrast).ink.color
            let rest = contrast == .increased ? 0.85 : 0.64
            configuration.label
                .font(.orbControl.weight(.medium))
                .foregroundStyle(ink.opacity(hovered || configuration.isPressed ? 0.92 : rest))
                .padding(.horizontal, QuietLinkStyle.inset)
                .padding(.vertical, 4)
                .background(ink.opacity(configuration.isPressed ? 0.1 : hovered ? 0.05 : 0), in: .capsule)
                .contentShape(.capsule)
                .opacity(isEnabled ? 1 : 0.45)
                .onHover { hovered = $0 }
        }
    }
}

// MARK: Hosts

/// What the orb's panel hosts: the orb at its box's top right corner. It arrives from that corner,
/// a little small and clear, the first time it is put on screen.
struct OrbHUDHost: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isSnapshot) private var isSnapshot
    let openApp: () -> Void
    @State private var arrived = false

    var body: some View {
        let shown = arrived || isSnapshot
        OrbHUD(openApp: openApp)
            .opacity(shown ? 1 : 0)
            .scaleEffect(shown || reduceMotion ? 1 : 0.94, anchor: .topTrailing)
            .padding(HUDMetric.margin)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
            .task {
                await Task.yield()
                withAnimation(reduceMotion ? Motion.reduced : Motion.unfold) { arrived = true }
            }
    }
}

/// The panel follows the same capture and privacy state as the orb.
struct EdgeGlowHost: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        DreamyEdgeHue(isCaptureActive: model.onboard.showsCaptureGlow)
    }
}
