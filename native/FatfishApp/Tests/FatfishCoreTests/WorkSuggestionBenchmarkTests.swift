import Foundation
import Testing

@testable import FatfishCore

/// A made-up, busy journal: eight tasks in eight repositories, two of them interleaved in every
/// moment, with music, files, settings and personal pages in between. Seeded, so every run and every
/// machine reads the same journal. Item ids say which task they belong to (`t3.…`) or that they are
/// noise (`n.…`), so a test can check that no suggestion mixes them.
enum WorkJournal {
    struct Task {
        let repo: String
        let issue: String
        let branch: String
        let topic: String
        let words: [String]
        let file: String
    }

    static let tasks: [Task] = [
        Task(repo: "checkout-web", issue: "ENG-142", branch: "fix/eng-142-wallet-order", topic: "Wallet buttons above the card form", words: ["wallet", "applepay", "cardform", "cvc"], file: "PaymentStep.tsx"),
        Task(repo: "billing-api", issue: "BILL-77", branch: "feat/bill-77-webhook-retries", topic: "Retry failed invoice webhooks", words: ["webhook", "invoice", "backoff", "retries"], file: "webhooks.rs"),
        Task(repo: "search-indexer", issue: "SRCH-9", branch: "perf/srch-9-shard-merge", topic: "Merge small index shards nightly", words: ["shard", "segment", "compaction", "tombstone"], file: "merge.go"),
        Task(repo: "mobile-shell", issue: "MOB-402", branch: "fix/mob-402-deeplink-crash", topic: "Deep link crash on cold start", words: ["deeplink", "coldstart", "navigator", "splash"], file: "AppDelegate.swift"),
        Task(repo: "data-pipeline", issue: "DATA-58", branch: "feat/data-58-late-events", topic: "Late events land in yesterday's partition", words: ["partition", "watermark", "lateness", "parquet"], file: "ingest.py"),
        Task(repo: "design-tokens", issue: "DS-12", branch: "feat/ds-12-dark-elevation", topic: "Dark mode elevation tokens", words: ["elevation", "shadow", "tokens", "darkmode"], file: "elevation.json"),
        Task(repo: "auth-gateway", issue: "SEC-31", branch: "fix/sec-31-session-rotation", topic: "Rotate sessions after password change", words: ["session", "rotation", "cookie", "revocation"], file: "session.ts"),
        Task(repo: "docs-site", issue: "DOC-7", branch: "docs/doc-7-quickstart", topic: "Quickstart for the CLI", words: ["quickstart", "installer", "homebrew", "tutorial"], file: "quickstart.mdx"),
    ]

    static func journal(moments count: Int, itemsPerMoment: Int, seed: UInt64, now: Date = WorkFixture.now) -> [Moment] {
        var random = SeededGenerator(seed: seed)
        var moments: [Moment] = []
        moments.reserveCapacity(count)
        for index in 0..<count {
            let start = now.addingTimeInterval(-Double(index) * 25 * 60 - 120 - Double(itemsPerMoment) * 90)
            let pair = [index % tasks.count, (index + 3) % tasks.count]
            var items: [MomentItem] = []
            for slot in 0..<itemsPerMoment {
                let time = start.addingTimeInterval(Double(slot) * 90)
                let id = "m\(index).\(slot)"
                if Int.random(in: 0..<10, using: &random) < 2 {
                    items.append(noise("n.\(id)", time, &random))
                } else {
                    let task = pair[slot % 2]
                    items.append(work(task, "t\(task).\(id)", time, &random))
                }
            }
            moments.append(Moment(id: "m\(index)", items: items)!)
        }
        return moments
    }

    private static func work(_ index: Int, _ id: String, _ time: Date, _ random: inout SeededGenerator) -> MomentItem {
        let t = tasks[index]
        let word = t.words[Int.random(in: 0..<t.words.count, using: &random)]
        let other = t.words[Int.random(in: 0..<t.words.count, using: &random)]
        let tagged = Int.random(in: 0..<10, using: &random) < 3 ? "\(t.issue) " : ""
        switch Int.random(in: 0..<9, using: &random) {
        case 0:
            return WorkFixture.item(id, "git", t.repo, "\(tagged)Handle \(word) and \(other) edge cases\n\n2 files changed, 18 insertions(+)", time)
        case 1:
            return WorkFixture.item(id, "transcript", t.repo, "\(tagged)Why does \(t.file) lose the \(word) when \(other) changes?", time)
        case 2:
            return WorkFixture.item(id, "transcript", t.repo, "Claude: In \(t.file) the \(word) is reset before \(other) is read; I moved it.", time)
        case 3:
            return WorkFixture.item(id, "window", "Visual Studio Code", "\(t.file) — \(t.repo)\n// \(word) \(other)", time)
        case 4:
            return WorkFixture.item(id, "window", "Ghostty", "\(t.repo) — git switch \(t.branch)\nOn branch \(t.branch)", time)
        case 5:
            return WorkFixture.item(id, "window", "Linear", "\(t.issue) \(t.topic)\n\(word) \(other)", time)
        case 6:
            return WorkFixture.item(id, "window", "Figma", "\(t.topic) — Figma\n\(t.words.joined(separator: " "))", time)
        case 7:
            return WorkFixture.item(id, "window", "Slack", "#\(t.repo) — Acme\nanyone looked at \(t.issue)? the \(word) is off", time)
        default:
            return WorkFixture.item(id, "shell", "zsh_history", "cd ~/code/\(t.repo) && git checkout \(t.branch)", time)
        }
    }

    private static func noise(_ id: String, _ time: Date, _ random: inout SeededGenerator) -> MomentItem {
        let options: [(String, String)] = [
            ("Spotify", "Spotify Premium\nFocus playlist"), ("Finder", "Downloads\nreceipt.pdf"),
            ("System Settings", "Bluetooth\nAirPods connected"), ("Safari", "Weather — rain in the afternoon"),
            ("Safari", "Recipes with lentils and a card for the dinner"), ("Messages", "Dinner at eight? Bring the wallet"),
        ]
        let pick = options[Int.random(in: 0..<options.count, using: &random)]
        return WorkFixture.item(id, "window", pick.0, pick.1, time)
    }

    /// Which task an item was made for, or nil for noise.
    static func task(of item: MomentItem) -> Int? {
        guard item.id.hasPrefix("t"), let dot = item.id.firstIndex(of: ".") else { return nil }
        return Int(item.id[item.id.index(after: item.id.startIndex)..<dot])
    }
}

@Suite(.serialized) struct WorkSuggestionBenchmarkTests {
    /// Keep a full series off the cooperative pool so other suites can run their time-sensitive work.
    private func measure(
        runs: Int, _ body: @escaping @Sendable () -> [WorkSuggestion]
    ) async -> (expected: [WorkSuggestion], same: Bool, samples: [Double]) {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let expected = body() // Warm-up
                let clock = ContinuousClock()
                var same = true
                let samples = (0..<runs).map { _ in
                    let elapsed = clock.measure {
                        if body() != expected { same = false }
                    }
                    return Double(elapsed.components.seconds) * 1_000 + Double(elapsed.components.attoseconds) / 1e15
                }.sorted()
                continuation.resume(returning: (expected, same, samples))
            }
        }
    }

    @Test func twoHundredBusyMomentsStayWithinBudget() async {
        let journal = WorkJournal.journal(moments: 200, itemsPerMoment: 8, seed: 42)
        let (expected, same, samples) = await measure(runs: 9) {
            WorkSuggestion.suggestions(from: journal, now: WorkFixture.now)
        }
        let median = samples[samples.count / 2]
        print(String(format: "WorkSuggestion benchmark: 200 moments x 8 items, %d runs: median %.1f ms, min %.1f ms, max %.1f ms",
            samples.count, median, samples[0], samples[samples.count - 1]))
        #expect(same)
        // A debug build on a laptop: generous, so it fails on a change in complexity, not on noise.
        #expect(median < 500)
        #expect(expected.count == WorkSuggestion.maxSuggestions)
    }

    @Test func oversizedMomentsAreReadOnlyUpToTheBound() async {
        // Forty items is the most read from one moment; sixty per moment exercises the cut.
        let journal = WorkJournal.journal(moments: 260, itemsPerMoment: 60, seed: 9)
        let (result, same, samples) = await measure(runs: 5) {
            WorkSuggestion.suggestions(from: journal, now: WorkFixture.now)
        }
        #expect(same)
        let median = samples[samples.count / 2]
        print(String(format: "WorkSuggestion benchmark: 260 moments x 60 items (bounded to 200 x 40, 1600 items): median %.1f ms, max %.1f ms",
            median, samples[samples.count - 1]))
        #expect(median < 800)
        #expect((1...WorkSuggestion.maxSuggestions).contains(result.count))
        #expect(result.allSatisfy { (1...WorkSuggestion.maxMoments).contains($0.moments.count) })
    }

    @Test func aBusyInterleavedJournalNeverMixesTasksOrShowsNoise() {
        let journal = WorkJournal.journal(moments: 200, itemsPerMoment: 8, seed: 42)
        let suggestions = WorkSuggestion.suggestions(from: journal, now: WorkFixture.now)
        #expect(suggestions.count == WorkSuggestion.maxSuggestions)
        var tasks: Set<Int> = []
        for suggestion in suggestions {
            let items = suggestion.moments.flatMap(\.items)
            let owners = Set(items.map(WorkJournal.task(of:)))
            #expect(owners.count == 1, "\(suggestion.title) mixes \(owners)")
            guard let owner = owners.first, let task = owner else {
                Issue.record("\(suggestion.title) shows noise")
                continue
            }
            tasks.insert(task)
            #expect(suggestion.title.hasPrefix(WorkJournal.tasks[task].issue + ": "))
            #expect(suggestion.summary.hasPrefix(WorkJournal.tasks[task].repo + " on " + WorkJournal.tasks[task].branch))
            #expect(Set(suggestion.moments.map(\.id)).count == suggestion.moments.count)
        }
        #expect(tasks.count == suggestions.count)
    }
}
