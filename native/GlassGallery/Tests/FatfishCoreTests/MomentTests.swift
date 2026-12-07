import Foundation
import Testing

@testable import FatfishCore

struct MomentTests {
    let a = AppIdentity(bundleID: "example.a", name: "Alpha")
    let b = AppIdentity(bundleID: "example.b", name: "Beta")
    let c = AppIdentity(bundleID: "example.c", name: "Gamma")
    let d = AppIdentity(bundleID: "example.d", name: "Delta")

    func item(_ id: String, _ app: AppIdentity, _ title: String = "Window", at seconds: TimeInterval) -> MomentItem {
        MomentItem(id: id, app: app, title: title, capturedAt: Date(timeIntervalSince1970: seconds))
    }

    @Test func `a moment with no items does not exist`() {
        #expect(Moment(id: "m", title: "Nothing", items: []) == nil)
    }

    @Test func `it starts at its earliest item, whatever order they arrive in`() throws {
        let moment = try #require(Moment(id: "m", title: "Work", items: [item("2", b, at: 300), item("1", a, at: 100), item("3", c, at: 200)]))
        #expect(moment.startedAt == Date(timeIntervalSince1970: 100))
        #expect(moment.items.map(\.id) == ["1", "3", "2"])
    }

    @Test func `an app shows once, in the order it first appeared`() throws {
        let moment = try #require(Moment(id: "m", title: "Work", items: [
            item("1", b, at: 1), item("2", a, at: 2), item("3", b, at: 3), item("4", a, at: 4),
        ]))
        #expect(moment.apps == [b, a])
    }

    @Test func `a row stacks three app icons at most`() throws {
        let four = try #require(Moment(id: "m", title: "Work", items: [
            item("1", a, at: 1), item("2", b, at: 2), item("3", c, at: 3), item("4", d, at: 4),
        ]))
        #expect(four.stackedApps == [a, b, c])
        let one = try #require(Moment(id: "n", title: "Work", items: [item("1", d, at: 1)]))
        #expect(one.stackedApps == [d])
    }

    @Test(arguments: [
        ("", true), ("   ", true), ("refresh", true), ("REFRESH token", true), ("beta", true),
        ("keyfile", true), ("refresh missing", false), ("gamma", false),
    ])
    func `search matches every word across title, app and window`(query: String, expected: Bool) throws {
        let moment = try #require(Moment(id: "m", title: "Token refresh test", items: [
            item("1", a, "keyfile.rs", at: 1), item("2", b, "cargo test", at: 2),
        ]))
        #expect(moment.matches(query) == expected)
    }
}
