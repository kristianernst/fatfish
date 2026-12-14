@preconcurrency import AVFoundation
import FatfishCore
import Speech

/// Abstraction over `AVAudioEngine` so route-change, interruption, pause/resume, and tap recovery
/// can be verified deterministically without opening real microphone hardware.
@MainActor
package protocol OnboardAudioEngineDriver: AnyObject {
    var isRunning: Bool { get }
    var notificationObject: AnyObject? { get }
    func inputFormat() -> AVAudioFormat
    func installInputTap(
        bufferSize: AVAudioFrameCount,
        format: AVAudioFormat,
        handler: @escaping @Sendable (AVAudioPCMBuffer, AVAudioTime) -> Void
    )
    func removeInputTap()
    func start() throws
    func pause()
    func stopAndReset()
}

@MainActor
private final class LiveAudioEngineDriver: OnboardAudioEngineDriver {
    private let engine = AVAudioEngine()

    var isRunning: Bool { engine.isRunning }
    var notificationObject: AnyObject? { engine }

    func inputFormat() -> AVAudioFormat {
        engine.inputNode.outputFormat(forBus: 0)
    }

    func installInputTap(
        bufferSize: AVAudioFrameCount,
        format: AVAudioFormat,
        handler: @escaping @Sendable (AVAudioPCMBuffer, AVAudioTime) -> Void
    ) {
        engine.inputNode.installTap(onBus: 0, bufferSize: bufferSize, format: format, block: handler)
    }

    func removeInputTap() {
        engine.inputNode.removeTap(onBus: 0)
    }

    func start() throws {
        try engine.start()
    }

    func pause() {
        engine.pause()
    }

    func stopAndReset() {
        engine.stop()
        engine.reset()
    }
}

/// Bounded pending speech emission queue used while Accessibility `.gatePending` is in flight.
/// Coalesces consecutive volatile (`pass == 1`) updates and evicts volatile updates before ever
/// dropping finalized (`pass == 2`) settled sentences.
package struct OnboardPendingSpeechBuffer: Sendable {
    package struct Entry: Equatable, Sendable {
        package let words: [OnboardSpeechCapture.Word]
        package let settled: String?

        package var isVolatileOnly: Bool {
            settled == nil && words.allSatisfy { $0.pass == 1 }
        }
    }

    private var entries: [Entry] = []
    private let capacity: Int

    package init(capacity: Int = 64) {
        self.capacity = max(1, capacity)
    }

    package var count: Int { entries.count }
    package var isEmpty: Bool { entries.isEmpty }

    package mutating func append(words: [OnboardSpeechCapture.Word], settled: String?) {
        let entry = Entry(words: words, settled: settled)
        if entry.isVolatileOnly, let last = entries.last, last.isVolatileOnly {
            entries[entries.count - 1] = entry
            return
        }
        if entries.count >= capacity {
            if let volatileIdx = entries.firstIndex(where: \.isVolatileOnly) {
                entries.remove(at: volatileIdx)
            } else {
                entries.removeFirst()
            }
        }
        entries.append(entry)
    }

    package mutating func drain() -> [Entry] {
        let out = entries
        entries.removeAll(keepingCapacity: false)
        return out
    }

    package mutating func clear() {
        entries.removeAll(keepingCapacity: false)
    }
}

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

    private static let defaultPendingPauseGrace = Duration.milliseconds(200)
    private static let defaultRouteSettleDelay = DispatchTimeInterval.milliseconds(80)
    private static let defaultRouteLossGraceDelay = DispatchTimeInterval.milliseconds(350)
    private static let maxPendingEmissions = 64
    private static let maxRouteRetries = 2

    private let onWord: @MainActor (Word) -> Void
    private let onSentence: (@MainActor (String) -> Void)?
    private let onSettledWords: (@MainActor ([Word]) -> Void)?
    private let onEnd: (@MainActor () -> Void)?
    private let engine: any OnboardAudioEngineDriver
    private let notificationCenter: NotificationCenter
    private let pendingPauseGrace: Duration
    private let routeSettleDelay: DispatchTimeInterval
    private let routeLossGraceDelay: DispatchTimeInterval
    private var configChangeObserver: (any NSObjectProtocol)?
    private var feed: OnboardAudioFeed?
    private var results: Task<Void, Never>?
    private var analyzer: SpeechAnalyzer?
    private var fallbackRecognizer: SFSpeechRecognizer?
    private var recognition: SFSpeechRecognitionTask?
    private var isStarting = false
    private var startGeneration: UInt64 = 0
    private var tapInstalled = false
    private var isPaused = false
    private var isGatePending = false
    private var routeChangePending = false
    private var routeRetryCount = 0
    private var pendingPauseTask: Task<Void, Never>?
    private var routeRecoveryTask: DispatchWorkItem?
    private var pendingEmissions = OnboardPendingSpeechBuffer(capacity: maxPendingEmissions)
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
        self.engine = LiveAudioEngineDriver()
        self.notificationCenter = .default
        self.pendingPauseGrace = Self.defaultPendingPauseGrace
        self.routeSettleDelay = Self.defaultRouteSettleDelay
        self.routeLossGraceDelay = Self.defaultRouteLossGraceDelay
    }

    package init(
        engine: any OnboardAudioEngineDriver,
        notificationCenter: NotificationCenter,
        pendingPauseGrace: Duration = .milliseconds(40),
        routeSettleDelay: DispatchTimeInterval = .milliseconds(20),
        routeLossGraceDelay: DispatchTimeInterval = .milliseconds(40),
        onWord: @escaping @MainActor (Word) -> Void,
        onSentence: (@MainActor (String) -> Void)? = nil,
        onSettledWords: (@MainActor ([Word]) -> Void)? = nil,
        onEnd: (@MainActor () -> Void)? = nil
    ) {
        self.onWord = onWord
        self.onSentence = onSentence
        self.onSettledWords = onSettledWords
        self.onEnd = onEnd
        self.engine = engine
        self.notificationCenter = notificationCenter
        self.pendingPauseGrace = pendingPauseGrace
        self.routeSettleDelay = routeSettleDelay
        self.routeLossGraceDelay = routeLossGraceDelay
    }

    isolated deinit { stop() }

    public var isListening: Bool { feed != nil }
    /// Exact wall-clock millisecond anchor captured when the audio feed first opened.
    public var firstAudioWallMs: Int64? { feed?.firstWallMs }

    func startSynthetic(feed: OnboardAudioFeed, startPaused: Bool = false) -> Availability {
        guard self.feed == nil, !isStarting else { return self.feed != nil ? .listening : .unavailable }
        startGeneration &+= 1
        let generation = startGeneration
        isPaused = startPaused
        isGatePending = false
        routeChangePending = false
        routeRetryCount = 0
        hasUnpausedOnce = false
        guessedThroughMs = 0
        pendingEmissions.clear()
        pendingPauseTask?.cancel()
        pendingPauseTask = nil
        routeRecoveryTask?.cancel()
        routeRecoveryTask = nil

        let liveInput = engine.inputFormat()
        guard liveInput.sampleRate > 0, liveInput.channelCount > 0, feed.rebind(inputFormat: liveInput) else {
            feed.end()
            return .unavailable
        }
        installTap(feed: feed, format: liveInput, generation: generation)
        self.feed = feed
        installConfigurationChangeObserver(generation: generation)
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

    package func deliverSyntheticWords(_ words: [Word], settled: String? = nil) {
        heard(words, settled: settled)
    }

    public func start(locale: Locale = .current, startPaused: Bool = false) async -> Availability {
        guard feed == nil, !isStarting else { return feed != nil ? .listening : .unavailable }
        isStarting = true
        defer { isStarting = false }
        startGeneration &+= 1
        let generation = startGeneration
        isPaused = startPaused
        isGatePending = false
        routeChangePending = false
        routeRetryCount = 0
        hasUnpausedOnce = false
        pendingEmissions.clear()
        pendingPauseTask?.cancel()
        pendingPauseTask = nil
        routeRecoveryTask?.cancel()
        routeRecoveryTask = nil

        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: break
        case .notDetermined: guard await AVCaptureDevice.requestAccess(for: .audio) else { return .denied }
        default: return .denied
        }
        guard generation == startGeneration else { return .unavailable }

        let input = engine.inputFormat()
        guard input.sampleRate > 0, input.channelCount > 0 else { return .unavailable }
        guessedThroughMs = 0

        let feed: OnboardAudioFeed
        if let transcriber = await Self.installedTranscriber(for: locale) {
            guard generation == startGeneration else { return .unavailable }
            if let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber], considering: input),
                generation == startGeneration, OnboardAudioFeed.canAnalyze(format),
                let converter = OnboardAudioFeed.makeConverter(from: input, to: format)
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
                switch await makeFallbackFeed(locale: locale, generation: generation) {
                case .success(let fallback): feed = fallback
                case .failure(let refusal): return refusal.availability
                }
            }
        } else {
            guard generation == startGeneration else { return .unavailable }
            switch await makeFallbackFeed(locale: locale, generation: generation) {
            case .success(let fallback): feed = fallback
            case .failure(let refusal): return refusal.availability
            }
        }

        guard generation == startGeneration else {
            feed.end()
            stop()
            return .unavailable
        }

        // Re-read hardware input format right before installing the tap: an audio route switch
        // during the async permission or model setup awaits would otherwise crash installTap.
        let liveInput = engine.inputFormat()
        guard liveInput.sampleRate > 0, liveInput.channelCount > 0,
            feed.rebind(inputFormat: liveInput)
        else {
            feed.end()
            stop()
            return .unavailable
        }

        // A privacy check can begin during any of the authorization or setup awaits.
        // Only the current gate may grant the first audio buffer.
        installTap(feed: feed, format: liveInput, generation: generation)
        self.feed = feed
        installConfigurationChangeObserver(generation: generation)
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

    private enum FallbackFailure: Error {
        case denied
        case unavailable

        var availability: Availability {
            switch self {
            case .denied: .denied
            case .unavailable: .unavailable
            }
        }
    }

    private func makeFallbackFeed(locale: Locale, generation: UInt64) async -> Result<OnboardAudioFeed, FallbackFailure> {
        guard let recognizer = SFSpeechRecognizer(locale: locale), recognizer.supportsOnDeviceRecognition, recognizer.isAvailable else {
            return .failure(.unavailable)
        }
        guard await Self.speechAuthorized() else { return .failure(.denied) }
        guard generation == startGeneration else { return .failure(.unavailable) }
        fallbackRecognizer = recognizer
        let request = makeFallbackRequest()
        startFallbackTask(recognizer: recognizer, request: request, generation: generation, audioOffsetMs: 0)
        return .success(OnboardAudioFeed(target: .recognizer(request)))
    }

    private func makeFallbackRequest() -> SFSpeechAudioBufferRecognitionRequest {
        let request = SFSpeechAudioBufferRecognitionRequest()
        // The recogniser's server is never used.
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        return request
    }

    private func startFallbackTask(
        recognizer: SFSpeechRecognizer,
        request: SFSpeechAudioBufferRecognitionRequest,
        generation: UInt64,
        audioOffsetMs: Int64
    ) {
        recognition = recognizer.recognitionTask(with: request) { @Sendable [weak self] result, error in
            let words: [Word]? = result?.bestTranscription.segments.compactMap { segment in
                guard segment.timestamp >= 0, segment.duration >= 0,
                    segment.timestamp + segment.duration < 1e12 else { return nil }
                let startMs = audioOffsetMs + Int64((segment.timestamp * 1000).rounded(.towardZero))
                let endMs = audioOffsetMs + Int64(((segment.timestamp + segment.duration) * 1000).rounded(.towardZero))
                let confidence = Double(segment.confidence)
                return Word(
                    startMs: startMs, endMs: max(startMs, endMs), text: segment.substring,
                    confidence: confidence.isFinite ? confidence : 0.95, pass: result?.isFinal == true ? 2 : 1)
            }
            let isFinal = result?.isFinal == true
            let settled = isFinal ? result?.bestTranscription.formattedString : nil
            let didFail = error != nil
            Task { @MainActor in
                guard let self, self.startGeneration == generation else { return }
                if let words { self.heard(words, settled: settled) }
                if didFail {
                    self.failed(generation: generation)
                } else if isFinal {
                    self.rollOverFallbackTask(generation: generation)
                }
            }
        }
    }

    /// When macOS ends a long on-device `SFSpeechRecognitionTask` with `isFinal == true`,
    /// roll over to a fresh request anchored at `feed.currentAudioMs` instead of going silently deaf.
    private func rollOverFallbackTask(generation: UInt64) {
        guard startGeneration == generation, let feed else { return }
        guard let recognizer = fallbackRecognizer, recognizer.supportsOnDeviceRecognition, recognizer.isAvailable else {
            failed(generation: generation)
            return
        }
        let nextOffset = feed.currentAudioMs
        guessedThroughMs = max(guessedThroughMs, nextOffset)
        let nextRequest = makeFallbackRequest()
        feed.replaceRecognizerRequest(nextRequest)
        startFallbackTask(recognizer: recognizer, request: nextRequest, generation: generation, audioOffsetMs: nextOffset)
    }

    private func installTap(feed: OnboardAudioFeed, format: AVAudioFormat, generation: UInt64) {
        if tapInstalled {
            engine.removeInputTap()
            tapInstalled = false
        }
        engine.installInputTap(bufferSize: 4096, format: format) { @Sendable [weak self] buffer, time in
            if !feed.take(buffer, at: time) {
                Task { @MainActor [weak self] in self?.failed(generation: generation) }
            }
        }
        tapInstalled = true
    }

    private func installConfigurationChangeObserver(generation: UInt64) {
        if let existing = configChangeObserver {
            notificationCenter.removeObserver(existing)
            configChangeObserver = nil
        }
        configChangeObserver = notificationCenter.addObserver(
            forName: .AVAudioEngineConfigurationChange,
            object: engine.notificationObject,
            queue: nil
        ) { [weak self] _ in
            if Thread.isMainThread {
                MainActor.assumeIsolated { self?.handleConfigurationChange(generation: generation) }
            } else {
                DispatchQueue.main.async {
                    MainActor.assumeIsolated { self?.handleConfigurationChange(generation: generation) }
                }
            }
        }
    }

    private func handleConfigurationChange(generation: UInt64) {
        guard startGeneration == generation, let feed else { return }
        feed.setMuted(true)
        if tapInstalled {
            engine.removeInputTap()
            tapInstalled = false
        }
        engine.stopAndReset()
        routeChangePending = true
        routeRetryCount = 0
        scheduleRouteRecovery(generation: generation, delay: routeSettleDelay)
    }

    /// A busy cooperative pool must not delay restarting the input device. Configuration changes
    /// and teardown already run on the main queue, so schedule the cancellable retry there too.
    private func scheduleRouteRecovery(generation: UInt64, delay: DispatchTimeInterval) {
        routeRecoveryTask?.cancel()
        let retry = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.startGeneration == generation, self.routeChangePending else { return }
                self.routeRecoveryTask = nil
                self.recoverAudioRoute(generation: generation)
            }
        }
        routeRecoveryTask = retry
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: retry)
    }

    private func recoverAudioRoute(generation: UInt64) {
        guard startGeneration == generation, let feed else { return }
        let newInput = engine.inputFormat()
        guard newInput.sampleRate > 0, newInput.channelCount > 0 else {
            if routeRetryCount < Self.maxRouteRetries {
                routeRetryCount += 1
                scheduleRouteRecovery(generation: generation, delay: routeLossGraceDelay)
            } else {
                routeChangePending = false
                failed(generation: generation)
            }
            return
        }
        guard feed.rebind(inputFormat: newInput) else {
            routeChangePending = false
            failed(generation: generation)
            return
        }
        installTap(feed: feed, format: newInput, generation: generation)
        routeChangePending = false
        guard !isPaused && !isGatePending else {
            routeRetryCount = 0
            return
        }
        do {
            try engine.start()
            if !hasUnpausedOnce { hasUnpausedOnce = true }
            feed.setMuted(false)
            routeRetryCount = 0
        } catch {
            if tapInstalled {
                engine.removeInputTap()
                tapInstalled = false
            }
            engine.stopAndReset()
            if routeRetryCount < Self.maxRouteRetries {
                routeRetryCount += 1
                routeChangePending = true
                scheduleRouteRecovery(generation: generation, delay: routeLossGraceDelay)
            } else {
                failed(generation: generation)
            }
        }
    }

    /// Holds the microphone while capture is paused or blocked, without ending the transcription.
    /// Surfaces unpause failures via `onEnd` instead of leaving the UI stuck in listening state.
    public func setPaused(_ paused: Bool) {
        isPaused = paused
        if paused {
            pendingPauseTask?.cancel()
            pendingPauseTask = nil
            isGatePending = false
            pendingEmissions.clear()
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
            let grace = pendingPauseGrace
            pendingPauseTask?.cancel()
            pendingPauseTask = Task { [weak self] in
                try? await Task.sleep(for: grace)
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
                pendingEmissions.clear()
                return
            }
            if wasPending {
                resumeAudioFlow(feed: feed)
                for item in pendingEmissions.drain() {
                    emitHeard(item.words, settled: item.settled)
                }
            }
        }
    }

    private func resumeAudioFlow(feed: OnboardAudioFeed) {
        if routeChangePending {
            // Audio route reconfiguration is settling; `recoverAudioRoute` will start the engine
            // with the newly-rebound tap and converter once CoreAudio finishes switching.
            return
        }
        if !tapInstalled {
            recoverAudioRoute(generation: startGeneration)
            return
        }
        if !engine.isRunning {
            do {
                try engine.start()
            } catch {
                // Retry once through route recovery in case CoreAudio changed hardware format
                // right before the configuration-change notification reached the main actor.
                if tapInstalled {
                    engine.removeInputTap()
                    tapInstalled = false
                }
                engine.stopAndReset()
                if routeRetryCount < Self.maxRouteRetries {
                    routeRetryCount += 1
                    routeChangePending = true
                    scheduleRouteRecovery(generation: startGeneration, delay: routeSettleDelay)
                } else {
                    failed(generation: startGeneration)
                }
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
        routeChangePending = false
        routeRetryCount = 0
        hasUnpausedOnce = false
        if let observer = configChangeObserver {
            notificationCenter.removeObserver(observer)
            configChangeObserver = nil
        }
        pendingPauseTask?.cancel()
        pendingPauseTask = nil
        routeRecoveryTask?.cancel()
        routeRecoveryTask = nil
        pendingEmissions.clear()
        let existingFeed = feed
        feed = nil
        existingFeed?.setMuted(true)
        if tapInstalled {
            engine.removeInputTap()
            tapInstalled = false
        }
        if engine.isRunning || existingFeed != nil {
            engine.stopAndReset()
        }
        existingFeed?.end()
        recognition?.cancel()
        recognition = nil
        fallbackRecognizer = nil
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
            pendingEmissions.append(words: words, settled: settled)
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
