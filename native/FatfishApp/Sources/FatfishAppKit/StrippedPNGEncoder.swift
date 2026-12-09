import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Canonical sRGB RGBA8 bitmap at the fitted appshot size (`<= 1568 px` long edge, never enlarged)
/// with optional solid `#080808` opaque masks painted directly into the backing pixel buffer.
///
/// Security Invariant #2: stripped PNG encoding, Vision OCR, and `TiledDhash` all read from this
/// exact same `RedactedBitmap` (`cgImage` aliases `pixels` without copying), and calling `scrub()`
/// zeroizes the exact pixel backing buffer in place via `memset_s`.
public struct RedactedBitmap: @unchecked Sendable {
    /// Solid opaque `#080808` mask pixel matching `REDACT_RGBA` in `src/appshot/redact.rs`.
    public static let redactRGBA: (r: UInt8, g: UInt8, b: UInt8, a: UInt8) = (0x08, 0x08, 0x08, 0xFF)

    public let width: Int
    public let height: Int
    public let cgImage: CGImage
    let pixels: ScrubbedData

    /// Redraws `image` into a fresh sRGB 8-bpc RGBA bitmap fitted to `<= maxLongEdge` (never
    /// enlarging), strips source color profiles/metadata by construction, paints any `opaqueMasks`
    /// (in top-left stored-pixel coordinates) solid `#080808`, and wraps the exact backing
    /// `ScrubbedData` allocation in `cgImage`.
    public init?(
        _ image: CGImage,
        opaqueMasks: [CGRect] = [],
        maxLongEdge: Int = StrippedPNGEncoder.maxLongEdge
    ) {
        guard image.width > 0, image.height > 0, maxLongEdge > 0 else { return nil }
        let size = StrippedPNGEncoder.fittedSize(width: image.width, height: image.height, maxLongEdge: maxLongEdge)
        let (pixelCount, pixelOverflow) = size.width.multipliedReportingOverflow(by: size.height)
        guard !pixelOverflow, pixelCount > 0 else { return nil }
        let (byteCount, byteOverflow) = pixelCount.multipliedReportingOverflow(by: 4)
        guard !byteOverflow, byteCount > 0 else { return nil }
        let bytesPerRow = size.width * 4

        guard let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }

        var drew = false
        let pixels = ScrubbedData(byteCount: byteCount) { dst in
            guard let base = dst.baseAddress else { return }
            guard let context = CGContext(
                data: base,
                width: size.width,
                height: size.height,
                bitsPerComponent: 8,
                bytesPerRow: bytesPerRow,
                space: space,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
            ) else { return }

            // Flatten any alpha onto solid white before drawing so dark text on transparent PNGs
            // never collapses to invisible black-on-black during Vision OCR (Security Invariant #1/#2).
            if let white = CGColor(colorSpace: space, components: [1, 1, 1, 1]) {
                context.setFillColor(white)
                context.fill(CGRect(x: 0, y: 0, width: size.width, height: size.height))
            }
            context.interpolationQuality = (size.width == image.width && size.height == image.height) ? .none : .high
            context.draw(image, in: CGRect(x: 0, y: 0, width: size.width, height: size.height))

            let bytes = base.assumingMemoryBound(to: UInt8.self)
            // Canonicalize every pixel's alpha channel to 0xFF (opaque sRGB RGBA8) so raw pixels
            // match decoded stripped RGB PNGs byte-for-byte.
            var alphaOffset = 3
            while alphaOffset < byteCount {
                bytes[alphaOffset] = 0xFF
                alphaOffset += 4
            }

            // Paint opaque redaction masks directly onto the canonical RGBA8 pixel buffer BEFORE
            // any PNG encode, Vision OCR, or tiled dHash reads it.
            for rect in opaqueMasks {
                guard rect.minX.isFinite, rect.minY.isFinite,
                    rect.width.isFinite, rect.height.isFinite,
                    rect.width > 0, rect.height > 0
                else { continue }
                let x0 = max(0, min(size.width, Int(rect.minX.rounded(.down))))
                let y0 = max(0, min(size.height, Int(rect.minY.rounded(.down))))
                let x1 = max(0, min(size.width, Int(rect.maxX.rounded(.up))))
                let y1 = max(0, min(size.height, Int(rect.maxY.rounded(.up))))
                guard x1 > x0, y1 > y0 else { continue }
                for y in y0..<y1 {
                    let rowStart = y * bytesPerRow
                    for x in x0..<x1 {
                        let off = rowStart + x * 4
                        bytes[off] = Self.redactRGBA.r
                        bytes[off + 1] = Self.redactRGBA.g
                        bytes[off + 2] = Self.redactRGBA.b
                        bytes[off + 3] = Self.redactRGBA.a
                    }
                }
            }
            drew = true
        }

        guard drew else {
            pixels.scrub()
            return nil
        }

        guard let basePtr = pixels.withUnsafeBytes({ $0.baseAddress }) else {
            pixels.scrub()
            return nil
        }

        let retained = Unmanaged.passRetained(pixels)
        guard let provider = CGDataProvider(
            dataInfo: retained.toOpaque(),
            data: basePtr,
            size: byteCount,
            releaseData: { info, _, _ in
                if let info {
                    Unmanaged<ScrubbedData>.fromOpaque(info).release()
                }
            }
        ) else {
            retained.release()
            pixels.scrub()
            return nil
        }

        guard let cgImage = CGImage(
            width: size.width,
            height: size.height,
            bitsPerComponent: 8,
            bitsPerPixel: 32,
            bytesPerRow: bytesPerRow,
            space: space,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
            provider: provider,
            decode: nil,
            shouldInterpolate: false,
            intent: .defaultIntent
        ) else {
            pixels.scrub()
            return nil
        }

        self.width = size.width
        self.height = size.height
        self.cgImage = cgImage
        self.pixels = pixels
    }

    /// Provides zero-copy read access to the canonical sRGB RGBA8 pixels (`width * height * 4`
    /// bytes, row-major from top-left). Returns an empty buffer after `scrub()`.
    public func withUnsafeRGBABytes<R>(_ body: (UnsafeBufferPointer<UInt8>) throws -> R) rethrows -> R {
        try pixels.withUnsafeBytes { raw in
            try body(raw.bindMemory(to: UInt8.self))
        }
    }

    /// Zeroizes the exact pixel backing buffer in place via `memset_s`.
    public func scrub() {
        pixels.scrub()
    }
}

/// Encodes a captured `CGImage` or `RedactedBitmap` into a metadata-free sRGB PNG bounded to at
/// most 1568 px on its long edge (`MAX_STORED_LONG_EDGE`) and at most 4 MiB (`MAX_PNG_BYTES`).
/// Shared by both front-window `Pictures` capture and `/onboard` frame capture.
public enum StrippedPNGEncoder {
    public static let maxLongEdge = 1568
    public static let maxPngBytes = 4 * 1024 * 1024

    package static let pngSignature: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]

    /// Returns true if `bytes` begins with the 8-byte PNG signature (`\x89PNG\r\n\x1a\n`).
    package static func hasPNGSignature<C: RandomAccessCollection>(_ bytes: C) -> Bool where C.Element == UInt8 {
        bytes.count >= pngSignature.count && bytes.starts(with: pngSignature)
    }

    /// The size a `width` by `height` frame is encoded at. Never enlarges.
    public static func fittedSize(width: Int, height: Int) -> (width: Int, height: Int) {
        fittedSize(width: width, height: height, maxLongEdge: maxLongEdge)
    }

    /// The size a `width` by `height` frame is encoded at for a custom `maxLongEdge`. Never enlarges.
    public static func fittedSize(width: Int, height: Int, maxLongEdge: Int) -> (width: Int, height: Int) {
        let long = max(width, height)
        guard maxLongEdge > 0, long > maxLongEdge, width > 0, height > 0 else { return (max(width, 1), max(height, 1)) }
        let scale = Double(maxLongEdge) / Double(long)
        return (max(1, Int((Double(width) * scale).rounded())), max(1, Int((Double(height) * scale).rounded())))
    }

    /// Encodes a canonical `RedactedBitmap` as a metadata-free PNG, scrubbing transient buffers.
    public static func png(_ bitmap: RedactedBitmap) -> (data: Data, width: Int, height: Int)? {
        guard let encoded = encodeRawPNG(bitmap) else { return nil }
        defer { scrubMutableData(encoded.raw) }
        let rawBuffer = UnsafeRawBufferPointer(start: encoded.raw.bytes, count: encoded.raw.length)
        guard let stripped = stripRaw(rawBuffer) else { return nil }
        return (stripped, encoded.width, encoded.height)
    }

    /// Redraws `image` into a canonical sRGB `RedactedBitmap` of the fitted size so no source color
    /// profile or metadata survives, encodes as PNG, strips non-pixel chunks, and zeroizes transient
    /// pixel and PNG buffers.
    public static func png(_ image: CGImage) -> (data: Data, width: Int, height: Int)? {
        png(image, opaqueMasks: [])
    }

    /// Redraws `image` into a canonical sRGB `RedactedBitmap`, paints any `opaqueMasks` solid
    /// `#080808`, encodes as a metadata-free PNG, and zeroizes all transient buffers.
    public static func png(_ image: CGImage, opaqueMasks: [CGRect]) -> (data: Data, width: Int, height: Int)? {
        guard let bitmap = RedactedBitmap(image, opaqueMasks: opaqueMasks) else { return nil }
        defer { bitmap.scrub() }
        return png(bitmap)
    }

    /// Encodes and strips `bitmap` directly into a single-owner CoW-free `ScrubbedData` allocation
    /// so callers can deterministically zeroize the exact PNG backing buffer in place.
    static func scrubbedPNG(_ bitmap: RedactedBitmap) -> (data: ScrubbedData, width: Int, height: Int)? {
        guard let encoded = encodeRawPNG(bitmap) else { return nil }
        defer { scrubMutableData(encoded.raw) }
        let rawBuffer = UnsafeRawBufferPointer(start: encoded.raw.bytes, count: encoded.raw.length)
        guard let stripped = stripScrubbed(rawBuffer) else { return nil }
        return (stripped, encoded.width, encoded.height)
    }

    /// Encodes and strips `image` (via `RedactedBitmap`) directly into a single-owner CoW-free
    /// `ScrubbedData` allocation and scrubs the intermediate bitmap in place.
    static func scrubbedPNG(_ image: CGImage, opaqueMasks: [CGRect] = []) -> (data: ScrubbedData, width: Int, height: Int)? {
        guard let bitmap = RedactedBitmap(image, opaqueMasks: opaqueMasks) else { return nil }
        defer { bitmap.scrub() }
        return scrubbedPNG(bitmap)
    }

    /// Keeps only pixel-defining PNG chunks (`IHDR`, `PLTE`, `tRNS`, `IDAT`, `IEND`), dropping
    /// `eXIf`, `iCCP`, `tEXt`, `tIME`, etc. Returns `nil` for non-PNG data or payloads > `maxPngBytes`.
    public static func strip(_ png: Data) -> Data? {
        png.withUnsafeBytes { stripRaw($0) }
    }

    private static func encodeRawPNG(_ bitmap: RedactedBitmap) -> (raw: NSMutableData, width: Int, height: Int)? {
        guard !bitmap.pixels.isEmpty else { return nil }
        let rawPNG = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(rawPNG, UTType.png.identifier as CFString, 1, nil) else {
            scrubMutableData(rawPNG)
            return nil
        }
        CGImageDestinationAddImage(destination, bitmap.cgImage, nil)
        guard CGImageDestinationFinalize(destination) else {
            scrubMutableData(rawPNG)
            return nil
        }
        return (rawPNG, bitmap.width, bitmap.height)
    }

    /// Validates PNG structure and returns the kept chunk byte ranges and exact stripped byte count.
    private static func keptChunkRanges(in raw: UnsafeRawBufferPointer) -> (ranges: [Range<Int>], totalBytes: Int)? {
        guard let base = raw.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return nil }
        let total = raw.count
        guard total >= pngSignature.count else { return nil }
        for idx in 0..<pngSignature.count where base[idx] != pngSignature[idx] {
            return nil
        }
        var ranges: [Range<Int>] = []
        var totalBytes = pngSignature.count
        var offset = pngSignature.count
        while offset + 12 <= total {
            let length =
                (UInt32(base[offset]) << 24)
                | (UInt32(base[offset + 1]) << 16)
                | (UInt32(base[offset + 2]) << 8)
                | UInt32(base[offset + 3])
            guard length <= UInt32(maxPngBytes) else { return nil }
            let chunkBytes = 12 + Int(length)
            let end = offset + chunkBytes
            guard end <= total else { return nil }
            let tag =
                (UInt32(base[offset + 4]) << 24)
                | (UInt32(base[offset + 5]) << 16)
                | (UInt32(base[offset + 6]) << 8)
                | UInt32(base[offset + 7])
            // IHDR, PLTE, tRNS, IDAT, IEND
            let keep = tag == 0x4948_4452 || tag == 0x504C_5445 || tag == 0x7452_4E53 || tag == 0x4944_4154 || tag == 0x4945_4E44
            if keep {
                guard totalBytes + chunkBytes <= maxPngBytes else { return nil }
                ranges.append(offset..<end)
                totalBytes += chunkBytes
            }
            if tag == 0x4945_4E44 {
                return totalBytes <= maxPngBytes ? (ranges, totalBytes) : nil
            }
            offset = end
        }
        return nil
    }

    private static func stripRaw(_ raw: UnsafeRawBufferPointer) -> Data? {
        guard let plan = keptChunkRanges(in: raw), let base = raw.baseAddress else { return nil }
        var stripped = Data(capacity: plan.totalBytes)
        stripped.append(contentsOf: pngSignature)
        for range in plan.ranges {
            stripped.append(
                (base + range.lowerBound).assumingMemoryBound(to: UInt8.self),
                count: range.count
            )
        }
        return stripped
    }

    private static func stripScrubbed(_ raw: UnsafeRawBufferPointer) -> ScrubbedData? {
        guard let plan = keptChunkRanges(in: raw), let srcBase = raw.baseAddress else { return nil }
        return ScrubbedData(byteCount: plan.totalBytes) { dst in
            guard let dstBase = dst.baseAddress else { return }
            pngSignature.withUnsafeBytes { sig in
                if let sigBase = sig.baseAddress {
                    dstBase.copyMemory(from: sigBase, byteCount: sig.count)
                }
            }
            var writeOffset = pngSignature.count
            for range in plan.ranges {
                (dstBase + writeOffset).copyMemory(from: srcBase + range.lowerBound, byteCount: range.count)
                writeOffset += range.count
            }
        }
    }
}
