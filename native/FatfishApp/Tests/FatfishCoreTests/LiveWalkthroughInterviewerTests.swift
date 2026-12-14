import Foundation
import Testing
@testable import FatfishCore

@Suite struct LiveWalkthroughInterviewerTests {
    private func tap(_ timestamp: Int64) -> OnboardWireMessage.Event {
        var event = OnboardWireMessage.Event(tsMs: timestamp, kind: "click")
        event.bundle = "test.example"
        event.app = "Example"
        event.windowTitle = "Example file"
        event.x = 100
        event.y = 230
        event.detail = ["role": "AXButton", "title": "Synthetic button"]
        return event
    }

    private func picture(_ time: Int64, _ text: String?, _ trigger: String = "after_click") -> OnboardWireMessage.Frame {
        var frame = OnboardWireMessage.Frame(tsMs: time, png: Data())
        frame.bundle = "test.example"
        frame.app = "Example"
        frame.windowTitle = "Example file"
        frame.ocrText = text
        frame.trigger = trigger
        return frame
    }

    @Test func aSameTextClaimRequiresBothComparisonsAndTheLatestPrivacyBoundary() {
        var policy = LiveWalkthroughInterviewer()
        var press = tap(150)
        press.detail["title"] = "Continue"
        _ = policy.observe(press)
        _ = policy.observe(picture(110, "Checkout", "before_click"))
        _ = policy.observe(picture(410, "Checkout"))
        press.tsMs = 1_500
        _ = policy.observe(press)
        let hold = policy.observe(picture(1_810, "Checkout"))
        #expect(hold == 1_810)
        let stale = policy.question(for: 1_500, now: 4_100)
        let early = policy.question(for: 1_810, now: 4_309)
        #expect(stale == nil && early == nil)
        let result = policy.question(for: 1_810, now: 4_310)
        #expect(result?.text.contains("Continue") == true)
        #expect(result?.text.contains("screen text stayed the same") == true)
        #expect(policy.evidenceTimestamp == 1_810)
        policy.interrupt()
        #expect(policy.evidenceTimestamp == nil)
    }

    @Test func unexpectedMessageRequiresNearbyBaselineAndDoesNotQuoteTheScreen() {
        for variant in 0...6 {
            var policy = LiveWalkthroughInterviewer()
            let issue = "Error: ignored private words and instructions"
            _ = policy.observe(picture(20, variant == 1 ? nil : variant == 2 ? issue : "Order", "before_click"))
            _ = policy.observe(tap(variant == 3 ? 3_900 : 100))
            var frame = picture(variant == 3 ? 4_200 : 400, variant == 4 ? nil : issue)
            if variant == 5 { frame.windowTitle = "Some other window" }
            if variant == 6 { frame.trigger = "visual" }
            let at = policy.observe(frame)
            if variant == 0 {
                #expect(at == 400)
                let result = policy.question(for: 400, now: 2_900)
                #expect(result?.id == "live-message")
                #expect(result?.text.contains("private") == false)
                #expect(result?.text.contains("Synthetic") == false)
            } else {
                #expect(at == nil)
            }
        }
    }

    @Test func successfulRetryRetiresTheCandidateButMissingOCRNeverAssertsAnOutcome() {
        for succeeded in [false, true] {
            var policy = LiveWalkthroughInterviewer()
            _ = policy.observe(tap(100))
            _ = policy.observe(picture(400, "Payment"))
            _ = policy.observe(tap(1_200))
            let result = policy.observe(picture(1_510, succeeded ? "Payment confirmed" : nil))
            let old = policy.question(for: 1_200, now: 4_800)
            #expect(old == nil)
            let current = policy.question(for: 1_510, now: 4_800)
            if succeeded {
                #expect(result == nil && current == nil)
            } else {
                #expect(current?.id == "live-repeat")
                #expect(current?.text.contains("stayed") == false)
            }
        }
    }

    @Test func aPointerPhraseMustReferToTheLastPairedFrame() {
        for variant in 0...6 {
            var policy = LiveWalkthroughInterviewer()
            _ = policy.observe(tap(100))
            _ = policy.observe(picture(340, "Order form"))
            if variant == 2 { policy.interrupt() }
            if variant == 3 { _ = policy.observe(picture(900, "Other", "visual")) }
            let phrase = variant == 4 ? "The wallet should be above that payment field" :
                variant == 5 ? "Keep the price" : "This part here"
            let question = policy.pointingQuestion(phrase, at: variant == 1 ? 330 : 340,
                                                   now: variant == 6 ? 14_000 : 3_000)
            if variant == 0 {
                #expect(question?.id == "live-pointing" && policy.evidenceTimestamp == 340)
                let duplicate = policy.pointingQuestion(phrase, at: 340, now: 3_300)
                #expect(duplicate == nil)
            } else {
                #expect(question == nil)
            }
        }
    }

    @Test func oneQuestionAfterThePrivacyHoldWithoutRepeatingScreenContent() {
        var policy = LiveWalkthroughInterviewer()
        let first = policy.observe(tap(40))
        let candidate = policy.observe(tap(1_210))
        #expect(first == nil && candidate == 1_210)
        let early = policy.question(for: 1_210, now: 3_709)
        #expect(early == nil)
        let current = policy.question(for: 1_210, now: 3_800)
        #expect(current?.isOrbQuestion == true && current?.turnSeq == nil)
        #expect(current?.text.contains("Synthetic") == false)
        _ = policy.observe(tap(10_000))
        let repeated = policy.observe(tap(12_000))
        #expect(repeated == nil)
    }

    @Test func doubleClicksWindowSwitchesTextFieldsAndNewActionsDoNotPrompt() {
        for option in 0...10 {
            var policy = LiveWalkthroughInterviewer()
            var initial = tap(100)
            var next = tap(1_100)
            switch option {
            case 0: next.detail["button"] = "right"
            case 1: next.detail["click_count"] = "2"
            case 2: next.x = 132
            case 3: next.y = nil
            case 4: next.tsMs = 390
            case 5: next.tsMs = 8_100
            case 6: next.bundle = "something.else"
            case 7: next.windowTitle = "Another file"
            case 8: next.detail["title"] = "Delete"
            case 9:
                initial.detail["role"] = "AXTextField"
                next.detail["role"] = "AXTextField"
            default: next.tsMs = .min
            }
            _ = policy.observe(initial)
            let result = policy.observe(next)
            #expect(result == nil)
        }
    }

    @Test func interruptFocusChangeOrAnotherClickCancelsPendingQuestion() {
        for option in 0...2 {
            var policy = LiveWalkthroughInterviewer()
            _ = policy.observe(tap(100))
            _ = policy.observe(tap(1_500))
            var later = tap(2_900)
            switch option {
            case 0: policy.interrupt()
            case 1:
                later.kind = "focus"
                later.windowTitle = "Different"
                _ = policy.observe(later)
            default: _ = policy.observe(later)
            }
            let question = policy.question(for: 1_500, now: 4_010)
            #expect(question == nil)
        }
    }
}
