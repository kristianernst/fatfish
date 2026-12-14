import CoreGraphics
import CoreText
import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers
import Vision
import os

@testable import FatfishAppKit

/// Share a single model load. Awaiting it releases the test workers while a cold machine compiles
/// the model. Blocking inside a static initializer would also block every other test using it.
/// Prevents parallel test contention on `VNCRImageReaderDetector` and tolerates macOS's one-time
/// per-binary `ANECompiler` cache build on a fresh machine or after an Xcode update (~200 ms once
/// cached). Every actual test assertion still enforces the production 400 ms timeout where relevant.
enum VisionTestWarmup {
    private static let warmup = Task {
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
            let ctx = CGContext(
                data: nil,
                width: 64,
                height: 32,
                bitsPerComponent: 8,
                bytesPerRow: 64 * 4,
                space: space,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
            ),
            let img = ctx.makeImage()
        else { return false }
        let res = await VisionOCR.recognizeAsync(cgImage: img, timeout: .seconds(120))
        return res.status == .ok
    }

    @discardableResult
    static func ensureWarmed() async -> Bool {
        await warmup.value
    }
}

@Suite struct VisionOCRTests {
    // These synchronous fixtures all wait on Vision. Share a serial queue so they neither
    // occupy Swift's cooperative workers nor compete with each other for an OCR time sample.
    private static let fixtureQueue = DispatchQueue(label: "org.fatfish.tests.vision", qos: .userInitiated)

    private static func runBlockingOCR<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { result in
            fixtureQueue.async {
                result.resume(returning: work())
            }
        }
    }

    /// Renders a crisp synthetic sRGB image containing dark English lines on a light background
    /// using CoreGraphics + CoreText (purely in memory, zero external files).
    private static func renderTextFixture(
        width: Int,
        height: Int,
        lines: [(text: String, x: CGFloat, yFromTop: CGFloat, fontSize: CGFloat)]
    ) throws -> CGImage {
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let context = try #require(CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.setFillColor(CGColor(colorSpace: space, components: [0.97, 0.97, 0.98, 1.0])!)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))

        let ink = CGColor(colorSpace: space, components: [0.06, 0.07, 0.09, 1.0])!
        for entry in lines {
            let font = CTFontCreateWithName("HelveticaNeue" as CFString, entry.fontSize, nil)
            let attrs: [CFString: Any] = [
                kCTFontAttributeName: font,
                kCTForegroundColorAttributeName: ink,
            ]
            let attrString = CFAttributedStringCreate(nil, entry.text as CFString, attrs as CFDictionary)!
            let ctLine = CTLineCreateWithAttributedString(attrString)
            let cgY = CGFloat(height) - entry.yFromTop - entry.fontSize
            context.textMatrix = .identity
            context.textPosition = CGPoint(x: entry.x, y: cgY)
            CTLineDraw(ctLine, context)
        }
        return try #require(context.makeImage())
    }

    /// Decodes PNG bytes into canonical sRGB RGBA8 (`[R, G, B, 255]`) for byte-for-byte comparison.
    private static func decodePNGToRGBA(_ pngData: Data) throws -> (bytes: [UInt8], width: Int, height: Int) {
        let source = try #require(CGImageSourceCreateWithData(pngData as CFData, nil))
        let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
        let width = image.width
        let height = image.height
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        var rgba = [UInt8](repeating: 0, count: width * height * 4)
        try rgba.withUnsafeMutableBytes { raw in
            let context = try #require(CGContext(
                data: raw.baseAddress,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: width * 4,
                space: space,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ))
            context.interpolationQuality = .none
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        }
        return (rgba, width, height)
    }

    /// Builds a minimal syntactically-valid PNG header declaring arbitrary `width` x `height`
    /// without allocating pixel data, for testing pixel-count bounds (`> 33_177_600`).
    private static func syntheticPNGHeaderOnly(width: UInt32, height: UInt32) -> Data {
        var data = Data(StrippedPNGEncoder.pngSignature)
        func appendBE32(_ value: UInt32, to buf: inout Data) {
            buf.append(UInt8((value >> 24) & 0xFF))
            buf.append(UInt8((value >> 16) & 0xFF))
            buf.append(UInt8((value >> 8) & 0xFF))
            buf.append(UInt8(value & 0xFF))
        }
        // IHDR chunk (13 bytes payload)
        appendBE32(13, to: &data)
        data.append(contentsOf: [0x49, 0x48, 0x44, 0x52]) // IHDR
        appendBE32(width, to: &data)
        appendBE32(height, to: &data)
        data.append(contentsOf: [8, 2, 0, 0, 0]) // 8-bit RGB, deflate, standard filter, non-interlaced
        appendBE32(0, to: &data) // dummy CRC (not checked before IHDR pixel cap)
        // IEND chunk
        appendBE32(0, to: &data)
        data.append(contentsOf: [0x49, 0x45, 0x4E, 0x44])
        appendBE32(0xAE42_6082, to: &data)
        return data
    }

    @Test func redactedBitmapPixelsMatchDecodedStrippedPNGByteForByteAndRespectMasks() throws {
        // Build a Display P3 source image with distinct RGB values and semi-transparent shapes
        // to verify sRGB canonicalization, opaque alpha normalization, and #080808 masking.
        let srcW = 240
        let srcH = 160
        let p3 = try #require(CGColorSpace(name: CGColorSpace.displayP3))
        let ctx = try #require(CGContext(
            data: nil,
            width: srcW,
            height: srcH,
            bitsPerComponent: 8,
            bytesPerRow: srcW * 4,
            space: p3,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        ctx.setFillColor(CGColor(colorSpace: p3, components: [0.18, 0.42, 0.77, 1.0])!)
        ctx.fill(CGRect(x: 0, y: 0, width: srcW, height: srcH))
        ctx.setFillColor(CGColor(colorSpace: p3, components: [0.88, 0.24, 0.12, 0.65])!)
        ctx.fill(CGRect(x: 20, y: 20, width: 100, height: 60))
        let srcImage = try #require(ctx.makeImage())

        let mask = CGRect(x: 32, y: 24, width: 48, height: 30)
        let bitmap = try #require(RedactedBitmap(srcImage, opaqueMasks: [mask]))
        #expect(bitmap.width == srcW)
        #expect(bitmap.height == srcH)

        let rawPixels = bitmap.withUnsafeRGBABytes { Array($0) }
        #expect(rawPixels.count == srcW * srcH * 4)

        // Verify exact #080808 RGBA inside mask (top-left coordinates) and alpha == 255 everywhere.
        for y in 0..<srcH {
            for x in 0..<srcW {
                let off = (y * srcW + x) * 4
                #expect(rawPixels[off + 3] == 0xFF)
                if x >= 32 && x < 80 && y >= 24 && y < 54 {
                    #expect(rawPixels[off] == 0x08)
                    #expect(rawPixels[off + 1] == 0x08)
                    #expect(rawPixels[off + 2] == 0x08)
                }
            }
        }

        // Encode stripped PNG from the exact RedactedBitmap and decode it back to RGBA8.
        let encoded = try #require(StrippedPNGEncoder.png(bitmap))
        #expect(encoded.width == bitmap.width)
        #expect(encoded.height == bitmap.height)
        let decoded = try Self.decodePNGToRGBA(encoded.data)
        #expect(decoded.width == bitmap.width)
        #expect(decoded.height == bitmap.height)

        // Security Invariant #2: OCR input bitmap pixels MUST be byte-for-byte equal to decoded PNG pixels.
        #expect(rawPixels == decoded.bytes)

        // Verify bitmap.cgImage points to the exact same backing bytes and scrub() zeroes in place.
        let backingPtr: UnsafePointer<UInt8> = try bitmap.withUnsafeRGBABytes { buf in
            try #require(buf.baseAddress)
        }
        bitmap.scrub()
        #expect(bitmap.withUnsafeRGBABytes { $0.isEmpty })
        for i in 0..<(srcW * srcH * 4) {
            #expect(backingPtr[i] == 0, "expected pixel byte at \(i) to be scrubbed in place")
        }
        // Encoding after scrub must fail cleanly instead of producing an all-zero PNG.
        #expect(StrippedPNGEncoder.png(bitmap) == nil)
    }

    @Test func redactedBitmapOpaqueMaskHidesTextFromVisionOCR() async throws {
        await VisionTestWarmup.ensureWarmed()
        let image = try Self.renderTextFixture(
            width: 800,
            height: 300,
            lines: [
                ("Keep Apple Pay above the card form", 40, 50, 32),
                ("MASKED SECRET TOKEN 994411", 40, 170, 32),
            ]
        )
        // Paint solid #080808 directly over the second line before OCR.
        let maskRect = CGRect(x: 20, y: 155, width: 760, height: 65)
        let bitmap = try #require(RedactedBitmap(image, opaqueMasks: [maskRect]))
        defer { bitmap.scrub() }

        let result = await Self.runBlockingOCR { VisionOCR.recognize(bitmap: bitmap, timeout: .seconds(5)) }
        #expect(result.status == .ok)
        #expect(result.engine == "vn-text/3")
        let joined = result.lines.map(\.t).joined(separator: "\n")
        #expect(joined.contains("Keep Apple Pay above the card form"))
        #expect(!joined.contains("MASKED"))
        #expect(!joined.contains("994411"))
    }

    @Test func visionRequestUsesRev3AccurateOnDeviceConfig() {
        let req = VisionOCR.makeTextRequest()
        #expect(req.revision == VNRecognizeTextRequestRevision3)
        #expect(req.recognitionLevel == .accurate)
        #expect(req.usesLanguageCorrection == false)
        #expect(req.automaticallyDetectsLanguage == false)
    }

    @Test func visionOCRRecognizes1568x1045FixtureAndMeetsLatencyBudget() async throws {
        await VisionTestWarmup.ensureWarmed()
        let fixture = try Self.renderTextFixture(
            width: 1568,
            height: 1045,
            lines: [
                ("Checkout Design Review", 64, 72, 40),
                ("Keep Apple Pay above the card form", 64, 160, 30),
                ("Billing summary", 64, 250, 28),
                ("Total due today: 49.00 USD", 64, 320, 26),
                ("Latency target stays under 250 ms at 1568x1045", 64, 410, 26),
                ("Confirm order", 64, 520, 28),
                ("Cancel", 520, 520, 28),
            ]
        )
        let bitmap = try #require(RedactedBitmap(fixture))
        defer { bitmap.scrub() }
        #expect(bitmap.width == 1568)
        #expect(bitmap.height == 1045)

        // Warm-up pass initializes Vision's on-device model caches.
        let warm = await Self.runBlockingOCR { VisionOCR.recognize(bitmap: bitmap, timeout: .seconds(5)) }
        #expect(warm.v == 1)
        #expect(warm.engine == "vn-text/3")
        #expect(warm.status == .ok)

        let allText = warm.lines.map(\.t).joined(separator: "\n")
        #expect(allText.contains("Checkout Design Review"))
        #expect(allText.contains("Keep Apple Pay above the card form"))
        #expect(allText.contains("Billing summary"))
        #expect(allText.contains("Confirm order"))

        // Verify reading order: top heading precedes bottom buttons, and left precedes right on row 520.
        let idxHeader = try #require(warm.lines.firstIndex { $0.t.contains("Checkout Design Review") })
        let idxApplePay = try #require(warm.lines.firstIndex { $0.t.contains("Keep Apple Pay") })
        let idxConfirm = try #require(warm.lines.firstIndex { $0.t.contains("Confirm order") })
        let idxCancel = try #require(warm.lines.firstIndex { $0.t.contains("Cancel") })
        #expect(idxHeader < idxApplePay)
        #expect(idxApplePay < idxConfirm)
        #expect(idxConfirm <= idxCancel)

        // Measure warm latency across 9 iterations at 1568x1045.
        // Virtualized CI VMs lack a hardware ANE, so skip the wall-clock p95 assertion when CI is set.
        let isCI = ProcessInfo.processInfo.environment["CI"] != nil
        let sampleTimeout: Duration = isCI ? .seconds(5) : VisionOCR.defaultTimeout
        let iterations = isCI ? 2 : 9
        let clock = ContinuousClock()
        var samplesMs: [Double] = []
        samplesMs.reserveCapacity(iterations)
        for _ in 0..<iterations {
            let (run, elapsed) = await Self.runBlockingOCR {
                let start = clock.now
                let run = VisionOCR.recognize(bitmap: bitmap, timeout: sampleTimeout)
                return (run, clock.now - start)
            }
            let ms = Double(elapsed.components.seconds) * 1000.0
                + Double(elapsed.components.attoseconds) / 1e15
            #expect(run.status == .ok)
            samplesMs.append(ms)
        }
        samplesMs.sort()
        let p50 = samplesMs[samplesMs.count / 2]
        let p95Index = min(samplesMs.count - 1, Int((Double(samplesMs.count - 1) * 0.95).rounded(.up)))
        let p95 = samplesMs[p95Index]
        print(String(format: "[VisionOCR 1568x1045 warm] p50=%.1fms p95=%.1fms samples=%@", p50, p95, samplesMs.map { String(format: "%.1f", $0) }.joined(separator: ",")))
        if !isCI {
            #expect(p95 <= 400.0, "expected warm Vision OCR p95 <= 400 ms, got \(p95) ms")
        }
    }

    @Test func visionOCRSortingAndCapsEnforceReadingOrder400LinesAnd64KiB() {
        // Reading order with slight vertical jitter on the same line (Vision bottom-left coords: higher Y = higher on screen).
        let items: [VisionOCR.PositionedText] = [
            .init(text: "Bottom line", confidence: 0.9, boundingBox: CGRect(x: 0.1, y: 0.10, width: 0.3, height: 0.04)),
            .init(text: "Top right", confidence: 0.95, boundingBox: CGRect(x: 0.6, y: 0.805, width: 0.2, height: 0.04)),
            .init(text: "Top left", confidence: 1.0, boundingBox: CGRect(x: 0.1, y: 0.80, width: 0.2, height: 0.04)),
            .init(text: "Middle", confidence: 0.85, boundingBox: CGRect(x: 0.2, y: 0.50, width: 0.3, height: 0.04)),
        ]
        let ordered = VisionOCR.sortAndCapLines(items)
        #expect(ordered.map(\.t) == ["Top left", "Top right", "Middle", "Bottom line"])

        // 400-line cap.
        let many: [VisionOCR.PositionedText] = (0..<500).map { i in
            let y = 1.0 - (Double(i + 1) / 501.0)
            return .init(text: "L\(i)", confidence: 1.0, boundingBox: CGRect(x: 0.05, y: y, width: 0.2, height: 0.001))
        }
        let cappedLines = VisionOCR.sortAndCapLines(many)
        #expect(cappedLines.count == VisionOCR.maxLines)
        #expect(cappedLines.first?.t == "L0")
        #expect(cappedLines.last?.t == "L399")

        // 64 KiB total UTF-8 byte cap.
        let longChunk = String(repeating: "A", count: 1024)
        let heavy: [VisionOCR.PositionedText] = (0..<100).map { i in
            let y = 1.0 - (Double(i + 1) / 101.0)
            return .init(text: longChunk, confidence: 1.0, boundingBox: CGRect(x: 0.05, y: y, width: 0.8, height: 0.005))
        }
        let cappedBytes = VisionOCR.sortAndCapLines(heavy)
        let totalBytes = cappedBytes.reduce(0) { $0 + $1.t.utf8.count }
        #expect(totalBytes <= VisionOCR.maxTotalUTF8Bytes)
        #expect(cappedBytes.count == 64)
    }

    @Test func visionOCRTimeoutCancelsRequestAndHandlesFailures() throws {
        let image = try Self.renderTextFixture(
            width: 320,
            height: 120,
            lines: [("Timeout test", 20, 40, 24)]
        )

        // Zero timeout returns immediately with .timeout.
        let immediate = VisionOCR.recognize(cgImage: image, timeout: .zero)
        #expect(immediate == OCRResult(v: 1, engine: "vn-text/3", status: .timeout, lines: []))

        // Slow perform hook exceeds timeout -> returns .timeout cleanly without blocking for worker.
        let clock = ContinuousClock()
        let releaseWorker = DispatchSemaphore(value: 0)
        let started = DispatchSemaphore(value: 0)
        let start = clock.now
        let slowResult = VisionOCR.recognize(cgImage: image, timeout: .milliseconds(35)) { request, _ in
            #expect(request.revision == VNRecognizeTextRequestRevision3)
            started.signal()
            _ = releaseWorker.wait(timeout: .now() + .milliseconds(500))
            return [OCRLine(t: "late", c: 1.0)]
        }
        let elapsed = clock.now - start
        _ = started.wait(timeout: .now() + .milliseconds(100))
        releaseWorker.signal()
        #expect(slowResult == OCRResult(v: 1, engine: "vn-text/3", status: .timeout, lines: []))
        #expect(elapsed < .milliseconds(250), "timeout took unexpectedly long: \(elapsed)")

        // Throwing perform hook returns .failed with empty lines.
        struct SyntheticFailure: Error {}
        let failed = VisionOCR.recognize(cgImage: image, timeout: .seconds(1)) { _, _ in
            throw SyntheticFailure()
        }
        #expect(failed == OCRResult(v: 1, engine: "vn-text/3", status: .failed, lines: []))
    }

    @Test func tiledDhashMatchesRustGoldenVectorsBitForBit() throws {
        // 1. Solid 64x48
        var solid = [UInt8](repeating: 0, count: 64 * 48 * 4)
        for i in stride(from: 0, to: solid.count, by: 4) {
            solid[i] = 120
            solid[i + 1] = 180
            solid[i + 2] = 210
            solid[i + 3] = 255
        }
        let solidHash = try #require(solid.withUnsafeBufferPointer { TiledDhash.fromRGBA($0, width: 64, height: 48) })
        #expect(solidHash.tiles == [UInt64](repeating: 0, count: 16))
        #expect(solidHash.base64String == "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")

        // 2. Decreasing horizontal gradient 144x96 (left bright -> right dark => all 1 bits)
        let (gw, gh) = (144, 96)
        var grad = [UInt8](repeating: 0, count: gw * gh * 4)
        for y in 0..<gh {
            for x in 0..<gw {
                let off = (y * gw + x) * 4
                let v = UInt8(255 - (x * 255 / (gw - 1)))
                grad[off] = v
                grad[off + 1] = v
                grad[off + 2] = v
                grad[off + 3] = 255
            }
        }
        let gradHash = try #require(grad.withUnsafeBufferPointer { TiledDhash.fromRGBA($0, width: gw, height: gh) })
        #expect(gradHash.tiles == [UInt64](repeating: UInt64.max, count: 16))
        #expect(gradHash.base64String == "//////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////////8=")

        // 3. Asymmetric-RGB checkerboard 128x96 (verifies Rec.601 weights and exact bit order)
        let (cw, ch) = (128, 96)
        var checker = [UInt8](repeating: 0, count: cw * ch * 4)
        for y in 0..<ch {
            for x in 0..<cw {
                let off = (y * cw + x) * 4
                if ((x / 5) + (y / 5)) % 2 == 0 {
                    checker[off] = 240; checker[off + 1] = 40; checker[off + 2] = 120; checker[off + 3] = 255
                } else {
                    checker[off] = 30; checker[off + 1] = 210; checker[off + 2] = 250; checker[off + 3] = 255
                }
            }
        }
        let checkerHash = try #require(checker.withUnsafeBufferPointer { TiledDhash.fromRGBA($0, width: cw, height: ch) })
        #expect(checkerHash.tiles == [
            0xA45B_5BA4_A45B_A4A4, 0x9669_6996_9669_9696, 0xDA25_25DA_DA25_DADA, 0x49B6_B649_49B6_4949,
            0x5BA4_A45B_A4A4_5B5B, 0x6996_9669_9696_6969, 0x25DA_DA25_DADA_2525, 0xB649_49B6_4949_B6B6,
            0xA45B_A4A4_5B5B_A45B, 0x9669_9696_6969_9669, 0xDA25_DADA_2525_DA25, 0x49B6_4949_B6B6_49B6,
            0xA4A4_5B5B_A45B_5BA4, 0x9696_6969_9669_6996, 0xDADA_2525_DA25_25DA, 0x4949_B6B6_49B6_B649,
        ])
        #expect(checkerHash.base64String == "pKRbpKRbW6SWlmmWlmlpltraJdraJSXaSUm2SUm2tklbW6SkW6SkW2lplpZplpZpJSXa2iXa2iW2tklJtklJtlukW1ukpFukaZZpaZaWaZYl2iUl2tol2rZJtrZJSbZJpFtbpFtbpKSWaWmWaWmWltolJdolJdraSba2Sba2SUk=")

        // 4. Full-size 1568x1045 seeded frame (verifies MAX_CELL_SAMPLES = 6 striding & integer division)
        let (fw, fh) = (1568, 1045)
        var full = [UInt8](repeating: 0, count: fw * fh * 4)
        for y in 0..<fh {
            for x in 0..<fw {
                let off = (y * fw + x) * 4
                let v = UInt8((x / 7 + y / 4 + 7) % 256)
                full[off] = v
                full[off + 1] = v &+ 17
                full[off + 2] = v &* 3
                full[off + 3] = 255
            }
        }
        let fullHash = try #require(full.withUnsafeBufferPointer { TiledDhash.fromRGBA($0, width: fw, height: fh) })
        #expect(fullHash.tiles == [
            0x0418_3040_8000_0000, 0xC000_0000_0001_0204, 0x0000_0306_0810_6080, 0x0F1F_7EF8_F0E0_8000,
            0x20C0_0000_0000_0103, 0xC000_0001_060C_1060, 0x070F_1F7E_F8F0_E0C0, 0x6080_0000_0000_0107,
            0xE0C0_8000_0106_0C10, 0x0103_0F1F_3EFC_F0E0, 0x1060_C000_0000_0001, 0x0000_0000_0306_0830,
            0x0001_030F_1F3E_FCF8, 0x0C10_60C0_0000_0000, 0x8000_0000_0001_0608, 0x0001_020C_1820_C080,
        ])
        #expect(fullHash.base64String == "AAAAgEAwGAQEAgEAAAAAwIBgEAgGAwAAAIDg8Ph+Hw8DAQAAAADAIGAQDAYBAADAwODw+H4fDwcHAQAAAACAYBAMBgEAgMDg4PD8Ph8PAwEBAAAAAMBgEDAIBgMAAAAA+Pw+Hw8DAQAAAAAAwGAQDAgGAQAAAACAgMAgGAwCAQA=")

        // 5. Tiny odd dimensions 5x3 (verifies clamping when dims < TILE_GRID * SAMPLE_COLS)
        let (tw, th) = (5, 3)
        var tiny = [UInt8](repeating: 0, count: tw * th * 4)
        for y in 0..<th {
            for x in 0..<tw {
                let off = (y * tw + x) * 4
                tiny[off] = UInt8((x * 53 + y * 29) % 256)
                tiny[off + 1] = UInt8((x * 17 + y * 83) % 256)
                tiny[off + 2] = UInt8((x * 97 + y * 41) % 256)
                tiny[off + 3] = 255
            }
        }
        let tinyHash = try #require(tiny.withUnsafeBufferPointer { TiledDhash.fromRGBA($0, width: tw, height: th) })
        #expect(tinyHash.tiles == [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x1010_1010_1010_1010,
        ])
        #expect(tinyHash.base64String == "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEBAQEBAQEBA=")

        // Round-trip & distance invariants.
        #expect(fullHash.bytes.count == 128)
        #expect(TiledDhash(bytes: fullHash.bytes) == fullHash)
        #expect(fullHash.totalDistance(to: fullHash) == 0)
        #expect(fullHash.normalizedDistance(to: fullHash) == 0.0)
        #expect(solidHash.totalDistance(to: gradHash) == 1024)
        #expect(solidHash.normalizedDistance(to: gradHash) == 1.0)

        // Invalid dimensions / buffer lengths return nil.
        #expect(solid.withUnsafeBufferPointer { TiledDhash.fromRGBA($0, width: 0, height: 48) } == nil)
        #expect(solid.withUnsafeBufferPointer { TiledDhash.fromRGBA($0, width: 64, height: 0) } == nil)
        #expect(solid.withUnsafeBufferPointer { TiledDhash.fromRGBA($0, width: 64, height: 47) } == nil)
    }

    @Test func ocrStdinPipeHandlesValidOversizedPixelCappedAndMalformedInputs() async throws {
        await VisionTestWarmup.ensureWarmed()
        func runPipe(_ payload: Data) async throws -> (exitCode: Int32, rawOut: String, parsed: OCRResult) {
            let inPipe = Pipe()
            let outPipe = Pipe()
            // Write payload asynchronously so large (> 64 KiB) pipes never deadlock the reader.
            let writeQueue = DispatchQueue(label: "test.ocr.stdin.writer")
            writeQueue.async {
                try? inPipe.fileHandleForWriting.write(contentsOf: payload)
                try? inPipe.fileHandleForWriting.close()
            }
            let exitCode = await Self.runBlockingOCR {
                VisionOCR.runStdin(
                    input: inPipe.fileHandleForReading,
                    output: outPipe.fileHandleForWriting,
                    timeout: .seconds(5)
                )
            }
            try? outPipe.fileHandleForWriting.close()
            let outData = try #require(try outPipe.fileHandleForReading.readToEnd())
            let rawOut = String(decoding: outData, as: UTF8.self)
            #expect(rawOut.hasSuffix("\n"), "output must end with newline")
            let lines = rawOut.split(separator: "\n", omittingEmptySubsequences: false)
            #expect(lines.count == 2 && lines[1].isEmpty, "output must be exactly one JSON line")
            #expect(!rawOut.contains("\\/"), "JSON must not escape forward slashes")
            let parsed = try JSONDecoder().decode(OCRResult.self, from: Data(lines[0].utf8))
            return (exitCode, rawOut, parsed)
        }

        // 1. Valid synthetic PNG containing crisp English text.
        let cgImage = try Self.renderTextFixture(
            width: 900,
            height: 220,
            lines: [("Keep Apple Pay above the card form", 40, 80, 34)]
        )
        let png = try #require(StrippedPNGEncoder.png(cgImage)).data
        let valid = try await runPipe(png)
        #expect(valid.exitCode == 0)
        #expect(valid.parsed.v == 1)
        #expect(valid.parsed.engine == "vn-text/3")
        #expect(valid.parsed.status == .ok)
        #expect(valid.parsed.lines.map(\.t).joined(separator: "\n").contains("Keep Apple Pay above the card form"))

        // 2. Empty stdin -> exit 1 + failed JSON.
        let empty = try await runPipe(Data())
        #expect(empty.exitCode == 1)
        #expect(empty.parsed == OCRResult(v: 1, engine: "vn-text/3", status: .failed, lines: []))

        // 3. Non-PNG input -> exit 1 + failed JSON.
        let nonPNG = try await runPipe(Data("not a png payload".utf8))
        #expect(nonPNG.exitCode == 1)
        #expect(nonPNG.parsed == OCRResult(v: 1, engine: "vn-text/3", status: .failed, lines: []))

        // 4. Truncated/corrupt PNG with valid signature -> exit 1 + failed JSON.
        var corrupt = Data(StrippedPNGEncoder.pngSignature)
        corrupt.append(contentsOf: [0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x01])
        let corruptRun = try await runPipe(corrupt)
        #expect(corruptRun.exitCode == 1)
        #expect(corruptRun.parsed == OCRResult(v: 1, engine: "vn-text/3", status: .failed, lines: []))

        // 5. PNG declaring > 33_177_600 pixels (8000x5000 = 40M px) -> exit 0 + too_large JSON.
        let hugeDims = Self.syntheticPNGHeaderOnly(width: 8000, height: 5000)
        let dimsRun = try await runPipe(hugeDims)
        #expect(dimsRun.exitCode == 0)
        #expect(dimsRun.parsed == OCRResult(v: 1, engine: "vn-text/3", status: .tooLarge, lines: []))
        #expect(dimsRun.rawOut.contains("\"status\":\"too_large\""))

        // 6. Encoded payload > 16 MiB -> exit 0 + too_large JSON.
        let oversized = Data(repeating: 0x41, count: VisionOCR.maxEncodedPNGBytes + 1)
        let oversizedRun = try await runPipe(oversized)
        #expect(oversizedRun.exitCode == 0)
        #expect(oversizedRun.parsed == OCRResult(v: 1, engine: "vn-text/3", status: .tooLarge, lines: []))
    }

    @Test func transparentPNGCompositesOntoWhiteForOCR() async throws {
        await VisionTestWarmup.ensureWarmed()
        // Draw dark text onto a fully transparent RGBA canvas (alpha = 0 background).
        let width = 880
        let height = 220
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let ctx = try #require(CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        ctx.clear(CGRect(x: 0, y: 0, width: width, height: height))

        let font = CTFontCreateWithName("Helvetica-Bold" as CFString, 36, nil)
        let dark = try #require(CGColor(colorSpace: space, components: [0.05, 0.05, 0.05, 1.0]))
        let attrs: [CFString: Any] = [
            kCTFontAttributeName: font,
            kCTForegroundColorAttributeName: dark,
        ]
        let attrStr = CFAttributedStringCreate(nil, "Keep Apple Pay visible" as CFString, attrs as CFDictionary)!
        let ctLine = CTLineCreateWithAttributedString(attrStr)
        ctx.textPosition = CGPoint(x: 40, y: 90)
        CTLineDraw(ctLine, ctx)

        let transparentCG = try #require(ctx.makeImage())
        let rawPNG = NSMutableData()
        let dest = try #require(CGImageDestinationCreateWithData(
            rawPNG as CFMutableData,
            UTType.png.identifier as CFString,
            1,
            nil
        ))
        CGImageDestinationAddImage(dest, transparentCG, nil)
        #expect(CGImageDestinationFinalize(dest))

        let png = rawPNG as Data
        let outcome = await Self.runBlockingOCR {
            VisionOCR.processPNGData(png, timeout: .seconds(15))
        }
        #expect(outcome.exitCode == 0)
        #expect(outcome.result.status == .ok)
        let joined = outcome.result.lines.map(\.t).joined(separator: "\n")
        #expect(joined.contains("Keep Apple Pay visible"), "transparent PNG must composite onto white, got: \(joined)")
    }

    @Test func ocrStdinSubprocessEndToEndWhenAppBinaryProvided() throws {
        // Opt-in via FATFISH_TEST_APP so parallel `swift test` never races `scripts/build-app.sh`.
        guard let appBin = ProcessInfo.processInfo.environment["FATFISH_TEST_APP"],
            !appBin.isEmpty,
            FileManager.default.isExecutableFile(atPath: appBin)
        else { return }

        func invokeApp(stdin: Data) throws -> (status: Int32, stdout: String, parsed: OCRResult) {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: appBin)
            process.arguments = ["--ocr-stdin"]
            // Point FATFISH_HOME at a nonexistent path to prove `--ocr-stdin` never touches disk/key/journal.
            var env = ProcessInfo.processInfo.environment
            env["FATFISH_HOME"] = "/nonexistent/fatfish-ocr-stdin-must-not-open"
            process.environment = env

            let inPipe = Pipe()
            let outPipe = Pipe()
            process.standardInput = inPipe
            process.standardOutput = outPipe
            process.standardError = FileHandle.nullDevice

            try process.run()
            DispatchQueue.global(qos: .userInitiated).async {
                try? inPipe.fileHandleForWriting.write(contentsOf: stdin)
                try? inPipe.fileHandleForWriting.close()
            }
            let outData = try outPipe.fileHandleForReading.readToEnd() ?? Data()
            process.waitUntilExit()
            let stdout = String(decoding: outData, as: UTF8.self)
            let trimmed = stdout.trimmingCharacters(in: .newlines)
            let parsed = try JSONDecoder().decode(OCRResult.self, from: Data(trimmed.utf8))
            return (process.terminationStatus, stdout, parsed)
        }

        let cgImage = try Self.renderTextFixture(
            width: 880,
            height: 220,
            lines: [("Keep Apple Pay above the card form", 40, 80, 34)]
        )
        let png = try #require(StrippedPNGEncoder.png(cgImage)).data

        let ok = try invokeApp(stdin: png)
        #expect(ok.status == 0)
        #expect(ok.parsed.status == .ok)
        #expect(ok.parsed.engine == "vn-text/3")
        #expect(ok.parsed.lines.map(\.t).joined(separator: "\n").contains("Keep Apple Pay above the card form"))

        let bad = try invokeApp(stdin: Data("not-a-png".utf8))
        #expect(bad.status == 1)
        #expect(bad.parsed.status == .failed)

        let tooBig = try invokeApp(stdin: Data(repeating: 0, count: VisionOCR.maxEncodedPNGBytes + 1))
        #expect(tooBig.status == 0)
        #expect(tooBig.parsed.status == .tooLarge)
    }
}
