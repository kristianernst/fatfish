import AppKit
import ApplicationServices
import CoreGraphics
import Darwin
import FatfishCore
import Foundation
import ScreenCaptureKit

/// The front window, read through Accessibility (and optionally ScreenCaptureKit when `Pictures`
/// is enabled and Screen Recording is allowed) and stored with `fatfish capture`.
///
/// Enforces Layer-1 exclusions and window consent BEFORE touching Accessibility or ScreenCaptureKit,
/// fails closed (capturing NEITHER text NOR pixels) whenever any secure text field is present or
/// focused or a window/app is excluded, caps total collected bytes and walk wall-clock time, strips
/// image metadata, zeroizes transient image/JSON buffers, and uses typed `JSONEncoder` (never `try!`).
public enum WindowCaptureBridge {
    public static let maxAxNodes = 20_000
    /// The most of one value that is sent: the end of a long text, where a terminal's news is.
    static let maxValueCharacters = 1_000_000
    /// Total collected UTF-8 text budget per walk (safely below `fatfish`'s 8 MiB `MAX_INPUT_BYTES`).
    static let maxTotalTextBytes = 4 * 1024 * 1024
    /// Maximum JSON payload sent to `fatfish capture --image --json` (matches Rust `MAX_IMAGE_INPUT_BYTES`).
    static let maxImageInputBytes = 16 * 1024 * 1024
    /// Overall wall-clock deadline for one AX tree walk.
    static let maxWalkDuration: Duration = .seconds(5)
    /// Pure non-text structural/chrome AX roles whose `kAXValueAttribute` carries no document text.
    /// Skipping the second synchronous AX IPC round-trip on these roles avoids thousands of Mach calls
    /// while still walking all of their children and enforcing `AXHelper.isSecure` on every node first.
    private static let nonTextContainerRoles: Set<String> = [
        "AXWindow",
        "AXApplication",
        "AXToolbar",
        "AXMenuBar",
        "AXMenu",
        "AXScrollBar",
        "AXTabGroup",
        "AXScrollArea",
        "AXSplitGroup",
        "AXSplitter",
        "AXImage",
        "AXTable",
        "AXColumn",
        "AXWebArea",
        "AXSheet",
        "AXDrawer",
        "AXPopover",
    ]

    /// Returns whether `walkWindow` should issue the secondary `kAXValueAttribute` AX IPC read for a
    /// node with `role` (always called AFTER `AXHelper.isSecure` has already passed).
    /// Skips only pure non-text container/chrome roles (and defense-in-depth `AXSecureTextField`);
    /// reads all text, input, static text, link, heading, button, cell, row, group, and unknown/nil roles.
    package static func shouldReadValue(role: String?) -> Bool {
        guard let role else { return true }
        if role == "AXSecureTextField" { return false }
        return !nonTextContainerRoles.contains(role)
    }

    package enum Refusal: Error, Equatable, Sendable {
        case noWindow, secureFieldFocused, secureFieldPresent, excludedApp, privateWindow, tooLarge, serializationFailed
    }

    package struct CapturedNode: Encodable, Sendable {
        package let depth: Int
        package let role: String?
        package let subrole: String?
        package let title: String?
        package let description: String?
        package let value: String?
        package let url: String?
        package let selected: Bool?
        package let focused: Bool?

        package init(
            depth: Int,
            role: String? = nil,
            subrole: String? = nil,
            title: String? = nil,
            description: String? = nil,
            value: String? = nil,
            url: String? = nil,
            selected: Bool? = nil,
            focused: Bool? = nil
        ) {
            self.depth = depth
            self.role = role
            self.subrole = subrole
            self.title = title
            self.description = description
            self.value = value
            self.url = url
            self.selected = selected
            self.focused = focused
        }
    }

    package struct CaptureRectPayload: Encodable, Equatable, Sendable {
        package let x: UInt32
        package let y: UInt32
        package let width: UInt32
        package let height: UInt32

        package init(x: UInt32, y: UInt32, width: UInt32, height: UInt32) {
            self.x = x
            self.y = y
            self.width = width
            self.height = height
        }
    }

    /// Wire shape matching Rust `CaptureImageJson` in `src/appshot/mod.rs`.
    package struct CaptureImagePayload: Encodable, Equatable, Sendable {
        package let mimeType: String
        package let dataBase64: String
        package let width: UInt32
        package let height: UInt32
        package let originalWidth: UInt32
        package let originalHeight: UInt32
        package let pixelsPerUnit: Double
        package let secureRects: [CaptureRectPayload]
        package let opaqueMasksInStoredPixels: [CaptureRectPayload]
        package let tiledDhashBase64: String?

        enum CodingKeys: String, CodingKey {
            case mimeType = "mime_type"
            case dataBase64 = "data_base64"
            case width, height
            case originalWidth = "original_width"
            case originalHeight = "original_height"
            case pixelsPerUnit = "pixels_per_unit"
            case secureRects = "secure_rects"
            case opaqueMasksInStoredPixels = "opaque_masks_in_stored_pixels"
            case tiledDhashBase64 = "tiled_dhash_base64"
        }

        package init(
            mimeType: String,
            dataBase64: String,
            width: UInt32,
            height: UInt32,
            originalWidth: UInt32,
            originalHeight: UInt32,
            pixelsPerUnit: Double,
            secureRects: [CaptureRectPayload] = [],
            opaqueMasksInStoredPixels: [CaptureRectPayload] = [],
            tiledDhashBase64: String? = nil
        ) {
            self.mimeType = mimeType
            self.dataBase64 = dataBase64
            self.width = width
            self.height = height
            self.originalWidth = originalWidth
            self.originalHeight = originalHeight
            self.pixelsPerUnit = pixelsPerUnit
            self.secureRects = secureRects
            self.opaqueMasksInStoredPixels = opaqueMasksInStoredPixels
            self.tiledDhashBase64 = tiledDhashBase64
        }
    }

    private struct CapturedWindowPayload: Encodable {
        let v: Int
        let app: String
        let bundle: String
        let windowTitle: String?
        let nodes: [CapturedNode]
        let image: CaptureImagePayload?
        let ocr: OCRResult?

        enum CodingKeys: String, CodingKey {
            case v, app, bundle
            case windowTitle = "window_title"
            case nodes, image, ocr
        }
    }

    private struct WalkResult: Sendable {
        let title: String
        let frame: CGRect?
        let nodes: [CapturedNode]
    }

    struct CapturedBitmap: Sendable {
        let pngData: ScrubbedData
        let width: Int
        let height: Int
        let originalWidth: Int
        let originalHeight: Int
        let pixelsPerUnit: Double
        let tiledDhashBase64: String?
        let ocr: OCRResult?

        init(
            pngData: ScrubbedData,
            width: Int,
            height: Int,
            originalWidth: Int,
            originalHeight: Int,
            pixelsPerUnit: Double,
            tiledDhashBase64: String? = nil,
            ocr: OCRResult? = nil
        ) {
            self.pngData = pngData
            self.width = width
            self.height = height
            self.originalWidth = originalWidth
            self.originalHeight = originalHeight
            self.pixelsPerUnit = pixelsPerUnit
            self.tiledDhashBase64 = tiledDhashBase64
            self.ocr = ocr
        }
    }

    private struct RawCapturedWindow: Sendable {
        let bitmap: RedactedBitmap
        let originalWidth: Int
        let originalHeight: Int
        let pixelsPerUnit: Double
    }

    private enum ScreenshotOutcome: Sendable {
        case captured(RawCapturedWindow)
        case unavailable
        case refused(Refusal)
    }

    package enum ImageStageOutcome: Sendable {
        /// Encoded `CaptureJson` v1 payload ready to send (caller scrubs `Data` after send).
        case sendPayload(Data)
        /// Fail-closed fallback: drop image pixels and OCR, send text-only capture instead.
        case fallbackTextOnly
        /// Privacy refusal before or after OCR: drop both text and pixels cleanly.
        case refused(Refusal)
    }

    package struct WindowCandidate: Sendable {
        package let frame: CGRect
        package let title: String?

        package init(frame: CGRect, title: String?) {
            self.frame = frame
            self.title = title
        }
    }

    /// Lightweight front-window identity peek used by opt-in smart auto-capture to evaluate
    /// `AutoCapturePolicy` cooldowns and exclusions BEFORE walking Accessibility or taking pixels.
    /// Never touches Accessibility for excluded apps or fatfish itself, and never sets `AXManualAccessibility`.
    @MainActor
    public static func peekFrontWindowCandidate() async -> AutoCaptureCandidate? {
        guard let front = NSWorkspace.shared.frontmostApplication,
            front.processIdentifier != getpid()
        else { return nil }
        let bundleID = front.bundleIdentifier
        let appName = front.localizedName ?? ""
        if WindowExclusion.isExcludedApp(bundleID: bundleID, appName: appName) {
            return AutoCaptureCandidate(bundleID: bundleID, appName: appName, windowTitle: "")
        }
        guard AXIsProcessTrusted() else { return nil }
        let pid = front.processIdentifier
        let title: String = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                let application = AXUIElementCreateApplication(pid)
                AXUIElementSetMessagingTimeout(application, 0.35)
                let window = AXHelper.element(AXHelper.attribute(application, kAXFocusedWindowAttribute))
                    ?? AXHelper.element(AXHelper.attribute(application, kAXMainWindowAttribute))
                let rawTitle = window.flatMap { AXHelper.attribute($0, kAXTitleAttribute) as? String } ?? ""
                continuation.resume(returning: sanitizeText(rawTitle))
            }
        }
        return AutoCaptureCandidate(bundleID: bundleID, appName: appName, windowTitle: title)
    }

    /// Captures the window in front and says what became of it. Consent and Layer-1 exclusions are
    /// checked BEFORE touching Accessibility or ScreenCaptureKit, and permissions are read without prompting.
    @MainActor
    public static func captureFrontWindow(into client: FatfishClient, now: Date = .now) async -> AppshotPreview {
        let front = NSWorkspace.shared.frontmostApplication.flatMap { $0.processIdentifier == getpid() ? nil : $0 }
        let app = AppIdentity(name: front?.localizedName ?? "fatfish", bundleID: front?.bundleIdentifier)
        func preview(_ title: String, _ outcome: CaptureOutcome) -> AppshotPreview {
            AppshotPreview(id: UUID().uuidString, app: app, windowTitle: title, capturedAt: now, outcome: outcome)
        }
        // Layer-1 bundle denylist: never touch AXUIElement, AXManualAccessibility, or ScreenCaptureKit on excluded apps.
        if front != nil, WindowExclusion.isExcludedApp(bundleID: app.bundleID, appName: app.name) {
            return preview("", .excludedApp(name: app.name))
        }
        // Consent gate: never walk Accessibility or ScreenCaptureKit when window capture is off or paused.
        let imagesEnabled: Bool
        do {
            let status = try await client.status()
            let windowStatus = status.source(.window)
            switch windowStatus.state {
            case .off: return preview("", .captureOff)
            case .paused: return preview("", .capturePaused)
            default: imagesEnabled = windowStatus.imagesEnabled
            }
        } catch {
            return preview("", CaptureOutcome(error: error))
        }
        guard AXIsProcessTrusted() else { return preview("", .permissionNeeded) }
        guard let pid = front?.processIdentifier else {
            return preview("", .failed("Bring the window you want to capture to the front"))
        }
        // Accessibility calls block on the other app, so they stay off the main actor and the shared pool.
        let walked: Result<WalkResult, Refusal> = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: Result { () throws(Refusal) in try walkWindow(pid: pid, app: app) })
            }
        }
        let window: WalkResult
        switch walked {
        case .success(let result): window = result
        case .failure(let refusal): return preview("", outcome(for: refusal, appName: app.name))
        }

        // Capture pixels ONLY when Pictures consent is ON and Screen Recording is already granted
        // (and after Layer-1 exclusions + secure-field checks passed).
        if imagesEnabled && CGPreflightScreenCaptureAccess() {
            let screenshot = await captureWindowBitmap(
                pid: pid,
                app: app,
                targetFrame: window.frame,
                targetTitle: window.title
            )
            switch screenshot {
            case .refused(let refusal):
                // Fail closed: privacy refusal during screenshot capture drops BOTH text and pixels.
                return preview("", outcome(for: refusal, appName: app.name))
            case .captured(let raw):
                let stage = await processCapturedBitmap(
                    raw.bitmap,
                    app: app,
                    windowTitle: window.title,
                    nodes: window.nodes,
                    originalWidth: raw.originalWidth,
                    originalHeight: raw.originalHeight,
                    pixelsPerUnit: raw.pixelsPerUnit,
                    recheckPrivacy: { await recheckWindowPrivacyAsync(pid: pid, app: app) }
                )
                switch stage {
                case .refused(let refusal):
                    return preview("", outcome(for: refusal, appName: app.name))
                case .sendPayload(var imagePayloadData):
                    defer { scrubData(&imagePayloadData) }
                    let stored = await client.captureWithImage(window: imagePayloadData, app: app.name)
                    return preview(window.title, stored)
                case .fallbackTextOnly:
                    break
                }
            case .unavailable:
                // Transient ScreenCaptureKit unavailability falls back gracefully to text-only capture.
                break
            }
        }

        guard var textOnly = encodePayload(app: app, windowTitle: nil, nodes: window.nodes, image: nil) else {
            return preview("", .failed("This couldn't be saved"))
        }
        defer { scrubData(&textOnly) }
        return preview(window.title, await client.capture(window: textOnly, app: app.name))
    }

    private static func outcome(for refusal: Refusal, appName: String) -> CaptureOutcome {
        switch refusal {
        case .noWindow: .failed("There's no window in front to capture")
        case .secureFieldFocused: .failed("Not captured while a password field is focused")
        case .secureFieldPresent: .failed("Not captured: this window contains a password field")
        case .excludedApp: .excludedApp(name: appName)
        case .privateWindow: .failed("Private windows are never captured")
        case .tooLarge: .failed("This window is too large to capture")
        case .serializationFailed: .failed("This couldn't be saved")
        }
    }

    /// Selects the front window matching `targetFrame` and/or `targetTitle` among on-screen
    /// layer-0 windows for a single PID (ordered front-to-back).
    /// Fails closed (`nil`, falling back to text-only capture) whenever a non-nil `targetFrame` or
    /// non-empty `targetTitle` was supplied and no candidate matched, so a different window whose
    /// AX tree was never checked for password fields is never screenshotted.
    package static func selectWindowIndex(
        candidates: [WindowCandidate],
        targetFrame: CGRect?,
        targetTitle: String
    ) -> Int? {
        guard !candidates.isEmpty else { return nil }
        let cleanTarget = targetTitle.trimmingCharacters(in: .whitespacesAndNewlines)

        func framesMatch(_ a: CGRect, _ b: CGRect, tolerance: CGFloat) -> Bool {
            abs(a.minX - b.minX) <= tolerance
                && abs(a.minY - b.minY) <= tolerance
                && abs(a.width - b.width) <= tolerance
                && abs(a.height - b.height) <= tolerance
        }

        func titleMatches(_ candidateTitle: String?) -> Bool {
            guard !cleanTarget.isEmpty,
                let raw = candidateTitle?.trimmingCharacters(in: .whitespacesAndNewlines),
                !raw.isEmpty
            else { return false }
            return raw == cleanTarget
        }

        if let targetFrame {
            if let exact = candidates.firstIndex(where: { framesMatch($0.frame, targetFrame, tolerance: 4) && titleMatches($0.title) }) {
                return exact
            }
            if let byFrame = candidates.firstIndex(where: { framesMatch($0.frame, targetFrame, tolerance: 8) }) {
                return byFrame
            }
        }
        if !cleanTarget.isEmpty, let byTitle = candidates.firstIndex(where: { titleMatches($0.title) }) {
            return byTitle
        }
        guard targetFrame == nil && cleanTarget.isEmpty else { return nil }
        return 0
    }

    /// Executes Steps 4-7 on ONE canonical `RedactedBitmap`:
    /// 1. Pre-OCR secure-field & private-title re-check (aborts both text and pixels if hit).
    /// 2. Vision OCR on the exact `RedactedBitmap`.
    /// 3. Post-OCR secure-field & private-title re-check (closes the OCR race window).
    /// 4. Fail-closed on OCR failure/timeout: falls back to text-only with zero pixels sent.
    /// 5. Computes `TiledDhash` and stripped PNG from that exact same `RedactedBitmap` and
    ///    encodes `CaptureJson` v1 with additive `ocr` and `image.tiled_dhash_base64`.
    package static func processCapturedBitmap(
        _ bitmap: RedactedBitmap,
        app: AppIdentity,
        windowTitle: String,
        nodes: [CapturedNode],
        originalWidth: Int,
        originalHeight: Int,
        pixelsPerUnit: Double,
        recheckPrivacy: @Sendable () async -> Refusal?,
        recognizeOCR: @Sendable (RedactedBitmap) async -> OCRResult = { await VisionOCR.recognizeAsync(bitmap: $0) }
    ) async -> ImageStageOutcome {
        defer { bitmap.scrub() }

        if let refusal = await recheckPrivacy() {
            return .refused(refusal)
        }

        let ocr = await recognizeOCR(bitmap)

        if let refusal = await recheckPrivacy() {
            return .refused(refusal)
        }

        guard ocr.status == .ok else {
            return .fallbackTextOnly
        }

        let tiledDhashBase64 = TiledDhash.from(bitmap)?.base64String
        guard let encoded = StrippedPNGEncoder.scrubbedPNG(bitmap) else {
            return .fallbackTextOnly
        }

        let captured = CapturedBitmap(
            pngData: encoded.data,
            width: encoded.width,
            height: encoded.height,
            originalWidth: originalWidth,
            originalHeight: originalHeight,
            pixelsPerUnit: pixelsPerUnit,
            tiledDhashBase64: tiledDhashBase64,
            ocr: ocr
        )
        guard var payload = encodePayloadWithBitmap(
            app: app,
            windowTitle: windowTitle,
            nodes: nodes,
            bitmap: captured
        ) else {
            return .fallbackTextOnly
        }
        guard payload.count <= maxImageInputBytes else {
            scrubData(&payload)
            return .fallbackTextOnly
        }
        return .sendPayload(payload)
    }

    /// Encodes a `CaptureJson` payload matching `src/appshot/mod.rs` and `engine::Window`.
    package static func encodePayload(
        app: AppIdentity,
        windowTitle: String?,
        nodes: [CapturedNode],
        image: CaptureImagePayload?,
        ocr: OCRResult? = nil
    ) -> Data? {
        let title = windowTitle.flatMap { raw -> String? in
            let cleaned = sanitizeText(raw)
            return cleaned.isEmpty ? nil : cleaned
        }
        let payload = CapturedWindowPayload(
            v: 1,
            app: sanitizeText(app.name),
            bundle: sanitizeText(app.bundleID ?? ""),
            windowTitle: title,
            nodes: nodes,
            image: image,
            ocr: ocr
        )
        return autoreleasepool {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.withoutEscapingSlashes]
            return try? encoder.encode(payload)
        }
    }

    /// Builds a `CaptureImagePayload` from stripped PNG bytes, scrubbing intermediate base64 buffers.
    package static func makeImagePayload(
        pngData: Data,
        width: Int,
        height: Int,
        originalWidth: Int,
        originalHeight: Int,
        pixelsPerUnit: Double,
        tiledDhashBase64: String? = nil
    ) -> CaptureImagePayload {
        var b64Data = pngData.base64EncodedData()
        defer { scrubData(&b64Data) }
        return makeImagePayload(
            base64: String(decoding: b64Data, as: UTF8.self),
            width: width,
            height: height,
            originalWidth: originalWidth,
            originalHeight: originalHeight,
            pixelsPerUnit: pixelsPerUnit,
            tiledDhashBase64: tiledDhashBase64
        )
    }

    static func makeImagePayload(
        pngData: ScrubbedData,
        width: Int,
        height: Int,
        originalWidth: Int,
        originalHeight: Int,
        pixelsPerUnit: Double,
        tiledDhashBase64: String? = nil
    ) -> CaptureImagePayload {
        makeImagePayload(
            base64: pngData.base64EncodedString(),
            width: width,
            height: height,
            originalWidth: originalWidth,
            originalHeight: originalHeight,
            pixelsPerUnit: pixelsPerUnit,
            tiledDhashBase64: tiledDhashBase64
        )
    }

    private static func makeImagePayload(
        base64: String,
        width: Int,
        height: Int,
        originalWidth: Int,
        originalHeight: Int,
        pixelsPerUnit: Double,
        tiledDhashBase64: String? = nil
    ) -> CaptureImagePayload {
        let safeScale = (pixelsPerUnit.isFinite && pixelsPerUnit > 0 && pixelsPerUnit <= 16) ? pixelsPerUnit : 1.0
        let safeWidth = UInt32(max(1, width))
        let safeHeight = UInt32(max(1, height))
        let safeOrigWidth = UInt32(max(originalWidth, width, 1))
        let safeOrigHeight = UInt32(max(originalHeight, height, 1))
        return CaptureImagePayload(
            mimeType: "image/png",
            dataBase64: base64,
            width: safeWidth,
            height: safeHeight,
            originalWidth: safeOrigWidth,
            originalHeight: safeOrigHeight,
            pixelsPerUnit: safeScale,
            secureRects: [],
            opaqueMasksInStoredPixels: [],
            tiledDhashBase64: tiledDhashBase64
        )
    }

    static func encodePayloadWithBitmap(
        app: AppIdentity,
        windowTitle: String,
        nodes: [CapturedNode],
        bitmap: CapturedBitmap
    ) -> Data? {
        defer { bitmap.pngData.scrub() }
        let image = makeImagePayload(
            pngData: bitmap.pngData,
            width: bitmap.width,
            height: bitmap.height,
            originalWidth: bitmap.originalWidth,
            originalHeight: bitmap.originalHeight,
            pixelsPerUnit: bitmap.pixelsPerUnit,
            tiledDhashBase64: bitmap.tiledDhashBase64
        )
        return encodePayload(app: app, windowTitle: windowTitle, nodes: nodes, image: image, ocr: bitmap.ocr)
    }

    /// Captures only the single matched front window via an inclusion `SCContentFilter` and builds
    /// ONE canonical sRGB `RedactedBitmap` (`<= 1568 px` long edge) shared by PNG encode, Vision
    /// OCR, and `TiledDhash`.
    private static func captureWindowBitmap(
        pid: pid_t,
        app: AppIdentity,
        targetFrame: CGRect?,
        targetTitle: String
    ) async -> ScreenshotOutcome {
        do {
            let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
            let windows = content.windows.filter { $0.owningApplication?.processID == pid && $0.windowLayer == 0 }
            let candidates = windows.map { WindowCandidate(frame: $0.frame, title: $0.title) }
            guard let index = selectWindowIndex(candidates: candidates, targetFrame: targetFrame, targetTitle: targetTitle) else {
                return .unavailable
            }
            let matched = windows[index]

            // Defense-in-depth Layer-1 check against the live SCWindow's owning app and title.
            let ownerBundle = matched.owningApplication?.bundleIdentifier ?? app.bundleID
            let ownerName = matched.owningApplication?.applicationName ?? app.name
            if WindowExclusion.isExcludedApp(bundleID: ownerBundle, appName: ownerName) {
                return .refused(.excludedApp)
            }
            if let scTitle = matched.title,
                let reason = WindowExclusion.checkWindowTitle(scTitle, bundleID: ownerBundle, appName: ownerName)
            {
                return .refused(reason == .privateWindow ? .privateWindow : .excludedApp)
            }

            let filter = SCContentFilter(desktopIndependentWindow: matched)
            let scale = Double(filter.pointPixelScale)
            let safeScale = (scale.isFinite && scale > 0 && scale <= 16) ? scale : 1.0
            let rect = filter.contentRect
            guard rect.width > 0, rect.height > 0 else { return .unavailable }
            let originalWidth = max(1, Int((rect.width * safeScale).rounded()))
            let originalHeight = max(1, Int((rect.height * safeScale).rounded()))
            let fitted = StrippedPNGEncoder.fittedSize(width: originalWidth, height: originalHeight)

            let configuration = SCStreamConfiguration()
            configuration.width = fitted.width
            configuration.height = fitted.height
            configuration.scalesToFit = true
            configuration.showsCursor = false
            configuration.capturesAudio = false

            let cgImage = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration)
            guard let redactedBitmap = autoreleasepool(invoking: { RedactedBitmap(cgImage) }) else {
                return .unavailable
            }
            return .captured(RawCapturedWindow(
                bitmap: redactedBitmap,
                originalWidth: originalWidth,
                originalHeight: originalHeight,
                pixelsPerUnit: safeScale
            ))
        } catch {
            return .unavailable
        }
    }

    private static func recheckWindowPrivacyAsync(pid: pid_t, app: AppIdentity) async -> Refusal? {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: recheckWindowPrivacy(pid: pid, app: app))
            }
        }
    }

    /// Re-checks live Accessibility focus, window title, and attached sheets for any secure field,
    /// private/incognito browsing marker, or excluded auth prompt.
    private static func recheckWindowPrivacy(pid: pid_t, app: AppIdentity) -> Refusal? {
        if WindowExclusion.isExcludedApp(bundleID: app.bundleID, appName: app.name) {
            return .excludedApp
        }
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 0.5)
        if let focused = AXHelper.element(AXHelper.attribute(application, kAXFocusedUIElementAttribute)),
            AXHelper.isSecure(focused)
        {
            return .secureFieldFocused
        }
        if let window = AXHelper.element(AXHelper.attribute(application, kAXFocusedWindowAttribute))
            ?? AXHelper.element(AXHelper.attribute(application, kAXMainWindowAttribute))
        {
            if let focusedInWindow = AXHelper.element(AXHelper.attribute(window, kAXFocusedUIElementAttribute)),
                AXHelper.isSecure(focusedInWindow)
            {
                return .secureFieldFocused
            }
            let liveTitle = sanitizeText(AXHelper.attribute(window, kAXTitleAttribute) as? String ?? "")
            if let reason = WindowExclusion.checkWindowTitle(liveTitle, bundleID: app.bundleID, appName: app.name) {
                return reason == .privateWindow ? .privateWindow : .excludedApp
            }
            if let children = AXHelper.attribute(window, kAXChildrenAttribute) as? [AnyObject] {
                for child in children.compactMap(AXHelper.element) {
                    if AXHelper.attribute(child, kAXRoleAttribute) as? String == "AXSheet" {
                        let sheetTitle = sanitizeText(AXHelper.attribute(child, kAXTitleAttribute) as? String ?? "")
                        if let reason = WindowExclusion.checkWindowTitle(sheetTitle, bundleID: app.bundleID, appName: app.name) {
                            return reason == .privateWindow ? .privateWindow : .excludedApp
                        }
                    }
                }
            }
        }
        return nil
    }

    /// The focused window of `pid` as `fatfish capture` reads it: `{"v":1,"app":…,"bundle":…,"nodes":[…]}`,
    /// the nodes in document order and flat, each with its depth, which keeps a deep page under
    /// JSON's nesting limits.
    static func tree(pid: pid_t, app: AppIdentity) throws(Refusal) -> (title: String, tree: Data) {
        let walked = try walkWindow(pid: pid, app: app)
        guard let data = encodePayload(app: app, windowTitle: nil, nodes: walked.nodes, image: nil) else {
            throw .serializationFailed
        }
        return (walked.title, data)
    }

    private static func walkWindow(pid: pid_t, app: AppIdentity) throws(Refusal) -> WalkResult {
        if WindowExclusion.isExcludedApp(bundleID: app.bundleID, appName: app.name) {
            throw .excludedApp
        }
        let deadline = ContinuousClock.now + maxWalkDuration
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 1)
        // Chromium and Electron build their web accessibility tree only when a client asks.
        AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, true as CFTypeRef)
        let focused = AXHelper.element(AXHelper.attribute(application, kAXFocusedUIElementAttribute))
        // A password is being typed: nothing of this window is read.
        if let focused, AXHelper.isSecure(focused) {
            throw .secureFieldFocused
        }
        guard let window = AXHelper.element(AXHelper.attribute(application, kAXFocusedWindowAttribute))
            ?? AXHelper.element(AXHelper.attribute(application, kAXMainWindowAttribute))
        else { throw .noWindow }

        // Check window title for private/incognito browsing or OS auth prompts BEFORE walking children.
        let windowTitle = sanitizeText(AXHelper.attribute(window, kAXTitleAttribute) as? String ?? "")
        if let reason = WindowExclusion.checkWindowTitle(windowTitle, bundleID: app.bundleID, appName: app.name) {
            switch reason {
            case .privateWindow: throw .privateWindow
            case .excludedApp: throw .excludedApp
            }
        }

        let windowFrame = axWindowFrame(window)

        // One round trip per node for everything but the value, which is asked for only once the
        // node is known not to be a secure field.
        let names = [
            kAXRoleAttribute, kAXSubroleAttribute, kAXTitleAttribute, kAXDescriptionAttribute, kAXURLAttribute,
            kAXSelectedAttribute, kAXChildrenAttribute,
        ] as CFArray

        func performWalk() throws(Refusal) -> [CapturedNode] {
            var nodes: [CapturedNode] = []
            var totalTextBytes = 0
            var stack = [(window, 0)]
            while let (node, depth) = stack.popLast() {
                // What was left unread could hold the very thing that should stop a capture.
                guard nodes.count < maxAxNodes, ContinuousClock.now < deadline else { throw .tooLarge }
                var raw: CFArray?
                let read = AXUIElementCopyMultipleAttributeValues(node, names, AXCopyMultipleAttributeOptions(rawValue: 0), &raw)
                let values = read == .success ? raw as? [AnyObject] : nil
                let isFocused = focused.map { CFEqual($0, node) } == true
                if let values, values.count == 7 {
                    // Fail closed on any secure text field anywhere in the window: capture NEITHER text NOR pixels.
                    if AXHelper.isSecure(role: values[0], subrole: values[1]) {
                        throw isFocused ? .secureFieldFocused : .secureFieldPresent
                    }
                    let role = (values[0] as? String).flatMap { $0.isEmpty ? nil : sanitizeText($0) }
                    let subrole = (values[1] as? String).flatMap { $0.isEmpty ? nil : sanitizeText($0) }
                    let title = (values[2] as? String).flatMap { $0.isEmpty ? nil : sanitizeText($0) }
                    let desc = (values[3] as? String).flatMap { $0.isEmpty ? nil : sanitizeText($0) }
                    let value: String? = if shouldReadValue(role: role) {
                        (AXHelper.attribute(node, kAXValueAttribute) as? String).flatMap { rawValue in
                            rawValue.isEmpty ? nil : sanitizeText(String(rawValue.suffix(maxValueCharacters)))
                        }
                    } else {
                        nil
                    }
                    let url = (values[4] as? URL).map { sanitizeText($0.absoluteString) }
                    let selected = (values[5] as? Bool == true) ? true : nil

                    for piece in [title, desc, value, url] {
                        if let piece {
                            totalTextBytes += piece.utf8.count
                            if totalTextBytes > maxTotalTextBytes { throw .tooLarge }
                        }
                    }
                    nodes.append(CapturedNode(
                        depth: depth, role: role, subrole: subrole,
                        title: title, description: desc, value: value, url: url,
                        selected: selected, focused: isFocused ? true : nil
                    ))
                    stack += (values[6] as? [AnyObject] ?? []).compactMap(AXHelper.element).reversed().map { ($0, depth + 1) }
                } else {
                    nodes.append(CapturedNode(
                        depth: depth, role: nil, subrole: nil,
                        title: nil, description: nil, value: nil, url: nil, selected: nil,
                        focused: isFocused ? true : nil
                    ))
                }
            }
            return nodes
        }

        var nodes = try performWalk()
        // Chromium/Electron/CEF apps hydrate their web AX tree asynchronously right after
        // `AXManualAccessibility = true`. If the first pass only sees a bare window shell,
        // wait briefly once and re-walk so first-touch captures include full page content.
        if nodes.count <= 3, ContinuousClock.now + .milliseconds(500) < deadline {
            Thread.sleep(forTimeInterval: 0.06)
            if let liveFocused = AXHelper.element(AXHelper.attribute(application, kAXFocusedUIElementAttribute)),
                AXHelper.isSecure(liveFocused)
            {
                throw .secureFieldFocused
            }
            let retryNodes = try performWalk()
            if retryNodes.count > nodes.count {
                nodes = retryNodes
            }
        }
        return WalkResult(title: windowTitle, frame: windowFrame, nodes: nodes)
    }

    private static func axWindowFrame(_ window: AXUIElement) -> CGRect? {
        guard let posObj = AXHelper.attribute(window, kAXPositionAttribute),
            CFGetTypeID(posObj) == AXValueGetTypeID(),
            let sizeObj = AXHelper.attribute(window, kAXSizeAttribute),
            CFGetTypeID(sizeObj) == AXValueGetTypeID()
        else { return nil }
        var origin = CGPoint.zero
        var size = CGSize.zero
        let posVal = unsafeDowncast(posObj, to: AXValue.self)
        let sizeVal = unsafeDowncast(sizeObj, to: AXValue.self)
        guard AXValueGetValue(posVal, .cgPoint, &origin),
            AXValueGetValue(sizeVal, .cgSize, &size),
            size.width > 0, size.height > 0
        else { return nil }
        return CGRect(origin: origin, size: size)
    }

    private static func sanitizeText(_ text: String) -> String {
        String(decoding: text.utf8, as: UTF8.self)
    }
}
