import FatfishCore
import SwiftUI

/// `/onboard` in the window, where the timeline was: a calm, solid surface. On the left, what is
/// shared and one question at a time; on the right, the brief as it grows, and the keyframes
/// behind it. Return shares the front window, Esc skips a question, ⌘↩ commits.
struct OnboardView: View {
    /// A plate opens one sentence to show what a click gives.
    var selection: BriefSentence.ID?

    var body: some View {
        HStack(spacing: 0) {
            ConversationColumn()
                .frame(width: Metric.timelineWidth)
                .background { WindowBackdrop(surface: .sidebar).ignoresSafeArea() }
            BriefColumn(selection: selection)
                .background { WindowBackdrop(surface: .canvas).ignoresSafeArea() }
        }
    }
}

// MARK: Conversation

private struct ConversationColumn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 9) {
                DreamyOrb(phase: onboard.flow.phase, diameter: 25, stillImage: !onboard.flow.showsHUD)
                    .accessibilityHidden(true)
                Text("Explain a task")
                    .font(.sheetTitle)
                    .foregroundStyle(palette.ink.color)
                    .accessibilityAddTraits(.isHeader)
            }
            .padding(.bottom, 18)
            if !onboard.isEnded {
                SidebarGroup(title: "Walkthrough", note: shareNote(onboard.flow.capture)) {
                    ShareRow().disabled(onboard.isBusy || onboard.isStartingShare || onboard.isStartingMic)
                }
                .padding(.bottom, 12)
            }
            if !onboard.recentWork.isEmpty && onboard.notice == nil && onboard.flow.capture != .stopped {
                SidebarGroup(
                    title: "Recent",
                    note: onboard.isEnded ? nil : "Click a moment to add it to the brief."
                ) {
                    if isSnapshot {
                        ForEach(Array(onboard.recentWork.prefix(4))) { moment in
                            RecentMomentSeedRow(
                                moment: moment,
                                isAttached: onboard.attachedRecentIDs.contains(moment.id),
                                disabled: onboard.isEnded || onboard.isBusy
                            ) {
                                onboard.attachRecentMoment(moment)
                            }
                        }
                    } else {
                        ScrollView {
                            VStack(alignment: .leading, spacing: 2) {
                                ForEach(onboard.recentWork) { moment in
                                    RecentMomentSeedRow(
                                        moment: moment,
                                        isAttached: onboard.attachedRecentIDs.contains(moment.id),
                                        disabled: onboard.isEnded || onboard.isBusy
                                    ) {
                                        onboard.attachRecentMoment(moment)
                                    }
                                }
                            }
                        }
                        .frame(maxHeight: 148)
                        .scrollIndicators(.automatic)
                    }
                }
                .padding(.bottom, 18)
            }
            if let notice = onboard.notice {
                OnboardNoticeCard(notice: notice, perform: onboard.perform, dismiss: onboard.dismissNotice)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 14)
            }
            Spacer(minLength: 16)
            if onboard.isEnded {
                Button("Done") { model.closeOnboard() }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .keyboardShortcut(.defaultAction)
                    .frame(maxWidth: .infinity, alignment: .trailing)
            } else {
                PromptCard()
                Footer()
                    .padding(.top, 20)
            }
        }
        .padding(.horizontal, Metric.gutter + Metric.rowInset)
        .padding(.top, 22)
        .padding(.bottom, Metric.gutter + Metric.rowInset)
        .frame(maxHeight: .infinity, alignment: .topLeading)
    }

    private func shareNote(_ capture: OnboardFlow.Capture) -> String? {
        switch capture {
        case .waiting: "Share a window to show the steps. Narration is optional."
        case .running, .paused: "Only what you share. Never keystrokes."
        case .stopped: nil
        }
    }
}

/// One recent timeline moment in the `/onboard` sidebar that can be clicked to seed the draft brief.
private struct RecentMomentSeedRow: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let moment: Moment
    let isAttached: Bool
    let disabled: Bool
    let action: () -> Void
    @State private var hovered = false

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        Button(action: action) {
            HStack(spacing: 10) {
                IconStack(items: moment.leadItems, ring: palette.surface.color)
                    .frame(width: IconStack.width(Metric.icon), alignment: .leading)
                Text(moment.title)
                    .font(.control)
                    .foregroundStyle(isAttached ? palette.ink2.color : palette.ink.color)
                    .lineLimit(1)
                Spacer(minLength: 6)
                if isAttached {
                    Image(systemName: "checkmark")
                        .font(.metaIcon)
                        .foregroundStyle(palette.live.color)
                        .accessibilityHidden(true)
                } else if hovered && !disabled {
                    Image(systemName: "plus")
                        .font(.metaIcon)
                        .foregroundStyle(palette.ink3.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 6)
            .frame(height: 30)
            .background(
                (hovered && !disabled && !isAttached) ? palette.hoverFill : Color.clear,
                in: .rect(cornerRadius: Metric.rowRadius, style: .continuous)
            )
            .contentShape(.rect(cornerRadius: Metric.rowRadius, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(disabled || isAttached)
        .onHover { hovered = $0 }
        .help(isAttached ? "Added to brief" : "Add this moment's context to the brief")
        .accessibilityLabel(isAttached ? "\(moment.title), added to brief" : "Add \(moment.title) to brief")
    }
}

/// A titled group of rows set straight on the sidebar: a quiet section label, rows parted by
/// space rather than hairlines, and no card around them.
private struct SidebarGroup<Rows: View>: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let title: String
    var note: String?
    @ViewBuilder let rows: Rows

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: 6) {
            SectionLabel(text: title, inset: 0)
            VStack(alignment: .leading, spacing: 2) { rows }
            if let note {
                Text(note).font(.quiet).foregroundStyle(palette.ink3.color).padding(.top, 2)
            }
        }
    }
}

/// Before anything is shared: the one window in front, on Return, or the system's picker. After:
/// what is being captured, and the pause.
private struct ShareRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        switch onboard.flow.capture {
        case .waiting:
            if let target = onboard.shareTarget {
                line(.app(target.name), target.name) {
                    Text("The window in front")
                } trailing: {
                    Button("Share") { Task { await onboard.shareFrontWindow() } }
                        .buttonStyle(PillButtonStyle(kind: .primary, compact: true))
                        .keyboardShortcut(.defaultAction)
                        .help("Share (↩)")
                        .accessibilityLabel("Share \(target.name)")
                }
            }
            line(.symbol("square.on.square"), "Other apps") {
                EmptyView()
            } trailing: {
                Button("Choose…") { Task { await onboard.chooseApps() } }
                    .buttonStyle(PillButtonStyle(compact: true))
                    .accessibilityLabel("Choose apps")
            }
        case .running, .paused:
            let paused = onboard.flow.capture == .paused
            let mark: ItemIcon.Mark = if let sharing = onboard.sharing {
                sharing == onboard.shareTarget?.name ? .app(sharing) : .symbol("square.on.square")
            } else {
                .symbol("mic")
            }
            line(mark, onboard.sharing ?? "Microphone") {
                HStack(spacing: 5) {
                    // Lime: capture is live.
                    if paused { Image(systemName: "pause.fill").imageScale(.small) } else { StatusDot(color: palette.live) }
                    Text(paused ? "Paused" : onboard.sharing == nil ? "Listening" : "Capturing")
                }
            } trailing: {
                IconButton(title: paused ? "Resume" : "Pause", symbol: paused ? "play.fill" : "pause.fill") { onboard.togglePause() }
            }
            if onboard.sharing == nil && !paused {
                Button("Share apps…") { Task { await onboard.chooseApps() } }
                    .buttonStyle(PillButtonStyle(compact: true))
            }
        case .stopped:
            line(.symbol("stop"), "Capture has stopped") { EmptyView() } trailing: { EmptyView() }
        }
    }

    private func line(
        _ mark: ItemIcon.Mark, _ title: String, @ViewBuilder detail: () -> some View, @ViewBuilder trailing: () -> some View
    ) -> some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        return HStack(spacing: 10) {
            ItemIcon(mark: mark)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.controlStrong).foregroundStyle(palette.ink.color).lineLimit(1)
                detail().font(.quiet).foregroundStyle(palette.ink3.color).lineLimit(1)
            }
            Spacer(minLength: 8)
            trailing()
        }
        .padding(.vertical, 9)
        .accessibilityElement(children: .contain)
    }
}

/// One question at a time, with typing and talking side by side.
private struct PromptCard: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var answer = ""
    @FocusState private var typing: Bool

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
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
                .background(palette.quietFill, in: field)
                if onboard.flow.capture != .stopped {
                    Button {
                        Task { await onboard.toggleMic() }
                    } label: {
                        Image(systemName: onboard.isMicOn ? "mic.fill" : "mic")
                            .font(.control)
                            .foregroundStyle(onboard.isMicOn ? palette.onControl.color : palette.ink.color)
                            .frame(width: Metric.controlHeight + 2, height: Metric.controlHeight + 2)
                            .background(onboard.isMicOn ? palette.control.color : palette.quietFill, in: .circle)
                    }
                    .buttonStyle(.plain)
                    .help(onboard.isMicOn ? "Stop listening" : "Talk instead")
                    .accessibilityLabel(onboard.isMicOn ? "Stop listening" : "Talk instead")
                    .disabled(onboard.isStartingMic || onboard.isStartingShare || onboard.isBusy)
                }
            }
            if onboard.prompt != nil {
                HStack {
                    Spacer()
                    IconButton(title: "Skip question", symbol: "forward.end", shortcut: "Esc") { onboard.skipPrompt() }
                        .keyboardShortcut(.cancelAction)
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
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        VStack(alignment: .leading, spacing: 10) {
            if onboard.brief.hasGuesses && onboard.proposal == nil {
                HStack(spacing: 5) {
                    Image(systemName: "info.circle")
                        .font(.metaIcon)
                        .accessibilityHidden(true)
                    Text("Unconfirmed guesses are left out.").font(.quiet)
                }
                .foregroundStyle(palette.ink3.color)
            }
            HStack(spacing: 8) {
                IconButton(title: "Discard draft", symbol: "trash") { Task { await model.discardOnboard() } }
                    .disabled(onboard.isBusy)
                Spacer()
                if onboard.flow.showsHUD {
                    Button("Stop and review") { Task { await onboard.stopAndReview() } }
                        .buttonStyle(PillButtonStyle(kind: .primary))
                        .disabled(onboard.isBusy)
                } else {
                    Button("Commit") { Task { await model.commitOnboard() } }
                        .buttonStyle(PillButtonStyle(kind: .primary))
                        .keyboardShortcut(.return, modifiers: .command)
                        .help("Commit (⌘↩)")
                        .disabled((!onboard.brief.canCommit && onboard.proposal == nil) || onboard.isBusy || onboard.isStartingShare || onboard.isStartingMic)
                }
            }
        }
    }
}

/// Something `/onboard` could not do, or left out: a sentence, a quiet second line, and at most
/// one thing to do about it. No amber, no alarm.
struct OnboardNoticeCard: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let notice: OnboardNotice
    var perform: (OnboardNotice.Action) -> Void = { _ in }
    var dismiss: (() -> Void)?

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let card = RoundedRectangle(cornerRadius: Metric.groupRadius, style: .continuous)
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: symbol)
                .font(.control)
                .foregroundStyle(palette.ink2.color)
                .frame(width: 16)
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
                    Button(action.label) { perform(action) }.buttonStyle(PillButtonStyle(compact: true)).padding(.top, 7)
                }
            }
            Spacer(minLength: 0)
            if let dismiss, notice != .paused {
                Button(action: dismiss) {
                    Image(systemName: "xmark")
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                        .frame(width: 24, height: 24)
                        .contentShape(.rect)
                        .accessibilityHidden(true)
                }
                .buttonStyle(.plain)
                .help("Dismiss")
                .accessibilityLabel("Dismiss")
            }
        }
        .padding(12)
        // Fills its row in a grid; the sidebar holds it to its own height.
        .frame(maxHeight: .infinity, alignment: .top)
        .background(palette.quietFill, in: card)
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
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @State var selection: BriefSentence.ID?

    var body: some View {
        Group {
            if isSnapshot {
                page.fixedSize(horizontal: false, vertical: true)
            } else {
                ScrollView {
                    page.frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
        .clipped()
    }

    private var page: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let brief = model.onboard.brief
        return VStack(alignment: .leading, spacing: 0) {
            Text(brief.title)
                .font(.readingTitle)
                .foregroundStyle(palette.ink.color)
                .accessibilityAddTraits(.isHeader)
            HStack(spacing: 10) {
                HStack(spacing: 5) {
                    Image(systemName: "doc.text")
                        .font(.metaIcon)
                        .accessibilityHidden(true)
                    Text("Local draft · review before saving")
                        .font(.rowTime)
                }
                .foregroundStyle(palette.ink3.color)

                Spacer(minLength: 8)

                if model.onboard.draft != nil && !model.onboard.isEnded {
                    QuietInlineActionButton(title: "Copy link", tooltip: "Continue this walkthrough in /onboard") {
                        model.copyWalkthroughLink()
                    } icon: {
                        Image(systemName: "link").font(.metaIcon).accessibilityHidden(true)
                    }
                }
                if (brief.canCommit || model.onboard.proposal != nil) && !model.onboard.isEnded {
                    QuietInlineActionButton(
                        title: "Copy brief",
                        tooltip: "Copy sanitized Task Brief Markdown"
                    ) {
                        model.copyTaskBrief(
                            title: brief.title,
                            markdown: model.onboard.handoffMarkdown
                        )
                    } icon: {
                        Image(systemName: "doc.on.doc")
                            .font(.metaIcon)
                            .accessibilityHidden(true)
                    }
                }
            }
            .padding(.top, 5)
            .padding(.bottom, 10)
            if let proposal = model.onboard.proposal {
                Text("Proposed brief").font(.dayHeader).foregroundStyle(palette.ink3.color).padding(.top, 16)
                Text(verbatim: proposal).font(.readingBody).textSelection(.enabled).padding(.top, 8)
            }
            if let review = model.onboard.review {
                Text("What you showed").font(.dayHeader).foregroundStyle(palette.ink3.color).padding(.top, 18)
                if review.steps.isEmpty {
                    Text("No steps were retained. You can still describe the task.").font(.readingBody).padding(.top, 8)
                }
                ForEach(review.steps) { step in
                    VStack(alignment: .leading, spacing: 5) {
                        Text(verbatim: step.observation).font(.controlStrong).foregroundStyle(palette.ink.color)
                        if !step.visible.isEmpty {
                            Text(verbatim: step.beforeFrame == nil ? "On screen · " + step.visible : "New on screen · " + step.visible)
                                .font(.control).foregroundStyle(palette.ink2.color)
                        }
                        if !step.spoken.isEmpty {
                            Text(verbatim: "“" + step.spoken + "”").font(.readingBody).foregroundStyle(palette.ink2.color)
                        }
                    }
                    .padding(.vertical, 10)
                    .textSelection(.enabled)
                }
            } else if brief.sentences.isEmpty && brief.evidence.isEmpty && !model.onboard.isEnded && model.onboard.flow.capture != .stopped {
                VStack(spacing: 10) {
                    DreamyOrb(phase: model.onboard.flow.phase, diameter: 74, stillImage: !model.onboard.flow.showsHUD)
                        .accessibilityHidden(true)
                        .shadow(color: OrbPalette.dreamyBlue.core.color.opacity(0.18), radius: 16, y: 7)
                        .padding(.bottom, 8)
                    Text(model.onboard.flow.showsHUD ? "Your walkthrough" : "Show how it works")
                        .font(.sheetTitle).foregroundStyle(palette.ink.color)
                    Text(model.onboard.flow.showsHUD
                        ? "Use the floating orb to add a note, pause or stop. Your steps will appear here for review."
                        : "Share a window and walk through the task. Fatfish connects your clicks with what changes on screen and what you say.")
                        .font(.readingBody).foregroundStyle(palette.ink2.color)
                        .multilineTextAlignment(.center).lineSpacing(3)
                        .frame(maxWidth: 350)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity)
                .padding(.top, 86)
            }
            ForEach(TaskBrief.Section.allCases, id: \.self) { section in
                if !brief.sentences(in: section).isEmpty {
                    BriefSection(section: section, sentences: brief.sentences(in: section), selection: $selection)
                }
            }
            if !brief.evidence.isEmpty && (model.onboard.flow.showsHUD || model.onboard.review != nil) {
                Text("Evidence").font(.dayHeader).foregroundStyle(palette.ink3.color).padding(.top, 26).padding(.bottom, 9)
                EvidenceFilmstrip()
                    .disabled(model.onboard.isBusy || model.onboard.proposal != nil)
            }
        }
        .padding(.horizontal, Metric.readingInset)
        .padding(.top, 26)
        .padding(.bottom, Metric.readingInset)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// One section of the brief as prose. A confirmed sentence is in full ink. A guess is quieter,
/// with a dotted underline. A redacted one is struck through. Clicking a sentence opens what can
/// be done with it, and where it came from.
private struct BriefSection: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let section: TaskBrief.Section
    let sentences: [BriefSentence]
    @Binding var selection: BriefSentence.ID?

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: 6) {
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
                    SentenceActions(sentence: selected) { selection = nil }.padding(.top, 6)
                }
            }
        }
        .padding(.top, 20)
    }

    private func prose(_ palette: AppPalette) -> AttributedString {
        sentences.reduce(into: AttributedString()) { prose, sentence in
            var run = AttributedString(sentence.text)
            switch sentence.state {
            case .confirmed:
                run.foregroundColor = palette.ink.color
            case .inferred:
                run.foregroundColor = palette.ink2.color
                run.underlineStyle = Text.LineStyle(pattern: .dot, color: palette.ink3.color.opacity(0.75))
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
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    let sentence: BriefSentence
    let done: () -> Void
    @State private var draft: String?
    @FocusState private var editing: Bool

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        let box = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        // Concentric with the 24 pt pills it holds, 5 pt in.
        let tray = RoundedRectangle(cornerRadius: Metric.compactControlHeight / 2 + 5, style: .continuous)
        VStack(alignment: .leading, spacing: 6) {
            if let text = draft, !isSnapshot {
                TextField("Rewrite it", text: Binding(get: { text }, set: { draft = $0 }), axis: .vertical)
                    .textFieldStyle(.plain)
                    .font(.readingBody)
                    .lineLimit(1...5)
                    .focused($editing)
                    .onSubmit(save)
                    .onExitCommand { draft = nil }
                    .onAppear { editing = true }
                    .padding(8)
                    .background(palette.canvas.color, in: box)
            }
            HStack(spacing: 4) {
                if draft != nil {
                    Button("Save", action: save).buttonStyle(PillButtonStyle(kind: .primary, compact: true))
                    Button("Cancel") { draft = nil }.buttonStyle(PillButtonStyle(compact: true))
                } else {
                    if sentence.state == .inferred {
                        Button("Confirm") { act { onboard.confirm(sentence.id) } }.buttonStyle(PillButtonStyle(kind: .primary, compact: true))
                    }
                    IconButton(title: "Edit", symbol: "pencil") { draft = sentence.text }
                    if sentence.state != .redacted {
                        IconButton(title: "Redact", symbol: "eye.slash") { act { onboard.redact(sentence.id) } }
                    }
                }
                Spacer(minLength: 8)
                HStack(spacing: 4) {
                    Image(systemName: onboard.brief.frame(sentence.evidence) != nil ? "macwindow" : "quote.bubble")
                        .font(.metaIcon)
                        .accessibilityHidden(true)
                    Text(provenance(onboard.brief)).font(.quiet).lineLimit(1)
                }
                .foregroundStyle(palette.ink3.color)
                .padding(.trailing, 7)
            }
        }
        .padding(5)
        .background(palette.surface.color, in: tray)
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
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let frame: EvidenceFrame
    @State private var hovered = false
    @FocusState private var focused: Bool

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        let card = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        let revealed = hovered || focused
        VStack(alignment: .leading, spacing: 5) {
            picture(palette)
                .frame(width: Metric.evidence.width, height: Metric.evidence.height)
                .clipShape(card)
                .overlay {
                    card.strokeBorder(
                        revealed ? palette.ink3.color.opacity(0.5) : palette.line.color,
                        lineWidth: Metric.hairline(contrast: contrast))
                }
                // The tools are always laid out, so keyboard and VoiceOver reach them; the pointer
                // or focus only shows them. They sit left of the pin when there is one.
                .overlay(alignment: .topTrailing) {
                    HStack(spacing: 3) {
                        if !frame.isPinned { tool("pin", "Keep this frame") { onboard.pin(frame.id) } }
                        tool("xmark", "Remove this frame") { onboard.remove(frame.id) }
                    }
                    .opacity(revealed ? 1 : 0)
                    .allowsHitTesting(revealed)
                    .animation(reduceMotion ? nil : Motion.quick, value: revealed)
                    .padding(.top, 5)
                    .padding(.trailing, frame.isPinned ? 28 : 5)
                }
                .overlay(alignment: .topTrailing) {
                    if frame.isPinned { badge("pin.fill").padding(5) }
                }
            Text(frame.app).font(.quiet).foregroundStyle(palette.ink3.color).lineLimit(1)
        }
        .frame(width: Metric.evidence.width, alignment: .leading)
        .contentShape(.rect)
        .onHover { hovered = $0 }
        .focusable()
        .focused($focused)
        .onKeyPress(.delete) {
            onboard.remove(frame.id)
            return .handled
        }
        .contextMenu {
            if !frame.isPinned { Button("Keep this frame") { onboard.pin(frame.id) } }
            Button("Remove this frame", role: .destructive) { onboard.remove(frame.id) }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Keyframe, \(frame.provenance)")
        .accessibilityValue(frame.isPinned ? "Pinned" : "")
        .accessibilityActions {
            if !frame.isPinned { Button("Keep this frame") { onboard.pin(frame.id) } }
            Button("Remove this frame") { onboard.remove(frame.id) }
        }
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
        Button(action: action) { badge(symbol) }
            .buttonStyle(.plain)
            .help(name)
            .accessibilityLabel(name)
    }

    private func badge(_ symbol: String) -> some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        return Image(systemName: symbol)
            .font(.badge)
            .foregroundStyle(palette.ink.color)
            .frame(width: 20, height: 20)
            .background(palette.elevated.color.opacity(0.92), in: .circle)
            .accessibilityHidden(true)
    }
}
