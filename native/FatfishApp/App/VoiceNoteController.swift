import FatfishAppKit
import FatfishOnboard
import Foundation
import Observation

/// On-device Quick Note voice dictation controller (Security Invariant #8).
///
/// - Strictly off by default: `start(enabled:)` refuses immediately when `enabled == false`
///   without instantiating `OnboardSpeechCapture` or touching audio or speech APIs.
/// - Reuses `FatfishOnboard.OnboardSpeechCapture`; audio stays in memory only and is never
///   written to disk or sent off this Mac.
/// - Streams pass-1 partial words and pass-2 settled sentences into a draft-text callback so the
///   person can edit freely before clicking Save.
@MainActor
@Observable
final class VoiceNoteController {
    enum State: Equatable {
        case idle
        case starting
        case listening
    }

    private(set) var state: State = .idle
    private(set) var notice: String?

    var isListening: Bool { state == .listening }
    var isStarting: Bool { state == .starting }

    @ObservationIgnored private var capture: OnboardSpeechCapture?
    @ObservationIgnored private var sessionGeneration: UInt64 = 0
    @ObservationIgnored private var composer = VoiceNoteTranscriptComposer()
    @ObservationIgnored private var currentTextProvider: (() -> String)?
    @ObservationIgnored private var onTextUpdate: ((String) -> Void)?

    isolated deinit {
        stop()
    }

    /// Toggles dictation on explicit click of the Quick Note microphone button.
    func toggle(
        enabled: Bool,
        isSynthetic: Bool = false,
        currentText: @escaping () -> String,
        onTextUpdate: @escaping (String) -> Void
    ) async {
        if state != .idle {
            stop()
            return
        }
        _ = await start(
            enabled: enabled,
            isSynthetic: isSynthetic,
            currentText: currentText,
            onTextUpdate: onTextUpdate
        )
    }

    /// Starts on-device dictation ONLY when `enabled == true`. Immediately refuses and returns
    /// `false` without instantiating `OnboardSpeechCapture` if `enabled == false`.
    @discardableResult
    func start(
        enabled: Bool,
        isSynthetic: Bool = false,
        currentText: @escaping () -> String,
        onTextUpdate: @escaping (String) -> Void
    ) async -> Bool {
        var didStart = false
        let decision = await VoiceNoteGate.authorizeStart(voiceNotesEnabled: enabled) {
            didStart = await beginSession(
                isSynthetic: isSynthetic,
                currentText: currentText,
                onTextUpdate: onTextUpdate
            )
        }
        guard decision == .allowed else {
            stop()
            return false
        }
        return didStart
    }

    /// Stops dictation cleanly and tears down `OnboardSpeechCapture`.
    func stop() {
        sessionGeneration &+= 1
        let existing = capture
        capture = nil
        existing?.stop()
        state = .idle
        currentTextProvider = nil
        onTextUpdate = nil
    }

    func clearNotice() {
        notice = nil
    }

    private func beginSession(
        isSynthetic: Bool,
        currentText: @escaping () -> String,
        onTextUpdate: @escaping (String) -> Void
    ) async -> Bool {
        guard state == .idle else { return state == .listening }

        notice = nil
        sessionGeneration &+= 1
        let generation = sessionGeneration
        self.currentTextProvider = currentText
        self.onTextUpdate = onTextUpdate
        composer.reset(baseText: currentText())

        if isSynthetic {
            state = .listening
            return true
        }

        state = .starting
        let speech = OnboardSpeechCapture(
            onWord: { [weak self] word in
                self?.handleWord(word, generation: generation)
            },
            onSentence: { [weak self] sentence in
                self?.handleSentence(sentence, generation: generation)
            },
            onEnd: { [weak self] in
                self?.handleUnexpectedEnd(generation: generation)
            }
        )
        capture = speech

        let availability = await speech.start()
        guard sessionGeneration == generation, capture === speech else {
            speech.stop()
            return false
        }

        switch availability {
        case .listening where speech.isListening:
            state = .listening
            return true
        case .denied:
            speech.stop()
            capture = nil
            state = .idle
            notice = "Allow Microphone and Speech Recognition in System Settings to dictate notes."
            return false
        default:
            speech.stop()
            capture = nil
            state = .idle
            notice = "On-device dictation isn't available for this language or microphone."
            return false
        }
    }

    private func handleWord(_ word: OnboardSpeechCapture.Word, generation: UInt64) {
        guard sessionGeneration == generation, state == .listening, word.pass == 1 else { return }
        reconcileLiveText()
        if let updated = composer.appendVolatileWord(word.text) {
            onTextUpdate?(updated)
        }
    }

    private func handleSentence(_ sentence: String, generation: UInt64) {
        guard sessionGeneration == generation, state == .listening else { return }
        reconcileLiveText()
        if let updated = composer.commitSentence(sentence) {
            onTextUpdate?(updated)
        }
    }

    private func reconcileLiveText() {
        guard let liveText = currentTextProvider?() else { return }
        composer.reconcileExternalText(liveText)
    }

    private func handleUnexpectedEnd(generation: UInt64) {
        guard sessionGeneration == generation, state != .idle else { return }
        stop()
        notice = "Dictation stopped. You can keep typing or start again."
    }
}
