import AppKit
import FatfishAppKit
import FatfishCore
import FatfishOnboard
import SwiftUI

/// How the app was started.
struct LaunchOptions {
    /// `--synthetic` or FATFISH_SYNTHETIC=1: made-up data. No fatfish is run, and no journal, key
    /// or window is read.
    let synthetic: Bool
    /// `--snapshot-dir <dir>`: write the plates there and quit. A plate is always synthetic.
    let snapshotDirectory: URL?
    /// `--background`: launch in the menu bar without presenting the timeline window immediately.
    let background: Bool

    static let current = LaunchOptions(arguments: CommandLine.arguments, environment: ProcessInfo.processInfo.environment)

    init(arguments: [String], environment: [String: String]) {
        let flag = arguments.firstIndex(of: "--snapshot-dir")
        snapshotDirectory = flag.flatMap { $0 + 1 < arguments.count ? URL(fileURLWithPath: arguments[$0 + 1]) : nil }
        synthetic = snapshotDirectory != nil || arguments.contains("--synthetic") || environment["FATFISH_SYNTHETIC"] == "1"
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
        case settings, note

        var id: Self { self }
    }

    /// Forgetting takes two yeses after the preview.
    enum Forget: Equatable {
        case idle
        case previewed(ForgetPreview)
        case confirming(ForgetPreview)
        case done(Int)
    }

    private static let maxCachedPictures = 8
    private static let maxCachedIcons = 64

    let clock: AppClock
    let isSynthetic: Bool
    /// `/onboard`: the task being explained, if one is.
    let onboard: OnboardModel
    /// The window shows `/onboard` where the timeline was. Capture carries on either way.
    var isShowingOnboard = false
    @ObservationIgnored private let client: FatfishClient
    @ObservationIgnored private let transport: FatfishTransport?

    private(set) var sections: [MomentDaySection] = []
    var selection: Moment.ID? {
        didSet {
            if selection != oldValue {
                clearPictures()
            }
        }
    }
    /// The item the reading column has the keyboard on.
    var itemSelection: MomentItem.ID?
    var query = ""
    var scope = SearchScope.all
    var sheet: Sheet?
    private(set) var status: Result<JournalStatus, FatfishError>?
    private(set) var permissions = PermissionStatus(accessibility: false, screenRecording: false)
    /// Downsampled thumbnails of the selected moment's windows (bounded LRU).
    private(set) var pictures: [MomentItem.ID: NSImage] = [:]
    /// Rasterized 36x36 app icons loaded asynchronously off MainActor (bounded cache).
    private(set) var icons: [String: NSImage] = [:]
    private(set) var inspected: MomentItem?
    private(set) var inspectedText: String?
    private(set) var inspectedPicture: NSImage?
    private(set) var hud: AppshotPreview?
    private(set) var forget = Forget.idle
    /// Brief guard on entering `.confirming` so a double-click on "Forget…" cannot immediately hit "Forget for good".
    private(set) var forgetConfirmArmed = false
    /// What fatfish said when a setting could not be changed.
    private(set) var notice: String?
    /// Non-nil while stepping through first-time setup inside the window. Persisted across macOS's
    /// Quit & Reopen when granting Screen Recording so onboarding resumes right where it left off.
    var setupStep: SetupStep? {
        didSet {
            guard !isSynthetic, setupStep != oldValue else { return }
            SetupProgressStore.save(setupStep)
        }
    }
    private(set) var isInitializing = false
    private(set) var setupError: String?
    /// Bumped to ask the window to put the cursor in its search field.
    private(set) var searchRequests = 0

    @ObservationIgnored private var statusTask: Task<Void, Never>?
    @ObservationIgnored private var inspectTask: Task<Void, Never>?
    @ObservationIgnored private var hudTimer: Task<Void, Never>?
    @ObservationIgnored private var forgetArmTask: Task<Void, Never>?
    @ObservationIgnored private var syntheticCaptures = 0
    @ObservationIgnored private var refreshGeneration = 0
    @ObservationIgnored private var windowGeneration = 0
    @ObservationIgnored private var pictureGeneration = 0
    @ObservationIgnored private var isWindowOpen = false
    @ObservationIgnored private var isCapturing = false
    @ObservationIgnored private var isOpeningOnboard = false
    @ObservationIgnored private var pictureOrder: [MomentItem.ID] = []
    @ObservationIgnored private var pictureLoading: Set<MomentItem.ID> = []
    @ObservationIgnored private var mountedPictures: Set<MomentItem.ID> = []
    @ObservationIgnored private var iconAttempted: Set<String> = []
    @ObservationIgnored private var iconOrder: [String] = []

    init(options: LaunchOptions) {
        isSynthetic = options.synthetic
        clock = options.synthetic ? .synthetic : .system
        if options.synthetic {
            let synthetic = SyntheticOnboardBackend()
            transport = nil
            client = FatfishClient(backend: synthetic)
            onboard = OnboardModel(synthetic: synthetic)
        } else {
            let live = FatfishTransport()
            transport = live
            client = FatfishClient(backend: live)
            onboard = OnboardModel(transport: live)
            setupStep = SetupProgressStore.load()
        }
    }

    var fishState: FishState { FishState(status: status, permissions: permissions) }
    var moments: [Moment] { sections.flatMap(\.moments) }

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
        for section in sections {
            if let found = section.moments.first(where: { $0.id == selection }) {
                return found
            }
        }
        return nil
    }

    var isFiltered: Bool { !RPCRequest.words(query).isEmpty || scope != .all }

    /// Off for a source the person never configured, and while status is unknown.
    func source(_ feeder: Feeder) -> SourceStatus {
        (try? status?.get())?.source(feeder) ?? SourceStatus(feeder: feeder, state: .off)
    }

    /// Bounded synchronous cleanup on app exit.
    func shutdown() {
        statusTask?.cancel()
        inspectTask?.cancel()
        hudTimer?.cancel()
        forgetArmTask?.cancel()
        onboard.shutdown()
        transport?.shutdown()
    }

    // MARK: Timeline

    /// Reads permissions and status again: all the fish in the menu bar needs.
    /// Guards assignments so unchanged 60s polls cause zero `@Observable` or status-bar churn.
    func refreshStatus() async {
        let nextPermissions = isSynthetic ? SyntheticFatfishData.permissions : PermissionProbe.read()
        if permissions != nextPermissions { permissions = nextPermissions }
        let nextStatus: Result<JournalStatus, FatfishError>
        do {
            nextStatus = .success(try await client.status())
        } catch {
            guard !Task.isCancelled else { return }
            nextStatus = .failure(error)
        }
        guard !Task.isCancelled else { return }
        if status != nextStatus { status = nextStatus }
    }

    /// Reads the timeline matching the current `(query, scope)` with a monotonic generation guard
    /// so stale completions or cancelled tasks never overwrite newer results.
    func refreshTimeline() async {
        refreshGeneration += 1
        let generation = refreshGeneration
        let activeQuery = query
        let activeScope = scope
        let words = RPCRequest.words(activeQuery)
        do {
            let fetched = try await (words.isEmpty ? client.moments(in: activeScope) : client.search(activeQuery, in: activeScope))
            guard !Task.isCancelled, generation == refreshGeneration, query == activeQuery, scope == activeScope else { return }
            sections = MomentDaySection.sections(of: fetched, calendar: clock.calendar)
        } catch .busy {
            // Another fatfish is writing: keep the current timeline until the next refresh.
            return
        } catch {
            guard !Task.isCancelled, generation == refreshGeneration, query == activeQuery, scope == activeScope else { return }
            sections = []
        }
        if selected == nil { selection = sections.first?.moments.first?.id }
    }

    /// Reads status and (when the timeline window is open or in synthetic mode) the timeline.
    func refresh() async {
        await refreshStatus()
        guard !Task.isCancelled else { return }
        if isWindowOpen || isSynthetic {
            await refreshTimeline()
        }
    }

    func windowOpened() {
        isWindowOpen = true
    }

    /// Keeps status fresh for the fish while the app runs, window or no window. The timeline is
    /// read only while the window shows it.
    func start() {
        statusTask?.cancel()
        statusTask = Task {
            while !Task.isCancelled {
                await refreshStatus()
                try? await Task.sleep(for: .seconds(60))
            }
        }
    }

    /// The window closed: release everything read from the journal and cached bitmaps.
    func windowClosed() {
        isWindowOpen = false
        windowGeneration += 1
        refreshGeneration += 1
        selection = nil
        itemSelection = nil
        sections = []
        pictures = [:]
        pictureOrder = []
        pictureLoading = []
        mountedPictures = []
        pictureGeneration += 1
        icons = [:]
        iconAttempted = []
        iconOrder = []
        sheet = nil
        notice = nil
        cancelForget()
        inspect(nil)
    }

    func clearPictures() {
        pictureGeneration += 1
        pictures = [:]
        pictureOrder = []
        pictureLoading = []
        mountedPictures = []
    }

    func pictureAppeared(_ id: MomentItem.ID) {
        mountedPictures.insert(id)
    }

    func pictureDisappeared(_ id: MomentItem.ID) {
        mountedPictures.remove(id)
    }

    func move(_ delta: Int) {
        let moments = moments
        guard let index = moments.firstIndex(where: { $0.id == selection }) else {
            selection = moments.first?.id
            return
        }
        selection = moments[min(max(index + delta, 0), moments.count - 1)].id
        itemSelection = nil
    }

    /// Steps through the selected moment's items, for the reading column.
    func moveItem(_ delta: Int) {
        guard let items = selected?.items, !items.isEmpty else { return }
        let index = items.firstIndex { $0.id == itemSelection }.map { $0 + delta } ?? 0
        itemSelection = items[min(max(index, 0), items.count - 1)].id
    }

    func focusSearch() { searchRequests += 1 }

    func clearSearch() {
        query = ""
        scope = .all
    }

    /// Lazily loads a single visible card's downsampled thumbnail off MainActor, unlinking the
    /// materialized view file immediately after `fstat` and maintaining a bounded LRU cache.
    func ensurePicture(for item: MomentItem) async {
        guard !isSynthetic, item.hasImage else { return }
        if pictures[item.id] != nil {
            touchPictureLRU(item.id)
            return
        }
        guard !pictureLoading.contains(item.id), selection != nil else { return }
        let generation = windowGeneration
        let picGen = pictureGeneration
        pictureLoading.insert(item.id)
        defer {
            if picGen == pictureGeneration {
                pictureLoading.remove(item.id)
            }
        }

        guard let url = await client.image(of: item.id) else { return }
        // Always unlink & decode off MainActor so no materialized view file is left behind.
        let decoded = await SecureImageLoader.loadAndUnlinkThumbnail(atPath: url.path, maxPixelSize: 960)
        guard generation == windowGeneration, picGen == pictureGeneration else { return }
        if let decoded {
            storePicture(decoded, for: item.id)
        }
    }

    private func touchPictureLRU(_ id: MomentItem.ID) {
        pictureOrder.removeAll { $0 == id }
        pictureOrder.append(id)
    }

    private func storePicture(_ image: NSImage, for id: MomentItem.ID) {
        pictures[id] = image
        touchPictureLRU(id)
        // Prefer evicting unmounted off-screen thumbnails first so still-mounted cards never blank.
        while pictureOrder.count > Self.maxCachedPictures {
            if let unmountedIdx = pictureOrder.firstIndex(where: { !mountedPictures.contains($0) && $0 != id }) {
                let evicted = pictureOrder.remove(at: unmountedIdx)
                pictures.removeValue(forKey: evicted)
            } else if pictureOrder.count > Self.maxCachedPictures * 2 {
                let evicted = pictureOrder.removeFirst()
                pictures.removeValue(forKey: evicted)
            } else {
                break
            }
        }
    }

    /// Opens one item large, with its whole text and on-demand high-res picture. Nil closes it.
    func inspect(_ item: MomentItem?) {
        inspectTask?.cancel()
        inspectTask = nil
        inspected = item
        inspectedText = nil
        inspectedPicture = nil
        guard let item else { return }
        let itemID = item.id
        let wantsImage = item.hasImage && !isSynthetic
        inspectTask = Task {
            let text = try? await client.text(of: itemID)
            guard !Task.isCancelled, inspected?.id == itemID else { return }
            inspectedText = text
            if wantsImage, let url = await client.image(of: itemID) {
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

    /// Asynchronously resolves and caches a 36x36 rasterized icon for `app` off MainActor.
    /// Guarded by `windowGeneration` (not `Task.isCancelled`) so a scrolled-away row still delivers
    /// its decoded icon to remaining rows without poisoning `iconAttempted`. Tracks misses in LRU
    /// order so `iconAttempted` stays strictly bounded to `maxCachedIcons`.
    func ensureIcon(for app: String) async {
        guard !isSynthetic, !iconAttempted.contains(app) else { return }
        let generation = windowGeneration
        iconAttempted.insert(app)
        iconOrder.removeAll { $0 == app }
        iconOrder.append(app)
        while iconOrder.count > Self.maxCachedIcons {
            let evicted = iconOrder.removeFirst()
            icons.removeValue(forKey: evicted)
            iconAttempted.remove(evicted)
        }
        guard SecureImageLoader.isSafeAppName(app) else { return }
        let runningBundleURL = NSWorkspace.shared.runningApplications.first { $0.localizedName == app }?.bundleURL
        guard let image = await SecureImageLoader.loadAppIcon(named: app, runningBundleURL: runningBundleURL) else { return }
        guard generation == windowGeneration, iconAttempted.contains(app) else { return }
        icons[app] = image
    }

    // MARK: Explain a task

    /// ⌃⌥⌘O: opens `/onboard` on what the person was just doing, or shows the one already open.
    func explainTask() async {
        isShowingOnboard = true
        guard !onboard.isOpen, !isOpeningOnboard else { return }
        isOpeningOnboard = true
        defer { isOpeningOnboard = false }
        let recent = moments.isEmpty ? (try? await client.moments()) ?? [] : moments
        guard !onboard.isOpen else { return }
        onboard.open(recentWork: Array(recent.prefix(3)))
    }

    /// ⌘↩: commits the brief, and goes back to the timeline with it in the journal.
    func commitOnboard() async {
        guard await onboard.commit() else { return }
        isShowingOnboard = false
        await refresh()
    }

    // MARK: Capture

    /// Captures the front window and shows what became of it. Coalesces concurrent presses.
    func capture() async {
        guard !isCapturing else { return }
        isCapturing = true
        defer { isCapturing = false }

        let preview: AppshotPreview
        if isSynthetic {
            // Nothing real is read in synthetic mode: each press shows the next made-up outcome.
            preview = SyntheticFatfishData.hud[syntheticCaptures % SyntheticFatfishData.hud.count]
            syntheticCaptures += 1
        } else {
            preview = await WindowCaptureBridge.captureFrontWindow(into: client)
        }
        show(preview)
        if preview.outcome.isStored { await refresh() }
    }

    func perform(_ action: AppshotAction) async {
        guard let preview = hud else { return }
        switch action {
        case .undo:
            guard case .saved(let id?, _, _) = preview.outcome else { return }
            do {
                try await client.forget(.item(id))
                show(nil)
            } catch {
                show(AppshotPreview(
                    id: preview.id, app: preview.app, windowTitle: preview.windowTitle, capturedAt: preview.capturedAt,
                    outcome: .failed(error.sentence), allowMask: false))
            }
            await refresh()
        case .mask:
            // Strict gate: never claim stored real-mode pixels are masked until backend mask support exists.
            guard isSynthetic else { return }
            hud?.mask()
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

    // MARK: Settings

    /// Consent is the person's: this runs only from their own toggle.
    func setSource(_ feeder: Feeder, on: Bool) async {
        await change { try await client.setSource(feeder, on ? .enable : .disable) }
    }

    func setWindowImages(_ on: Bool) async {
        await change { try await client.setWindowImages(on) }
    }

    func openSettings(for permission: PermissionProbe.Permission) {
        if !isSynthetic { PermissionProbe.openSettings(for: permission) }
    }

    func requestMicrophoneAccess() async {
        guard !isSynthetic else { return }
        _ = await PermissionProbe.requestMicrophoneAccess()
        refreshPermissionsOnly()
    }

    func resetAccessibilityPermission() async {
        guard !isSynthetic else { return }
        await PermissionProbe.resetAccessibilityEntry()
        refreshPermissionsOnly()
    }

    /// Cheap read-only permission poll used while the Settings sheet stays open beside System Settings,
    /// so dropping `fatfish.app` into a Privacy pane flips its row to Allowed in real time.
    func refreshPermissionsOnly() {
        let nextPermissions = isSynthetic ? SyntheticFatfishData.permissions : PermissionProbe.read()
        if permissions != nextPermissions { permissions = nextPermissions }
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

    func finishSetup() {
        setupStep = nil
        setupError = nil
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
        cancelForget()
        await change { forget = .done(try await client.forget(.everything)) }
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
