import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// A captured frame, made ready to send: its long edge 1568 px at most (mod.rs COLD_MAX_LONG_EDGE),
/// as a PNG that carries pixels and nothing else.
public enum OnboardFrameEncoder {
    public static let maxLongEdge = 1568

    /// The size a `width` by `height` frame is sent at. It is never enlarged.
    public static func fittedSize(width: Int, height: Int) -> (width: Int, height: Int) {
        let long = max(width, height)
        guard long > maxLongEdge, width > 0, height > 0 else { return (max(width, 1), max(height, 1)) }
        let scale = Double(maxLongEdge) / Double(long)
        return (max(1, Int((Double(width) * scale).rounded())), max(1, Int((Double(height) * scale).rounded())))
    }

    /// The image redrawn into a plain sRGB bitmap of the fitted size, so nothing the source carried
    /// survives, then written as a PNG and stripped to its pixels.
    public static func png(_ image: CGImage) -> (data: Data, width: Int, height: Int)? {
        let size = fittedSize(width: image.width, height: image.height)
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
            let context = CGContext(
                data: nil, width: size.width, height: size.height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        else { return nil }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: size.width, height: size.height))
        let data = NSMutableData()
        guard let plain = context.makeImage(),
            let destination = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil)
        else { return nil }
        CGImageDestinationAddImage(destination, plain, nil)
        guard CGImageDestinationFinalize(destination), let stripped = strip(data as Data) else { return nil }
        return (stripped, size.width, size.height)
    }

    /// The PNG with only the chunks that hold its pixels. ImageIO adds an `eXIf` chunk of its own
    /// to every PNG it writes; that and anything else that is not pixels is left out. Each chunk
    /// kept is copied whole, so its checksum still holds. Nil for what is not a PNG.
    static func strip(_ png: Data) -> Data? {
        let signature: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        guard png.starts(with: signature) else { return nil }
        let bytes = [UInt8](png)
        var stripped = Data(signature)
        var offset = signature.count
        while offset + 12 <= bytes.count {
            let length = bytes[offset..<offset + 4].reduce(0) { $0 << 8 | Int($1) }
            let end = offset + 12 + length
            guard end <= bytes.count else { return nil }
            let name = String(decoding: bytes[offset + 4..<offset + 8], as: UTF8.self)
            if ["IHDR", "PLTE", "tRNS", "IDAT", "IEND"].contains(name) { stripped.append(contentsOf: bytes[offset..<end]) }
            if name == "IEND" { return stripped }
            offset = end
        }
        return nil
    }
}
