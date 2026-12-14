import Foundation

/// One question during a demo, after the same privacy delay as the recorder.
/// Keep only a pair of taps and a summary of the last screen. The text of a
/// question comes from a fixed vocabulary, never from OCR or a transcript.
public struct LiveWalkthroughInterviewer: Sendable {
    private struct Tap: Sendable {
        let at: Int64
        let scope: Int
        let control: Int
        let x, y: Int
        let name: String?
        let repeated: Bool
        let priorUnchanged: Bool
        var before: Reading?
        var after: Reading?

        var unchanged: Bool {
            guard let before, let after, let digest = before.digest else { return false }
            return digest == after.digest
        }
    }

    private struct Reading: Sendable {
        let at: Int64
        let scope: Int
        let digest: Int?
        let problem, success: Bool

        init(_ frame: OnboardWireMessage.Frame) {
            at = frame.tsMs
            scope = identity(frame.app, frame.bundle, frame.windowTitle, frame.url)
            guard let text = frame.ocrText, text.utf8.count <= 8_192,
                  !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                digest = nil
                problem = false
                success = false
                return
            }
            digest = text.hashValue
            problem = WalkthroughInterviewer.Cues.trouble(in: text) != nil
            success = WalkthroughInterviewer.Cues.success.first(in: text) != nil
        }
    }

    private static let commonActions = Set(["Continue", "Next", "Save", "Submit", "Apply", "Export", "Retry", "Send"])
    private static func identity(_ app: String, _ bundle: String, _ title: String, _ url: String) -> Int {
        var key = Hasher()
        key.combine(app)
        key.combine(bundle)
        key.combine(title)
        key.combine(url)
        return key.finalize()
    }

    private var last: Tap?
    private var screen: Reading?
    private var eligible: Int64?
    private var pointing = false
    private var asked = false

    /// A recorder sequence is only assigned once the holdback has elapsed.
    /// The caller can resolve the timestamp against retained frames at review.
    public private(set) var evidenceTimestamp: Int64?

    public init() {}

    public mutating func interrupt() {
        last = nil
        screen = nil
        eligible = nil
        pointing = false
        evidenceTimestamp = nil
    }

    /// The returned time is the *latest* piece of evidence. Its own privacy
    /// interval must elapse before showing anything, even for delayed OCR.
    public mutating func observe(_ event: OnboardWireMessage.Event) -> Int64? {
        guard !asked, event.kind == "focus" || event.kind == "click" else { return nil }
        let scope = Self.identity(event.app, event.bundle, event.windowTitle, event.url)
        if event.kind == "focus" {
            if scope != (last?.scope ?? screen?.scope) { interrupt() }
            return nil
        }
        let previous = last
        let earlier = screen
        interrupt()
        guard event.tsMs >= 0, !event.bundle.isEmpty,
              !event.windowTitle.isEmpty || event.detail["share"] == "window",
              event.detail["button"] == nil || event.detail["button"] == "left",
              event.detail["click_count"] == nil || event.detail["click_count"] == "1",
              let x = event.x, let y = event.y, (0..<8192).contains(x), (0..<8192).contains(y) else { return nil }
        let role = event.detail["role"] ?? ""
        guard ["", "AXButton", "AXLink", "AXMenuItem", "AXPopUpButton"].contains(role) else { return nil }
        var control = Hasher()
        control.combine(role)
        control.combine(event.detail["title"])
        let key = control.finalize()
        let repeated = previous.map {
            $0.scope == scope && $0.control == key && (900...6_000).contains(event.tsMs - $0.at)
                && abs(x - $0.x) <= 12 && abs(y - $0.y) <= 12
        } ?? false
        let baseline = earlier.flatMap {
            $0.scope == scope && (1...3_000).contains(event.tsMs - $0.at) ? $0 : nil
        }
        last = Tap(at: event.tsMs, scope: scope, control: key, x: x, y: y,
                   name: event.detail["title"].flatMap { Self.commonActions.contains($0) ? $0 : nil },
                   repeated: repeated, priorUnchanged: previous?.unchanged == true, before: baseline)
        if repeated { eligible = event.tsMs }
        return eligible
    }

    public mutating func observe(_ frame: OnboardWireMessage.Frame) -> Int64? {
        guard !asked, frame.tsMs >= 0, !frame.bundle.isEmpty else { return nil }
        let current = Reading(frame)
        if let tap = last, current.at >= tap.at, tap.scope != current.scope {
            interrupt()
        }
        if current.at >= (screen?.at ?? 0) { screen = current }
        guard var tap = last, tap.scope == current.scope else { return nil }
        if current.at < tap.at {
            // A before_click job can finish after the click event.
            if tap.at - current.at <= 3_000, current.at >= (tap.before?.at ?? 0) {
                tap.before = current
                last = tap
            }
            return nil
        }
        guard frame.trigger == "after_click" || frame.trigger == "click",
              current.at - tap.at <= 2_500 else { return nil }
        tap.after = current
        last = tap
        // A successful retry is poor evidence that the person is stuck.
        let newProblem = tap.before?.digest != nil && tap.before?.problem == false && current.problem
        let succeeded = current.success && tap.before?.success == false
        eligible = newProblem || (tap.repeated && !succeeded) ? current.at : nil
        return eligible
    }

    /// Only settled, privacy-released narration about a specific, already
    /// matched picture may disambiguate "this part here".
    public mutating func pointingQuestion(_ words: String, at evidence: Int64, now: Int64) -> OnboardPrompt? {
        guard !asked, let tap = last, let after = tap.after, after.at == evidence, screen?.at == evidence,
              now >= evidence, (2_500...8_000).contains(now - evidence),
              words.utf8.count <= 120, WalkthroughInterviewer.Words(words).tokens.count <= 6,
              WalkthroughInterviewer.Cues.pointing(in: words) != nil else { return nil }
        pointing = true
        eligible = evidence
        return question(for: evidence, now: now)
    }

    public mutating func question(for timestamp: Int64, now: Int64) -> OnboardPrompt? {
        guard !asked, timestamp == eligible, let tap = last, timestamp >= 0, now >= timestamp,
              (2_500...8_000).contains(now - timestamp) else { return nil }
        let name = tap.name.map { "“\($0)”" }
        let action = name ?? "the same spot"
        let question: String
        let reason: String
        if pointing {
            reason = "pointing"
            question = name.map { "When you point here, do you mean \($0) itself or what happens next?" }
                ?? "Which part of the screen you just clicked matters, and why?"
        } else if tap.after?.problem == true && tap.before?.digest != nil && tap.before?.problem == false {
            reason = "message"
            let whereClicked = name.map { " after \($0)" } ?? " after that click"
            question = "The screen showed a possible error\(whereClicked). What should happen here?"
        } else if tap.repeated && tap.unchanged && tap.priorUnchanged {
            reason = "unchanged"
            question = "You clicked \(action) twice and the screen text stayed the same. What did you expect to change?"
        } else {
            reason = "repeat"
            question = "You clicked \(action) twice. What did you expect to happen?"
        }
        interrupt()
        asked = true
        evidenceTimestamp = tap.after?.at
        return OnboardPrompt(id: "live-" + reason, section: .doneWhen, text: question)
    }
}
