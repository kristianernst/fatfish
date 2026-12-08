import CoreGraphics
import Darwin
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Encodes a captured `CGImage` into a metadata-free sRGB PNG bounded to at most 1568 px on its
/// long edge (`MAX_STORED_LONG_EDGE`) and at most 4 MiB (`MAX_PNG_BYTES`). Shared by both
/// front-window `Pictures` capture and `/onboard` frame capture.
public enum StrippedPNGEncoder {
    public static let maxLongEdge = 1568
    public static let maxPngBytes = 4 * 1024 * 1024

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
        let size = fittedSize(width: image.width, height: image.height)
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
            let context = CGContext(
                data: nil, width: size.width, height: size.height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        else { return nil }
        context.interpolationQuality = (size.width == image.width && size.height == image.height) ? .none : .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: size.width, height: size.height))
        let rawPNG = NSMutableData()
        defer {
            if rawPNG.length > 0 {
                _ = Darwin.memset_s(rawPNG.mutableBytes, rawPNG.length, 0, rawPNG.length)
            }
            rawPNG.length = 0
        }
        guard let plain = context.makeImage(),
            let destination = CGImageDestinationCreateWithData(rawPNG, UTType.png.identifier as CFString, 1, nil)
        else { return nil }
        CGImageDestinationAddImage(destination, plain, nil)
        guard CGImageDestinationFinalize(destination), let stripped = strip(rawPNG as Data) else { return nil }
        return (stripped, size.width, size.height)
    }

    /// Keeps only pixel-defining PNG chunks (`IHDR`, `PLTE`, `tRNS`, `IDAT`, `IEND`), dropping
    /// `eXIf`, `iCCP`, `tEXt`, `tIME`, etc. Returns `nil` for non-PNG data or payloads > `maxPngBytes`.
    public static func strip(_ png: Data) -> Data? {
        let signature: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        guard png.count >= signature.count, png.starts(with: signature) else { return nil }
        return png.withUnsafeBytes { raw in
            guard let base = raw.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return nil }
            let total = raw.count
            var stripped = Data(capacity: min(total, maxPngBytes))
            stripped.append(contentsOf: signature)
            var offset = signature.count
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
                    guard stripped.count + chunkBytes <= maxPngBytes else { return nil }
                    stripped.append(base + offset, count: chunkBytes)
                }
                if tag == 0x4945_4E44 {
                    return stripped.count <= maxPngBytes ? stripped : nil
                }
                offset = end
            }
            return nil
        }
    }
}
