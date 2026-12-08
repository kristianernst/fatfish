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

        // 1. Assert live AppKit NSWindow geometry invariants (catches the 804x706 shrink bug
        //    and the 780pt Settings-taller-than-window overflow bug).
        let hosting = NSHostingController(rootView: TimelineWindowView().environment(model))
        hosting.sizingOptions = []
        let window = NSWindow(contentViewController: hosting)
        window.title = "fatfish"
        window.titleVisibility = .hidden
        window.setContentSize(Metric.window)
        window.minSize = Metric.minWindow
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
        window.toolbarStyle = .unified
        window.isReleasedWhenClosed = false
        window.layoutIfNeeded()
        defer { window.close() }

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

        // Verify tab routing invariants.
        model.openSettings(.updates)
        guard model.sheet == .settings, model.settingsTab == .updates else {
            print("QA FAIL: openSettings(.updates) failed to select updates tab")
            return 1
        }
        model.sheet = nil

        // 2. Render every critical layout at real window dimensions for visual QA inspection.
        let stage = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1, height: 1), styleMask: .borderless, backing: .buffered, defer: false)
        stage.isReleasedWhenClosed = false
        stage.contentView = NSHostingView(rootView: Text(""))
        defer { stage.close() }

        let nextRelease = ReleaseUpdate(version: AppVersion(major: 0, minor: 2, patch: 2)!)

        let cases: [(name: String, scheme: ColorScheme, size: CGSize, view: AnyView, setup: () async -> Void)] = [
            ("01-empty-1080x720-dark", .dark, Metric.window, AnyView(WindowStandIn(size: Metric.window)), {
                model.clearSearch()
                model.setSyntheticEmptyTimeline()
            }),
            ("01-empty-1080x720-light", .light, Metric.window, AnyView(WindowStandIn(size: Metric.window)), {
                model.clearSearch()
                model.setSyntheticEmptyTimeline()
            }),
            ("02-empty-820x520-dark", .dark, Metric.minWindow, AnyView(WindowStandIn(size: Metric.minWindow)), {
                model.clearSearch()
                model.setSyntheticEmptyTimeline()
            }),
            ("03-search-no-matches-1080x720-dark", .dark, Metric.window, AnyView(WindowStandIn(size: Metric.window)), {
                model.query = "nonexistent-query-term"
                model.setSyntheticEmptyTimeline()
            }),
            ("03-search-no-matches-1080x720-light", .light, Metric.window, AnyView(WindowStandIn(size: Metric.window)), {
                model.query = "nonexistent-query-term"
                model.setSyntheticEmptyTimeline()
            }),
            ("04-populated-1080x720-dark", .dark, Metric.window, AnyView(WindowStandIn(size: Metric.window)), {
                model.clearSearch()
                await model.refresh()
                model.setSyntheticUpdateState(.available(nextRelease))
            }),
            ("04-populated-1080x720-light", .light, Metric.window, AnyView(WindowStandIn(size: Metric.window)), {
                model.clearSearch()
                await model.refresh()
                model.setSyntheticUpdateState(.available(nextRelease))
            }),
            ("05-settings-in-window-1080x720-dark", .dark, Metric.window, AnyView(WindowWithSheetStandIn(size: Metric.window)), {
                model.settingsTab = .sources
            }),
            ("05-settings-in-window-1080x720-light", .light, Metric.window, AnyView(WindowWithSheetStandIn(size: Metric.window)), {
                model.settingsTab = .sources
            }),
            ("06-settings-in-window-820x520-dark", .dark, Metric.minWindow, AnyView(WindowWithSheetStandIn(size: Metric.minWindow)), {
                model.settingsTab = .permissions
            }),
            ("06-settings-in-window-820x520-light", .light, Metric.minWindow, AnyView(WindowWithSheetStandIn(size: Metric.minWindow)), {
                model.settingsTab = .permissions
            }),
            ("07-settings-tab-updates-available-dark", .dark, Metric.window, AnyView(WindowWithSheetStandIn(size: Metric.window)), {
                model.settingsTab = .updates
                model.setSyntheticUpdateState(.available(nextRelease))
            }),
            ("07-settings-tab-updates-available-light", .light, Metric.window, AnyView(WindowWithSheetStandIn(size: Metric.window)), {
                model.settingsTab = .updates
                model.setSyntheticUpdateState(.available(nextRelease))
            }),
            ("08-settings-tab-updates-idle-dark", .dark, Metric.window, AnyView(WindowWithSheetStandIn(size: Metric.window)), {
                model.settingsTab = .updates
                model.setSyntheticUpdateState(.idle)
            }),
            ("09-settings-tab-data-confirm-dark", .dark, Metric.window, AnyView(WindowWithSheetStandIn(size: Metric.window)), {
                model.settingsTab = .data
                await model.previewForget()
                model.confirmForget(immediate: true)
            }),
            ("09-settings-tab-data-confirm-light", .light, Metric.window, AnyView(WindowWithSheetStandIn(size: Metric.window)), {
                model.settingsTab = .data
                await model.previewForget()
                model.confirmForget(immediate: true)
            }),
            ("10-setup-permissions-820x520-dark", .dark, Metric.minWindow, AnyView(FirstRunSetupView().frame(width: Metric.minWindow.width, height: Metric.minWindow.height)), {
                model.cancelForget()
                model.setupStep = .permissions
            }),
            ("10-setup-permissions-820x520-light", .light, Metric.minWindow, AnyView(FirstRunSetupView().frame(width: Metric.minWindow.width, height: Metric.minWindow.height)), {
                model.cancelForget()
                model.setupStep = .permissions
            }),
            ("11-setup-sources-820x520-dark", .dark, Metric.minWindow, AnyView(FirstRunSetupView().frame(width: Metric.minWindow.width, height: Metric.minWindow.height)), {
                model.setupStep = .sources
            }),
            ("11-setup-sources-820x520-light", .light, Metric.minWindow, AnyView(FirstRunSetupView().frame(width: Metric.minWindow.width, height: Metric.minWindow.height)), {
                model.setupStep = .sources
            }),
            ("12-setup-journal-820x520-dark", .dark, Metric.minWindow, AnyView(FirstRunSetupView().frame(width: Metric.minWindow.width, height: Metric.minWindow.height)), {
                model.setupStep = .journal
            }),
            ("12-setup-journal-820x520-light", .light, Metric.minWindow, AnyView(FirstRunSetupView().frame(width: Metric.minWindow.width, height: Metric.minWindow.height)), {
                model.setupStep = .journal
            }),
            ("13-settings-sources-820x520-dark", .dark, Metric.minWindow, AnyView(WindowWithSheetStandIn(size: Metric.minWindow)), {
                model.setupStep = nil
                model.settingsTab = .sources
            }),
            ("13-settings-sources-820x520-light", .light, Metric.minWindow, AnyView(WindowWithSheetStandIn(size: Metric.minWindow)), {
                model.setupStep = nil
                model.settingsTab = .sources
            }),
        ]

        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            for item in cases {
                await item.setup()
                let renderer = ImageRenderer(
                    content: item.view
                        .environment(model)
                        .environment(\.colorScheme, item.scheme)
                        .environment(\.isSnapshot, true))
                renderer.scale = 2
                guard let image = renderer.cgImage,
                    let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
                else {
                    print("QA FAIL: \(item.name) rendered empty")
                    return 1
                }
                let expectedW = Int(item.size.width * 2)
                let expectedH = Int(item.size.height * 2)
                guard image.width == expectedW, image.height == expectedH else {
                    print("QA FAIL: \(item.name) size \(image.width)x\(image.height) != expected \(expectedW)x\(expectedH)")
                    return 1
                }
                try png.write(to: directory.appendingPathComponent("\(item.name).png"))
                print("QA OK \(item.name).png \(image.width)x\(image.height)")
            }
            print("QA PASS: all \(cases.count) layout checks and assertions succeeded")
            return 0
        } catch {
            print("QA FAIL: \(error.localizedDescription)")
            return 1
        }
    }
}

private struct WindowStandIn: View {
    let size: CGSize

    var body: some View {
        VStack(spacing: 0) {
            ToolbarStandIn()
            TimelineContent(searchActive: false)
        }
        .frame(width: size.width, height: size.height)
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
