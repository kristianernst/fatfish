import FatfishCore
import SwiftUI

/// `/onboard` in the window, where the timeline was: a calm, solid surface. On the left, what is
/// shared and one question at a time; on the right, the brief as it grows, and the keyframes
/// behind it. Return shares the front window, Esc skips a question, ⌘↩ commits.
struct OnboardView: View {
    @Environment(\.colorScheme) private var scheme
    /// A plate opens one sentence to show what a click gives.
    var selection: BriefSentence.ID?

    var body: some View {
        let palette = AppPalette.of(scheme)
        HStack(spacing: 0) {
            ConversationColumn()
                .frame(width: Metric.timelineWidth)
                .background(palette.surface.color)
                .overlay(alignment: .trailing) { palette.line.color.frame(width: Metric.hairline).ignoresSafeArea() }
            BriefColumn(selection: selection)
        }
        .background(palette.canvas.color)
    }
}

// MARK: Conversation

private struct ConversationColumn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        let onboard = model.onboard
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Explain a task").font(.sheetTitle).foregroundStyle(palette.ink.color).accessibilityAddTraits(.isHeader)
                Text("/onboard").font(.quiet).foregroundStyle(palette.ink3.color)
            }
            .padding(.bottom, 18)
            if !onboard.recentWork.isEmpty {
                Text("From your recent work").font(.dayHeader).foregroundStyle(palette.ink3.color).padding(.bottom, 6)
                ForEach(onboard.recentWork, id: \.self) { title in
                    Text(title).font(.control).foregroundStyle(palette.ink2.color).lineLimit(1).padding(.vertical, 2)
                }
            }
            if !onboard.isEnded { ShareRow().padding(.top, 18) }
            if let notice = onboard.notice {
                OnboardNoticeCard(notice: notice, perform: onboard.perform, dismiss: onboard.dismissNotice).padding(.top, 14)
            }
            Spacer(minLength: 16)
            if onboard.isEnded {
                Button("Done") { onboard.close() }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .keyboardShortcut(.defaultAction)
                    .frame(maxWidth: .infinity, alignment: .trailing)
            } else {
                PromptCard()
                palette.line.color.frame(height: Metric.hairline).padding(.vertical, 14)
                Footer()
            }
        }
        .padding(.horizontal, Metric.gutter + Metric.rowInset)
        .padding(.top, 22)
        .padding(.bottom, Metric.gutter + Metric.rowInset)
        .frame(maxHeight: .infinity, alignment: .topLeading)
    }
}

/// Before anything is shared: the one window in front, on Return, or the system's picker. After:
/// what is being captured, and the pause.
private struct ShareRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        let onboard = model.onboard
        switch onboard.flow.capture {
        case .waiting:
            HStack(spacing: 8) {
                if let target = onboard.shareTarget {
                    Button("Share \(target.name)? ↩") { Task { await onboard.shareFrontWindow() } }
                        .buttonStyle(PillButtonStyle(kind: .primary))
                        .keyboardShortcut(.defaultAction)
                }
                Button("Choose apps…") { Task { await onboard.chooseApps() } }.buttonStyle(PillButtonStyle())
            }
        case .running, .paused:
            let paused = onboard.flow.capture == .paused
            HStack(spacing: 8) {
                // Lime: capture is live.
                if paused { Image(systemName: "pause.fill").font(.quiet).foregroundStyle(palette.ink3.color) } else { StatusDot(color: palette.live) }
                Text(paused ? "Paused" : onboard.sharing.map { "Capturing \($0)" } ?? "Listening")
                    .font(.controlStrong)
                    .foregroundStyle(palette.ink.color)
                    .lineLimit(1)
                Spacer(minLength: 8)
                Button(paused ? "Resume" : "Pause") { onboard.togglePause() }.buttonStyle(PillButtonStyle())
            }
            .accessibilityElement(children: .contain)
        case .stopped:
            Text("Capture has stopped").font(.control).foregroundStyle(palette.ink2.color)
        }
    }
}

/// One question at a time, with typing and talking side by side.
private struct PromptCard: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var answer = ""
    @FocusState private var typing: Bool

    var body: some View {
        let palette = AppPalette.of(scheme)
        let onboard = model.onboard
        let field = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        VStack(alignment: .leading, spacing: 10) {
            Text(onboard.prompt?.text ?? "Anything to add?")
                .font(.controlStrong)
                .foregroundStyle(palette.ink.color)
                .fixedSize(horizontal: false, vertical: true)
                .id(onboard.prompt?.id)
                .transition(reduceMotion ? .opacity : .opacity.combined(with: .offset(y: 4)))
            HStack(alignment: .bottom, spacing: 8) {
                Group {
                    // ImageRenderer cannot draw an AppKit text field, so a plate shows its placeholder.
                    if isSnapshot {
                        Text("Type an answer").foregroundStyle(palette.ink3.color).frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        TextField("Type an answer", text: $answer, axis: .vertical)
                            .textFieldStyle(.plain)
                            .lineLimit(1...4)
                            .focused($typing)
                            .onSubmit(send)
                    }
                }
                .font(.control)
                .padding(.horizontal, 10)
                .padding(.vertical, 7)
                .background(palette.canvas.color, in: field)
                .overlay { field.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
                Button {
                    Task { await onboard.toggleMic() }
                } label: {
                    Image(systemName: onboard.isMicOn ? "mic.fill" : "mic")
                        .font(.control)
                        .foregroundStyle(onboard.isMicOn ? palette.onControl.color : palette.ink.color)
                        .frame(width: Metric.controlHeight + 2, height: Metric.controlHeight + 2)
                        .background(onboard.isMicOn ? palette.control.color : palette.panel.color, in: .circle)
                        .overlay { Circle().strokeBorder(palette.border.color.opacity(0.6), lineWidth: Metric.hairline) }
                }
                .buttonStyle(.plain)
                .help(onboard.isMicOn ? "Stop listening" : "Talk instead")
                .accessibilityLabel(onboard.isMicOn ? "Stop listening" : "Talk instead")
            }
            HStack {
                Text("Return answers").font(.quiet).foregroundStyle(palette.ink3.color)
                Spacer()
                if onboard.prompt != nil {
                    Button("Esc skips") { onboard.skipPrompt() }
                        .buttonStyle(.plain)
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                        .keyboardShortcut(.cancelAction)
                        .accessibilityLabel("Skip this question")
                }
            }
        }
        .animation(reduceMotion ? Motion.reduced : Motion.quick, value: onboard.prompt?.id)
        // Once something is shared, Return belongs to the answer.
        .onChange(of: onboard.flow.capture) { typing = onboard.flow.capture != .waiting }
    }

    private func send() {
        model.onboard.submit(answer)
        answer = ""
    }
}

private struct Footer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        let onboard = model.onboard
        VStack(alignment: .leading, spacing: 10) {
            if onboard.brief.hasGuesses {
                Text("A guess you haven't confirmed is left out.").font(.quiet).foregroundStyle(palette.ink3.color)
            }
            HStack(spacing: 8) {
                Button("Discard") { Task { await onboard.discard() } }
                    .buttonStyle(PillButtonStyle())
                    .disabled(onboard.isBusy)
                Spacer()
                Button("Commit ⌘↩") { Task { await model.commitOnboard() } }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(!onboard.brief.canCommit || onboard.isBusy)
            }
        }
    }
}

/// Something `/onboard` could not do, or left out: a sentence, a quiet second line, and at most
/// one thing to do about it. No amber, no alarm.
struct OnboardNoticeCard: View {
    @Environment(\.colorScheme) private var scheme
    let notice: OnboardNotice
    var perform: (OnboardNotice.Action) -> Void = { _ in }
    var dismiss: (() -> Void)?

    var body: some View {
        let palette = AppPalette.of(scheme)
        let card = RoundedRectangle(cornerRadius: Metric.groupRadius, style: .continuous)
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol)
                .font(.control)
                .foregroundStyle(palette.ink2.color)
                .frame(width: 16, height: 18)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(notice.title).font(.controlStrong).foregroundStyle(palette.ink.color).fixedSize(horizontal: false, vertical: true)
                if let detail = notice.detail {
                    Text(detail)
                        .font(isCommand ? .readingCode : .control)
                        .foregroundStyle(palette.ink2.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .modifier(SelectableText())
                }
                if let action = notice.action {
                    Button(action.label) { perform(action) }.buttonStyle(PillButtonStyle()).padding(.top, 7)
                }
            }
            Spacer(minLength: 0)
            if let dismiss, notice != .paused {
                Button(action: dismiss) {
                    Image(systemName: "xmark").font(.quiet).foregroundStyle(palette.ink3.color).frame(width: 18, height: 18).contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Dismiss")
            }
        }
        .padding(12)
        .background(palette.panel.color, in: card)
        .overlay { card.strokeBorder(palette.border.color.opacity(0.7), lineWidth: Metric.hairline) }
        .accessibilityElement(children: .contain)
    }

    private var isCommand: Bool {
        if case .terminalNeeded = notice { true } else { false }
    }

    private var symbol: String {
        switch notice {
        case .textOnly: "mic.slash"
        case .screenRecordingMissing: "rectangle.dashed"
        case .accessibilityMissing: "lock"
        case .secretDetected: "key.slash"
        case .notShareable: "nosign"
        case .paused: "pause.circle"
        case .draftLostOnQuit: "tray"
        case .terminalNeeded: "terminal"
        case .failed: "exclamationmark.circle"
        }
    }
}

// MARK: Brief

/// The living brief, read top to bottom, and the keyframes it was drawn from.
private struct BriefColumn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot
    @State var selection: BriefSentence.ID?

    var body: some View {
        Group {
            if isSnapshot { page.fixedSize(horizontal: false, vertical: true) } else { ScrollView { page } }
        }
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
        .clipped()
    }

    private var page: some View {
        let palette = AppPalette.of(scheme)
        let brief = model.onboard.brief
        return VStack(alignment: .leading, spacing: 0) {
            Text(brief.title)
                .font(.readingTitle)
                .foregroundStyle(palette.ink.color)
                .accessibilityAddTraits(.isHeader)
            Text("A draft. Nothing is kept until you commit.")
                .font(.rowTime)
                .foregroundStyle(palette.ink3.color)
                .padding(.top, 5)
                .padding(.bottom, 8)
            ForEach(TaskBrief.Section.allCases, id: \.self) { section in
                BriefSection(section: section, sentences: brief.sentences(in: section), selection: $selection)
            }
            if !brief.evidence.isEmpty {
                Text("Evidence").font(.dayHeader).foregroundStyle(palette.ink3.color).padding(.top, 26).padding(.bottom, 9)
                EvidenceFilmstrip()
            }
        }
        .padding(.horizontal, Metric.readingInset)
        .padding(.top, 26)
        .padding(.bottom, Metric.readingInset)
        .frame(maxWidth: Metric.readingWidth + 2 * Metric.readingInset, alignment: .leading)
    }
}

/// One section of the brief as prose. A confirmed sentence is in full ink. A guess is quieter,
/// with a dotted underline. A redacted one is struck through. Clicking a sentence opens what can
/// be done with it, and where it came from.
private struct BriefSection: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let section: TaskBrief.Section
    let sentences: [BriefSentence]
    @Binding var selection: BriefSentence.ID?

    var body: some View {
        let palette = AppPalette.of(scheme)
        VStack(alignment: .leading, spacing: 5) {
            Text(section.rawValue)
                .font(.dayHeader)
                .foregroundStyle(palette.ink3.color)
                .accessibilityAddTraits(.isHeader)
            if sentences.isEmpty {
                Text("Nothing yet").font(.readingBody).foregroundStyle(palette.ink3.color.opacity(0.7))
            } else {
                Text(prose(palette))
                    .font(.readingBody)
                    .lineSpacing(Metric.bodyLineSpacing)
                    .fixedSize(horizontal: false, vertical: true)
                    .environment(\.openURL, OpenURLAction { url in
                        let id = url.lastPathComponent
                        selection = selection == id ? nil : id
                        return .handled
                    })
                if let selected = sentences.first(where: { $0.id == selection }) {
                    SentenceActions(sentence: selected) { selection = nil }.padding(.top, 5)
                }
            }
        }
        .padding(.top, 18)
    }

    private func prose(_ palette: AppPalette) -> AttributedString {
        sentences.reduce(into: AttributedString()) { prose, sentence in
            var run = AttributedString(sentence.text)
            switch sentence.state {
            case .confirmed:
                run.foregroundColor = palette.ink.color
            case .inferred:
                run.foregroundColor = palette.ink2.color
                run.underlineStyle = Text.LineStyle(pattern: .dot, color: palette.ink3.color)
            case .redacted:
                run.foregroundColor = palette.ink3.color.opacity(0.8)
                run.strikethroughStyle = Text.LineStyle(pattern: .solid, color: palette.ink3.color)
            }
            if sentence.id == selection { run.backgroundColor = palette.selection.color }
            run.link = URL(string: "fatfish-brief:///\(sentence.id)")
            prose += run + AttributedString(" ")
        }
    }
}

/// What a clicked sentence offers: confirm a guess, rewrite it in place, or take it out. Under it,
/// the window it was drawn from.
private struct SentenceActions: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isSnapshot) private var isSnapshot
    let sentence: BriefSentence
    let done: () -> Void
    @State private var draft: String?
    @FocusState private var editing: Bool

    var body: some View {
        let palette = AppPalette.of(scheme)
        let onboard = model.onboard
        let box = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        VStack(alignment: .leading, spacing: 8) {
            if let text = draft, !isSnapshot {
                TextField("Rewrite it", text: Binding(get: { text }, set: { draft = $0 }), axis: .vertical)
                    .textFieldStyle(.plain)
                    .font(.readingBody)
                    .lineLimit(1...5)
                    .focused($editing)
                    .onSubmit(save)
                    .onAppear { editing = true }
                    .padding(8)
                    .background(palette.canvas.color, in: box)
                    .overlay { box.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
            }
            HStack(spacing: 6) {
                if draft != nil {
                    Button("Save", action: save).buttonStyle(PillButtonStyle(kind: .primary))
                    Button("Cancel") { draft = nil }.buttonStyle(PillButtonStyle())
                } else {
                    if sentence.state == .inferred {
                        Button("Confirm") { act { onboard.confirm(sentence.id) } }.buttonStyle(PillButtonStyle(kind: .primary))
                    }
                    Button("Edit") { draft = sentence.text }.buttonStyle(PillButtonStyle())
                    if sentence.state != .redacted {
                        Button("Redact") { act { onboard.redact(sentence.id) } }.buttonStyle(PillButtonStyle())
                    }
                }
                Spacer(minLength: 8)
                Text(provenance(onboard.brief)).font(.quiet).foregroundStyle(palette.ink3.color).lineLimit(1)
            }
        }
        .padding(10)
        .background(palette.surface.color, in: .rect(cornerRadius: Metric.groupRadius, style: .continuous))
    }

    private func provenance(_ brief: TaskBrief) -> String {
        if let frame = brief.frame(sentence.evidence) { return "From \(frame.provenance)" }
        return sentence.state == .inferred ? "From what you said" : "You wrote this"
    }

    private func act(_ change: () -> Void) {
        change()
        done()
    }

    private func save() {
        if let draft { model.onboard.edit(sentence.id, text: draft) }
        done()
    }
}

// MARK: Evidence

/// The keyframes behind the brief, oldest first. A new one flies in from the right, or fades in
/// under Reduce Motion. Each can be pinned or removed before anything is committed.
private struct EvidenceFilmstrip: View {
    @Environment(AppModel.self) private var model
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let frames = HStack(alignment: .top, spacing: 10) {
            ForEach(model.onboard.brief.evidence) { frame in
                EvidenceThumbnail(frame: frame)
                    .transition(reduceMotion ? .opacity : .asymmetric(insertion: .move(edge: .trailing).combined(with: .opacity), removal: .opacity))
            }
        }
        if isSnapshot { frames } else { ScrollView(.horizontal, showsIndicators: false) { frames } }
    }
}

private struct EvidenceThumbnail: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    let frame: EvidenceFrame
    @State private var hovered = false

    var body: some View {
        let palette = AppPalette.of(scheme)
        let onboard = model.onboard
        let card = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        VStack(alignment: .leading, spacing: 5) {
            picture(palette)
                .frame(width: Metric.evidence.width, height: Metric.evidence.height)
                .blur(radius: frame.isMasked ? 7 : 0)
                .overlay {
                    if frame.isMasked {
                        Text("Masked").font(.quiet.weight(.medium)).foregroundStyle(palette.ink.color)
                            .padding(.horizontal, 7).frame(height: 18).background(palette.elevated.color.opacity(0.85), in: .capsule)
                    }
                }
                .clipShape(card)
                .overlay { card.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
                .overlay(alignment: .topLeading) {
                    if frame.isPinned {
                        Image(systemName: "pin.fill").font(.system(size: 9)).foregroundStyle(palette.onControl.color)
                            .frame(width: 18, height: 18).background(palette.control.color, in: .circle).padding(5)
                            .accessibilityLabel("Pinned")
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if hovered {
                        HStack(spacing: 3) {
                            if !frame.isPinned { tool("pin", "Keep this frame") { onboard.pin(frame.id) } }
                            if onboard.canMask, !frame.isMasked { tool("eye.slash", "Mask this frame") { onboard.mask(frame.id) } }
                            tool("xmark", "Remove this frame") { onboard.remove(frame.id) }
                        }
                        .padding(5)
                    }
                }
            Text(frame.app).font(.quiet).foregroundStyle(palette.ink3.color).lineLimit(1)
        }
        .frame(width: Metric.evidence.width, alignment: .leading)
        .onHover { hovered = $0 }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Keyframe, \(frame.provenance)")
    }

    @ViewBuilder private func picture(_ palette: AppPalette) -> some View {
        if let image = model.onboard.thumbnails[frame.id] {
            Image(nsImage: image).resizable().scaledToFill()
        } else if model.isSynthetic, let drawn = SyntheticOnboardData.pictures[frame.id] {
            MiniWindow(picture: drawn, title: frame.windowTitle)
        } else {
            palette.panel.color
        }
    }

    private func tool(_ symbol: String, _ name: String, _ action: @escaping () -> Void) -> some View {
        let palette = AppPalette.of(scheme)
        return Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(palette.ink.color)
                .frame(width: 20, height: 20)
                .background(palette.elevated.color.opacity(0.92), in: .circle)
                .overlay { Circle().strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
        }
        .buttonStyle(.plain)
        .help(name)
        .accessibilityLabel(name)
    }
}
