import CoreGraphics
import FatfishAppKit
import Foundation

/// A captured frame, made ready to send: its long edge 1568 px at most (mod.rs COLD_MAX_LONG_EDGE),
/// at most 4 MiB (mod.rs MAX_PNG_BYTES), as a PNG that carries pixels and nothing else.
public enum OnboardFrameEncoder {
    public static let maxLongEdge = StrippedPNGEncoder.maxLongEdge
    public static let maxPngBytes = StrippedPNGEncoder.maxPngBytes

    /// The size a `width` by `height` frame is sent at. It is never enlarged.
    public static func fittedSize(width: Int, height: Int) -> (width: Int, height: Int) {
        StrippedPNGEncoder.fittedSize(width: width, height: height)
    }

    /// The image redrawn into a plain sRGB bitmap of the fitted size, so nothing the source carried
    /// survives, then written as a PNG and stripped to its pixels.
    public static func png(_ image: CGImage) -> (data: Data, width: Int, height: Int)? {
        StrippedPNGEncoder.png(image)
    }

    /// Encodes an already-canonical `RedactedBitmap` into a metadata-free PNG without re-decoding
    /// or re-drawing pixels (honoring Security Invariant #2).
    public static func png(_ bitmap: RedactedBitmap) -> (data: Data, width: Int, height: Int)? {
        StrippedPNGEncoder.png(bitmap)
    }

    /// The PNG with only the chunks that hold its pixels.
    static func strip(_ png: Data) -> Data? {
        StrippedPNGEncoder.strip(png)
    }
}
