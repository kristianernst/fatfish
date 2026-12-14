import AppKit
import CoreGraphics
import CoreText
import Darwin
import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers

@testable import FatfishAppKit

@Suite struct ImageNormalizerTests {
    private static func repoRoot() -> URL {
        // .../native/FatfishApp/Tests/FatfishAppKitTests/ImageNormalizerTests.swift -> repo root
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }

    /// Parses PNG chunk types in order from a valid PNG payload.
    private static func pngChunkNames(_ png: Data) -> [String] {
        var names: [String] = []
        var offset = 8
        while offset + 8 <= png.count {
            let length = png[offset..<(offset + 4)].reduce(0) { ($0 << 8) | Int($1) }
            names.append(String(decoding: png[(offset + 4)..<(offset + 8)], as: UTF8.self))
            offset += 12 + length
        }
        return names
    }

    /// Renders a synthetic Display P3 image containing crisp dark English text on a light canvas.
    private static func renderP3TextImage(
        width: Int,
        height: Int,
        text: String,
        fontSize: CGFloat = 56
    ) throws -> CGImage {
        let p3 = try #require(CGColorSpace(name: CGColorSpace.displayP3))
        let ctx = try #require(CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: p3,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        ctx.setFillColor(CGColor(colorSpace: p3, components: [0.97, 0.97, 0.98, 1.0])!)
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))

        let ink = CGColor(colorSpace: p3, components: [0.06, 0.07, 0.09, 1.0])!
        let font = CTFontCreateWithName("Helvetica-Bold" as CFString, fontSize, nil)
        let attrs: [CFString: Any] = [
            kCTFontAttributeName: font,
            kCTForegroundColorAttributeName: ink,
        ]
        let attrString = CFAttributedStringCreate(nil, text as CFString, attrs as CFDictionary)!
        let line = CTLineCreateWithAttributedString(attrString)
        ctx.textMatrix = .identity
        ctx.textPosition = CGPoint(x: 96, y: CGFloat(height) * 0.5)
        CTLineDraw(line, ctx)
        return try #require(ctx.makeImage())
    }

    /// Encodes a CGImage into a synthetic JPEG carrying real EXIF, GPS, TIFF, and Display P3 ICC metadata.
    private static func makeSyntheticJPEGWithMetadata(
        image: CGImage,
        orientation: Int? = nil
    ) throws -> Data {
        let output = NSMutableData()
        let dest = try #require(CGImageDestinationCreateWithData(
            output as CFMutableData,
            UTType.jpeg.identifier as CFString,
            1,
            nil
        ))
        let exif: [CFString: Any] = [
            kCGImagePropertyExifUserComment: "SECRET_EXIF_COMMENT_MARKER",
            kCGImagePropertyExifLensModel: "Synthetic Pro Lens 24mm",
        ]
        let gps: [CFString: Any] = [
            kCGImagePropertyGPSLatitude: 37.7749,
            kCGImagePropertyGPSLatitudeRef: "N",
            kCGImagePropertyGPSLongitude: 122.4194,
            kCGImagePropertyGPSLongitudeRef: "W",
            kCGImagePropertyGPSAreaInformation: "GPS_SAN_FRANCISCO_MARKER",
        ]
        var tiff: [CFString: Any] = [
            kCGImagePropertyTIFFMake: "SyntheticCam",
            kCGImagePropertyTIFFModel: "SecretCameraModel",
        ]
        if let orientation {
            tiff[kCGImagePropertyTIFFOrientation] = orientation
        }
        var properties: [CFString: Any] = [
            kCGImageDestinationLossyCompressionQuality: 0.92,
            kCGImagePropertyExifDictionary: exif,
            kCGImagePropertyGPSDictionary: gps,
            kCGImagePropertyTIFFDictionary: tiff,
        ]
        if let orientation {
            properties[kCGImagePropertyOrientation] = orientation
        }
        CGImageDestinationAddImage(dest, image, properties as CFDictionary)
        #expect(CGImageDestinationFinalize(dest))
        return output as Data
    }

    /// Builds a tiny PNG header declaring `width x height` without pixel data.
    private static func syntheticPNGHeaderOnly(width: UInt32, height: UInt32) -> Data {
        var data = Data(StrippedPNGEncoder.pngSignature)
        func appendBE32(_ value: UInt32) {
            data.append(UInt8((value >> 24) & 0xFF))
            data.append(UInt8((value >> 16) & 0xFF))
            data.append(UInt8((value >> 8) & 0xFF))
            data.append(UInt8(value & 0xFF))
        }
        appendBE32(13)
        data.append(contentsOf: [0x49, 0x48, 0x44, 0x52]) // IHDR
        appendBE32(width)
        appendBE32(height)
        data.append(contentsOf: [8, 2, 0, 0, 0])
        appendBE32(0)
        appendBE32(0)
        data.append(contentsOf: [0x49, 0x45, 0x4E, 0x44]) // IEND
        appendBE32(0xAE42_6082)
        return data
    }

    /// Builds a valid ImageIO JPEG whose SOF0 header declares `width x height` (without allocating
    /// a huge pixel buffer), verifying `CGImageSourceCopyPropertiesAtIndex` rejects decompression
    /// bombs before pixel decode for non-PNG formats as well.
    private static func syntheticJPEGWithSOFDimensions(width: UInt16, height: UInt16) throws -> Data {
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let ctx = try #require(CGContext(
            data: nil,
            width: 16,
            height: 16,
            bitsPerComponent: 8,
            bytesPerRow: 16 * 4,
            space: space,
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ))
        let tiny = try #require(ctx.makeImage())
        let raw = NSMutableData()
        let dest = try #require(CGImageDestinationCreateWithData(
            raw as CFMutableData,
            UTType.jpeg.identifier as CFString,
            1,
            nil
        ))
        CGImageDestinationAddImage(dest, tiny, nil)
        #expect(CGImageDestinationFinalize(dest))

        var bytes = [UInt8](raw as Data)
        var i = 2 // skip SOI (FF D8)
        var patched = false
        while i + 9 < bytes.count {
            guard bytes[i] == 0xFF else { break }
            let marker = bytes[i + 1]
            if marker == 0xC0 || marker == 0xC2 { // SOF0 or SOF2
                bytes[i + 5] = UInt8((height >> 8) & 0xFF)
                bytes[i + 6] = UInt8(height & 0xFF)
                bytes[i + 7] = UInt8((width >> 8) & 0xFF)
                bytes[i + 8] = UInt8(width & 0xFF)
                patched = true
                break
            }
            if marker == 0xD9 || marker == 0xDA { break } // EOI / SOS
            let segLen = (Int(bytes[i + 2]) << 8) | Int(bytes[i + 3])
            guard segLen >= 2 else { break }
            i += 2 + segLen
        }
        #expect(patched, "expected SOF0/SOF2 marker in ImageIO JPEG")
        return Data(bytes)
    }

    @Test func stripsExifGpsAndIccMetadataDownscalesAndComputesTiledDhash() async throws {
        await VisionTestWarmup.ensureWarmed()

        let cgImage = try Self.renderP3TextImage(
            width: 2400,
            height: 1600,
            text: "Keep Apple Pay above the card form"
        )
        let jpeg = try Self.makeSyntheticJPEGWithMetadata(image: cgImage)

        // Confirm the synthetic input JPEG actually carries EXIF + GPS metadata before normalization.
        let srcSource = try #require(CGImageSourceCreateWithData(jpeg as CFData, nil))
        let srcProps = try #require(CGImageSourceCopyPropertiesAtIndex(srcSource, 0, nil) as? [CFString: Any])
        #expect(srcProps[kCGImagePropertyGPSDictionary] != nil)
        #expect(srcProps[kCGImagePropertyExifDictionary] != nil)

        let normalized = try await ImageNormalizer.normalize(data: jpeg, ocrTimeout: .seconds(15))
        #expect(normalized.originalWidth == 2400)
        #expect(normalized.originalHeight == 1600)
        #expect(normalized.width == 1568)
        #expect(normalized.height == 1045)
        #expect(max(normalized.width, normalized.height) <= StrippedPNGEncoder.maxLongEdge)
        #expect(normalized.tiledDhash.count == TiledDhash.byteCount)
        #expect(TiledDhash(data: normalized.tiledDhash) != nil)
        #expect(normalized.preview != nil)

        let outPNG = normalized.withUnsafePNGBytes { Data($0) }
        #expect(StrippedPNGEncoder.hasPNGSignature(outPNG))
        let chunks = Self.pngChunkNames(outPNG)
        #expect(chunks.first == "IHDR")
        #expect(chunks.last == "IEND")
        #expect(chunks.contains("IDAT"))
        #expect(Set(chunks).isSubset(of: ["IHDR", "PLTE", "tRNS", "IDAT", "IEND"]))
        for forbidden in ["eXIf", "iCCP", "tEXt", "iTXt", "zTXt", "tIME"] {
            #expect(!chunks.contains(forbidden), "unexpected metadata chunk \(forbidden)")
        }

        // Output bytes must not carry any GPS, EXIF, camera model, or ICC marker strings.
        for secretMarker in [
            "SECRET_EXIF_COMMENT_MARKER",
            "GPS_SAN_FRANCISCO_MARKER",
            "SecretCameraModel",
            "SyntheticCam",
            "Display P3",
            "37.7749",
            "122.4194",
        ] {
            #expect(outPNG.range(of: Data(secretMarker.utf8)) == nil, "leaked metadata string \(secretMarker)")
        }

        let outSource = try #require(CGImageSourceCreateWithData(outPNG as CFData, nil))
        let outProps = try #require(CGImageSourceCopyPropertiesAtIndex(outSource, 0, nil) as? [CFString: Any])
        #expect(outProps[kCGImagePropertyGPSDictionary] == nil)
        #expect(outProps[kCGImagePropertyExifDictionary] == nil)

        // Vision OCR ran on the canonical RedactedBitmap.
        #expect(normalized.ocr.status == .ok)
        let joinedOCR = normalized.ocr.lines.map(\.t).joined(separator: "\n")
        #expect(joinedOCR.contains("Keep Apple Pay above the card form"), "unexpected OCR output: \(joinedOCR)")

        // Scrubbing zeroizes the exact stripped PNG backing buffer in place.
        let backingPtr: UnsafePointer<UInt8> = try normalized.withUnsafePNGBytes { raw in
            try #require(raw.baseAddress?.assumingMemoryBound(to: UInt8.self))
        }
        let byteCount = normalized.pngByteCount
        #expect(byteCount > 0)
        normalized.scrub()
        #expect(normalized.isScrubbed)
        #expect(normalized.pngByteCount == 0)
        #expect(normalized.pngBase64EncodedString().isEmpty)
        for i in 0..<byteCount {
            #expect(backingPtr[i] == 0, "expected stripped PNG byte at \(i) to be scrubbed")
        }
    }

    @Test func exifOrientationTransformIsHonoredAndOriginalDimsMatchPostTransform() async throws {
        let cgImage = try Self.renderP3TextImage(width: 600, height: 300, text: "Rotated", fontSize: 32)
        // Orientation 6 = 90 deg CW: display dimensions swap from 600x300 to 300x600.
        let rotatedJPEG = try Self.makeSyntheticJPEGWithMetadata(image: cgImage, orientation: 6)

        let normalized = try await ImageNormalizer.normalize(data: rotatedJPEG) { _ in
            OCRResult(status: .ok, lines: [])
        }
        defer { normalized.scrub() }

        #expect(normalized.width == 300)
        #expect(normalized.height == 600)
        #expect(normalized.originalWidth == 300)
        #expect(normalized.originalHeight == 600)
        #expect(normalized.tiledDhash.count == TiledDhash.byteCount)
    }

    @Test func transparentPNGWithDarkTextIsWhiteFlattenedAndOCRRecognized() async throws {
        await VisionTestWarmup.ensureWarmed()

        let width = 880
        let height = 220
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
        ctx.clear(CGRect(x: 0, y: 0, width: width, height: height))

        let font = CTFontCreateWithName("Helvetica-Bold" as CFString, 36, nil)
        let dark = try #require(CGColor(colorSpace: space, components: [0.05, 0.05, 0.05, 1.0]))
        let attrs: [CFString: Any] = [
            kCTFontAttributeName: font,
            kCTForegroundColorAttributeName: dark,
        ]
        let attrStr = CFAttributedStringCreate(nil, "Keep Apple Pay visible" as CFString, attrs as CFDictionary)!
        ctx.textPosition = CGPoint(x: 40, y: 90)
        CTLineDraw(CTLineCreateWithAttributedString(attrStr), ctx)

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

        let normalized = try await ImageNormalizer.normalize(data: rawPNG as Data, ocrTimeout: .seconds(15))
        defer { normalized.scrub() }

        #expect(normalized.width == width)
        #expect(normalized.height == height)
        #expect(normalized.ocr.status == .ok)
        let joined = normalized.ocr.lines.map(\.t).joined(separator: "\n")
        #expect(joined.contains("Keep Apple Pay visible"), "transparent PNG must flatten onto white for OCR, got: \(joined)")

        // Verify top-left transparent corner flattened to opaque white (255, 255, 255, 255).
        let outPNG = normalized.withUnsafePNGBytes { Data($0) }
        let outSource = try #require(CGImageSourceCreateWithData(outPNG as CFData, nil))
        let decoded = try #require(CGImageSourceCreateImageAtIndex(outSource, 0, nil))
        var corner = [UInt8](repeating: 0, count: 4)
        try corner.withUnsafeMutableBytes { raw in
            let sampleCtx = try #require(CGContext(
                data: raw.baseAddress,
                width: 1,
                height: 1,
                bitsPerComponent: 8,
                bytesPerRow: 4,
                space: space,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ))
            sampleCtx.draw(decoded, in: CGRect(x: 0, y: 0, width: width, height: height))
        }
        #expect(corner == [255, 255, 255, 255])
    }

    @Test func rejectsOversizedDimensionHeadersBeforePixelDecode() async throws {
        // 1. Synthetic PNG header declaring 8000x5000 (40M px > 33_177_600).
        let pngBomb = Self.syntheticPNGHeaderOnly(width: 8000, height: 5000)
        await #expect(throws: ImageNormalizerError.dimensionsTooLarge) {
            _ = try await ImageNormalizer.normalize(data: pngBomb) { _ in
                Issue.record("OCR must never run on an oversized dimension header")
                return OCRResult(status: .failed)
            }
        }

        // 2. Synthetic JPEG SOF0 header declaring 8000x5000 (40M px > 33_177_600) tested through ImageIO properties.
        let jpegBomb = try Self.syntheticJPEGWithSOFDimensions(width: 8000, height: 5000)
        await #expect(throws: ImageNormalizerError.dimensionsTooLarge) {
            _ = try await ImageNormalizer.normalize(data: jpegBomb) { _ in
                Issue.record("OCR must never run on an oversized JPEG header")
                return OCRResult(status: .failed)
            }
        }

        // 3. Garbage non-image data -> unsupportedOrInvalidImage.
        await #expect(throws: ImageNormalizerError.unsupportedOrInvalidImage) {
            _ = try await ImageNormalizer.normalize(data: Data("not an image".utf8)) { _ in
                OCRResult(status: .failed)
            }
        }
    }

    @Test func rejectsSymlinkDirectoryFifoAndOversizedFileURLsViaLstat() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("fatfish-image-normalizer-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let cgImage = try Self.renderP3TextImage(width: 400, height: 160, text: "Regular file", fontSize: 28)
        let jpeg = try Self.makeSyntheticJPEGWithMetadata(image: cgImage)
        let realURL = dir.appendingPathComponent("real.jpg")
        try jpeg.write(to: realURL)

        // Regular file succeeds and strips metadata.
        let ok = try await ImageNormalizer.normalize(url: realURL) { _ in
            OCRResult(status: .ok, lines: [OCRLine(t: "Regular file", c: 0.99)])
        }
        #expect(ok.width == 400)
        #expect(ok.height == 160)
        #expect(ok.tiledDhash.count == TiledDhash.byteCount)
        ok.scrub()

        // Symlinked file URL is rejected via lstat before reading.
        let symlinkURL = dir.appendingPathComponent("link.jpg")
        try FileManager.default.createSymbolicLink(at: symlinkURL, withDestinationURL: realURL)
        await #expect(throws: ImageNormalizerError.symlinkOrSpecialFile) {
            _ = try await ImageNormalizer.normalize(url: symlinkURL) { _ in OCRResult(status: .failed) }
        }

        // Directory URL is rejected via lstat.
        await #expect(throws: ImageNormalizerError.symlinkOrSpecialFile) {
            _ = try await ImageNormalizer.normalize(url: dir) { _ in OCRResult(status: .failed) }
        }

        // Named FIFO is rejected immediately via lstat without blocking.
        let fifoURL = dir.appendingPathComponent("pipe.png")
        #expect(Darwin.mkfifo(fifoURL.path, 0o600) == 0)
        await #expect(throws: ImageNormalizerError.symlinkOrSpecialFile) {
            _ = try await ImageNormalizer.normalize(url: fifoURL) { _ in OCRResult(status: .failed) }
        }

        // Oversized (> 32 MiB) sparse regular file is rejected via lstat before reading.
        let oversizedURL = dir.appendingPathComponent("huge.png")
        let fd = Darwin.open(oversizedURL.path, O_CREAT | O_WRONLY | O_TRUNC | O_CLOEXEC, 0o600)
        #expect(fd >= 0)
        #expect(Darwin.ftruncate(fd, off_t(ImageNormalizer.maxInputBytes + 1)) == 0)
        Darwin.close(fd)
        await #expect(throws: ImageNormalizerError.fileTooLarge) {
            _ = try await ImageNormalizer.normalize(url: oversizedURL) { _ in OCRResult(status: .failed) }
        }
    }

    @Test func voiceDictationGuardRefusesWhenDisabledAndEnforcesSecurityInvariant8() async throws {
        // 1. Pure guard refuses immediately when voiceNotesEnabled == false without running startAction.
        #expect(!VoiceNoteGate.mayStart(voiceNotesEnabled: false))
        #expect(VoiceNoteGate.mayStart(voiceNotesEnabled: true))

        var invokedWhenDisabled = false
        let disabledDecision = await VoiceNoteGate.authorizeStart(voiceNotesEnabled: false) {
            invokedWhenDisabled = true
        }
        #expect(disabledDecision == .disabled)
        #expect(!invokedWhenDisabled)

        var invokedWhenEnabled = false
        let enabledDecision = await VoiceNoteGate.authorizeStart(voiceNotesEnabled: true) {
            invokedWhenEnabled = true
        }
        #expect(enabledDecision == .allowed)
        #expect(invokedWhenEnabled)

        // 2. Draft composer streams pass-1 words, replaces with pass-2 sentences, and preserves edits.
        var composer = VoiceNoteTranscriptComposer()
        composer.reset(baseText: "Standup:")
        #expect(composer.appendVolatileWord("ship") == "Standup: ship")
        #expect(composer.appendVolatileWord("today") == "Standup: ship today")
        #expect(composer.commitSentence("Ship today.") == "Standup: Ship today.")
        #expect(composer.appendVolatileWord("next") == "Standup: Ship today. next")
        // Manual edit inside TextEditor rebases cleanly instead of clobbering user typing.
        composer.reconcileExternalText("Standup: Ship tomorrow.")
        #expect(composer.commitSentence("Check metrics.") == "Standup: Ship tomorrow. Check metrics.")

        // 3. Source-level Security Invariant #8 audit on App/ voice dictation files & project.yml.
        let root = Self.repoRoot()
        let controllerSrc = try String(
            contentsOf: root.appendingPathComponent("native/FatfishApp/App/VoiceNoteController.swift"),
            encoding: .utf8
        )
        #expect(controllerSrc.contains("VoiceNoteGate.authorizeStart(voiceNotesEnabled: enabled)"))
        #expect(controllerSrc.contains("OnboardSpeechCapture("))
        for forbidden in ["AVAudioFile", "AVAudioRecorder", "AVCaptureDevice", "SFSpeechRecognizer", "write(to:"] {
            #expect(!controllerSrc.contains(forbidden), "VoiceNoteController must not reference \(forbidden)")
        }

        let quickNoteSrc = try String(
            contentsOf: root.appendingPathComponent("native/FatfishApp/App/QuickNoteView.swift"),
            encoding: .utf8
        )
        #expect(quickNoteSrc.contains("if model.voiceNotesEnabled"))
        #expect(quickNoteSrc.contains("voice.stop()"))
        #expect(!quickNoteSrc.contains(".onAppear { voice"))

        let settingsSrc = try String(
            contentsOf: root.appendingPathComponent("native/FatfishApp/App/SettingsSheetView.swift"),
            encoding: .utf8
        )
        #expect(settingsSrc.contains("Voice dictation in New Note"))
        #expect(settingsSrc.contains("Turn speech into words on this Mac. Audio is never saved."))
        #expect(settingsSrc.contains("$model.voiceNotesEnabled"))
        #expect(!settingsSrc.contains("VoiceNoteController"))

        let projectYml = try String(
            contentsOf: root.appendingPathComponent("native/FatfishApp/project.yml"),
            encoding: .utf8
        )
        #expect(projectYml.contains("explaining a task or dictating a note into words, on this Mac"))
        #expect(projectYml.contains("explaining a task or dictating a note on this Mac only"))
    }
}
