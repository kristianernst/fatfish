import Foundation
import Testing

@testable import FatfishCore

/// Made-up walkthrough steps, shaped like `fatfish onboard review` output. Frame `n` was captured
/// at `n * 1000` ms. No real capture, journal or person is involved.
struct InterviewStep {
    var observation: String
    var kind = "click"
    var scene = 1
    var status: String?
    var visible = ""
    var spoken = ""
    var removed: String?
    var ax: String?
    var before: Int64?
    var after: Int64?
    var action: Int64? = 1
    var moment: Int64 = 0
    var point: (frame: Int64, x: Int, y: Int)?
    var cited: [Int64] = []

    static func click(
        _ label: String, role: String = "button", in place: String = "Safari — Checkout", state: String? = nil,
        status: String? = "unchanged", before: Int64? = nil, after: Int64? = nil, at moment: Int64 = 0,
        spoken: String = "", visible: String = "", removed: String? = nil, point: (Int64, Int, Int)? = nil
    ) -> Self {
        let control = (role.isEmpty ? "" : role + " ") + "“\(label)”" + (state.map { " (\($0))" } ?? "")
        var step = Self(observation: "Clicked \(control) in \(place)", status: status, visible: visible, spoken: spoken,
            removed: removed, before: before, after: after, moment: moment)
        step.point = point.map { (frame: $0.0, x: $0.1, y: $0.2) }
        return step
    }

    var frames: [Int64] { [before, after, point?.frame].compactMap { $0 } + cited }

    var json: [String: Any] {
        var object: [String: Any] = [
            "scene": scene, "kind": kind, "observation": observation, "visible": visible, "spoken": spoken, "momentMs": moment,
        ]
        object["visibleStatus"] = status
        object["removedVisible"] = removed
        object["axDetail"] = ax
        object["beforeFrame"] = before
        object["afterFrame"] = after
        object["actionSeq"] = action
        if !cited.isEmpty { object["citedFrames"] = cited }
        if let point { object["clickPoint"] = ["frameSeq": point.frame, "x": point.x, "y": point.y, "width": 640, "height": 400] }
        return object
    }
}

enum InterviewFixture {
    static func review(
        _ steps: [InterviewStep], turns: [[String: Any]] = [], missing: Set<Int64> = [], pinned: [Int64] = [],
        proposal: String? = nil
    ) throws -> WalkthroughReview {
        let frames = Set(steps.flatMap(\.frames)).subtracting(missing).sorted()
        var object: [String: Any] = [
            "sessionUuid": "synthetic", "slug": "synthetic-walkthrough", "status": "stopped",
            "steps": steps.map(\.json), "turns": turns, "pinnedFrames": pinned,
            "frameRefs": frames.map { [$0 * 1000, $0] },
        ]
        if let proposal {
            object["status"] = "ready_for_confirm"
            object["proposal"] = proposal
        }
        return try JSONDecoder().decode(WalkthroughReview.self, from: JSONSerialization.data(withJSONObject: object))
    }

    static func ask(_ steps: [InterviewStep], brief: TaskBrief = TaskBrief(title: "Task brief"), turns: [[String: Any]] = [],
                    missing: Set<Int64> = [], pinned: [Int64] = []) throws -> [OnboardPrompt] {
        WalkthroughInterviewer.questions(for: try review(steps, turns: turns, missing: missing, pinned: pinned), brief: brief)
    }

    static func confirmed(_ text: String, in section: TaskBrief.Section) -> TaskBrief {
        var brief = TaskBrief(title: "Task brief")
        brief.add(text, to: section, state: .confirmed)
        return brief
    }

    /// Three clicks on the same "Pay now" button with nothing new to read afterwards.
    static func retries(_ statuses: [String] = ["unchanged", "unchanged", "unchanged"], label: String = "Pay now") -> [InterviewStep] {
        statuses.enumerated().map { index, status in
            let frame = Int64(index + 1)
            return .click(label, status: status, before: frame, after: frame + 1, at: Int64(index) * 2_000,
                point: (frame, 320 + index, 344 - index))
        }
    }
}

@Suite struct WalkthroughInterviewerSignalTests {
    @Test func aControlRetriedWithNoVisibleChangeAsksWhatWasExpected() throws {
        let asked = try InterviewFixture.ask(InterviewFixture.retries())
        #expect(asked.count == 1)
        let prompt = try #require(asked.first)
        #expect(prompt.id == "local-retry-4")
        #expect(prompt.section == .doneWhen && prompt.frameSeq == 4 && prompt.turnSeq == nil)
        #expect(prompt.text == "You clicked “Pay now” 3 times and the screen text stayed the same. What did you expect to happen?")
    }

    @Test func aRetryAfterAVisibleFirstClickOnlyClaimsTheRepeatsChangedNothing() throws {
        let asked = try InterviewFixture.ask(InterviewFixture.retries(["snapshot", "unchanged"]))
        #expect(asked.map(\.text) == ["You clicked “Pay now” again and the screen text stayed the same. What did you expect to happen?"])
    }

    @Test func noOCRIsNeverReportedAsNoChange() throws {
        let unread = try InterviewFixture.ask(InterviewFixture.retries(["missing_ocr", "missing_ocr", "no_after_frame"]))
        let prompt = try #require(unread.first)
        #expect(prompt.id.hasPrefix("local-unread-"))
        #expect(prompt.text == "You clicked “Pay now” 3 times, but fatfish could not read the screen text afterwards. What did you expect to happen?")
        #expect(!prompt.text.contains("stayed the same"))

        let mixed = try InterviewFixture.ask(InterviewFixture.retries(["unchanged", "unchanged", "snapshot"]))
        #expect(mixed.first?.text.contains("could not compare the screen text") == true)
        #expect(mixed.first?.text.contains("stayed the same") == false)
    }

    @Test func aRetryThatEventuallyChangedTheScreenIsNotAStuckControl() throws {
        var steps = InterviewFixture.retries(["unchanged", "diff"])
        steps[1].visible = "Order confirmed · Receipt sent"
        let asked = try InterviewFixture.ask(steps)
        #expect(!asked.contains { $0.id.contains("retry") || $0.id.contains("unread") })
        #expect(asked.first?.text == "New text mentioning “confirmed” appeared after you clicked “Pay now”. Is that what done looks like?")
        #expect(asked.first?.section == .doneWhen)
    }

    @Test func sameLabelInAnotherWindowIsAnotherControl() throws {
        let asked = try InterviewFixture.ask([
            .click("Save", in: "Notes — Draft", before: 1, after: 2, at: 0),
            .click("Save", in: "Pages — Report", before: 3, after: 4, at: 2_000),
        ])
        #expect(asked.isEmpty)
    }

    @Test func aToggleThatChangedStateIsNotARetry() throws {
        let asked = try InterviewFixture.ask([
            .click("Dark mode", role: "toggle", in: "Settings — Display", state: "on", before: 1, after: 2),
            .click("Dark mode", role: "toggle", in: "Settings — Display", state: "off", before: 2, after: 3, at: 2_000),
        ])
        #expect(asked.isEmpty)
    }

    @Test func twoButtonsWithTheSameLabelFarApartAreTwoControls() throws {
        let asked = try InterviewFixture.ask([
            .click("OK", before: 1, after: 2, point: (1, 100, 100)),
            .click("OK", before: 2, after: 3, at: 2_000, point: (2, 500, 300)),
        ])
        #expect(asked.isEmpty)
    }

    @Test func unlabelledClicksOnTheSameSpotAreARetry() throws {
        func blind(_ frame: Int64, x: Int) -> InterviewStep {
            var step = InterviewStep(observation: "Clicked in Preview — Invoice", status: "unchanged", before: frame, after: frame + 1,
                moment: frame * 1_000)
            step.point = (frame: frame, x: x, y: 200)
            return step
        }
        let asked = try InterviewFixture.ask([blind(1, x: 400), blind(2, x: 410)])
        #expect(asked.first?.text == "You clicked the same spot 2 times and the screen text stayed the same. What did you expect to happen?")
        // Without click points there is no telling it was the same place.
        var far = [blind(1, x: 400), blind(2, x: 410)]
        far[0].point = nil
        #expect(try InterviewFixture.ask(far).isEmpty)
    }

    @Test func clickingIntoAFieldAgainIsNotARetry() throws {
        let asked = try InterviewFixture.ask([
            .click("Card number", role: "field", before: 1, after: 2),
            .click("Card number", role: "field", before: 2, after: 3, at: 2_000),
        ])
        #expect(asked.isEmpty)
    }

    @Test(arguments: [
        ("Kartennummer ungültig · Bitte prüfen", "ungültig"),
        ("Feltet er påkrævet", "påkrævet"),
        ("Número de tarjeta inválido", "inválido"),
        ("Något gick fel", "fel"),
        ("カード番号は必須です", "必須"),
        ("卡号无效", "无效"),
        ("Card number is invalid", "invalid"),
    ])
    func aMessageThatAppearedAfterAClickIsAskedAboutByItsCueWordOnly(line: String, cue: String) throws {
        let asked = try InterviewFixture.ask([.click("Weiter", status: "diff", before: 1, after: 2, visible: line)])
        let prompt = try #require(asked.first)
        #expect(prompt.id == "local-message-2" && prompt.section == .goal && prompt.frameSeq == 2)
        #expect(prompt.text == "A message mentioning “\(cue)” appeared after you clicked “Weiter”. Is that what needs fixing?")
        // The rest of the captured line stays out of the question.
        for word in line.split(separator: " ") where String(word) != cue && word.count > 3 {
            #expect(!prompt.text.contains(String(word)))
        }
    }

    @Test func aSettledGoalTurnsTheMessageIntoADoneWhenQuestion() throws {
        let brief = InterviewFixture.confirmed("Accept four-digit security codes at checkout", in: .goal)
        let asked = try InterviewFixture.ask([.click("Continue", status: "diff", before: 1, after: 2, visible: "Security code invalid")],
            brief: brief)
        #expect(asked.map(\.section) == [.doneWhen])
        #expect(asked.first?.text == "A message mentioning “invalid” appeared after you clicked “Continue”. What should happen instead?")
    }

    @Test func onlyAComparedChangeIsCalledNew() throws {
        let snapshot = try InterviewFixture.ask([.click("Pay now", status: "snapshot", after: 2, visible: "Payment error")])
        #expect(snapshot.first?.text.hasPrefix("After you clicked “Pay now”, the screen showed a message mentioning “error”.") == true)
        #expect(snapshot.first?.text.contains("appeared") == false)

        var viewed = InterviewStep(observation: "Screen changed in Safari — Checkout", kind: "visual", status: "diff",
            visible: "Payment error", before: 1, after: 2)
        viewed.action = nil
        let frameOnly = try InterviewFixture.ask([viewed])
        #expect(frameOnly.first?.text.hasPrefix("A new message mentioning “error” is on this screen.") == true)
        #expect(frameOnly.first?.text.contains("after you") == false)

        viewed.status = "snapshot"
        #expect(try InterviewFixture.ask([viewed]).isEmpty, "a message that was simply there is not news")
    }

    @Test func aMessageThatClearedAsksWhetherThatIsDone() throws {
        let step = InterviewStep.click("Save", status: "cleared", before: 1, after: 2, spoken: "now save", removed: "Name is required")
        let asked = try InterviewFixture.ask([step])
        #expect(asked.first?.text == "The message mentioning “required” was gone after you clicked “Save”. Is that what done looks like?")
        let settled = InterviewFixture.confirmed("The form saves without a warning", in: .doneWhen)
        #expect(try InterviewFixture.ask([step], brief: settled).isEmpty)
    }

    @Test func oneUnchangedClickIsOnlyAskedAboutWhenThePersonSaidItDidNothing() throws {
        #expect(try InterviewFixture.ask([.click("Export", before: 1, after: 2)]).isEmpty)
        for said in ["Nothing happens when I press it", "den virker ikke", "es geht nicht", "没反应"] {
            let asked = try InterviewFixture.ask([.click("Export", before: 1, after: 2, spoken: said)])
            #expect(asked.map(\.id) == ["local-stuck-2"], "\(said)")
            #expect(asked.first?.text == "The screen text stayed the same after you clicked “Export”. What did you expect to happen?")
        }
    }

    @Test(arguments: [
        ("this is wrong here", "here", TaskBrief.Section.goal, "What exactly should the agent look at there?"),
        ("leave this as it is", "this", .doNotTouch, "What exactly must stay as it is?"),
        ("esto debería ser verde", "esto", .doneWhen, "What exactly should it show?"),
        ("ここがおかしい", "ここ", .goal, "What exactly should the agent look at there?"),
        ("det her skal ikke ændres", "det her", .doNotTouch, "What exactly must stay as it is?"),
        ("this should be green", "this", .doneWhen, "What exactly should it show?"),
        ("ne pas toucher ça", "ça", .doNotTouch, "What exactly must stay as it is?"),
    ])
    func pointingWordsAskWhatThePictureMeant(said: String, cue: String, section: TaskBrief.Section, tail: String) throws {
        let asked = try InterviewFixture.ask([
            .click("Total", status: "snapshot", before: 1, after: 2, spoken: said, visible: "Subtotal · Total", point: (1, 40, 60)),
        ])
        let prompt = try #require(asked.first)
        #expect(prompt.id == "local-pointing-1", "the frame with the click marker")
        #expect(prompt.section == section)
        #expect(prompt.text == "You said “\(cue)” while clicking “Total”. \(tail)")
    }

    @Test func narrationThatNamesItsSubjectIsNotAskedAbout() throws {
        let named = InterviewStep.click("Total", status: "snapshot", before: 1, after: 2, spoken: "this total is wrong here")
        #expect(try InterviewFixture.ask([named]).isEmpty)
        let determiner = InterviewStep.click("Apply", status: "snapshot", before: 1, after: 2, spoken: "this button looks off")
        #expect(try InterviewFixture.ask([determiner]).isEmpty)
        let detailed = InterviewStep.click("Apply", status: "snapshot", before: 1, after: 2,
            spoken: "here the discount banner overlaps the shipping estimate and pushes checkout below the fold")
        #expect(try InterviewFixture.ask([detailed]).isEmpty)
    }

    @Test func pointingAtAPinnedScreenSaysSo() throws {
        var pinned = InterviewStep(observation: "Pinned frame in Figma — Checkout", kind: "pinned", status: "snapshot",
            visible: "Checkout", spoken: "hier", after: 5)
        pinned.action = nil
        let asked = try InterviewFixture.ask([pinned], pinned: [5])
        #expect(asked.map(\.text) == ["You said “hier” on this pinned screen. What exactly should the agent look at there?"])
    }

    @Test(arguments: [("maybe we keep the old layout", "maybe"), ("peut-être l’ancienne version", "peut-être"), ("たぶん大丈夫", "たぶん")])
    func uncertaintyAsksWhatIsStillOpen(said: String, cue: String) throws {
        let asked = try InterviewFixture.ask([.click("Compact view", status: "snapshot", before: 1, after: 2, spoken: said)])
        let prompt = try #require(asked.first)
        #expect(prompt.section == .openQuestions && prompt.id == "local-unsure-2")
        #expect(prompt.text == "You said “\(cue)” while clicking “Compact view”. What is still undecided there?")
    }

    @Test func somethingDoneInSilenceAsksWhy() throws {
        var pinned = InterviewStep(observation: "Pinned frame in Linear — Checkout bugs", kind: "pinned", status: "snapshot",
            visible: "Checkout", after: 3)
        pinned.action = nil
        #expect(try InterviewFixture.ask([pinned], pinned: [3]).map(\.text) == ["You pinned this screen. Why does it matter for the task?"])

        let archive = InterviewStep.click("Archive", in: "Mail — Inbox", status: "diff", before: 1, after: 2, visible: "Moved to Archive")
        #expect(try InterviewFixture.ask([archive]).map(\.text) == ["Why did you click “Archive” here?"])

        // Narration elsewhere in the scene may already explain it.
        var talk = InterviewStep(observation: "Narration", kind: "narration", spoken: "clearing out old threads first")
        talk.action = nil
        let explained = try InterviewFixture.ask([archive, talk])
        #expect(!explained.contains { $0.section == .why })
    }

    @Test func theLastChangeAsksWhetherItIsTheResult() throws {
        let asked = try InterviewFixture.ask([
            .click("Publish", in: "Ghost — Draft", status: "diff", before: 1, after: 2, spoken: "and now publish it",
                visible: "Visible to readers"),
        ])
        #expect(asked.map(\.id) == ["local-last-2"])
        #expect(asked.first?.text == "The screen text changed after your last click, on “Publish”. Is that what done looks like?")
    }

    @Test func internationalLabelsAreQuotedAsWritten() throws {
        for label in ["Betal nu", "支払う", "ادفع الآن", "Zur Kasse"] {
            let asked = try InterviewFixture.ask(InterviewFixture.retries(["unchanged", "unchanged"], label: label))
            #expect(asked.first?.text == "You clicked “\(label)” 2 times and the screen text stayed the same. What did you expect to happen?")
        }
    }
}
