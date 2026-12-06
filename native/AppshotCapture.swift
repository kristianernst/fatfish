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
/// 1. Pre-capture bundle & private-window denylist -> abort before ScreenCaptureKit.
/// 2. Extract `AXSecureTextField` bounds (position + size only; NEVER read `kAXValueAttribute`).
/// 3. Capture single frame via `SCScreenshotManager.captureImage` (`desktopIndependentWindow`),
///    hardware-scaled to <= 1568 px long edge in sRGB with `showsCursor = false`.
/// 4. Paint solid `#080808` (+4 px padded, clamped) onto secure rects BEFORE OCR and encoding.
/// 5. Run selective `VNRecognizeTextRequest` (`.fast`) ONLY on the redacted `CGImage` when
///    AX text < 256 bytes or the app is canvas-heavy.
/// 6. Encode WebP Q=75 (or PNG fallback) and strip all RIFF/PNG metadata chunks (`EXIF`, `XMP `, `ICCP`).
enum AppshotCapture {
    static let maxLongEdge = 1568
    static let maxWebpBytes = 1_048_576
    static let redactPadPx = 4
    static let maxAxNodes = 4_000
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

    private static let excludedBundlePrefixes = [
        "com.1password.",
        "com.agilebits.",
        "com.bitwarden.",
        "com.apple.passwords",
        "com.apple.keychainaccess",
        "com.apple.securityagent",
        "org.keepassxc.",
        "com.lastpass.",
        "com.dashlane.",
        "com.authy.",
        "com.yubico.",
        "com.apple.localauthenticationuiagent",
        "com.apple.coreauthui",
        "com.apple.systempreferences.security",
        "com.nordpass.",
        "com.enpass.",
        "com.roboform.",
        "com.keepersecurity.",
        "com.protonpass.",
        "me.proton.pass",
        "com.bank",
        "com.chase.",
        "com.wellsfargo.",
        "com.bankofamerica.",
        "com.citibank.",
        "com.schwab.",
        "com.fidelity.",
        "com.vanguard.",
        "com.revolut.",
        "com.wise.",
        "com.stripe.dashboard",
        "com.coinbase.",
        "com.ledger.",
        "com.trezor.",
    ]

    private static let browserBundlePrefixes = [
        "com.apple.safari",
        "com.google.chrome",
        "org.chromium.",
        "com.brave.browser",
        "com.microsoft.edgemac",
        "org.mozilla.firefox",
        "company.thebrowser.browser",
        "com.operasoftware.",
        "com.vivaldi.",
        "com.kagi.kagimacos",
        "app.zen-browser.",
    ]

    private static let privateWindowMarkers = [
        "(private browsing)",
        "— private browsing",
        "- private browsing",
        "private browsing",
        "private window",
        "(incognito)",
        "— incognito",
        "- incognito",
        "(inprivate)",
        "[inprivate]",
        "inprivate",
        "private tab",
    ]

    private static let canvasHeavyBundlePrefixes = [
        "com.figma.",
        "com.apple.preview",
        "com.apple.iphonesimulator",
        "com.apple.terminal",
        "com.googlecode.iterm2",
        "dev.warp.",
        "net.kovidgoyal.kitty",
        "com.mitchellh.ghostty",
        "io.alacritty",
        "com.github.wez.wezterm",
        "com.bohemiancoding.sketch",
        "com.adobe.",
        "com.blenderfoundation.",
        "com.miro.",
        "com.excalidraw",
    ]

    static func isExcludedBundle(_ bundleId: String) -> Bool {
        let lower = bundleId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.isEmpty { return false }
        return excludedBundlePrefixes.contains { prefix in
            prefix.hasSuffix(".") ? lower.hasPrefix(prefix) : (lower == prefix || lower.hasPrefix(prefix + "."))
        }
    }

    static func isBrowserBundle(_ bundleId: String) -> Bool {
        let lower = bundleId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.isEmpty { return false }
        return browserBundlePrefixes.contains { prefix in
            prefix.hasSuffix(".") ? lower.hasPrefix(prefix) : (lower == prefix || lower.hasPrefix(prefix + "."))
        }
    }

    static func isPrivateBrowserWindow(bundleId: String, title: String) -> Bool {
        guard isBrowserBundle(bundleId) else { return false }
        let lower = title.lowercased()
        return privateWindowMarkers.contains { lower.contains($0) }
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
        guard let rawWindow = axAttribute(appElement, kAXFocusedWindowAttribute) else { return nil }
        let windowElement = rawWindow as! AXUIElement
        let windowTitle = (axAttribute(windowElement, kAXTitleAttribute) as? String) ?? ""
        if isPrivateBrowserWindow(bundleId: bundleId, title: windowTitle) { return nil }

        let windowFrame = axRect(windowElement)
        let (nodes, axTextBytes, secureRectsWindowPoints) = collectAxTreeAndSecureRects(
            app: appElement, window: windowElement, windowFrame: windowFrame)

        let semaphore = DispatchSemaphore(value: 0)
        var capturedImage: CGImage?
        var originalSize = CGSize.zero
        var pixelsPerUnit: Double = 1.0

        Task {
            if let shot = await captureSingleFrame(
                pid: front.processIdentifier,
                windowTitle: windowTitle,
                expectedFrame: windowFrame)
            {
                capturedImage = shot.image
                originalSize = shot.originalPixels
                pixelsPerUnit = shot.pixelsPerUnit
            }
            semaphore.signal()
        }
        let waited = semaphore.wait(timeout: .now() + .seconds(5))
        guard waited == .success, let rawImage = capturedImage else { return nil }

        let storedWidth = rawImage.width
        let storedHeight = rawImage.height
        guard storedWidth > 0, storedHeight > 0 else { return nil }

        // Map AX secure text field rectangles (in window points) into stored pixel coordinates.
        let scaleX = windowFrame.width > 0 ? Double(storedWidth) / Double(windowFrame.width) : pixelsPerUnit
        let scaleY = windowFrame.height > 0 ? Double(storedHeight) / Double(windowFrame.height) : pixelsPerUnit
        let mappedRects: [PixelRect] = secureRectsWindowPoints.compactMap { r in
            let x = Int(floor(Double(r.origin.x) * scaleX))
            let y = Int(floor(Double(r.origin.y) * scaleY))
            let w = Int(ceil(Double(r.size.width) * scaleX))
            let h = Int(ceil(Double(r.size.height) * scaleY))
            return (w > 0 && h > 0) ? PixelRect(x: x, y: y, width: w, height: h) : nil
        }

        // Layer 2: Paint solid opaque `#080808` (+4 px pad, clamped) BEFORE OCR and encoding.
        guard let (redactedImage, appliedMasks) = redactPixels(
            rawImage, secureRects: mappedRects)
        else { return nil }

        // Layer 3: Selective Vision OCR on the already-redacted CGImage only.
        let ocrText: String? = shouldRunVisionOCR(bundleId: bundleId, axTextByteCount: axTextBytes)
            ? recognizeTextFast(on: redactedImage)
            : nil

        // Encode metadata-stripped WebP Q=75, falling back to stripped PNG.
        guard let (mimeType, encodedBytes) = encodeStrippedImage(redactedImage) else { return nil }

        var imageObj: [String: Any] = [
            "mime_type": mimeType,
            "data_base64": encodedBytes.base64EncodedString(),
            "original_width": max(Int(originalSize.width.rounded()), storedWidth),
            "original_height": max(Int(originalSize.height.rounded()), storedHeight),
            "pixels_per_unit": pixelsPerUnit,
            "opaque_masks_in_stored_pixels": appliedMasks.map(\.json),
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

    private struct FrameShot {
        let image: CGImage
        let originalPixels: CGSize
        let pixelsPerUnit: Double
    }

    private static func captureSingleFrame(
        pid: pid_t,
        windowTitle: String,
        expectedFrame: CGRect
    ) async -> FrameShot? {
        guard let content = try? await SCShareableContent.excludingDesktopWindows(
            false, onScreenWindowsOnly: true)
        else { return nil }
        let candidates = content.windows.filter { win in
            win.owningApplication?.processID == pid && win.frame.width >= 32 && win.frame.height >= 32
        }
        guard !candidates.isEmpty else { return nil }
        let chosen = candidates.first { win in
            !windowTitle.isEmpty && win.title == windowTitle
        } ?? candidates.min(by: { a, b in
            frameDistance(a.frame, expectedFrame) < frameDistance(b.frame, expectedFrame)
        }) ?? candidates[0]

        let backingScale = Double(
            NSScreen.screens.first(where: { $0.frame.intersects(chosen.frame) })?.backingScaleFactor
                ?? NSScreen.main?.backingScaleFactor
                ?? 2.0)
        let origW = max(1, Int((Double(chosen.frame.width) * backingScale).rounded()))
        let origH = max(1, Int((Double(chosen.frame.height) * backingScale).rounded()))
        let (targetW, targetH) = scaledDimensions(width: origW, height: origH, maxEdge: maxLongEdge)

        let filter = SCContentFilter(desktopIndependentWindow: chosen)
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
            originalPixels: CGSize(width: origW, height: origH),
            pixelsPerUnit: backingScale)
    }

    private static func frameDistance(_ a: CGRect, _ b: CGRect) -> Double {
        if b.isEmpty { return 0 }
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
    /// an sRGB bitmap context BEFORE any OCR or image encoding.
    private static func redactPixels(
        _ image: CGImage,
        secureRects: [PixelRect]
    ) -> (CGImage, [PixelRect])? {
        let width = image.width
        let height = image.height
        guard let srgb = CGColorSpace(name: CGColorSpace.sRGB),
            let ctx = CGContext(
                data: nil,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: width * 4,
                space: srgb,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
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
                applied.append(mask)
            }
        }
        guard let output = ctx.makeImage() else { return nil }
        return (output, applied)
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

    /// Encodes `image` as metadata-stripped WebP Q=75, falling back to metadata-stripped PNG.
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
                let stripped = stripPngMetadata(pngData as Data)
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
            guard dataEnd <= bytes.count, paddedEnd <= bytes.count else { return nil }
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
            guard end <= bytes.count else { return nil }
            let tag = Array(bytes[(pos + 4)..<(pos + 8)])
            if keep.contains(tag) {
                out.append(contentsOf: bytes[pos..<end])
            }
            pos = end
        }
        return Data(out)
    }

    private static func axAttribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
        var value: AnyObject?
        return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
    }

    private static func axRect(_ element: AXUIElement) -> CGRect {
        guard let posObj = axAttribute(element, kAXPositionAttribute),
            let sizeObj = axAttribute(element, kAXSizeAttribute)
        else { return .zero }
        var pt = CGPoint.zero
        var sz = CGSize.zero
        let gotPos = AXValueGetValue(posObj as! AXValue, .cgPoint, &pt)
        let gotSize = AXValueGetValue(sizeObj as! AXValue, .cgSize, &sz)
        return (gotPos && gotSize) ? CGRect(origin: pt, size: sz) : .zero
    }

    private static func collectAxTreeAndSecureRects(
        app: AXUIElement,
        window: AXUIElement,
        windowFrame: CGRect
    ) -> ([[String: Any]], Int, [CGRect]) {
        let focused = axAttribute(app, kAXFocusedUIElementAttribute)
        var nodes: [[String: Any]] = []
        var textBytes = 0
        var secureRects: [CGRect] = []
        var stack: [(AXUIElement, Int)] = [(window, 0)]

        while let (element, depth) = stack.popLast(), nodes.count < maxAxNodes {
            var node: [String: Any] = ["depth": depth]
            let role = axAttribute(element, kAXRoleAttribute) as? String
            let subrole = axAttribute(element, kAXSubroleAttribute) as? String
            let isSecure = subrole == kAXSecureTextFieldSubrole || role == "AXSecureTextField"

            if let role, !role.isEmpty { node["role"] = role }
            if let subrole, !subrole.isEmpty { node["subrole"] = subrole }

            if isSecure {
                // NEVER read kAXValueAttribute on a secure text field; only collect its bounds.
                let rect = axRect(element)
                if rect.width > 0, rect.height > 0 {
                    let rel = CGRect(
                        x: rect.origin.x - windowFrame.origin.x,
                        y: rect.origin.y - windowFrame.origin.y,
                        width: rect.size.width,
                        height: rect.size.height)
                    secureRects.append(rel)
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
            let children = axAttribute(element, kAXChildrenAttribute) as? [AXUIElement] ?? []
            stack += children.reversed().map { ($0, depth + 1) }
        }
        return (nodes, textBytes, secureRects)
    }
}
