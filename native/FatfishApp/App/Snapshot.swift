import AppKit
import FatfishCore
import SwiftUI

/// `--snapshot-dir <dir>`: every surface as a 2x PNG, over synthetic data, then quit.
///
/// SwiftUI's ImageRenderer draws each plate, so nothing appears on screen, nothing on screen is
/// captured and no permission is involved. It draws Liquid Glass with its lensing, but nothing
/// AppKit owns: the window's toolbar and search field are stood in for by ToolbarStandIn, and a
/// scroll view's content is laid out flat.
enum Snapshot {
    static func write(to directory: URL) async -> Int32 {
        // ImageRenderer leaves glass out, and what is on it, until the process has a window that
        // hosts SwiftUI. This one is never put on screen. Measured on macOS 27.2, screen locked.
        let stage = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1, height: 1), styleMask: .borderless, backing: .buffered, defer: false)
        stage.isReleasedWhenClosed = false
        stage.contentView = NSHostingView(rootView: Text(""))
        defer { stage.close() }
        let model = AppModel(options: .current)
        await model.refresh()
        await model.previewForget()
        // The settings plates show forgetting's last step: the only crimson in the app.
        model.confirmForget(immediate: true)
        let onboard = model.onboard
        // `before` puts the made-up `/onboard` in the state a plate shows.
        let plates: [(name: String, scheme: ColorScheme, solid: Bool, view: AnyView, before: () async -> Void)] = [
            ("timeline-light", .light, false, AnyView(TimelinePlate()), {}),
            ("timeline-dark", .dark, false, AnyView(TimelinePlate()), {}),
            ("timeline-reduced-transparency", .light, true, AnyView(TimelinePlate()), {}),
            ("appshot-hud-light", .light, false, AnyView(HUDPlate()), {}),
            ("appshot-hud-dark", .dark, false, AnyView(HUDPlate()), {}),
            ("settings-light", .light, false, AnyView(SettingsPlate()), {
                model.settingsTab = .sources
            }),
            ("settings-dark", .dark, false, AnyView(SettingsPlate()), {
                model.settingsTab = .permissions
            }),
            ("settings-updates-dark", .dark, false, AnyView(SettingsPlate()), {
                model.settingsTab = .updates
            }),
            ("settings-data-dark", .dark, false, AnyView(SettingsPlate()), {
                model.settingsTab = .data
            }),
            ("timeline-empty-dark", .dark, false, AnyView(TimelinePlate()), {
                model.setSyntheticEmptyTimeline()
            }),
            ("setup-welcome-dark", .dark, false, AnyView(SetupPlate()), {
                await model.refresh()
                model.setupStep = .journal
            }),
            ("setup-permissions-light", .light, false, AnyView(SetupPlate()), {
                model.setupStep = .permissions
            }),
            ("onboard-inapp-light", .light, false, AnyView(OnboardInAppPlate()), {
                model.setupStep = nil
                await model.explainTask()
                await onboard.shareFrontWindow()
                onboard.surface = .sheet
            }),
            ("onboard-inapp-dark", .dark, false, AnyView(OnboardInAppPlate()), {}),
            ("onboard-hud-dark", .dark, false, AnyView(OnboardHUDPlate()), {}),
            // Light shows the orb listening.
            ("onboard-hud-light", .light, false, AnyView(OnboardHUDPlate()), { await onboard.toggleMic() }),
            ("onboard-hud-paused-dark", .dark, false, AnyView(OnboardHUDPlate()), {
                await onboard.toggleMic()
                onboard.togglePause()
            }),
            ("onboard-edge-states-dark", .dark, false, AnyView(OnboardEdgeStatesPlate()), {}),
        ]
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            for plate in plates {
                await plate.before()
                let renderer = ImageRenderer(
                    content: plate.view
                        .environment(model)
                        .environment(\.colorScheme, plate.scheme)
                        .environment(\.isSnapshot, true)
                        .environment(\.solidSurfaces, plate.solid))
                renderer.scale = 2
                guard let image = renderer.cgImage, let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) else {
                    print("\(plate.name): nothing rendered")
                    return 1
                }
                try png.write(to: directory.appendingPathComponent("\(plate.name).png"))
                print("\(plate.name).png \(image.width)x\(image.height)")
            }
            // The made-up walkthrough ends as a real one does: committed, and back at the timeline.
            await model.commitOnboard()
            guard !onboard.isOpen, !model.isShowingOnboard else {
                print("onboard: the made-up brief was not committed")
                return 1
            }
            return 0
        } catch {
            print("Snapshot failed: \(error.localizedDescription)")
            return 1
        }
    }
}

/// The window as a plate: the content, under a stand-in for the toolbar AppKit draws.
private struct TimelinePlate: View {
    var body: some View {
        VStack(spacing: 0) {
            ToolbarStandIn()
            TimelineContent(searchActive: false)
        }
        .frame(width: Metric.window.width, height: Metric.window.height)
    }
}

/// The toolbar's items where the native toolbar puts them. A plate only: the window uses NSToolbar.
struct ToolbarStandIn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let palette = AppPalette.of(scheme, contrast: contrast)
        let hasUpdate = model.updateState.availableUpdate != nil
        let symbols = (hasUpdate ? ["arrow.down.circle"] : []) + [
            model.isShowingOnboard ? "text.bubble.fill" : "text.bubble",
            "square.and.pencil",
            "gearshape",
        ]
        HStack(spacing: 8) {
            if case .attention(let sentence) = model.fishState { AttentionLabel(sentence: sentence) }
            Spacer()
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(palette.ink2.color)
                Text(model.query.isEmpty ? "Search" : model.query)
                    .foregroundStyle(model.query.isEmpty ? palette.ink2.color : palette.ink.color)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer(minLength: 0)
                if !model.query.isEmpty {
                    Image(systemName: "xmark.circle.fill")
                        .font(.quiet)
                        .foregroundStyle(palette.ink3.color)
                }
            }
            .font(.control)
            .padding(.horizontal, 10)
            .frame(width: 220, height: Metric.controlHeight)
            .glassSurface(style: .subtle)
            HStack(spacing: 0) {
                ForEach(symbols, id: \.self) { symbol in
                    Image(systemName: symbol)
                        .font(.control)
                        .foregroundStyle(palette.ink.color)
                        .overlay(alignment: .topTrailing) {
                            if symbol == "arrow.down.circle" {
                                Circle()
                                    .fill(palette.live.color)
                                    .frame(width: 6, height: 6)
                                    .offset(x: 3, y: -2)
                            }
                        }
                        .frame(width: 32, height: Metric.controlHeight)
                }
            }
            .glassSurface(style: .subtle)
        }
        .padding(.horizontal, Metric.gutter)
        .frame(height: Metric.toolbarHeight)
        // The timeline's surface and hairline run up under the toolbar only when the split is shown.
        .background {
            if model.showsTimelineSplit {
                let hairline = Metric.hairline(contrast: contrast)
                HStack(spacing: 0) {
                    palette.surface.color.frame(width: Metric.timelineWidth - hairline)
                    palette.line.color.frame(width: hairline)
                    palette.canvas.color
                }
            } else {
                palette.canvas.color
            }
        }
    }
}

/// Every capsule the HUD can show, over a made-up desktop for the glass to bend: a design tool with
/// a white artboard on one side, a dark code editor on the other, so each capsule crosses both.
private struct HUDPlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        ZStack {
            LinearGradient(
                colors: scheme == .dark ? [RGB(0x2A2D33).color, RGB(0x0E0F12).color] : [RGB(0xE9EBEF).color, RGB(0xBFC4CC).color],
                startPoint: .topLeading, endPoint: .bottomTrailing)
            desktopWindow(.paymentForm, "Checkout redesign — payment step").offset(x: -190, y: -36)
            desktopWindow(.code, "lens.rs — fatfish").offset(x: 200, y: 44)
            VStack(spacing: 12) {
                ForEach(SyntheticFatfishData.hud) { preview in
                    AppshotHUDView(preview: preview, perform: { _ in }, dismiss: {})
                }
            }
        }
        .frame(width: 960, height: 600)
        .background(palette.canvas.color)
    }

    private func desktopWindow(_ picture: SyntheticFatfishData.Picture, _ title: String) -> some View {
        let frame = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        return MiniWindow(picture: picture, title: title)
            .frame(width: 540)
            .clipShape(frame)
            .overlay { frame.strokeBorder(Color.black.opacity(0.18), lineWidth: Metric.hairline) }
            .compositingGroup()
            .shadow(color: .black.opacity(0.3), radius: 24, y: 12)
    }
}

/// The first-run welcome / permissions setup card as the window presents it.
private struct SetupPlate: View {
    var body: some View {
        FirstRunSetupView()
            .frame(width: Metric.window.width, height: Metric.window.height)
    }
}

/// The settings sheet as the window presents it, at forgetting's last step.
private struct SettingsPlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        let sheet = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        SettingsSheetView()
            .clipShape(sheet)
            .overlay { sheet.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
            .compositingGroup()
            .shadow(color: .black.opacity(scheme == .dark ? 0.45 : 0.12), radius: 22, y: 10)
            .padding(40)
            .background(palette.surface.color)
    }
}
