@preconcurrency import AVFoundation
import FatfishCore
import os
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
        /// Milliseconds since listening began.
        public let startMs: Int64
        public let endMs: Int64
        public let text: String
        public let confidence: Double
        public let pass: Int
    }

    private let onWord: @MainActor (Word) -> Void
    private let onSentence: @MainActor (String) -> Void
    private let onEnd: (@MainActor () -> Void)?
    private let engine = AVAudioEngine()
    private var feed: Feed?
    private var results: Task<Void, Never>?
    private var analyzer: SpeechAnalyzer?
    private var recognition: SFSpeechRecognitionTask?
    private var isStarting = false
    private var startGeneration: UInt64 = 0
    private var tapInstalled = false
    private var isPaused = false
    /// Where the fast pass has got to, so a guess is sent once and not again each time it is revised.
    private var guessedThroughMs: Int64 = 0

    /// `onWord` gets every word with its time; `onSentence` gets each settled stretch of speech;
    /// `onEnd` fires when speech stops unexpectedly on a recognition error.
    public init(
        onWord: @escaping @MainActor (Word) -> Void,
        onSentence: @escaping @MainActor (String) -> Void,
        onEnd: (@MainActor () -> Void)? = nil
    ) {
        self.onWord = onWord
        self.onSentence = onSentence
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

        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: break
        case .notDetermined: guard await AVCaptureDevice.requestAccess(for: .audio) else { return .denied }
        default: return .denied
        }
        guard generation == startGeneration else { return .unavailable }

        let input = engine.inputNode.outputFormat(forBus: 0)
        guard input.sampleRate > 0, input.channelCount > 0 else { return .unavailable }
        guessedThroughMs = 0

        let feed: Feed
        if let transcriber = await Self.installedTranscriber(for: locale) {
            guard generation == startGeneration else { return .unavailable }
            if let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber], considering: input),
                generation == startGeneration,
                let converter = AVAudioConverter(from: input, to: format)
            {
                let (inputs, continuation) = AsyncStream<AnalyzerInput>.makeStream()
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
                            self?.heard(Self.words(in: result.text, pass: result.isFinal ? 2 : 1), settled: result.isFinal ? String(result.text.characters) : nil)
                        }
                    } catch {
                        self?.failed(generation: generation)
                    }
                }
                feed = Feed(target: .analyzer(continuation, converter, format))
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

        engine.inputNode.installTap(onBus: 0, bufferSize: 4096, format: input) { buffer, _ in feed.take(buffer) }
        tapInstalled = true
        self.feed = feed
        if !isPaused {
            do {
                try engine.start()
            } catch {
                stop()
                return .unavailable
            }
        }
        return .listening
    }

    private func makeFallbackFeed(locale: Locale, generation: UInt64) async -> Feed? {
        guard let recognizer = SFSpeechRecognizer(locale: locale), recognizer.supportsOnDeviceRecognition, recognizer.isAvailable else { return nil }
        guard await Self.speechAuthorized(), generation == startGeneration else { return nil }
        let request = SFSpeechAudioBufferRecognitionRequest()
        // The recogniser's server is never used.
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        recognition = recognizer.recognitionTask(with: request) { [weak self] result, error in
            let words: [Word]? = result?.bestTranscription.segments.compactMap { segment in
                guard segment.timestamp.isFinite, segment.duration.isFinite, segment.timestamp >= 0, segment.duration >= 0 else { return nil }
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
                if let words { self?.heard(words, settled: settled) }
                if didFail { self?.failed(generation: generation) }
            }
        }
        return Feed(target: .recognizer(request))
    }

    /// Holds the microphone while capture is paused or blocked, without ending the transcription.
    /// Surfaces unpause failures via `onEnd` instead of leaving the UI stuck in listening state.
    public func setPaused(_ paused: Bool) {
        isPaused = paused
        guard feed != nil else { return }
        if paused {
            engine.pause()
        } else {
            do {
                try engine.start()
            } catch {
                failed(generation: startGeneration)
            }
        }
    }

    public func stop() {
        startGeneration &+= 1
        isPaused = false
        let existingFeed = feed
        feed = nil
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
        for word in words where !word.text.isEmpty {
            // A settled word is always sent. A guess is sent the first time its stretch of audio is reached.
            guard word.pass == 2 || word.startMs >= guessedThroughMs else { continue }
            onWord(word)
        }
        if let last = words.last, last.pass == 1 { guessedThroughMs = max(guessedThroughMs, last.endMs) }
        if let settled, !settled.allSatisfy(\.isWhitespace) { onSentence(settled) }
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

/// Where the microphone's buffers go. The tap calls `take` on the audio thread, one buffer at a
/// time, and nothing else touches the converter: that is what makes this safe to send there.
private final class Feed: @unchecked Sendable {
    enum Target {
        case analyzer(AsyncStream<AnalyzerInput>.Continuation, AVAudioConverter, AVAudioFormat)
        case recognizer(SFSpeechAudioBufferRecognitionRequest)
    }

    private let target: Target

    init(target: Target) {
        self.target = target
    }

    func take(_ buffer: AVAudioPCMBuffer) {
        switch target {
        case .recognizer(let request):
            request.append(buffer)
        case .analyzer(let continuation, let converter, let format):
            let capacity = AVAudioFrameCount((Double(buffer.frameLength) * format.sampleRate / buffer.format.sampleRate).rounded(.up)) + 1
            guard let converted = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return }
            let given = OSAllocatedUnfairLock(initialState: false)
            var error: NSError?
            converter.convert(to: converted, error: &error) { _, status in
                // One buffer in per call: the converter keeps its own tail between calls.
                let alreadyGiven = given.withLock { state -> Bool in
                    let previous = state
                    state = true
                    return previous
                }
                status.pointee = alreadyGiven ? .noDataNow : .haveData
                return alreadyGiven ? nil : buffer
            }
            if error == nil, converted.frameLength > 0 { continuation.yield(AnalyzerInput(buffer: converted)) }
        }
    }

    func end() {
        switch target {
        case .analyzer(let continuation, _, _): continuation.finish()
        case .recognizer(let request): request.endAudio()
        }
    }
}
