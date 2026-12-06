import AppKit
import ApplicationServices
import CoreGraphics
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers
import Vision

/// Single-frame macOS appshot capture & selective Vision OCR bridge (FAT-29).
///
/// Privacy order enforced before any bytes leave memory:
/// 1. Pre-capture bundle, auth-prompt & private-window denylist -> abort before ScreenCaptureKit.
/// 2. Extract `AXSecureTextField` global bounds (position + size only; NEVER read `kAXValueAttribute`),
///    including upfront focused-element inspection, failing closed if the AX tree hits the safety cap.
/// 3. Capture single frame via `SCScreenshotManager.captureImage` (`desktopIndependentWindow`),
///    matched by `frameDistance` against `AXWindow`, scaled via `filter.pointPixelScale` to <= 1568 px
///    long edge in sRGB with `showsCursor = false`.
/// 4. Paint solid `#080808` (+4 px padded, clamped) onto secure rects BEFORE OCR, dHash, and encoding.
/// 5. Compute the 128-byte 4x4 tiled dHash directly on the redacted sRGB bitmap.
/// 6. Run selective `VNRecognizeTextRequest` (`.fast`) ONLY on the redacted `CGImage` when
///    AX text < 256 bytes or the app is canvas-heavy.
/// 7. Encode metadata-stripped WebP Q=75 (<= 1 MiB) or opaque RGB8 stripped PNG fallback (<= 4 MiB).
enum AppshotCapture {
    static let maxLongEdge = 1568
    static let maxWebpBytes = 1_048_576
    static let maxPngBytes = 4_194_304
    static let redactPadPx = 4
    static let maxOpaqueMasks = 128
    static let maxAxNodes = 20_000
    static let selectiveOcrAxThreshold = 256

    struct PixelRect {
        let x: Int
        let y: Int
        let width: Int
        let height: Int

        var json: [String: Int] {
            ["x": x, "y": y, "width": width, "height": height]
        }
    }

    private static let excludedExactBundles: Set<String> = [
        "com.apple.passwords",
        "com.apple.keychainaccess",
        "com.apple.securityagent",
        "com.apple.loginwindow",
        "com.apple.coreautha",
        "com.apple.authorizationhost",
        "com.apple.passbook",
        "com.apple.wallet",
        "org.torproject.torbrowser",
        "sh.fatfish.inspector",
    ]

    private static let excludedBundlePrefixes = [
        "com.1password",
        "com.agilebits",
        "com.bitwarden",
        "org.keepassxc",
        "com.apple.localauthentication",
        "com.apple.authkit",
        "com.apple.authenticationservices",
        "com.apple.security.",
        "com.apple.coreauthui",
        "com.apple.systempreferences.security",
        "com.dashlane",
        "com.lastpass",
        "com.nordpass",
        "com.protonpass",
        "me.proton.pass",
        "com.enpass",
        "com.roboform",
        "com.keepersecurity",
        "com.authy",
        "com.yubico",
        "com.bank",
        "com.chase",
        "com.wellsfargo",
        "com.bankofamerica",
        "com.citibank",
        "com.schwab",
        "com.fidelity",
        "com.vanguard",
        "com.revolut",
        "com.wise",
        "com.stripe.dashboard",
        "com.coinbase",
        "com.ledger",
        "com.trezor",
    ]

    private static let excludedBundleSegments: Set<String> = [
        "bank",
        "banking",
        "1password",
        "bitwarden",
        "keepassxc",
        "keychainaccess",
    ]

    private static let browserBundlePrefixes = [
        "com.apple.safari",
        "com.google.chrome",
        "org.chromium",
        "com.brave.browser",
        "com.microsoft.edgemac",
        "org.mozilla.firefox",
        "company.thebrowser.browser",
        "com.operasoftware",
        "com.vivaldi",
        "com.kagi.kagimacos",
        "app.zen-browser",
    ]

    private static let authPromptPhrases = [
        "wants to use your confidential information",
        "touch id or enter password",
        "enter your password to allow",
        "unlock keychain",
        "unlock your vault",
        "sign in with passkey",
        "authentication required",
    ]

    private static let explicitPrivateWindowMarkers = [
        "private browsing",
        "private window",
        "private tab",
        "(incognito)",
        "(inprivate)",
        "[inprivate]",
        "- incognito",
        "— incognito",
        "- inprivate",
        "— inprivate",
        "- private browsing",
        "— private browsing",
        "navigation privée",
        "navegación privada",
        "privates surfen",
        "modo incógnito",
    ]

    private static let canvasHeavyBundlePrefixes = [
        "com.figma",
        "com.apple.preview",
        "com.apple.iphonesimulator",
        "com.apple.terminal",
        "com.googlecode.iterm2",
        "dev.warp",
        "net.kovidgoyal.kitty",
        "com.mitchellh.ghostty",
        "io.alacritty",
        "com.github.wez.wezterm",
        "com.bohemiancoding.sketch",
        "com.adobe",
        "com.blenderfoundation",
        "com.miro",
        "com.excalidraw",
    ]

    static func isExcludedBundle(_ bundleId: String) -> Bool {
        let lower = bundleId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.isEmpty { return false }
        if excludedExactBundles.contains(lower) { return true }
        if excludedBundlePrefixes.contains(where: { prefix in
            prefix.hasSuffix(".") ? lower.hasPrefix(prefix) : (lower == prefix || lower.hasPrefix(prefix + "."))
        }) {
            return true
        }
        return lower.split(separator: ".").contains { excludedBundleSegments.contains(String($0)) }
    }

    static func isBrowserBundle(_ bundleId: String) -> Bool {
        let lower = bundleId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.isEmpty { return false }
        return browserBundlePrefixes.contains { prefix in
            prefix.hasSuffix(".") ? lower.hasPrefix(prefix) : (lower == prefix || lower.hasPrefix(prefix + "."))
        }
    }

    static func isAuthPromptTitle(_ title: String) -> Bool {
        let lower = title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.isEmpty { return false }
        return authPromptPhrases.contains { lower.contains($0) }
    }

    static func isPrivateBrowserWindow(bundleId: String, title: String) -> Bool {
        let lower = title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.isEmpty { return false }
        if explicitPrivateWindowMarkers.contains(where: { lower.contains($0) }) {
            return true
        }
        guard isBrowserBundle(bundleId) else { return false }
        return lower.contains("incognito")
            || lower.contains("incógnito")
            || lower.contains("inkognito")
            || lower.contains("inprivate")
            || lower.hasSuffix("— private")
            || lower.hasSuffix("- private")
            || lower.hasSuffix("(private)")
            || lower == "private"
    }

    static func shouldRunVisionOCR(bundleId: String, axTextByteCount: Int) -> Bool {
        if axTextByteCount < selectiveOcrAxThreshold { return true }
        let lower = bundleId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return canvasHeavyBundlePrefixes.contains { prefix in
            prefix.hasSuffix(".") ? lower.hasPrefix(prefix) : (lower == prefix || lower.hasPrefix(prefix + "."))
        }
    }

    /// Captures the frontmost window's AX tree + redacted single-frame WebP/PNG + selective OCR
    /// and returns a JSON payload for `fatfish capture --image`.
    static func captureFrontWindowPayload() -> Data? {
        guard let front = NSWorkspace.shared.frontmostApplication,
            front.bundleIdentifier != Bundle.main.bundleIdentifier
        else { return nil }
        let bundleId = front.bundleIdentifier ?? ""
        if isExcludedBundle(bundleId) { return nil }

        let appElement = AXUIElementCreateApplication(front.processIdentifier)
        AXUIElementSetMessagingTimeout(appElement, 1)
        AXUIElementSetAttributeValue(appElement, "AXManualAccessibility" as CFString, kCFBooleanTrue)
        guard let windowElement = asAXElement(axAttribute(appElement, kAXFocusedWindowAttribute)) else {
            return nil
        }
        let windowTitle = (axAttribute(windowElement, kAXTitleAttribute) as? String) ?? ""
        if isAuthPromptTitle(windowTitle) || isPrivateBrowserWindow(bundleId: bundleId, title: windowTitle) {
            return nil
        }

        let windowFrame = axRect(windowElement)
        guard let (nodes, axTextBytes, secureRectsGlobal) = collectAxTreeAndSecureRects(
            app: appElement, window: windowElement)
        else {
            // Fail closed if the AX tree exceeded the safety ceiling or a secure field had unreadable bounds.
            return nil
        }

        if !secureRectsGlobal.isEmpty && (windowFrame.isEmpty || !isFiniteRect(windowFrame)) {
            return nil
        }

        let semaphore = DispatchSemaphore(value: 0)
        let box = ShotBox()
        let pid = front.processIdentifier
        let requireExactFrame = !secureRectsGlobal.isEmpty

        Task {
            let shot = await captureSingleFrame(
                pid: pid,
                windowTitle: windowTitle,
                expectedFrame: windowFrame,
                requireExactFrame: requireExactFrame)
            box.set(shot)
            semaphore.signal()
        }
        let waited = semaphore.wait(timeout: .now() + .seconds(5))
        guard waited == .success, let shot = box.get() else { return nil }

        let rawImage = shot.image
        let storedWidth = rawImage.width
        let storedHeight = rawImage.height
        guard storedWidth > 0, storedHeight > 0,
            isFiniteRect(shot.windowFrame),
            shot.windowFrame.width > 0, shot.windowFrame.height > 0
        else { return nil }

        // Project global Quartz AXSecureTextField rects against `chosen.frame` (SCWindow.frame)
        // using floor/ceil and clamping in Double before Int conversion to prevent overflow traps.
        let scaleX = Double(storedWidth) / Double(shot.windowFrame.width)
        let scaleY = Double(storedHeight) / Double(shot.windowFrame.height)
        guard scaleX.isFinite, scaleY.isFinite, scaleX > 0, scaleY > 0 else { return nil }

        let maxW = Double(storedWidth)
        let maxH = Double(storedHeight)
        let mappedRects: [PixelRect] = secureRectsGlobal.compactMap { r in
            guard isFiniteRect(r), r.size.width > 0, r.size.height > 0 else { return nil }
            let rawX0 = floor((Double(r.minX) - Double(shot.windowFrame.minX)) * scaleX)
            let rawY0 = floor((Double(r.minY) - Double(shot.windowFrame.minY)) * scaleY)
            let rawX1 = ceil((Double(r.maxX) - Double(shot.windowFrame.minX)) * scaleX)
            let rawY1 = ceil((Double(r.maxY) - Double(shot.windowFrame.minY)) * scaleY)
            guard rawX0.isFinite, rawY0.isFinite, rawX1.isFinite, rawY1.isFinite else { return nil }
            let cx0 = max(0.0, min(maxW, rawX0))
            let cy0 = max(0.0, min(maxH, rawY0))
            let cx1 = max(0.0, min(maxW, rawX1))
            let cy1 = max(0.0, min(maxH, rawY1))
            let ix0 = Int(cx0)
            let iy0 = Int(cy0)
            let ix1 = Int(cx1)
            let iy1 = Int(cy1)
            return (ix1 > ix0 && iy1 > iy0)
                ? PixelRect(x: ix0, y: iy0, width: ix1 - ix0, height: iy1 - iy0)
                : nil
        }

        // Layer 2: Paint solid opaque `#080808` (+4 px pad, clamped) BEFORE dHash, OCR, and encoding.
        guard let (redactedImage, appliedMasks, tiledDhash) = redactPixelsAndHash(
            rawImage, secureRects: mappedRects)
        else { return nil }

        // Layer 3: Selective Vision OCR on the already-redacted CGImage only.
        let ocrText: String? = shouldRunVisionOCR(bundleId: bundleId, axTextByteCount: axTextBytes)
            ? recognizeTextFast(on: redactedImage)
            : nil

        // Encode metadata-stripped WebP Q=75 (<= 1 MiB) or stripped PNG fallback (<= 4 MiB).
        guard let (mimeType, encodedBytes) = encodeStrippedImage(redactedImage) else { return nil }

        var imageObj: [String: Any] = [
            "mime_type": mimeType,
            "data_base64": encodedBytes.base64EncodedString(),
            "original_width": max(Int(shot.originalPixels.width.rounded()), storedWidth),
            "original_height": max(Int(shot.originalPixels.height.rounded()), storedHeight),
            "pixels_per_unit": shot.pixelsPerUnit,
            "opaque_masks_in_stored_pixels": appliedMasks.map(\.json),
            "tiled_dhash_base64": tiledDhash.base64EncodedString(),
        ]
        if let ocrText, !ocrText.isEmpty {
            imageObj["ocr_used"] = true
        }
        var payload: [String: Any] = [
            "v": 1,
            "app": front.localizedName ?? (bundleId.isEmpty ? "app" : bundleId),
            "bundle": bundleId,
            "window_title": windowTitle,
            "nodes": nodes,
            "image": imageObj,
        ]
        if let ocrText, !ocrText.isEmpty {
            payload["ocr_text"] = ocrText
        }
        return try? JSONSerialization.data(withJSONObject: payload)
    }

    private struct FrameShot: @unchecked Sendable {
        let image: CGImage
        let windowFrame: CGRect
        let originalPixels: CGSize
        let pixelsPerUnit: Double
    }

    private final class ShotBox: @unchecked Sendable {
        private let lock = NSLock()
        private var value: FrameShot?

        func set(_ shot: FrameShot?) {
            lock.lock()
            value = shot
            lock.unlock()
        }

        func get() -> FrameShot? {
            lock.lock()
            defer { lock.unlock() }
            return value
        }
    }

    private static func captureSingleFrame(
        pid: pid_t,
        windowTitle: String,
        expectedFrame: CGRect,
        requireExactFrame: Bool
    ) async -> FrameShot? {
        guard let content = try? await SCShareableContent.excludingDesktopWindows(
            false, onScreenWindowsOnly: true)
        else { return nil }
        let candidates = content.windows.filter { win in
            win.owningApplication?.processID == pid
                && isFiniteRect(win.frame)
                && win.frame.width >= 32
                && win.frame.height >= 32
        }
        guard !candidates.isEmpty else { return nil }

        let hasExpected = isFiniteRect(expectedFrame) && !expectedFrame.isEmpty
        let chosen: SCWindow
        if hasExpected {
            guard let nearest = candidates.min(by: { a, b in
                let da = frameDistance(a.frame, expectedFrame)
                let db = frameDistance(b.frame, expectedFrame)
                if abs(da - db) <= 1.0 && !windowTitle.isEmpty {
                    let ta = a.title == windowTitle
                    let tb = b.title == windowTitle
                    if ta != tb { return ta }
                }
                return da < db
            }) else { return nil }
            if requireExactFrame && frameDistance(nearest.frame, expectedFrame) > 8.0 {
                return nil
            }
            chosen = nearest
        } else {
            if requireExactFrame { return nil }
            chosen = candidates.first { !windowTitle.isEmpty && $0.title == windowTitle }
                ?? candidates[0]
        }

        let filter = SCContentFilter(desktopIndependentWindow: chosen)
        let rawScale = Double(filter.pointPixelScale)
        let backingScale = (rawScale.isFinite && rawScale > 0 && rawScale <= 16.0) ? rawScale : 2.0
        let origW = max(1, Int((Double(chosen.frame.width) * backingScale).rounded()))
        let origH = max(1, Int((Double(chosen.frame.height) * backingScale).rounded()))
        let (targetW, targetH) = scaledDimensions(width: origW, height: origH, maxEdge: maxLongEdge)

        let config = SCStreamConfiguration()
        config.width = targetW
        config.height = targetH
        config.showsCursor = false
        config.scalesToFit = true
        config.capturesAudio = false
        config.colorSpaceName = CGColorSpace.sRGB

        guard let cgImage = try? await SCScreenshotManager.captureImage(
            contentFilter: filter, configuration: config)
        else { return nil }
        return FrameShot(
            image: cgImage,
            windowFrame: chosen.frame,
            originalPixels: CGSize(width: origW, height: origH),
            pixelsPerUnit: backingScale)
    }

    private static func isFiniteRect(_ r: CGRect) -> Bool {
        r.origin.x.isFinite && r.origin.y.isFinite && r.size.width.isFinite && r.size.height.isFinite
    }

    private static func frameDistance(_ a: CGRect, _ b: CGRect) -> Double {
        if b.isEmpty || !isFiniteRect(a) || !isFiniteRect(b) { return .infinity }
        return abs(Double(a.origin.x - b.origin.x))
            + abs(Double(a.origin.y - b.origin.y))
            + abs(Double(a.size.width - b.size.width))
            + abs(Double(a.size.height - b.size.height))
    }

    private static func scaledDimensions(width: Int, height: Int, maxEdge: Int) -> (Int, Int) {
        let longest = max(width, height)
        if longest <= maxEdge { return (width, height) }
        let ratio = Double(maxEdge) / Double(longest)
        let w = max(1, min(maxEdge, Int((Double(width) * ratio).rounded())))
        let h = max(1, min(maxEdge, Int((Double(height) * ratio).rounded())))
        return (w, h)
    }

    /// Paints solid `#080808` (`RGBA [8, 8, 8, 255]`) over each padded secure rect directly on
    /// an sRGB bitmap context BEFORE dHash, OCR, or encoding, and computes the 128-byte 4x4 tiled
    /// dHash directly from the redacted pixel buffer.
    private static func redactPixelsAndHash(
        _ image: CGImage,
        secureRects: [PixelRect]
    ) -> (CGImage, [PixelRect], Data)? {
        let width = image.width
        let height = image.height
        let bytesPerRow = width * 4
        let bitmapInfo = CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
        guard let srgb = CGColorSpace(name: CGColorSpace.sRGB),
            let ctx = CGContext(
                data: nil,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: bytesPerRow,
                space: srgb,
                bitmapInfo: bitmapInfo)
        else { return nil }

        ctx.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))

        var applied: [PixelRect] = []
        if !secureRects.isEmpty {
            ctx.setFillColor(red: 8.0 / 255.0, green: 8.0 / 255.0, blue: 8.0 / 255.0, alpha: 1.0)
            for rect in secureRects {
                let x0 = max(0, min(width, rect.x - redactPadPx))
                let y0 = max(0, min(height, rect.y - redactPadPx))
                let x1 = max(0, min(width, rect.x + rect.width + redactPadPx))
                let y1 = max(0, min(height, rect.y + rect.height + redactPadPx))
                guard x1 > x0, y1 > y0 else { continue }
                let mask = PixelRect(x: x0, y: y0, width: x1 - x0, height: y1 - y0)
                // CGContext origin is bottom-left; stored masks use top-left coordinates.
                let cgY = height - y1
                ctx.fill(CGRect(x: mask.x, y: cgY, width: mask.width, height: mask.height))
                appendBoundedMask(&applied, mask)
            }
        }
        guard let rawPtr = ctx.data?.assumingMemoryBound(to: UInt8.self),
            let output = ctx.makeImage()
        else { return nil }
        let dhash = computeTiledDhash(
            rgba: rawPtr, width: width, height: height, bytesPerRow: bytesPerRow)
        return (output, applied, dhash)
    }

    private static func appendBoundedMask(_ masks: inout [PixelRect], _ mask: PixelRect) {
        if masks.count < maxOpaqueMasks {
            masks.append(mask)
        } else if let last = masks.last {
            let ux0 = min(last.x, mask.x)
            let uy0 = min(last.y, mask.y)
            let ux1 = max(last.x + last.width, mask.x + mask.width)
            let uy1 = max(last.y + last.height, mask.y + mask.height)
            masks[masks.count - 1] = PixelRect(x: ux0, y: uy0, width: ux1 - ux0, height: uy1 - uy0)
        }
    }

    /// Bit-identical 4x4 tiled dHash (`[UInt64; 16]`, 128 LE bytes) matching `src/appshot/dhash.rs`.
    private static func computeTiledDhash(
        rgba: UnsafePointer<UInt8>,
        width: Int,
        height: Int,
        bytesPerRow: Int
    ) -> Data {
        let tileGrid = 4
        let sampleCols = 9
        let sampleRows = 8
        let maxCellSamples = 6
        var out = Data(capacity: 128)

        for ty in 0..<tileGrid {
            let tileY0 = ty * height / tileGrid
            let tileY1 = min(height, max(tileY0 + 1, (ty + 1) * height / tileGrid))
            let tileH = tileY1 - tileY0
            for tx in 0..<tileGrid {
                let tileX0 = tx * width / tileGrid
                let tileX1 = min(width, max(tileX0 + 1, (tx + 1) * width / tileGrid))
                let tileW = tileX1 - tileX0
                var hash: UInt64 = 0
                var bit: UInt64 = 0
                for r in 0..<sampleRows {
                    let y0 = tileY0 + r * tileH / sampleRows
                    let y1 = min(height, max(y0 + 1, tileY0 + (r + 1) * tileH / sampleRows))
                    let stepY = max(1, (y1 - y0) / maxCellSamples)
                    var rowMeans = [UInt32](repeating: 0, count: sampleCols)
                    for c in 0..<sampleCols {
                        let x0 = tileX0 + c * tileW / sampleCols
                        let x1 = min(width, max(x0 + 1, tileX0 + (c + 1) * tileW / sampleCols))
                        let stepX = max(1, (x1 - x0) / maxCellSamples)
                        var sum: UInt32 = 0
                        var count: UInt32 = 0
                        var y = y0
                        while y < y1 {
                            let rowOff = y * bytesPerRow
                            var x = x0
                            while x < x1 {
                                let off = rowOff + x * 4
                                let luma = (77 * UInt32(rgba[off])
                                    + 150 * UInt32(rgba[off + 1])
                                    + 29 * UInt32(rgba[off + 2])) >> 8
                                sum += luma
                                count += 1
                                x += stepX
                            }
                            y += stepY
                        }
                        rowMeans[c] = sum / max(1, count)
                    }
                    for c in 0..<8 {
                        if rowMeans[c] > rowMeans[c + 1] {
                            hash |= (1 as UInt64) << bit
                        }
                        bit += 1
                    }
                }
                var le = hash.littleEndian
                withUnsafeBytes(of: &le) { out.append(contentsOf: $0) }
            }
        }
        return out
    }

    /// Fast on-device Vision OCR on the already-redacted `CGImage`.
    private static func recognizeTextFast(on redactedImage: CGImage) -> String? {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .fast
        request.usesLanguageCorrection = false
        let handler = VNImageRequestHandler(cgImage: redactedImage, options: [:])
        do {
            try handler.perform([request])
        } catch {
            return nil
        }
        let lines = (request.results ?? []).compactMap { obs in
            obs.topCandidates(1).first?.string.trimmingCharacters(in: .whitespacesAndNewlines)
        }.filter { !$0.isEmpty }
        return lines.isEmpty ? nil : lines.joined(separator: "\n")
    }

    /// Encodes `image` as metadata-stripped WebP Q=75 (if supported by ImageIO) or stripped PNG (<= 4 MiB).
    private static func encodeStrippedImage(_ image: CGImage) -> (String, Data)? {
        let webpData = NSMutableData()
        if let dest = CGImageDestinationCreateWithData(
            webpData, UTType.webP.identifier as CFString, 1, nil)
        {
            let props: [CFString: Any] = [
                kCGImageDestinationLossyCompressionQuality: 0.75,
            ]
            CGImageDestinationAddImage(dest, image, props as CFDictionary)
            if CGImageDestinationFinalize(dest),
                let stripped = stripWebpMetadata(webpData as Data),
                stripped.count <= maxWebpBytes
            {
                return ("image/webp", stripped)
            }
        }
        let pngData = NSMutableData()
        if let dest = CGImageDestinationCreateWithData(
            pngData, UTType.png.identifier as CFString, 1, nil)
        {
            CGImageDestinationAddImage(dest, image, nil)
            if CGImageDestinationFinalize(dest),
                let stripped = stripPngMetadata(pngData as Data),
                stripped.count <= maxPngBytes
            {
                return ("image/png", stripped)
            }
        }
        return nil
    }

    /// Keeps only image-bearing WebP chunks (`VP8X`, `ALPH`, `VP8 `, `VP8L`), dropping
    /// `EXIF`, `XMP `, `ICCP`, `ANIM`, `ANMF`, and any unknown metadata chunks, and clears
    /// non-alpha feature flags in `VP8X`.
    static func stripWebpMetadata(_ data: Data) -> Data? {
        let bytes = [UInt8](data)
        guard bytes.count >= 12,
            bytes[0...3] == [0x52, 0x49, 0x46, 0x46], // "RIFF"
            bytes[8...11] == [0x57, 0x45, 0x42, 0x50] // "WEBP"
        else { return nil }

        let vp8xTag: [UInt8] = [0x56, 0x50, 0x38, 0x58]
        let alphTag: [UInt8] = [0x41, 0x4C, 0x50, 0x48]
        let vp8Tag: [UInt8] = [0x56, 0x50, 0x38, 0x20]
        let vp8lTag: [UInt8] = [0x56, 0x50, 0x38, 0x4C]
        let allowed: [[UInt8]] = [vp8xTag, alphTag, vp8Tag, vp8lTag]

        var kept: [([UInt8], [UInt8])] = []
        var pos = 12
        var hasAlpha = false
        while pos + 8 <= bytes.count {
            let tag = Array(bytes[pos..<(pos + 4)])
            let size = Int(bytes[pos + 4])
                | (Int(bytes[pos + 5]) << 8)
                | (Int(bytes[pos + 6]) << 16)
                | (Int(bytes[pos + 7]) << 24)
            let dataStart = pos + 8
            let dataEnd = dataStart + size
            let paddedEnd = dataEnd + (size & 1)
            guard size >= 0, dataEnd <= bytes.count, paddedEnd <= bytes.count else { return nil }
            if tag == alphTag { hasAlpha = true }
            if allowed.contains(tag) {
                var payload = Array(bytes[dataStart..<dataEnd])
                if tag == vp8xTag, payload.count == 10 {
                    // Clear ICCP (0x20), EXIF (0x08), XMP (0x04), ANIM (0x02); keep only ALPH (0x10).
                    payload[0] &= 0x10
                }
                kept.append((tag, payload))
            }
            pos = paddedEnd
        }
        guard pos == bytes.count else { return nil }

        // If VP8X is no longer needed (no ALPH chunk), drop VP8X so simple VP8/VP8L stands alone.
        let finalChunks = kept.filter { !(($0.0 == vp8xTag) && !hasAlpha) }
        guard !finalChunks.isEmpty else { return nil }

        var body: [UInt8] = [0x57, 0x45, 0x42, 0x50] // "WEBP"
        for (tag, payload) in finalChunks {
            body.append(contentsOf: tag)
            let len = UInt32(payload.count)
            body.append(UInt8(len & 0xFF))
            body.append(UInt8((len >> 8) & 0xFF))
            body.append(UInt8((len >> 16) & 0xFF))
            body.append(UInt8((len >> 24) & 0xFF))
            body.append(contentsOf: payload)
            if (payload.count & 1) == 1 {
                body.append(0)
            }
        }
        var out: [UInt8] = [0x52, 0x49, 0x46, 0x46]
        let riffSize = UInt32(body.count)
        out.append(UInt8(riffSize & 0xFF))
        out.append(UInt8((riffSize >> 8) & 0xFF))
        out.append(UInt8((riffSize >> 16) & 0xFF))
        out.append(UInt8((riffSize >> 24) & 0xFF))
        out.append(contentsOf: body)
        return Data(out)
    }

    /// Keeps only critical PNG chunks (`IHDR`, `PLTE`, `IDAT`, `IEND`), dropping `iCCP`, `eXIf`,
    /// `tEXt`, `iTXt`, `zTXt`, `pHYs`, `tIME`, etc.
    static func stripPngMetadata(_ data: Data) -> Data? {
        let bytes = [UInt8](data)
        let sig: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        guard bytes.count >= 8, Array(bytes[0..<8]) == sig else { return nil }
        let keep: [[UInt8]] = [
            [0x49, 0x48, 0x44, 0x52], // IHDR
            [0x50, 0x4C, 0x54, 0x45], // PLTE
            [0x49, 0x44, 0x41, 0x54], // IDAT
            [0x49, 0x45, 0x4E, 0x44], // IEND
        ]
        var out = sig
        var pos = 8
        while pos + 12 <= bytes.count {
            let len = (Int(bytes[pos]) << 24)
                | (Int(bytes[pos + 1]) << 16)
                | (Int(bytes[pos + 2]) << 8)
                | Int(bytes[pos + 3])
            let end = pos + 12 + len
            guard len >= 0, end <= bytes.count else { return nil }
            let tag = Array(bytes[(pos + 4)..<(pos + 8)])
            if keep.contains(tag) {
                out.append(contentsOf: bytes[pos..<end])
            }
            pos = end
        }
        guard pos == bytes.count else { return nil }
        return Data(out)
    }

    private static func asAXElement(_ obj: AnyObject?) -> AXUIElement? {
        guard let obj, CFGetTypeID(obj) == AXUIElementGetTypeID() else { return nil }
        return (obj as! AXUIElement)
    }

    private static func asAXValue(_ obj: AnyObject?) -> AXValue? {
        guard let obj, CFGetTypeID(obj) == AXValueGetTypeID() else { return nil }
        return (obj as! AXValue)
    }

    private static func axAttribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
        var value: AnyObject?
        return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
    }

    private static func axRect(_ element: AXUIElement) -> CGRect {
        guard let posVal = asAXValue(axAttribute(element, kAXPositionAttribute)),
            let sizeVal = asAXValue(axAttribute(element, kAXSizeAttribute))
        else { return .zero }
        var pt = CGPoint.zero
        var sz = CGSize.zero
        let gotPos = AXValueGetValue(posVal, .cgPoint, &pt)
        let gotSize = AXValueGetValue(sizeVal, .cgSize, &sz)
        let rect = CGRect(origin: pt, size: sz)
        return (gotPos && gotSize && isFiniteRect(rect)) ? rect : .zero
    }

    private static func isSecureElement(_ element: AXUIElement) -> Bool {
        let role = axAttribute(element, kAXRoleAttribute) as? String
        let subrole = axAttribute(element, kAXSubroleAttribute) as? String
        return subrole == kAXSecureTextFieldSubrole || role == "AXSecureTextField"
    }

    private static func collectAxTreeAndSecureRects(
        app: AXUIElement,
        window: AXUIElement
    ) -> ([[String: Any]], Int, [CGRect])? {
        let focused = asAXElement(axAttribute(app, kAXFocusedUIElementAttribute))
        var nodes: [[String: Any]] = []
        var textBytes = 0
        var secureRects: [CGRect] = []
        var visited = 0

        // Inspect focused element upfront so an active password field is never missed.
        if let focused, isSecureElement(focused) {
            let rect = axRect(focused)
            guard rect.width > 0, rect.height > 0 else { return nil }
            secureRects.append(rect)
        }

        var stack: [(AXUIElement, Int)] = [(window, 0)]
        while let (element, depth) = stack.popLast() {
            if visited >= maxAxNodes {
                // Fail closed: an unvisited AX subtree could hide an AXSecureTextField.
                return nil
            }
            visited += 1
            let role = axAttribute(element, kAXRoleAttribute) as? String
            let subrole = axAttribute(element, kAXSubroleAttribute) as? String
            let isSecure = subrole == kAXSecureTextFieldSubrole || role == "AXSecureTextField"

            var node: [String: Any] = ["depth": depth]
            if let role, !role.isEmpty { node["role"] = role }
            if let subrole, !subrole.isEmpty { node["subrole"] = subrole }

            if isSecure {
                // NEVER read kAXValueAttribute on a secure text field; only collect its global bounds.
                let rect = axRect(element)
                guard rect.width > 0, rect.height > 0 else { return nil }
                if !secureRects.contains(rect) {
                    secureRects.append(rect)
                }
            } else {
                for (key, name) in [
                    ("title", kAXTitleAttribute),
                    ("description", kAXDescriptionAttribute),
                ] {
                    if let text = axAttribute(element, name) as? String, !text.isEmpty {
                        node[key] = text
                        textBytes += text.utf8.count
                    }
                }
                if let value = axAttribute(element, kAXValueAttribute) as? String, !value.isEmpty {
                    let tail = String(value.suffix(1_000_000))
                    node["value"] = tail
                    textBytes += tail.utf8.count
                }
            }
            if let url = axAttribute(element, kAXURLAttribute) as? URL {
                node["url"] = url.absoluteString
            }
            if axAttribute(element, kAXSelectedAttribute) as? Bool == true {
                node["selected"] = true
            }
            if let focused, CFEqual(focused, element) {
                node["focused"] = true
            }
            nodes.append(node)
            if let rawChildren = axAttribute(element, kAXChildrenAttribute) as? [AnyObject] {
                for childObj in rawChildren.reversed() {
                    if let child = asAXElement(childObj) {
                        stack.append((child, depth + 1))
                    }
                }
            }
        }
        return (nodes, textBytes, secureRects)
    }
}
