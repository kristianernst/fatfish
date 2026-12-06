import AppKit
import CaptureSpike
import SwiftUI

/// FATFISH_GALLERY_SNAPSHOT=<dir>: every scene of the gallery as a PNG, and the orb plates in <dir>/orb, then quit.
///
/// `window-server` is the whole window as the window server composites it, native toolbar included:
/// a still of this process's own window through ScreenCaptureKit, which needs no Screen Recording
/// permission and can reach no other app's window. It fails while the screen is locked. Then, or
/// with FATFISH_GALLERY_SNAPSHOT_METHOD=image-renderer, SwiftUI draws the content itself: the glass
/// is there, the window's toolbar is not. Each line printed names the method that made the file.
enum Snapshot {
    static let size = CGSize(width: 1280, height: 800)

    enum Method: String {
        case windowServer = "window-server"
        case imageRenderer = "image-renderer"
    }

    struct Scene {
        let backdrop: Backdrop
        let scheme: ColorScheme
        var solid = false

        var name: String { "\(backdrop.rawValue)-\(scheme == .dark ? "dark" : "light")\(solid ? "-solid" : "")" }
    }

    /// Each backdrop in light and dark, then the solid stand-in over the loudest backdrop.
    static let scenes =
        Backdrop.allCases.flatMap { backdrop in [ColorScheme.light, .dark].map { Scene(backdrop: backdrop, scheme: $0) } }
        + [ColorScheme.light, .dark].map { Scene(backdrop: .vividScene, scheme: $0, solid: true) }

    static func run(_ model: GalleryModel, into directory: URL) async -> Int32 {
        var method = ProcessInfo.processInfo.environment["FATFISH_GALLERY_SNAPSHOT_METHOD"].flatMap(Method.init) ?? .windowServer
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            guard let window = await galleryWindow() else {
                print("No gallery window to snapshot")
                return 1
            }
            window.setContentSize(size)
            window.center()
            window.orderFrontRegardless()
            for scene in scenes {
                model.backdrop = scene.backdrop
                model.scheme = scene.scheme
                model.solid = scene.solid
                var image: CGImage?
                if method == .windowServer {
                    // The appearance change and the glass both take a few frames to settle.
                    try await Task.sleep(for: .milliseconds(900))
                    do {
                        image = try await Appshot.ownWindow(CGWindowID(window.windowNumber))
                    } catch {
                        print("window-server refused (\(error.localizedDescription)); drawing the content with image-renderer, without the toolbar")
                        method = .imageRenderer
                    }
                }
                if method == .imageRenderer {
                    let content = GalleryView().environment(model).environment(\.colorScheme, scene.scheme).environment(\.drawnByImageRenderer, true)
                    let renderer = ImageRenderer(content: content.frame(width: size.width, height: size.height))
                    renderer.scale = 2
                    image = renderer.cgImage
                }
                guard let image, let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) else {
                    print("\(scene.name): nothing rendered")
                    return 1
                }
                let file = directory.appendingPathComponent("\(scene.name).png")
                try png.write(to: file)
                print("\(file.lastPathComponent) \(image.width)x\(image.height) \(method.rawValue)")
            }
            // The orb plates are larger than the window, so ImageRenderer draws them on their own.
            let plates = directory.appendingPathComponent("orb")
            try FileManager.default.createDirectory(at: plates, withIntermediateDirectories: true)
            for plate in OrbPlate.allCases {
                for scheme in [ColorScheme.dark, .light] {
                    let renderer = ImageRenderer(content: plate.view(scheme))
                    renderer.scale = 2
                    guard let image = renderer.cgImage, let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) else {
                        print("orb/\(plate.file(scheme)): nothing rendered")
                        return 1
                    }
                    try png.write(to: plates.appendingPathComponent(plate.file(scheme)))
                    print("orb/\(plate.file(scheme)) \(image.width)x\(image.height) \(Method.imageRenderer.rawValue)")
                }
            }
            return 0
        } catch {
            print("Snapshot failed: \(error)")
            return 1
        }
    }

    private static func galleryWindow() async -> NSWindow? {
        for _ in 0..<50 {
            if let window = NSApp.windows.first(where: { $0.contentView != nil && $0.isVisible }) { return window }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return nil
    }
}
