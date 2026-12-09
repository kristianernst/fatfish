import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Encodes a captured `CGImage` into a metadata-free sRGB PNG bounded to at most 1568 px on its
/// long edge (`MAX_STORED_LONG_EDGE`) and at most 4 MiB (`MAX_PNG_BYTES`). Shared by both
/// front-window `Pictures` capture and `/onboard` frame capture.
public enum StrippedPNGEncoder {
    public static let maxLongEdge = 1568
    public static let maxPngBytes = 4 * 1024 * 1024

    private static let pngSignature: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]

    /// The size a `width` by `height` frame is encoded at. Never enlarges.
    public static func fittedSize(width: Int, height: Int) -> (width: Int, height: Int) {
        let long = max(width, height)
        guard long > maxLongEdge, width > 0, height > 0 else { return (max(width, 1), max(height, 1)) }
        let scale = Double(maxLongEdge) / Double(long)
        return (max(1, Int((Double(width) * scale).rounded())), max(1, Int((Double(height) * scale).rounded())))
    }

    /// Redraws `image` into a plain sRGB bitmap of the fitted size so no source color profile or
    /// metadata survives, encodes as PNG, strips non-pixel chunks, and zeroizes transient buffers.
    public static func png(_ image: CGImage) -> (data: Data, width: Int, height: Int)? {
        guard let encoded = encodeRawPNG(image) else { return nil }
        defer { scrubMutableData(encoded.raw) }
        let rawBuffer = UnsafeRawBufferPointer(start: encoded.raw.bytes, count: encoded.raw.length)
        guard let stripped = stripRaw(rawBuffer) else { return nil }
        return (stripped, encoded.width, encoded.height)
    }

    /// Encodes and strips `image` directly into a single-owner CoW-free `ScrubbedData` allocation
    /// so callers can deterministically zeroize the exact PNG backing buffer in place.
    static func scrubbedPNG(_ image: CGImage) -> (data: ScrubbedData, width: Int, height: Int)? {
        guard let encoded = encodeRawPNG(image) else { return nil }
        defer { scrubMutableData(encoded.raw) }
        let rawBuffer = UnsafeRawBufferPointer(start: encoded.raw.bytes, count: encoded.raw.length)
        guard let stripped = stripScrubbed(rawBuffer) else { return nil }
        return (stripped, encoded.width, encoded.height)
    }

    /// Keeps only pixel-defining PNG chunks (`IHDR`, `PLTE`, `tRNS`, `IDAT`, `IEND`), dropping
    /// `eXIf`, `iCCP`, `tEXt`, `tIME`, etc. Returns `nil` for non-PNG data or payloads > `maxPngBytes`.
    public static func strip(_ png: Data) -> Data? {
        png.withUnsafeBytes { stripRaw($0) }
    }

    private static func encodeRawPNG(_ image: CGImage) -> (raw: NSMutableData, width: Int, height: Int)? {
        let size = fittedSize(width: image.width, height: image.height)
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
            let context = CGContext(
                data: nil, width: size.width, height: size.height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        else { return nil }
        context.interpolationQuality = (size.width == image.width && size.height == image.height) ? .none : .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: size.width, height: size.height))
        let rawPNG = NSMutableData()
        guard let plain = context.makeImage(),
            let destination = CGImageDestinationCreateWithData(rawPNG, UTType.png.identifier as CFString, 1, nil)
        else {
            scrubMutableData(rawPNG)
            return nil
        }
        CGImageDestinationAddImage(destination, plain, nil)
        guard CGImageDestinationFinalize(destination) else {
            scrubMutableData(rawPNG)
            return nil
        }
        return (rawPNG, size.width, size.height)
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
