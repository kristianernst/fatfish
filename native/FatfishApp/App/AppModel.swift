import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

/// How the app was started.
struct LaunchOptions {
    /// `--synthetic` or FATFISH_SYNTHETIC=1: made-up data. No fatfish is run, and no journal, key
    /// or window is read.
    let synthetic: Bool
    /// `--snapshot-dir <dir>`: write the plates there and quit. A plate is always synthetic.
    let snapshotDirectory: URL?

    static let current = LaunchOptions(arguments: CommandLine.arguments, environment: ProcessInfo.processInfo.environment)

    init(arguments: [String], environment: [String: String]) {
        let flag = arguments.firstIndex(of: "--snapshot-dir")
        snapshotDirectory = flag.flatMap { $0 + 1 < arguments.count ? URL(fileURLWithPath: arguments[$0 + 1]) : nil }
        synthetic = snapshotDirectory != nil || arguments.contains("--synthetic") || environment["FATFISH_SYNTHETIC"] == "1"
    }
}

/// What time it is and how to say it. The synthetic clock stands still, in UTC, so a plate reads
/// the same on any Mac.
struct AppClock {
    let now: () -> Date
    let calendar: Calendar

    static let system = AppClock(now: { .now }, calendar: .current)
    static let synthetic = AppClock(now: { SyntheticFatfishData.now }, calendar: SyntheticFatfishData.calendar)

    private var locale: Locale { calendar.locale ?? .current }

    func time(_ date: Date) -> String {
        date.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar, timeZone: calendar.timeZone))
    }

    /// The widest a time gets in this locale, for a column of them.
    var widestTime: String {
        time(calendar.date(from: DateComponents(year: 2001, month: 1, day: 1, hour: 22, minute: 58)) ?? .distantPast)
    }

    func day(_ date: Date) -> String {
        MomentDaySection.title(of: date, now: now(), calendar: calendar)
    }

    /// "7 minutes ago", "yesterday".
    func ago(_ date: Date) -> String {
        let formatter = RelativeDateTimeFormatter()
        formatter.locale = locale
        formatter.calendar = calendar
        formatter.dateTimeStyle = .named
        return formatter.localizedString(for: date, relativeTo: now())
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

    let clock: AppClock
    let isSynthetic: Bool
    @ObservationIgnored private let client: FatfishClient

    private(set) var sections: [MomentDaySection] = []
    var selection: Moment.ID?
    /// The item the reading column has the keyboard on.
    var itemSelection: MomentItem.ID?
    var query = ""
    var scope = SearchScope.all
    var sheet: Sheet?
    private(set) var status: Result<JournalStatus, FatfishError>?
    private(set) var permissions = PermissionStatus(accessibility: false, screenRecording: false)
    /// The pictures of the selected moment's windows.
    private(set) var pictures: [MomentItem.ID: NSImage] = [:]
    private(set) var inspected: MomentItem?
    private(set) var inspectedText: String?
    private(set) var hud: AppshotPreview?
    private(set) var forget = Forget.idle
    /// What fatfish said when a setting could not be changed.
    private(set) var notice: String?
    /// Bumped to ask the window to put the cursor in its search field.
    private(set) var searchRequests = 0
    /// Brings the timeline window forward. The window sets it when it first appears.
    @ObservationIgnored var showTimeline: (() -> Void)?

    @ObservationIgnored private var hudTimer: Task<Void, Never>?
    @ObservationIgnored private var syntheticCaptures = 0
    @ObservationIgnored private var icons: [String: NSImage?] = [:]

    init(options: LaunchOptions) {
        isSynthetic = options.synthetic
        clock = options.synthetic ? .synthetic : .system
        client = FatfishClient(backend: options.synthetic ? SyntheticBackend() as any FatfishBackend : FatfishTransport())
    }

    var fishState: FishState { FishState(status: status, permissions: permissions) }
    var moments: [Moment] { sections.flatMap(\.moments) }
    var selected: Moment? { moments.first { $0.id == selection } }
    var isFiltered: Bool { !query.isEmpty || scope != .all }

    /// Off for a source the person never configured, and while status is unknown.
    func source(_ feeder: Feeder) -> SourceStatus {
        (try? status?.get())?.source(feeder) ?? SourceStatus(feeder: feeder, state: .off)
    }

    // MARK: Timeline

    /// Reads permissions and status again: all the fish in the menu bar needs.
    func refreshStatus() async {
        permissions = isSynthetic ? SyntheticFatfishData.permissions : PermissionProbe.read()
        do {
            status = .success(try await client.status())
        } catch {
            status = .failure(error)
        }
    }

    /// Reads status and the timeline again. The selection stays while its moment does.
    func refresh() async {
        await refreshStatus()
        do {
            let moments = try await (query.isEmpty ? client.moments(in: scope) : client.search(query, in: scope))
            guard !Task.isCancelled else { return }
            sections = MomentDaySection.sections(of: moments, calendar: clock.calendar)
        } catch .busy {
            // Another fatfish is writing: the timeline stays as it was until the next refresh.
        } catch {
            sections = []
        }
        if selected == nil { selection = moments.first?.id }
    }

    /// Keeps status fresh for the fish while the app runs, window or no window. The timeline is
    /// read only while the window shows it.
    func start() {
        Task {
            while !Task.isCancelled {
                await refreshStatus()
                try? await Task.sleep(for: .seconds(60))
            }
        }
    }

    /// The window closed: what it read from the journal is let go.
    func windowClosed() {
        sections = []
        pictures = [:]
        inspect(nil)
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

    /// Loads the pictures of the selected moment's windows, and lets go of the last moment's.
    func loadPictures() async {
        pictures = [:]
        guard let moment = selected else { return }
        for item in moment.items where item.hasImage {
            guard let url = await client.image(of: item.id), selection == moment.id else { continue }
            pictures[item.id] = NSImage(contentsOf: url)
        }
    }

    /// Opens one item large, with its whole text. Nil closes it.
    func inspect(_ item: MomentItem?) {
        inspected = item
        inspectedText = nil
        guard let item else { return }
        Task {
            let text = try? await client.text(of: item.id)
            if inspected?.id == item.id { inspectedText = text }
        }
    }

    /// Space: the item the keyboard is on, else the moment's first picture, else its newest item.
    func toggleInspect() {
        guard inspected == nil, let items = selected?.items else { return inspect(nil) }
        inspect(items.first { $0.id == itemSelection } ?? items.first(where: \.hasImage) ?? items.first)
    }

    func icon(for app: String) -> NSImage? {
        if isSynthetic { return nil }
        if let known = icons[app] { return known }
        let running = NSWorkspace.shared.runningApplications.first { $0.localizedName == app }?.bundleURL
        let folders = ["/Applications", "/System/Applications", "/System/Applications/Utilities", NSHomeDirectory() + "/Applications"]
        let installed = folders.map { URL(fileURLWithPath: $0).appendingPathComponent(app + ".app") }
            .first { FileManager.default.fileExists(atPath: $0.path) }
        let icon = (running ?? installed).map { NSWorkspace.shared.icon(forFile: $0.path) }
        icons[app] = icon
        return icon
    }

    // MARK: Capture

    /// Captures the front window and shows what became of it.
    func capture() async {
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
                    outcome: .failed(error.sentence)))
            }
            await refresh()
        case .mask:
            // fatfish cannot yet mask what it has stored (FAT-29), and this app stores no pixels,
            // so only a synthetic preview offers Mask. Nothing in a journal is claimed masked.
            hud?.mask()
        case .openSettings:
            show(nil)
            openSettings(for: .accessibility)
        }
    }

    func dismissHUD() { show(nil) }

    private func show(_ preview: AppshotPreview?) {
        hud = preview
        hudTimer?.cancel()
        guard preview != nil else { return }
        hudTimer = Task {
            try? await Task.sleep(for: Motion.hudLinger)
            if !Task.isCancelled { hud = nil }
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

    func previewForget() async {
        await change { forget = .previewed(try await client.forgetPreview(.everything)) }
    }

    func confirmForget() {
        if case .previewed(let preview) = forget { forget = .confirming(preview) }
    }

    func cancelForget() { forget = .idle }

    func forgetEverything() async {
        guard case .confirming = forget else { return }
        forget = .idle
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
