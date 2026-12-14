import FatfishCore
import Foundation

extension OnboardModel {
    struct PendingAnswer {
        let version = UUID()
        let sentence: BriefSentence.ID
        let binding: OnboardAnswer
        let text: String?
    }

    /// The note is the person's interpretation, kept distinct from screen text
    /// and narration. It stays anchored even when its thumbnail aged out.
    @discardableResult
    func explain(_ step: WalkthroughReview.Step, text: String, section: TaskBrief.Section) -> Bool {
        guard isOpen, !isEnded, !isBusy, flow.capture == .stopped,
            acceptsAnswer(text), let review, review.steps.contains(where: { $0.id == step.id }) else { return false }
        let seq = step.reference
        let time = seq.flatMap { review.timestamp(for: $0) }
        guard let id = write({ $0.add(text, to: section, state: .confirmed, evidence: time) }) else { return false }
        queueAnswer(id, frame: time == nil ? nil : seq)
        prompts.removeAll { $0.section == section && $0.turnSeq == nil }
        return true
    }

    func restoreAnswers(_ turns: [OnboardPoll.Turn]) {
        for turn in turns where turn.role == "human" {
            guard let binding = turn.answer, let section = binding.briefSection,
                let sentence = brief.add(turn.text, to: section, state: .confirmed) else { continue }
            answerBindings[sentence] = binding
            prompts.removeAll { $0.section == section && !$0.id.hasPrefix("turn-") }
        }
        // Keep only agent questions which have not yet received a reply.
        prompts.insert(contentsOf: OnboardPrompt.unanswered(in: turns), at: 0)
        cursor = turns.last?.seq ?? 0
    }

    func detachAnswers(from frame: Int64) {
        for (sentence, binding) in answerBindings where binding.frameSeq == frame {
            if let section = binding.briefSection {
                answerBindings[sentence] = OnboardAnswer(id: binding.id, section: section, replyTo: binding.replyTo)
            }
        }
    }

    /// A live note only knows a capture timestamp. The recorder assigns a
    /// sequence after its privacy checks, and may discard the picture entirely.
    /// Never change a newer answer, resurrect a withdrawal or replace a proposal.
    func bindWalkthroughNotes(in result: WalkthroughReview) -> Bool {
        guard result.status == "stopped" else { return false }
        var bound = false
        for sentence in brief.sentences where sentence.section == .notes && sentence.state == .confirmed {
            guard let time = sentence.evidence, let sequence = result.sequence(at: time),
                let original = answerBindings[sentence.id], original.frameSeq == nil, original.replyTo == nil,
                result.turns.contains(where: {
                    $0.role == "human" && $0.answer == original && $0.text == sentence.text
                }) else { continue }
            answerBindings[sentence.id] = OnboardAnswer(id: original.id, section: .notes, frameSeq: sequence)
            queueAnswer(sentence.id)
            bound = true
        }
        return bound
    }

    func resetAnswers() {
        answerTask?.cancel()
        answerTask = nil
        answerQueue.removeAll()
        answerBindings.removeAll()
    }

    /// Coalesce rapid edits of the same sentence. A single FIFO keeps a slow
    /// submit from racing a later edit or resurrecting a redacted answer.
    func queueAnswer(_ id: BriefSentence.ID, frame: Int64? = nil, replyTo: Int64? = nil) {
        guard !isLocalCopy else { return }
        guard let sentence = brief.sentences.first(where: { $0.id == id }), sentence.state != .inferred else { return }
        if sentence.state == .redacted && answerBindings[id] == nil { return }
        let binding = answerBindings[id] ?? OnboardAnswer(section: sentence.section, frameSeq: frame, replyTo: replyTo)
        answerBindings[id] = binding
        answerRevision &+= 1
        if case .terminalNeeded = notice { notice = nil }
        proposal = nil
        answerQueue.removeAll { $0.sentence == id }
        answerQueue.append(PendingAnswer(sentence: id, binding: binding, text: sentence.state == .redacted ? nil : sentence.text))
        startAnswerWriter()
    }

    func flushAnswers() async -> Bool {
        let generation = sessionGeneration
        let rejections = rejectedAnswerCount
        startAnswerWriter()
        await answerTask?.value
        return isActive(generation) && !isEnded && answerQueue.isEmpty && rejectedAnswerCount == rejections
    }

    private func startAnswerWriter() {
        guard answerTask == nil, !answerQueue.isEmpty else { return }
        let generation = sessionGeneration
        answerTask = Task { [weak self] in
            guard let self else { return }
            defer { if self.isActive(generation) { self.answerTask = nil } }
            guard await self.session(generation: generation) != nil else { return }
            while let change = self.answerQueue.first, self.isActive(generation), !Task.isCancelled {
                do throws(FatfishError) {
                    try await self.sendAnswer(change)
                    guard self.isActive(generation), !Task.isCancelled else { return }
                    self.answerQueue.removeAll { $0.version == change.version }
                    self.answerRevision &+= 1
                    self.proposal = nil
                } catch {
                    guard self.isActive(generation), !Task.isCancelled else { return }
                    guard self.answerQueue.first?.version == change.version else { continue }
                    if await self.checkClosedDraft(error, generation: generation) { return }
                    // A question can disappear or its picture can be removed between
                    // typing and saving. Retry the same answer without the stale
                    // reference. Neither failure should block later corrections.
                    if case .refused(let code) = error, change.text != nil,
                        let section = change.binding.briefSection {
                        let original = change.binding
                        let frame = code == "frame_unavailable" ? nil : original.frameSeq
                        let question = code == "question_unavailable" ? nil : original.replyTo
                        if frame != original.frameSeq || question != original.replyTo {
                            let binding = OnboardAnswer(id: original.id, section: section, frameSeq: frame, replyTo: question)
                            self.answerBindings[change.sentence] = binding
                            self.answerQueue[0] = PendingAnswer(sentence: change.sentence, binding: binding, text: change.text)
                            self.notice = .failed("The original question or picture is gone. Your answer will stand on its own.")
                            continue
                        }
                    }
                    if case .refused(code: "secret_detected") = error, change.text != nil {
                        self.rejectedAnswerCount &+= 1
                        self.brief.delete(change.sentence)
                        // A rejected replacement must not leave the old text on the link.
                        self.answerQueue[0] = PendingAnswer(sentence: change.sentence, binding: change.binding, text: nil)
                        self.notice = .secretDetected
                        continue
                    }
                    self.notice = .failed("Couldn’t update the shared draft. Copy the link again to retry.")
                    return
                }
            }
        }
    }

    private func sendAnswer(_ change: PendingAnswer) async throws(FatfishError) {
        for delay in [100, 300, 700] {
            do {
                try await client.saveAnswer(change.binding, text: change.text)
                return
            } catch .busy {
                try? await Task.sleep(for: .milliseconds(delay))
                guard !Task.isCancelled else { throw .busy }
            }
        }
        try await client.saveAnswer(change.binding, text: change.text)
    }
}
