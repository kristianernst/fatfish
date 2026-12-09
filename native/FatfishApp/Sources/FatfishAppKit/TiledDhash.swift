import Foundation

/// 4x4 tiled 64-bit `9x8` horizontal gradient perceptual hash (`[UInt64]` of length 16, 128 B
/// little-endian), bit-for-bit identical to `TiledDhash` in `src/appshot/dhash.rs`.
public struct TiledDhash: Equatable, Hashable, Sendable {
    /// Number of tiles along each axis (`4x4 = 16` tiles, 128 bytes total).
    public static let tileGrid = 4
    public static let tileCount = tileGrid * tileGrid
    public static let byteCount = tileCount * MemoryLayout<UInt64>.size

    /// `9x8` samples per tile yield `8x8 = 64` horizontal gradient bits.
    private static let sampleCols = 9
    private static let sampleRows = 8
    /// Cap sub-samples per cell axis so any frame up to `1568x1568` finishes in `< 0.15 ms`.
    private static let maxCellSamples = 6

    /// 16 tile hashes in row-major order (`ty * 4 + tx`).
    public let tiles: [UInt64]

    public init?(tiles: [UInt64]) {
        guard tiles.count == Self.tileCount else { return nil }
        self.tiles = tiles
    }

    /// Deserializes from 128 little-endian bytes.
    public init?(bytes: [UInt8]) {
        guard bytes.count == Self.byteCount else { return nil }
        var words: [UInt64] = []
        words.reserveCapacity(Self.tileCount)
        for index in 0..<Self.tileCount {
            let off = index * 8
            let word =
                UInt64(bytes[off])
                | (UInt64(bytes[off + 1]) << 8)
                | (UInt64(bytes[off + 2]) << 16)
                | (UInt64(bytes[off + 3]) << 24)
                | (UInt64(bytes[off + 4]) << 32)
                | (UInt64(bytes[off + 5]) << 40)
                | (UInt64(bytes[off + 6]) << 48)
                | (UInt64(bytes[off + 7]) << 56)
            words.append(word)
        }
        self.tiles = words
    }

    /// Deserializes from 128 little-endian bytes in `Data`.
    public init?(data: Data) {
        guard data.count == Self.byteCount else { return nil }
        self.init(bytes: Array(data))
    }

    /// Computes the 4x4 tiled `dHash` directly from an RGBA8 buffer without allocating a
    /// grayscale copy (integer Rec.601 luma `(77*R + 150*G + 29*B) >> 8`), matching
    /// `src/appshot/dhash.rs` bit-for-bit.
    public static func fromRGBA(_ rgba: UnsafeBufferPointer<UInt8>, width: Int, height: Int) -> TiledDhash? {
        guard width > 0, height > 0 else { return nil }
        let (pixelCount, pixelOverflow) = width.multipliedReportingOverflow(by: height)
        guard !pixelOverflow else { return nil }
        let (expectedBytes, byteOverflow) = pixelCount.multipliedReportingOverflow(by: 4)
        guard !byteOverflow, rgba.count == expectedBytes, let base = rgba.baseAddress else { return nil }

        var hashes = [UInt64](repeating: 0, count: tileCount)
        for ty in 0..<tileGrid {
            let tileY0 = (ty * height) / tileGrid
            let tileY1 = min(max(((ty + 1) * height) / tileGrid, tileY0 + 1), height)
            let tileH = tileY1 - tileY0
            for tx in 0..<tileGrid {
                let tileX0 = (tx * width) / tileGrid
                let tileX1 = min(max(((tx + 1) * width) / tileGrid, tileX0 + 1), width)
                let tileW = tileX1 - tileX0

                var hash: UInt64 = 0
                var bit: UInt32 = 0
                for r in 0..<sampleRows {
                    let y0 = tileY0 + (r * tileH) / sampleRows
                    let y1 = min(max(tileY0 + ((r + 1) * tileH) / sampleRows, y0 + 1), height)
                    let stepY = max((y1 - y0) / maxCellSamples, 1)

                    var prevMean: UInt32 = 0
                    for c in 0..<sampleCols {
                        let x0 = tileX0 + (c * tileW) / sampleCols
                        let x1 = min(max(tileX0 + ((c + 1) * tileW) / sampleCols, x0 + 1), width)
                        let stepX = max((x1 - x0) / maxCellSamples, 1)

                        var sum: UInt32 = 0
                        var count: UInt32 = 0
                        var y = y0
                        while y < y1 {
                            let rowOff = y * width
                            var x = x0
                            while x < x1 {
                                let off = (rowOff + x) * 4
                                let luma =
                                    (77 &* UInt32(base[off])
                                        &+ 150 &* UInt32(base[off + 1])
                                        &+ 29 &* UInt32(base[off + 2])) >> 8
                                sum &+= luma
                                count &+= 1
                                x += stepX
                            }
                            y += stepY
                        }
                        let mean = sum / max(count, 1)
                        if c > 0 {
                            if prevMean > mean {
                                hash |= UInt64(1) &<< bit
                            }
                            bit &+= 1
                        }
                        prevMean = mean
                    }
                }
                hashes[ty * tileGrid + tx] = hash
            }
        }
        return TiledDhash(tiles: hashes)
    }

    /// Computes the 4x4 tiled `dHash` directly from a canonical `RedactedBitmap`.
    public static func from(_ bitmap: RedactedBitmap) -> TiledDhash? {
        bitmap.withUnsafeRGBABytes { rgba in
            fromRGBA(rgba, width: bitmap.width, height: bitmap.height)
        }
    }

    /// Serializes as 128 little-endian bytes for `appshot_meta.tiled_dhash`.
    public var bytes: [UInt8] {
        var out = [UInt8](repeating: 0, count: Self.byteCount)
        for (index, word) in tiles.enumerated() {
            let off = index * 8
            out[off] = UInt8(truncatingIfNeeded: word)
            out[off + 1] = UInt8(truncatingIfNeeded: word >> 8)
            out[off + 2] = UInt8(truncatingIfNeeded: word >> 16)
            out[off + 3] = UInt8(truncatingIfNeeded: word >> 24)
            out[off + 4] = UInt8(truncatingIfNeeded: word >> 32)
            out[off + 5] = UInt8(truncatingIfNeeded: word >> 40)
            out[off + 6] = UInt8(truncatingIfNeeded: word >> 48)
            out[off + 7] = UInt8(truncatingIfNeeded: word >> 56)
        }
        return out
    }

    /// Base64 encoding of the 128 little-endian bytes for `image.tiled_dhash_base64`.
    public var base64String: String {
        Data(bytes).base64EncodedString()
    }

    /// Total Hamming distance across all 16 tiles (`0...1024`).
    public func totalDistance(to other: TiledDhash) -> Int {
        var total = 0
        for index in 0..<Self.tileCount {
            total += (tiles[index] ^ other.tiles[index]).nonzeroBitCount
        }
        return total
    }

    /// Normalized visual distance in `[0.0, 1.0]`.
    public func normalizedDistance(to other: TiledDhash) -> Double {
        Double(totalDistance(to: other)) / 1024.0
    }
}
