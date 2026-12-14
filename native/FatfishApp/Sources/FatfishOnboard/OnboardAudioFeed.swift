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
                clock.noteResumed(atWallMs: resumedWallMs + Int64((elapsed * 1000).rounded()))
            }
            audioSeconds += seconds
        }
    }

    private let target: Target
    private let gate = OSAllocatedUnfairLock(initialState: Gate())
    private var converterEpoch: UInt64?

    init(target: Target) { self.target = target }

    var clock: OnboardSpeechClock { gate.withLock { $0.clock } }
    var currentAudioMs: Int64 { gate.withLock { $0.audioMs } }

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
        case .recognizer(let request):
            // Only the tap appends to this non-Sendable request. end() takes
            // this same lock before closing it from the main actor.
            return gate.withLockUnchecked { state in
                guard state.openedAt == epoch else { return true }
                request.append(buffer)
                state.record(seconds: Double(buffer.frameLength) / rate, at: start)
                return true
            }
        case .analyzer(let continuation, let converter, let format):
            let dstRate = format.sampleRate
            guard Self.canAnalyze(format), dstRate.isFinite, dstRate > 0 else { return fail(epoch) }
            let estimated = (Double(buffer.frameLength) * dstRate / rate).rounded(.up) + 1
            guard estimated.isFinite, estimated > 0, estimated < Double(UInt32.max / 2),
                let converted = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(estimated))
            else { return fail(epoch) }
            if converterEpoch != epoch {
                // A resampler retains its tail even if the previous output was rejected.
                converter.reset()
                converterEpoch = epoch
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
            guard error == nil, result != .error else { return fail(epoch) }
            guard converted.frameLength > 0 else { return true }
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
        case .recognizer(let request): request.endAudio()
        }
    }
}
