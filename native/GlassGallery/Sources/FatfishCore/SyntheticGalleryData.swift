import Foundation

/// Made-up data for the gallery and the tests: fixed times, invented apps and work. Nothing here was captured.
public enum SyntheticGalleryData {
    /// 2026-11-30 09:00:00 UTC. Every fixture time is an offset from it.
    public static let day = Date(timeIntervalSince1970: 1_796_029_200)
    public static let timeZone = TimeZone(identifier: "UTC")!

    public static let editor = AppIdentity(bundleID: "example.fatfish.editor", name: "Editor")
    public static let terminal = AppIdentity(bundleID: "example.fatfish.terminal", name: "Terminal")
    public static let browser = AppIdentity(bundleID: "example.fatfish.browser", name: "Browser")
    public static let notes = AppIdentity(bundleID: "example.fatfish.notes", name: "Notes")
    public static let design = AppIdentity(bundleID: "example.fatfish.design", name: "Design")
    public static let vault = AppIdentity(bundleID: "example.fatfish.vault", name: "Vault")

    public static let moments: [Moment] = [
        moment("m1", "Token refresh test stops flaking", at: 0, [
            (editor, "refresh_test.rs", 0), (terminal, "cargo test auth", 4), (browser, "Clock injection notes", 9),
            (notes, "Why the 50 ms sleep went", 13), (design, "Retry timeline sketch", 17),
        ]),
        moment("m2", "Consent copy for the first capture", at: 47, [
            (design, "Onboarding frames", 0), (notes, "Plain words for off by default", 6),
        ]),
        moment("m3", "Journal key file moves to 0600", at: 118, [
            (terminal, "ls -l key", 0), (editor, "keyfile.rs", 3), (browser, "O_EXCL publish order", 11),
        ]),
        moment("m4", "Search eval, hybrid mode", at: 204, [(terminal, "search-eval --hybrid", 0)]),
        moment("m5", "Linux walker proof on X11", at: 263, [
            (terminal, "linux-capture-proof.sh", 0), (editor, "walker.c", 8),
        ]),
        moment("m6", "Release notes draft", at: 341, [(notes, "0.9 notes", 0), (browser, "Changelog", 5)]),
    ]

    public static let hud: [AppshotPreview] = [
        AppshotPreview(id: "a1", app: editor, windowTitle: "refresh_test.rs", capturedAt: at(21), outcome: .saved),
        AppshotPreview(id: "a2", app: terminal, windowTitle: "export API_TOKEN", capturedAt: at(22), outcome: .looksLikeSecret),
        AppshotPreview(id: "a3", app: vault, windowTitle: "Vault", capturedAt: at(23), outcome: .excludedApp),
    ]

    public static let brief = TaskBriefDraft(
        title: "Token refresh test",
        sentences: [
            BriefSentence(id: "s1", text: "The auth token refresh test failed about one run in five.", provenance: .confirmed),
            BriefSentence(id: "s2", text: "A 50 ms sleep raced the refresh timer, so it was swapped for a manual clock.", provenance: .confirmed),
            BriefSentence(id: "s3", text: "The test has been green for 200 runs since.", provenance: .unconfirmed),
            BriefSentence(id: "s4", text: "Next is to watch the same test on the Linux lane.", provenance: .unconfirmed),
        ])

    /// The apps the companion rail scopes a brief to.
    public static let briefApps = [editor, terminal, browser]

    public static let fishStates: [FishState] = [.idle, .live, .paused, .attention("Screen recording is off")]

    static func at(_ minutes: Int) -> Date { day.addingTimeInterval(TimeInterval(minutes * 60)) }

    private static func moment(_ id: String, _ title: String, at start: Int, _ items: [(AppIdentity, String, Int)]) -> Moment {
        let items = items.enumerated().map { index, item in
            MomentItem(id: "\(id).\(index)", app: item.0, title: item.1, capturedAt: at(start + item.2))
        }
        // Each fixture above lists at least one item.
        return Moment(id: id, title: title, items: items)!
    }
}
