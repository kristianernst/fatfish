import ApplicationServices
import CoreGraphics
import CoreText
import FatfishCore
import Foundation
import ImageIO
import Testing
import os

@testable import FatfishAppKit

@Suite struct WindowCaptureBridgeTests {
    private static func syntheticImage(width: Int, height: Int) -> CGImage {
        let context = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.displayP3)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        )!
        context.setFillColor(CGColor(red: 0.15, green: 0.35, blue: 0.75, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        return context.makeImage()!
    }

    @Test func encodePayloadMatchesRustCaptureImageJsonWireFormat() throws {
        let encoded = try #require(StrippedPNGEncoder.png(Self.syntheticImage(width: 2000, height: 1000)))
        #expect(encoded.width == 1568)
        #expect(encoded.height == 784)

        let imagePayload = WindowCaptureBridge.makeImagePayload(
            pngData: encoded.data,
            width: encoded.width,
            height: encoded.height,
            originalWidth: 2000,
            originalHeight: 1000,
            pixelsPerUnit: 2.0
        )
        let nodes = [
            WindowCaptureBridge.CapturedNode(depth: 0, role: "AXWindow", title: "Release notes"),
            WindowCaptureBridge.CapturedNode(depth: 1, role: "AXTextArea", value: "Ship real window pictures"),
        ]
        let payloadData = try #require(WindowCaptureBridge.encodePayload(
            app: AppIdentity(name: "TextEdit", bundleID: "com.apple.TextEdit"),
            windowTitle: "Release notes",
            nodes: nodes,
            image: imagePayload
        ))

        let json = try #require(try JSONSerialization.jsonObject(with: payloadData) as? [String: Any])
        #expect(json["v"] as? Int == 1)
        #expect(json["app"] as? String == "TextEdit")
        #expect(json["bundle"] as? String == "com.apple.TextEdit")
        #expect(json["window_title"] as? String == "Release notes")

        let img = try #require(json["image"] as? [String: Any])
        #expect(img["mime_type"] as? String == "image/png")
        #expect(img["width"] as? Int == 1568)
        #expect(img["height"] as? Int == 784)
        #expect(img["original_width"] as? Int == 2000)
        #expect(img["original_height"] as? Int == 1000)
        #expect(img["pixels_per_unit"] as? Double == 2.0)
        #expect((img["secure_rects"] as? [Any])?.isEmpty == true)
        #expect((img["opaque_masks_in_stored_pixels"] as? [Any])?.isEmpty == true)
        let dataBase64 = try #require(img["data_base64"] as? String)
        let decodedPNG = try #require(Data(base64Encoded: dataBase64))
        #expect(decodedPNG == encoded.data)

        // Text-only payload omits `image` and `window_title` when nil.
        let textOnlyData = try #require(WindowCaptureBridge.encodePayload(
            app: AppIdentity(name: "TextEdit", bundleID: "com.apple.TextEdit"),
            windowTitle: nil,
            nodes: nodes,
            image: nil
        ))
        let textOnlyJSON = try #require(try JSONSerialization.jsonObject(with: textOnlyData) as? [String: Any])
        #expect(textOnlyJSON["image"] == nil)
        #expect(textOnlyJSON["window_title"] == nil)
    }

    @Test func windowSelectionMatchesFrameAndTitleBeforeFallingBack() {
        let candidates = [
            WindowCaptureBridge.WindowCandidate(frame: CGRect(x: 0, y: 0, width: 400, height: 300), title: "Sidebar"),
            WindowCaptureBridge.WindowCandidate(frame: CGRect(x: 100, y: 80, width: 1200, height: 800), title: "Notes.txt"),
            WindowCaptureBridge.WindowCandidate(frame: CGRect(x: 100, y: 80, width: 1200, height: 800), title: "Other.txt"),
        ]

        // Exact frame + title match wins even when two windows share identical geometry.
        #expect(
            WindowCaptureBridge.selectWindowIndex(
                candidates: candidates,
                targetFrame: CGRect(x: 101, y: 79, width: 1200, height: 800),
                targetTitle: "Other.txt"
            ) == 2
        )

        // Frame-only match works when title differs slightly.
        #expect(
            WindowCaptureBridge.selectWindowIndex(
                candidates: candidates,
                targetFrame: CGRect(x: 102, y: 82, width: 1198, height: 802),
                targetTitle: "Edited title"
            ) == 1
        )

        // Title-only match works when AX frame is unavailable.
        #expect(
            WindowCaptureBridge.selectWindowIndex(
                candidates: candidates,
                targetFrame: nil,
                targetTitle: "Notes.txt"
            ) == 1
        )

        // Fail closed (nil) whenever a non-nil frame or non-empty title was supplied and nothing matched.
        #expect(
            WindowCaptureBridge.selectWindowIndex(
                candidates: candidates,
                targetFrame: CGRect(x: 900, y: 900, width: 500, height: 500),
                targetTitle: "Unmatched.txt"
            ) == nil
        )
        #expect(
            WindowCaptureBridge.selectWindowIndex(
                candidates: candidates,
                targetFrame: CGRect(x: 900, y: 900, width: 500, height: 500),
                targetTitle: ""
            ) == nil
        )
        #expect(
            WindowCaptureBridge.selectWindowIndex(
                candidates: candidates,
                targetFrame: nil,
                targetTitle: "Unmatched.txt"
            ) == nil
        )

        // Front-most fallback ONLY when neither target frame nor target title was supplied; nil on empty.
        #expect(WindowCaptureBridge.selectWindowIndex(candidates: candidates, targetFrame: nil, targetTitle: "") == 0)
        #expect(WindowCaptureBridge.selectWindowIndex(candidates: candidates, targetFrame: nil, targetTitle: "   \n") == 0)
        #expect(WindowCaptureBridge.selectWindowIndex(candidates: [], targetFrame: nil, targetTitle: "Any") == nil)
    }

    @Test func scrubbedDataZeroesBackingBufferInPlaceWithoutCowDuplication() throws {
        let pattern = Data(repeating: 0xA5, count: 512)
        let box = ScrubbedData(copying: pattern)
        // Sharing another reference must NEVER trigger a Copy-on-Write duplication on scrub.
        let alias = box

        let baseAddress: UnsafePointer<UInt8> = try box.withUnsafeBytes { raw in
            let ptr = try #require(raw.baseAddress)
            return ptr.assumingMemoryBound(to: UInt8.self)
        }
        let aliasAddress: UnsafePointer<UInt8> = try alias.withUnsafeBytes { raw in
            let ptr = try #require(raw.baseAddress)
            return ptr.assumingMemoryBound(to: UInt8.self)
        }
        #expect(baseAddress == aliasAddress)
        #expect(box.count == 512)
        #expect(baseAddress[0] == 0xA5 && baseAddress[511] == 0xA5)
        #expect(box.base64EncodedString() == pattern.base64EncodedString())

        // Scrub via the aliased reference and verify the exact original heap allocation was zeroed in place.
        alias.scrub()
        for offset in 0..<512 {
            #expect(baseAddress[offset] == 0, "expected backing byte at offset \(offset) to be zeroed in place")
        }
        #expect(box.isEmpty)
        #expect(alias.isEmpty)
        #expect(box.base64EncodedString().isEmpty)
        // Second scrub is idempotent.
        box.scrub()

        // Consuming initializer copies bytes and clears the source Data.
        var source = Data(repeating: 0x5A, count: 128)
        let consumed = ScrubbedData(consuming: &source)
        #expect(source.isEmpty)
        #expect(consumed.count == 128)
        #expect(consumed.withUnsafeBytes { Array($0) } == [UInt8](repeating: 0x5A, count: 128))
        consumed.scrub()
        #expect(consumed.isEmpty)
    }

    @Test func strippedPNGEncoderScrubbedPNGAndCaptureBridgeScrubBackingBufferInPlace() throws {
        let image = Self.syntheticImage(width: 160, height: 100)
        let regular = try #require(StrippedPNGEncoder.png(image))
        let scrubbed = try #require(StrippedPNGEncoder.scrubbedPNG(image))
        #expect(scrubbed.width == regular.width)
        #expect(scrubbed.height == regular.height)
        let pngCount = scrubbed.data.count
        #expect(pngCount == regular.data.count)
        #expect(scrubbed.data.withUnsafeBytes { Data($0) } == regular.data)

        let backingPtr: UnsafePointer<UInt8> = try scrubbed.data.withUnsafeBytes { raw in
            let ptr = try #require(raw.baseAddress)
            return ptr.assumingMemoryBound(to: UInt8.self)
        }
        // PNG header is present before encoding.
        #expect(backingPtr[0] == 0x89 && backingPtr[1] == 0x50 && backingPtr[2] == 0x4E && backingPtr[3] == 0x47)

        let bitmap = WindowCaptureBridge.CapturedBitmap(
            pngData: scrubbed.data,
            width: scrubbed.width,
            height: scrubbed.height,
            originalWidth: 160,
            originalHeight: 100,
            pixelsPerUnit: 1.0
        )
        var payload = try #require(WindowCaptureBridge.encodePayloadWithBitmap(
            app: AppIdentity(name: "TextEdit", bundleID: "com.apple.TextEdit"),
            windowTitle: "Scrub proof",
            nodes: [WindowCaptureBridge.CapturedNode(depth: 0, role: "AXWindow", title: "Scrub proof")],
            bitmap: bitmap
        ))
        defer { scrubData(&payload) }

        // encodePayloadWithBitmap must have zeroed the exact backing PNG allocation in place.
        #expect(scrubbed.data.isEmpty)
        for offset in 0..<pngCount {
            #expect(backingPtr[offset] == 0, "expected captured PNG byte at offset \(offset) to be zeroed")
        }
    }

    @Test func shouldReadValueSkipsOnlyPureNonTextContainersAndPreservesSecurityInvariants() {
        let skippedContainerRoles = [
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
        for role in skippedContainerRoles {
            #expect(!WindowCaptureBridge.shouldReadValue(role: role), "expected \(role) to skip kAXValueAttribute")
        }

        let readableRoles: [String?] = [
            "AXStaticText",
            "AXTextField",
            "AXTextArea",
            "AXComboBox",
            "AXLink",
            "AXHeading",
            "AXButton",
            "AXCell",
            "AXRow",
            "AXGroup",
            "AXCheckBox",
            "AXRadioButton",
            "AXPopUpButton",
            "AXMenuButton",
            "AXList",
            "AXOutline",
            "AXUnknown",
            "AXCustomControl",
            "",
            nil,
        ]
        for role in readableRoles {
            #expect(WindowCaptureBridge.shouldReadValue(role: role), "expected \(String(describing: role)) to read kAXValueAttribute")
        }

        // Security invariants: secure fields are NEVER read for value (defense-in-depth), and
        // AXHelper.isSecure fails closed on BOTH role and subrole regardless of container role.
        #expect(!WindowCaptureBridge.shouldReadValue(role: "AXSecureTextField"))
        #expect(AXHelper.isSecure(role: "AXSecureTextField" as CFString, subrole: nil))
        #expect(AXHelper.isSecure(role: "AXTextField" as CFString, subrole: kAXSecureTextFieldSubrole as CFString))
        #expect(AXHelper.isSecure(role: "AXWindow" as CFString, subrole: kAXSecureTextFieldSubrole as CFString))
        #expect(!AXHelper.isSecure(role: "AXTextField" as CFString, subrole: nil))
    }

    private static func syntheticTextImage(width: Int, height: Int, text: String) throws -> CGImage {
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let ctx = try #require(CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        ctx.setFillColor(CGColor(colorSpace: space, components: [0.98, 0.98, 0.99, 1.0])!)
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let font = CTFontCreateWithName("HelveticaNeue" as CFString, 32, nil)
        let ink = CGColor(colorSpace: space, components: [0.05, 0.06, 0.08, 1.0])!
        let attr = CFAttributedStringCreate(
            nil,
            text as CFString,
            [kCTFontAttributeName: font, kCTForegroundColorAttributeName: ink] as CFDictionary
        )!
        ctx.textMatrix = .identity
        ctx.textPosition = CGPoint(x: 40, y: CGFloat(height) / 2 - 16)
        CTLineDraw(CTLineCreateWithAttributedString(attr), ctx)
        return try #require(ctx.makeImage())
    }

    @Test func encodePayloadIncludesAdditiveOCRAndTiledDhashFields() throws {
        let bitmap = try #require(RedactedBitmap(Self.syntheticImage(width: 320, height: 200)))
        defer { bitmap.scrub() }
        let encoded = try #require(StrippedPNGEncoder.png(bitmap))
        let dhash = try #require(TiledDhash.from(bitmap))
        let ocr = OCRResult(
            v: 1,
            engine: "vn-text/3",
            status: .ok,
            lines: [OCRLine(t: "Keep Apple Pay above the card form", c: 1.0)]
        )

        let imagePayload = WindowCaptureBridge.makeImagePayload(
            pngData: encoded.data,
            width: encoded.width,
            height: encoded.height,
            originalWidth: 320,
            originalHeight: 200,
            pixelsPerUnit: 2.0,
            tiledDhashBase64: dhash.base64String
        )
        let payloadData = try #require(WindowCaptureBridge.encodePayload(
            app: AppIdentity(name: "Safari", bundleID: "com.apple.Safari"),
            windowTitle: "Checkout",
            nodes: [WindowCaptureBridge.CapturedNode(depth: 0, role: "AXWindow", title: "Checkout")],
            image: imagePayload,
            ocr: ocr
        ))

        let json = try #require(try JSONSerialization.jsonObject(with: payloadData) as? [String: Any])
        let img = try #require(json["image"] as? [String: Any])
        let tiledDhashB64 = try #require(img["tiled_dhash_base64"] as? String)
        #expect(tiledDhashB64 == dhash.base64String)
        let rawDhash = try #require(Data(base64Encoded: tiledDhashB64))
        #expect(rawDhash.count == 128)

        let ocrJSON = try #require(json["ocr"] as? [String: Any])
        #expect(ocrJSON["v"] as? Int == 1)
        #expect(ocrJSON["engine"] as? String == "vn-text/3")
        #expect(ocrJSON["status"] as? String == "ok")
        let lines = try #require(ocrJSON["lines"] as? [[String: Any]])
        #expect(lines.count == 1)
        #expect(lines[0]["t"] as? String == "Keep Apple Pay above the card form")
        #expect((lines[0]["c"] as? Double ?? 0) == 1.0)

        // Text-only payload omits `ocr` and `image`.
        let textOnly = try #require(WindowCaptureBridge.encodePayload(
            app: AppIdentity(name: "Safari", bundleID: "com.apple.Safari"),
            windowTitle: nil,
            nodes: [],
            image: nil,
            ocr: nil
        ))
        let textOnlyJSON = try #require(try JSONSerialization.jsonObject(with: textOnly) as? [String: Any])
        #expect(textOnlyJSON["ocr"] == nil)
        #expect(textOnlyJSON["image"] == nil)
    }

    @Test func processCapturedBitmapEnforcesDoubleRecheckOrderFailClosedTimeoutAndSingleBitmap() async throws {
        let app = AppIdentity(name: "Notes", bundleID: "com.apple.Notes")
        let nodes = [WindowCaptureBridge.CapturedNode(depth: 0, role: "AXWindow", title: "Draft")]

        // 1. Pre-OCR privacy refusal aborts BEFORE running OCR and scrubs bitmap.
        do {
            let bitmap = try #require(RedactedBitmap(Self.syntheticImage(width: 160, height: 100)))
            let events = OSAllocatedUnfairLock(initialState: [String]())
            let outcome = await WindowCaptureBridge.processCapturedBitmap(
                bitmap,
                app: app,
                windowTitle: "Draft",
                nodes: nodes,
                originalWidth: 160,
                originalHeight: 100,
                pixelsPerUnit: 1.0,
                recheckPrivacy: {
                    events.withLock { $0.append("recheck") }
                    return .secureFieldFocused
                },
                recognizeOCR: { _ in
                    events.withLock { $0.append("ocr") }
                    return OCRResult(status: .ok, lines: [])
                }
            )
            guard case .refused(.secureFieldFocused) = outcome else {
                Issue.record("expected pre-OCR refusal, got \(outcome)")
                return
            }
            #expect(events.withLock { $0 } == ["recheck"])
            #expect(bitmap.withUnsafeRGBABytes { $0.isEmpty })
        }

        // 2. Post-OCR private-window refusal aborts AFTER OCR with zero payload emitted and scrubs bitmap.
        do {
            let bitmap = try #require(RedactedBitmap(Self.syntheticImage(width: 160, height: 100)))
            let events = OSAllocatedUnfairLock(initialState: [String]())
            let checkCount = OSAllocatedUnfairLock(initialState: 0)
            let outcome = await WindowCaptureBridge.processCapturedBitmap(
                bitmap,
                app: app,
                windowTitle: "Draft",
                nodes: nodes,
                originalWidth: 160,
                originalHeight: 100,
                pixelsPerUnit: 1.0,
                recheckPrivacy: {
                    let n = checkCount.withLock { count -> Int in
                        count += 1
                        return count
                    }
                    events.withLock { $0.append("recheck-\(n)") }
                    return n == 2 ? .privateWindow : nil
                },
                recognizeOCR: { _ in
                    events.withLock { $0.append("ocr") }
                    return OCRResult(status: .ok, lines: [OCRLine(t: "should be discarded", c: 1.0)])
                }
            )
            guard case .refused(.privateWindow) = outcome else {
                Issue.record("expected post-OCR refusal, got \(outcome)")
                return
            }
            #expect(events.withLock { $0 } == ["recheck-1", "ocr", "recheck-2"])
            #expect(bitmap.withUnsafeRGBABytes { $0.isEmpty })
        }

        // 3. Fail-closed on OCR timeout/failed/tooLarge: zero pixels sent, falls back to text-only.
        for badStatus in [OCRStatus.timeout, .failed, .tooLarge] {
            let bitmap = try #require(RedactedBitmap(Self.syntheticImage(width: 160, height: 100)))
            let outcome = await WindowCaptureBridge.processCapturedBitmap(
                bitmap,
                app: app,
                windowTitle: "Draft",
                nodes: nodes,
                originalWidth: 160,
                originalHeight: 100,
                pixelsPerUnit: 1.0,
                recheckPrivacy: { nil },
                recognizeOCR: { _ in OCRResult(status: badStatus, lines: []) }
            )
            guard case .fallbackTextOnly = outcome else {
                Issue.record("expected .fallbackTextOnly on \(badStatus), got \(outcome)")
                return
            }
            #expect(bitmap.withUnsafeRGBABytes { $0.isEmpty })
        }

        // 4. End-to-end happy path with real Vision OCR on ONE RedactedBitmap.
        do {
            await VisionTestWarmup.ensureWarmed()
            let textImage = try Self.syntheticTextImage(
                width: 820,
                height: 180,
                text: "Keep Apple Pay above the card form"
            )
            let bitmap = try #require(RedactedBitmap(textImage))
            let expectedDhash = try #require(TiledDhash.from(bitmap)).base64String
            let events = OSAllocatedUnfairLock(initialState: [String]())
            let checkCount = OSAllocatedUnfairLock(initialState: 0)

            let outcome = await WindowCaptureBridge.processCapturedBitmap(
                bitmap,
                app: app,
                windowTitle: "Checkout",
                nodes: nodes,
                originalWidth: 1640,
                originalHeight: 360,
                pixelsPerUnit: 2.0,
                recheckPrivacy: {
                    let n = checkCount.withLock { c -> Int in c += 1; return c }
                    events.withLock { $0.append("recheck-\(n)") }
                    return nil
                },
                recognizeOCR: { bmp in
                    events.withLock { $0.append("ocr") }
                    return await VisionOCR.recognizeAsync(bitmap: bmp, timeout: .seconds(5))
                }
            )
            #expect(events.withLock { $0 } == ["recheck-1", "ocr", "recheck-2"])
            #expect(bitmap.withUnsafeRGBABytes { $0.isEmpty })

            guard case .sendPayload(var payloadData) = outcome else {
                Issue.record("expected .sendPayload, got \(outcome)")
                return
            }
            defer { scrubData(&payloadData) }

            let json = try #require(try JSONSerialization.jsonObject(with: payloadData) as? [String: Any])
            let img = try #require(json["image"] as? [String: Any])
            #expect(img["tiled_dhash_base64"] as? String == expectedDhash)

            // Decode the emitted stripped PNG back to RGBA and verify its TiledDhash matches too.
            let pngBase64 = try #require(img["data_base64"] as? String)
            let pngBytes = try #require(Data(base64Encoded: pngBase64))
            let src = try #require(CGImageSourceCreateWithData(pngBytes as CFData, nil))
            let decodedCG = try #require(CGImageSourceCreateImageAtIndex(src, 0, nil))
            let roundTrippedBitmap = try #require(RedactedBitmap(decodedCG))
            defer { roundTrippedBitmap.scrub() }
            #expect(TiledDhash.from(roundTrippedBitmap)?.base64String == expectedDhash)

            let ocrJSON = try #require(json["ocr"] as? [String: Any])
            #expect(ocrJSON["v"] as? Int == 1)
            #expect(ocrJSON["engine"] as? String == "vn-text/3")
            #expect(ocrJSON["status"] as? String == "ok")
            let lines = try #require(ocrJSON["lines"] as? [[String: Any]])
            let allText = lines.compactMap { $0["t"] as? String }.joined(separator: "\n")
            #expect(allText.contains("Keep Apple Pay above the card form"))
        }
    }

    @Test func additiveOCRAndTiledDhashPayloadAcceptedByRustCaptureCLI() async throws {
        guard let binary = ProcessInfo.processInfo.environment["FATFISH_TEST_BIN"],
            !binary.isEmpty,
            FileManager.default.isExecutableFile(atPath: binary)
        else { return }

        await VisionTestWarmup.ensureWarmed()
        let home = FileManager.default.temporaryDirectory.appending(path: "fatfish-w7b-home-\(UUID().uuidString)")
        let wrapperDir = FileManager.default.temporaryDirectory.appending(path: "fatfish-w7b-bin-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: wrapperDir, withIntermediateDirectories: true)
        let wrapper = wrapperDir.appending(path: "fatfish")
        try Data("#!/bin/sh\nexec '\(binary)' \"$@\" --home '\(home.path)'\n".utf8).write(to: wrapper)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: wrapper.path)
        defer {
            try? FileManager.default.removeItem(at: wrapperDir)
            try? FileManager.default.removeItem(at: home)
        }

        let transport = FatfishTransport(executable: wrapper)
        defer { transport.shutdown() }
        let client = FatfishClient(backend: transport)
        _ = try await client.initialize()
        try await client.setSource(.window, .enable)
        try await client.setWindowImages(true)

        let textImage = try Self.syntheticTextImage(
            width: 820,
            height: 180,
            text: "Keep Apple Pay above the card form"
        )
        let bitmap = try #require(RedactedBitmap(textImage))
        let outcome = await WindowCaptureBridge.processCapturedBitmap(
            bitmap,
            app: AppIdentity(name: "Notes", bundleID: "com.apple.Notes"),
            windowTitle: "Checkout review",
            nodes: [
                WindowCaptureBridge.CapturedNode(depth: 0, role: "AXWindow", title: "Checkout review"),
                WindowCaptureBridge.CapturedNode(depth: 1, role: "AXTextArea", value: "Review layout notes"),
            ],
            originalWidth: 1640,
            originalHeight: 360,
            pixelsPerUnit: 2.0,
            recheckPrivacy: { nil },
            recognizeOCR: { bmp in
                await VisionOCR.recognizeAsync(bitmap: bmp, timeout: .seconds(5))
            }
        )
        guard case .sendPayload(var payload) = outcome else {
            Issue.record("expected .sendPayload, got \(outcome)")
            return
        }
        defer { scrubData(&payload) }

        guard case .saved(let id?, "Notes", true, _, _) = await client.captureWithImage(window: payload, app: "Notes") else {
            Issue.record("Rust `fatfish capture --image` did not accept additive ocr + tiled_dhash_base64 payload")
            return
        }
        #expect(!id.isEmpty)
    }
}
