import AVFoundation
import Speech
import Testing

@testable import FatfishOnboard

/// Synthetic PCM and the real sample-rate converter. No engine, device, model
/// or microphone permission is involved in these tests.
@Suite struct OnboardAudioFeedTests {
    private struct Fixture {
        let input: AVAudioPCMBuffer
        let stream: AsyncStream<AnalyzerInput>
        let continuation: AsyncStream<AnalyzerInput>.Continuation
        let feed: OnboardAudioFeed

        init() throws {
            let from = try #require(AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1))
            let to = try #require(AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000, channels: 1, interleaved: true))
            let converter = try #require(AVAudioConverter(from: from, to: to))
            let buffer = try #require(AVAudioPCMBuffer(pcmFormat: from, frameCapacity: 4800))
            buffer.frameLength = 4800
            let samples = try #require(buffer.floatChannelData?[0])
            for i in 0..<4800 {
                samples[i] = 0.1 * sin(Float(i) * 2 * .pi * 440 / 48_000)
            }
            input = buffer
            (stream, continuation) = OnboardAudioFeed.inputStream()
            feed = OnboardAudioFeed(target: .analyzer(continuation, converter, to))
        }

        func at(_ ms: Int) -> AVAudioTime {
            AVAudioTime(hostTime: AVAudioTime.hostTime(forSeconds: Double(ms) / 1000))
        }

        func resume(_ ms: Int) {
            feed.setMuted(false, hostTime: at(ms).hostTime, wallMs: Int64(ms))
        }

        func delivered() async -> Int {
            var count = 0
            for await _ in stream { count += 1 }
            return count
        }
    }

    @Test func onlyWholeBuffersFromTheCurrentOpenIntervalAdvanceSpeech() async throws {
        let f = try Fixture()
        #expect(f.feed.take(f.input, at: f.at(500)))
        #expect(f.feed.currentAudioMs == 0)
        f.resume(1000)
        #expect(f.feed.take(f.input, at: f.at(970)))
        #expect(f.feed.currentAudioMs == 0)
        #expect(f.feed.take(f.input, at: f.at(1010)))
        let first = f.feed.currentAudioMs
        // Core Audio primes the converter. Count the samples the analyzer
        // receives, including any variation in priming across macOS versions.
        #expect(first > 0)
        #expect(first <= 100)
        #expect(f.feed.clock.adjustedMilliseconds(forAudioMs: 1) == 11)

        f.feed.setMuted(true)
        #expect(!f.feed.clock.isAudioActive)
        #expect(f.feed.take(f.input, at: f.at(1110)))
        f.resume(1260)
        // The tap calls back after resume with audio that began during mute.
        #expect(f.feed.take(f.input, at: f.at(1210)))
        #expect(f.feed.currentAudioMs == first)
        #expect(f.feed.take(f.input, at: f.at(1310)))
        #expect(f.feed.clock.adjustedMilliseconds(forAudioMs: first + 1) == 311)
        #expect(f.feed.clock.adjustedMilliseconds(forAudioMs: 1) == 11)
        let second = f.feed.currentAudioMs
        #expect(abs(second - 2 * first) <= 1)
        f.feed.end()
        f.resume(1500)
        #expect(f.feed.take(f.input, at: f.at(1520)))
        #expect(f.feed.currentAudioMs == second)
        var inputs = f.stream.makeAsyncIterator()
        let accepted = try #require(await inputs.next())
        let pcm = accepted.buffer
        #expect(pcm.format.sampleRate == 16_000)
        #expect(first == Int64((Double(pcm.frameLength) / 16).rounded()))
        #expect(await inputs.next() != nil)
        #expect(await inputs.next() == nil)
    }

    @Test func unsupportedAnalyzerFormatsFailBeforeConstructingAnInput() throws {
        let f = try Fixture()
        let float = try #require(AVAudioFormat(standardFormatWithSampleRate: 16_000, channels: 1))
        let converter = try #require(AVAudioConverter(from: f.input.format, to: float))
        let feed = OnboardAudioFeed(target: .analyzer(f.continuation, converter, float))
        feed.setMuted(false, hostTime: f.at(1000).hostTime, wallMs: 1000)
        #expect(!feed.take(f.input, at: f.at(1010)))
        #expect(feed.currentAudioMs == 0)
        feed.end()
    }

    @Test func rapidRechecksAndRepeatedResumeDoNotAccumulateDrift() async throws {
        let f = try Fixture()
        for i in 0..<10 {
            let start = 1000 + i * 250
            f.resume(start)
            f.resume(start + 100)
            let boundary = f.feed.currentAudioMs
            #expect(f.feed.take(f.input, at: f.at(start + 5)))
            #expect(f.feed.clock.adjustedMilliseconds(forAudioMs: boundary + 1) == Int64(i * 250 + 6))
            f.feed.setMuted(true)
        }
        f.feed.end()
        #expect(await f.delivered() == 10)
    }

    @Test func slowAnalyzerStopsOnceWithoutChargingTheDroppedBuffer() async throws {
        let f = try Fixture()
        f.resume(1000)
        for i in 0..<12 {
            #expect(f.feed.take(f.input, at: f.at(1000 + 100 * i)))
        }
        let accepted = f.feed.currentAudioMs
        #expect(accepted > 1100)
        #expect(!f.feed.take(f.input, at: f.at(2200)))
        f.resume(2300)
        #expect(f.feed.take(f.input, at: f.at(2300)))
        #expect(f.feed.currentAudioMs == accepted)
        f.feed.end()
        #expect(await f.delivered() == 12)
    }

    @Test func endedInputAndMissingTimeAreNeverCounted() throws {
        let f = try Fixture()
        f.resume(1000)
        f.input.frameLength = 0
        #expect(f.feed.take(f.input, at: f.at(1000)))
        f.input.frameLength = 4800
        f.continuation.finish()
        #expect(!f.feed.take(f.input, at: f.at(1100)))
        #expect(f.feed.currentAudioMs == 0)
        f.feed.end()

        let g = try Fixture()
        g.resume(2000)
        #expect(!g.feed.take(g.input, at: AVAudioTime(sampleTime: 4096, atRate: 48_000)))
        #expect(g.feed.currentAudioMs == 0)
        g.feed.end()
    }
}
