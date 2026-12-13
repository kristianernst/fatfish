import FatfishCore
import SwiftUI

/// Review one observation at a time. The step, the person's explanation and
/// an agent's questions stay separate, even when the screen contains prose.
struct WalkthroughStepsView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let review: WalkthroughReview

    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(OnboardViewState.self) private var state
    @FocusState private var focused: Bool

    private var index: Int { review.steps.firstIndex(where: { $0.id == state.selectedStep }) ?? 0 }
    private var palette: AppPalette { .of(scheme, contrast: contrast) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if review.steps.isEmpty {
                if !model.onboard.brief.canCommit {
                    Text("No steps were retained. You can still describe the task.")
                        .font(.readingBody).foregroundStyle(palette.ink2.color)
                }
            } else {
                navigation
                let step = review.steps[index]
                VStack(alignment: .leading, spacing: 8) {
                    Text(verbatim: step.observation)
                        .font(.controlStrong).foregroundStyle(palette.ink.color)
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    pictures(step)
                    observation(step)
                    clarification(step)
                }
            }
        }
        .padding(.top, review.steps.isEmpty ? 0 : 12)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var navigation: some View {
        HStack(spacing: 4) {
            Text("What you showed")
                .font(.dayHeader).accessibilityAddTraits(.isHeader)
            Spacer(minLength: 4)
            if let pending = review.steps.firstIndex(where: { state.stepNotes[$0.id]?.text.isEmpty == false && $0.id != state.editingStep }) {
                Button("Resume note") { go(to: pending) }.buttonStyle(QuietTextButtonStyle())
            }
            if review.steps.count > 1 {
                IconButton(title: "Previous step", symbol: "chevron.left", shortcut: "⌥⌘←") { go(to: index - 1) }
                    .keyboardShortcut(.leftArrow, modifiers: [.command, .option])
                    .disabled(index == 0)
                if isSnapshot {
                    // ImageRenderer cannot render an AppKit pop-up button.
                    HStack(spacing: 4) {
                        stepCount
                        Image(systemName: "chevron.down").font(.metaIcon)
                    }
                } else {
                    stepMenu
                }
                IconButton(title: "Next step", symbol: "chevron.right", shortcut: "⌥⌘→") { go(to: index + 1) }
                    .keyboardShortcut(.rightArrow, modifiers: [.command, .option])
                    .disabled(index + 1 == review.steps.count)
            }
        }
        .foregroundStyle(palette.ink2.color)
    }

    private var stepCount: some View {
        Text("\(index + 1) of \(review.steps.count)")
            .font(.compactControl).monospacedDigit()
    }

    private var stepMenu: some View {
        Menu {
            ForEach(Array(review.steps.enumerated()), id: \.element.id) { offset, step in
                Button {
                    go(to: offset)
                } label: {
                    let name = String(step.observation.prefix(72))
                    if state.stepNotes[step.id]?.text.isEmpty == false {
                        Label("\(offset + 1). \(name)", systemImage: "pencil")
                    } else if offset == index {
                        Label("\(offset + 1). \(name)", systemImage: "checkmark")
                    } else {
                        Text("\(offset + 1). \(name)")
                    }
                }
            }
        } label: { stepCount }
        .menuStyle(.borderlessButton).fixedSize()
        .accessibilityLabel("Go to step").accessibilityValue("\(index + 1) of \(review.steps.count)")
        .help("Jump to a step")
    }

    private func go(to offset: Int) {
        guard review.steps.indices.contains(offset) else { return }
        focused = false
        let id = review.steps[offset].id
        state.selectedStep = id
        state.editingStep = state.stepNotes[id]?.text.isEmpty == false ? id : nil
    }

    @ViewBuilder private func pictures(_ step: WalkthroughReview.Step) -> some View {
        let before = step.beforeFrame ?? step.citedFrames?.last(where: { $0 != step.afterFrame })
        let after = step.afterFrame
        if before != nil || after != nil {
            HStack(alignment: .top, spacing: 12) {
                if let before, before != after { picture(before, label: "Before") }
                if let after { picture(after, label: before == nil || before == after ? "On screen" : "After") }
            }
            .frame(maxWidth: before == nil || after == nil || before == after ? 360 : .infinity, alignment: .leading)
        }
    }

    @ViewBuilder private func picture(_ sequence: Int64, label: String) -> some View {
        if let time = review.timestamp(for: sequence) {
            WalkthroughFrameView(
                label: label, sessionID: review.sessionUuid, sequence: sequence, timestamp: time,
                click: review.steps[index].clickPoint
            )
                .id("\(review.sessionUuid)/\(sequence)/\(time)")
        }
    }

    private func observation(_ step: WalkthroughReview.Step) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            if !step.visible.isEmpty {
                Text(verbatim: step.visibleLabel + " · " + step.visible)
            }
            if let removed = step.removedVisible, !removed.isEmpty {
                Text(verbatim: "No longer visible · " + removed)
            }
            if let detail = step.axDetail, !detail.isEmpty, detail != step.visible {
                Text(verbatim: "UI detail · " + detail)
            }
            if !step.spoken.isEmpty {
                Label {
                    Text(verbatim: "“" + step.spoken + "”").font(.readingBody)
                } icon: {
                    Image(systemName: "waveform").font(.rowIcon).accessibilityLabel("Narration")
                }
            }
        }
        .foregroundStyle(palette.ink2.color).font(.control).lineSpacing(2)
        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
    }

    @ViewBuilder private func clarification(_ step: WalkthroughReview.Step) -> some View {
        let id = step.id
        if state.editingStep == id {
            let note = Binding(get: { state.stepNotes[id] ?? OnboardViewState.StepNote() }, set: { state.stepNotes[id] = $0 })
            VStack(alignment: .leading, spacing: 8) {
                TextField(question(for: note.wrappedValue.section), text: note.text, axis: .vertical)
                    .textFieldStyle(.plain)
                    .font(.readingBody).lineLimit(1...4)
                    .focused($focused)
                    .onAppear { focused = true }
                    .accessibilityLabel(question(for: note.wrappedValue.section))
                    .onSubmit { save(step) }
                    .onExitCommand { state.editingStep = nil }
                HStack(spacing: 8) {
                    Picker("Add to", selection: note.section) {
                        ForEach(TaskBrief.Section.allCases, id: \.self) { section in
                            Text(section.rawValue).tag(section)
                        }
                    }
                    .labelsHidden().fixedSize().controlSize(.small)
                    Spacer(minLength: 0)
                    Button("Cancel") { state.editingStep = nil; state.stepNotes[id] = nil }
                        .buttonStyle(PillButtonStyle(compact: true))
                    Button("Add to brief") { save(step) }
                        .buttonStyle(PillButtonStyle(kind: .primary, compact: true))
                        .disabled(note.wrappedValue.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            .padding(12)
            .background(palette.quietFill, in: RoundedRectangle(cornerRadius: Metric.groupRadius))
            .disabled(model.onboard.isBusy)
        } else {
            Button {
                withAnimation(reduceMotion ? nil : Motion.quick) { state.editingStep = id }
                focused = true
            } label: {
                Label(state.stepNotes[id]?.text.isEmpty == false ? "Continue writing" : "Clarify this step", systemImage: "plus.bubble")
            }
            .buttonStyle(PillButtonStyle(compact: true))
            .disabled(model.onboard.isBusy)
            .help("Explain the expected result or a constraint for this step")
        }
    }

    private func question(for section: TaskBrief.Section) -> String {
        switch section {
        case .goal: "What are you trying to do here?"
        case .why: "Why does this step matter?"
        case .doneWhen: "What should happen here?"
        case .doNotTouch: "What should stay as it is?"
        case .openQuestions: "What still needs to be decided?"
        case .notes: "What should the agent know about this step?"
        }
    }

    private func save(_ step: WalkthroughReview.Step) {
        guard let note = state.stepNotes[step.id], model.onboard.explain(step, text: note.text, section: note.section) else { return }
        state.stepNotes[step.id] = nil
        state.editingStep = nil
    }
}
