@preconcurrency import AVFoundation
import os
import Speech

/// The engine calls take serially on its audio thread. Only that thread touches
/// the converter. The main actor can close the gate at any point in conversion.
final class OnboardAudioFeed: @unchecked Sendable {
    enum Target {
        case analyzer(AsyncStream<AnalyzerInput>.Continuation, AVAudioConverter, AVAudioFormat)
        case recognizer(SFSpeechAudioBufferRecognitionRequest)
    }

    /// About one second at 48 kHz with the 4096-frame input tap. A stalled
    /// analyzer must not accumulate the rest of the walkthrough in memory.
    static func inputStream() -> (stream: AsyncStream<AnalyzerInput>, continuation: AsyncStream<AnalyzerInput>.Continuation) {
        AsyncStream.makeStream(bufferingPolicy: .bufferingOldest(12))
    }

    /// AnalyzerInput traps instead of returning an error for incompatible PCM.
    static func canAnalyze(_ format: AVAudioFormat) -> Bool {
        format.commonFormat == .pcmFormatInt16 && format.channelCount == 1
    }

    private struct Gate: Sendable {
        var ended = false
        var failed = false
        var openedAt: UInt64?
        var firstWallMs: Int64?
        var resumedWallMs: Int64 = 0
        var audioSeconds: Double = 0
        var clock = OnboardSpeechClock()

        var audioMs: Int64 { Int64((audioSeconds * 1000).rounded()) }

        mutating func record(seconds: Double, at time: UInt64) {
            if !clock.isAudioActive, let openedAt {
                let elapsed = AVAudioTime.seconds(forHostTime: time - openedAt)
                let elapsedMs: Int64 = (elapsed.isFinite && elapsed >= 0) ? Int64((elapsed * 1000).rounded()) : 0
                clock.noteResumed(atWallMs: resumedWallMs + elapsedMs)
            }
            audioSeconds += seconds
        }
    }

    private struct Pipeline: @unchecked Sendable {
        var converter: AVAudioConverter?
        var converterFormat: AVAudioFormat?
        var converterEpoch: UInt64?
        var recognizerRequest: SFSpeechAudioBufferRecognitionRequest?
        var recognizerBaseFormat: AVAudioFormat?
    }

    private let target: Target
    private let gate = OSAllocatedUnfairLock(initialState: Gate())
    private let pipeline: OSAllocatedUnfairLock<Pipeline>

    init(target: Target) {
        self.target = target
        switch target {
        case .analyzer(_, let converter, let format):
            self.pipeline = OSAllocatedUnfairLock(initialState: Pipeline(
                converter: converter,
                converterFormat: format,
                converterEpoch: nil,
                recognizerRequest: nil,
                recognizerBaseFormat: nil
            ))
        case .recognizer(let request):
            self.pipeline = OSAllocatedUnfairLock(initialState: Pipeline(
                converter: nil,
                converterFormat: nil,
                converterEpoch: nil,
                recognizerRequest: request,
                recognizerBaseFormat: nil
            ))
        }
    }

    var clock: OnboardSpeechClock { gate.withLock { $0.clock } }
    var currentAudioMs: Int64 { gate.withLock { $0.audioMs } }
    var firstWallMs: Int64? { gate.withLock { $0.firstWallMs } }

    /// Rebinds the audio resampler after an `AVAudioEngineConfigurationChange` route switch
    /// without tearing down the active `SpeechAnalyzer` stream or losing clock alignment.
    @discardableResult
    func rebind(inputFormat: AVAudioFormat) -> Bool {
        guard inputFormat.sampleRate.isFinite, inputFormat.sampleRate > 0, inputFormat.channelCount > 0 else {
            return false
        }
        switch target {
        case .analyzer(_, _, let dstFormat):
            guard Self.canAnalyze(dstFormat),
                let fresh = Self.makeConverter(from: inputFormat, to: dstFormat)
            else { return false }
            pipeline.withLock { state in
                state.converter = fresh
                state.converterFormat = dstFormat
                state.converterEpoch = nil
            }
            return true
        case .recognizer:
            return pipeline.withLock { state -> Bool in
                if let base = state.recognizerBaseFormat, !Self.formatsMatch(inputFormat, base) {
                    guard let fresh = Self.makeConverter(from: inputFormat, to: base) else { return false }
                    state.converter = fresh
                    state.converterFormat = base
                    state.converterEpoch = nil
                } else {
                    if state.recognizerBaseFormat == nil {
                        state.recognizerBaseFormat = inputFormat
                    }
                    state.converter = nil
                    state.converterFormat = nil
                    state.converterEpoch = nil
                }
                return true
            }
        }
    }

    /// Configures a converter for arbitrary hardware input formats (including stereo USB mics and
    /// multi-channel audio interfaces) down to mono `SpeechAnalyzer` PCM without failing conversion.
    static func makeConverter(from inputFormat: AVAudioFormat, to dstFormat: AVAudioFormat) -> AVAudioConverter? {
        guard let converter = AVAudioConverter(from: inputFormat, to: dstFormat) else { return nil }
        if inputFormat.channelCount > dstFormat.channelCount {
            if dstFormat.channelCount == 1, inputFormat.channelCount == 2 {
                converter.downmix = true
            } else {
                converter.channelMap = (0..<Int(dstFormat.channelCount)).map { NSNumber(value: $0) }
            }
        }
        return converter
    }

    /// Rolls over the fallback `SFSpeechAudioBufferRecognitionRequest` cleanly when macOS
    /// ends a long recognition task with `isFinal == true`, preserving the shared audio clock.
    func replaceRecognizerRequest(_ nextRequest: SFSpeechAudioBufferRecognitionRequest) {
        guard case .recognizer = target else { return }
        let oldRequest: SFSpeechAudioBufferRecognitionRequest? = gate.withLockUnchecked { state in
            guard !state.ended, !state.failed else { return nil }
            return pipeline.withLockUnchecked { p in
                let old = p.recognizerRequest
                p.recognizerRequest = nextRequest
                p.converterEpoch = nil
                return old
            }
        }
        oldRequest?.endAudio()
    }

    private static func formatsMatch(_ lhs: AVAudioFormat, _ rhs: AVAudioFormat) -> Bool {
        lhs.sampleRate == rhs.sampleRate
            && lhs.channelCount == rhs.channelCount
            && lhs.commonFormat == rhs.commonFormat
            && lhs.isInterleaved == rhs.isInterleaved
    }

    func setMuted(
        _ muted: Bool, hostTime: UInt64 = mach_absolute_time(),
        wallMs: Int64 = Int64(Date.now.timeIntervalSince1970 * 1000)
    ) {
        gate.withLock { state in
            guard !state.ended, !state.failed else { return }
            if muted {
                guard state.openedAt != nil, let first = state.firstWallMs else { return }
                state.openedAt = nil
                // The gap starts at the end of the last accepted sample. A
                // buffer still in the converter will be dropped on delivery.
                let end = state.clock.adjustedMilliseconds(forAudioMs: state.audioMs)
                state.clock.notePaused(atWallMs: first + end, audioMs: state.audioMs)
            } else {
                guard state.openedAt == nil else { return }
                state.openedAt = hostTime
                state.resumedWallMs = wallMs
                if state.firstWallMs == nil {
                    // Include tap latency up to the first whole buffer.
                    state.firstWallMs = wallMs
                    state.clock.noteResumed(atWallMs: wallMs)
                    state.clock.notePaused(atWallMs: wallMs, audioMs: 0)
                }
            }
        }
    }

    /// False signals input failure once. A muted or superseded buffer is an
    /// expected drop. It contributes no time to the recognizer's audio clock.
    func take(_ buffer: AVAudioPCMBuffer, at time: AVAudioTime) -> Bool {
        guard let epoch = gate.withLock({ $0.openedAt }) else { return true }
        guard time.isHostTimeValid else { return fail(epoch) }
        let start = time.hostTime
        guard start >= epoch, buffer.frameLength > 0 else { return true }
        let rate = buffer.format.sampleRate
        guard rate.isFinite, rate > 0 else { return fail(epoch) }

        switch target {
        case .recognizer:
            let converted: AVAudioPCMBuffer?
            let maybeConverted: (buffer: AVAudioPCMBuffer?, mismatch: Bool, failed: Bool) = pipeline.withLock { state in
                if state.recognizerBaseFormat == nil {
                    state.recognizerBaseFormat = buffer.format
                }
                guard let converter = state.converter, let dstFormat = state.converterFormat else {
                    return (buffer, false, false)
                }
                guard Self.formatsMatch(buffer.format, converter.inputFormat) else {
                    return (nil, true, false)
                }
                guard let out = Self.convertBuffer(buffer, using: converter, to: dstFormat, epoch: epoch, lastEpoch: &state.converterEpoch) else {
                    return (nil, false, true)
                }
                return (out, false, false)
            }
            if maybeConverted.mismatch { return true }
            if maybeConverted.failed { return fail(epoch) }
            converted = maybeConverted.buffer
            guard let readyBuffer = converted, readyBuffer.frameLength > 0 else { return true }
            let readyRate = readyBuffer.format.sampleRate
            guard readyRate.isFinite, readyRate > 0 else { return fail(epoch) }
            // Only the tap appends to this non-Sendable request. end() and replaceRecognizerRequest()
            // take this same lock before closing it from the main actor.
            return gate.withLockUnchecked { state in
                guard state.openedAt == epoch else { return true }
                guard let request = pipeline.withLockUnchecked({ $0.recognizerRequest }) else { return true }
                request.append(readyBuffer)
                state.record(seconds: Double(readyBuffer.frameLength) / readyRate, at: start)
                return true
            }
        case .analyzer(let continuation, _, let format):
            let dstRate = format.sampleRate
            guard Self.canAnalyze(format), dstRate.isFinite, dstRate > 0 else { return fail(epoch) }
            let conversion: (buffer: AVAudioPCMBuffer?, mismatch: Bool, failed: Bool) = pipeline.withLock { state in
                guard let converter = state.converter else { return (nil, false, true) }
                guard Self.formatsMatch(buffer.format, converter.inputFormat) else {
                    // A racing buffer from the previous tap format during route reconfiguration is
                    // dropped harmlessly instead of fatally failing speech capture.
                    return (nil, true, false)
                }
                guard let out = Self.convertBuffer(buffer, using: converter, to: format, epoch: epoch, lastEpoch: &state.converterEpoch) else {
                    return (nil, false, true)
                }
                return (out, false, false)
            }
            if conversion.mismatch { return true }
            if conversion.failed { return fail(epoch) }
            guard let converted = conversion.buffer, converted.frameLength > 0 else { return true }
            let input = AnalyzerInput(buffer: converted)
            return gate.withLock { state in
                guard state.openedAt == epoch else { return true }
                guard case .enqueued = continuation.yield(input) else {
                    state.failed = true
                    state.openedAt = nil
                    return false
                }
                state.record(seconds: Double(converted.frameLength) / dstRate, at: start)
                return true
            }
        }
    }

    private static func convertBuffer(
        _ buffer: AVAudioPCMBuffer,
        using converter: AVAudioConverter,
        to format: AVAudioFormat,
        epoch: UInt64,
        lastEpoch: inout UInt64?
    ) -> AVAudioPCMBuffer? {
        let rate = buffer.format.sampleRate
        let dstRate = format.sampleRate
        guard rate.isFinite, rate > 0, dstRate.isFinite, dstRate > 0 else { return nil }
        let estimated = (Double(buffer.frameLength) * dstRate / rate).rounded(.up) + 1
        guard estimated.isFinite, estimated > 0, estimated < Double(UInt32.max / 2),
            let converted = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(estimated))
        else { return nil }
        if lastEpoch != epoch {
            // A resampler retains its tail even if the previous output was rejected.
            converter.reset()
            lastEpoch = epoch
        }
        let given = OSAllocatedUnfairLock(initialState: false)
        var error: NSError?
        let result = converter.convert(to: converted, error: &error) { _, status in
            let alreadyGiven = given.withLock { state in
                defer { state = true }
                return state
            }
            status.pointee = alreadyGiven ? .noDataNow : .haveData
            return alreadyGiven ? nil : buffer
        }
        guard error == nil, result != .error else { return nil }
        return converted
    }

    private func fail(_ epoch: UInt64) -> Bool {
        gate.withLock { state in
            guard state.openedAt == epoch else { return true }
            state.failed = true
            state.openedAt = nil
            return false
        }
    }

    func end() {
        let finish = gate.withLock { state in
            guard !state.ended else { return false }
            state.openedAt = nil
            state.ended = true
            return true
        }
        guard finish else { return }
        switch target {
        case .analyzer(let continuation, _, _): continuation.finish()
        case .recognizer:
            let activeRequest = pipeline.withLockUnchecked { state -> SFSpeechAudioBufferRecognitionRequest? in
                defer { state.recognizerRequest = nil }
                return state.recognizerRequest
            }
            activeRequest?.endAudio()
        }
    }
}
