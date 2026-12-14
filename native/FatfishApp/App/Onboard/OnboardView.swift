import AppKit
import FatfishCore
import SwiftUI

/// `/onboard` in the window, where the timeline was: a calm, solid surface. On the left, the
/// interview: what is shared, one question at a time, and the one thing to do next. On the right,
/// the brief as it grows, what was shown, and the keyframes behind it.
///
/// Return adds what was typed and never starts capture. Esc skips a question while nothing is
/// typed, closes an open sentence, or cancels its edit. ⌘↩ commits, ⌘. stops and reviews, ⇧⌘C
/// copies the brief and ⇧⌘L its link.
struct OnboardView: View {
    @Environment(AppModel.self) private var model
    @State private var plate: OnboardViewState?
    let presented: Bool

    /// `selection` opens one sentence, as a plate does to show what a click gives.
    init(selection: BriefSentence.ID? = nil, presented: Bool = true) {
        self.presented = presented
        _plate = State(initialValue: selection.map { OnboardViewState(selection: $0) })
    }

    var body: some View {
        @Bindable var workspace = model.onboard.workspace
        HStack(spacing: 0) {
            if presented {
                ConversationColumn()
                    .id(model.onboard.sessionGeneration)
                    .frame(width: Metric.timelineWidth)
                    .background { WindowBackdrop(surface: .sidebar).ignoresSafeArea() }
            }
            OnboardBriefColumn(presented: presented)
                .background { WindowBackdrop(surface: .canvas).ignoresSafeArea() }
        }
        .environment(plate ?? model.onboard.workspace)
        .sheet(isPresented: $workspace.showsChatGPT) {
            InterviewAssistantSheet(onboard: model.onboard)
        }
    }
}

/// What the window holds for the person while they work, and nothing the model needs: what they
/// are typing, which sentence is open, and which of their own clicks is still under way. It sits
/// above both columns, so nothing typed is lost when a column is rebuilt.
@Observable
final class OnboardViewState {
    enum Share {
        case front, choose
    }

    enum Action {
        case review, commit, discard
    }

    struct Edit: Equatable {
        let id: BriefSentence.ID
        var text: String
    }

    struct StepNote {
        var section = TaskBrief.Section.doneWhen
        var text = ""
    }

    var stepNotes: [String: StepNote] = [:]
    var selectedStep: String?
    var editingStep: String?
    var hasStepNotes: Bool { stepNotes.values.contains { !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } }

    /// Removing a frame can change the set of reviewed steps. Preserve any
    /// unfinished text without silently attaching it to a different picture.
    func reconcileNotes(with review: WalkthroughReview) {
        let retained = Set(review.steps.map(\.id))
        recoverStepNotes(except: retained)
    }

    func recoverStepNotes(except retained: Set<String> = []) {
        for id in stepNotes.keys.sorted() where !retained.contains(id) {
            guard let note = stepNotes.removeValue(forKey: id), !note.text.isEmpty else { continue }
            answering = nil
            answer += (answer.isEmpty ? "" : "\n") + note.text
        }
        if let editingStep, !retained.contains(editingStep) { self.editingStep = nil }
        if let selectedStep, !retained.contains(selectedStep) { self.selectedStep = nil }
    }

    var answer = ""
    var showsChatGPT = false
    /// The question showing when the person began to type. Another one showing now means the
    /// question changed under them, and they are told.
    var answering: OnboardPrompt?

    func updateAnswer(_ text: String, prompt: OnboardPrompt?) {
        let beganEmpty = !hasUnsentAnswer
        answer = text
        if !hasUnsentAnswer { answering = nil }
        else if beganEmpty { answering = prompt }
    }
    var orbNote = ""
    var orbQuestion: OnboardPrompt?
    private(set) var orbEvidence: EvidenceFrame.ID?

    func updateOrbNote(_ text: String, prompt: OnboardPrompt?, evidence: EvidenceFrame.ID? = nil) {
        if orbNote.isEmpty {
            orbQuestion = prompt?.isOrbQuestion == true ? prompt : nil
            orbEvidence = orbQuestion == nil ? evidence : nil
        }
        orbNote = text
        if text.isEmpty { orbQuestion = nil; orbEvidence = nil }
    }

    /// Done normally submits the note. An external stop or an invalid note can
    /// close the HUD first. Keep its words for the person, separate from saved turns.
    func recoverOrbNote() {
        let text = orbNote.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.isEmpty {
            answering = hasUnsentAnswer ? nil : orbQuestion
            answer += (answer.isEmpty ? "" : "\n") + text
        }
        updateOrbNote("", prompt: nil)
    }

    var selection: BriefSentence.ID?
    /// The open sentence was reached through "Check guesses": settling it moves on to the next.
    var isCheckingGuesses = false
    var edit: Edit?
    var share: Share?
    var action: Action?
    var confirmsDiscard = false
    var confirmsUnsent = false

    init(selection: BriefSentence.ID? = nil) {
        self.selection = selection
    }

    var hasUnsentAnswer: Bool { !answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    /// Adds what was typed to the brief, under the question showing. What the model does not take,
    /// while fatfish is busy or the draft has ended, stays in the field.
    func submitAnswer(to onboard: OnboardModel) {
        let text = answer.trimmingCharacters(in: .whitespacesAndNewlines)
        let section = answering?.section ?? .notes
        guard !text.isEmpty, onboard.submit(text, respondingTo: answering) else { return }
        answer = ""
        answering = nil
        AccessibilityNotification.Announcement("Added under \(section.rawValue)").post()
    }

    /// Opens the first guess, and lets settling it move on to the next.
    func checkGuesses(in brief: TaskBrief) {
        guard let first = brief.sentences.first(where: { $0.state == .inferred }) else { return }
        edit = nil
        selection = first.id
        isCheckingGuesses = true
    }

    func closeSentence() {
        selection = nil
        edit = nil
        isCheckingGuesses = false
    }

}

/// The interview's measures, beside the app's own tokens.
enum OnboardLayout {
    /// The interview column's side margin: a row's inset in from the window's gutter.
    static let sideInset = Metric.gutter + Metric.rowInset
    /// The tallest a question grows before it scrolls inside the composer.
    static let questionCap: CGFloat = 112
    /// A question longer than this reads as prose, not as a heading.
    static let longQuestion = 140
    /// A comfortable measure for the brief's 13 pt prose.
    static let measure: CGFloat = 640
    /// One turn of the busy arc.
    static let spin = Animation.linear(duration: 0.9).repeatForever(autoreverses: false)
}

extension OnboardNotice {
    /// What `OnboardModel.markFinishedFromTerminal` leaves: an ending, carried as a failure.
    static let finishedOutsideApp = OnboardNotice.failed("Finished in terminal")
}

// MARK: Conversation

private struct ConversationColumn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The context above the composer runs on below the fold: a hairline says so.
    @State private var moreBelow = false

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
                Spacer(minLength: 4)
                if onboard.canAskChatGPT {
                    Button("Ask ChatGPT…") { onboard.workspace.showsChatGPT = true }
                        .buttonStyle(QuietTextButtonStyle())
                        .help(onboard.review?.steps.isEmpty == false
                            ? "Review what to share about the selected step"
                            : "Review what to share for one follow-up question")
                }
            }
            .padding(.horizontal, OnboardLayout.sideInset)
            .padding(.top, 22)
            .padding(.bottom, 16)
            context
            if onboard.isEnded {
                Button("Done") { model.closeOnboard() }
                    .buttonStyle(PillButtonStyle(kind: .primary))
                    .keyboardShortcut(.defaultAction)
                    .help("Back to your timeline (↩)")
                    .frame(maxWidth: .infinity, alignment: .trailing)
                    .padding(.horizontal, OnboardLayout.sideInset)
                    .padding(.vertical, OnboardLayout.sideInset)
            } else {
                Composer()
                Footer()
            }
        }
        .onChange(of: onboard.notice) { _, notice in
            if let notice, notice != .paused { AccessibilityNotification.Announcement(notice.title).post() }
        }
    }

    /// Scrolls on its own, so the question and the next step always keep their place at the bottom.
    @ViewBuilder private var context: some View {
        if isSnapshot {
            contextStack.frame(minHeight: 0, maxHeight: .infinity, alignment: .top).clipped()
        } else {
            ScrollView { contextStack }
                .scrollIndicators(.automatic)
                .onScrollGeometryChange(for: Bool.self) { geometry in
                    geometry.visibleRect.maxY < geometry.contentSize.height - 1
                } action: { _, more in
                    moreBelow = more
                }
                .mask {
                    VStack(spacing: 0) {
                        Rectangle()
                        if moreBelow {
                            LinearGradient(colors: [.primary, .clear], startPoint: .top, endPoint: .bottom)
                                .frame(height: 14)
                        }
                    }
                }
        }
    }

    private var contextStack: some View {
        let onboard = model.onboard
        return VStack(alignment: .leading, spacing: 18) {
            // Paused is said on the capture row itself.
            if let notice = onboard.notice, notice != .paused {
                OnboardNoticeCard(notice: notice, perform: onboard.perform, dismiss: onboard.dismissNotice)
                    .fixedSize(horizontal: false, vertical: true)
                    .transition(.opacity)
            }
            if !onboard.isEnded && !onboard.isLocalCopy {
                SidebarGroup(title: "Walkthrough", note: walkthroughNote(onboard.flow.capture)) {
                    CaptureControls()
                }
                if !onboard.suggestions.isEmpty, onboard.flow.capture == .waiting {
                    RelatedWorkPicker(suggestions: onboard.suggestions)
                }
                if !onboard.recentWork.isEmpty, onboard.flow.capture != .stopped {
                    SidebarGroup(title: "Recent work", note: "Click a moment to add it to the brief.") {
                        if isSnapshot {
                            recentRows(onboard, count: onboard.suggestions.isEmpty ? 4 : 2)
                        } else {
                            LazyVStack(alignment: .leading, spacing: 3) {
                                recentRows(onboard, count: 12)
                            }
                        }
                    }
                }
            }
        }
        .padding(.horizontal, OnboardLayout.sideInset)
        .padding(.bottom, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .animation(reduceMotion ? Motion.reduced : Motion.quick, value: onboard.notice)
    }

    private func recentRows(_ onboard: OnboardModel, count: Int) -> some View {
        ForEach(onboard.recentWork.prefix(count)) { moment in
            RecentMomentSeedRow(
                moment: moment,
                isAttached: onboard.attachedRecentIDs.contains(moment.id),
                disabled: onboard.isBusy
            ) {
                onboard.attachRecentMoment(moment)
            }
        }
    }

    private func walkthroughNote(_ capture: OnboardFlow.Capture) -> String? {
        switch capture {
        case .waiting: "Share a window to show the steps. You can also just type."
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
        .help(isAttached ? "\(moment.title) is in the brief" : "Add “\(moment.title)” to the brief")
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
                Text(note)
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 2)
            }
        }
    }
}

/// Before anything is shared: the one window in front, or the system's picker. After: what is
/// being captured, and the pause. Each control says when it is under way.
private struct CaptureControls: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        switch onboard.flow.capture {
        case .waiting:
            ShareChoices(isPrimary: true)
        case .running, .paused:
            let paused = onboard.flow.capture == .paused
            CaptureRow(mark: liveMark, title: onboard.sharing ?? "Microphone") {
                HStack(spacing: 5) {
                    // Lime: capture is live.
                    if paused { Image(systemName: "pause.fill").imageScale(.small) } else { StatusDot(color: palette.live) }
                    Text(liveDetail(paused: paused))
                }
            } trailing: {
                IconButton(title: paused ? "Resume" : "Pause", symbol: paused ? "play.fill" : "pause.fill") { onboard.togglePause() }
                    .disabled(onboard.isBusy)
            }
            if onboard.sharing == nil && !paused {
                Text("Show your screen too")
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .padding(.top, 6)
                ShareChoices(isPrimary: false)
            }
        case .stopped:
            CaptureRow(mark: .symbol("stop"), title: "Capture stopped") {
                Text("Nothing more is captured.")
            } trailing: {
                EmptyView()
            }
        }
    }

    private var liveMark: ItemIcon.Mark {
        let onboard = model.onboard
        guard let sharing = onboard.sharing else { return .symbol("mic") }
        if let target = onboard.shareTarget, target.name == sharing { return .app(sharing, bundleID: target.bundleID) }
        return .symbol("square.on.square")
    }

    private func liveDetail(paused: Bool) -> String {
        let onboard = model.onboard
        if paused { return "Paused. Nothing is captured." }
        if onboard.sharing == nil { return "Listening" }
        return onboard.isMicOn ? "Capturing and listening" : "Capturing"
    }
}

/// The window in front, shared on a click and never on a key, and the system's picker for anything else.
private struct ShareChoices: View {
    @Environment(AppModel.self) private var model
    @Environment(OnboardViewState.self) private var state
    /// Before capture this is the surface's one primary action. Beside a live microphone it is not.
    let isPrimary: Bool

    var body: some View {
        let onboard = model.onboard
        let locked = onboard.isBusy || onboard.isStartingShare || onboard.isStartingMic || state.share != nil
        if let target = onboard.shareTarget {
            CaptureRow(mark: .app(target.name, bundleID: target.bundleID), title: target.name) {
                Text(frontDetail)
            } trailing: {
                Button { share(.front) } label: {
                    OnboardBusyLabel(title: "Share", busyTitle: "Sharing", isBusy: state.share == .front)
                }
                .buttonStyle(PillButtonStyle(kind: isPrimary ? .primary : .quiet, compact: true))
                .disabled(locked)
                .help("Share only this window of \(target.name)")
                .accessibilityLabel("Share \(target.name)")
            }
        }
        CaptureRow(mark: .symbol("square.on.square"), title: "Other apps") {
            Text(state.share == .choose ? "Choose in the system picker" : "Pick apps or windows")
        } trailing: {
            Button { share(.choose) } label: {
                OnboardBusyLabel(title: "Choose…", busyTitle: "Choosing", isBusy: state.share == .choose)
            }
            .buttonStyle(PillButtonStyle(compact: true))
            .disabled(locked)
            .help("Open the system picker to choose apps for this walkthrough")
            .accessibilityLabel("Choose apps")
        }
    }

    private var frontDetail: String {
        if state.share == .front { return "Starting…" }
        if model.onboard.notice == .accessibilityMissing { return "Needs Accessibility first" }
        return "The window in front"
    }

    private func share(_ kind: OnboardViewState.Share) {
        state.share = kind
        Task {
            switch kind {
            case .front: await model.onboard.shareFrontWindow()
            case .choose: await model.onboard.chooseApps()
            }
            state.share = nil
        }
    }
}

/// An icon, a title over one quiet line, and at most one control at the end.
private struct CaptureRow<Detail: View, Trailing: View>: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let mark: ItemIcon.Mark
    let title: String
    @ViewBuilder let detail: Detail
    @ViewBuilder let trailing: Trailing

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        HStack(spacing: 10) {
            ItemIcon(mark: mark)
            VStack(alignment: .leading, spacing: 1) {
                Text(title)
                    .font(.controlStrong)
                    .foregroundStyle(palette.ink.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                detail
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .lineLimit(1)
            }
            Spacer(minLength: 8)
            trailing
        }
        .padding(.vertical, 7)
        .accessibilityElement(children: .contain)
    }
}

/// One question at a time, typing and talking side by side. Return adds the answer and does
/// nothing else; a question that changes while the person types is said, not hidden.
private struct Composer: View {
    @Environment(AppModel.self) private var model
    @Environment(OnboardViewState.self) private var state
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @FocusState private var focused: Bool

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        let prompt = state.hasUnsentAnswer ? state.answering : onboard.prompt
        let answer = Binding(get: { state.answer }, set: { state.updateAnswer($0, prompt: onboard.prompt) })
        VStack(alignment: .leading, spacing: 8) {
            if let origin = origin(of: prompt) {
                Label(origin.title, systemImage: origin.symbol)
                    .labelStyle(.titleAndIcon)
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .transition(.opacity)
            }
            question(prompt, palette: palette)
            if let seq = prompt?.frameSeq, let review = onboard.review {
                WalkthroughReference(review: review, sequence: seq, label: prompt?.turnSeq == nil ? "This step" : "Your agent’s reference")
            }
            HStack(alignment: .bottom, spacing: 8) {
                field(prompt, answer: answer, palette: palette)
                mic(palette)
            }
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                caption(prompt, palette: palette)
                Spacer(minLength: 8)
                if prompt != nil {
                    Button("Skip") { if let prompt { skip(prompt) } }
                        .buttonStyle(QuietTextButtonStyle())
                        .keyboardShortcut(canSkipWithEscape ? KeyboardShortcut.cancelAction : nil)
                        .help(canSkipWithEscape ? "Skip this question (Esc)" : "Skip this question")
                        .accessibilityLabel("Skip question")
                }
            }
            .frame(minHeight: Metric.compactControlHeight)
        }
        .padding(.horizontal, OnboardLayout.sideInset)
        .padding(.top, 14)
        .animation(reduceMotion ? Motion.reduced : Motion.quick, value: prompt?.id)
        .task { focused = true }
        .onChange(of: onboard.flow.capture) { _, capture in
            // Once something is shared, the keyboard belongs to the answer, unless a sentence is being rewritten.
            if capture != .waiting && state.edit == nil { focused = true }
        }
        .onChange(of: prompt?.id) {
            if let asked = model.onboard.prompt, asked.isOrbQuestion {
                AccessibilityNotification.Announcement(asked.text).post()
            }
        }
    }

    /// Esc skips only from this field, and only when it cannot mean anything else: nothing typed,
    /// no sentence open. Anywhere else Esc belongs to the field or tray that has it.
    private var canSkipWithEscape: Bool {
        focused && !state.hasUnsentAnswer && state.selection == nil && state.edit == nil
    }

    private func origin(of prompt: OnboardPrompt?) -> (title: String, symbol: String)? {
        guard let prompt else { return nil }
        if prompt.isChatGPTQuestion { return ("ChatGPT asks", "bubble.left") }
        if prompt.id.hasPrefix("turn-") { return ("Your agent asks", "bubble.left") }
        if prompt.frameSeq != nil { return ("About this step", "rectangle.on.rectangle") }
        return nil
    }

    /// The question is the column's heading. A long one, as an agent may ask, reads as prose and
    /// scrolls in place rather than pushing the field away.
    @ViewBuilder private func question(_ prompt: OnboardPrompt?, palette: AppPalette) -> some View {
        let text = prompt?.text ?? "Anything to add?"
        let isLong = text.count > OnboardLayout.longQuestion
        let words = Text(verbatim: text)
            .font(isLong ? .readingBody : .sheetTitle)
            .foregroundStyle(palette.ink.color)
            .lineSpacing(isLong ? Metric.bodyLineSpacing : 1)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isHeader)
        Group {
            if isSnapshot {
                words.lineLimit(6)
            } else {
                ViewThatFits(in: .vertical) {
                    words
                    ScrollView { words.padding(.trailing, 8) }
                        .frame(height: OnboardLayout.questionCap)
                }
                .frame(maxHeight: OnboardLayout.questionCap)
                .modifier(SelectableText())
            }
        }
        .id(prompt?.id ?? "note")
        .transition(reduceMotion ? .opacity : .opacity.combined(with: .offset(y: 4)))
    }

    private func field(_ prompt: OnboardPrompt?, answer: Binding<String>, palette: AppPalette) -> some View {
        let onboard = model.onboard
        let shape = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        let ready = state.hasUnsentAnswer && !onboard.isBusy
        let placeholder = onboard.isMicOn ? "Talk, or type" : prompt == nil ? "Add a note" : "Type an answer"
        return HStack(alignment: .bottom, spacing: 6) {
            Group {
                // ImageRenderer cannot draw an AppKit text field, so a plate shows its placeholder.
                if isSnapshot {
                    Text(placeholder)
                        .foregroundStyle(palette.ink3.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    TextField(placeholder, text: answer, axis: .vertical)
                        .textFieldStyle(.plain)
                        .lineLimit(1...6)
                        .focused($focused)
                        .onSubmit(send)
                        .accessibilityLabel(prompt?.text ?? "Note")
                        .accessibilityHint("Return adds it to the brief. Option-Return starts a new line.")
                }
            }
            .font(.control)
            .padding(.vertical, 7)
            Button(action: send) {
                Image(systemName: "arrow.up")
                    .font(.compactControl)
                    .foregroundStyle(ready ? palette.onControl.color : palette.ink3.color)
                    .frame(width: 22, height: 22)
                    .background(ready ? palette.control.color : Color.clear, in: .circle)
                    .contentShape(.circle)
            }
            .buttonStyle(.plain)
            .disabled(!ready)
            .padding(.bottom, 4)
            .help("Add to the brief (↩)")
            .accessibilityLabel("Add to brief")
        }
        .padding(.leading, 10)
        .padding(.trailing, 4)
        .background(palette.quietFill, in: shape)
        .overlay {
            shape.strokeBorder(focused ? palette.border.color : Color.clear, lineWidth: Metric.hairline(contrast: contrast))
                .allowsHitTesting(false)
        }
    }

    /// Talking is a capture of its own: the orb and the screen's edge come on with it. The first
    /// click is the only place macOS is asked for the microphone.
    @ViewBuilder private func mic(_ palette: AppPalette) -> some View {
        let onboard = model.onboard
        if onboard.flow.capture != .stopped {
            let muted = onboard.notice == .textOnly && !onboard.isMicOn
            Button {
                Task { await onboard.toggleMic() }
            } label: {
                Group {
                    if onboard.isStartingMic {
                        OnboardBusyIndicator()
                    } else {
                        Image(systemName: onboard.isMicOn ? "mic.fill" : muted ? "mic.slash" : "mic")
                    }
                }
                .font(.control)
                .foregroundStyle(onboard.isMicOn ? palette.onControl.color : palette.ink.color)
                .frame(width: Metric.controlHeight + 2, height: Metric.controlHeight + 2)
                .background(onboard.isMicOn ? palette.control.color : palette.quietFill, in: .circle)
                .contentShape(.circle)
            }
            .buttonStyle(.plain)
            .disabled(onboard.isStartingMic || onboard.isStartingShare || onboard.isBusy || state.share != nil)
            .help(onboard.isMicOn ? "Stop listening" : muted ? "The microphone is off for fatfish" : "Talk instead. The orb shows while fatfish listens.")
            .accessibilityLabel(onboard.isMicOn ? "Stop listening" : "Talk instead")
            .accessibilityValue(onboard.isStartingMic ? "Starting" : onboard.isMicOn ? "Listening" : "")
        }
    }

    /// Only while something is typed: where Return puts it, or why it cannot yet.
    @ViewBuilder private func caption(_ prompt: OnboardPrompt?, palette: AppPalette) -> some View {
        if state.hasUnsentAnswer {
            let section = Text(verbatim: (state.answering?.section ?? .notes).rawValue).fontWeight(.medium)
            let changed = state.answering != model.onboard.prompt
            Group {
                if model.onboard.isBusy {
                    Text("One moment. Your answer stays here.")
                } else if changed {
                    Text("Another question is waiting. Return adds this under \(section).")
                } else {
                    Text("Return adds it under \(section).")
                }
            }
            .font(.quiet)
            .foregroundStyle(changed ? palette.ink2.color : palette.ink3.color)
            .fixedSize(horizontal: false, vertical: true)
            .transition(.opacity)
        }
    }

    private func send() {
        state.submitAnswer(to: model.onboard)
    }

    private func skip(_ prompt: OnboardPrompt) {
        model.onboard.skipPrompt(prompt.id)
        // Keep any typed words as an independent note. Never bind them to an unseen question.
        state.answering = nil
    }
}

/// What may happen to the draft: one quiet line about what committing keeps, discarding on the
/// left, and the surface's one primary action on the right.
private struct Footer: View {
    @Environment(AppModel.self) private var model
    @Environment(OnboardViewState.self) private var state
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        @Bindable var workspace = state
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        let hint = guidance
        VStack(alignment: .leading, spacing: 10) {
            if let hint {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Image(systemName: hint.symbol)
                        .font(.metaIcon)
                        .accessibilityHidden(true)
                    Text(hint.text)
                        .font(.quiet)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .foregroundStyle(palette.ink3.color)
                .transition(.opacity)
            }
            HStack(spacing: 8) {
                Button(action: requestDiscard) {
                    OnboardBusyLabel(
                        title: onboard.isLocalCopy ? "Close…" : (needsDiscardConfirmation ? "Discard…" : "Discard"),
                        busyTitle: "Discarding",
                        isBusy: state.action == .discard)
                }
                .buttonStyle(PillButtonStyle())
                .disabled(onboard.isBusy)
                .help("Drop this draft. Your journal stays unchanged.")
                .confirmationDialog(onboard.isLocalCopy ? "Close this local copy?" : "Discard this draft?", isPresented: $workspace.confirmsDiscard, titleVisibility: .visible) {
                    Button(onboard.isLocalCopy ? "Close Local Copy" : "Discard Draft", role: .destructive, action: discard)
                    Button("Cancel", role: .cancel) {}
                } message: {
                    Text(onboard.isLocalCopy ? "The text in this window will be lost." : "Recording will stop. You can still keep the draft and its pictures.")
                }
                Spacer(minLength: 8)
                if !onboard.isLocalCopy { primary(unsent: $workspace.confirmsUnsent) }
            }
        }
        .padding(.horizontal, OnboardLayout.sideInset)
        .padding(.top, 16)
        .padding(.bottom, OnboardLayout.sideInset)
        .animation(reduceMotion ? Motion.reduced : Motion.quick, value: hint?.text)
    }

    /// Capturing: stop and review. A written interview with nothing captured: review the answers,
    /// which ends it. Reviewing: commit.
    @ViewBuilder private func primary(unsent: Binding<Bool>) -> some View {
        let onboard = model.onboard
        // An open edit owns the keyboard until it is saved or cancelled.
        let commandReturn = state.edit == nil && state.editingStep == nil ? KeyboardShortcut(.return, modifiers: .command) : nil
        let held = onboard.isBusy || onboard.isStartingShare || onboard.isStartingMic || state.edit != nil || state.hasStepNotes
        if onboard.flow.showsHUD {
            Button(action: review) {
                OnboardBusyLabel(title: "Stop and review", busyTitle: "Stopping", isBusy: state.action == .review)
            }
            .buttonStyle(PillButtonStyle(kind: .primary))
            .keyboardShortcut(".", modifiers: .command)
            .disabled(onboard.isBusy)
            .help("Stop capture and review what you showed (⌘.)")
        } else if onboard.flow.capture == .waiting && onboard.proposal == nil {
            let ready = onboard.brief.canCommit
            Button { reviewAnswers() } label: {
                OnboardBusyLabel(title: "Review answers", busyTitle: "Finishing", isBusy: onboard.isBusy && state.action == .review)
            }
            .buttonStyle(PillButtonStyle(kind: ready ? .primary : .quiet))
            .keyboardShortcut(commandReturn)
            .disabled(!ready || held)
            .help("End the interview and review the brief before saving (⌘↩)")
            .confirmationDialog("Add your answer first?", isPresented: unsent, titleVisibility: .visible) {
                Button("Add to Brief") { state.submitAnswer(to: model.onboard) }
                Button("Review Without It") { reviewAnswers(checkingUnsent: false) }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("What you typed isn’t in the brief yet. Reviewing ends the interview without it.")
            }
        } else {
            let ready = (onboard.brief.canCommit || onboard.proposal != nil) && !reviewMissing
            Button { commit() } label: {
                OnboardBusyLabel(title: "Save brief…", busyTitle: busyTitle, isBusy: onboard.isBusy && state.action != .discard)
            }
            .buttonStyle(PillButtonStyle(kind: ready ? .primary : .quiet))
            .keyboardShortcut(commandReturn)
            .disabled(!ready || held)
            .help("Review the exact brief and picture count before saving (⌘↩)")
            .confirmationDialog("Add your answer first?", isPresented: unsent, titleVisibility: .visible) {
                Button("Add to Brief") { state.submitAnswer(to: model.onboard) }
                Button("Save Without It") { commit(checkingUnsent: false) }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("What you typed isn’t in the brief yet, so saving now would leave it out.")
            }
        }
    }

    /// Capture has stopped, but its review did not load: committing waits for it.
    private var reviewMissing: Bool {
        let onboard = model.onboard
        return onboard.flow.capture == .stopped && onboard.review == nil
    }

    /// The one line that explains what the primary action will do, or why it cannot yet.
    private var guidance: (symbol: String, text: String)? {
        let onboard = model.onboard
        if onboard.isLocalCopy { return ("doc.on.doc", "Copy your brief before closing this window.") }
        if state.hasStepNotes { return ("pencil", "Add or cancel your unfinished step notes first.") }
        if state.edit != nil { return ("pencil", "Save or cancel your edit first.") }
        if onboard.flow.showsHUD { return ("record.circle", "Recording stays in a temporary local draft.") }
        if onboard.proposal != nil { return ("doc.text", "Review the proposed brief before saving.") }
        if onboard.flow.capture == .waiting {
            return onboard.brief.canCommit
                ? ("info.circle", "Reviewing ends the interview. To show the steps, share a window first.")
                : ("info.circle", "Answer a question to start the brief.")
        }
        if reviewMissing && !onboard.isBusy { return ("exclamationmark.circle", "The review didn’t load. Try again on the right.") }
        let guesses = onboard.brief.sentences.filter { $0.state == .inferred }.count
        if guesses == 1 { return ("info.circle", "One guess isn’t confirmed, so it is left out.") }
        if guesses > 1 { return ("info.circle", "\(guesses) guesses aren’t confirmed, so they are left out.") }
        if !onboard.brief.canCommit && onboard.proposal == nil {
            return ("info.circle", "Answer a question or confirm a guess to save.")
        }
        return ("lock", "Save to your encrypted journal. The link will still work.")
    }

    private var busyTitle: String {
        if state.action == .commit { return "Preparing" }
        return reviewMissing ? "Preparing" : "Updating"
    }

    /// Nothing to lose, nothing to ask.
    private var needsDiscardConfirmation: Bool { model.onboard.hasDraft || state.hasUnsentAnswer }

    private func requestDiscard() {
        if (model.onboard.isLocalCopy && needsDiscardConfirmation) || model.onboard.flow.showsHUD {
            state.confirmsDiscard = true
        } else { discard() }
    }

    private func discard() {
        state.action = .discard
        Task {
            await model.discardOnboard()
            state.action = nil
        }
    }

    private func review() {
        state.action = .review
        Task {
            await model.onboard.stopAndReview()
            state.action = nil
        }
    }

    /// A written interview ends here, and no capture device is opened for it.
    private func reviewAnswers(checkingUnsent: Bool = true) {
        if checkingUnsent && state.hasUnsentAnswer {
            state.confirmsUnsent = true
            return
        }
        state.action = .review
        Task {
            await model.onboard.reviewAnswers()
            state.action = nil
        }
    }

    /// Words typed and not yet added are never committed away in silence.
    private func commit(checkingUnsent: Bool = true) {
        if checkingUnsent && state.hasUnsentAnswer {
            state.confirmsUnsent = true
            return
        }
        state.action = .commit
        Task {
            await model.commitOnboard()
            state.action = nil
        }
    }
}

/// Something `/onboard` could not do, or left out: a sentence, a quiet second line, and at most
/// one thing to do about it. No amber, no alarm. A command meant for a terminal can be copied.
struct OnboardNoticeCard: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let notice: OnboardNotice
    var perform: (OnboardNotice.Action) -> Void = { _ in }
    var dismiss: (() -> Void)?
    @State private var copied = false
    @State private var showsCommand = false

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
                if let command {
                    Text("Paste the command into Terminal and review what will happen before confirming.")
                        .font(.control)
                        .foregroundStyle(palette.ink2.color)
                        .fixedSize(horizontal: false, vertical: true)
                    if showsCommand {
                        Text(verbatim: command)
                            .font(.readingCode)
                            .foregroundStyle(palette.ink2.color)
                            .fixedSize(horizontal: false, vertical: true)
                            .modifier(SelectableText())
                    }
                } else if let detail = notice.detail {
                    Text(detail)
                        .font(.control)
                        .foregroundStyle(palette.ink2.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .modifier(SelectableText())
                }
                if notice.action != nil || command != nil {
                    HStack(spacing: 6) {
                        if let action = notice.action {
                            Button(action.label) { perform(action) }.buttonStyle(PillButtonStyle(compact: true))
                        }
                        if let command {
                            Button(copied ? "Copied" : "Copy command") { copy(command) }
                                .buttonStyle(PillButtonStyle(compact: true))
                                .help("Copy the command to paste into a terminal")
                            Button(showsCommand ? "Hide" : "Show") { showsCommand.toggle() }
                                .buttonStyle(.plain)
                                .font(.control)
                                .accessibilityLabel(showsCommand ? "Hide command" : "Show command")
                        }
                    }
                    .padding(.top, 7)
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
        .onChange(of: command) { _, _ in
            copied = false
            showsCommand = false
        }
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(for: .seconds(2))
            copied = false
        }
    }

    private var command: String? {
        if case .terminalNeeded(let command) = notice { command } else { nil }
    }

    private func copy(_ command: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(command, forType: .string)
        copied = true
        AccessibilityNotification.Announcement("Copied").post()
    }

    private var symbol: String {
        if notice == .finishedOutsideApp { return "checkmark.circle" }
        return switch notice {
        case .textOnly: "mic.slash"
        case .screenRecordingMissing: "rectangle.dashed"
        case .accessibilityMissing: "lock"
        case .privacyHold: "lock.fill"
        case .secretDetected: "key.slash"
        case .notShareable: "nosign"
        case .paused: "pause.circle"
        case .draftLostOnQuit: "tray"
        case .terminalNeeded: "terminal"
        case .failed: "exclamationmark.circle"
        }
    }
}

// MARK: Shared pieces

/// A small arc that turns while something the person asked for is under way, in the ink of the
/// words beside it. Under Reduce Motion, and on a plate, it holds still.
struct OnboardBusyIndicator: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isSnapshot) private var isSnapshot
    var size: CGFloat = 11
    @State private var turning = false

    var body: some View {
        Circle()
            .trim(from: 0.12, to: 0.82)
            .stroke(style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
            .frame(width: size, height: size)
            .rotationEffect(.degrees(turning ? 360 : 0))
            .onAppear {
                guard !reduceMotion, !isSnapshot else { return }
                withAnimation(OnboardLayout.spin) { turning = true }
            }
            .accessibilityHidden(true)
    }
}

/// A control's title, or what it is doing once pressed: the arc and a present participle.
struct OnboardBusyLabel: View {
    let title: String
    let busyTitle: String
    let isBusy: Bool

    var body: some View {
        if isBusy {
            HStack(spacing: 6) {
                OnboardBusyIndicator()
                Text(busyTitle)
            }
            .accessibilityElement(children: .combine)
        } else {
            Text(title)
        }
    }
}

/// Words that act, quieter than a pill: ink2 at rest, a faint capsule on hover and press.
struct QuietTextButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        QuietTextButtonBody(configuration: configuration)
    }

    private struct QuietTextButtonBody: View {
        @Environment(\.colorScheme) private var scheme
        @Environment(\.colorSchemeContrast) private var contrast
        @Environment(\.isEnabled) private var isEnabled
        @State private var hovered = false
        let configuration: Configuration

        var body: some View {
            let palette = AppPalette.of(scheme, contrast: contrast)
            let fill = configuration.isPressed ? palette.quietFill : hovered ? palette.hoverFill : Color.clear
            configuration.label
                .font(.compactControl)
                .foregroundStyle(hovered ? palette.ink.color : palette.ink2.color)
                .padding(.horizontal, 8)
                .frame(height: Metric.compactControlHeight)
                .background(fill, in: .capsule)
                .contentShape(.capsule)
                .opacity(isEnabled ? 1 : 0.45)
                .onHover { hovered = $0 }
        }
    }
}
