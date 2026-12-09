import CoreGraphics
import Darwin
import Foundation
import ImageIO
import UniformTypeIdentifiers
import Vision
import os

/// Status reported by `VisionOCR` in `CaptureJson.ocr` and `--ocr-stdin` output.
public enum OCRStatus: String, Codable, Equatable, Sendable {
    case ok
    case timeout
    case failed
    case tooLarge = "too_large"
}

/// One recognized text line in reading order with its Vision confidence in `[0, 1]`.
public struct OCRLine: Codable, Equatable, Sendable {
    public let t: String
    public let c: Float

    public init(t: String, c: Float) {
        self.t = t
        self.c = c
    }
}

/// Wire payload matching `CaptureJson` v1 additive `ocr` field and `--ocr-stdin` JSON output.
public struct OCRResult: Codable, Equatable, Sendable {
    public static let currentVersion = 1
    public static let engineName = "vn-text/3"

    public let v: Int
    public let engine: String
    public let status: OCRStatus
    public let lines: [OCRLine]

    public init(
        v: Int = currentVersion,
        engine: String = engineName,
        status: OCRStatus,
        lines: [OCRLine] = []
    ) {
        self.v = v
        self.engine = engine
        self.status = status
        self.lines = lines
    }
}

/// On-device macOS Vision OCR (`VNRecognizeTextRequest` revision 3) with hard wall-clock timeout,
/// strict pixel/byte bounds, reading-order sorting, and zero network access.
public enum VisionOCR {
    /// Hard wall-clock deadline for a single Vision OCR request.
    public static let defaultTimeout: Duration = .milliseconds(400)
    /// Maximum number of recognized lines emitted before capping.
    public static let maxLines = 400
    /// Maximum total UTF-8 byte length across all emitted line texts (`64 KiB`).
    public static let maxTotalUTF8Bytes = 64 * 1024
    /// Maximum encoded PNG payload size accepted by `recognize(pngData:)` and `--ocr-stdin` (`16 MiB`).
    public static let maxEncodedPNGBytes = 16 * 1024 * 1024
    /// Maximum decoded input pixel count (`7680 * 4320`, matching Rust `MAX_ORIGINAL_PIXELS`).
    public static let maxInputPixels: Int64 = 33_177_600

    private static let readChunkBytes = 65_536
    private static let workerQueue = DispatchQueue(
        label: "org.fatfish.vision-ocr.worker",
        qos: .userInitiated,
        attributes: .concurrent
    )
    private static let asyncDispatchQueue = DispatchQueue(
        label: "org.fatfish.vision-ocr.dispatch",
        qos: .userInitiated,
        attributes: .concurrent
    )

    /// Result of processing raw PNG bytes from `--ocr-stdin`, pairing the JSON result with the
    /// CLI exit status (`0` for valid/too_large/timeout/vision-failed PNGs, `1` for empty or
    /// malformed non-PNG input).
    public struct StdinOutcome: Equatable, Sendable {
        public let result: OCRResult
        public let exitCode: Int32

        public init(result: OCRResult, exitCode: Int32) {
            self.result = result
            self.exitCode = exitCode
        }
    }

    package struct PositionedText: Equatable, Sendable {
        package let text: String
        package let confidence: Float
        package let boundingBox: CGRect

        package init(text: String, confidence: Float, boundingBox: CGRect) {
            self.text = text
            self.confidence = confidence
            self.boundingBox = boundingBox
        }
    }

    package typealias PerformOCR = @Sendable (VNRecognizeTextRequest, CGImage) throws -> [OCRLine]

    private final class RequestBox: @unchecked Sendable {
        let request: VNRecognizeTextRequest
        init(_ request: VNRecognizeTextRequest) { self.request = request }
    }

    private final class ImageBox: @unchecked Sendable {
        let image: CGImage
        init(_ image: CGImage) { self.image = image }
    }

    private struct TimeoutState: Sendable {
        var result: OCRResult?
    }

    private enum PNGDecodeOutcome {
        case decoded(RedactedBitmap)
        case tooLarge
        case malformed
    }

    /// Configures a strictly on-device `VNRecognizeTextRequest` revision 3.
    package static func makeTextRequest() -> VNRecognizeTextRequest {
        let request = VNRecognizeTextRequest()
        request.revision = VNRecognizeTextRequestRevision3
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = false
        request.automaticallyDetectsLanguage = false
        return request
    }

    /// Runs strictly on-device Vision OCR on `cgImage` with a hard wall-clock `timeout`.
    /// Cancels the Vision request cleanly and returns `OCRStatus.timeout` if the deadline elapses.
    public static func recognize(
        cgImage: CGImage,
        timeout: Duration = defaultTimeout
    ) -> OCRResult {
        recognize(cgImage: cgImage, timeout: timeout, perform: defaultPerform)
    }

    /// Runs strictly on-device Vision OCR on a canonical `RedactedBitmap` without copying pixels.
    public static func recognize(
        bitmap: RedactedBitmap,
        timeout: Duration = defaultTimeout
    ) -> OCRResult {
        guard !bitmap.pixels.isEmpty else {
            return OCRResult(status: .failed)
        }
        return recognize(cgImage: bitmap.cgImage, timeout: timeout, perform: defaultPerform)
    }

    /// Runs Vision OCR off `@MainActor` and off Swift's cooperative thread pool.
    public static func recognizeAsync(
        cgImage: CGImage,
        timeout: Duration = defaultTimeout
    ) async -> OCRResult {
        let imageBox = ImageBox(cgImage)
        return await withCheckedContinuation { continuation in
            asyncDispatchQueue.async {
                continuation.resume(returning: recognize(cgImage: imageBox.image, timeout: timeout))
            }
        }
    }

    /// Runs Vision OCR on a canonical `RedactedBitmap` off `@MainActor` and the cooperative pool.
    public static func recognizeAsync(
        bitmap: RedactedBitmap,
        timeout: Duration = defaultTimeout
    ) async -> OCRResult {
        await withCheckedContinuation { continuation in
            asyncDispatchQueue.async {
                continuation.resume(returning: recognize(bitmap: bitmap, timeout: timeout))
            }
        }
    }

    /// Validates bounds (`<= 16 MiB` encoded, `<= 33_177_600` pixels), decodes PNG via
    /// `CGImageSource`, redraws to a canonical sRGB `RedactedBitmap` fitted to `<= 1568 px`,
    /// runs on-device Vision OCR, and scrubs intermediate pixel buffers on exit.
    public static func recognize(
        pngData: Data,
        timeout: Duration = defaultTimeout
    ) -> OCRResult {
        processPNGData(pngData, timeout: timeout).result
    }

    /// Processes PNG bytes for `--ocr-stdin`, distinguishing malformed/non-PNG input (`exitCode: 1`)
    /// from oversized inputs (`status: .tooLarge`, `exitCode: 0`) and valid PNG OCR results (`exitCode: 0`).
    public static func processPNGData(
        _ pngData: Data,
        timeout: Duration = defaultTimeout
    ) -> StdinOutcome {
        if pngData.count > maxEncodedPNGBytes {
            return StdinOutcome(result: OCRResult(status: .tooLarge), exitCode: 0)
        }
        guard !pngData.isEmpty, StrippedPNGEncoder.hasPNGSignature(pngData) else {
            return StdinOutcome(result: OCRResult(status: .failed), exitCode: 1)
        }
        return pngData.withUnsafeBytes { raw in
            processRawPNG(raw, timeout: timeout)
        }
    }

    /// Encodes an `OCRResult` as a single deterministic compact JSON line ending in `\n`
    /// (sorted keys, no escaped slashes).
    public static func encodeJSONLine(_ result: OCRResult) -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.withoutEscapingSlashes, .sortedKeys]
        var data = (try? encoder.encode(result)) ?? Data("{\"engine\":\"vn-text/3\",\"lines\":[],\"status\":\"failed\",\"v\":1}".utf8)
        data.append(0x0A)
        return data
    }

    /// Implements headless `--ocr-stdin`: reads raw PNG bytes from `input` capped strictly at
    /// `16 MiB`, validates PNG signature and dimensions, runs on-device Vision OCR, writes ONE
    /// JSON line to `output`, flushes `stdout`, and scrubs all input/pixel/output buffers in place.
    public static func runStdin(
        input: FileHandle = .standardInput,
        output: FileHandle = .standardOutput,
        timeout: Duration = defaultTimeout
    ) -> Int32 {
        var chunks: [ScrubbedData] = []
        defer {
            for chunk in chunks {
                chunk.scrub()
            }
        }

        var totalBytes = 0
        var exceededLimit = false

        while true {
            let remaining = (maxEncodedPNGBytes + 1) - totalBytes
            let toRead = min(readChunkBytes, remaining)
            let readResult: Data?
            do {
                readResult = try input.read(upToCount: toRead)
            } catch {
                return writeOutcome(StdinOutcome(result: OCRResult(status: .failed), exitCode: 1), to: output)
            }
            guard var rawChunk = readResult, !rawChunk.isEmpty else {
                break
            }
            totalBytes += rawChunk.count
            if totalBytes > maxEncodedPNGBytes {
                scrubData(&rawChunk)
                exceededLimit = true
                break
            }
            chunks.append(ScrubbedData(consuming: &rawChunk))
        }

        if exceededLimit {
            return writeOutcome(StdinOutcome(result: OCRResult(status: .tooLarge), exitCode: 0), to: output)
        }
        if totalBytes == 0 {
            return writeOutcome(StdinOutcome(result: OCRResult(status: .failed), exitCode: 1), to: output)
        }

        let inputBuffer = ScrubbedData(byteCount: totalBytes) { dst in
            guard let dstBase = dst.baseAddress else { return }
            var offset = 0
            for chunk in chunks {
                chunk.withUnsafeBytes { src in
                    if let srcBase = src.baseAddress, src.count > 0 {
                        (dstBase + offset).copyMemory(from: srcBase, byteCount: src.count)
                        offset += src.count
                    }
                }
            }
        }
        for chunk in chunks {
            chunk.scrub()
        }
        chunks.removeAll(keepingCapacity: false)
        defer { inputBuffer.scrub() }

        let decoded: PNGDecodeOutcome = inputBuffer.withUnsafeBytes { raw in
            decodePNGToBitmap(raw)
        }
        // Scrub raw stdin PNG bytes immediately once decoded into `RedactedBitmap`.
        inputBuffer.scrub()

        let outcome: StdinOutcome
        switch decoded {
        case .tooLarge:
            outcome = StdinOutcome(result: OCRResult(status: .tooLarge), exitCode: 0)
        case .malformed:
            outcome = StdinOutcome(result: OCRResult(status: .failed), exitCode: 1)
        case .decoded(let bitmap):
            defer { bitmap.scrub() }
            let ocr = recognize(bitmap: bitmap, timeout: timeout)
            outcome = StdinOutcome(result: ocr, exitCode: 0)
        }

        return writeOutcome(outcome, to: output)
    }

    package static func recognize(
        cgImage: CGImage,
        timeout: Duration = defaultTimeout,
        perform: @escaping PerformOCR
    ) -> OCRResult {
        guard let deadline = dispatchTimeout(for: timeout) else {
            return OCRResult(status: .timeout)
        }

        let requestBox = RequestBox(makeTextRequest())
        let imageBox = ImageBox(cgImage)
        let state = OSAllocatedUnfairLock(initialState: TimeoutState(result: nil))
        let done = DispatchSemaphore(value: 0)

        workerQueue.async {
            let outcome: OCRResult = autoreleasepool {
                do {
                    let lines = try perform(requestBox.request, imageBox.image)
                    return OCRResult(status: .ok, lines: lines)
                } catch {
                    return OCRResult(status: .failed)
                }
            }
            let shouldSignal = state.withLock { box -> Bool in
                guard box.result == nil else { return false }
                box.result = outcome
                return true
            }
            if shouldSignal {
                done.signal()
            }
        }

        if done.wait(timeout: deadline) == .timedOut {
            let result = state.withLock { box -> OCRResult in
                if let finished = box.result {
                    return finished
                }
                let timeoutResult = OCRResult(status: .timeout)
                box.result = timeoutResult
                return timeoutResult
            }
            if result.status == .timeout {
                requestBox.request.cancel()
            }
            return result
        }

        return state.withLock { $0.result ?? OCRResult(status: .failed) }
    }

    /// Sorts positioned observations into reading order (top-to-bottom, left-to-right in Vision's
    /// bottom-left normalized coordinate space) and caps output at `maxLines` (400) and
    /// `maxTotalUTF8Bytes` (64 KiB) without filtering content.
    package static func sortAndCapLines(_ items: [PositionedText]) -> [OCRLine] {
        guard !items.isEmpty else { return [] }

        // Step 1: strict total order top-to-bottom (`midY` descending), then left-to-right (`minX` ascending).
        let sortedByY = items.sorted { lhs, rhs in
            let lMidY = lhs.boundingBox.midY
            let rMidY = rhs.boundingBox.midY
            if lMidY != rMidY { return lMidY > rMidY }
            if lhs.boundingBox.minX != rhs.boundingBox.minX { return lhs.boundingBox.minX < rhs.boundingBox.minX }
            return lhs.boundingBox.maxY > rhs.boundingBox.maxY
        }

        // Step 2: group observations that vertically overlap the current visual row (>= 50% of the
        // smaller box height) and sort each visual row left-to-right (`minX` ascending).
        var ordered: [PositionedText] = []
        ordered.reserveCapacity(min(sortedByY.count, maxLines))

        var currentRow: [PositionedText] = [sortedByY[0]]
        var anchorTop = sortedByY[0].boundingBox.maxY
        var anchorBottom = sortedByY[0].boundingBox.minY
        var anchorHeight = max(sortedByY[0].boundingBox.height, 0)

        func flushRow() {
            if currentRow.count > 1 {
                currentRow.sort { lhs, rhs in
                    if lhs.boundingBox.minX != rhs.boundingBox.minX {
                        return lhs.boundingBox.minX < rhs.boundingBox.minX
                    }
                    return lhs.boundingBox.midY > rhs.boundingBox.midY
                }
            }
            ordered.append(contentsOf: currentRow)
            currentRow.removeAll(keepingCapacity: true)
        }

        for item in sortedByY.dropFirst() {
            let box = item.boundingBox
            let itemHeight = max(box.height, 0)
            let minH = min(anchorHeight, itemHeight)
            let overlap = min(anchorTop, box.maxY) - max(anchorBottom, box.minY)
            let sameRow: Bool = if minH > 0 {
                overlap >= 0.5 * minH
            } else {
                abs(box.midY - (anchorTop + anchorBottom) * 0.5) < 1e-6
            }
            if sameRow {
                currentRow.append(item)
            } else {
                flushRow()
                currentRow.append(item)
                anchorTop = box.maxY
                anchorBottom = box.minY
                anchorHeight = itemHeight
            }
        }
        flushRow()

        // Step 3: cap at `maxLines` lines and `maxTotalUTF8Bytes` total UTF-8 bytes.
        var lines: [OCRLine] = []
        lines.reserveCapacity(min(ordered.count, maxLines))
        var totalUTF8Bytes = 0

        for item in ordered {
            guard lines.count < maxLines else { break }
            let text = String(decoding: item.text.utf8, as: UTF8.self)
            guard !text.isEmpty else { continue }
            let confidence: Float = item.confidence.isFinite ? min(max(item.confidence, 0), 1) : 0
            let byteCount = text.utf8.count
            if totalUTF8Bytes + byteCount > maxTotalUTF8Bytes {
                if lines.isEmpty {
                    let truncated = truncateUTF8(text, maxBytes: maxTotalUTF8Bytes)
                    if !truncated.isEmpty {
                        lines.append(OCRLine(t: truncated, c: confidence))
                    }
                }
                break
            }
            lines.append(OCRLine(t: text, c: confidence))
            totalUTF8Bytes += byteCount
        }
        return lines
    }

    private static let defaultPerform: PerformOCR = { request, cgImage in
        let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
        try handler.perform([request])
        let observations = request.results ?? []
        var positioned: [PositionedText] = []
        positioned.reserveCapacity(observations.count)
        for observation in observations {
            guard let candidate = observation.topCandidates(1).first else { continue }
            positioned.append(
                PositionedText(
                    text: candidate.string,
                    confidence: candidate.confidence,
                    boundingBox: observation.boundingBox
                )
            )
        }
        return sortAndCapLines(positioned)
    }

    private static func processRawPNG(_ raw: UnsafeRawBufferPointer, timeout: Duration) -> StdinOutcome {
        switch decodePNGToBitmap(raw) {
        case .tooLarge:
            return StdinOutcome(result: OCRResult(status: .tooLarge), exitCode: 0)
        case .malformed:
            return StdinOutcome(result: OCRResult(status: .failed), exitCode: 1)
        case .decoded(let bitmap):
            defer { bitmap.scrub() }
            let result = recognize(bitmap: bitmap, timeout: timeout)
            return StdinOutcome(result: result, exitCode: 0)
        }
    }

    private static func decodePNGToBitmap(_ raw: UnsafeRawBufferPointer) -> PNGDecodeOutcome {
        if raw.count > maxEncodedPNGBytes {
            return .tooLarge
        }
        guard raw.count >= StrippedPNGEncoder.pngSignature.count,
            let base = raw.baseAddress
        else {
            return .malformed
        }
        let bytes = raw.bindMemory(to: UInt8.self)
        guard StrippedPNGEncoder.hasPNGSignature(bytes) else {
            return .malformed
        }

        // Fast O(1) IHDR pixel-count pre-check before touching ImageIO.
        if let ihdr = parsePNGIHDRDimensions(bytes) {
            if ihdr.width <= 0 || ihdr.height <= 0 {
                return .malformed
            }
            let (pixels, overflow) = Int64(ihdr.width).multipliedReportingOverflow(by: Int64(ihdr.height))
            if overflow || pixels > maxInputPixels {
                return .tooLarge
            }
        }

        return autoreleasepool {
            let noCopy = Data(
                bytesNoCopy: UnsafeMutableRawPointer(mutating: base),
                count: raw.count,
                deallocator: .none
            )
            let sourceOptions: [CFString: Any] = [
                kCGImageSourceShouldCache: false,
                kCGImageSourceTypeIdentifierHint: UTType.png.identifier as CFString,
            ]
            guard let source = CGImageSourceCreateWithData(noCopy as CFData, sourceOptions as CFDictionary),
                CGImageSourceGetCount(source) >= 1,
                let sourceType = CGImageSourceGetType(source) as String?,
                sourceType == UTType.png.identifier,
                let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                let propWidth = props[kCGImagePropertyPixelWidth] as? Int,
                let propHeight = props[kCGImagePropertyPixelHeight] as? Int,
                propWidth > 0, propHeight > 0
            else {
                return .malformed
            }

            let (propPixels, propOverflow) = Int64(propWidth).multipliedReportingOverflow(by: Int64(propHeight))
            if propOverflow || propPixels > maxInputPixels {
                return .tooLarge
            }

            let decodeOptions: [CFString: Any] = [
                kCGImageSourceShouldCache: false,
                kCGImageSourceShouldCacheImmediately: false,
            ]
            guard let cgImage = CGImageSourceCreateImageAtIndex(source, 0, decodeOptions as CFDictionary) else {
                return .malformed
            }
            let (decodedPixels, decodedOverflow) = Int64(cgImage.width).multipliedReportingOverflow(by: Int64(cgImage.height))
            if cgImage.width <= 0 || cgImage.height <= 0 {
                return .malformed
            }
            if decodedOverflow || decodedPixels > maxInputPixels {
                return .tooLarge
            }

            guard let bitmap = RedactedBitmap(cgImage) else {
                return .malformed
            }
            return .decoded(bitmap)
        }
    }

    /// Reads PNG IHDR width/height directly from bytes 8..24 when present so decompression bombs
    /// are rejected before ImageIO allocates any buffers.
    private static func parsePNGIHDRDimensions(_ bytes: UnsafeBufferPointer<UInt8>) -> (width: Int, height: Int)? {
        // 8-byte signature + 4-byte length + 4-byte "IHDR" + 4-byte width + 4-byte height = 24 bytes.
        guard bytes.count >= 24 else { return nil }
        let length =
            (UInt32(bytes[8]) << 24)
            | (UInt32(bytes[9]) << 16)
            | (UInt32(bytes[10]) << 8)
            | UInt32(bytes[11])
        guard length >= 13,
            bytes[12] == 0x49, bytes[13] == 0x48, bytes[14] == 0x44, bytes[15] == 0x52
        else { return nil }
        let w =
            (UInt32(bytes[16]) << 24)
            | (UInt32(bytes[17]) << 16)
            | (UInt32(bytes[18]) << 8)
            | UInt32(bytes[19])
        let h =
            (UInt32(bytes[20]) << 24)
            | (UInt32(bytes[21]) << 16)
            | (UInt32(bytes[22]) << 8)
            | UInt32(bytes[23])
        return (Int(w), Int(h))
    }

    private static func writeOutcome(_ outcome: StdinOutcome, to output: FileHandle) -> Int32 {
        var line = encodeJSONLine(outcome.result)
        defer { scrubData(&line) }
        do {
            try output.write(contentsOf: line)
        } catch {
            return 1
        }
        if output.fileDescriptor == STDOUT_FILENO {
            Darwin.fflush(Darwin.stdout)
        }
        return outcome.exitCode
    }

    private static func dispatchTimeout(for duration: Duration) -> DispatchTime? {
        let components = duration.components
        if components.seconds < 0 || (components.seconds == 0 && components.attoseconds <= 0) {
            return nil
        }
        let nanosFromAtto = components.attoseconds / 1_000_000_000
        let maxSeconds = Int64.max / 1_000_000_000
        if components.seconds >= maxSeconds {
            return .distantFuture
        }
        let totalNanos = components.seconds * 1_000_000_000 + nanosFromAtto
        if totalNanos <= 0 {
            return nil
        }
        let clamped = Int(min(totalNanos, Int64(Int.max)))
        return .now() + .nanoseconds(clamped)
    }

    /// Runs a one-shot background Vision warm-up on a tiny synthetic opaque bitmap so macOS
    /// compiles the on-device Neural Engine text model once after app launch (avoiding cold-compile
    /// timeouts on the first hotkey capture or `--ocr-stdin` call). Never reads user data or disk.
    public static func warmUpInBackground() {
        DispatchQueue.global(qos: .utility).async {
            guard let space = CGColorSpace(name: CGColorSpace.sRGB),
                let ctx = CGContext(
                    data: nil,
                    width: 64,
                    height: 32,
                    bitsPerComponent: 8,
                    bytesPerRow: 0,
                    space: space,
                    bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
                )
            else { return }
            if let white = CGColor(colorSpace: space, components: [1, 1, 1, 1]) {
                ctx.setFillColor(white)
                ctx.fill(CGRect(x: 0, y: 0, width: 64, height: 32))
            }
            guard let cgImage = ctx.makeImage(),
                let bitmap = RedactedBitmap(cgImage)
            else { return }
            defer { bitmap.scrub() }
            _ = recognize(bitmap: bitmap, timeout: .seconds(120))
        }
    }

    private static func truncateUTF8(_ text: String, maxBytes: Int) -> String {
        guard maxBytes > 0 else { return "" }
        if text.utf8.count <= maxBytes { return text }
        var used = 0
        var end = text.startIndex
        for idx in text.indices {
            let charBytes = text[idx].utf8.count
            if used + charBytes > maxBytes { break }
            used += charBytes
            end = text.index(after: idx)
        }
        return String(text[..<end])
    }
}
