import FatfishCore
import Foundation

extension OnboardModel {
    func resetLiveQuestions(newSession: Bool = false) {
        liveQuestionTask?.cancel()
        liveQuestionTask = nil
        if newSession { liveQuestions = LiveWalkthroughInterviewer() }
        else { liveQuestions.interrupt() }
        prompts.removeAll { $0.id.hasPrefix("live-") }
    }

    /// Follow the actual event accepted by the recording pipe after the
    /// control check. A privacy or session transition invalidates delayed work.
    func observeForQuestion(_ message: OnboardWireMessage, generation: UInt64) {
        guard isActive(generation), flow.isCaptureActive, !captureRuntime.finishing, !isBusy else { return }
        let candidate: Int64?
        switch message {
        case .event(let event) where event.tsMs > lastGateClosedAtMs:
            candidate = liveQuestions.observe(event)
        case .frame(let frame) where frame.tsMs > lastGateClosedAtMs:
            candidate = liveQuestions.observe(frame)
        default: return
        }
        guard let timestamp = candidate else { return }
        liveQuestionTask?.cancel()
        liveQuestionTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(2_550))
            guard !Task.isCancelled, let self, isActive(generation), canOfferLiveQuestion,
                  timestamp > lastGateClosedAtMs,
                  let question = liveQuestions.question(for: timestamp, now: Int64(Date.now.timeIntervalSince1970 * 1_000)) else { return }
            prompts.insert(question, at: 0)
        }
    }

    func offerPointingQuestion(_ words: String, frame: EvidenceFrame.ID, now: Int64) {
        guard canOfferLiveQuestion, frame > lastGateClosedAtMs, brief.frame(frame) != nil,
              let question = liveQuestions.pointingQuestion(words, at: frame, now: now) else { return }
        prompts.insert(question, at: 0)
    }

    private var canOfferLiveQuestion: Bool {
        flow.isCaptureActive && !captureRuntime.finishing && !isBusy && !isEnded && proposal == nil
            && !heldForPrivacy && monitor?.isCaptureAllowed == true && workspace.orbNote.isEmpty
            && !workspace.hasUnsentAnswer && !hasChatGPTPanel && !prompts.contains(where: \.isOrbQuestion)
            && !brief.sentences(in: .doneWhen).contains(where: { $0.state == .confirmed })
    }
}
