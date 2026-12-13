import FatfishCore

/// Both the OCR worker and the pipe consume frames in capture order. A busy recorder can
/// skip a dwell before sacrificing a click. Evicted frames are returned for explicit scrubbing.
public struct OnboardKeyframeQueue<Element> {
    private var entries: [(frame: Element, click: Bool)] = []
    private let capacity: Int
    /// An async privacy result belongs to one frame and one uninterrupted open gate.
    public private(set) var revision: UInt64 = 0

    public init(capacity: Int) { self.capacity = max(1, capacity) }
    public var first: Element? { entries.first?.frame }
    public var isEmpty: Bool { entries.isEmpty }
    public var count: Int { entries.count }

    public mutating func enqueue(_ frame: Element, click: Bool) -> Element? {
        var dropped: Element?
        if entries.count >= capacity {
            let expendable = entries.firstIndex { !$0.click }
            guard click || expendable != nil else { return frame }
            let index = expendable ?? 0
            dropped = entries.remove(at: index).frame
            if index == 0 { invalidateCheck() }
        }
        entries.append((frame, click))
        return dropped
    }

    public mutating func invalidateCheck() { revision &+= 1 }

    public mutating func dequeue() -> Element? {
        guard !entries.isEmpty else { return nil }
        invalidateCheck()
        return entries.removeFirst().frame
    }
}

/// Focus notifications can arrive in bursts. When a privacy check fails or times out,
/// discard the full lookback preceding the FIRST notification, plus time spent checking.
public struct OnboardPrivacyInterval: Sendable {
    public private(set) var pendingSinceMs: Int64?

    public init() {}

    public mutating func begin(at now: Int64) {
        if pendingSinceMs == nil { pendingSinceMs = now }
    }

    public mutating func resolve() { pendingSinceMs = nil }

    public func cutoff(at now: Int64) -> Int64 {
        min(now, pendingSinceMs ?? now) - OnboardWireMessage.taintWindowMs
    }
}

/// Recognition can split a token in the middle of a sentence. Joining the whole
/// sentence alone hides its leading word boundary. Check bounded runs from every
/// word, batching them so the sanitizer does not compile regexes for each piece.
enum OnboardCapturedText {
    static func canShow(_ text: String) -> Bool {
        guard !text.isEmpty, text.utf8.count <= TaskBrief.maxBriefBytes, !text.contains("\0") else { return false }
        let pieces = text.split(whereSeparator: \.isWhitespace)
        guard !pieces.isEmpty else { return false }
        var candidates = text
        if pieces.count > 1 {
            candidates += "\n" + pieces.joined()
            for start in pieces.indices.dropLast() {
                var joined = String(pieces[start])
                switch joined.lowercased() {
                case "bearer", "basic": joined += " "
                default: break
                }
                for piece in pieces[(start + 1)...].prefix(5) {
                    joined += piece
                    candidates += "\n" + joined
                }
            }
        }
        return ContextEgressSanitizer.sanitize(candidates).redactionCount == 0
    }
}

/// A spoken guess can be confirmed as soon as the person sees it. Keep it out of
/// the brief until the same retrospective privacy window as the recorder has passed.
/// A delayed recognizer can finalize pre-block words after the gate reopens.
public struct OnboardSpeechDraft: Sendable {
    public struct Guess: Sendable {
        public let text: String
        public let section: TaskBrief.Section
        public let evidence: EvidenceFrame.ID?
        fileprivate let endMs: Int64
    }

    private var held: [Guess] = []
    public init() {}

    public mutating func receive(
        _ words: [OnboardSpeechCapture.Word], listeningSince: Int64, closedThrough: Int64,
        section: TaskBrief.Section, evidence: EvidenceFrame.ID?
    ) {
        guard let first = words.map(\.startMs).min(), let last = words.map(\.endMs).max(),
            listeningSince + first > closedThrough, words.allSatisfy({ $0.pass == 2 && $0.startMs <= $0.endMs })
        else { return }
        let text = words.map(\.text).joined(separator: " ")
        guard OnboardCapturedText.canShow(text) else { return }
        if held.count >= 32 { held.removeFirst() }
        held.append(Guess(text: text, section: section, evidence: evidence, endMs: listeningSince + last))
    }

    public mutating func discard(since cutoff: Int64) {
        held.removeAll { $0.endMs >= cutoff }
    }

    public var nextReleaseMs: Int64? {
        held.map(\.endMs).min().map { $0 + OnboardWireMessage.taintWindowMs + 1 }
    }

    public mutating func release(at now: Int64, gateOpen: Bool, finishing: Bool = false) -> [Guess] {
        guard gateOpen else { return [] }
        let cutoff = now - OnboardWireMessage.taintWindowMs
        let ready = held.filter { finishing || $0.endMs < cutoff }
        held.removeAll { finishing || $0.endMs < cutoff }
        return ready
    }
}

/// One snapshot at a time. If the screen is static a second click may be the only thing
/// requesting a new image. Coalesce requests without allowing a closed gate to restart it.
package struct OnboardStillRequests: Sendable {
    private var running = false
    private var again = false

    package init() {}

    package mutating func request() -> Bool {
        guard !running else {
            again = true
            return false
        }
        running = true
        return true
    }

    package mutating func finish() -> Bool {
        running = again
        again = false
        return running
    }

    package mutating func cancelPending() { again = false }
}

/// Screen and mouse events are stamped on monotonic host clocks. Convert at the boundary
/// before queueing work. Reject out-of-range ages instead of inventing an interaction time.
package enum OnboardSampleTiming {
    package static func timestamp(wallMs: Int64, hostSeconds: Double, sampleSeconds: Double) -> Int64? {
        let age = hostSeconds - sampleSeconds
        guard age.isFinite, age >= -0.05, age < 5 else { return nil }
        return wallMs - Int64((max(0, age) * 1000).rounded())
    }
}
