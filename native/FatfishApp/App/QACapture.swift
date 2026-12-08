import AppKit
import FatfishCore
import SwiftUI

/// `--qa-dir <dir>`: exercises real AppKit `NSWindow` + `NSHostingController` sizing invariants
/// and writes high-DPI screenshots of every critical layout state (empty timeline, minimum window
/// size, search no-matches, Settings sheet inside both default and minimum windows, all four
/// Settings tabs, and First-Run Setup at minimum height) using strictly synthetic data.
@MainActor
enum QACapture {
    static func run(to directory: URL) async -> Int32 {
        let model = AppModel(options: .current)
        await model.refresh()

        // 1. Assert live AppKit NSWindow geometry invariants on the real production window builder
        //    (catches the 804x706 shrink bug and the 780pt Settings-taller-than-window overflow bug).
        let (window, sizingOptions) = makeTimelineWindow(model: model)
        window.layoutIfNeeded()
        defer { window.close() }

        guard sizingOptions.isEmpty else {
            print("QA FAIL: NSHostingController.sizingOptions must be [] so SwiftUI cannot shrink the initial window")
            return 1
        }
        let contentSize = window.contentView?.bounds.size ?? .zero
        guard Int(contentSize.width.rounded()) == Int(Metric.window.width),
            Int(contentSize.height.rounded()) == Int(Metric.window.height)
        else {
            print("QA FAIL: initial NSWindow content size \(contentSize) != expected \(Metric.window)")
            return 1
        }
        guard Metric.sheet.width <= Metric.minWindow.width - 40,
            Metric.sheet.height <= Metric.minWindow.height - Metric.toolbarHeight - 16
        else {
            print("QA FAIL: Settings sheet \(Metric.sheet) must fit under toolbar in minWindow \(Metric.minWindow)")
            return 1
        }
        guard window.titleVisibility == .hidden else {
            print("QA FAIL: window titleVisibility must be .hidden to prevent unified toolbar collisions")
            return 1
        }

        // Verify the reading-pane NSScrollView expands to the full right edge on wide windows so the
        // scrollbar never floats mid-window and scrollwheel events work across the entire pane.
        let wideSize = NSSize(width: 1440, height: 900)
        window.setContentSize(wideSize)
        window.layoutIfNeeded()
        if let root = window.contentView {
            let maxScrollWidth = scrollViews(in: root).map(\.frame.width).max() ?? 0
            let expectedReadingWidth = wideSize.width - Metric.timelineWidth
            guard maxScrollWidth >= expectedReadingWidth - 4 else {
                print("QA FAIL: reading NSScrollView width \(maxScrollWidth) < expected full pane width \(expectedReadingWidth) at \(wideSize)")
                return 1
            }
        }
        window.setContentSize(Metric.window)
        window.layoutIfNeeded()

        // Verify tab routing invariants.
        model.openSettings(.updates)
        guard model.sheet == .settings, model.settingsTab == .updates else {
            print("QA FAIL: openSettings(.updates) failed to select updates tab")
            return 1
        }
        model.sheet = nil

        // 2. Render every critical layout at real window dimensions for visual QA inspection.
        let nextRelease = ReleaseUpdate(version: AppVersion(major: 0, minor: 2, patch: 4)!)
        let minSetup = AnyView(FirstRunSetupView().frame(width: Metric.minWindow.width, height: Metric.minWindow.height))

        func both(
            _ prefix: String, size: CGSize, view: AnyView, before: @escaping () async -> Void
        ) -> [Snapshot.RenderCase] {
            [
                Snapshot.RenderCase(name: "\(prefix)-dark", scheme: .dark, expectedSize: size, view: view, before: before),
                Snapshot.RenderCase(name: "\(prefix)-light", scheme: .light, expectedSize: size, view: view, before: before),
            ]
        }

        let cases: [Snapshot.RenderCase] =
            both("01-empty-1080x720", size: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                model.clearSearch()
                model.setSyntheticEmptyTimeline()
            }
            + [Snapshot.RenderCase(name: "02-empty-820x520-dark", scheme: .dark, expectedSize: Metric.minWindow, view: AnyView(WindowStandIn(size: Metric.minWindow))) {
                model.clearSearch()
                model.setSyntheticEmptyTimeline()
            }]
            + both("03-search-no-matches-1080x720", size: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                model.query = "nonexistent-query-term"
                model.setSyntheticEmptyTimeline()
            }
            + both("04-populated-1080x720", size: Metric.window, view: AnyView(WindowStandIn(size: Metric.window))) {
                model.clearSearch()
                await model.refresh()
                model.setSyntheticUpdateState(.available(nextRelease))
            }
            + both("05-settings-in-window-1080x720", size: Metric.window, view: AnyView(WindowWithSheetStandIn(size: Metric.window))) {
                model.settingsTab = .sources
            }
            + both("06-settings-in-window-820x520", size: Metric.minWindow, view: AnyView(WindowWithSheetStandIn(size: Metric.minWindow))) {
                model.settingsTab = .permissions
            }
            + both("07-settings-tab-updates-available", size: Metric.window, view: AnyView(WindowWithSheetStandIn(size: Metric.window))) {
                model.settingsTab = .updates
                model.setSyntheticUpdateState(.available(nextRelease))
            }
            + [Snapshot.RenderCase(name: "08-settings-tab-updates-idle-dark", scheme: .dark, expectedSize: Metric.window, view: AnyView(WindowWithSheetStandIn(size: Metric.window))) {
                model.settingsTab = .updates
                model.setSyntheticUpdateState(.idle)
            }]
            + both("09-settings-tab-data-confirm", size: Metric.window, view: AnyView(WindowWithSheetStandIn(size: Metric.window))) {
                model.settingsTab = .data
                await model.previewForget()
                model.confirmForget(immediate: true)
            }
            + both("10-setup-permissions-820x520", size: Metric.minWindow, view: minSetup) {
                model.cancelForget()
                model.setupStep = .permissions
            }
            + both("11-setup-sources-820x520", size: Metric.minWindow, view: minSetup) {
                model.setupStep = .sources
            }
            + both("12-setup-journal-820x520", size: Metric.minWindow, view: minSetup) {
                model.setupStep = .journal
            }
            + both("13-settings-sources-820x520", size: Metric.minWindow, view: AnyView(WindowWithSheetStandIn(size: Metric.minWindow))) {
                model.setupStep = nil
                model.settingsTab = .sources
            }

        let status = await Snapshot.render(cases: cases, model: model, to: directory, okPrefix: "QA OK ", failPrefix: "QA FAIL: ")
        if status == 0 {
            print("QA PASS: all \(cases.count) layout checks and assertions succeeded")
        }
        return status
    }

    private static func scrollViews(in view: NSView) -> [NSScrollView] {
        var found: [NSScrollView] = []
        if let scroll = view as? NSScrollView {
            found.append(scroll)
        }
        for subview in view.subviews {
            found.append(contentsOf: scrollViews(in: subview))
        }
        return found
    }
}

/// Renders the exact Settings sheet centered inside the real window dimensions with backdrop scrim,
/// proving visually and mathematically that the sheet fits inside both default and minimum windows.
private struct WindowWithSheetStandIn: View {
    @Environment(\.colorScheme) private var scheme
    let size: CGSize

    var body: some View {
        let palette = AppPalette.of(scheme)
        let card = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        ZStack(alignment: .top) {
            WindowStandIn(size: size)
            Color.black.opacity(scheme == .dark ? 0.35 : 0.08)
            SettingsSheetView()
                .clipShape(card)
                .overlay { card.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
                .compositingGroup()
                .shadow(color: .black.opacity(scheme == .dark ? 0.42 : 0.14), radius: 22, y: 10)
                .padding(.top, Metric.toolbarHeight + 8)
        }
        .frame(width: size.width, height: size.height)
    }
}
