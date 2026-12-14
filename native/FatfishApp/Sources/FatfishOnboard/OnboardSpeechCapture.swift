@preconcurrency import AVFoundation
import FatfishCore
import Speech

/// The microphone, turned into words on this Mac. Two passes: the fast guess while the person is
/// still talking (pass 1), then the settled words (pass 2).
///
/// Nothing leaves the Mac. SpeechTranscriber is used only for a language whose model is already
/// installed: one that is not is never downloaded. Otherwise SFSpeechRecognizer is used, and only
/// if it can recognise on the device, which is then required of every request. With neither,
/// `start` says so and the person types instead.
///
/// macOS is asked for the microphone only from `start`, which runs on the person's own click.
@MainActor
public final class OnboardSpeechCapture {
    public enum Availability: Hashable, Sendable {
        case listening
        /// The microphone or speech recognition is denied.
        case denied
        /// No on-device model for this language, or no microphone.
        case unavailable
    }

    public struct Word: Hashable, Sendable {
        /// Milliseconds since listening began (wall-clock adjusted across pause/gate gaps).
        public let startMs: Int64
        public let endMs: Int64
        public let text: String
        public let confidence: Double
        public let pass: Int
    }

    private struct PendingEmission {
        let words: [Word]
        let settled: String?
    }

    private static let pendingPauseGrace = Duration.milliseconds(200)
    private static let maxPendingEmissions = 64

    private let onWord: @MainActor (Word) -> Void
    private let onSentence: (@MainActor (String) -> Void)?
    private let onSettledWords: (@MainActor ([Word]) -> Void)?
    private let onEnd: (@MainActor () -> Void)?
    private let engine = AVAudioEngine()
    private var feed: OnboardAudioFeed?
    private var results: Task<Void, Never>?
    private var analyzer: SpeechAnalyzer?
    private var recognition: SFSpeechRecognitionTask?
    private var isStarting = false
    private var startGeneration: UInt64 = 0
    private var tapInstalled = false
    private var isPaused = false
    private var isGatePending = false
    private var pendingPauseTask: Task<Void, Never>?
    private var pendingEmissions: [PendingEmission] = []
    /// True once audio has been unpaused at least once in this session.
    public private(set) var hasUnpausedOnce = false
    /// Where the fast pass has got to (raw audio ms), so a guess is sent once and not again each time it is revised.
    private var guessedThroughMs: Int64 = 0

    /// `onWord` gets every word with its time; `onSentence` gets each settled stretch of speech;
    /// `onSettledWords` supplies only time-aligned words for the walkthrough privacy check.
    /// `onEnd` fires when speech stops unexpectedly on a recognition error.
    public init(
        onWord: @escaping @MainActor (Word) -> Void,
        onSentence: (@MainActor (String) -> Void)? = nil,
        onSettledWords: (@MainActor ([Word]) -> Void)? = nil,
        onEnd: (@MainActor () -> Void)? = nil
    ) {
        self.onWord = onWord
        self.onSentence = onSentence
        self.onSettledWords = onSettledWords
        self.onEnd = onEnd
    }

    isolated deinit { stop() }

    public var isListening: Bool { feed != nil }

    public func start(locale: Locale = .current, startPaused: Bool = false) async -> Availability {
        guard feed == nil, !isStarting else { return feed != nil ? .listening : .unavailable }
        isStarting = true
        defer { isStarting = false }
        startGeneration &+= 1
        let generation = startGeneration
        isPaused = startPaused
        isGatePending = false
        hasUnpausedOnce = false
        pendingEmissions.removeAll(keepingCapacity: false)
        pendingPauseTask?.cancel()
        pendingPauseTask = nil

        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: break
        case .notDetermined: guard await AVCaptureDevice.requestAccess(for: .audio) else { return .denied }
        default: return .denied
        }
        guard generation == startGeneration else { return .unavailable }

        let input = engine.inputNode.outputFormat(forBus: 0)
        guard input.sampleRate > 0, input.channelCount > 0 else { return .unavailable }
        guessedThroughMs = 0

        let feed: OnboardAudioFeed
        if let transcriber = await Self.installedTranscriber(for: locale) {
            guard generation == startGeneration else { return .unavailable }
            if let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber], considering: input),
                generation == startGeneration, OnboardAudioFeed.canAnalyze(format),
                let converter = AVAudioConverter(from: input, to: format)
            {
                let (inputs, continuation) = OnboardAudioFeed.inputStream()
                let analyzer = SpeechAnalyzer(modules: [transcriber])
                do {
                    try await analyzer.start(inputSequence: inputs)
                } catch {
                    continuation.finish()
                    return .unavailable
                }
                guard generation == startGeneration else {
                    continuation.finish()
                    Task { await analyzer.cancelAndFinishNow() }
                    return .unavailable
                }
                self.analyzer = analyzer
                results = Task { [weak self] in
                    do {
                        for try await result in transcriber.results {
                            guard self?.startGeneration == generation, !Task.isCancelled else { break }
                            self?.heard(Self.words(in: result.text, pass: result.isFinal ? 2 : 1), settled: result.isFinal ? String(result.text.characters) : nil)
                        }
                        if !Task.isCancelled {
                            self?.failed(generation: generation)
                        }
                    } catch {
                        self?.failed(generation: generation)
                    }
                }
                feed = OnboardAudioFeed(target: .analyzer(continuation, converter, format))
            } else {
                guard generation == startGeneration else { return .unavailable }
                guard let fallback = await makeFallbackFeed(locale: locale, generation: generation) else { return .unavailable }
                feed = fallback
            }
        } else {
            guard generation == startGeneration else { return .unavailable }
            guard let fallback = await makeFallbackFeed(locale: locale, generation: generation) else { return .unavailable }
            feed = fallback
        }

        guard generation == startGeneration else {
            feed.end()
            stop()
            return .unavailable
        }

        // A privacy check can begin during any of the authorization or setup awaits.
        // Only the current gate may grant the first audio buffer.
        engine.inputNode.installTap(onBus: 0, bufferSize: 4096, format: input) { @Sendable [weak self] buffer, time in
            if !feed.take(buffer, at: time) {
                Task { @MainActor [weak self] in self?.failed(generation: generation) }
            }
        }
        tapInstalled = true
        self.feed = feed
        if !isPaused && !isGatePending {
            do {
                try engine.start()
                feed.setMuted(false)
                hasUnpausedOnce = true
            } catch {
                stop()
                return .unavailable
            }
        }
        return .listening
    }

    private func makeFallbackFeed(locale: Locale, generation: UInt64) async -> OnboardAudioFeed? {
        guard let recognizer = SFSpeechRecognizer(locale: locale), recognizer.supportsOnDeviceRecognition, recognizer.isAvailable else { return nil }
        guard await Self.speechAuthorized(), generation == startGeneration else { return nil }
        let request = SFSpeechAudioBufferRecognitionRequest()
        // The recogniser's server is never used.
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        recognition = recognizer.recognitionTask(with: request) { @Sendable [weak self] result, error in
            let words: [Word]? = result?.bestTranscription.segments.compactMap { segment in
                guard segment.timestamp >= 0, segment.duration >= 0,
                    segment.timestamp + segment.duration < 1e12 else { return nil }
                let startMs = Int64((segment.timestamp * 1000).rounded(.towardZero))
                let endMs = Int64(((segment.timestamp + segment.duration) * 1000).rounded(.towardZero))
                let confidence = Double(segment.confidence)
                return Word(
                    startMs: startMs, endMs: max(startMs, endMs), text: segment.substring,
                    confidence: confidence.isFinite ? confidence : 0.95, pass: result?.isFinal == true ? 2 : 1)
            }
            let settled = result?.isFinal == true ? result?.bestTranscription.formattedString : nil
            let didFail = error != nil
            Task { @MainActor in
                guard self?.startGeneration == generation else { return }
                if let words { self?.heard(words, settled: settled) }
                if didFail { self?.failed(generation: generation) }
            }
        }
        return OnboardAudioFeed(target: .recognizer(request))
    }

    /// Holds the microphone while capture is paused or blocked, without ending the transcription.
    /// Surfaces unpause failures via `onEnd` instead of leaving the UI stuck in listening state.
    public func setPaused(_ paused: Bool) {
        isPaused = paused
        if paused {
            pendingPauseTask?.cancel()
            pendingPauseTask = nil
            isGatePending = false
            pendingEmissions.removeAll(keepingCapacity: false)
        }
        guard let feed else { return }
        if paused {
            feed.setMuted(true)
            if engine.isRunning {
                engine.pause()
            }
        } else if !isGatePending {
            resumeAudioFlow(feed: feed)
        }
    }

    /// Transiently mutes audio input while an Accessibility gate check is in flight without
    /// immediately tearing down and restarting `AVAudioEngine` (preventing CoreAudio dropouts on
    /// harmless clicks/tab switches while guaranteeing zero audio enters the recognizer while pending).
    public func setGatePending(_ pending: Bool) {
        guard let feed else {
            isGatePending = pending
            return
        }
        if pending {
            guard !isPaused, !isGatePending else { return }
            isGatePending = true
            feed.setMuted(true)
            let gen = startGeneration
            pendingPauseTask?.cancel()
            pendingPauseTask = Task { [weak self] in
                try? await Task.sleep(for: Self.pendingPauseGrace)
                guard let self, !Task.isCancelled, self.startGeneration == gen, self.isGatePending, !self.isPaused else { return }
                self.pendingPauseTask = nil
                if self.engine.isRunning {
                    self.engine.pause()
                }
            }
        } else {
            pendingPauseTask?.cancel()
            pendingPauseTask = nil
            let wasPending = isGatePending
            isGatePending = false
            guard !isPaused else {
                pendingEmissions.removeAll(keepingCapacity: false)
                return
            }
            if wasPending {
                resumeAudioFlow(feed: feed)
                let buffered = pendingEmissions
                pendingEmissions.removeAll(keepingCapacity: false)
                for item in buffered {
                    emitHeard(item.words, settled: item.settled)
                }
            }
        }
    }

    private func resumeAudioFlow(feed: OnboardAudioFeed) {
        if !engine.isRunning {
            do {
                try engine.start()
            } catch {
                failed(generation: startGeneration)
                return
            }
        }
        if !hasUnpausedOnce {
            hasUnpausedOnce = true
        }
        feed.setMuted(false)
    }

    public func stop() {
        startGeneration &+= 1
        isPaused = false
        isGatePending = false
        hasUnpausedOnce = false
        pendingPauseTask?.cancel()
        pendingPauseTask = nil
        pendingEmissions.removeAll(keepingCapacity: false)
        let existingFeed = feed
        feed = nil
        existingFeed?.setMuted(true)
        if tapInstalled {
            engine.inputNode.removeTap(onBus: 0)
            tapInstalled = false
        }
        if engine.isRunning || existingFeed != nil {
            engine.stop()
            engine.reset()
        }
        existingFeed?.end()
        recognition?.cancel()
        recognition = nil
        results?.cancel()
        results = nil
        if let analyzer {
            self.analyzer = nil
            Task { await analyzer.cancelAndFinishNow() }
        }
    }

    private func failed(generation: UInt64) {
        guard startGeneration == generation, feed != nil else { return }
        stop()
        onEnd?()
    }

    private func heard(_ words: [Word], settled: String?) {
        guard feed != nil, !isPaused else { return }
        if isGatePending {
            if pendingEmissions.count < Self.maxPendingEmissions {
                pendingEmissions.append(PendingEmission(words: words, settled: settled))
            }
            return
        }
        emitHeard(words, settled: settled)
    }

    private func emitHeard(_ words: [Word], settled: String?) {
        guard let feed, !isPaused, !isGatePending else { return }
        let clock = feed.clock
        var maxPass1End = guessedThroughMs
        var finalWords: [Word] = []
        for word in words where !word.text.isEmpty {
            // A settled word is always sent. A guess is sent the first time its stretch of audio is reached.
            guard word.pass == 2 || word.startMs >= guessedThroughMs else { continue }
            let adjStart = clock.adjustedMilliseconds(forAudioMs: word.startMs)
            let adjEnd = max(adjStart, clock.adjustedMilliseconds(forAudioMs: word.endMs))
            let adjusted = Word(startMs: adjStart, endMs: adjEnd, text: word.text, confidence: word.confidence, pass: word.pass)
            onWord(adjusted)
            if word.pass == 2, onSettledWords != nil { finalWords.append(adjusted) }
            if word.pass == 1 {
                maxPass1End = max(maxPass1End, word.endMs)
            }
        }
        guessedThroughMs = maxPass1End
        if !finalWords.isEmpty { onSettledWords?(finalWords) }
        if let settled, !settled.allSatisfy(\.isWhitespace) { onSentence?(settled) }
    }

    /// A transcriber for `locale`, only if its model is already on this Mac.
    private static func installedTranscriber(for locale: Locale) async -> SpeechTranscriber? {
        guard SpeechTranscriber.isAvailable, let supported = await SpeechTranscriber.supportedLocale(equivalentTo: locale) else { return nil }
        let installed = await SpeechTranscriber.installedLocales.map { $0.identifier(.bcp47) }
        guard installed.contains(supported.identifier(.bcp47)) else { return nil }
        return SpeechTranscriber(
            locale: supported, transcriptionOptions: [], reportingOptions: [.volatileResults], attributeOptions: [.audioTimeRange, .transcriptionConfidence])
    }

    private static func speechAuthorized() async -> Bool {
        switch SFSpeechRecognizer.authorizationStatus() {
        case .authorized: true
        case .notDetermined: await withCheckedContinuation { continuation in
            SFSpeechRecognizer.requestAuthorization { continuation.resume(returning: $0 == .authorized) }
        }
        default: false
        }
    }

    /// Converts a `CMTime` to non-negative milliseconds, returning nil for indefinite/invalid/non-finite values.
    nonisolated static func milliseconds(for time: CMTime) -> Int64? {
        guard time.isNumeric else { return nil }
        let seconds = time.seconds
        guard seconds.isFinite, seconds >= 0, seconds < 1e12 else { return nil }
        return Int64((seconds * 1000).rounded(.towardZero))
    }

    /// Each run of the transcript that has a valid numeric time is a word.
    static func words(in text: AttributedString, pass: Int) -> [Word] {
        text.runs.compactMap { run in
            guard let range = run.audioTimeRange,
                let startMs = milliseconds(for: range.start),
                let endMs = milliseconds(for: range.end)
            else { return nil }
            let word = String(text[run.range].characters).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !word.isEmpty else { return nil }
            let rawConfidence = run.transcriptionConfidence ?? 0.95
            let confidence = rawConfidence.isFinite ? rawConfidence : 0.95
            return Word(startMs: startMs, endMs: max(startMs, endMs), text: word, confidence: confidence, pass: pass)
        }
    }
}
