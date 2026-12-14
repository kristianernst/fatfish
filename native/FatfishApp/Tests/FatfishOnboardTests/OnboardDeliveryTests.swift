import FatfishCore
import Testing

@testable import FatfishOnboard

@Suite struct OnboardSpeechDraftTests {
    private func word(_ text: String, _ start: Int64, pass: Int = 2) -> OnboardSpeechCapture.Word {
        .init(startMs: start, endMs: start + 100, text: text, confidence: 1, pass: pass)
    }

    @Test func aPendingCheckCannotReleaseAnAnswerEvenOnStop() {
        var draft = OnboardSpeechDraft()
        draft.receive([word("Express", 10), word("checkout", 100)], listeningSince: 5_000,
                      closedThrough: 0, section: .why, evidence: 42)
        #expect(draft.nextReleaseMs == 7_701)
        #expect(draft.release(at: 7_700, gateOpen: true).isEmpty)
        #expect(draft.release(at: 9_000, gateOpen: false, finishing: true).isEmpty)
        draft.discard(since: 5_200)
        #expect(draft.release(at: 10_000, gateOpen: true).isEmpty)
    }

    @Test func aDelayedFinalCallbackCannotBringBackWordsFromBeforeABlock() {
        var draft = OnboardSpeechDraft()
        draft.receive([word("Before", 200), word("after", 600)], listeningSince: 5_000,
                      closedThrough: 5_300, section: .goal, evidence: nil)
        draft.receive([word("provisional", 900, pass: 1)], listeningSince: 5_000,
                      closedThrough: 5_300, section: .goal, evidence: nil)
        #expect(draft.nextReleaseMs == nil)
        draft.receive([word("New", 700), word("phrase", 900)], listeningSince: 5_000,
                      closedThrough: 5_300, section: .doneWhen, evidence: 80)
        let guesses = draft.release(at: 8_501, gateOpen: true)
        #expect(guesses.map(\.text) == ["New phrase"])
        #expect(guesses.first?.section == .doneWhen)
        #expect(guesses.first?.evidence == 80)
        #expect(draft.nextReleaseMs == nil)
    }

    @Test func stopKeepsRecentSafeSpeechAndRejectsCredentialFragments() {
        var draft = OnboardSpeechDraft()
        draft.receive([word("ghp_", 10), word("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 100)],
                      listeningSince: 5_000, closedThrough: 0, section: .why, evidence: nil)
        draft.receive([word("Use", 150), word("ghp_", 250), word("abcdefgh", 350)],
                      listeningSince: 5_000, closedThrough: 0, section: .why, evidence: nil)
        draft.receive([word("Ready", 500)], listeningSince: 5_000,
                      closedThrough: 0, section: .goal, evidence: nil)
        #expect(draft.release(at: 5_600, gateOpen: true, finishing: true).map(\.text) == ["Ready"])
    }

    @Test func aLabelCannotHideSplitTokenBoundaries() {
        #expect(!OnboardCapturedText.canShow("Use Bearer abcdefgh ijklmnop"))
        #expect(!OnboardCapturedText.canShow("Copy sk- proj- abcdefgh here"))
        #expect(!OnboardCapturedText.canShow("Go\0back"))
        #expect(OnboardCapturedText.canShow("Use the checkout button to continue"))
    }
}

@Suite struct OnboardDeliveryTests {
    @Test func aRecheckCanSurviveLaterOCRCompletionsButNeverAnotherGate() {
        var q = OnboardKeyframeQueue<String>(capacity: 3)
        #expect(q.enqueue("before", click: true) == nil)
        let original = q.revision
        #expect(q.enqueue("after", click: true) == nil)
        #expect(q.revision == original)
        q.invalidateCheck()
        #expect(q.revision != original)
        #expect(q.dequeue() == "before")
        #expect(q.dequeue() == "after")
        #expect(q.dequeue() == nil)
    }

    @Test func aDwellCannotDisplaceEitherHalfOfAClick() {
        var q = OnboardKeyframeQueue<String>(capacity: 2)
        #expect(q.enqueue("before", click: true) == nil)
        let original = q.revision
        #expect(q.enqueue("dwell", click: false) == nil)
        #expect(q.enqueue("after", click: true) == "dwell")
        #expect(q.enqueue("dwell2", click: false) == "dwell2")
        #expect(q.revision == original)
        #expect(q.dequeue() == "before")
        #expect(q.dequeue() == "after")
    }

    @Test func evictingTheHeadInvalidatesItsInFlightCheck() {
        var q = OnboardKeyframeQueue<Int>(capacity: 2)
        #expect(q.enqueue(1, click: true) == nil)
        let original = q.revision
        #expect(q.enqueue(2, click: true) == nil)
        #expect(q.enqueue(3, click: true) == 1)
        #expect(q.revision != original)
        #expect(q.first == 2)
        #expect(q.count == 2)
    }

    @Test func aSlowAccessibilityCheckDoesNotShortenTheLookback() {
        var interval = OnboardPrivacyInterval()
        interval.begin(at: 10_000)
        interval.begin(at: 10_300)
        #expect(interval.cutoff(at: 11_400) == 7_500)
        interval.resolve()
        #expect(interval.cutoff(at: 12_000) == 9_500)
    }
}

@Suite struct OnboardSamplingTests {
    @Test func aStillInFlightAllowsOneFreshSettleRequest() {
        var requests = OnboardStillRequests()
        let started = requests.request()
        let overlapping = requests.request()
        let overlappingAgain = requests.request()
        let retry = requests.finish()
        let exhausted = requests.finish()
        #expect(started && !overlapping && !overlappingAgain)
        #expect(retry && !exhausted)

        let resumed = requests.request()
        let pending = requests.request()
        requests.cancelPending()
        let retryAfterClose = requests.finish()
        #expect(resumed && !pending && !retryAfterClose)
    }

    @Test func aDelayedFrameKeepsItsTimeBeforeTheClick() {
        let time = OnboardSampleTiming.timestamp(wallMs: 1_100, hostSeconds: 100, sampleSeconds: 99.790)
        #expect(time == 890)
        #expect(OnboardSampleTiming.timestamp(wallMs: 1_100, hostSeconds: 100, sampleSeconds: .nan) == nil)
        #expect(OnboardSampleTiming.timestamp(wallMs: 1_100, hostSeconds: 100, sampleSeconds: 80) == nil)
    }
}
