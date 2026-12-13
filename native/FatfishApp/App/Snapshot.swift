import AppKit
import FatfishAppKit
import FatfishCore
import SwiftUI

/// `--snapshot-dir <dir>`: every surface as a 2x PNG, over synthetic data, then quit.
///
/// SwiftUI's ImageRenderer draws each plate, so nothing appears on screen, nothing on screen is
/// captured and no permission is involved. It draws Liquid Glass with its lensing, but nothing
/// AppKit owns: the window's toolbar and search field are stood in for by ToolbarStandIn, and a
/// scroll view's content is laid out flat.
enum Snapshot {
    struct RenderCase {
        let name: String
        let scheme: ColorScheme
        var solid = false
        var expectedSize: CGSize?
        let view: AnyView
        var before: () async -> Void = {}
    }

    static func render(
        cases: [RenderCase],
        model: AppModel,
        to directory: URL,
        okPrefix: String = "",
        failPrefix: String = ""
    ) async -> Int32 {
        // ImageRenderer leaves glass out, and what is on it, until the process has a window that
        // hosts SwiftUI. This one is never put on screen. Measured on macOS 27.2, screen locked.
        let stage = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1, height: 1), styleMask: .borderless, backing: .buffered, defer: false)
        stage.isReleasedWhenClosed = false
        stage.contentView = NSHostingView(rootView: Text(""))
        defer { stage.close() }

        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            for item in cases {
                await item.before()
                let renderer = ImageRenderer(
                    content: item.view
                        .environment(model)
                        .environment(\.colorScheme, item.scheme)
                        .environment(\.isSnapshot, true)
                        .environment(\.solidSurfaces, item.solid))
                renderer.scale = 2
                guard let image = renderer.cgImage,
                    let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
                else {
                    print("\(failPrefix)\(item.name) rendered empty")
                    return 1
                }
                if let expected = item.expectedSize {
                    let expectedW = Int(expected.width * 2)
                    let expectedH = Int(expected.height * 2)
                    guard image.width == expectedW, image.height == expectedH else {
                        print("\(failPrefix)\(item.name) size \(image.width)x\(image.height) != expected \(expectedW)x\(expectedH)")
                        return 1
                    }
                }
                try png.write(to: directory.appendingPathComponent("\(item.name).png"))
                print("\(okPrefix)\(item.name).png \(image.width)x\(image.height)")
            }
            return 0
        } catch {
            print("\(failPrefix)\(error.localizedDescription)")
            return 1
        }
    }

    static func openSyntheticLightbox(
        model: AppModel,
        itemID: String,
        scheme: ColorScheme
    ) async {
        let previousAppearance = NSApp?.appearance
        NSApp?.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        defer { NSApp?.appearance = previousAppearance }
        guard let item = model.moments.flatMap(\.items).first(where: { $0.id == itemID }) else { return }
        model.openLightbox(for: item)
        for _ in 0..<200 {
            if !model.isLoadingLightbox && model.lightboxText != nil { break }
            try? await Task.sleep(for: .milliseconds(5))
        }
    }

    static func syntheticQuickNoteAttachment(scheme: ColorScheme) -> ImageIntake.Attachment {
        let renderer = ImageRenderer(
            content: MiniWindow(picture: .paymentForm, title: "Checkout redesign — payment step")
                .frame(width: 240, height: 150)
                .environment(\.colorScheme, scheme)
        )
        renderer.scale = 2
        let preview = renderer.cgImage.map { NSImage(cgImage: $0, size: NSSize(width: 240, height: 150)) }
        let normalized = NormalizedImage.syntheticPreview(
            width: 1440,
            height: 900,
            preview: preview,
            ocrLines: [
                OCRLine(t: "Apple Pay", c: 0.99),
                OCRLine(t: "Card number, expiry, CVC", c: 0.97),
            ]
        )
        return ImageIntake.Attachment(displayName: "checkout-confirmation.png", normalized: normalized)
    }

    static func write(to directory: URL) async -> Int32 {
        let model = AppModel(options: .current)
        await model.refresh()
        await model.previewForget()
        // The settings plates show forgetting's last step: the only crimson in the app.
        model.confirmForget(immediate: true)
        let onboard = model.onboard
        let timeline = AnyView(WindowStandIn(size: Metric.window))
        let setup = AnyView(FirstRunSetupView().frame(width: Metric.window.width, height: Metric.window.height))
        let plates: [RenderCase] = [
            RenderCase(name: "timeline-light", scheme: .light, view: timeline),
            RenderCase(name: "timeline-dark", scheme: .dark, view: timeline),
            RenderCase(name: "timeline-reduced-transparency", scheme: .light, solid: true, view: timeline),
            RenderCase(name: "pictures-dark", scheme: .dark, expectedSize: Metric.window, view: timeline) {
                model.closeLightbox()
                model.query = ""
                model.scope = .pictures
                await model.refreshTimeline()
            },
            RenderCase(name: "pictures-light", scheme: .light, expectedSize: Metric.window, view: timeline) {
                model.closeLightbox()
                model.query = ""
                model.scope = .pictures
                await model.refreshTimeline()
            },
            RenderCase(name: "lightbox-dark", scheme: .dark, expectedSize: Metric.window, view: timeline) {
                model.query = ""
                model.scope = .pictures
                await model.refreshTimeline()
                await openSyntheticLightbox(model: model, itemID: "i3", scheme: .dark)
            },
            RenderCase(name: "lightbox-light", scheme: .light, expectedSize: Metric.window, view: timeline) {
                model.query = ""
                model.scope = .pictures
                await model.refreshTimeline()
                await openSyntheticLightbox(model: model, itemID: "i3", scheme: .light)
            },
            RenderCase(name: "appshot-hud-light", scheme: .light, view: AnyView(HUDPlate())) {
                model.closeLightbox()
                model.clearSearch()
                await model.refreshTimeline()
            },
            RenderCase(name: "appshot-hud-dark", scheme: .dark, view: AnyView(HUDPlate())),
            RenderCase(name: "quicknote-image-dark", scheme: .dark, view: AnyView(QuickNotePlate())) {
                model.voiceNotesEnabled = true
            },
            RenderCase(name: "quicknote-image-light", scheme: .light, view: AnyView(QuickNotePlate())) {
                model.voiceNotesEnabled = true
            },
            RenderCase(name: "settings-light", scheme: .light, view: AnyView(SettingsPlate())) {
                model.voiceNotesEnabled = false
                model.settingsTab = .sources
            },
            RenderCase(name: "settings-dark", scheme: .dark, view: AnyView(SettingsPlate())) { model.settingsTab = .permissions },
            RenderCase(name: "settings-updates-dark", scheme: .dark, view: AnyView(SettingsPlate())) { model.settingsTab = .updates },
            RenderCase(name: "settings-data-dark", scheme: .dark, view: AnyView(SettingsPlate())) { model.settingsTab = .data },
            RenderCase(name: "timeline-empty-dark", scheme: .dark, view: timeline) { model.setSyntheticEmptyTimeline() },
            RenderCase(name: "setup-welcome-dark", scheme: .dark, view: setup) {
                await model.refresh()
                model.setupStep = .journal
            },
            RenderCase(name: "setup-permissions-light", scheme: .light, view: setup) { model.setupStep = .permissions },
            RenderCase(name: "onboard-ready-light", scheme: .light, view: AnyView(OnboardInAppPlate())) {
                model.setupStep = nil
                await model.explainTask()
                _ = await onboard.starting?.value
            },
            RenderCase(name: "onboard-inapp-light", scheme: .light, view: AnyView(OnboardInAppPlate())) {
                await onboard.shareFrontWindow()
                onboard.surface = .sheet
            },
            RenderCase(name: "onboard-inapp-dark", scheme: .dark, view: AnyView(OnboardInAppPlate())),
            RenderCase(name: "onboard-hud-dark", scheme: .dark, view: AnyView(OnboardHUDPlate())),
            // Light shows the orb listening.
            RenderCase(name: "onboard-hud-light", scheme: .light, view: AnyView(OnboardHUDPlate())) { await onboard.toggleMic() },
            RenderCase(name: "onboard-hud-paused-dark", scheme: .dark, view: AnyView(OnboardHUDPlate())) {
                await onboard.toggleMic()
                onboard.togglePause()
            },
            RenderCase(name: "onboard-edge-states-dark", scheme: .dark, view: AnyView(OnboardEdgeStatesPlate())),
            RenderCase(name: "onboard-review-light", scheme: .light, view: AnyView(OnboardInAppPlate())) {
                await onboard.stopAndReview()
            },
        ]
        let status = await render(cases: plates, model: model, to: directory, failPrefix: "Snapshot failed: ")
        guard status == 0 else { return status }
        guard onboard.review?.steps.count == 1, !onboard.flow.showsHUD else {
            print("onboard: walkthrough review failed")
            return 1
        }
        // A second URL cannot replace the draft under review.
        let current = onboard.draft
        guard let other = URL(string: "fatfish://onboard/other/12345678-0000-4000-8000-000000000033") else { return 1 }
        await model.openFatfishURL(other)
        guard onboard.draft == current, onboard.review != nil else { return 1 }
        // The made-up walkthrough ends as a real one does: committed, and back at the timeline.
        await model.commitOnboard()
        guard !onboard.isOpen, !model.isShowingOnboard else {
            print("onboard: the made-up brief was not committed")
            return 1
        }
        // Agent-first opens the same draft with every capture gate closed.
        guard let session = try? await onboard.client.start(mode: .interview),
            let link = OnboardLink(slug: session.slug, sessionID: session.sessionUuid),
            let url = URL(string: link.string) else { return 1 }
        await model.openFatfishURL(url)
        guard onboard.draft == link, onboard.flow.capture == .waiting, onboard.recorder == nil,
            onboard.screen == nil, !onboard.isMicOn, !onboard.flow.showsHUD else { return 1 }
        model.closeOnboard()
        return 0
    }
}

/// The window as a plate or QA capture: the content, under a stand-in for the toolbar AppKit draws.
struct WindowStandIn: View {
    let size: CGSize

    var body: some View {
        VStack(spacing: 0) {
            ToolbarStandIn()
            TimelineContent(searchActive: false)
        }
        .frame(width: size.width, height: size.height)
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
            "square.stack.3d.up",
            model.isShowingOnboard ? "text.bubble.fill" : "text.bubble",
            "square.and.pencil",
            "gearshape",
        ]
        HStack(spacing: 8) {
            ScopeBar(selection: .constant(model.scope))
                .padding(.leading, 72)
            if let sentence = model.sourceAttention { AttentionLabel(sentence: sentence) }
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
                            if symbol == "arrow.down.circle" || symbol == "square.stack.3d.up" {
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
        // The timeline's tonal surface runs up under the toolbar only when the split is shown.
        .background {
            if model.showsTimelineSplit {
                GeometryReader { proxy in
                    HStack(spacing: 0) {
                        palette.surface.color.frame(width: Metric.clampedTimelineWidth(model.sidebarWidth, windowWidth: proxy.size.width))
                        palette.canvas.color
                    }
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

/// The Quick Note sheet with an attached EXIF-stripped picture and opt-in voice dictation button.
private struct QuickNotePlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        let sheet = RoundedRectangle(cornerRadius: Metric.cardRadius, style: .continuous)
        QuickNoteView(
            initialText: "Checkout confirmation banner after switching to Apple Pay.",
            initialAttachment: Snapshot.syntheticQuickNoteAttachment(scheme: scheme)
        )
        .clipShape(sheet)
        .overlay { sheet.strokeBorder(palette.border.color, lineWidth: Metric.hairline) }
        .compositingGroup()
        .shadow(color: .black.opacity(scheme == .dark ? 0.45 : 0.12), radius: 22, y: 10)
        .padding(40)
        .background(palette.surface.color)
    }
}
