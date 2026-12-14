import CryptoKit
import Foundation
import ImageIO

/// Only called for frames currently on screen. Downsample on the cooperative
/// pool, without a file, an image cache or a full-size intermediate bitmap.
public enum WalkthroughImage {
    /// Two 360pt cards can stay visible together. Keep only the pixels needed
    /// at Retina scale and the original geometry for positioning the click.
    public struct Thumbnail: Sendable {
        public let image: CGImage
        public let sourceWidth: Int
        public let sourceHeight: Int
        fileprivate let digest: SHA256.Digest

        public var needsLargerImage: Bool {
            image.width < sourceWidth || image.height < sourceHeight
        }

        /// Re-read on demand. A replaced, purged or different frame must
        /// never silently stand in for the one the person selected.
        @concurrent public func enlarged(from data: Data) async -> CGImage? {
            guard !Task.isCancelled, data.count <= OnboardFrameEncoder.maxPngBytes,
                  SHA256.hash(data: data) == digest else { return nil }
            return await WalkthroughImage.decode(data)
        }
    }

    @concurrent public static func thumbnail(_ data: Data) async -> Thumbnail? {
        guard let sample = downsample(data, limit: 720), !Task.isCancelled else { return nil }
        return Thumbnail(image: sample.image, sourceWidth: sample.width, sourceHeight: sample.height,
                         digest: SHA256.hash(data: data))
    }

    @concurrent
    public static func decode(_ data: Data) async -> CGImage? {
        downsample(data, limit: OnboardFrameEncoder.maxLongEdge)?.image
    }

    private static func downsample(_ data: Data, limit: Int) -> (image: CGImage, width: Int, height: Int)? {
        guard !Task.isCancelled, data.count <= OnboardFrameEncoder.maxPngBytes,
            data.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]),
            let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
            CGImageSourceGetCount(source) == 1,
            let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
            let width = properties[kCGImagePropertyPixelWidth] as? Int,
            let height = properties[kCGImagePropertyPixelHeight] as? Int,
            width > 0, height > 0, width <= 8_000_000 / height, !Task.isCancelled else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: limit,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
              !Task.isCancelled else { return nil }
        return (image, width, height)
    }
}
