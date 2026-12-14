import FatfishCore
import SwiftUI

/// The brief, read top to bottom: the task as its title, what an agent proposed, what was shown,
/// the sentences by section, and the keyframes behind them. Set at a reading measure, so long
/// prose keeps a comfortable line at any window width.
struct OnboardBriefColumn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.isSnapshot) private var isSnapshot
    let presented: Bool

    var body: some View {
        Group {
            if isSnapshot {
                page.fixedSize(horizontal: false, vertical: true)
            } else {
                ScrollView {
                    if presented {
                        page.frame(maxWidth: .infinity, alignment: .leading)
                            .id(model.onboard.sessionGeneration)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
        .clipped()
    }

    private var page: some View {
        VStack(alignment: .leading, spacing: 0) {
            if model.onboard.isEnded {
                EndedBrief()
            } else {
                BriefHeader()
                BriefBody()
            }
        }
        .frame(maxWidth: OnboardLayout.measure, alignment: .leading)
        .padding(.horizontal, Metric.readingInset)
        .padding(.top, 26)
        .padding(.bottom, Metric.readingInset)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

// MARK: Header

/// The task, then where the draft stands and what can be done with it from here.
private struct BriefHeader: View {
    @Environment(AppModel.self) private var model
    @Environment(OnboardViewState.self) private var state
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: title)
                .font(.readingTitle)
                .foregroundStyle(palette.ink.color)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
                .modifier(SelectableText())
            // Side by side while they fit; at a narrow width the actions drop under the status.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) {
                    status(palette)
                    Spacer(minLength: 12)
                    actions
                }
                VStack(alignment: .leading, spacing: 8) {
                    status(palette)
                    actions
                }
            }
        }
        .padding(.bottom, 10)
    }

    private var title: String {
        let title = model.onboard.brief.title.trimmingCharacters(in: .whitespacesAndNewlines)
        return title.isEmpty ? "Task brief" : title
    }

    /// The draft is starting while there is none and no reason it failed.
    private var startFailed: Bool {
        let onboard = model.onboard
        guard onboard.draft == nil, let notice = onboard.notice else { return false }
        switch notice {
        case .failed, .terminalNeeded: return true
        default: return false
        }
    }

    private func status(_ palette: AppPalette) -> some View {
        let onboard = model.onboard
        return HStack(spacing: 5) {
            if onboard.isLocalCopy {
                Image(systemName: "doc.text")
                    .font(.metaIcon)
                    .accessibilityHidden(true)
                Text("Local copy")
            } else if onboard.draft == nil && !startFailed {
                OnboardBusyIndicator(size: 9)
                Text("Starting a local draft…")
            } else if onboard.draft == nil {
                Image(systemName: "exclamationmark.circle")
                    .font(.metaIcon)
                    .accessibilityHidden(true)
                Text("Draft not started")
            } else {
                Image(systemName: "doc.text")
                    .font(.metaIcon)
                    .accessibilityHidden(true)
                Text("Local draft · review before saving")
            }
        }
        .font(.quiet)
        .foregroundStyle(palette.ink3.color)
        .lineLimit(1)
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private var actions: some View {
        let onboard = model.onboard
        let brief = onboard.brief
        let guesses = brief.sentences.filter { $0.state == .inferred }.count
        HStack(spacing: 6) {
            if guesses > 0 && state.selection == nil {
                QuietInlineActionButton(
                    title: guesses == 1 ? "Check 1 guess" : "Check \(guesses) guesses",
                    tooltip: "Confirm, edit or leave out what fatfish guessed, one at a time"
                ) {
                    state.checkGuesses(in: model.onboard.brief)
                } icon: {
                    Image(systemName: "checkmark.circle").font(.metaIcon).accessibilityHidden(true)
                }
            }
            if onboard.draft != nil {
                QuietInlineActionButton(
                    title: "Copy link",
                    tooltip: "Copy a link to this draft, so an agent on this Mac can continue the walkthrough (⇧⌘L)"
                ) {
                    model.copyWalkthroughLink()
                } icon: {
                    Image(systemName: "link").font(.metaIcon).accessibilityHidden(true)
                }
                // The link is copied once every answer has reached the shared draft.
                .disabled(onboard.isBusy)
            }
            if brief.canCommit || onboard.proposal != nil {
                QuietInlineActionButton(
                    title: "Copy brief",
                    tooltip: "Copy the confirmed brief as Markdown, ready to hand to an agent (⇧⌘C)"
                ) {
                    model.copyTaskBrief()
                } icon: {
                    Image(systemName: "doc.on.doc").font(.metaIcon).accessibilityHidden(true)
                }
                .keyboardShortcut("c", modifiers: [.command, .shift])
                .disabled(onboard.isBusy)
            }
        }
    }
}

// MARK: Body

private struct BriefBody: View {
    @Environment(AppModel.self) private var model
    @Environment(OnboardViewState.self) private var state
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        let brief = onboard.brief
        VStack(alignment: .leading, spacing: 0) {
            if let proposal = onboard.proposal {
                ProposalBlock(markdown: proposal)
            }
            if let review = onboard.review {
                WalkthroughStepsView(review: review)
            } else if isGatheringSteps {
                HStack(spacing: 7) {
                    OnboardBusyIndicator()
                    Text("Preparing the review…")
                }
                .font(.control)
                .foregroundStyle(palette.ink2.color)
                .padding(.top, 22)
                .accessibilityElement(children: .combine)
            } else if reviewFailed {
                VStack(alignment: .leading, spacing: 8) {
                    Text("The review didn’t load")
                        .font(.controlStrong)
                        .foregroundStyle(palette.ink.color)
                    Text("Your draft is still here. Reload the review before saving.")
                        .font(.control)
                        .foregroundStyle(palette.ink2.color)
                        .fixedSize(horizontal: false, vertical: true)
                    Button("Try Again") { Task { await model.onboard.retryReview() } }
                        .buttonStyle(PillButtonStyle(compact: true))
                        .padding(.top, 2)
                }
                .padding(.top, 22)
            } else if showsWelcome {
                EmptyBrief()
            }
            if onboard.proposal != nil && !brief.sentences.isEmpty {
                Text("Your draft")
                    .font(.dayHeader)
                    .foregroundStyle(palette.ink3.color)
                    .padding(.top, 30)
                    .accessibilityAddTraits(.isHeader)
            }
            ForEach(TaskBrief.Section.allCases, id: \.self) { section in
                let sentences = brief.sentences(in: section)
                if !sentences.isEmpty {
                    BriefSection(section: section, sentences: sentences)
                }
            }
            if let line = coverage(brief) {
                Text(line)
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 20)
            }
            if !brief.evidence.isEmpty && (onboard.flow.showsHUD || onboard.review != nil) {
                Text("Evidence")
                    .font(.dayHeader)
                    .foregroundStyle(palette.ink3.color)
                    .padding(.top, 26)
                    .padding(.bottom, 9)
                    .accessibilityAddTraits(.isHeader)
                EvidenceFilmstrip()
                    .disabled(onboard.isBusy || onboard.proposal != nil)
            }
        }
        .animation(reduceMotion ? Motion.reduced : Motion.quick, value: state.selection)
    }

    /// Nothing shared, said or written yet.
    private var showsWelcome: Bool {
        let onboard = model.onboard
        return onboard.review == nil && onboard.proposal == nil && onboard.brief.sentences.isEmpty
            && onboard.brief.evidence.isEmpty && onboard.flow.capture != .stopped
    }

    /// Capture or the interview has ended and its review is on its way. Committing and discarding
    /// stop capture too, and are not this.
    private var isGatheringSteps: Bool {
        let onboard = model.onboard
        return onboard.review == nil && onboard.isBusy && onboard.flow.capture == .stopped
            && state.action != .commit && state.action != .discard
    }

    /// Ended, idle, and still no review: the model said why on the left, and it can be asked again.
    private var reviewFailed: Bool {
        let onboard = model.onboard
        return onboard.review == nil && !onboard.isBusy && onboard.flow.capture == .stopped && !onboard.isEnded && !onboard.isLocalCopy
    }

    /// One quiet line under the sections: what the brief does not cover yet.
    private func coverage(_ brief: TaskBrief) -> String? {
        let onboard = model.onboard
        guard onboard.proposal == nil, !showsWelcome, !isGatheringSteps, !reviewFailed else { return nil }
        if brief.sentences.isEmpty {
            // With no steps either, the steps view already says what is left to do.
            guard let review = onboard.review else { return "Nothing in the brief yet. Answer the questions on the left." }
            return review.steps.isEmpty ? nil : "Nothing in the brief yet. Clarify a step above, or answer on the left."
        }
        let missing = TaskBrief.Section.interview.filter { brief.sentences(in: $0).isEmpty }.map(\.rawValue)
        guard !missing.isEmpty else { return nil }
        return "Not covered yet: \(ListFormatter.localizedString(byJoining: missing))."
    }
}

/// Before anything: the orb, what a walkthrough is, and that typing alone is enough.
private struct EmptyBrief: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let onboard = model.onboard
        let live = onboard.flow.showsHUD
        VStack(spacing: 10) {
            DreamyOrb(phase: onboard.flow.phase, diameter: 74, stillImage: !live)
                .accessibilityHidden(true)
                .shadow(color: OrbPalette.dreamyBlue.core.color.opacity(0.18), radius: 16, y: 7)
                .padding(.bottom, 8)
            Text(live ? "Your walkthrough" : "Show how it works")
                .font(.sheetTitle)
                .foregroundStyle(palette.ink.color)
            Text(live
                ? "Walk through the task in what you shared. Use the floating orb to add a note, pause or stop. Your steps appear here for review."
                : "Share a window and walk through the task. Fatfish connects your clicks with what changes on screen and what you say.")
                .font(.readingBody)
                .foregroundStyle(palette.ink2.color)
                .multilineTextAlignment(.center)
                .lineSpacing(3)
                .frame(maxWidth: 350)
                .fixedSize(horizontal: false, vertical: true)
            if !live {
                Text("Rather type? Answer the questions on the left, and the brief fills in here.")
                    .font(.quiet)
                    .foregroundStyle(palette.ink3.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 320)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 2)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 72)
        .accessibilityElement(children: .combine)
    }
}

/// The draft is gone from the app: why, and that nothing is left to do here.
private struct EndedBrief: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let words = ending
        VStack(spacing: 10) {
            Image(systemName: words.symbol)
                .font(.emptySymbol)
                .foregroundStyle(palette.ink3.color)
                .accessibilityHidden(true)
            Text(words.title)
                .font(.sheetTitle)
                .foregroundStyle(palette.ink.color)
            Text(words.detail)
                .font(.readingBody)
                .foregroundStyle(palette.ink2.color)
                .multilineTextAlignment(.center)
                .lineSpacing(3)
                .frame(maxWidth: 340)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 96)
        .accessibilityElement(children: .combine)
    }

    private var ending: (symbol: String, title: String, detail: String) {
        let notice = model.onboard.notice
        if notice == .finishedOutsideApp {
            return ("checkmark.circle", "Saved to your journal", "You confirmed this brief in Terminal.")
        }
        if case .terminalNeeded? = notice {
            return ("terminal", "Finish deleting the draft", "This window is clear. Run the command on the left in Terminal to delete the draft and its pictures.")
        }
        return ("tray", "This draft is closed", "Nothing more to do here.")
    }
}

// MARK: Proposal

/// What an agent proposed, set apart by a rule rather than a card, with what committing it means.
private struct ProposalBlock: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let markdown: String

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: 4) {
            Text("Proposed by your agent")
                .font(.dayHeader)
                .foregroundStyle(palette.ink3.color)
                .accessibilityAddTraits(.isHeader)
            Text("Saving uses this proposal as written. Your own draft stays here for reference.")
                .font(.quiet)
                .foregroundStyle(palette.ink3.color)
                .fixedSize(horizontal: false, vertical: true)
            ProposalText(markdown: markdown)
                .padding(.leading, 14)
                .overlay(alignment: .leading) {
                    Capsule()
                        .fill(palette.border.color)
                        .frame(width: 2)
                        .accessibilityHidden(true)
                }
                .padding(.top, 10)
        }
        .padding(.top, 16)
    }
}

/// Task Brief Markdown as quiet structure: headings as section labels, bullets as bullets, the
/// rest as prose. Nothing in it is interpreted beyond that.
private struct ProposalText: View {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let markdown: String

    private enum Block {
        case heading(String), bullet(String), line(String)
    }

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: 5) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { index, block in
                switch block {
                case .heading(let text):
                    Text(verbatim: text)
                        .font(.dayHeader)
                        .foregroundStyle(palette.ink3.color)
                        .padding(.top, index == 0 ? 0 : 10)
                        .accessibilityAddTraits(.isHeader)
                case .bullet(let text):
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(verbatim: "•").foregroundStyle(palette.ink3.color).accessibilityHidden(true)
                        Text(verbatim: text)
                    }
                case .line(let text):
                    Text(verbatim: text)
                }
            }
        }
        .font(.readingBody)
        .foregroundStyle(palette.ink.color)
        .lineSpacing(Metric.bodyLineSpacing)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(SelectableText())
    }

    private var blocks: [Block] {
        markdown.split(whereSeparator: \.isNewline).compactMap { raw -> Block? in
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty { return nil }
            if line.hasPrefix("#") {
                return .heading(String(line.drop { $0 == "#" }).trimmingCharacters(in: .whitespaces))
            }
            if line.hasPrefix("- ") || line.hasPrefix("* ") { return .bullet(String(line.dropFirst(2))) }
            return .line(line)
        }
    }
}

// MARK: Sentences

/// One section of the brief as prose. A confirmed sentence is in full ink. A guess is quieter,
/// with a dotted underline. A redacted one is struck through. Clicking a sentence opens what can
/// be done with it, and where it came from.
private struct BriefSection: View {
    @Environment(OnboardViewState.self) private var state
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    let section: TaskBrief.Section
    let sentences: [BriefSentence]

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        VStack(alignment: .leading, spacing: 6) {
            Text(section.rawValue)
                .font(.dayHeader)
                .foregroundStyle(palette.ink3.color)
                .accessibilityAddTraits(.isHeader)
            Text(prose(palette))
                .font(.readingBody)
                .lineSpacing(Metric.bodyLineSpacing)
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.openURL, OpenURLAction { url in
                    open(url.lastPathComponent)
                    return .handled
                })
                .accessibilityHint("Choose a sentence to confirm, edit or leave it out.")
            if let selected = sentences.first(where: { $0.id == state.selection }) {
                SentenceTray(sentence: selected)
                    .padding(.top, 6)
                    .transition(.opacity)
            }
        }
        .padding(.top, 20)
    }

    private func open(_ id: BriefSentence.ID) {
        // An open edit keeps its words: it is saved or cancelled before another sentence opens.
        guard state.edit == nil else { return }
        state.isCheckingGuesses = false
        state.selection = state.selection == id ? nil : id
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
            if sentence.id == state.selection { run.backgroundColor = palette.selection.color }
            run.link = URL(string: "fatfish-brief:///\(sentence.id)")
            prose += run + AttributedString(" ")
        }
    }
}

/// What an open sentence offers: confirm a guess, rewrite it in place, or leave it out; step to
/// the sentence before or after; and, under it, where it came from in words.
private struct SentenceTray: View {
    @Environment(AppModel.self) private var model
    @Environment(OnboardViewState.self) private var state
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.isSnapshot) private var isSnapshot
    let sentence: BriefSentence
    @FocusState private var editing: Bool

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let box = RoundedRectangle(cornerRadius: Metric.rowRadius, style: .continuous)
        // Concentric with the 24 pt pills it holds, 5 pt in.
        let tray = RoundedRectangle(cornerRadius: Metric.compactControlHeight / 2 + 5, style: .continuous)
        let isEditing = state.edit?.id == sentence.id
        VStack(alignment: .leading, spacing: 6) {
            if isEditing && !isSnapshot {
                TextField("Rewrite it", text: draft, axis: .vertical)
                    .textFieldStyle(.plain)
                    .font(.readingBody)
                    .lineLimit(1...6)
                    .focused($editing)
                    .onSubmit(save)
                    .onExitCommand { state.edit = nil }
                    .onAppear { editing = true }
                    .padding(8)
                    .background(palette.canvas.color, in: box)
                    .accessibilityLabel("Rewrite the sentence")
                    .accessibilityHint("Return saves. Esc cancels. An empty sentence is left out.")
            }
            HStack(spacing: 4) {
                if isEditing {
                    Button(isBlank ? "Leave out" : "Save", action: save)
                        .buttonStyle(PillButtonStyle(kind: .primary, compact: true))
                    Button("Cancel") { state.edit = nil }
                        .buttonStyle(PillButtonStyle(compact: true))
                } else {
                    if sentence.state == .inferred {
                        Button("Confirm") { settle { model.onboard.confirm(sentence.id) } }
                            .buttonStyle(PillButtonStyle(kind: .primary, compact: true))
                    }
                    Button("Edit") { state.edit = OnboardViewState.Edit(id: sentence.id, text: sentence.text) }
                        .buttonStyle(PillButtonStyle(compact: true))
                    if sentence.state != .redacted {
                        Button("Leave out") { settle { model.onboard.redact(sentence.id) } }
                            .buttonStyle(PillButtonStyle(compact: true))
                            .help("Keep it struck in the draft, out of what is committed")
                    }
                }
                Spacer(minLength: 8)
                if !isEditing {
                    IconButton(title: "Previous sentence", symbol: "chevron.left") { step(-1) }
                        .disabled(neighbor(-1) == nil)
                    IconButton(title: "Next sentence", symbol: "chevron.right") { step(1) }
                        .disabled(neighbor(1) == nil)
                    IconButton(title: "Close", symbol: "xmark", shortcut: "Esc") { state.closeSentence() }
                        .keyboardShortcut(.cancelAction)
                }
            }
            HStack(spacing: 4) {
                Image(systemName: model.onboard.brief.frame(sentence.evidence) != nil ? "macwindow" : "quote.bubble")
                    .font(.metaIcon)
                    .accessibilityHidden(true)
                Text(provenance)
                    .font(.quiet)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if !isEditing, sentence.state == .confirmed, let review = model.onboard.review,
                   let seq = model.onboard.answerBindings[sentence.id]?.frameSeq {
                    Spacer(minLength: 4)
                    WalkthroughReference(review: review, sequence: seq, label: "From your walkthrough")
                }
            }
            .foregroundStyle(palette.ink3.color)
            .padding(.horizontal, 7)
            .padding(.bottom, 3)
        }
        .padding(5)
        .background(palette.surface.color, in: tray)
        .disabled(model.onboard.isBusy)
        .accessibilityElement(children: .contain)
    }

    private var draft: Binding<String> {
        Binding(get: { state.edit?.text ?? "" }, set: { state.edit?.text = $0 })
    }

    private var isBlank: Bool {
        (state.edit?.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Where the sentence stands, then where it came from.
    private var provenance: String {
        let standing = switch sentence.state {
        case .confirmed: "Confirmed"
        case .inferred: "Guess"
        case .redacted: "Left out"
        }
        if let frame = model.onboard.brief.frame(sentence.evidence) { return "\(standing) · from \(frame.provenance)" }
        return sentence.state == .inferred ? "\(standing) · from what you said" : standing
    }

    private func save() {
        guard let edit = state.edit, edit.id == sentence.id else { return }
        guard model.onboard.acceptsAnswer(edit.text) else { return }
        settle { model.onboard.edit(sentence.id, text: edit.text) }
    }

    /// The change, then the next guess when the person is checking guesses, or the tray closes.
    private func settle(_ change: () -> Void) {
        let checking = state.isCheckingGuesses
        change()
        state.edit = nil
        if checking, let next = nextGuess() {
            state.selection = next
        } else {
            state.closeSentence()
        }
    }

    private func nextGuess() -> BriefSentence.ID? {
        let all = model.onboard.brief.sentences
        let start = all.firstIndex { $0.id == sentence.id }.map { $0 + 1 } ?? 0
        let isOpenGuess = { (candidate: BriefSentence) in candidate.state == .inferred && candidate.id != sentence.id }
        return (all[start...].first(where: isOpenGuess) ?? all.first(where: isOpenGuess))?.id
    }

    private func neighbor(_ offset: Int) -> BriefSentence.ID? {
        let all = model.onboard.brief.sentences
        guard let index = all.firstIndex(where: { $0.id == sentence.id }) else { return nil }
        let target = index + offset
        return all.indices.contains(target) ? all[target].id : nil
    }

    private func step(_ offset: Int) {
        guard let id = neighbor(offset) else { return }
        state.isCheckingGuesses = false
        state.selection = id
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
        if isSnapshot {
            // Like the horizontal scroll view, crop the strip to the page width.
            Color.clear.frame(height: Metric.evidence.height + 24).overlay(alignment: .topLeading) {
                frames.fixedSize()
            }.clipped()
        } else {
            ScrollView(.horizontal) { frames.padding(.bottom, 4) }
                .scrollIndicators(.automatic)
        }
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
                .pictureRim(in: card, color: revealed ? palette.ink3.color.opacity(0.5) : palette.line.color, contrast: contrast)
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
        .help(frame.provenance)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Keyframe, \(frame.provenance)")
        .accessibilityValue(frame.isPinned ? "Pinned" : "")
        .accessibilityHint("Delete removes it.")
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
