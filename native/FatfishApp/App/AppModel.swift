import AppKit
import FatfishAppKit
import FatfishCore
import FatfishOnboard
import SwiftUI
import UniformTypeIdentifiers

/// How the app was started.
struct LaunchOptions {
    /// `--synthetic` or FATFISH_SYNTHETIC=1: made-up data. No fatfish is run, and no journal, key
    /// or window is read.
    let synthetic: Bool
    /// `--snapshot-dir <dir>`: write the plates there and quit. A plate is always synthetic.
    let snapshotDirectory: URL?
    /// `--qa-dir <dir>`: render real AppKit windows and sheets + assert layout invariants, then quit. Always synthetic.
    let qaDirectory: URL?
    /// `--background`: launch in the menu bar without presenting the timeline window immediately.
    let background: Bool

    static let current = LaunchOptions(arguments: CommandLine.arguments, environment: ProcessInfo.processInfo.environment)

    init(arguments: [String], environment: [String: String]) {
        let flag = arguments.firstIndex(of: "--snapshot-dir")
        snapshotDirectory = flag.flatMap { $0 + 1 < arguments.count ? URL(fileURLWithPath: arguments[$0 + 1]) : nil }
        let qaFlag = arguments.firstIndex(of: "--qa-dir")
        qaDirectory = qaFlag.flatMap { $0 + 1 < arguments.count ? URL(fileURLWithPath: arguments[$0 + 1]) : nil }
        synthetic = snapshotDirectory != nil || qaDirectory != nil || arguments.contains("--synthetic") || environment["FATFISH_SYNTHETIC"] == "1"
        background = arguments.contains("--background")
    }
}

/// What time it is and how to say it. The synthetic clock stands still, in UTC, so a plate reads
/// the same on any Mac. Caches widest-time measurement and relative formatter to avoid per-row churn.
struct AppClock {
    let now: () -> Date
    let calendar: Calendar
    let widestTime: String
    private let locale: Locale
    private let relativeFormatter: RelativeDateTimeFormatter

    static let system = AppClock(now: { .now }, calendar: .current)
    static let synthetic = AppClock(now: { SyntheticFatfishData.now }, calendar: SyntheticFatfishData.calendar)

    init(now: @escaping () -> Date, calendar: Calendar) {
        self.now = now
        self.calendar = calendar
        let locale = calendar.locale ?? .current
        self.locale = locale
        let formatter = RelativeDateTimeFormatter()
        formatter.locale = locale
        formatter.calendar = calendar
        formatter.dateTimeStyle = .named
        self.relativeFormatter = formatter
        let probe = calendar.date(from: DateComponents(year: 2001, month: 1, day: 1, hour: 22, minute: 58)) ?? .distantPast
        self.widestTime = probe.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar, timeZone: calendar.timeZone))
    }

    func time(_ date: Date) -> String {
        date.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar, timeZone: calendar.timeZone))
    }

    func day(_ date: Date) -> String {
        MomentDaySection.title(of: date, now: now(), calendar: calendar)
    }

    /// "7 minutes ago", "yesterday".
    func ago(_ date: Date) -> String {
        relativeFormatter.localizedString(for: date, relativeTo: now())
    }
}

/// Everything the windows show, and everything a person can ask of fatfish from them.
@Observable
final class AppModel {
    enum Sheet: String, Identifiable {
        case settings, note, savedTasks

        var id: Self { self }
    }

    enum SettingsTab: String, CaseIterable, Identifiable, Sendable {
        case sources = "Sources"
        case shortcuts = "Shortcuts"
        case permissions = "Permissions"
        case updates = "Updates"
        case data = "Data"

        var id: Self { self }
    }

    /// Forgetting takes two yeses after the preview.
    enum Forget: Equatable {
        case idle
        case previewed(ForgetPreview)
        case confirming(ForgetPreview)
        case done(ForgetResult)
    }

    enum ContextMenuTarget: Equatable {
        case moment(Moment)
        case capture(MomentItem, surface: CaptureMenuSurface)
        case sourcesDropdown
    }

    struct ActiveContextMenu: Identifiable, Equatable {
        let id: UUID
        let target: ContextMenuTarget
        let anchor: CGPoint

        init(id: UUID = UUID(), target: ContextMenuTarget, anchor: CGPoint = .zero) {
            self.id = id
            self.target = target
            self.anchor = anchor
        }
    }

    enum ForgetMenuTarget: Identifiable, Equatable {
        case item(MomentItem)
        case moment(Moment)

        var id: String {
            switch self {
            case .item(let item): "item-\(item.id)"
            case .moment(let moment): "moment-\(moment.id)"
            }
        }

        var confirmationTitle: String {
            switch self {
            case .item(let item): "Forget \"\(item.title)\"?"
            case .moment(let moment):
                moment.items.count == 1
                    ? "Forget \"\(moment.title)\"?"
                    : "Forget \(moment.items.count) items in \"\(moment.title)\"?"
            }
        }

        var confirmationMessage: String {
            "This permanently removes the selected capture from your local encrypted journal."
        }
    }

    let clock: AppClock
    let isSynthetic: Bool
    let currentAppVersion: AppVersion
    /// `/onboard`: the task being explained, if one is.
    let onboard: OnboardModel
    let media = MediaCache()
    var showsInterview: Bool { isShowingOnboard && onboard.isOpen && !showsFirstRunSetup }
    @ObservationIgnored private var deferredTimelineRefresh = false
    /// The window shows `/onboard` where the timeline was. Capture carries on either way.
    var isShowingOnboard = false {
        didSet {
            guard isShowingOnboard && !oldValue else { return }
            // Keep the selected moment and its scroll position, but release
            // enlarged images before allocating any walkthrough frames.
            if lightboxItem != nil { closeLightbox() }
            if inspected != nil { inspect(nil) }
            media.clearLightboxPictures()
        }
    }
    @ObservationIgnored private let client: FatfishClient
    @ObservationIgnored private let transport: FatfishTransport?
    @ObservationIgnored private let updater: ReleaseUpdater

    private(set) var sections: [MomentDaySection] = []
    var selection: Moment.ID?
    /// Multi-selected moment IDs when ⌘-clicking or ⇧-clicking in the timeline sidebar (>1 activates batch bar).
    var selectedMomentIDs: Set<Moment.ID> = []
    /// The item the reading column has the keyboard on.
    var itemSelection: MomentItem.ID?
    var query = ""
    var scope = SearchScope.all
    var selectedAppFilters: Set<String> = []
    var activeMenu: ActiveContextMenu?
    var pendingForgetTarget: ForgetMenuTarget?
    private(set) var toast: String?
    var sheet: Sheet?
    var selectedSavedTask: OnboardLink?
    private(set) var savedLinkRequests = 0
    var settingsTab = SettingsTab.sources
    private(set) var status: Result<JournalStatus, FatfishError>?
    private(set) var timelineError: FatfishError?
    private(set) var permissions = PermissionStatus(accessibility: false, screenRecording: false)
    private(set) var duplicateAppBundles: [URL] = []
    private(set) var captureShortcut: ShortcutBinding = .defaultCapture
    private(set) var onboardShortcut: ShortcutBinding = .defaultOnboard
    private(set) var captureHotkeyRegistered = true
    private(set) var onboardHotkeyRegistered = true
    private(set) var inspected: MomentItem?
    private(set) var inspectedText: String?
    private(set) var inspectedError: String?
    private(set) var inspectedPicture: NSImage?
    var lightboxItem: MomentItem?
    private(set) var lightboxText: String?
    private(set) var lightboxPicture: NSImage?
    private(set) var lightboxSimilar: [SimilarHit] = []
    private(set) var isLoadingLightbox = false
    private(set) var lightboxError: String?
    private(set) var hud: AppshotPreview?
    private(set) var forget = Forget.idle
    /// Brief guard on entering `.confirming` so a double-click on "Forget…" cannot immediately hit "Forget for good".
    private(set) var forgetConfirmArmed = false
    /// What fatfish said when a setting could not be changed.
    private(set) var notice: String? {
        didSet {
            // It appears silently in the sheet, so VoiceOver hears it too.
            if let notice, notice != oldValue { AccessibilityNotification.Announcement(notice).post() }
        }
    }
    /// Non-nil while stepping through first-time setup inside the window. Persisted across macOS's
    /// Quit & Reopen when granting Screen Recording so onboarding resumes right where it left off.
    var setupStep: SetupStep? {
        didSet {
            guard !isSynthetic, setupStep != oldValue else { return }
            SetupProgressStore.save(setupStep)
        }
    }
    private(set) var isInitializing = false
    private(set) var isInstallingGitHook = false
    private(set) var isScanningGitRepos = false
    private(set) var setupError: String?
    /// Bumped to ask the window to put the cursor in its search field.
    private(set) var searchRequests = 0
    private(set) var updateState = UpdateCheckState.idle
    /// Opt-in automatic update checks (default OFF so fresh installs remain strictly zero-network).
    var automaticUpdateChecksEnabled = false {
        didSet {
            guard !isSynthetic, automaticUpdateChecksEnabled != oldValue else { return }
            UpdatePreferencesStore.setAutomaticCheckEnabled(automaticUpdateChecksEnabled)
            if automaticUpdateChecksEnabled {
                startAutomaticUpdateLoop(immediate: true)
            } else {
                updatePollTask?.cancel()
                updatePollTask = nil
            }
        }
    }
    /// Opt-in voice note dictation toggle for Quick Note (strictly default OFF; never requests microphone access).
    var voiceNotesEnabled = false {
        didSet {
            guard !isSynthetic, voiceNotesEnabled != oldValue else { return }
            UserDefaults.standard.set(voiceNotesEnabled, forKey: Self.voiceNotesEnabledKey)
        }
    }
    /// Existing preferences survive upgrades until the person changes the capture switch.
    private(set) var autoCaptureEnabled = false {
        didSet {
            guard autoCaptureEnabled != oldValue else { return }
            if !isSynthetic {
                UserDefaults.standard.set(autoCaptureEnabled, forKey: Self.autoCaptureEnabledKey)
            }
            if !autoCaptureEnabled {
                resumeAutoCapture(silent: true)
            }
            reconcileAutoCaptureMonitor()
        }
    }
    /// Legacy exclusions still apply until the user explicitly chooses all apps.
    private(set) var autoCaptureExcludedApps: [String] = []
    /// Optional timed pause deadline for passive auto-capture (e.g. Pause 30m).
    private(set) var autoCapturePausedUntil: Date?
    /// Watched local Markdown / Obsidian folders (`schema_meta['feed_roots']`) and opt-in extra agent adapters.
    private(set) var watchedFolders: [String] = []
    private(set) var suggestedObsidianVaults: [ObsidianVaultSuggestion] = []
    private var enabledAdapters: Set<ExtraAgentAdapter>?
    private(set) var isUpdatingCollectionConfig = false

    /// Resizable timeline sidebar width (clamped to `Metric.minTimelineWidth...Metric.maxTimelineWidth`).
    var sidebarWidth: CGFloat = Metric.timelineWidth

    private static let voiceNotesEnabledKey = "org.fatfish.voiceNotesEnabled"
    private static let autoCaptureEnabledKey = "org.fatfish.autoCaptureEnabled"
    private static let autoCaptureExcludedAppsKey = "org.fatfish.autoCaptureExcludedApps"
    private static let sidebarWidthKey = "org.fatfish.sidebarWidth"
    private static let feederSyncInterval: Duration = .seconds(120)
    private static let manualFeederSyncCooldown: Duration = .seconds(10)

    @ObservationIgnored private var hotkeyRegistrar: ((ShortcutBinding, ShortcutBinding) -> (capture: Bool, onboard: Bool))?
    @ObservationIgnored private var autoCaptureMonitor: AutoCaptureMonitor?
    @ObservationIgnored private var statusTask: Task<Void, Never>?
    @ObservationIgnored private var permissionRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var feederSyncTask: Task<Void, Never>?
    @ObservationIgnored private var updatePollTask: Task<Void, Never>?
    @ObservationIgnored private var updateActionTask: Task<Void, Never>?
    @ObservationIgnored private var inspectTask: Task<Void, Never>?
    @ObservationIgnored private var lightboxTask: Task<Void, Never>?
    @ObservationIgnored private var lightboxGeneration = 0
    @ObservationIgnored private var hudTimer: Task<Void, Never>?
    @ObservationIgnored private var toastTimer: Task<Void, Never>?
    @ObservationIgnored private var forgetArmTask: Task<Void, Never>?
    @ObservationIgnored private var syntheticCaptures = 0
    @ObservationIgnored private var refreshGeneration = 0
    @ObservationIgnored private var isWindowOpen = false
    @ObservationIgnored private var isCapturing = false
    @ObservationIgnored private var isOpeningOnboard = false
    @ObservationIgnored private var isCheckingForUpdates = false
    @ObservationIgnored private var isSyncingFeeders = false
    @ObservationIgnored private var pendingSyncFeeders: [Feeder] = []
    @ObservationIgnored private var lastFeederSyncAt: ContinuousClock.Instant?
    @ObservationIgnored private var autoCaptureResumeTask: Task<Void, Never>?

    init(options: LaunchOptions, updater: ReleaseUpdater? = nil) {
        isSynthetic = options.synthetic
        clock = options.synthetic ? .synthetic : .system
        self.updater = updater ?? ReleaseUpdater(
            installer: TarballReleaseInstaller(
                expectedSigningAuthority: options.synthetic ? nil : PermissionProbe.signingAuthority
            )
        )
        let rawVersion = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0"
        currentAppVersion = AppVersion(parsing: rawVersion) ?? AppVersion(major: 0, minor: 0, patch: 0)!
        if options.synthetic {
            let synthetic = SyntheticOnboardBackend()
            transport = nil
            client = FatfishClient(backend: synthetic)
            onboard = OnboardModel(synthetic: synthetic)
            permissions = SyntheticFatfishData.permissions
        } else {
            let live = FatfishTransport()
            transport = live
            client = FatfishClient(backend: live)
            onboard = OnboardModel(transport: live)
            permissions = PermissionProbe.read()
            duplicateAppBundles = PermissionProbe.duplicateAppBundleURLs()
            setupStep = SetupProgressStore.load()
            automaticUpdateChecksEnabled = UpdatePreferencesStore.isAutomaticCheckEnabled()
            voiceNotesEnabled = UserDefaults.standard.bool(forKey: Self.voiceNotesEnabledKey)
            autoCaptureEnabled = UserDefaults.standard.bool(forKey: Self.autoCaptureEnabledKey)
            if let savedExcluded = UserDefaults.standard.stringArray(forKey: Self.autoCaptureExcludedAppsKey) {
                autoCaptureExcludedApps = Self.normalizedExcludedApps(savedExcluded)
            }
            let savedSidebarWidth = UserDefaults.standard.double(forKey: Self.sidebarWidthKey)
            if savedSidebarWidth > 0 {
                sidebarWidth = min(Metric.maxTimelineWidth, max(Metric.minTimelineWidth, CGFloat(savedSidebarWidth).rounded()))
            }
            let savedShortcuts = ShortcutPreferencesStore.loadPair()
            captureShortcut = savedShortcuts.capture
            onboardShortcut = savedShortcuts.onboard
        }
    }

    func saveSidebarWidth() {
        guard !isSynthetic else { return }
        let clamped = min(Metric.maxTimelineWidth, max(Metric.minTimelineWidth, sidebarWidth.rounded()))
        sidebarWidth = clamped
        UserDefaults.standard.set(Double(clamped), forKey: Self.sidebarWidthKey)
    }

    func resetSidebarWidth() {
        sidebarWidth = Metric.timelineWidth
        guard !isSynthetic else { return }
        UserDefaults.standard.removeObject(forKey: Self.sidebarWidthKey)
    }

    var appVersionString: String { currentAppVersion.description }

    var fishState: FishState { FishState(status: status, permissions: permissions) }
    var displayedSections: [MomentDaySection] {
        MomentFilter.apply(sections: sections, selectedAppKeys: selectedAppFilters)
    }
    var availableAppFilterOptions: [AppFilterOption] {
        AppFilterOption.catalog(from: sections)
    }
    var moments: [Moment] { displayedSections.flatMap(\.moments) }
    var pictures: [MomentItem.ID: NSImage] { media.pictures }
    var icons: [String: NSImage] { media.icons }

    var isNotInitialized: Bool {
        if case .failure(.notInitialized) = status { return true }
        return false
    }

    private var isJournalBrokenOrMissingCLI: Bool {
        switch status {
        case .failure(.notInstalled), .failure(.journalUnavailable): true
        default: false
        }
    }

    var showsFirstRunSetup: Bool {
        isNotInitialized || (setupStep != nil && !isJournalBrokenOrMissingCLI)
    }

    var activeSetupStep: SetupStep {
        if isNotInitialized { return .journal }
        return setupStep ?? .permissions
    }

    var selected: Moment? {
        guard let selection else { return nil }
        for section in displayedSections {
            if let found = section.moments.first(where: { $0.id == selection }) {
                return found
            }
        }
        return nil
    }

    var hasMultiSelection: Bool {
        selectedMoments.count > 1
    }

    /// Multi-selected moments currently visible in the timeline, ordered chronologically oldest-first.
    var selectedMoments: [Moment] {
        guard !selectedMomentIDs.isEmpty else { return [] }
        return moments
            .filter { selectedMomentIDs.contains($0.id) }
            .sorted { $0.startedAt < $1.startedAt }
    }

    func chooseMoment(_ moment: Moment, command: Bool, shift: Bool) {
        if lightboxItem != nil { closeLightbox() }
        if inspected != nil { inspect(nil) }
        let orderedIDs = moments.map(\.id)
        let result = MomentSelectionHelper.updatedSelection(
            current: selectedMomentIDs,
            anchor: selection,
            clicked: moment.id,
            in: orderedIDs,
            command: command,
            shift: shift
        )
        selectedMomentIDs = result.selection
        selection = result.primary
        itemSelection = nil
    }

    func clearMultiSelection() {
        selectedMomentIDs.removeAll()
    }

    var isFiltered: Bool { !RPCRequest.words(query).isEmpty || scope != .all || !selectedAppFilters.isEmpty }

    /// Opens Settings directly onto the requested tab. When the journal isn't initialized yet,
    /// keeps Permissions and Updates reachable instead of silently ignoring menu actions.
    func openSettings(_ tab: SettingsTab = .sources) {
        dismissMenu()
        notice = nil
        if isNotInitialized && (tab == .sources || tab == .data) {
            settingsTab = .updates
        } else {
            settingsTab = tab
        }
        sheet = .settings
    }

    func clearNotice() {
        notice = nil
    }

    func recordHotkeyRegistration(captureRegistered: Bool, onboardRegistered: Bool) {
        captureHotkeyRegistered = captureRegistered
        onboardHotkeyRegistered = onboardRegistered
    }

    /// Connects the live global hotkey registrar from `AppDelegate` and registers current bindings.
    /// Never called in synthetic/snapshot/QA mode.
    func installHotkeyRegistrar(_ registrar: @escaping (ShortcutBinding, ShortcutBinding) -> (capture: Bool, onboard: Bool)) {
        hotkeyRegistrar = registrar
        reregisterHotkeys()
    }

    func reregisterHotkeys() {
        guard let hotkeyRegistrar else { return }
        let result = hotkeyRegistrar(captureShortcut, onboardShortcut)
        recordHotkeyRegistration(captureRegistered: result.capture, onboardRegistered: result.onboard)
    }

    /// Temporarily suspends active global shortcuts while the Settings recorder is capturing input.
    func setShortcutRecording(_ active: Bool) {
        guard !isSynthetic else { return }
        GlobalHotkey.setSuspended(active)
    }

    func shortcut(for action: GlobalHotkey.Shortcut) -> ShortcutBinding {
        switch action {
        case .capture: captureShortcut
        case .onboard: onboardShortcut
        }
    }

    func isHotkeyRegistered(for action: GlobalHotkey.Shortcut) -> Bool {
        switch action {
        case .capture: captureHotkeyRegistered
        case .onboard: onboardHotkeyRegistered
        }
    }

    /// Updates one customizable shortcut, preventing duplicate collisions and persisting to
    /// `UserDefaults` only outside synthetic/snapshot/QA mode. Returns an error sentence on refusal.
    @discardableResult
    func updateShortcut(_ binding: ShortcutBinding, for action: GlobalHotkey.Shortcut) -> String? {
        guard binding.isValid else {
            return "Include ⌘, ⌥, or ⌃ — or press Left ⌥ + Right ⌥."
        }
        let otherAction: GlobalHotkey.Shortcut = action == .capture ? .onboard : .capture
        if shortcut(for: otherAction) == binding {
            return action == .capture
                ? "Already used by Explain a task."
                : "Already used by Capture front window."
        }
        switch action {
        case .capture:
            captureShortcut = binding
            if !isSynthetic { ShortcutPreferencesStore.saveCapture(binding) }
        case .onboard:
            onboardShortcut = binding
            if !isSynthetic { ShortcutPreferencesStore.saveOnboard(binding) }
        }
        reregisterHotkeys()
        return nil
    }

    func resetShortcut(for action: GlobalHotkey.Shortcut) {
        let fallback = action.defaultBinding
        let otherAction: GlobalHotkey.Shortcut = action == .capture ? .onboard : .capture
        // If the other action currently holds our default, restore both cleanly so there is no collision.
        if shortcut(for: otherAction) == fallback {
            captureShortcut = .defaultCapture
            onboardShortcut = .defaultOnboard
            if !isSynthetic {
                ShortcutPreferencesStore.saveCapture(.defaultCapture)
                ShortcutPreferencesStore.saveOnboard(.defaultOnboard)
            }
            reregisterHotkeys()
            return
        }
        _ = updateShortcut(fallback, for: action)
    }

    var needsShortcutAttention: Bool {
        !captureHotkeyRegistered || !onboardHotkeyRegistered
    }

    var permissionAttention: String? {
        guard case .success(let health) = status else { return nil }
        return FishState.permissionMessage(window: health.source(.window), permissions: permissions)
    }

    var sourceAttention: String? { FishState.sourceMessage(status) }

    var needsPermissionAttention: Bool { permissionAttention != nil }

    /// Synthetic-only QA helpers for rendering empty-timeline and update-available states.
    func setSyntheticEmptyTimeline() {
        guard isSynthetic else { return }
        timelineError = nil
        sections = []
        selection = nil
        itemSelection = nil
    }

    func setSyntheticMoments(_ moments: [Moment]) {
        guard isSynthetic else { return }
        timelineError = nil
        sections = MomentDaySection.sections(of: moments, calendar: SyntheticFatfishData.calendar)
        selection = sections.first?.moments.first?.id
        itemSelection = nil
    }

    func setSyntheticUpdateState(_ state: UpdateCheckState) {
        guard isSynthetic else { return }
        updateState = state
    }

    /// Off for a source the person never configured, and while status is unknown.
    func source(_ feeder: Feeder) -> SourceStatus {
        (try? status?.get())?.source(feeder) ?? SourceStatus(feeder: feeder, state: .off)
    }

    var isGlobalGitHookInstalled: Bool {
        (try? status?.get())?.globalGitHookInstalled ?? false
    }

    /// Bounded synchronous cleanup on app exit.
    func shutdown() {
        autoCaptureMonitor?.stop()
        autoCaptureMonitor = nil
        statusTask?.cancel()
        permissionRefreshTask?.cancel()
        permissionRefreshTask = nil
        feederSyncTask?.cancel()
        feederSyncTask = nil
        updatePollTask?.cancel()
        updateActionTask?.cancel()
        inspectTask?.cancel()
        lightboxTask?.cancel()
        hudTimer?.cancel()
        toastTimer?.cancel()
        toastTimer = nil
        autoCaptureResumeTask?.cancel()
        autoCaptureResumeTask = nil
        forgetArmTask?.cancel()
        onboard.shutdown()
        transport?.shutdown()
    }

    // MARK: Timeline

    /// Reads permissions and status again: all the fish in the menu bar needs.
    /// Guards assignments so unchanged 60s polls cause zero `@Observable` or status-bar churn.
    func refreshStatus() async {
        refreshPermissionsOnly()
        let nextStatus: Result<JournalStatus, FatfishError>
        do {
            nextStatus = .success(try await client.status())
        } catch {
            guard !Task.isCancelled else { return }
            nextStatus = .failure(error)
        }
        guard !Task.isCancelled else { return }
        if status != nextStatus { status = nextStatus }
        reconcileAutoCaptureMonitor()
    }

    /// Refreshes missed while the interview was on screen collapse into
    /// one read when returning to the timeline.
    func refreshDeferredTimeline() async {
        guard deferredTimelineRefresh, !showsInterview, isWindowOpen || isSynthetic else { return }
        await refreshTimeline()
    }

    /// Reads the timeline matching the current `(query, scope)` with a monotonic generation guard
    /// so stale completions or cancelled tasks never overwrite newer results.
    func refreshTimeline() async {
        refreshGeneration += 1
        deferredTimelineRefresh = showsInterview
        guard !deferredTimelineRefresh else { return }
        let generation = refreshGeneration
        let activeQuery = query
        let activeScope = scope
        let words = RPCRequest.words(activeQuery)
        do {
            let fetched = try await (words.isEmpty ? client.moments(in: activeScope) : client.search(activeQuery, in: activeScope))
            guard !Task.isCancelled, generation == refreshGeneration, query == activeQuery, scope == activeScope else { return }
            guard !showsInterview else {
                deferredTimelineRefresh = true
                return
            }
            timelineError = nil
            sections = MomentDaySection.sections(of: fetched, calendar: clock.calendar)
            if !selectedMomentIDs.isEmpty {
                let valid = Set(fetched.map(\.id))
                selectedMomentIDs.formIntersection(valid)
            }
        } catch .busy {
            // Another fatfish is writing: keep the current timeline until the next refresh.
            return
        } catch {
            guard !Task.isCancelled, generation == refreshGeneration, query == activeQuery, scope == activeScope else { return }
            timelineError = error
            return
        }
        if selected == nil { selection = displayedSections.first?.moments.first?.id }
        if !isSynthetic {
            var seen: Set<String> = []
            var apps: [String] = []
            for section in sections {
                for moment in section.moments {
                    for item in moment.items {
                        let lookupName: String? = switch item.kind {
                        case .appshot: item.app.name
                        case .code where item.feeder == .cursor: "Cursor"
                        case .code, .note: nil
                        }
                        if let lookupName, seen.insert(lookupName).inserted {
                            apps.append(lookupName)
                        }
                    }
                }
            }
            if !apps.isEmpty {
                await media.ensureIcons(for: apps)
            }
        }
    }

    /// Reads status and (when the timeline window is open or in synthetic mode) the timeline.
    func refresh() async {
        await refreshStatus()
        guard !Task.isCancelled else { return }
        if isWindowOpen || isSynthetic {
            await refreshTimeline()
        }
    }

    /// Explicit user refresh (`⌘R` or Retry): refreshes status/timeline and runs a throttled,
    /// consent-gated sync of enabled file-backed feeders.
    func manualRefresh() async {
        await refresh()
        guard !Task.isCancelled else { return }
        await syncEnabledFeeders(force: false)
    }

    /// Coalesced, non-overlapping background sync of enabled file-backed feeders (`shell`,
    /// `transcript`, `codex`, `cursor`, plus watched Markdown folders under `note` over warm RPC).
    /// Strictly checks consent (`status.source(feeder).isOn`) before syncing any feeder; never
    /// syncs disabled or paused sources.
    func syncEnabledFeeders(feeders: [Feeder] = Feeder.syncableFeeders + [.note], force: Bool = false) async {
        guard !isSynthetic, !isNotInitialized else { return }
        guard case .success = status else { return }
        if !force, let last = lastFeederSyncAt, ContinuousClock.now - last < Self.manualFeederSyncCooldown {
            return
        }
        if isSyncingFeeders {
            if force {
                for feeder in feeders where !pendingSyncFeeders.contains(feeder) {
                    pendingSyncFeeders.append(feeder)
                }
            }
            return
        }
        isSyncingFeeders = true
        defer { isSyncingFeeders = false }

        var batch = feeders
        var totalStored = 0
        while !batch.isEmpty, !Task.isCancelled {
            guard case .success(let health) = status else { break }
            lastFeederSyncAt = .now
            totalStored += await client.syncEnabledFeeders(using: health, feeders: batch)
            guard !pendingSyncFeeders.isEmpty else { break }
            batch = pendingSyncFeeders
            pendingSyncFeeders.removeAll()
        }
        guard totalStored > 0, !Task.isCancelled else { return }
        await refreshStatus()
        guard !Task.isCancelled else { return }
        if isWindowOpen {
            await refreshTimeline()
        }
    }

    func windowOpened() {
        isWindowOpen = true
    }

    /// Keeps status fresh for the fish while the app runs, window or no window, and periodically
    /// syncs enabled file-backed feeders in the background. The timeline is read only while open.
    func start() {
        statusTask?.cancel()
        permissionRefreshTask?.cancel()
        permissionRefreshTask = nil
        statusTask = Task {
            while !Task.isCancelled {
                await refreshStatus()
                try? await Task.sleep(for: .seconds(60))
            }
        }
        feederSyncTask?.cancel()
        if !isSynthetic {
            feederSyncTask = Task { [weak self] in
                while let self, !Task.isCancelled {
                    if self.status != nil { break }
                    try? await Task.sleep(for: .milliseconds(250))
                }
                while let self, !Task.isCancelled {
                    await self.syncEnabledFeeders(feeders: Feeder.syncableFeeders + [.note], force: true)
                    try? await Task.sleep(for: Self.feederSyncInterval)
                }
            }
        }
        if !isSynthetic && automaticUpdateChecksEnabled {
            startAutomaticUpdateLoop(immediate: false)
        }
        reconcileAutoCaptureMonitor()
    }

    private func reconcileAutoCaptureMonitor() {
        guard !isSynthetic else { return }
        let shouldRun = autoCaptureEnabled && source(.window).isOn && permissions.accessibility
        if shouldRun {
            if autoCaptureMonitor == nil {
                autoCaptureMonitor = AutoCaptureMonitor(
                    readContext: { [weak self] in
                        guard let self else {
                            return AutoCaptureMonitor.Context(
                                windowSourceOn: false, autoCaptureEnabled: false, onboardRecording: false
                            )
                        }
                        return AutoCaptureMonitor.Context(
                            windowSourceOn: self.source(.window).isOn,
                            autoCaptureEnabled: self.autoCaptureEnabled,
                            onboardRecording: self.onboard.suppressesAutomaticCapture,
                            pausedUntil: self.autoCapturePausedUntil,
                            userExcludedApps: Set(self.autoCaptureExcludedApps)
                        )
                    },
                    onCapture: { [weak self] in
                        await self?.capture(silent: true)
                    }
                )
            }
            autoCaptureMonitor?.start()
        } else {
            autoCaptureMonitor?.stop()
        }
    }

    /// The window closed: release everything read from the journal and cached bitmaps.
    func windowClosed() {
        isWindowOpen = false
        deferredTimelineRefresh = false
        refreshGeneration += 1
        timelineError = nil
        selection = nil
        selectedMomentIDs.removeAll()
        itemSelection = nil
        sections = []
        media.clearAll()
        sheet = nil
        activeMenu = nil
        pendingForgetTarget = nil
        toast = nil
        toastTimer?.cancel()
        toastTimer = nil
        notice = nil
        cancelForget()
        inspect(nil)
        closeLightbox()
    }

    func move(_ delta: Int) {
        let moments = moments
        selectedMomentIDs.removeAll()
        guard let index = moments.firstIndex(where: { $0.id == selection }) else {
            selection = moments.first?.id
            return
        }
        selection = moments[min(max(index + delta, 0), moments.count - 1)].id
        itemSelection = nil
    }

    /// Steps through the selected moment's items in visual reading order.
    func moveItem(_ delta: Int) {
        guard let items = selected?.readingItems, !items.isEmpty else { return }
        let index = items.firstIndex { $0.id == itemSelection }.map { $0 + delta } ?? 0
        itemSelection = items[min(max(index, 0), items.count - 1)].id
    }

    func focusSearch() { searchRequests += 1 }

    func clearSearch() {
        query = ""
        scope = .all
        selectedAppFilters.removeAll()
        if selected == nil { selection = displayedSections.first?.moments.first?.id }
    }

    // MARK: Liquid Glass Context Menus & Capture Actions

    func openMomentMenu(_ moment: Moment, at point: CGPoint) {
        selection = moment.id
        activeMenu = ActiveContextMenu(target: .moment(moment), anchor: point)
    }

    func openCaptureMenu(_ item: MomentItem, surface: CaptureMenuSurface, at point: CGPoint) {
        if surface != .similarHit {
            itemSelection = item.id
        }
        activeMenu = ActiveContextMenu(target: .capture(item, surface: surface), anchor: point)
    }

    /// Reports whether `item` has on-device OCR text (`## Visible screen text`) available to copy.
    /// Uses full loaded text when open in Lightbox or Inspect; otherwise checks the item body snippet.
    func hasVisibleScreenText(for item: MomentItem) -> Bool {
        if lightboxItem?.id == item.id, let text = lightboxText {
            return ItemClipboardFormatter.visibleScreenText(from: text) != nil
        }
        if inspected?.id == item.id, let text = inspectedText {
            return ItemClipboardFormatter.visibleScreenText(from: text) != nil
        }
        if ItemClipboardFormatter.visibleScreenText(from: item.body) != nil {
            return true
        }
        // Reading-column snippets truncate around 240 bytes, which may cut off before the OCR heading.
        return item.hasImage && (item.body.hasSuffix("...") || item.body.hasSuffix("…"))
    }

    func openSourcesDropdown() {
        activeMenu = ActiveContextMenu(target: .sourcesDropdown, anchor: .zero)
    }

    func dismissMenu() {
        activeMenu = nil
    }

    func showToast(_ message: String) {
        toast = message
        AccessibilityNotification.Announcement(message).post()
        toastTimer?.cancel()
        toastTimer = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2.2))
            guard let self, !Task.isCancelled, self.toast == message else { return }
            self.toast = nil
        }
    }

    func toggleAppFilter(_ key: String, displayName: String? = nil) {
        let normalized = key.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !normalized.isEmpty else { return }
        if selectedAppFilters.contains(normalized) {
            selectedAppFilters.remove(normalized)
        } else {
            selectedAppFilters.insert(normalized)
        }
        if selected == nil {
            selection = displayedSections.first?.moments.first?.id
        }
        if selectedAppFilters.isEmpty {
            showToast("Showing all apps")
        } else if selectedAppFilters.count == 1, let displayName {
            showToast("Filtered by \(displayName)")
        } else {
            showToast("Filtered · \(selectedAppFilters.count) apps")
        }
    }

    func clearAppFilters() {
        guard !selectedAppFilters.isEmpty else { return }
        selectedAppFilters.removeAll()
        if selected == nil {
            selection = displayedSections.first?.moments.first?.id
        }
        showToast("Showing all apps")
    }

    var activeAppFilterSummary: String {
        guard !selectedAppFilters.isEmpty else { return "" }
        let names = availableAppFilterOptions
            .filter { selectedAppFilters.contains($0.id) }
            .map(\.name)
        let resolved = names.isEmpty ? Array(selectedAppFilters.sorted()) : names
        if resolved.count == 1 { return resolved[0] }
        if resolved.count == 2 { return "\(resolved[0]), \(resolved[1])" }
        return "\(resolved[0]), \(resolved[1]) +\(resolved.count - 2)"
    }

    /// Loads full-resolution picture bytes for clipboard copy or PNG save, always unlinking
    /// any materialized view file via `MediaCache` / `SecureImageLoader`.
    private func loadFullPictureForExport(_ item: MomentItem) async -> NSImage? {
        guard item.hasImage else { return nil }
        if isSynthetic {
            return Self.renderSyntheticPicture(for: item)
        }
        return await media.loadFullPicture(for: item, maxPixelSize: 4096) { () async throws(FatfishError) in
            try await client.image(of: item.id)
        }
    }

    private static func pngData(from image: NSImage) -> Data? {
        var proposed = NSRect(origin: .zero, size: image.size)
        guard let cgImage = image.cgImage(forProposedRect: &proposed, context: nil, hints: nil) else {
            guard let tiff = image.tiffRepresentation, let rep = NSBitmapImageRep(data: tiff) else { return nil }
            return rep.representation(using: .png, properties: [:])
        }
        let rep = NSBitmapImageRep(cgImage: cgImage)
        return rep.representation(using: .png, properties: [:])
    }

    func copyScreenshot(of item: MomentItem) async {
        guard let image = await loadFullPictureForExport(item) else {
            showToast("Image unavailable")
            return
        }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        let pbItem = NSPasteboardItem()
        if let png = Self.pngData(from: image) {
            pbItem.setData(png, forType: .png)
        }
        if let tiff = image.tiffRepresentation {
            pbItem.setData(tiff, forType: .tiff)
        }
        if !pasteboard.writeObjects([pbItem]) {
            _ = pasteboard.writeObjects([image])
        }
        showToast("Copied image")
    }

    func saveScreenshotAs(of item: MomentItem) async {
        guard !isSynthetic else {
            showToast("Saved image")
            return
        }
        guard let image = await loadFullPictureForExport(item),
            let png = Self.pngData(from: image)
        else {
            showToast("Image unavailable")
            return
        }
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.png]
        panel.canCreateDirectories = true
        panel.isExtensionHidden = false
        panel.nameFieldStringValue = ItemClipboardFormatter.suggestedScreenshotFilename(for: item, calendar: clock.calendar)
        let response = panel.runModal()
        guard response == .OK, let destination = panel.url else { return }
        do {
            try png.write(to: destination, options: .atomic)
            showToast("Saved image")
        } catch {
            showToast("Could not save image")
        }
    }

    func copyText(of item: MomentItem) async {
        let resolved: String
        if let loaded = try? await client.text(of: item.id), !loaded.isEmpty {
            resolved = loaded
        } else {
            resolved = item.body.isEmpty ? item.title : item.body
        }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(resolved, forType: .string)
        showToast("Copied text")
    }

    func copyText(of moment: Moment) async {
        var parts: [String] = []
        for item in moment.items {
            if let loaded = try? await client.text(of: item.id), !loaded.isEmpty {
                parts.append(loaded)
            } else if !item.body.isEmpty {
                parts.append(item.body)
            } else {
                parts.append(item.title)
            }
        }
        let joined = parts.joined(separator: "\n\n")
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(joined, forType: .string)
        showToast("Copied text")
    }

    func copyVisibleScreenText(of item: MomentItem) async {
        let raw: String
        if let loaded = try? await client.text(of: item.id), !loaded.isEmpty {
            raw = loaded
        } else {
            raw = item.body
        }
        guard let ocr = ItemClipboardFormatter.visibleScreenText(from: raw) else {
            showToast("No visible screen text")
            return
        }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(ocr, forType: .string)
        showToast("Copied screen text")
    }

    func copyMarkdown(of item: MomentItem) async {
        let fullText = (try? await client.text(of: item.id)) ?? item.body
        let stamp = "\(clock.day(item.capturedAt)) · \(clock.time(item.capturedAt))"
        let md = ItemClipboardFormatter.markdown(for: item, fullText: fullText, timestamp: stamp)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(md, forType: .string)
        showToast("Copied Markdown")
    }

    func copyMarkdown(of moment: Moment) async {
        var texts: [MomentItem.ID: String] = [:]
        for item in moment.items {
            if let loaded = try? await client.text(of: item.id) {
                texts[item.id] = loaded
            }
        }
        let stamp = "\(clock.day(moment.startedAt)) · \(clock.time(moment.startedAt))"
        let md = ItemClipboardFormatter.markdown(for: moment, fullTexts: texts, timestamp: stamp)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(md, forType: .string)
        showToast("Copied Markdown")
    }

    func copyItemID(_ item: MomentItem) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(item.id, forType: .string)
        showToast("Copied item ID")
    }

    func copyLink(for item: MomentItem) {
        let link = FatfishLink.forItem(item)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(link, forType: .string)
        showToast("Copied link")
    }

    func copyLink(for moment: Moment) {
        let link = FatfishLink.forMoment(moment)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(link, forType: .string)
        showToast("Copied link")
    }

    func copyLink(for moments: [Moment]) {
        guard !moments.isEmpty else { return }
        let link = FatfishLink.forMoments(moments)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(link, forType: .string)
        let suffix = moments.count == 1 ? "" : " (\(moments.count) moments)"
        showToast("Copied link\(suffix)")
    }

    func copyWalkthroughLink() {
        guard let draft = onboard.draft, !onboard.isBusy else { return }
        let generation = onboard.sessionGeneration
        Task {
            guard await onboard.flushAnswers(), onboard.isActive(generation),
                onboard.draft == draft, !onboard.isBusy else { return }
            onboard.ensurePollTask(generation: generation)
            if !isSynthetic {
                NSPasteboard.general.clearContents()
                guard NSPasteboard.general.setString(draft.string, forType: .string) else {
                    showToast("Couldn’t copy the link.")
                    return
                }
            }
            showToast(onboard.flow.capture == .stopped ? "Copied walkthrough link" : "Copied interview link")
        }
    }

    func copyCurrentLink() {
        if sheet == .savedTasks {
            if selectedSavedTask != nil { savedLinkRequests &+= 1 }
            return
        }
        if isShowingOnboard, onboard.isOpen { return copyWalkthroughLink() }
        if let item = lightboxItem {
            copyLink(for: item)
        } else if let item = inspected {
            copyLink(for: item)
        } else if hasMultiSelection {
            copyLink(for: selectedMoments)
        } else if let moment = selected {
            copyLink(for: moment)
        }
    }

    /// Resolves an incoming `fatfish://item/<id>` or `fatfish://items/<id1>,<id2>` URI by focusing
    /// the matching moment(s) and opening the targeted capture in the timeline.
    func openFatfishURL(_ url: URL) async {
        if let link = OnboardLink(url) {
            dismissMenu()
            sheet = nil
            if onboard.isOpen || isOpeningOnboard {
                isShowingOnboard = true
                if onboard.draft != link { showToast("Finish your open task before starting another.") }
                return
            }
            isOpeningOnboard = true
            defer { isOpeningOnboard = false }
            let client = onboard.client.bound(to: link)
            do throws(FatfishError) {
                let state = try await client.poll(slug: link.slug)
                guard !onboard.isOpen else { return }
                switch state.status {
                case "waiting_for_person":
                    let attached = try await client.attach()
                    guard !onboard.isOpen else { return }
                    onboard.open(recentWork: [], attached: attached, priorTurns: state.turns)
                    onboard.loadHistory(from: self.client)
                case "stopped", "ready_for_confirm":
                    let review = try await client.review()
                    guard !onboard.isOpen else { return }
                    onboard.openReview(review, for: link)
                case "committed":
                    openSavedTasks(link)
                    return
                case "active", "paused", "stopping":
                    showToast("Finish recording before opening this walkthrough.")
                    return
                default:
                    showToast("This walkthrough has ended.")
                    return
                }
                isShowingOnboard = true
            } catch .busy {
                showToast("The walkthrough is still being saved. Try again in a moment.")
            } catch {
                showToast("This walkthrough is unavailable or has expired.")
            }
            return
        }
        let targetIDs = FatfishLink.parseItemIDs(from: url)
        guard !targetIDs.isEmpty else { return }
        isShowingOnboard = false
        dismissMenu()
        sheet = nil
        if sections.isEmpty && !isSynthetic {
            await refreshTimeline()
        }
        let targetSet = Set(targetIDs)
        var allMoments = sections.flatMap(\.moments)
        var matchedMoments = allMoments.filter { moment in
            moment.items.contains { targetSet.contains($0.id) }
        }
        if matchedMoments.isEmpty && !isSynthetic {
            await refreshTimeline()
            allMoments = sections.flatMap(\.moments)
            matchedMoments = allMoments.filter { moment in
                moment.items.contains { targetSet.contains($0.id) }
            }
        }
        guard !matchedMoments.isEmpty else {
            showToast("Capture not in recent timeline · use fatfish show")
            return
        }
        // Clear active filters if they would hide the opened capture.
        let visibleIDs = Set(displayedSections.flatMap(\.moments).map(\.id))
        if matchedMoments.contains(where: { !visibleIDs.contains($0.id) }) {
            query = ""
            scope = .all
            selectedAppFilters.removeAll()
        }
        if matchedMoments.count > 1 {
            closeLightbox()
            inspect(nil)
            selectedMomentIDs = Set(matchedMoments.map(\.id))
            selection = matchedMoments.first?.id
            itemSelection = matchedMoments.first?.items.first(where: { targetSet.contains($0.id) })?.id
            return
        }
        let moment = matchedMoments[0]
        selectedMomentIDs.removeAll()
        selection = moment.id
        if targetIDs.count == 1,
            let targetItem = moment.items.first(where: { $0.id == targetIDs[0] })
        {
            itemSelection = targetItem.id
            if targetItem.hasImage && !media.missingPictures.contains(targetItem.id) {
                inspect(nil)
                openLightbox(for: targetItem)
            } else {
                closeLightbox()
                inspect(targetItem)
            }
        } else {
            closeLightbox()
            inspect(nil)
            itemSelection = moment.items.first(where: { targetSet.contains($0.id) })?.id
        }
    }

    func resolvableAppURL(for item: MomentItem) -> URL? {
        guard !isSynthetic else { return nil }
        var candidates: [String] = []
        if let bundleID = item.app.bundleID, !bundleID.isEmpty {
            candidates.append(bundleID)
        }
        candidates.append(contentsOf: SupportedApps.bundleIDs(forAppName: item.app.name))
        for bundleID in candidates {
            if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) {
                return url
            }
        }
        return nil
    }

    func openResolvedApp(at url: URL, name: String) {
        guard !isSynthetic else { return }
        let config = NSWorkspace.OpenConfiguration()
        config.activates = true
        NSWorkspace.shared.openApplication(at: url, configuration: config) { _, _ in }
        showToast("Opened \(name)")
    }

    private static func redactionSuffix(_ sanitized: SanitizedContext) -> String {
        guard sanitized.redactionCount > 0 else { return "" }
        return " (\(sanitized.redactionCount) redacted)"
    }

    func copyAgentPrompt(for moments: [Moment]) async {
        guard !moments.isEmpty else { return }
        let (texts, stamps) = await loadTextsAndTimestamps(for: moments)
        let brief = AgentHandoffFormatter.sanitizedPrompt(for: moments, fullTexts: texts, timestamps: stamps)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(brief.text, forType: .string)
        let countLabel = moments.count == 1 ? "" : " (\(moments.count) moments)"
        showToast("Copied context\(countLabel)\(Self.redactionSuffix(brief))")
    }

    func copyTaskBrief() {
        guard onboard.isOpen, !onboard.isBusy else { return }
        let generation = onboard.sessionGeneration
        Task {
            // Assemble the brief only after the recorder has accepted or rejected each edit.
            guard await onboard.flushAnswers(), onboard.isActive(generation), !onboard.isBusy else { return }
            let markdown = onboard.handoffMarkdown
            guard !markdown.isEmpty else { return }
            let title = onboard.proposal == nil ? onboard.brief.title : "Task brief"
            let sanitized = AgentHandoffFormatter.sanitizedPrompt(forBrief: title, markdown: markdown)
            if !isSynthetic {
                NSPasteboard.general.clearContents()
                guard NSPasteboard.general.setString(sanitized.text, forType: .string) else {
                    showToast("Couldn’t copy the brief.")
                    return
                }
            }
            showToast("Copied task brief\(Self.redactionSuffix(sanitized))")
        }
    }

    func copyCLIRecallCommand(for moments: [Moment]) {
        let cmd = AgentHandoffFormatter.cliRecallCommand(for: moments)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(cmd, forType: .string)
        showToast("Copied recall command")
    }

    private func loadTextsAndTimestamps(for moments: [Moment]) async -> ([MomentItem.ID: String], [Moment.ID: String]) {
        var texts: [MomentItem.ID: String] = [:]
        var stamps: [Moment.ID: String] = [:]
        for moment in moments {
            stamps[moment.id] = "\(clock.day(moment.startedAt)) · \(clock.time(moment.startedAt))"
            for item in moment.items {
                if texts[item.id] == nil, let loaded = try? await client.text(of: item.id) {
                    texts[item.id] = loaded
                }
            }
        }
        return (texts, stamps)
    }

    func copyAgentPrompt(for item: MomentItem) async {
        let fullText = (try? await client.text(of: item.id)) ?? item.body
        let stamp = "\(clock.day(item.capturedAt)) · \(clock.time(item.capturedAt))"
        let brief = AgentHandoffFormatter.sanitizedPrompt(for: item, fullText: fullText, timestamp: stamp)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(brief.text, forType: .string)
        showToast("Copied context\(Self.redactionSuffix(brief))")
    }

    func copyAgentPrompt(for moment: Moment) async {
        var texts: [MomentItem.ID: String] = [:]
        for item in moment.items {
            if let loaded = try? await client.text(of: item.id) {
                texts[item.id] = loaded
            }
        }
        let stamp = "\(clock.day(moment.startedAt)) · \(clock.time(moment.startedAt))"
        let brief = AgentHandoffFormatter.sanitizedPrompt(for: moment, fullTexts: texts, timestamp: stamp)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(brief.text, forType: .string)
        showToast("Copied context\(Self.redactionSuffix(brief))")
    }

    func copyCLIRecallCommand(for item: MomentItem) {
        let cmd = AgentHandoffFormatter.cliRecallCommand(for: item)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(cmd, forType: .string)
        showToast("Copied recall command")
    }

    func copyCLIRecallCommand(for moment: Moment) {
        let cmd = AgentHandoffFormatter.cliRecallCommand(for: moment)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(cmd, forType: .string)
        showToast("Copied recall command")
    }

    func explainMoment(_ moment: Moment) async {
        isShowingOnboard = true
        guard !onboard.isOpen, !isOpeningOnboard else { return }
        isOpeningOnboard = true
        defer { isOpeningOnboard = false }
        onboard.open(recentWork: [moment])
    }

    func requestForget(_ target: ForgetMenuTarget) {
        pendingForgetTarget = target
    }

    func executePendingForget() async {
        guard let target = pendingForgetTarget else { return }
        pendingForgetTarget = nil
        let ids: [String] = switch target {
        case .item(let item): [item.id]
        case .moment(let moment): moment.items.map(\.id)
        }
        if isSynthetic {
            let idSet = Set(ids)
            if let current = inspected, idSet.contains(current.id) { inspect(nil) }
            if let current = lightboxItem, idSet.contains(current.id) { closeLightbox() }
            let keptMoments = sections.flatMap(\.moments).compactMap { moment -> Moment? in
                let keptItems = moment.items.filter { !idSet.contains($0.id) }
                return Moment(id: moment.id, title: moment.title, items: keptItems, startedAt: moment.startedAt)
            }
            sections = MomentDaySection.sections(of: keptMoments, calendar: clock.calendar)
            if selected == nil { selection = displayedSections.first?.moments.first?.id }
            showToast("Forgotten")
            return
        }
        var deleted = 0
        for id in ids {
            if let count = try? await client.forget(.item(id)) {
                deleted += count
            }
        }
        let idSet = Set(ids)
        if let current = inspected, idSet.contains(current.id) { inspect(nil) }
        if let current = lightboxItem, idSet.contains(current.id) { closeLightbox() }
        await refresh()
        showToast(deleted > 0 ? "Forgotten" : "Could not forget item")
    }

    func ensurePicture(for item: MomentItem) async {
        guard !isSynthetic, item.hasImage, selection != nil else { return }
        await media.ensurePicture(for: item) { () async throws(FatfishError) in
            try await client.image(of: item.id)
        }
    }

    /// Opens one item large, with its whole text and on-demand high-res picture. Nil closes it.
    func inspect(_ item: MomentItem?) {
        inspectTask?.cancel()
        inspectTask = nil
        inspected = item
        inspectedText = nil
        inspectedError = nil
        inspectedPicture = nil
        guard let item else { return }
        let itemID = item.id
        let wantsImage = item.hasImage && !isSynthetic
        inspectTask = Task {
            do throws(FatfishError) {
                let text = try await client.text(of: itemID)
                guard !Task.isCancelled, inspected?.id == itemID else { return }
                inspectedText = text
            } catch {
                guard !Task.isCancelled, inspected?.id == itemID else { return }
                inspectedError = error.sentence
            }
            if wantsImage, !Task.isCancelled, let url = try? await client.image(of: itemID) {
                let full = await SecureImageLoader.loadAndUnlinkThumbnail(atPath: url.path, maxPixelSize: 2048)
                guard !Task.isCancelled, inspected?.id == itemID else { return }
                inspectedPicture = full
            }
        }
    }

    /// Space: the item the keyboard is on, else the moment's first picture, else its newest item.
    func toggleInspect() {
        guard inspected == nil, let items = selected?.items else { return inspect(nil) }
        inspect(items.first { $0.id == itemSelection } ?? items.first(where: \.hasImage) ?? items.first)
    }

    /// Opens the multimodal lightbox for `item`, loading full text, full-resolution picture,
    /// and visually similar items concurrently.
    func openLightbox(for item: MomentItem) {
        lightboxTask?.cancel()
        lightboxTask = nil
        lightboxGeneration += 1
        let generation = lightboxGeneration
        lightboxItem = item
        lightboxText = nil
        lightboxPicture = nil
        lightboxSimilar = []
        lightboxError = nil
        isLoadingLightbox = true

        let itemID = item.id
        let wantsImage = item.hasImage
        let synthetic = isSynthetic
        let client = self.client
        let media = self.media

        lightboxTask = Task { [weak self] in
            defer {
                if let self, !Task.isCancelled, self.lightboxGeneration == generation, self.lightboxItem?.id == itemID {
                    self.isLoadingLightbox = false
                }
            }

            async let textResult: Result<String, FatfishError> = {
                do throws(FatfishError) {
                    return .success(try await client.text(of: itemID))
                } catch {
                    return .failure(error)
                }
            }()

            async let similarResult: [SimilarHit] = {
                guard wantsImage else { return [] }
                return (try? await client.similar(to: itemID)) ?? []
            }()

            let picture: NSImage?
            if wantsImage {
                if synthetic {
                    picture = Self.renderSyntheticPicture(for: item)
                } else {
                    picture = await media.loadFullPicture(for: item) { () async throws(FatfishError) in
                        try await client.image(of: itemID)
                    }
                }
            } else {
                picture = nil
            }

            let (loadedText, loadedSimilar) = await (textResult, similarResult)
            guard let self, !Task.isCancelled, self.lightboxGeneration == generation, self.lightboxItem?.id == itemID else { return }

            switch loadedText {
            case .success(let text):
                self.lightboxText = text
                self.lightboxError = nil
            case .failure(let error):
                self.lightboxError = error.sentence
            }
            self.lightboxPicture = picture
            self.lightboxSimilar = loadedSimilar
        }
    }

    /// Closes the lightbox, cancels any in-flight loads, and clears held text, pixels, and neighbors.
    func closeLightbox() {
        lightboxTask?.cancel()
        lightboxTask = nil
        lightboxGeneration += 1
        lightboxItem = nil
        lightboxText = nil
        lightboxPicture = nil
        lightboxSimilar = []
        isLoadingLightbox = false
        lightboxError = nil
    }

    private static func renderSyntheticPicture(for item: MomentItem) -> NSImage? {
        guard let drawn = SyntheticFatfishData.pictures[item.id] else { return nil }
        let isDark = (NSApp?.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) ?? .darkAqua) == .darkAqua
        let renderer = ImageRenderer(
            content: MiniWindow(picture: drawn, title: item.title)
                .frame(width: 640, height: 400)
                .environment(\.colorScheme, isDark ? .dark : .light)
        )
        renderer.scale = 2
        guard let cgImage = renderer.cgImage else { return nil }
        return NSImage(cgImage: cgImage, size: NSSize(width: 640, height: 400))
    }

    func ensureIcon(for app: String) async {
        guard !isSynthetic else { return }
        await media.ensureIcon(for: app)
    }

    // MARK: Explain a task

    func openSavedTasks(_ link: OnboardLink? = nil) {
        dismissMenu()
        selectedSavedTask = link
        sheet = .savedTasks
    }

    enum SavedCopy: Equatable {
        case copied(String), unavailable, clipboardError, cancelled
    }

    /// Resolve again before copying so a forgotten or expired brief cannot
    /// escape via a stale sheet. A link remains local to this Mac.
    func copySavedTask(_ link: OnboardLink, brief: Bool) async -> SavedCopy {
        let task = try? await onboard.client.bound(to: link).savedTask()
        guard !Task.isCancelled, sheet == .savedTasks, selectedSavedTask == link else { return .cancelled }
        guard let task else { return .unavailable }
        let prompt = brief ? AgentHandoffFormatter.sanitizedPrompt(forBrief: "", markdown: task.brief) : nil
        if !isSynthetic {
            NSPasteboard.general.clearContents()
            guard NSPasteboard.general.setString(prompt?.text ?? link.string, forType: .string) else { return .clipboardError }
        }
        guard let prompt else { return .copied("Copied link") }
        return .copied("Copied brief for an agent\(Self.redactionSuffix(prompt))")
    }

    /// ⌃⌥⌘O: opens `/onboard` on what the person was just doing, or shows the one already open.
    func explainTask() async {
        isShowingOnboard = true
        guard !onboard.isOpen, !isOpeningOnboard else { return }
        isOpeningOnboard = true
        defer { isOpeningOnboard = false }
        // The user can type or choose a window right away. A timeline filter
        // must never narrow the evidence considered for the next task.
        onboard.open(recentWork: isSynthetic ? Array(moments.prefix(12)) : [])
        if !isSynthetic { onboard.loadHistory(from: client) }
    }

    /// ⌘↩: commits the brief, and goes back to the timeline with it in the journal.
    func commitOnboard() async {
        let link = onboard.draft
        guard await onboard.commit() else { return }
        isShowingOnboard = false
        if !isSynthetic, let link { openSavedTasks(link) }
        await refresh()
    }

    /// Closes `/onboard` and resets the window back to the timeline cleanly.
    func closeOnboard() {
        isShowingOnboard = false
        onboard.close()
    }

    /// Discards the `/onboard` draft and returns to the timeline if the session closed cleanly.
    func discardOnboard() async {
        await onboard.discard()
        if !onboard.isOpen {
            isShowingOnboard = false
        }
    }

    // MARK: Capture

    /// Captures the front window and shows what became of it. Coalesces concurrent presses.
    /// When `silent` is true (opt-in auto-capture), never shows the HUD capsule and refreshes quietly.
    @discardableResult
    func capture(silent: Bool = false) async -> CaptureOutcome? {
        // The foreground window may have changed during the monitor's AX
        // preflight. Recheck before capturing a browser sign-in.
        guard !isCapturing, !silent || !onboard.suppressesAutomaticCapture else { return nil }
        isCapturing = true
        defer { isCapturing = false }

        let preview: AppshotPreview
        if isSynthetic {
            guard !silent else { return nil }
            // Nothing real is read in synthetic mode: each press shows the next made-up outcome.
            preview = SyntheticFatfishData.hud[syntheticCaptures % SyntheticFatfishData.hud.count]
            syntheticCaptures += 1
        } else {
            preview = await WindowCaptureBridge.captureFrontWindow(into: client)
            refreshPermissionsOnly()
        }
        if !silent {
            show(preview)
            if preview.outcome.isStored {
                autoCaptureMonitor?.noteManualCapture(
                    bundleID: preview.app.bundleID,
                    appName: preview.app.name,
                    windowTitle: preview.windowTitle
                )
            }
        }
        if preview.outcome.isStored {
            if !silent || isWindowOpen {
                await refresh()
            } else {
                await refreshStatus()
            }
        }
        return preview.outcome
    }

    func perform(_ action: AppshotAction) async {
        guard let preview = hud else { return }
        switch action {
        case .undo:
            guard case .saved(let id?, _, _, _, _) = preview.outcome else { return }
            do {
                try await client.forget(.item(id))
                show(nil)
            } catch {
                show(AppshotPreview(
                    id: preview.id, app: preview.app, windowTitle: preview.windowTitle, capturedAt: preview.capturedAt,
                    outcome: .failed(error.sentence)))
            }
            await refresh()
        case .openSettings:
            show(nil)
            openSettings(for: .accessibility)
        }
    }

    func dismissHUD(id: String? = nil) {
        if let id, hud?.id != id { return }
        show(nil)
    }

    private func show(_ preview: AppshotPreview?) {
        hud = preview
        hudTimer?.cancel()
        toastTimer?.cancel()
        toastTimer = nil
        guard let preview else { return }
        let previewID = preview.id
        hudTimer = Task {
            try? await Task.sleep(for: Motion.hudLinger)
            if !Task.isCancelled, hud?.id == previewID { hud = nil }
        }
    }

    func saveNote(_ text: String) async -> CaptureOutcome {
        let outcome = await client.note(text)
        if outcome.isStored {
            sheet = nil
            await refresh()
        }
        return outcome
    }

    func saveImageNote(payload: Data) async -> CaptureOutcome {
        let outcome = await client.ingestImageNote(payload: payload)
        if outcome.isStored {
            sheet = nil
            await refresh()
        }
        return outcome
    }

    // MARK: Settings

    var captureOn: Bool {
        (try? status?.get())?.sources.contains(where: \.isOn) == true
    }

    var hasPartialCapture: Bool {
        guard captureOn else { return false }
        return !autoCaptureEnabled || !autoCaptureExcludedApps.isEmpty || !source(.window).imagesEnabled
            || Feeder.allCases.contains { !source($0).isOn }
            || (enabledAdapters.map { $0.count != ExtraAgentAdapter.allCases.count } ?? false)
    }

    var captureMenuState: CaptureMenuState {
        CaptureMenuState(
            isOn: captureOn,
            canChange: !showsFirstRunSetup && !isUpdatingCollectionConfig && (try? status?.get()) != nil,
            canPause: source(.window).isOn && autoCaptureEnabled,
            pausedUntil: autoCapturePausedUntil,
            isPartial: hasPartialCapture,
            hasExclusions: !autoCaptureExcludedApps.isEmpty
        )
    }

    func setWindowsPaused(_ paused: Bool) {
        guard captureMenuState.canPause, paused != isAutoCapturePaused else { return }
        if paused { pauseAutoCapture(minutes: 30) } else { resumeAutoCapture() }
    }

    /// The CLI commits all sources and adapters before this process can start monitoring.
    @discardableResult
    func setAllCapture(_ on: Bool) async -> Bool {
        guard !isUpdatingCollectionConfig else { return false }
        isUpdatingCollectionConfig = true
        defer { isUpdatingCollectionConfig = false }
        do {
            try await client.setAllCapture(on)
        } catch {
            if activeMenu != nil {
                dismissMenu()
                showToast(error.sentence)
            } else {
                notice = error.sentence
            }
            await refreshStatus()
            return false
        }
        notice = nil
        enabledAdapters = on ? Set(ExtraAgentAdapter.allCases) : []
        if on && !autoCaptureExcludedApps.isEmpty {
            autoCaptureExcludedApps = []
            if !isSynthetic { UserDefaults.standard.removeObject(forKey: Self.autoCaptureExcludedAppsKey) }
        }
        autoCaptureEnabled = on
        await refreshStatus()
        if on && !isSynthetic {
            Task { await syncEnabledFeeders(force: true) }
        }
        return true
    }

    /// Opt-in global git post-commit hook installation, invoked ONLY on explicit user click.
    func installGitGlobalHook() async {
        guard !isSynthetic, !isInstallingGitHook else { return }
        isInstallingGitHook = true
        defer { isInstallingGitHook = false }
        do {
            let state = try await client.installGitGlobalHook()
            if state == .foreign {
                notice = "Git's global core.hooksPath is already set elsewhere. Left it in place."
            } else {
                notice = nil
            }
        } catch {
            notice = error.sentence
        }
        await refresh()
    }

    /// Scans a chosen local folder for git repositories and backfills their last 30 days of commits.
    func pickAndScanGitFolder() async {
        guard !isSynthetic, !isScanningGitRepos else { return }
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = false
        panel.prompt = "Scan folder"
        panel.message = "Choose a repo or code folder to import the last 30 days of git commits."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        await scanGitRepos(in: url.path)
    }

    func scanGitRepos(in path: String) async {
        guard !isScanningGitRepos else { return }
        isScanningGitRepos = true
        defer { isScanningGitRepos = false }
        do {
            let result = try await client.scanGitRepos(in: path)
            let folderName = URL(fileURLWithPath: path).lastPathComponent
            if result.repos == 0 {
                notice = "No git repos found in \(folderName)."
            } else if result.stored > 0 {
                let commitWord = result.stored == 1 ? "commit" : "commits"
                let repoWord = result.repos == 1 ? "repo" : "repos"
                notice = "Imported \(result.stored) \(commitWord) from \(result.repos) \(repoWord)."
                await refresh()
            } else {
                let repoWord = result.repos == 1 ? "repo" : "repos"
                notice = "Scanned \(result.repos) \(repoWord) · already up to date."
            }
        } catch {
            notice = error.sentence
        }
    }

    func copyMCPConfigJSON() {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(MCPSetupSnippet.configJSON, forType: .string)
        notice = "Copied MCP JSON config for Cursor, Codex, Zed, or Claude Desktop."
    }

    func copyMCPClaudeCommand() {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(MCPSetupSnippet.claudeCodeCommand, forType: .string)
        notice = "Copied Claude Code MCP command: \(MCPSetupSnippet.claudeCodeCommand)"
    }

    var isAutoCapturePaused: Bool {
        guard let until = autoCapturePausedUntil else { return false }
        return until > Date()
    }

    private func pauseAutoCapture(minutes: Int = 30) {
        let clamped = max(1, minutes)
        let deadline = Date().addingTimeInterval(TimeInterval(clamped * 60))
        autoCapturePausedUntil = deadline
        autoCaptureResumeTask?.cancel()
        autoCaptureResumeTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(clamped * 60))
            guard let self, !Task.isCancelled else { return }
            if let current = self.autoCapturePausedUntil, current <= Date().addingTimeInterval(1) {
                self.autoCapturePausedUntil = nil
            }
        }
        showToast("Auto-capture paused for \(clamped)m")
    }

    private func resumeAutoCapture(silent: Bool = false) {
        let wasPaused = isAutoCapturePaused
        autoCapturePausedUntil = nil
        autoCaptureResumeTask?.cancel()
        autoCaptureResumeTask = nil
        if wasPaused && !silent {
            showToast("Auto-capture resumed")
        }
    }

    private static func normalizedExcludedApps(_ raw: [String]) -> [String] {
        var seen: Set<String> = []
        var cleaned: [String] = []
        for entry in raw {
            let trimmed = entry.trimmingCharacters(in: .whitespacesAndNewlines)
            let key = trimmed.lowercased()
            guard !key.isEmpty, seen.insert(key).inserted else { continue }
            cleaned.append(trimmed)
        }
        return cleaned.sorted { $0.localizedCaseInsensitiveCompare($1) == .orderedAscending }
    }

    func refreshCollectionConfig() async {
        guard !isNotInitialized else { return }
        let folders = (try? await client.watchedMarkdownFolders()) ?? watchedFolders
        let adapters = (try? await client.enabledAgentAdapters()) ?? enabledAdapters
        if watchedFolders != folders { watchedFolders = folders }
        if enabledAdapters != adapters { enabledAdapters = adapters }
        if !isSynthetic {
            let discovered = ObsidianVaultDiscovery.discoverLocalVaults()
            let suggestions = ObsidianVaultDiscovery.unwatchedSuggestions(from: discovered, watchedFolders: folders)
            if suggestedObsidianVaults != suggestions {
                suggestedObsidianVaults = suggestions
            }
        }
    }

    func pickAndWatchMarkdownFolder() async {
        guard !isSynthetic, !isUpdatingCollectionConfig else { return }
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = false
        panel.prompt = "Watch folder"
        panel.message = "Choose a local Markdown or Obsidian folder to sync as notes."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        await watchMarkdownFolder(url.path)
    }

    func watchMarkdownFolder(_ path: String) async {
        guard !isUpdatingCollectionConfig else { return }
        isUpdatingCollectionConfig = true
        defer { isUpdatingCollectionConfig = false }
        do {
            guard source(.note).isOn else { return }
            try await client.watchMarkdownFolder(path)
            notice = nil
            await refreshCollectionConfig()
            await refresh()
        } catch {
            notice = error.sentence
        }
    }

    func unwatchMarkdownFolder(_ path: String) async {
        guard !isUpdatingCollectionConfig else { return }
        isUpdatingCollectionConfig = true
        defer { isUpdatingCollectionConfig = false }
        do {
            try await client.unwatchMarkdownFolder(path)
            notice = nil
            await refreshCollectionConfig()
        } catch {
            notice = error.sentence
        }
    }

    func openSettings(for permission: PermissionProbe.Permission) {
        if !isSynthetic { PermissionProbe.openSettings(for: permission) }
    }

    func requestAccessibilityAccess() {
        guard !isSynthetic else { return }
        _ = PermissionProbe.requestAccessibilityAccess()
        schedulePermissionRefresh()
    }

    func requestMicrophoneAccess() async {
        guard !isSynthetic else { return }
        _ = await PermissionProbe.requestMicrophoneAccess()
        schedulePermissionRefresh()
    }

    func resetAccessibilityPermission() async {
        guard !isSynthetic else { return }
        let outcome = await PermissionProbe.resetAccessibilityEntry()
        schedulePermissionRefresh()
        switch outcome {
        case .resetAndPrompted:
            notice = "Cleared the old Accessibility entry. Turn on fatfish in System Settings."
        case .requiresManualRemoval:
            notice = "Select fatfish in System Settings, click − to remove the old entry, then drag fatfish back in."
        }
    }

    func resetScreenRecordingPermission() async {
        guard !isSynthetic else { return }
        let outcome = await PermissionProbe.resetScreenRecordingEntry()
        schedulePermissionRefresh()
        switch outcome {
        case .resetAndPrompted:
            notice = "Cleared the old Screen Recording entry. Turn on fatfish in System Settings, then Quit & Reopen."
        case .requiresManualRemoval:
            notice = "Select fatfish in System Settings, click − to remove the old entry, then drag fatfish back in."
        }
    }

    func resetMissingCapturePermissions() async {
        guard !isSynthetic else { return }
        let outcome = await PermissionProbe.resetMissingCaptureEntries(
            accessibilityGranted: permissions.accessibility,
            screenRecordingGranted: permissions.screenRecording
        )
        schedulePermissionRefresh()
        switch outcome {
        case .resetAndPrompted:
            notice = "Cleared old macOS permission entries. Turn on fatfish in System Settings, then Quit & Reopen."
        case .requiresManualRemoval:
            notice = "Select fatfish in System Settings, click − to remove the old entry, drag fatfish back in, then Quit & Reopen."
        }
    }

    /// Cleanly quits and reopens `fatfish.app` so macOS applies newly granted Screen Recording TCC
    /// permission without playing an error beep on an open Settings sheet.
    func relaunchApp() {
        guard !isSynthetic else { return }
        guard onboard.mayQuit() else {
            notice = "Finish or cancel your /onboard draft before relaunching."
            return
        }
        guard let appURL = PermissionProbe.appBundleURL() else {
            notice = "Could not locate fatfish.app to relaunch."
            return
        }
        do {
            try RelaunchHelper.spawnRelaunchAfterExit(appURL: appURL)
            sheet = nil
            RelaunchHelper.dismissModalSheets(in: NSApp.windows)
            NSApp.terminate(nil)
        } catch {
            notice = "Could not relaunch fatfish. Quit and open it again."
        }
    }

    // MARK: Updates

    /// Starts the opt-in startup + daily poll loop. Never runs unless opted in and non-synthetic.
    private func startAutomaticUpdateLoop(immediate: Bool) {
        updatePollTask?.cancel()
        guard !isSynthetic && automaticUpdateChecksEnabled else { return }
        updatePollTask = Task { [weak self] in
            if !immediate {
                try? await Task.sleep(for: .seconds(5))
            }
            guard let self, !Task.isCancelled, self.automaticUpdateChecksEnabled else { return }
            let now = self.clock.now()
            let last = UpdatePreferencesStore.lastCheckedAt()
            if immediate || UpdatePreferencesStore.shouldRunAutomaticCheck(
                automaticEnabled: true,
                lastCheckedAt: last,
                now: now,
                interval: UpdatePreferencesStore.startupCooldown
            ) {
                await self.checkForUpdates(manual: false)
            }
            while !Task.isCancelled && self.automaticUpdateChecksEnabled {
                let remaining = UpdatePreferencesStore.secondsUntilNextPoll(
                    lastCheckedAt: UpdatePreferencesStore.lastCheckedAt(),
                    now: self.clock.now())
                let waitSeconds = max(60, remaining)
                try? await Task.sleep(for: .seconds(waitSeconds))
                guard !Task.isCancelled && self.automaticUpdateChecksEnabled else { break }
                await self.checkForUpdates(manual: false)
            }
        }
    }

    /// Called on system wake so a Mac sleeping past 24 h refreshes promptly once opted in.
    func checkForUpdatesIfStale() async {
        guard !isSynthetic, automaticUpdateChecksEnabled else { return }
        guard UpdatePreferencesStore.shouldRunAutomaticCheck(
            automaticEnabled: true,
            lastCheckedAt: UpdatePreferencesStore.lastCheckedAt(),
            now: clock.now())
        else { return }
        await checkForUpdates(manual: false)
    }

    /// Checks GitHub Releases (`HEAD .../releases/latest`) for a newer stable tag.
    /// Serializes overlapping manual and automatic checks and retains any known `ReleaseUpdate` on failure.
    func checkForUpdates(manual: Bool = true) async {
        guard !isCheckingForUpdates, !updateState.isBusy else { return }
        if isSynthetic {
            updateState = .upToDate(checkedAt: clock.now())
            return
        }
        isCheckingForUpdates = true
        defer { isCheckingForUpdates = false }
        let previous = updateState
        if manual {
            updateState = .checking
        }
        do {
            let update = try await updater.checkForUpdate(currentVersion: currentAppVersion)
            let checkedAt = clock.now()
            UpdatePreferencesStore.setLastCheckedAt(checkedAt)
            if let update {
                updateState = .available(update)
            } else {
                updateState = .upToDate(checkedAt: checkedAt)
            }
        } catch {
            if manual {
                updateState = .failed(error.sentence, available: previous.availableUpdate)
            } else {
                updateState = previous
            }
        }
    }

    /// Downloads the verified release tarball, checks SHA-256, runs `install.sh` atomically, and relaunches.
    func installAvailableUpdate() {
        guard !isSynthetic, !updateState.isBusy, let update = updateState.availableUpdate else { return }
        guard onboard.mayQuit() else {
            updateState = .failed("Finish or cancel your /onboard draft before updating.", available: update)
            return
        }
        updateActionTask?.cancel()
        updateActionTask = Task { [weak self] in
            guard let self else { return }
            let targets = ReleaseUpdater.defaultInstallDirectories()
            do {
                let installedApp = try await self.updater.applyUpdate(
                    update,
                    appDirectory: targets.appDirectory,
                    binDirectory: targets.binDirectory
                ) { stage in
                    await MainActor.run {
                        self.updateState = .installing(update, stage: stage)
                    }
                }
                self.updateState = .installing(update, stage: .relaunching)
                try RelaunchHelper.spawnRelaunchAfterExit(appURL: installedApp)
                self.sheet = nil
                RelaunchHelper.dismissModalSheets(in: NSApp.windows)
                NSApp.terminate(nil)
            } catch let error as ReleaseUpdateError {
                self.updateState = .failed(error.sentence, available: update)
            } catch {
                self.updateState = .failed(
                    "Update installed, but automatic relaunch failed. Reopen fatfish manually.",
                    available: update)
            }
        }
    }

    func openReleaseNotes(for update: ReleaseUpdate) {
        if !isSynthetic {
            NSWorkspace.shared.open(update.releaseURL)
        }
    }

    /// Cheap read-only permission poll used while the Settings sheet or attention banner stays open
    /// beside System Settings, so granting permission flips the UI to Allowed in real time.
    func refreshPermissionsOnly() {
        let nextPermissions = isSynthetic ? SyntheticFatfishData.permissions : PermissionProbe.read()
        if permissions != nextPermissions {
            permissions = nextPermissions
            reconcileAutoCaptureMonitor()
        }
        if !isSynthetic {
            let nextDuplicates = PermissionProbe.duplicateAppBundleURLs()
            if duplicateAppBundles != nextDuplicates { duplicateAppBundles = nextDuplicates }
        }
    }

    /// Reads permissions immediately and re-checks briefly afterward so macOS TCC writes (which
    /// can lag activation or `com.apple.accessibility.api` by ~150-300 ms) flip UI state cleanly
    /// without steady-state polling.
    func schedulePermissionRefresh() {
        refreshPermissionsOnly()
        guard !isSynthetic else { return }
        permissionRefreshTask?.cancel()
        permissionRefreshTask = Task { [weak self] in
            for delay in [Duration.milliseconds(250), Duration.milliseconds(750)] {
                try? await Task.sleep(for: delay)
                guard let self, !Task.isCancelled else { return }
                self.refreshPermissionsOnly()
            }
        }
    }

    func revealBundleInFinder(_ url: URL) {
        if !isSynthetic { PermissionProbe.revealAppInFinder(appURL: url) }
    }

    var draggableAppURL: URL? {
        isSynthetic ? nil : PermissionProbe.appBundleURL()
    }

    func revealAppInFinder() {
        if !isSynthetic { PermissionProbe.revealAppInFinder(appURL: draggableAppURL) }
    }

    /// Runs `fatfish init --json` ONLY when the person clicks "Set up fatfish" in first-run setup.
    /// Never called automatically at launch; capture remains off until the person enables a source.
    func initializeJournal() async {
        guard !isInitializing else { return }
        isInitializing = true
        setupError = nil
        defer { isInitializing = false }
        do {
            _ = try await client.initialize()
            await refresh()
            setupStep = .permissions
        } catch {
            setupError = error.sentence
        }
    }

    func finishSetup(capture: Bool) async {
        guard await setAllCapture(capture) else { return }
        setupStep = nil
        setupError = nil
        notice = nil
        Task { await refresh() }
    }

    func previewForget() async {
        await change { forget = .previewed(try await client.forgetPreview(.everything)) }
    }

    func confirmForget(immediate: Bool = false) {
        guard case .previewed(let preview) = forget else { return }
        forgetArmTask?.cancel()
        forget = .confirming(preview)
        if immediate {
            forgetConfirmArmed = true
        } else {
            forgetConfirmArmed = false
            forgetArmTask = Task {
                try? await Task.sleep(for: .milliseconds(450))
                if !Task.isCancelled, case .confirming = forget {
                    forgetConfirmArmed = true
                }
            }
        }
    }

    func cancelForget() {
        forgetArmTask?.cancel()
        forgetArmTask = nil
        forgetConfirmArmed = false
        forget = .idle
    }

    func forgetEverything() async {
        guard case .confirming = forget, forgetConfirmArmed else { return }
        forgetArmTask?.cancel()
        forgetArmTask = nil
        forgetConfirmArmed = false
        await change {
            let result = try await client.forgetDetailed(.everything)
            forget = .done(result)
        }
        if case .confirming = forget {
            forgetConfirmArmed = true
        }
    }

    /// Runs one change to fatfish's settings, keeps what it said when it refused, and reads status again.
    private func change(_ work: () async throws -> Void) async {
        do {
            try await work()
            notice = nil
        } catch {
            notice = ((error as? FatfishError) ?? .unreadable).sentence
        }
        await refresh()
    }
}
