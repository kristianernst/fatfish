import Foundation
import Testing

@testable import FatfishCore

@Suite struct OnboardFlowTests {
    @Test func captureIsOffUntilThePersonShares() {
        var flow = OnboardFlow()
        #expect(!flow.isCaptureActive && !flow.showsHUD)
        let nothingToPause = flow.togglePause()
        #expect(nothingToPause == nil)
        flow.begin()
        #expect(flow.isCaptureActive && flow.showsHUD)
    }

    @Test func pausingTellsTheRecorderAndTurnsCaptureOff() {
        var flow = OnboardFlow()
        flow.begin()
        let pause = flow.togglePause()
        #expect(pause == .pause)
        #expect(!flow.isCaptureActive && flow.showsHUD && flow.phase == .paused)
        let resume = flow.togglePause()
        #expect(resume == .resume)
        #expect(flow.isCaptureActive && flow.phase == .capturing)
    }

    @Test func stoppingIsFinal() {
        var flow = OnboardFlow()
        flow.begin()
        flow.isListening = true
        flow.stop()
        #expect(!flow.isCaptureActive && !flow.showsHUD && !flow.isListening)
        flow.begin()
        #expect(!flow.isCaptureActive)
        let nothingToPause = flow.togglePause()
        #expect(nothingToPause == nil)
    }

    @Test func theOrbShowsWritingOverListeningOverCapturing() {
        var flow = OnboardFlow()
        flow.begin()
        #expect(flow.phase == .capturing)
        flow.isListening = true
        #expect(flow.phase == .listening)
        flow.isWriting = true
        #expect(flow.phase == .writing)
        _ = flow.togglePause()
        #expect(flow.phase == .paused)
    }

    /// The locked invariant: the edge glow is bound to `isCaptureActive`, never to the orb's phase.
    @Test func theEdgeGlowIsOnOnlyWhileCaptureRunsWhateverTheOrbShows() {
        for listening in [false, true] {
            for writing in [false, true] {
                var flow = OnboardFlow()
                flow.isListening = listening
                flow.isWriting = writing
                func glow() -> Double { EdgeGlow.opacity(isCaptureActive: flow.isCaptureActive, dark: true) }
                // Not sharing yet: the orb's phase may read as anything, and the edge stays dark.
                #expect(flow.phase != .paused && glow() == 0)
                flow.begin()
                #expect(glow() > 0)
                _ = flow.togglePause()
                #expect(glow() == 0)
                _ = flow.togglePause()
                #expect(glow() > 0)
                flow.isListening = listening
                flow.isWriting = writing
                flow.stop()
                #expect(flow.phase != .paused && glow() == 0)
            }
        }
    }
}

@Suite struct OnboardPromptTests {
    @Test func theOpeningQuestionsCoverTheBriefInOrder() {
        #expect(OnboardPrompt.opening.map(\.section) == TaskBrief.Section.interview)
        #expect(Set(OnboardPrompt.opening.map(\.id)).count == 5)
        #expect(OnboardPrompt.opening.allSatisfy { $0.text.hasSuffix("?") })
    }
}

@Suite struct OnboardNoticeTests {
    static let all: [OnboardNotice] = [
        .textOnly, .screenRecordingMissing, .accessibilityMissing, .secretDetected, .privacyHold, .notShareable(app: "Passwords"), .paused, .draftLostOnQuit,
        .terminalNeeded(command: "fatfish onboard confirm --slug s"), .failed("fatfish couldn't do that"),
    ]

    @Test func everyNoticeIsASentenceNeverACode() {
        for notice in Self.all {
            #expect(!notice.title.isEmpty)
            #expect(!notice.title.contains("_"), "\(notice.title) reads like a code")
        }
        #expect(OnboardNotice.secretDetected.title == "Left out: it looked like a secret")
        #expect(OnboardNotice.notShareable(app: "Passwords").title == "Not shareable")
        #expect(OnboardNotice.notShareable(app: "Passwords").detail == "This window in Passwords can’t be shared.")
        #expect(OnboardNotice.privacyHold.detail?.contains("resumes automatically") == true)
    }

    @Test func onlyAPermissionOrAQuitOffersAnAction() {
        #expect(OnboardNotice.textOnly.action == .openMicrophoneSettings)
        #expect(OnboardNotice.screenRecordingMissing.action == .openScreenRecordingSettings)
        #expect(OnboardNotice.accessibilityMissing.action == .openAccessibilitySettings)
        #expect(OnboardNotice.draftLostOnQuit.action == .quitAnyway)
        #expect(OnboardNotice.Action.quitAnyway.label == "Quit anyway")
        for notice in [OnboardNotice.secretDetected, .notShareable(app: "x"), .paused, .failed("x")] { #expect(notice.action == nil) }
    }

    @Test func aRefusalForATerminalNamesTheCommand() {
        let command = "fatfish onboard confirm --slug s"
        #expect(OnboardNotice(error: .refused(code: "tty_required"), command: command) == .terminalNeeded(command: command))
        #expect(OnboardNotice(error: .refused(code: "session_not_active"), command: "fatfish session start") == .terminalNeeded(command: "fatfish session start"))
        #expect(OnboardNotice(error: .refused(code: "secret_detected"), command: command) == .secretDetected)
        #expect(OnboardNotice(error: .usage, command: command) == .failed("This version of fatfish can't do that"))
        #expect(OnboardNotice(error: .notInstalled, command: command) == .failed("fatfish isn't installed yet"))
    }
}

@Suite struct ShareGateTests {
    static let design = AppIdentity(name: "Design", bundleID: "example.design")
    static let safari = AppIdentity(name: "Safari", bundleID: "com.apple.Safari")

    @Test func anOrdinaryWindowIsShared() {
        #expect(ShareGate(app: Self.design, windowTitle: "Payment step", secureFieldFocused: false) == .open)
        #expect(ShareGate(app: Self.design, windowTitle: nil, secureFieldFocused: false).isOpen)
        #expect(ShareGate(app: Self.safari, windowTitle: "RFC 0042", secureFieldFocused: false).notice == nil)
    }

    @Test func aFocusedPasswordFieldShutsTheGateInAnyApp() {
        let gate = ShareGate(app: Self.design, windowTitle: "Sign in", secureFieldFocused: true)
        #expect(gate == .blocked(.secureField, app: "Design"))
        #expect(gate.notice == .privacyHold)
    }

    @Test(arguments: [
        ("1Password", "com.1password.1password"), ("Passwords", "com.apple.Passwords"), ("Keychain Access", "com.apple.keychainaccess"),
        ("Tor Browser", "org.torproject.torbrowser"), ("My Bank", "com.example.bank"), ("SecurityAgent", "com.apple.SecurityAgent"),
        ("coreautha", "com.apple.CoreAuthUI"),
    ])
    func anExcludedAppIsNeverShared(name: String, bundle: String) {
        let gate = ShareGate(app: AppIdentity(name: name, bundleID: bundle), windowTitle: "Anything", secureFieldFocused: false)
        #expect(gate == .blocked(.excludedApp, app: name))
        #expect(gate.notice == .privacyHold)
    }

    @Test(arguments: ["Private Browsing — example.org", "New Incognito Tab - Google Chrome (Incognito)", "example.org — InPrivate"])
    func aPrivateWindowIsNeverShared(title: String) {
        #expect(ShareGate(app: Self.safari, windowTitle: title, secureFieldFocused: false) == .blocked(.privateWindow, app: "Safari"))
    }

    @Test func anAuthPromptIsNeverShared() {
        #expect(ShareGate(app: Self.design, windowTitle: "Design wants to make changes", secureFieldFocused: false) == .blocked(.excludedApp, app: "Design"))
    }

    /// A browser window whose title cannot be read or is empty/whitespace cannot be shown not to be private.
    @Test func aBrowserWithNoReadableTitleIsHeldBack() {
        #expect(ShareGate(app: Self.safari, windowTitle: nil, secureFieldFocused: false) == .blocked(.privateWindow, app: "Safari"))
        #expect(ShareGate(app: Self.safari, windowTitle: "", secureFieldFocused: false) == .blocked(.privateWindow, app: "Safari"))
        #expect(ShareGate(app: Self.safari, windowTitle: "   \n\t ", secureFieldFocused: false) == .blocked(.privateWindow, app: "Safari"))
        #expect(ShareGate(app: AppIdentity(name: "Chrome", bundleID: "com.google.Chrome"), windowTitle: "", secureFieldFocused: false) == .blocked(.privateWindow, app: "Chrome"))
        #expect(ShareGate(app: AppIdentity(name: "Chrome", bundleID: "com.google.Chrome"), windowTitle: nil, secureFieldFocused: false).notice == .privacyHold)
        // Non-browser with blank title stays open.
        #expect(ShareGate(app: Self.design, windowTitle: "", secureFieldFocused: false) == .open)
    }

    @Test func windowExclusionMatchesVersionedManagersLocalesAndBrowserScoping() {
        // Versioned password managers and wallets matched by prefix / exact name.
        for name in ["1Password 8", "1Password 7", "KeePassXC 2.7", "KeePass", "ProtonPass", "Strongbox", "MacPass"] {
            #expect(WindowExclusion.isExcludedApp(bundleID: nil, appName: name), "\(name) should be excluded")
        }
        // Additional browsers recognized for browser-scoped private checks.
        for bundle in [
            "com.apple.SafariTechnologyPreview",
            "org.mozilla.firefoxdeveloperedition",
            "com.duckduckgo.macos.browser",
            "net.mullvad.mullvadbrowser",
        ] {
            #expect(WindowExclusion.isBrowserBundle(bundle), "\(bundle) should be recognized as browser")
        }
        // Localized private browsing markers across Spanish, Italian, Portuguese, and Dutch.
        for title in [
            "Navegación privada — Firefox",
            "Ventana privada",
            "Navigazione privata",
            "Navegação privada",
            "Janela anônima — Chrome",
            "Navegação anônima",
            "Privénavigatie",
            "Privévenster",
        ] {
            #expect(WindowExclusion.checkWindowTitle(title, bundleID: "org.mozilla.firefox") == .privateWindow, "\(title)")
        }
        // Ambiguous "- Private" / "(private)" / "New private" do NOT false-positive on non-browsers.
        #expect(WindowExclusion.checkWindowTitle("notes.md - Private", bundleID: "com.microsoft.VSCode", appName: "Code") == nil)
        #expect(WindowExclusion.checkWindowTitle("repo (private)", bundleID: "com.apple.Terminal", appName: "Terminal") == nil)
        #expect(WindowExclusion.checkWindowTitle("New private branch", bundleID: "com.apple.Notes", appName: "Notes") == nil)
        // Same markers DO block on browsers.
        #expect(WindowExclusion.checkWindowTitle("Docs - Private", bundleID: "com.apple.Safari", appName: "Safari") == .privateWindow)
        #expect(WindowExclusion.checkWindowTitle("Docs (Private)", bundleID: "com.brave.browser", appName: "Brave") == .privateWindow)
        #expect(WindowExclusion.checkWindowTitle("Private", bundleID: "com.apple.Safari", appName: "Safari") == .privateWindow)
        #expect(WindowExclusion.checkWindowTitle("New Private Window", bundleID: "com.apple.Safari", appName: "Safari") == .privateWindow)
    }
}
