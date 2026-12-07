import AppKit
import FatfishCore
import SwiftUI

/// `--snapshot-dir <dir>`: every surface as a 2x PNG, over synthetic data, then quit.
///
/// SwiftUI's ImageRenderer draws each plate, so nothing appears on screen, nothing on screen is
/// captured and no permission is involved. It draws Liquid Glass with its lensing, but nothing
/// AppKit owns: the window's toolbar and search field are stood in for by ToolbarStandIn, and a
/// scroll view's content is laid out flat (FAT-28, native/GlassGallery/SPIKE.md section 5).
enum Snapshot {
    static func write(to directory: URL) async -> Int32 {
        // ImageRenderer leaves glass out, and what is on it, until the process has a window that
        // hosts SwiftUI. This one is never put on screen. Measured on macOS 27.2, screen locked.
        let stage = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1, height: 1), styleMask: .borderless, backing: .buffered, defer: false)
        stage.contentView = NSHostingView(rootView: Text(""))
        defer { stage.close() }
        let model = AppModel(options: .current)
        await model.refresh()
        await model.previewForget()
        let plates: [(name: String, scheme: ColorScheme, solid: Bool, view: AnyView)] = [
            ("timeline-light", .light, false, AnyView(TimelinePlate())),
            ("timeline-dark", .dark, false, AnyView(TimelinePlate())),
            ("timeline-reduced-transparency", .light, true, AnyView(TimelinePlate())),
            ("appshot-hud-light", .light, false, AnyView(HUDPlate())),
            ("appshot-hud-dark", .dark, false, AnyView(HUDPlate())),
            ("settings-light", .light, false, AnyView(SettingsPlate())),
            ("settings-dark", .dark, false, AnyView(SettingsPlate())),
        ]
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            for plate in plates {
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
private struct ToolbarStandIn: View {
    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        HStack(spacing: 8) {
            if case .attention(let sentence) = model.fishState { AttentionLabel(sentence: sentence) }
            Spacer()
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                Text("Search")
                Spacer()
            }
            .font(.control)
            .foregroundStyle(palette.ink2.color)
            .padding(.horizontal, 10)
            .frame(width: 220, height: Metric.controlHeight)
            .glassSurface()
            ForEach(["square.and.pencil", "gearshape"], id: \.self) { symbol in
                Image(systemName: symbol)
                    .font(.control)
                    .foregroundStyle(palette.ink.color)
                    .frame(width: Metric.controlHeight + 4, height: Metric.controlHeight)
                    .glassSurface()
            }
        }
        .padding(.horizontal, Metric.gutter)
        .frame(height: Metric.toolbarHeight)
        .background(palette.canvas.color)
    }
}

/// Every capsule the HUD can show, over a made-up desktop for the glass to bend.
private struct HUDPlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        ZStack {
            LinearGradient(
                colors: scheme == .dark ? [Color(white: 0.16), Color(white: 0.05)] : [Color(white: 0.9), Color(white: 0.74)],
                startPoint: .topLeading, endPoint: .bottomTrailing)
            HStack(spacing: 28) {
                ForEach(SyntheticFatfishData.moments.flatMap(\.items).filter(\.hasImage).prefix(2)) { item in
                    AppshotFrame(item: item, picture: nil).frame(width: 380).shadow(color: .black.opacity(0.25), radius: 18, y: 8)
                }
            }
            VStack(spacing: 14) {
                ForEach(SyntheticFatfishData.hud) { preview in
                    AppshotHUDView(preview: preview, perform: { _ in }, dismiss: {})
                }
            }
        }
        .frame(width: 960, height: 600)
        .background(palette.canvas.color)
    }
}

/// The settings sheet as the window presents it, with the forget preview open.
private struct SettingsPlate: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = AppPalette.of(scheme)
        SettingsSheetView()
            .clipShape(.rect(cornerRadius: Metric.cardRadius))
            .overlay { RoundedRectangle(cornerRadius: Metric.cardRadius).strokeBorder(palette.border.color, lineWidth: 1) }
            .padding(40)
            .background(palette.canvas.color)
    }
}
