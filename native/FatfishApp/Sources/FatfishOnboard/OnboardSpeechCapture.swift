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
        /// Milliseconds since listening began.
        public let startMs: Int64
        public let endMs: Int64
        public let text: String
        public let confidence: Double
        public let pass: Int
    }

    private let onWord: @MainActor (Word) -> Void
    private let onSentence: @MainActor (String) -> Void
    private let engine = AVAudioEngine()
    private var feed: Feed?
    private var results: Task<Void, Never>?
    private var analyzer: SpeechAnalyzer?
    private var recognition: SFSpeechRecognitionTask?
    /// Where the fast pass has got to, so a guess is sent once and not again each time it is revised.
    private var guessedThroughMs: Int64 = 0

    /// `onWord` gets every word with its time; `onSentence` gets each settled stretch of speech.
    public init(onWord: @escaping @MainActor (Word) -> Void, onSentence: @escaping @MainActor (String) -> Void) {
        self.onWord = onWord
        self.onSentence = onSentence
    }

    public var isListening: Bool { feed != nil }

    public func start(locale: Locale = .current) async -> Availability {
        guard feed == nil else { return .listening }
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: break
        case .notDetermined: guard await AVCaptureDevice.requestAccess(for: .audio) else { return .denied }
        default: return .denied
        }
        let input = engine.inputNode.outputFormat(forBus: 0)
        guard input.sampleRate > 0, input.channelCount > 0 else { return .unavailable }
        guessedThroughMs = 0

        let feed: Feed
        if let transcriber = await Self.installedTranscriber(for: locale),
            let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber], considering: input),
            let converter = AVAudioConverter(from: input, to: format)
        {
            let (inputs, continuation) = AsyncStream<AnalyzerInput>.makeStream()
            let analyzer = SpeechAnalyzer(modules: [transcriber])
            do {
                try await analyzer.start(inputSequence: inputs)
            } catch {
                return .unavailable
            }
            self.analyzer = analyzer
            results = Task { [weak self] in
                do {
                    for try await result in transcriber.results {
                        self?.heard(Self.words(in: result.text, pass: result.isFinal ? 2 : 1), settled: result.isFinal ? String(result.text.characters) : nil)
                    }
                } catch {
                    self?.stop()
                }
            }
            feed = Feed(target: .analyzer(continuation, converter, format))
        } else {
            guard let recognizer = SFSpeechRecognizer(locale: locale), recognizer.supportsOnDeviceRecognition, recognizer.isAvailable else { return .unavailable }
            guard await Self.speechAuthorized() else { return .denied }
            let request = SFSpeechAudioBufferRecognitionRequest()
            // The recogniser's server is never used.
            request.requiresOnDeviceRecognition = true
            request.shouldReportPartialResults = true
            recognition = recognizer.recognitionTask(with: request) { [weak self] result, error in
                let words = result?.bestTranscription.segments.map {
                    Word(
                        startMs: Int64($0.timestamp * 1000), endMs: Int64(($0.timestamp + $0.duration) * 1000), text: $0.substring,
                        confidence: Double($0.confidence), pass: result?.isFinal == true ? 2 : 1)
                }
                let settled = result?.isFinal == true ? result?.bestTranscription.formattedString : nil
                let failed = error != nil
                Task { @MainActor in
                    if let words { self?.heard(words, settled: settled) }
                    if failed { self?.stop() }
                }
            }
            feed = Feed(target: .recognizer(request))
        }

        engine.inputNode.installTap(onBus: 0, bufferSize: 4096, format: input) { buffer, _ in feed.take(buffer) }
        do {
            try engine.start()
        } catch {
            self.feed = feed
            stop()
            return .unavailable
        }
        self.feed = feed
        return .listening
    }

    /// Holds the microphone while capture is paused, without ending the transcription.
    public func setPaused(_ paused: Bool) {
        guard feed != nil else { return }
        if paused { engine.pause() } else { try? engine.start() }
    }

    public func stop() {
        guard let feed else { return }
        self.feed = nil
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        feed.end()
        recognition?.finish()
        recognition = nil
        results?.cancel()
        results = nil
        if let analyzer {
            self.analyzer = nil
            Task { await analyzer.cancelAndFinishNow() }
        }
    }

    private func heard(_ words: [Word], settled: String?) {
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

    /// Each run of the transcript that has a time is a word.
    private static func words(in text: AttributedString, pass: Int) -> [Word] {
        text.runs.compactMap { run in
            guard let range = run.audioTimeRange else { return nil }
            let word = String(text[run.range].characters).trimmingCharacters(in: .whitespacesAndNewlines)
            return word.isEmpty ? nil : Word(
                startMs: Int64(range.start.seconds * 1000), endMs: Int64(range.end.seconds * 1000), text: word,
                confidence: run.transcriptionConfidence ?? 0.95, pass: pass)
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
            var given = false
            var error: NSError?
            converter.convert(to: converted, error: &error) { _, status in
                // One buffer in per call: the converter keeps its own tail between calls.
                status.pointee = given ? .noDataNow : .haveData
                defer { given = true }
                return given ? nil : buffer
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
