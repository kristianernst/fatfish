import AppKit
import CoreGraphics
import Darwin
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Errors returned by `ImageNormalizer` when validating, reading, or normalizing a user-provided image.
public enum ImageNormalizerError: Error, Equatable, Sendable {
    case invalidFileURL
    case symlinkOrSpecialFile
    case fileTooLarge
    case unreadableFile
    case unsupportedOrInvalidImage
    case dimensionsTooLarge
    case encodingFailed

    public var sentence: String {
        switch self {
        case .invalidFileURL, .symlinkOrSpecialFile:
            "That file couldn't be opened"
        case .fileTooLarge:
            "That image is too large to attach (32 MB limit)"
        case .unreadableFile:
            "That image file couldn't be read"
        case .unsupportedOrInvalidImage:
            "That image couldn't be read"
        case .dimensionsTooLarge:
            "That image is too large to scan"
        case .encodingFailed:
            "That image couldn't be prepared"
        }
    }
}

/// A validated, EXIF/GPS/ICC-stripped, white-flattened sRGB PNG image paired with its
/// `TiledDhash`, on-device `VisionOCR` transcript, dimensions, and compact preview thumbnail.
///
/// The stripped PNG bytes live in a single-owner CoW-free `ScrubbedData` allocation; callers
/// should call `scrub()` once the JSON stdin payload has been encoded (or when discarding the
/// attachment) so pixels are deterministically zeroized in place via `memset_s`.
public struct NormalizedImage: Sendable {
    internal let pngData: ScrubbedData
    public let width: Int
    public let height: Int
    public let originalWidth: Int
    public let originalHeight: Int
    public let tiledDhash: Data
    public let ocr: OCRResult
    public let preview: NSImage?

    internal init(
        pngData: ScrubbedData,
        width: Int,
        height: Int,
        originalWidth: Int,
        originalHeight: Int,
        tiledDhash: Data,
        ocr: OCRResult,
        preview: NSImage?
    ) {
        self.pngData = pngData
        self.width = width
        self.height = height
        self.originalWidth = originalWidth
        self.originalHeight = originalHeight
        self.tiledDhash = tiledDhash
        self.ocr = ocr
        self.preview = preview
    }

    public var pngByteCount: Int { pngData.count }
    public var isScrubbed: Bool { pngData.isEmpty }

    /// Zero-copy read access to the stripped PNG bytes. Returns an empty buffer after `scrub()`.
    public func withUnsafePNGBytes<R>(_ body: (UnsafeRawBufferPointer) throws -> R) rethrows -> R {
        try pngData.withUnsafeBytes(body)
    }

    /// Base64-encodes the stripped PNG bytes directly from `ScrubbedData`, scrubbing intermediate
    /// base64 buffers before returning.
    public func pngBase64EncodedString() -> String {
        pngData.base64EncodedString()
    }

    /// Zeroizes the stripped PNG backing buffer in place via `memset_s`.
    public func scrub() {
        pngData.scrub()
    }

    /// Synthetic normalized image metadata + preview thumbnail for deterministic snapshot plates
    /// and headless QA checks (no file I/O, no real pixels).
    public static func syntheticPreview(
        width: Int,
        height: Int,
        preview: NSImage?,
        ocrLines: [OCRLine] = []
    ) -> NormalizedImage {
        NormalizedImage(
            pngData: ScrubbedData(byteCount: 0) { _ in },
            width: width,
            height: height,
            originalWidth: width,
            originalHeight: height,
            tiledDhash: Data(),
            ocr: OCRResult(status: .ok, lines: ocrLines),
            preview: preview
        )
    }
}

/// Normalizes user-provided images (PNG, JPEG, HEIC, TIFF, WebP, etc.) off `@MainActor` with:
/// - `lstat` + `O_NOFOLLOW` + `fstat` regular-file verification and `<= 32 MiB` cap before read
/// - Decompression-bomb dimension/pixel guard (`<= 33_177_600` px) before pixel decode
/// - Orientation-aware thumbnail decode capped at `<= 1568 px` (`StrippedPNGEncoder.maxLongEdge`)
/// - Canonical sRGB white-flattened `RedactedBitmap` shared across `TiledDhash`, stripped PNG
///   encoding (`IHDR`/`PLTE`/`tRNS`/`IDAT`/`IEND` only; zero EXIF/GPS/IPTC/TIFF/ICC metadata),
///   and on-device `VisionOCR` (15 s timeout), scrubbing all raw and pixel buffers in place.
public enum ImageNormalizer {
    /// Maximum raw input image file or pasteboard byte size (`32 MiB`).
    public static let maxInputBytes = 32 * 1024 * 1024
    /// Maximum decoded input pixel count (`7680 * 4320`, matching `VisionOCR.maxInputPixels`).
    public static let maxInputPixels: Int64 = VisionOCR.maxInputPixels
    /// Maximum input dimension along either axis (matching Rust `MAX_IMAGE_DIM`).
    public static let maxInputDimension = 16_384
    /// Maximum stored long edge (`1568 px`).
    public static let maxLongEdge = StrippedPNGEncoder.maxLongEdge
    /// Wall-clock deadline for on-device Vision OCR on user-attached images.
    public static let defaultOCRTimeout: Duration = .seconds(15)
    /// Compact preview thumbnail long edge in pixels (decoded from stripped PNG).
    public static let previewMaxPixelSize = 256

    private static let readChunkBytes = 65_536

    private struct PreparedBitmap: Sendable {
        let bitmap: RedactedBitmap
        let originalWidth: Int
        let originalHeight: Int
    }

    /// Zeroizes a uniquely-owned `Data` buffer in place via `memset_s`.
    public static func scrub(_ data: inout Data) {
        scrubData(&data)
    }

    /// Safely reads and normalizes an image file URL off `@MainActor`, rejecting symlinks, FIFOs,
    /// directories, oversized files (`> 32 MiB`), and decompression bombs before decoding pixels.
    public static func normalize(
        url: URL,
        ocrTimeout: Duration = defaultOCRTimeout
    ) async throws(ImageNormalizerError) -> NormalizedImage {
        try await normalize(url: url) { bitmap in
            await VisionOCR.recognizeAsync(bitmap: bitmap, timeout: ocrTimeout)
        }
    }

    /// Normalizes arbitrary ImageIO-supported image bytes off `@MainActor`.
    public static func normalize(
        data: Data,
        ocrTimeout: Duration = defaultOCRTimeout
    ) async throws(ImageNormalizerError) -> NormalizedImage {
        try await normalize(data: data) { bitmap in
            await VisionOCR.recognizeAsync(bitmap: bitmap, timeout: ocrTimeout)
        }
    }

    /// Normalizes image bytes off `@MainActor`, consuming and zeroizing the caller's `Data` buffer
    /// immediately once copied into a `ScrubbedData` allocation.
    public static func normalize(
        consuming data: inout Data,
        ocrTimeout: Duration = defaultOCRTimeout
    ) async throws(ImageNormalizerError) -> NormalizedImage {
        guard !data.isEmpty else {
            scrubData(&data)
            throw .unsupportedOrInvalidImage
        }
        guard data.count <= maxInputBytes else {
            scrubData(&data)
            throw .fileTooLarge
        }
        let raw = ScrubbedData(consuming: &data)
        return try await normalize(scrubbedInput: raw) { bitmap in
            await VisionOCR.recognizeAsync(bitmap: bitmap, timeout: ocrTimeout)
        }
    }

    package static func normalize(
        url: URL,
        recognizeOCR: @escaping @Sendable (RedactedBitmap) async -> OCRResult
    ) async throws(ImageNormalizerError) -> NormalizedImage {
        let preparedResult: Result<PreparedBitmap, ImageNormalizerError> = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: readAndPrepareFile(at: url))
            }
        }
        let prepared = try preparedResult.get()
        return try await finishNormalization(prepared, recognizeOCR: recognizeOCR)
    }

    package static func normalize(
        data: Data,
        recognizeOCR: @escaping @Sendable (RedactedBitmap) async -> OCRResult
    ) async throws(ImageNormalizerError) -> NormalizedImage {
        guard !data.isEmpty else { throw .unsupportedOrInvalidImage }
        guard data.count <= maxInputBytes else { throw .fileTooLarge }
        let raw = ScrubbedData(copying: data)
        return try await normalize(scrubbedInput: raw, recognizeOCR: recognizeOCR)
    }

    private static func normalize(
        scrubbedInput: ScrubbedData,
        recognizeOCR: @escaping @Sendable (RedactedBitmap) async -> OCRResult
    ) async throws(ImageNormalizerError) -> NormalizedImage {
        let preparedResult: Result<PreparedBitmap, ImageNormalizerError> = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                defer { scrubbedInput.scrub() }
                continuation.resume(returning: prepareBitmap(from: scrubbedInput))
            }
        }
        let prepared = try preparedResult.get()
        return try await finishNormalization(prepared, recognizeOCR: recognizeOCR)
    }

    /// Runs `TiledDhash`, stripped `ScrubbedData` PNG encode, preview decode, and `VisionOCR`
    /// on the exact same `RedactedBitmap`, scrubbing `bitmap` in place on every exit path.
    private static func finishNormalization(
        _ prepared: PreparedBitmap,
        recognizeOCR: @escaping @Sendable (RedactedBitmap) async -> OCRResult
    ) async throws(ImageNormalizerError) -> NormalizedImage {
        let bitmap = prepared.bitmap
        defer { bitmap.scrub() }

        let encodeResult: Result<(png: ScrubbedData, width: Int, height: Int, dhash: Data, preview: NSImage?), ImageNormalizerError> =
            await withCheckedContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    guard let dhash = TiledDhash.from(bitmap) else {
                        continuation.resume(returning: .failure(.encodingFailed))
                        return
                    }
                    guard let encoded = StrippedPNGEncoder.scrubbedPNG(bitmap) else {
                        continuation.resume(returning: .failure(.encodingFailed))
                        return
                    }
                    let preview = decodePreview(from: encoded.data, maxPixelSize: previewMaxPixelSize)
                    continuation.resume(
                        returning: .success((encoded.data, encoded.width, encoded.height, Data(dhash.bytes), preview))
                    )
                }
            }

        let artifacts = try encodeResult.get()
        let ocr = await recognizeOCR(bitmap)

        let originalWidth = max(prepared.originalWidth, artifacts.width)
        let originalHeight = max(prepared.originalHeight, artifacts.height)
        return NormalizedImage(
            pngData: artifacts.png,
            width: artifacts.width,
            height: artifacts.height,
            originalWidth: originalWidth,
            originalHeight: originalHeight,
            tiledDhash: artifacts.dhash,
            ocr: ocr,
            preview: artifacts.preview
        )
    }

    /// Reads a regular, non-symlink file URL (`<= 32 MiB`) via `lstat` + `O_NOFOLLOW` + `fstat`,
    /// prepares a canonical `RedactedBitmap`, and immediately scrubs the raw file bytes.
    private static func readAndPrepareFile(at url: URL) -> Result<PreparedBitmap, ImageNormalizerError> {
        switch readRegularFileBytes(at: url) {
        case .failure(let error):
            return .failure(error)
        case .success(let raw):
            defer { raw.scrub() }
            return prepareBitmap(from: raw)
        }
    }

    /// Verifies `lstat` regular non-symlink file and `size <= 32 MiB` BEFORE opening/reading,
    /// then opens with `O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK`, confirms the same regular inode via
    /// `fstat`, reads bounded chunks, and scrubs transient buffers.
    private static func readRegularFileBytes(at url: URL) -> Result<ScrubbedData, ImageNormalizerError> {
        guard url.isFileURL else { return .failure(.invalidFileURL) }
        let path = url.path
        guard !path.isEmpty, !path.contains("\0") else { return .failure(.invalidFileURL) }

        var lst = stat()
        guard Darwin.lstat(path, &lst) == 0 else {
            return .failure(.unreadableFile)
        }
        guard (lst.st_mode & S_IFMT) == S_IFREG else {
            return .failure(.symlinkOrSpecialFile)
        }
        if lst.st_size > Int64(maxInputBytes) {
            return .failure(.fileTooLarge)
        }
        if lst.st_size <= 0 {
            return .failure(.unsupportedOrInvalidImage)
        }

        let fd = Darwin.open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK)
        if fd < 0 {
            return .failure(errno == ELOOP ? .symlinkOrSpecialFile : .unreadableFile)
        }
        defer { Darwin.close(fd) }

        var fst = stat()
        guard Darwin.fstat(fd, &fst) == 0 else {
            return .failure(.unreadableFile)
        }
        guard (fst.st_mode & S_IFMT) == S_IFREG,
            fst.st_dev == lst.st_dev,
            fst.st_ino == lst.st_ino
        else {
            return .failure(.symlinkOrSpecialFile)
        }
        if fst.st_size > Int64(maxInputBytes) {
            return .failure(.fileTooLarge)
        }
        if fst.st_size <= 0 {
            return .failure(.unsupportedOrInvalidImage)
        }

        var buffer = Data()
        buffer.reserveCapacity(min(Int(fst.st_size), maxInputBytes))
        defer { scrubData(&buffer) }

        var chunk = [UInt8](repeating: 0, count: readChunkBytes)
        defer { scrubBytes(&chunk) }

        while true {
            let count = Darwin.read(fd, &chunk, chunk.count)
            if count > 0 {
                if buffer.count + count > maxInputBytes {
                    return .failure(.fileTooLarge)
                }
                buffer.append(contentsOf: chunk[..<count])
            } else if count == 0 {
                break
            } else if errno == EINTR {
                continue
            } else {
                return .failure(.unreadableFile)
            }
        }
        guard !buffer.isEmpty else {
            return .failure(.unsupportedOrInvalidImage)
        }
        return .success(ScrubbedData(consuming: &buffer))
    }

    /// Validates dimensions BEFORE pixel decode, decodes an orientation-transformed thumbnail
    /// bounded to `<= 1568 px`, and redraws into a canonical white-flattened sRGB `RedactedBitmap`.
    private static func prepareBitmap(from rawInput: ScrubbedData) -> Result<PreparedBitmap, ImageNormalizerError> {
        rawInput.withUnsafeBytes { raw in
            guard raw.count > 0, let base = raw.baseAddress else {
                return .failure(.unsupportedOrInvalidImage)
            }
            if raw.count > maxInputBytes {
                return .failure(.fileTooLarge)
            }

            // O(1) PNG IHDR pixel-count pre-check before touching ImageIO.
            let bytes = raw.bindMemory(to: UInt8.self)
            if StrippedPNGEncoder.hasPNGSignature(bytes), let ihdr = parsePNGIHDRDimensions(bytes) {
                if ihdr.width <= 0 || ihdr.height <= 0 {
                    return .failure(.unsupportedOrInvalidImage)
                }
                if exceedsPixelBounds(width: ihdr.width, height: ihdr.height) {
                    return .failure(.dimensionsTooLarge)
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
                ]
                guard let source = CGImageSourceCreateWithData(noCopy as CFData, sourceOptions as CFDictionary),
                    CGImageSourceGetCount(source) >= 1,
                    let sourceType = CGImageSourceGetType(source) as String?,
                    let utType = UTType(sourceType),
                    utType.conforms(to: .image),
                    !utType.conforms(to: .svg)
                else {
                    return .failure(.unsupportedOrInvalidImage)
                }

                // Decompression-bomb guard BEFORE pixel decode: inspect header properties first.
                guard let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                    let rawWidth = (props[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue,
                    let rawHeight = (props[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue,
                    rawWidth > 0, rawHeight > 0
                else {
                    return .failure(.unsupportedOrInvalidImage)
                }
                if exceedsPixelBounds(width: rawWidth, height: rawHeight) {
                    return .failure(.dimensionsTooLarge)
                }

                let orientation = resolvedOrientation(from: props)
                let swapsAxes = orientation >= 5 && orientation <= 8
                let orientedWidth = swapsAxes ? rawHeight : rawWidth
                let orientedHeight = swapsAxes ? rawWidth : rawHeight
                let targetMaxPixelSize = min(maxLongEdge, max(orientedWidth, orientedHeight))

                let thumbnailOptions: [CFString: Any] = [
                    kCGImageSourceThumbnailMaxPixelSize: targetMaxPixelSize,
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceShouldCache: false,
                    kCGImageSourceShouldCacheImmediately: false,
                ]
                guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, thumbnailOptions as CFDictionary) else {
                    return .failure(.unsupportedOrInvalidImage)
                }
                guard cgImage.width > 0, cgImage.height > 0 else {
                    return .failure(.unsupportedOrInvalidImage)
                }
                if exceedsPixelBounds(width: cgImage.width, height: cgImage.height) {
                    return .failure(.dimensionsTooLarge)
                }

                guard let bitmap = RedactedBitmap(cgImage, maxLongEdge: maxLongEdge) else {
                    return .failure(.encodingFailed)
                }
                return .success(
                    PreparedBitmap(
                        bitmap: bitmap,
                        originalWidth: orientedWidth,
                        originalHeight: orientedHeight
                    )
                )
            }
        }
    }

    private static func exceedsPixelBounds(width: Int, height: Int) -> Bool {
        if width > maxInputDimension || height > maxInputDimension {
            return true
        }
        let (pixels, overflow) = Int64(width).multipliedReportingOverflow(by: Int64(height))
        return overflow || pixels > maxInputPixels
    }

    private static func resolvedOrientation(from props: [CFString: Any]) -> Int {
        if let top = (props[kCGImagePropertyOrientation] as? NSNumber)?.intValue, top >= 1, top <= 8 {
            return top
        }
        if let tiff = props[kCGImagePropertyTIFFDictionary] as? [CFString: Any],
            let nested = (tiff[kCGImagePropertyTIFFOrientation] as? NSNumber)?.intValue,
            nested >= 1, nested <= 8
        {
            return nested
        }
        return 1
    }

    private static func parsePNGIHDRDimensions(_ bytes: UnsafeBufferPointer<UInt8>) -> (width: Int, height: Int)? {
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

    /// Decodes a compact preview `NSImage` from already-stripped PNG bytes so it never aliases
    /// `RedactedBitmap`'s scrubbed pixel buffer and never touches raw EXIF/GPS metadata.
    private static func decodePreview(from scrubbedPNG: ScrubbedData, maxPixelSize: Int) -> NSImage? {
        guard maxPixelSize > 0 else { return nil }
        return scrubbedPNG.withUnsafeBytes { raw -> NSImage? in
            guard let base = raw.baseAddress, raw.count > 0 else { return nil }
            return autoreleasepool {
                let noCopy = Data(
                    bytesNoCopy: UnsafeMutableRawPointer(mutating: base),
                    count: raw.count,
                    deallocator: .none
                )
                guard let source = CGImageSourceCreateWithData(
                    noCopy as CFData,
                    [kCGImageSourceShouldCache: false] as CFDictionary
                ) else { return nil }
                let options: [CFString: Any] = [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceShouldCache: false,
                    kCGImageSourceShouldCacheImmediately: true,
                    kCGImageSourceThumbnailMaxPixelSize: maxPixelSize,
                ]
                guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
                    return nil
                }
                return NSImage(
                    cgImage: cgImage,
                    size: NSSize(width: CGFloat(cgImage.width) / 2, height: CGFloat(cgImage.height) / 2)
                )
            }
        }
    }
}

/// Pure consent gate for off-by-default Quick Note voice dictation (Security Invariant #8).
/// Ensures dictation refuses immediately whenever `voiceNotesEnabled == false`, before any audio
/// or speech recognition API is instantiated or queried.
public enum VoiceNoteGate {
    public enum Decision: Equatable, Sendable {
        case disabled
        case allowed
    }

    public static func mayStart(voiceNotesEnabled: Bool) -> Bool {
        voiceNotesEnabled
    }

    /// Runs `startAction` ONLY when `voiceNotesEnabled == true`; otherwise returns `.disabled`
    /// without invoking `startAction`.
    public static func authorizeStart(
        voiceNotesEnabled: Bool,
        isolation: isolated (any Actor)? = #isolation,
        startAction: () async -> Void
    ) async -> Decision {
        guard mayStart(voiceNotesEnabled: voiceNotesEnabled) else {
            return .disabled
        }
        await startAction()
        return .allowed
    }
}

/// Pure incremental draft composer for Quick Note voice dictation: preserves any pre-existing
/// note text, streams live pass-1 guess words, replaces them cleanly when pass-2 settles, and
/// reconciles manual keyboard edits without clobbering user typing.
public struct VoiceNoteTranscriptComposer: Equatable, Sendable {
    private var baseText = ""
    private var committedSentences: [String] = []
    private var volatileWords: [String] = []
    private var lastEmittedText = ""

    public init() {}

    public mutating func reset(baseText: String) {
        self.baseText = baseText
        self.committedSentences = []
        self.volatileWords = []
        self.lastEmittedText = baseText
    }

    /// If the user edited the `TextEditor` manually since our last emission, rebase onto their
    /// live text so dictation continues appending without erasing manual edits.
    public mutating func reconcileExternalText(_ liveText: String) {
        guard liveText != lastEmittedText else { return }
        reset(baseText: liveText)
    }

    /// Appends one live pass-1 word and returns the updated full draft text, or `nil` if empty.
    public mutating func appendVolatileWord(_ rawWord: String) -> String? {
        let word = rawWord.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !word.isEmpty else { return nil }
        volatileWords.append(word)
        let composed = compose()
        lastEmittedText = composed
        return composed
    }

    /// Replaces in-flight pass-1 guess words with the finalized pass-2 sentence and returns the
    /// updated full draft text, or `nil` if empty.
    public mutating func commitSentence(_ rawSentence: String) -> String? {
        let sentence = rawSentence.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sentence.isEmpty else { return nil }
        volatileWords.removeAll(keepingCapacity: true)
        committedSentences.append(sentence)
        let composed = compose()
        lastEmittedText = composed
        return composed
    }

    private func compose() -> String {
        var parts = committedSentences
        if !volatileWords.isEmpty {
            parts.append(volatileWords.joined(separator: " "))
        }
        let dictated = parts.joined(separator: " ")
        guard !dictated.isEmpty else { return baseText }
        guard !baseText.isEmpty else { return dictated }
        if let last = baseText.last, last.isWhitespace || last.isNewline {
            return baseText + dictated
        }
        return baseText + " " + dictated
    }
}
