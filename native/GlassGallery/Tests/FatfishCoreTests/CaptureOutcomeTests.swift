import Foundation
import Testing

@testable import FatfishCore

struct CaptureOutcomeTests {
    @Test(arguments: [
        (#"{"v":1,"line":1,"status":"ok","id":"01J"}"#, CaptureOutcome.saved),
        (#"{"v":1,"line":1,"status":"dup","id":"01J"}"#, .saved),
        (#"{"v":1,"line":1,"status":"dup"}"#, .saved),
        (#"{"v":1,"line":1,"status":"rejected","code":"empty_text"}"#, .noText),
        (#"{"v":1,"line":1,"status":"rejected","code":"secret_detected"}"#, .looksLikeSecret),
        (#"{"v":1,"line":1,"status":"rejected","code":"source_disabled"}"#, .failed("source_disabled")),
        (#"{"v":1,"line":1,"status":"rejected","code":"source_paused"}"#, .failed("source_paused")),
        (#"{"v":1,"line":1,"status":"gap"}"#, .failed("gap")),
        ("fatfish isn't installed", .failed("unreadable_reply")),
        ("", .failed("unreadable_reply")),
    ])
    func `a CLI reply line becomes one outcome`(line: String, expected: CaptureOutcome) {
        #expect(CaptureOutcome(cliReply: Data(line.utf8)) == expected)
    }

    @Test func `a rejected reply is never stored, whatever id it carries`() {
        let line = #"{"v":1,"line":1,"status":"rejected","code":"secret_detected","id":"01J"}"#
        #expect(!CaptureOutcome(cliReply: Data(line.utf8)).isStored)
    }

    static let all: [CaptureOutcome] = [.saved, .noText, .looksLikeSecret, .excludedApp, .permissionNeeded, .failed("write_failed")]

    @Test(arguments: all)
    func `only a stored capture offers undo and mask`(outcome: CaptureOutcome) {
        #expect(outcome.actions == (outcome == .saved ? [.undo, .mask] : []))
    }

    @Test(arguments: all)
    func `titles are sentence case and say nothing of the reply code`(outcome: CaptureOutcome) {
        let title = outcome.title
        #expect(title == title.prefix(1).uppercased() + title.dropFirst().lowercased())
        #expect(!title.contains("_"))
    }

    @Test func `each outcome reads differently in the HUD`() {
        #expect(Set(Self.all.map(\.title)).count == Self.all.count)
    }
}
