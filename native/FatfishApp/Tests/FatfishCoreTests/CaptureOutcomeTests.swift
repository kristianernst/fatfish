import Foundation
import Testing

@testable import FatfishCore

@Suite struct CaptureOutcomeTests {
    static func outcome(_ line: String, app: String = "Editor") throws -> CaptureOutcome {
        CaptureOutcome(reply: try RPCCodec.result(StoreReply.self, stdout: Data(line.utf8)), app: app)
    }

    @Test func aStoredCaptureIsSaved() throws {
        #expect(try Self.outcome(#"{"v":1,"line":1,"status":"ok","id":"5c2a"}"#) == .saved(id: "5c2a", app: "Editor", hasImage: false))
        // Paired appshot.
        let pictured = #"{"v":1,"line":1,"status":"ok","id":"5c2a","image":true,"mime_type":"image/webp","width":1568,"height":980,"opaque_masks":1}"#
        #expect(try Self.outcome(pictured) == .saved(id: "5c2a", app: "Editor", hasImage: true))
        // Over rpc the same reply has no `v` and no `line`.
        let reply = Data(#"{"id":3,"ok":true,"result":{"status":"ok","id":"5c2a"}}"#.utf8)
        #expect(CaptureOutcome(reply: try RPCCodec.result(StoreReply.self, rpcReply: reply), app: "Editor").isStored)
    }

    @Test func aDuplicateIsAlreadySaved() throws {
        #expect(try Self.outcome(#"{"v":1,"line":1,"status":"dup","id":"5c2a"}"#) == .saved(id: "5c2a", app: "Editor", hasImage: false))
        // The first copy is still being written, so there is nothing to take back yet.
        let inFlight = try Self.outcome(#"{"v":1,"line":1,"status":"dup"}"#)
        #expect(inFlight == .saved(id: nil, app: "Editor", hasImage: false))
        #expect(inFlight.actions.isEmpty)
    }

    @Test(arguments: [
        ("empty_text", CaptureOutcome.emptyWindow),
        ("secret_detected", .looksLikeSecret),
        ("appshot_excluded_app", .excludedApp(name: "Passwords")),
        ("source_disabled", .captureOff),
        ("source_paused", .capturePaused),
    ])
    func aRejectionHasItsOwnCase(code: String, expected: CaptureOutcome) throws {
        #expect(try Self.outcome(#"{"v":1,"line":1,"status":"rejected","code":"\#(code)"}"#, app: "Passwords") == expected)
    }

    static let codes = [
        "empty_text", "secret_detected", "appshot_excluded_app", "appshot_private_window", "source_disabled", "source_paused",
        "window_images_disabled", "invalid_image", "ocr_required", "ocr_timeout", "ocr_unavailable", "text_too_large",
        "batch_too_large", "invalid_json", "unknown_field", "field_invalid", "write_failed", "source_state_unreadable",
        "internal", "a_code_from_next_year",
    ]

    @Test(arguments: codes)
    func noResultCodeReachesAPerson(code: String) throws {
        let outcome = try Self.outcome(#"{"v":1,"line":1,"status":"rejected","code":"\#(code)"}"#)
        #expect(!outcome.isStored)
        #expect(!outcome.sentence.isEmpty)
        #expect(!outcome.sentence.contains(code))
        #expect(!outcome.sentence.contains("_"))
        if case .failed(let sentence) = outcome { #expect(sentence == outcome.sentence) }
    }

    @Test func aStatusWithNoCodeStillSaysSomething() throws {
        #expect(try Self.outcome(#"{"v":1,"line":1,"status":"gap"}"#) == .failed("This couldn't be saved"))
    }

    @Test(arguments: [
        FatfishError.notInstalled, .notInitialized, .journalUnavailable, .busy, .usage, .notFound, .sourceOff, .sourcePaused,
        .refused(code: "journal_gap_feeder_unknown"), .unreadable,
    ])
    func anErrorIsASentenceToo(error: FatfishError) {
        let outcome = CaptureOutcome(error: error)
        #expect(!outcome.isStored)
        #expect(!outcome.sentence.contains("_"))
        #expect(!error.sentence.contains("_"))
    }

    @Test func errorsKeepTheirMeaning() {
        #expect(CaptureOutcome(error: .notInstalled) == .notInstalled)
        #expect(CaptureOutcome(error: .sourceOff) == .captureOff)
        #expect(CaptureOutcome(error: .sourcePaused) == .capturePaused)
        #expect(CaptureOutcome(error: .busy) == .failed(FatfishError.busy.sentence))
    }

    @Test func savedCarriesImageDroppedAndNearDuplicateMetadata() throws {
        let dropped = try Self.outcome(
            #"{"v":1,"line":1,"status":"ok","id":"5c2a","image":false,"image_dropped":"ocr_required"}"#)
        #expect(dropped == .saved(id: "5c2a", app: "Editor", hasImage: false, imageDropped: "ocr_required", nearDuplicateOf: nil))
        #expect(dropped.isStored)
        #expect(dropped.imageDropped == "ocr_required")
        #expect(dropped.nearDuplicateOf == nil)
        #expect(dropped.sentence == "Saved text only")
        #expect(dropped.actions == [.undo])

        let nearDup = try Self.outcome(
            #"{"v":1,"line":1,"status":"ok","id":"7f1b","image":true,"near_duplicate_of":"5c2a"}"#)
        #expect(nearDup == .saved(id: "7f1b", app: "Editor", hasImage: true, imageDropped: nil, nearDuplicateOf: "5c2a"))
        #expect(nearDup.imageDropped == nil)
        #expect(nearDup.nearDuplicateOf == "5c2a")
        #expect(nearDup.sentence == "Saved")
        #expect(nearDup.actions == [.undo])

        #expect(CaptureOutcome.looksLikeSecret.imageDropped == nil)
        #expect(CaptureOutcome.looksLikeSecret.nearDuplicateOf == nil)
    }

    @Test func ocrAndImageRejectionCodesMapToHumanSentences() throws {
        #expect(
            try Self.outcome(#"{"v":1,"line":1,"status":"rejected","code":"ocr_required"}"#)
                == .failed("Image couldn't be scanned; nothing stored"))
        #expect(
            try Self.outcome(#"{"v":1,"line":1,"status":"rejected","code":"ocr_timeout"}"#)
                == .failed("Image scan timed out; try again in a moment"))
        #expect(
            try Self.outcome(#"{"v":1,"line":1,"status":"rejected","code":"ocr_unavailable"}"#)
                == .failed("On-device image scanning isn't available on this Mac"))
        #expect(
            try Self.outcome(#"{"v":1,"line":1,"status":"rejected","code":"invalid_image"}"#)
                == .failed("That image couldn't be read"))
        #expect(
            CaptureOutcome(error: .refused(code: "ocr_unavailable"))
                == .failed("On-device image scanning isn't available on this Mac"))
    }

    @Test func onlyWhatIsStoredCanBeTakenBack() {
        #expect(CaptureOutcome.saved(id: "a", app: "Design", hasImage: true).actions == [.undo])
        #expect(CaptureOutcome.saved(id: "a", app: "Editor", hasImage: false).actions == [.undo])
        #expect(CaptureOutcome.permissionNeeded.actions == [.openSettings])
        for outcome in [CaptureOutcome.emptyWindow, .looksLikeSecret, .excludedApp(name: "Passwords"), .captureOff, .capturePaused, .notInstalled, .failed("No")] {
            #expect(outcome.actions.isEmpty)
        }
    }

    @Test func windowExclusionBlocksManagersAuthPromptsAndPrivateWindows() {
        for (bundle, app) in [
            ("com.apple.Passwords", "Passwords"),
            ("com.apple.keychainaccess", "Keychain Access"),
            ("com.apple.SecurityAgent", "SecurityAgent"),
            ("com.apple.CoreAuthUI", "CoreAuthUI"),
            ("com.apple.LocalAuthentication.UIAgent", "LocalAuthentication"),
            ("com.1password.1password", "1Password"),
            ("com.agilebits.onepassword7", "1Password 7"),
            ("com.bitwarden.desktop", "Bitwarden"),
            ("org.keepassxc.keepassxc", "KeePassXC"),
            ("me.proton.pass", "Proton Pass"),
            ("org.torproject.torbrowser", "Tor Browser"),
            ("com.chase.bank", "Chase"),
            ("com.ledger.live", "Ledger Live"),
        ] {
            #expect(WindowExclusion.isExcludedApp(bundleID: bundle, appName: app), "expected excluded: \(bundle) / \(app)")
        }

        for (bundle, app) in [
            ("com.apple.TextEdit", "TextEdit"),
            ("com.figma.Desktop", "Figma"),
            ("com.microsoft.VSCode", "Code"),
            ("org.mozilla.firefox", "Firefox"),
        ] {
            #expect(!WindowExclusion.isExcludedApp(bundleID: bundle, appName: app), "falsely excluded: \(bundle) / \(app)")
        }

        for title in [
            "Search — Private Browsing",
            "New Private Tab - Brave",
            "Private Window",
            "Docs - Google Chrome (Incognito)",
            "Page [InPrivate]",
            "Suchen — Privates Surfen",
            "Side — Privat vindue",
        ] {
            #expect(WindowExclusion.checkWindowTitle(title) == .privateWindow, "expected private: \(title)")
        }
        #expect(WindowExclusion.checkWindowTitle("Window — Private", bundleID: "com.apple.Safari") == .privateWindow)
        #expect(WindowExclusion.checkWindowTitle("notes.md - Private", bundleID: "com.microsoft.VSCode") == nil)
        #expect(WindowExclusion.checkWindowTitle("New Incognito Tab - Google Chrome", bundleID: "com.google.Chrome") == .privateWindow)
        #expect(WindowExclusion.checkWindowTitle("InPrivate browsing", bundleID: "com.microsoft.edgemac") == .privateWindow)
        #expect(WindowExclusion.checkWindowTitle("Unlock Login Keychain") == .excludedApp)
        #expect(WindowExclusion.checkWindowTitle("Unlock your vault") == .excludedApp)
        #expect(WindowExclusion.checkWindowTitle("Sign in with passkey") == .excludedApp)
        #expect(WindowExclusion.checkWindowTitle("Release notes — Safari", bundleID: "com.apple.Safari") == nil)
        #expect(WindowExclusion.isBrowserBundle("company.thebrowser.dia"))
        #expect(WindowExclusion.isBrowser(bundleID: nil, appName: "Dia"))
        #expect(WindowExclusion.checkWindowTitle("Docs - Private", bundleID: "company.thebrowser.dia") == .privateWindow)
        #expect(WindowExclusion.checkWindowTitle("Docs (Private)", bundleID: nil, appName: "Dia") == .privateWindow)
        #expect(WindowExclusion.isExcludedApp(bundleID: "com.apple.systempreferences.security.extension", appName: "Privacy"))
    }
}
