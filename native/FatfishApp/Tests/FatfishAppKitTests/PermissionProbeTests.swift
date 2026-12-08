import AppKit
import FatfishAppKit
import FatfishCore
import Foundation
import Security
import Testing

@Suite @MainActor struct PermissionProbeTests {
    @Test func resolvesDirectAppBundleFirst() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("fatfish-probe-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let direct = root.appendingPathComponent("custom/fatfish.app", isDirectory: true)
        let fallbackHome = root.appendingPathComponent("home", isDirectory: true)
        let fallbackApp = fallbackHome.appendingPathComponent("Applications/fatfish.app", isDirectory: true)
        try FileManager.default.createDirectory(at: direct, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: fallbackApp, withIntermediateDirectories: true)

        let resolved = PermissionProbe.appBundleURL(
            bundleURL: direct,
            homeDirectory: fallbackHome,
            applicationsDirectory: root.appendingPathComponent("missing-apps", isDirectory: true))
        #expect(resolved?.path == direct.resolvingSymlinksInPath().path)
    }

    @Test func fallsBackToUserApplicationsWhenRunningFromBareBinary() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("fatfish-probe-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let bareBin = root.appendingPathComponent("debug/fatfish")
        let home = root.appendingPathComponent("home", isDirectory: true)
        let userApp = home.appendingPathComponent("Applications/fatfish.app", isDirectory: true)
        try FileManager.default.createDirectory(at: userApp, withIntermediateDirectories: true)

        let resolved = PermissionProbe.appBundleURL(
            bundleURL: bareBin,
            homeDirectory: home,
            applicationsDirectory: root.appendingPathComponent("missing-apps", isDirectory: true))
        #expect(resolved?.path == userApp.resolvingSymlinksInPath().path)
    }

    @Test func returnsNilWhenNoAppBundleExists() {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("fatfish-probe-\(UUID().uuidString)")
        let resolved = PermissionProbe.appBundleURL(
            bundleURL: root.appendingPathComponent("fatfish"),
            homeDirectory: root.appendingPathComponent("home"),
            applicationsDirectory: root.appendingPathComponent("Apps"))
        #expect(resolved == nil)
    }

    @Test func dropCapablePermissionsMatchPrivacyLists() {
        #expect(PermissionProbe.Permission.accessibility.acceptsAppDrop)
        #expect(PermissionProbe.Permission.screenRecording.acceptsAppDrop)
        #expect(!PermissionProbe.Permission.microphone.acceptsAppDrop)
    }

    @Test func dragPasteboardWriterPublishesStandardizedFileURL() {
        let appURL = URL(fileURLWithPath: "/Users/example/Applications/./fatfish.app", isDirectory: true)
        let writer = AppBundleDragView.makePasteboardWriter(for: appURL)
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        #expect(pasteboard.writeObjects([writer]))
        let urls = pasteboard.readObjects(forClasses: [NSURL.self]) as? [URL]
        #expect(urls?.first?.path == "/Users/example/Applications/fatfish.app")
    }

    @Test func permissionStatusTracksCaptureAndAllAllowed() {
        let partial = PermissionStatus(accessibility: true, screenRecording: false)
        #expect(!partial.microphone)
        #expect(partial.microphoneAccess == .notDetermined)
        #expect(!partial.allCaptureAllowed)
        #expect(!partial.allAllowed)

        let deniedMic = PermissionStatus(accessibility: true, screenRecording: true, microphoneAccess: .denied)
        #expect(deniedMic.allCaptureAllowed)
        #expect(!deniedMic.microphone)
        #expect(deniedMic.microphoneAccess == .denied)
        #expect(!deniedMic.allAllowed)

        let full = PermissionStatus(accessibility: true, screenRecording: true, microphone: true)
        #expect(full.allCaptureAllowed)
        #expect(full.microphoneAccess == .allowed)
        #expect(full.allAllowed)
    }

    @Test func detectsAdHocCodeSigningFlag() {
        #expect(PermissionProbe.isAdHocFlags(SecCodeSignatureFlags.adhoc.rawValue))
        #expect(PermissionProbe.isAdHocFlags(SecCodeSignatureFlags.adhoc.rawValue | SecCodeSignatureFlags.runtime.rawValue))
        #expect(!PermissionProbe.isAdHocFlags(0))
        #expect(!PermissionProbe.isAdHocFlags(SecCodeSignatureFlags.runtime.rawValue))
    }
}
