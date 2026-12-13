import FatfishCore
import Foundation
import Testing

@Suite("AutoCapturePolicy")
struct AutoCapturePolicyTests {
    private let baseTime = Date(timeIntervalSince1970: 1_760_000_000)

    @Test func markdownSuggestionsIgnoreLinksAndAlreadyWatchedFolders() throws {
        let fm = FileManager.default
        let home = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let docs = home.appendingPathComponent("Documents")
        let logseq = docs.appendingPathComponent("Logseq")
        try fm.createDirectory(at: logseq, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: home) }
        try fm.createSymbolicLink(at: docs.appendingPathComponent("Bear"), withDestinationURL: logseq)
        try Data().write(to: docs.appendingPathComponent("Craft"))
        let matches = ObsidianVaultDiscovery.markdownFolders(home: home)
        #expect(matches.map(\.name) == ["Logseq"])
        #expect(ObsidianVaultDiscovery.unwatchedSuggestions(
            from: matches, watchedFolders: [logseq.path + "/"]
        ).isEmpty)
    }

    @Test func respectsConsentIdleLockAndOnboardGates() {
        let state = AutoCaptureGateState()
        let candidate = AutoCaptureCandidate(bundleID: "com.google.Chrome", appName: "Google Chrome", windowTitle: "Linear · Payment flow")

        #expect(state.evaluate(
            candidate: candidate, now: baseTime, idleSeconds: 1, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: false, onboardRecording: false
        ) == .skip(.autoCaptureOff))

        #expect(state.evaluate(
            candidate: candidate, now: baseTime, idleSeconds: 1, screenLocked: false,
            windowSourceOn: false, autoCaptureEnabled: true, onboardRecording: false
        ) == .skip(.windowSourceOff))

        #expect(state.evaluate(
            candidate: candidate, now: baseTime, idleSeconds: 1, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: true
        ) == .skip(.onboardRecording))

        #expect(state.evaluate(
            candidate: candidate, now: baseTime, idleSeconds: 1, screenLocked: true,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .skip(.screenLocked))

        #expect(state.evaluate(
            candidate: candidate, now: baseTime, idleSeconds: 75, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .skip(.userIdle))

        #expect(state.evaluate(
            candidate: candidate, now: baseTime, idleSeconds: 3, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .capture)
    }

    @Test func blocksExcludedAppsAndPrivateWindowsBeforeCapture() {
        let state = AutoCaptureGateState()
        let onePass = AutoCaptureCandidate(bundleID: "com.1password.1password", appName: "1Password", windowTitle: "Vault")
        let incognito = AutoCaptureCandidate(bundleID: "com.google.Chrome", appName: "Google Chrome", windowTitle: "Docs - Incognito")

        #expect(state.evaluate(
            candidate: onePass, now: baseTime, idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .skip(.excludedApp))

        #expect(state.evaluate(
            candidate: incognito, now: baseTime, idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .skip(.privateWindow))
    }

    @Test func enforcesGlobalSameWindowAndRefusalCooldowns() {
        var state = AutoCaptureGateState()
        let chromeA = AutoCaptureCandidate(bundleID: "com.google.Chrome", appName: "Google Chrome", windowTitle: "Linear · Payment flow")
        let chromeB = AutoCaptureCandidate(bundleID: "com.google.Chrome", appName: "Google Chrome", windowTitle: "Figma · Checkout")
        let login = AutoCaptureCandidate(bundleID: "com.google.Chrome", appName: "Google Chrome", windowTitle: "Sign in")

        state.recordCaptured(chromeA, at: baseTime)

        // Switching to a different tab inside 8s respects global cooldown.
        #expect(state.evaluate(
            candidate: chromeB, now: baseTime.addingTimeInterval(4), idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .skip(.globalCooldown))

        // After 10s, switching to a different tab captures cleanly.
        #expect(state.evaluate(
            candidate: chromeB, now: baseTime.addingTimeInterval(10), idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .capture)

        // Staying on the exact same tab skips for 120s, then refreshes cleanly.
        #expect(state.evaluate(
            candidate: chromeA, now: baseTime.addingTimeInterval(45), idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .skip(.sameWindowCooldown))

        #expect(state.evaluate(
            candidate: chromeA, now: baseTime.addingTimeInterval(125), idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .capture)

        // A refused window (e.g. password field) cools down for 60s without blocking other tabs.
        state.recordRefused(login, at: baseTime.addingTimeInterval(20))
        #expect(state.evaluate(
            candidate: login, now: baseTime.addingTimeInterval(40), idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .skip(.refusalCooldown))
        #expect(state.evaluate(
            candidate: chromeB, now: baseTime.addingTimeInterval(40), idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false
        ) == .capture)
    }

    @Test func parsesGeminiAndOpenCodeAssistantReplies() {
        let now = Date()
        let gemini = MomentItem(
            id: "g1", kind: .code, app: AppIdentity(name: "Claude Code"),
            title: "Gemini: Updated the schema migration cleanly.", body: "", capturedAt: now
        )
        let opencode = MomentItem(
            id: "o1", kind: .code, app: AppIdentity(name: "Claude Code"),
            title: "OpenCode: Uses FTS5 unicode61 tokenizer.", body: "", capturedAt: now
        )
        #expect(gemini.agentReply?.agentName == "Gemini")
        #expect(gemini.agentReply?.title == "Updated the schema migration cleanly.")
        #expect(opencode.agentReply?.agentName == "OpenCode")
        #expect(opencode.agentReply?.title == "Uses FTS5 unicode61 tokenizer.")
    }

    @Test func syntheticClientManagesWatchedFoldersAndAdapters() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
        #expect(try await client.watchedMarkdownFolders().isEmpty)
        try await client.watchMarkdownFolder("/tmp/obsidian-vault")
        #expect(try await client.watchedMarkdownFolders() == ["/tmp/obsidian-vault"])
        try await client.unwatchMarkdownFolder("/tmp/obsidian-vault")
        #expect(try await client.watchedMarkdownFolders().isEmpty)

        #expect(try await client.enabledAgentAdapters().isEmpty)
        try await client.setAgentAdapter(.gemini, enabled: true)
        try await client.setAgentAdapter(.opencode, enabled: true)
        #expect(try await client.enabledAgentAdapters() == [.gemini, .opencode])
        try await client.setAgentAdapter(.gemini, enabled: false)
        #expect(try await client.enabledAgentAdapters() == [.opencode])
    }

    @Test func mcpSetupSnippetIsValidJSONAndMatchesCLI() throws {
        let data = Data(MCPSetupSnippet.configJSON.utf8)
        let parsed = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        let servers = parsed?["mcpServers"] as? [String: Any]
        let fatfish = servers?["fatfish"] as? [String: Any]
        #expect(fatfish?["command"] as? String == "fatfish")
        #expect(fatfish?["args"] as? [String] == ["mcp"])
        #expect(MCPSetupSnippet.claudeCodeCommand == "claude mcp add fatfish -- fatfish mcp")
    }

    @Test func syntheticClientScansGitReposAndRespectsConsent() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
        let scan = try await client.scanGitRepos(in: "/tmp/dev-workspace")
        #expect(scan == GitScanResult(repos: 2, stored: 3, duplicates: 0, rejected: 0))

        try await client.setSource(.git, .disable)
        do {
            _ = try await client.scanGitRepos(in: "/tmp/dev-workspace")
            Issue.record("Expected sourceOff refusal when git is disabled")
        } catch {
            #expect(error == .sourceOff)
        }
    }

    @Test func gateRespectsUserExcludedAppsAndTimedPause() {
        let state = AutoCaptureGateState(policy: .default)
        let slack = AutoCaptureCandidate(
            bundleID: "com.tinyspeck.slackmacgap",
            appName: "Slack",
            windowTitle: "#general"
        )
        let zed = AutoCaptureCandidate(
            bundleID: "dev.zed.Zed",
            appName: "Zed",
            windowTitle: "main.rs"
        )
        let pauseEnd = baseTime.addingTimeInterval(1800)

        // Timed pause blocks capture until deadline, then resumes automatically.
        #expect(state.evaluate(
            candidate: zed, now: baseTime.addingTimeInterval(60), idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false,
            pausedUntil: pauseEnd
        ) == .skip(.paused))
        #expect(state.evaluate(
            candidate: zed, now: pauseEnd, idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false,
            pausedUntil: pauseEnd
        ) == .capture)

        // User-excluded app blocks by app name (case-insensitive) or bundle ID without blocking other apps.
        #expect(state.evaluate(
            candidate: slack, now: baseTime, idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false,
            userExcludedApps: ["slack"]
        ) == .skip(.excludedApp))
        #expect(state.evaluate(
            candidate: slack, now: baseTime, idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false,
            userExcludedApps: ["com.tinyspeck.slackmacgap"]
        ) == .skip(.excludedApp))
        #expect(state.evaluate(
            candidate: zed, now: baseTime, idleSeconds: 0, screenLocked: false,
            windowSourceOn: true, autoCaptureEnabled: true, onboardRecording: false,
            userExcludedApps: ["Slack"]
        ) == .capture)
    }

    @Test func obsidianVaultDiscoveryParsesSanitizesAndFiltersWatchedVaults() {
        let json = """
        {
          "vaults": {
            "a1": { "path": "/Users/demo/Notes/WorkVault/", "ts": 1700000000 },
            "a2": { "path": "/Users/demo/Notes/Personal", "ts": 1700000001 },
            "dup": { "path": "/Users/demo/Notes/WorkVault", "ts": 1700000002 },
            "bad1": { "path": "relative/vault" },
            "bad2": { "path": "/Users/demo/../etc/passwd" }
          }
        }
        """
        let parsed = ObsidianVaultDiscovery.parseVaults(from: Data(json.utf8))
        #expect(parsed == [
            ObsidianVaultSuggestion(path: "/Users/demo/Notes/Personal", name: "Personal"),
            ObsidianVaultSuggestion(path: "/Users/demo/Notes/WorkVault", name: "WorkVault"),
        ])

        let unwatched = ObsidianVaultDiscovery.unwatchedSuggestions(
            from: parsed,
            watchedFolders: ["/Users/demo/Notes/WorkVault/"]
        )
        #expect(unwatched == [
            ObsidianVaultSuggestion(path: "/Users/demo/Notes/Personal", name: "Personal"),
        ])
    }

    @Test func captureSwitchIncludesAllSourcesAndStopsThemTogether() async throws {
        let client = FatfishClient(backend: SyntheticBackend())
        let before = try await client.status()
        #expect(before.source(.shell).state == .paused)
        #expect(!before.source(.cursor).isOn)
        try await client.setAllCapture(true)
        let active = try await client.status()
        #expect(Feeder.allCases.allSatisfy { active.source($0).isOn })
        #expect(active.source(.window).imagesEnabled)
        #expect(try await client.enabledAgentAdapters() == Set(ExtraAgentAdapter.allCases))
        try await client.setAllCapture(false)
        let stopped = try await client.status()
        #expect(!stopped.captureEnabled)
        #expect(Feeder.allCases.allSatisfy { stopped.source($0).state == .off })
        #expect(!stopped.source(.window).imagesEnabled)
        #expect(try await client.enabledAgentAdapters().isEmpty)
        #expect(stopped.globalGitHookInstalled == before.globalGitHookInstalled)
    }

    @Test func appMenuOnlyFiltersTheTimelineAndOpensTheApp() {
        let groups = CaptureMenuPlan.groups(
            for: .card, hasLiveImage: true, hasVisibleScreenText: true, canOpenApp: true
        )
        #expect(groups[1] == [.copySubmenu, .copyLink, .filterByApp, .openApp])
    }
}
