import AppKit
import CoreGraphics
import CoreMedia
import FatfishAppKit
import FatfishCore
import Foundation
import ImageIO
import SwiftUI
import Testing

@testable import FatfishOnboard

/// The app's Swift sources, as written.
private enum Sources {
    static let root = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    static func file(_ path: String) -> String {
        (try? String(contentsOf: root.appending(path: path), encoding: .utf8)) ?? ""
    }

    /// Every Swift file under Sources/ and App/, by its path from the package.
    static let all: [String: String] = {
        var files: [String: String] = [:]
        for folder in ["Sources", "App"] {
            let found = FileManager.default.enumerator(at: root.appending(path: folder), includingPropertiesForKeys: nil)
            for case let url as URL in found ?? .init() where url.pathExtension == "swift" {
                files[String(url.path.dropFirst(root.path.count + 1))] = try? String(contentsOf: url, encoding: .utf8)
            }
        }
        return files
    }()

    /// The files whose code holds `token`. A comment may name what the code must not use.
    static func using(_ token: String) -> [String] {
        all.filter { _, text in
            text.split(separator: "\n").contains { line in
                !line.trimmingCharacters(in: .whitespaces).hasPrefix("//") && line.contains(token)
            }
        }.keys.sorted()
    }
}

/// The privacy invariant: nothing the person types is ever monitored.
@Suite struct ZeroKeystrokeTests {
    @Test func theMonitorsMaskHoldsMouseEventsOnly() {
        let mask = OnboardInteractionMonitor.eventMask
        #expect(mask == [.leftMouseDown, .rightMouseDown, .mouseMoved])
        for key: NSEvent.EventTypeMask in [.keyDown, .keyUp, .flagsChanged, .systemDefined, .appKitDefined] {
            #expect(mask.isDisjoint(with: key))
        }
        #expect(mask.isSubset(of: [.leftMouseDown, .rightMouseDown, .mouseMoved]))
    }

    @Test func theAppHasSourcesToRead() {
        #expect(Sources.all.count > 30)
        #expect(Sources.all["Sources/FatfishOnboard/OnboardInteractionMonitor.swift"] != nil)
    }

    /// Only two audited global event monitors exist in the whole app:
    /// 1. `OnboardInteractionMonitor` (mouse events only — never keyboard).
    /// 2. `GlobalHotkey` (`.flagsChanged` modifier flags only — never `.keyDown` or `.keyUp`).
    @Test func globalEventMonitorsAreStrictlyAuditedAndNeverWatchKeystrokes() {
        #expect(
            Sources.using("addGlobalMonitorForEvents")
                == [
                    "Sources/FatfishAppKit/GlobalHotkey.swift",
                    "Sources/FatfishOnboard/OnboardInteractionMonitor.swift",
                ]
        )
        let onboard = Sources.file("Sources/FatfishOnboard/OnboardInteractionMonitor.swift")
        #expect(onboard.contains("NSEvent.addGlobalMonitorForEvents(matching: Self.eventMask)"))

        let hotkey = Sources.file("Sources/FatfishAppKit/GlobalHotkey.swift")
        #expect(hotkey.contains("NSEvent.addGlobalMonitorForEvents(matching: Self.flagsChangedMask)"))
        #expect(!hotkey.contains(".keyDown"))
        #expect(!hotkey.contains(".keyUp"))
    }

    /// Global keystroke tap/capture APIs remain banned across every source file.
    @Test(arguments: [
        ".keyUp", "CGEvent.tapCreate", "CGEventTapCreate", "CGEventTap", "IOHIDManager",
        "kCGEventKeyDown", "NSEvent.keyCode", "charactersIgnoringModifiers",
    ])
    func noSourceInstallsKeystrokeTaps(token: String) {
        #expect(Sources.using(token) == [], "\(token) is how a keystroke would be read")
    }

    /// Local `.keyDown` is restricted strictly to the interactive Settings shortcut recorder while focused.
    /// `.flagsChanged` is restricted strictly to `GlobalHotkey` and the Settings shortcut recorder.
    @Test func localKeyAndModifierMonitorsAreStrictlyConfined() {
        #expect(Sources.using(".keyDown") == ["App/SettingsSheetView.swift"])
        #expect(
            Sources.using("addLocalMonitorForEvents")
                == [
                    "App/SettingsSheetView.swift",
                    "Sources/FatfishAppKit/GlobalHotkey.swift",
                ]
        )
        #expect(
            Sources.using(".flagsChanged")
                == [
                    "App/SettingsSheetView.swift",
                    "Sources/FatfishAppKit/GlobalHotkey.swift",
                ]
        )
        #expect(!Sources.file("App/SettingsSheetView.swift").contains("addGlobalMonitorForEvents"))
    }

    /// Accessibility is asked for a role and a title, never for what a field holds.
    @Test func theMonitorNeverAsksAccessibilityForAValue() {
        let monitor = Sources.file("Sources/FatfishOnboard/OnboardInteractionMonitor.swift")
        #expect(!monitor.contains("kAXValueAttribute") && !monitor.contains("kAXSelectedTextAttribute"))
        let hit = Sources.file("Sources/FatfishOnboard/OnboardControlScope.swift")
        #expect(!hit.contains("kAXValueAttribute") && !hit.contains("kAXSelectedTextAttribute"))
        #expect(!hit.contains("AXUIElementCreateSystemWide") && !hit.contains("kAXDescriptionAttribute"))
    }
}

/// `sh scripts/no-network.sh` reads the Rust. This reads the Swift.
/// Only the opt-in `ReleaseUpdater.swift` may use `URLSession` / `URLRequest` against pinned
/// GitHub Releases; every other Swift file remains strictly offline.
@Suite struct NoNetworkTests {
    @Test(arguments: [
        "NWConnection", "NWListener", "import Network", "CFSocket", "CFStream", "NSURLConnection", "WKWebView",
        "import WebKit", "downloadAndInstall", "assetInstallationRequest", "Data(contentsOf: URL(string",
    ])
    func noSourceReachesTheNetwork(token: String) {
        #expect(Sources.using(token) == [], "\(token) can reach the network")
    }

    @Test(arguments: ["URLSession", "URLRequest"])
    func urlSessionIsRestrictedToAuditedReleaseUpdater(token: String) {
        let allowed: Set<String> = ["Sources/FatfishAppKit/ReleaseUpdater.swift"]
        let outside = Sources.using(token).filter { !allowed.contains($0) }
        #expect(outside == [], "\(token) may only appear in Sources/FatfishAppKit/ReleaseUpdater.swift")
    }

    @Test func releaseUpdaterStaysIsolatedFromJournalAndPlainHTTP() {
        let updater = Sources.file("Sources/FatfishAppKit/ReleaseUpdater.swift")
        #expect(!updater.contains("FatfishClient"))
        #expect(!updater.contains("FatfishTransport"))
        #expect(!updater.contains("agents.key"))
        #expect(!updater.contains("http://"))
    }

    /// Speech stays on the Mac: the old recogniser must be told so, and no model is ever fetched.
    @Test func speechIsRecognisedOnTheDeviceOrNotAtAll() {
        let speech = Sources.file("Sources/FatfishOnboard/OnboardSpeechCapture.swift")
        #expect(speech.contains("request.requiresOnDeviceRecognition = true"))
        #expect(speech.contains("recognizer.supportsOnDeviceRecognition"))
        #expect(speech.contains("SpeechTranscriber.installedLocales"))
    }
}

/// The screen is captured through an inclusion filter the person made, never the whole desktop.
@Suite struct ScreenCaptureTests {
    static let source = Sources.file("Sources/FatfishOnboard/OnboardScreenCapture.swift")

    @Test func everyFilterIsAnInclusionFilter() {
        // The two filters that start from everything and take things away.
        #expect(!Self.source.contains("excludingApplications") && !Self.source.contains("excludingWindows"))
        #expect(!Self.source.contains("SCContentFilter(display:"))
        #expect(Self.source.contains("SCContentFilter(desktopIndependentWindow: window)"))
        #expect(Self.source.contains("configuration.allowedPickerModes = .multipleApplications"))
    }

    @Test func thePointerAndItsClicksAreInTheFrame() {
        #expect(Self.source.contains("configuration.showsCursor = true"))
        #expect(Self.source.contains("configuration.showMouseClicks = true"))
        #expect(Self.source.contains("attachments[.dirtyRects]"))
        #expect(Self.source.contains("configuration.capturesAudio = false"))
    }

    @Test func nothingIsSharedUntilThePersonSharesAndGateDefaultsClosed() {
        let capture = OnboardScreenCapture(onFrame: { _ in }, onEnd: {})
        #expect(capture.framePoint(forScreenPoint: CGPoint(x: 10, y: 10)) == nil)
        // Fail-closed by default until AX gate evaluation opens it.
        #expect(!capture.isOpen)
        #expect(capture.isAcceptingFrames)
        capture.isOpen = true
        #expect(capture.isOpen)
        capture.isAcceptingFrames = false
        #expect(!capture.isAcceptingFrames)
        capture.stop()
        #expect(!capture.isOpen)
    }

    @Test func gateCloseAndReopenMidEncodeInvalidatesCaptureEpoch() {
        let capture = OnboardScreenCapture(onFrame: { _ in }, onEnd: {})
        #expect(capture.beginCaptureGateEpoch() == nil)
        capture.isOpen = true
        guard let epoch = capture.beginCaptureGateEpoch() else {
            Issue.record("expected capture epoch while gate is open")
            return
        }
        #expect(capture.isCaptureGateEpochStillOpen(epoch))
        // Gate closes and reopens before encode finishes: epoch must no longer match.
        capture.isOpen = false
        #expect(!capture.isCaptureGateEpochStillOpen(epoch))
        capture.isOpen = true
        #expect(!capture.isCaptureGateEpochStillOpen(epoch))
        #expect(capture.beginCaptureGateEpoch() != epoch)
    }

    @Test func axWindowsAttributeReadFailureFailsClosedConservatively() {
        let design = AppIdentity(name: "Design", bundleID: "example.design")
        let safari = AppIdentity(name: "Safari", bundleID: "com.apple.Safari")
        #expect(OnboardInteractionMonitor.checkWindowsAttribute(nil, app: design) == .blocked(.secureField, app: "Design"))
        #expect(OnboardInteractionMonitor.checkWindowsAttribute(nil, app: safari) == .blocked(.privateWindow, app: "Safari"))
        #expect(OnboardInteractionMonitor.checkWindowsAttribute([], app: design) == .open)
    }

    @Test func onboardCaptureGateStaysFailClosedAndSetsManualAccessibility() {
        let captureModel = Sources.file("App/Onboard/OnboardModel+Capture.swift")
        #expect(!captureModel.contains("monitor?.isCaptureAllowed ?? true"))
        #expect(captureModel.contains("monitor?.isCaptureAllowed ?? false"))
        #expect(captureModel.contains("tsMs: captured.tsMs"))

        let monitor = Sources.file("Sources/FatfishOnboard/OnboardInteractionMonitor.swift")
        #expect(monitor.contains("AXManualAccessibility"))
        #expect(monitor.contains("checkWindowsAttribute(nil"))
        #expect(monitor.contains("kAXWindowCreatedNotification"))
        #expect(monitor.contains("kAXSheetCreatedNotification"))
        #expect(monitor.contains("kAXWindowDeminiaturizedNotification"))
        #expect(monitor.contains(".commonModes"))

        #expect(Self.source.contains("status == .stopped"))
        #expect(Self.source.contains("captureStillFrameNow"))
    }

    @Test func browserWindowTitleChecksFailClosedOnMissingBlankPrivateAndAuthTitles() {
        let safari = "com.apple.Safari"
        #expect(OnboardInteractionMonitor.isBlockedBrowserTitle(nil, bundleID: safari))
        #expect(OnboardInteractionMonitor.isBlockedBrowserTitle("", bundleID: safari))
        #expect(OnboardInteractionMonitor.isBlockedBrowserTitle("   \n", bundleID: safari))
        #expect(OnboardInteractionMonitor.isBlockedBrowserTitle("Private Browsing — example.org", bundleID: safari))
        #expect(OnboardInteractionMonitor.isBlockedBrowserTitle("Sign in with passkey", bundleID: safari))
        #expect(OnboardInteractionMonitor.isBlockedBrowserTitle("Unlock your vault", bundleID: safari))
        #expect(!OnboardInteractionMonitor.isBlockedBrowserTitle("RFC 0042: Brief objects", bundleID: safari))

        // Multi-window shared targets catch secondary auth/private dialogs even when another app is frontmost.
        let design = AppIdentity(name: "Design", bundleID: "example.design")
        #expect(OnboardInteractionMonitor.checkSecondaryWindowTitles(["Main Canvas", "Unlock your vault"], app: design) == .blocked(.excludedApp, app: "Design"))
        #expect(OnboardInteractionMonitor.checkSecondaryWindowTitles(["Main Canvas", "Sign in with passkey"], app: design) == .blocked(.excludedApp, app: "Design"))
        #expect(OnboardInteractionMonitor.checkSecondaryWindowTitles(["Main Canvas", nil], app: design) == .open)
        let safariApp = AppIdentity(name: "Safari", bundleID: safari)
        #expect(OnboardInteractionMonitor.checkSecondaryWindowTitles(["RFC 0042", nil], app: safariApp) == .blocked(.privateWindow, app: "Safari"))
        #expect(OnboardInteractionMonitor.checkSecondaryWindowTitles(["RFC 0042", ""], app: safariApp) == .blocked(.privateWindow, app: "Safari"))
        #expect(OnboardInteractionMonitor.checkSecondaryWindowTitles(["RFC 0042", "Sign in with passkey"], app: safariApp) == .blocked(.excludedApp, app: "Safari"))
        #expect(OnboardInteractionMonitor.checkSecondaryWindowTitles(["RFC 0042", "Docs"], app: safariApp) == .open)
    }

    @Test func speechTimeConversionRejectsIndefiniteAndNonFiniteCMTime() {
        #expect(OnboardSpeechCapture.milliseconds(for: .indefinite) == nil)
        #expect(OnboardSpeechCapture.milliseconds(for: .invalid) == nil)
        #expect(OnboardSpeechCapture.milliseconds(for: .positiveInfinity) == nil)
        #expect(OnboardSpeechCapture.milliseconds(for: .negativeInfinity) == nil)
        #expect(OnboardSpeechCapture.milliseconds(for: CMTime(seconds: -1.0, preferredTimescale: 600)) == nil)
        #expect(OnboardSpeechCapture.milliseconds(for: CMTime(seconds: 2.345, preferredTimescale: 1000)) == 2_345)
    }
}

@Suite struct FrameEncoderTests {
    static func image(_ width: Int, _ height: Int) -> CGImage {
        let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.displayP3)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.setFillColor(CGColor(red: 0.2, green: 0.5, blue: 0.9, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        context.fill(CGRect(x: width / 4, y: height / 4, width: width / 2, height: height / 2))
        return context.makeImage()!
    }

    /// The names of a PNG's chunks, in order.
    static func chunks(_ png: Data) -> [String] {
        var names: [String] = []
        var offset = 8
        while offset + 8 <= png.count {
            let length = png[offset..<offset + 4].reduce(0) { $0 << 8 | Int($1) }
            names.append(String(decoding: png[offset + 4..<offset + 8], as: UTF8.self))
            offset += 12 + length
        }
        return names
    }

    @Test(arguments: [(3024, 1964, 1568, 1018), (1964, 3024, 1018, 1568), (1568, 980, 1568, 980), (800, 600, 800, 600), (5120, 1440, 1568, 441), (1, 1, 1, 1)])
    func aFrameIsNeverLongerThan1568AndNeverEnlarged(width: Int, height: Int, fittedWidth: Int, fittedHeight: Int) {
        let size = OnboardFrameEncoder.fittedSize(width: width, height: height)
        #expect(size.width == fittedWidth && size.height == fittedHeight)
        #expect(max(size.width, size.height) <= 1568)
    }

    @Test func theFrameIsAPNGOfTheFittedSize() throws {
        let encoded = try #require(OnboardFrameEncoder.png(Self.image(3024, 1964)))
        #expect(encoded.width == 1568 && encoded.height == 1018)
        #expect(encoded.data.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]))
        let source = try #require(CGImageSourceCreateWithData(encoded.data as CFData, nil))
        let decoded = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
        #expect(decoded.width == 1568 && decoded.height == 1018)
        // Under record.rs's limits: 8 M pixels and a 16 MiB line.
        #expect(decoded.width * decoded.height <= 8_000_000)
        #expect(OnboardWireMessage.frame(.init(tsMs: 1, png: encoded.data)).line() != nil)
    }

    /// Pixels and nothing else: no text, no time, no camera or location data.
    @Test func thePNGCarriesNoMetadata() throws {
        let img = Self.image(640, 400)
        let chunks = Self.chunks(try #require(OnboardFrameEncoder.png(img)).data)
        #expect(chunks.first == "IHDR" && chunks.last == "IEND" && chunks.contains("IDAT"))
        for chunk in ["tEXt", "zTXt", "iTXt", "tIME", "eXIf", "iCCP"] { #expect(!chunks.contains(chunk), "\(chunk) is metadata") }
        #expect(Set(chunks).isSubset(of: ["IHDR", "PLTE", "tRNS", "IDAT", "IEND"]))

        let bitmap = try #require(RedactedBitmap(img))
        defer { bitmap.scrub() }
        let fromBitmap = try #require(OnboardFrameEncoder.png(bitmap))
        #expect(fromBitmap.width == 640 && fromBitmap.height == 400)
        let bitmapChunks = Self.chunks(fromBitmap.data)
        #expect(Set(bitmapChunks).isSubset(of: ["IHDR", "PLTE", "tRNS", "IDAT", "IEND"]))
    }

    @Test func strippingKeepsThePixelsAndDropsTheRest() throws {
        func chunk(_ name: String, _ body: [UInt8] = []) -> [UInt8] {
            [0, 0, 0, UInt8(body.count)] + Array(name.utf8) + body + [0, 0, 0, 0]
        }
        let signature: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        let png = Data(signature + chunk("IHDR", [1]) + chunk("tEXt", Array("Author".utf8)) + chunk("eXIf", [9, 9]) + chunk("IDAT", [2, 3]) + chunk("tIME", [7]) + chunk("IEND") + [0xFF])
        let stripped = try #require(OnboardFrameEncoder.strip(png))
        #expect(stripped == Data(signature + chunk("IHDR", [1]) + chunk("IDAT", [2, 3]) + chunk("IEND")))
        // Not a PNG, cut short, without an end, or exceeding 4 MiB: nothing is sent.
        #expect(OnboardFrameEncoder.maxPngBytes == 4 * 1024 * 1024)
        #expect(OnboardFrameEncoder.strip(Data("not a png".utf8)) == nil)
        #expect(OnboardFrameEncoder.strip(png.prefix(30)) == nil)
        #expect(OnboardFrameEncoder.strip(Data(signature + chunk("IHDR", [1]))) == nil)
        // Oversized chunk length (> maxPngBytes) is rejected immediately without allocating.
        let hugeLen: [UInt8] = [0x01, 0x00, 0x00, 0x00] // 16 MiB
        #expect(OnboardFrameEncoder.strip(Data(signature + hugeLen + Array("IDAT".utf8) + [0, 0, 0, 0])) == nil)
        // A syntactically valid PNG exceeding 4 MiB total is rejected.
        let halfCap = (OnboardFrameEncoder.maxPngBytes / 2) + 1024
        let halfLen: [UInt8] = [
            UInt8((halfCap >> 24) & 0xFF), UInt8((halfCap >> 16) & 0xFF),
            UInt8((halfCap >> 8) & 0xFF), UInt8(halfCap & 0xFF),
        ]
        var bigChunk = Data(halfLen + Array("IDAT".utf8))
        bigChunk.append(Data(count: halfCap + 4))
        var oversized = Data(signature + chunk("IHDR", [1]))
        oversized.append(bigChunk)
        oversized.append(bigChunk)
        oversized.append(contentsOf: chunk("IEND"))
        #expect(OnboardFrameEncoder.strip(oversized) == nil)
    }
}

/// The two desktop panels: what they are to the window server, and that closing them is safe.
/// Run with NSZombieEnabled=YES, a release too many ends the test process.
@MainActor
@Suite struct OnboardPanelTests {
    static let behavior: NSWindow.CollectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]

    @Test func theEdgeGlowIsNotThereForThePointer() {
        let panel = OnboardEdgeGlowPanel()
        #expect(panel.ignoresMouseEvents)
        #expect(panel.styleMask.contains(.borderless) && panel.styleMask.contains(.nonactivatingPanel))
        #expect(panel.level == .floating)
        #expect(panel.collectionBehavior == Self.behavior)
        #expect(!panel.isReleasedWhenClosed)
        #expect(!panel.canBecomeKey && !panel.canBecomeMain)
        #expect(!panel.isOpaque && panel.backgroundColor == .clear && !panel.hasShadow && !panel.hidesOnDeactivate)
    }

    @Test func theOrbNeverActivatesFatfish() {
        let panel = OnboardHUDPanel()
        #expect(panel.styleMask.contains(.nonactivatingPanel) && panel.styleMask.contains(.borderless))
        #expect(!panel.ignoresMouseEvents)
        #expect(panel.level == .floating)
        #expect(panel.collectionBehavior == Self.behavior)
        #expect(!panel.isReleasedWhenClosed)
        // It takes the keyboard only for its own note field, and is never the main window.
        #expect(panel.canBecomeKey && panel.becomesKeyOnlyIfNeeded && !panel.canBecomeMain)
    }

    @Test func theEdgeGlowCoversTheDisplayItIsGiven() {
        let panel = OnboardEdgeGlowPanel()
        let display = NSRect(x: 0, y: 0, width: 1280, height: 800)
        panel.show(Color.clear, covering: display)
        #expect(panel.frame == display)
        #expect(panel.contentView != nil)
        panel.hide()
        #expect(panel.contentView == nil && !panel.isVisible)
    }

    @Test func theOrbKeepsItsTopRightCornerAsItGrows() {
        let panel = OnboardHUDPanel()
        let area = NSRect(x: 0, y: 0, width: 1280, height: 775)
        panel.show(Color.clear, size: NSSize(width: 56, height: 56), in: area, inset: 12)
        #expect(panel.frame == NSRect(x: 1212, y: 707, width: 56, height: 56))
        panel.place(size: NSSize(width: 364, height: 420), in: area, inset: 12)
        #expect(panel.frame.maxX == 1268 && panel.frame.maxY == 763 && panel.frame.size == NSSize(width: 364, height: 420))
        panel.hide()
    }

    /// Shown, hidden and let go, many times over: each panel is freed once, by ARC alone.
    @Test func closingAPanelReleasesItOnce() {
        for _ in 0..<20 {
            weak var edge: OnboardEdgeGlowPanel?
            weak var orb: OnboardHUDPanel?
            autoreleasepool {
                let glow = OnboardEdgeGlowPanel()
                glow.show(Text("glow"), covering: NSRect(x: 0, y: 0, width: 320, height: 200))
                glow.hide()
                // Closing twice, as a quit during teardown would.
                glow.hide()
                edge = glow
                let hud = OnboardHUDPanel()
                hud.show(Text("orb"), size: NSSize(width: 56, height: 56), in: NSRect(x: 0, y: 0, width: 320, height: 200), inset: 8)
                hud.hide()
                orb = hud
            }
            #expect(edge == nil && orb == nil)
        }
    }
}
