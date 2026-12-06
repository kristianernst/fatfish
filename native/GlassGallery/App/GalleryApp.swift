import AppKit
import SwiftUI

// The gallery window, or one of its unattended modes:
//   FATFISH_GALLERY_SNAPSHOT=<dir>   write each scene as a PNG, then quit (Snapshot.swift)
//   --spike-report <file>            write what this process may capture, without prompting (SpikeProbe.swift)
//   --spike-pick                     a person picks a window in the system picker (SpikeProbe.swift)
@main
enum Main {
    static func main() {
        let arguments = CommandLine.arguments
        if let flag = arguments.firstIndex(of: "--spike-report"), flag + 1 < arguments.count {
            exit(SpikeProbe.writeReport(to: URL(fileURLWithPath: arguments[flag + 1])))
        }
        if arguments.contains("--spike-pick") {
            SpikeProbe.pick()
        }
        GalleryApp.main()
    }
}

struct GalleryApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate

    var body: some Scene {
        Window("fatfish", id: "gallery") {
            GalleryView().environment(delegate.model)
        }
        .defaultSize(width: Snapshot.size.width, height: Snapshot.size.height)
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    let model = GalleryModel()

    func applicationDidFinishLaunching(_: Notification) {
        guard let directory = ProcessInfo.processInfo.environment["FATFISH_GALLERY_SNAPSHOT"] else { return }
        Task { exit(await Snapshot.run(model, into: URL(fileURLWithPath: directory))) }
    }
}
