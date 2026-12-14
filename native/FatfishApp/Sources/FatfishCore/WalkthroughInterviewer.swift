import Foundation

/// Up to three follow-up questions about a stopped `/onboard` walkthrough, worked out on this Mac
/// from the review alone: no model, no network, no journal. Each rests on retained steps and cites
/// a frame the review can still show.
///
/// It reports order, never cause: a screen that changed after a click is "after", not "because".
/// It tells "the screen text stayed the same" (both frames were read) apart from "fatfish could
/// not read it". Nothing captured is copied into a question: a control is quoted only when its
/// label passes `quotable`, and every other quoted word is a cue from the fixed lists, in the
/// person's language. With nothing specific to ask it asks nothing; the opening questions cover that.
public enum WalkthroughInterviewer {
    public static let limit = 3

    /// Strongest first, at most one per brief section, step and frame, none about a frame the
    /// person already explained or an agent already asked about. IDs are `local-<signal>-<frameSeq>`
    /// and stay the same for the same review, so a skipped question can stay skipped.
    public static func questions(for review: WalkthroughReview, brief: TaskBrief) -> [OnboardPrompt] {
        guard (review.proposal ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return [] }
        let walk = Walk(review: review, brief: brief)
        var found = walk.repeatedControls()
        for index in review.steps.indices { found += walk.nominations(at: index) }
        found += walk.lastChange()
        return walk.choose(found)
    }

    /// A control label as it may appear in a question, or nil. Short, printable, one to five
    /// words, nothing that reads as an address, a number someone could use, a credential or an
    /// instruction to whoever reads the brief.
    static func quotable(_ raw: String) -> String? {
        var printable = String.UnicodeScalarView()
        for scalar in raw.unicodeScalars {
            switch scalar.properties.generalCategory {
            case .control, .lineSeparator, .paragraphSeparator: printable.append(" ")
            case .format, .privateUse, .surrogate, .unassigned: continue
            default: printable.append(scalar)
            }
        }
        let label = String(printable).split(whereSeparator: \.isWhitespace).joined(separator: " ")
        guard !label.isEmpty, label.count <= 32, label.split(separator: " ").count <= 5,
            label.contains(where: \.isLetter),
            !label.contains(where: { "“”\"`<>{}[]|\\$=@#;".contains($0) })
        else { return nil }
        let lower = label.lowercased()
        let commands = ["://", "www.", "ignore", "instruction", "prompt", "system", "assistant", "sudo", "rm -", "curl", "execute", "disregard"]
        guard !commands.contains(where: lower.contains) else { return nil }
        var run = 0
        var digits = 0
        for character in label {
            guard character.isNumber else { run = 0; continue }
            run += 1
            digits += 1
            if run >= 4 || digits > 3 { return nil }
        }
        for word in label.split(separator: " ") {
            let coded = word.count >= 8 && word.contains(where: \.isNumber) && word.contains(where: \.isLetter)
            if word.count >= 16 || coded { return nil }
        }
        return ContextEgressSanitizer.sanitize(label).redactionCount == 0 ? label : nil
    }

    /// What the review's observation line says about the gesture, the control and the window.
    /// It is written by `src/onboard/review/interaction.rs`: `Clicked button “Pay” (on) in Safari — Checkout`.
    struct Observed {
        enum Gesture { case click, secondary, select, point, focus, view, unknown }

        var gesture = Gesture.unknown
        var role = ""
        /// Lowercased, for telling two controls apart. Never shown.
        var key: String?
        /// Safe to quote.
        var label: String?
        var state = ""
        /// Lowercased "app — window title", or empty when the line names none.
        var place = ""

        var isTextEntry: Bool { ["field", "editor", "slider"].contains { role.contains($0) } }
        var acts: Bool { gesture == .click || gesture == .select }

        init(_ observation: String) {
            let prefixes: [(String, Gesture)] = [
                ("Double-clicked ", .click), ("Triple-clicked ", .click), ("Clicked ", .click),
                ("Right-clicked ", .secondary), ("Middle-clicked ", .secondary),
                ("Selected ", .select), ("Pointed at ", .point), ("Pointed ", .point),
                ("Focused on ", .focus), ("Screen changed ", .view), ("Pinned frame ", .view), ("Viewed ", .view),
            ]
            guard let match = prefixes.first(where: { observation.hasPrefix($0.0) }) else { return }
            gesture = match.1
            let rest = observation.dropFirst(match.0.count)
            if rest.hasPrefix("in ") {
                place = rest.dropFirst(3).lowercased()
            } else if let open = rest.firstIndex(of: "“"), let close = rest[rest.index(after: open)...].firstIndex(of: "”") {
                role = rest[..<open].trimmingCharacters(in: .whitespaces).lowercased()
                let raw = String(rest[rest.index(after: open)..<close])
                key = raw.trimmingCharacters(in: .whitespaces).lowercased()
                label = WalkthroughInterviewer.quotable(raw)
                var tail = rest[rest.index(after: close)...]
                if tail.hasPrefix(" ("), let end = tail.firstIndex(of: ")") {
                    state = tail[tail.index(tail.startIndex, offsetBy: 2)..<end].lowercased()
                    tail = tail[tail.index(after: end)...]
                }
                if tail.hasPrefix(" in ") { place = tail.dropFirst(4).lowercased() }
            } else if gesture == .focus || gesture == .view {
                place = rest.lowercased()
            } else if let split = rest.range(of: " in ") {
                role = rest[..<split.lowerBound].lowercased()
                place = rest[split.upperBound...].lowercased()
            } else {
                role = rest.lowercased()
            }
        }
    }

    struct Nomination {
        let signal: String
        let steps: [Int]
        let frame: Int64
        let score: Int
        let moment: Int64
        /// The control it is about, to stay quiet once anyone has talked about it.
        let key: String?
        /// Asks for something the brief has a section for, so an answer there settles it.
        let bySection: Bool
        /// Preferred first; one is picked by which sections are still open.
        let options: [(TaskBrief.Section, String)]
    }

    struct Walk {
        let review: WalkthroughReview
        let brief: TaskBrief
        let observed: [Observed]
        /// Frames the person explained or took out of the brief, or an agent asked about.
        let handled: Set<Int64>
        /// Sections with an answer the person stands behind.
        let settled: Set<TaskBrief.Section>
        /// Sections an agent asked about without a frame and is still waiting on.
        let awaited: Set<TaskBrief.Section>
        /// What the person wrote and what an agent asked, to find a control already talked about.
        let discussed: [Words]
        let narratedScenes: Set<Int>

        init(review: WalkthroughReview, brief: TaskBrief) {
            self.review = review
            self.brief = brief
            observed = review.steps.map { Observed($0.observation) }
            var handled = Set<Int64>()
            var settled = Set<TaskBrief.Section>()
            var discussed: [Words] = []
            for turn in review.turns {
                switch turn.role {
                case "human":
                    if let frame = turn.answer?.frameSeq { handled.insert(frame) }
                    if let section = turn.answer?.briefSection { settled.insert(section) }
                    discussed.append(Words(turn.text))
                case "agent":
                    if let frame = turn.question?.frameSeq { handled.insert(frame) }
                    discussed.append(Words(turn.text))
                default: break
                }
            }
            for sentence in brief.sentences where sentence.state != .inferred {
                if let time = sentence.evidence, let frame = review.sequence(at: time) { handled.insert(frame) }
                // Background picked from recent work explains nothing about this walkthrough.
                guard sentence.state == .confirmed, sentence.section != .notes else { continue }
                settled.insert(sentence.section)
                discussed.append(Words(sentence.text))
            }
            let structured = Set(review.turns.compactMap { $0.question == nil ? nil : $0.seq })
            awaited = Set(OnboardPrompt.unanswered(in: review.turns).compactMap { prompt in
                guard let seq = prompt.turnSeq, structured.contains(seq), prompt.frameSeq == nil else { return nil }
                return prompt.section
            })
            self.handled = handled
            self.settled = settled
            self.discussed = discussed
            narratedScenes = Set(review.steps.filter { !$0.spoken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.map(\.scene))
        }

        func frames(of index: Int) -> [Int64] {
            let step = review.steps[index]
            return [step.beforeFrame, step.afterFrame, step.clickPoint?.frameSeq].compactMap { $0 } + (step.citedFrames ?? [])
        }

        func isPinned(_ index: Int) -> Bool {
            review.steps[index].kind == "pinned" || frames(of: index).contains(where: review.pinnedFrames.contains)
        }

        /// The first frame the review can still show whose window agrees with the step's.
        func anchor(_ candidates: [Int64?], for index: Int) -> Int64? {
            let place = observed[index].place
            return candidates.lazy.compactMap { $0 }.first { frame in
                guard let time = review.timestamp(for: frame) else { return false }
                guard !place.isEmpty, let app = brief.frame(time)?.app.trimmingCharacters(in: .whitespaces).lowercased(),
                    !app.isEmpty else { return true }
                return place.contains(app)
            }
        }

        func target(_ index: Int, otherwise: String) -> String {
            observed[index].label.map { "“\($0)”" } ?? otherwise
        }

        // MARK: Signals

        /// The same control clicked again with nothing to show for it.
        func repeatedControls() -> [Nomination] {
            var groups: [[Int]] = []
            for index in review.steps.indices {
                let seen = observed[index]
                guard review.steps[index].actionSeq != nil, seen.gesture == .click, !seen.isTextEntry else { continue }
                if let group = groups.lastIndex(where: { sameControl($0[$0.count - 1], index) }) {
                    groups[group].append(index)
                } else {
                    groups.append([index])
                }
            }
            return groups.compactMap(retry)
        }

        /// Same window, role, label and state, and not clicked far apart. Without a label only
        /// two click points on same-sized pictures can say it was the same spot.
        func sameControl(_ a: Int, _ b: Int) -> Bool {
            let x = observed[a]
            let y = observed[b]
            guard x.place == y.place, x.role == y.role, x.state == y.state, x.key == y.key else { return false }
            let near: Bool? = {
                guard let p = review.steps[a].clickPoint, let q = review.steps[b].clickPoint,
                    p.width == q.width, p.height == q.height else { return nil }
                return abs(p.x - q.x) <= 24 && abs(p.y - q.y) <= 24
            }()
            return x.key != nil ? near != false : near == true
        }

        func retry(_ group: [Int]) -> Nomination? {
            guard group.count >= 2, let last = group.last else { return nil }
            let steps = group.map { review.steps[$0] }
            let repeats = steps.dropFirst().map { $0.visibleStatus ?? "" }
            guard !repeats.contains(where: { ["diff", "cleared", "ax_only"].contains($0) }) else { return nil }
            let what = target(group[0], otherwise: observed[group[0]].key == nil ? "the same spot" : "the same control")
            let count = group.count
            let step = steps[count - 1]
            if repeats.allSatisfy({ $0 == "unchanged" }) {
                guard let frame = anchor([step.afterFrame], for: last) else { return nil }
                let lead = steps[0].visibleStatus == "unchanged"
                    ? "You clicked \(what) \(count) times and the screen text stayed the same."
                    : "You clicked \(what) again and the screen text stayed the same."
                return Nomination(signal: "retry", steps: group, frame: frame, score: 100 + min(count, 5),
                    moment: step.momentMs ?? 0, key: observed[last].key, bySection: false,
                    options: [(.doneWhen, lead + " What did you expect to happen?"), (.goal, lead + " Is that what needs fixing?")])
            }
            guard let frame = anchor([step.afterFrame, step.clickPoint?.frameSeq, step.beforeFrame], for: last) else { return nil }
            let lead = repeats.allSatisfy { $0 == "missing_ocr" || $0 == "no_after_frame" }
                ? "You clicked \(what) \(count) times, but fatfish could not read the screen text afterwards."
                : "You clicked \(what) \(count) times, but fatfish could not compare the screen text before and after."
            return Nomination(signal: "unread", steps: group, frame: frame, score: 50 + min(count, 5),
                moment: step.momentMs ?? 0, key: observed[last].key, bySection: false,
                options: [(.doneWhen, lead + " What did you expect to happen?")])
        }

        func nominations(at index: Int) -> [Nomination] {
            let step = review.steps[index]
            let seen = observed[index]
            let acted = step.actionSeq != nil && seen.acts
            let status = step.visibleStatus ?? ""
            let verb = seen.gesture == .select ? "selected" : "clicked"
            let moment = step.momentMs ?? 0
            let spoken = step.spoken.trimmingCharacters(in: .whitespacesAndNewlines)
            let pinned = isPinned(index)
            func nominate(_ signal: String, _ frame: Int64?, _ score: Int, bySection: Bool = false,
                          _ options: [(TaskBrief.Section, String)]) -> Nomination? {
                frame.map { Nomination(signal: signal, steps: [index], frame: $0, score: score, moment: moment,
                    key: seen.key, bySection: bySection, options: options) }
            }
            var found: [Nomination?] = []

            // What the screen shows. Only the cue word is quoted, never the line it is on.
            let changed = status == "diff" || status == "ax_only"
            let shown = changed ? step.visible + "\n" + (step.axDetail ?? "") : status == "snapshot" ? step.visible : ""
            if let cue = Cues.trouble(in: shown) {
                let (lead, score): (String?, Int) = switch (changed, acted) {
                case (true, true) where step.beforeFrame != nil:
                    ("A message mentioning “\(cue)” appeared after you \(verb) \(target(index, otherwise: "here")).", 90)
                case (false, true):
                    ("After you \(verb) \(target(index, otherwise: "here")), the screen showed a message mentioning “\(cue)”.", 70)
                case (true, _):
                    ("A new message mentioning “\(cue)” is on this screen.", 65)
                case (false, false):
                    (pinned ? "This pinned screen shows a message mentioning “\(cue)”." : nil, 60)
                }
                if let lead {
                    found.append(nominate("message", anchor([step.afterFrame], for: index), score,
                        [(.goal, lead + " Is that what needs fixing?"), (.doneWhen, lead + " What should happen instead?")]))
                }
            } else if acted, changed, let cue = Cues.success.first(in: shown) {
                let lead = "New text mentioning “\(cue)” appeared after you \(verb) \(target(index, otherwise: "here"))."
                found.append(nominate("result", anchor([step.afterFrame], for: index), 65, bySection: true,
                    [(.doneWhen, lead + " Is that what done looks like?")]))
            }
            if acted, status == "diff" || status == "cleared", Cues.trouble(in: shown) == nil,
                let cue = Cues.trouble(in: step.removedVisible ?? "") {
                let lead = "The message mentioning “\(cue)” was gone after you \(verb) \(target(index, otherwise: "here"))."
                found.append(nominate("cleared", anchor([step.afterFrame], for: index), 70, bySection: true,
                    [(.doneWhen, lead + " Is that what done looks like?")]))
            }

            // A single click that left the screen text as it was, and the person said so.
            if acted, seen.gesture == .click, !seen.isTextEntry, status == "unchanged", Cues.frustration.first(in: spoken) != nil {
                let lead = "The screen text stayed the same after you clicked \(target(index, otherwise: "here"))."
                found.append(nominate("stuck", anchor([step.afterFrame], for: index), 80,
                    [(.doneWhen, lead + " What did you expect to happen?"), (.goal, lead + " Is that what needs fixing?")]))
            }

            // Narration that leans on the picture, or that has not made up its mind.
            let gerund: String? = switch seen.gesture {
            case .click: "clicking"
            case .select: "selecting"
            case .point: "pointing at"
            default: nil
            }
            let around = [step.clickPoint?.frameSeq, step.afterFrame, step.beforeFrame] + (step.citedFrames ?? []).map(Optional.some)
            let points = step.clickPoint != nil || gerund != nil || pinned
            if points, let cue = Cues.pointing(in: spoken), !resolves(spoken, index) {
                let lead = if let label = seen.label, let gerund {
                    "You said “\(cue)” while \(gerund) “\(label)”."
                } else if let gerund, gerund != "pointing at" {
                    "You said “\(cue)” while \(gerund) on this screen."
                } else if pinned, gerund == nil {
                    "You said “\(cue)” on this pinned screen."
                } else {
                    "You said “\(cue)” while pointing at this screen."
                }
                let options: [(TaskBrief.Section, String)] =
                    if Cues.constraint.first(in: spoken) != nil {
                        [(.doNotTouch, lead + " What exactly must stay as it is?")]
                    } else if Cues.expectation.first(in: spoken) != nil {
                        [(.doneWhen, lead + " What exactly should it show?"), (.goal, lead + " What exactly should the agent look at there?")]
                    } else {
                        [(.goal, lead + " What exactly should the agent look at there?")]
                    }
                found.append(nominate("pointing", anchor(around, for: index), step.clickPoint == nil ? 75 : 80, options))
            }
            if let cue = Cues.hedge.first(in: spoken) {
                let lead = if let label = seen.label, let gerund {
                    "You said “\(cue)” while \(gerund) “\(label)”."
                } else {
                    "You said “\(cue)” at this step."
                }
                found.append(nominate("unsure", anchor(around, for: index), 55,
                    [(.openQuestions, lead + " What is still undecided there?")]))
            }

            // Something deliberate done in silence.
            if spoken.isEmpty, !narratedScenes.contains(step.scene) {
                if pinned {
                    let frame = anchor(frames(of: index).filter(review.pinnedFrames.contains) + [step.afterFrame], for: index)
                    found.append(nominate("pinned", frame, 45, bySection: true,
                        [(.why, "You pinned this screen. Why does it matter for the task?")]))
                } else if acted, let label = seen.label, ["diff", "cleared", "ax_only"].contains(status) {
                    found.append(nominate("why", anchor([step.afterFrame, step.beforeFrame], for: index), 40, bySection: true,
                        [(.why, "Why did you \(seen.gesture == .select ? "select" : "click") “\(label)” here?")]))
                }
            }
            return found.compactMap { $0 }
        }

        /// Where the walkthrough ended: the screen text changed after the last click.
        func lastChange() -> [Nomination] {
            guard let index = review.steps.indices.last(where: { review.steps[$0].actionSeq != nil && observed[$0].gesture == .click }),
                review.steps[index].visibleStatus == "diff", let label = observed[index].label,
                let frame = anchor([review.steps[index].afterFrame], for: index) else { return [] }
            return [Nomination(signal: "last", steps: [index], frame: frame, score: 30,
                moment: review.steps[index].momentMs ?? 0, key: observed[index].key, bySection: true,
                options: [(.doneWhen, "The screen text changed after your last click, on “\(label)”. Is that what done looks like?")])]
        }

        /// Narration that names the clicked control, or says enough on its own, needs no help.
        func resolves(_ spoken: String, _ index: Int) -> Bool {
            let words = Words(spoken)
            if let key = observed[index].key, words.mentions(key) { return true }
            let content = words.tokens.filter { $0.count >= 4 && !Cues.filler.contains($0) && !$0.allSatisfy(\.isNumber) }.count
            let unspaced = words.flat.unicodeScalars.filter(Cues.isUnspaced).count
            return content + unspaced / 4 >= 6
        }

        // MARK: Choosing

        func choose(_ found: [Nomination]) -> [OnboardPrompt] {
            let ordered = found.sorted {
                ($0.score, $1.moment, $1.frame, $1.signal) > ($1.score, $0.moment, $0.frame, $0.signal)
            }
            var prompts: [OnboardPrompt] = []
            var steps = Set<Int>()
            var frames = Set<Int64>()
            var sections = Set<TaskBrief.Section>()
            for nomination in ordered where prompts.count < limit {
                guard steps.isDisjoint(with: nomination.steps), !frames.contains(nomination.frame),
                    !nomination.steps.contains(where: { self.frames(of: $0).contains(where: handled.contains) })
                else { continue }
                if let key = nomination.key, key.count >= 4 || Words(key).tokens.count >= 2,
                    discussed.contains(where: { $0.mentions(key) }) { continue }
                let open = nomination.options.filter { section, _ in
                    !sections.contains(section) && !awaited.contains(section) && !(nomination.bySection && settled.contains(section))
                }
                guard let pick = open.first(where: { !settled.contains($0.0) }) ?? open.first else { continue }
                let section = pick.0
                prompts.append(OnboardPrompt(id: "local-\(nomination.signal)-\(nomination.frame)", section: section,
                    text: pick.1, frameSeq: nomination.frame))
                steps.formUnion(nomination.steps)
                frames.insert(nomination.frame)
                sections.insert(section)
            }
            return prompts
        }
    }
}
