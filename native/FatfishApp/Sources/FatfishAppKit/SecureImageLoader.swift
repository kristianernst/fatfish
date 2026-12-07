import AppKit
import Darwin
import Foundation
import ImageIO

/// Loads materialized appshot view files safely off `@MainActor` (rejecting symlinks, non-regular
/// files, open permissions, and oversized files), unlinks the plaintext view file immediately after
/// reading, and decodes downsampled thumbnails via `CGImageSource`. Also loads rasterized app icons
/// off `@MainActor` with path-traversal protection.
public enum SecureImageLoader {
    public static let maxImageBytes = 16 * 1024 * 1024

    /// Reads an owner-only (`0600`) regular image file at `path`, unlinks it immediately in `defer`,
    /// and decodes a thumbnail bounded by `maxPixelSize` off `@MainActor`.
    public static func loadAndUnlinkThumbnail(atPath path: String, maxPixelSize: Int = 960) async -> NSImage? {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: loadAndUnlinkThumbnailSync(atPath: path, maxPixelSize: maxPixelSize))
            }
        }
    }

    /// Synchronous helper for unit tests and background queue execution.
    public static func loadAndUnlinkThumbnailSync(atPath path: String, maxPixelSize: Int = 960) -> NSImage? {
        guard isSafeAbsolutePath(path), maxPixelSize > 0 else { return nil }
        let fd = Darwin.open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { return nil }
        defer { Darwin.close(fd) }

        var st = stat()
        guard Darwin.fstat(fd, &st) == 0 else { return nil }
        guard (st.st_mode & S_IFMT) == S_IFREG else { return nil }
        guard st.st_uid == geteuid() else { return nil }
        guard (st.st_mode & 0o077) == 0 else { return nil }
        guard st.st_size > 0, st.st_size <= Int64(maxImageBytes) else { return nil }

        // Verified as our own owner-only regular file; unlink immediately while `fd` holds the inode
        // alive until `close(fd)`, minimizing plaintext disk lifetime and avoiding races with `inspect()`.
        _ = Darwin.unlink(path)

        let expected = Int(st.st_size)
        var data = Data()
        data.reserveCapacity(min(expected, maxImageBytes))
        var buf = [UInt8](repeating: 0, count: 65_536)
        while true {
            let count = Darwin.read(fd, &buf, buf.count)
            if count > 0 {
                if data.count + count > maxImageBytes { return nil }
                data.append(contentsOf: buf[..<count])
            } else if count == 0 {
                break
            } else if errno == EINTR {
                continue
            } else {
                return nil
            }
        }
        guard !data.isEmpty else { return nil }
        return decodeThumbnail(from: data, maxPixelSize: maxPixelSize)
    }

    /// Decodes a downsampled `NSImage` using `CGImageSourceCreateThumbnailAtIndex` so full-res
    /// bitmaps never accumulate in RAM.
    public static func decodeThumbnail(from data: Data, maxPixelSize: Int) -> NSImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelSize,
        ]
        guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        return NSImage(cgImage: cgImage, size: NSSize(width: CGFloat(cgImage.width) / 2, height: CGFloat(cgImage.height) / 2))
    }

    /// Resolves and rasterizes an installed app's icon to a tiny `36x36` px bitmap off `@MainActor`,
    /// rejecting any traversal characters in `app`.
    public static func loadAppIcon(named app: String, runningBundleURL: URL?) async -> NSImage? {
        guard isSafeAppName(app) else { return nil }
        return await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                let homeApps = FileManager.default.homeDirectoryForCurrentUser.appending(path: "Applications").path
                let folders = ["/Applications", "/System/Applications", "/System/Applications/Utilities", homeApps]
                let bundleURL = runningBundleURL ?? folders
                    .map { URL(fileURLWithPath: $0).appendingPathComponent(app + ".app") }
                    .first { FileManager.default.fileExists(atPath: $0.path) }
                guard let bundleURL else {
                    continuation.resume(returning: nil)
                    return
                }
                let raw = NSWorkspace.shared.icon(forFile: bundleURL.path)
                continuation.resume(returning: rasterizeIcon(raw, pixels: 36))
            }
        }
    }

    /// Rejects relative paths, NUL bytes, and `..` segments.
    public static func isSafeAbsolutePath(_ path: String) -> Bool {
        guard path.hasPrefix("/"), !path.contains("\0") else { return false }
        return !path.split(separator: "/").contains("..")
    }

    /// Rejects path separators, NUL bytes, `.` and `..` before probing `/Applications`.
    public static func isSafeAppName(_ name: String) -> Bool {
        !name.isEmpty && !name.contains("/") && !name.contains("\0") && name != "." && name != ".."
    }

    private static func rasterizeIcon(_ icon: NSImage, pixels: Int) -> NSImage? {
        guard let rep = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ) else { return nil }
        rep.size = NSSize(width: CGFloat(pixels) / 2, height: CGFloat(pixels) / 2)
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        guard let ctx = NSGraphicsContext(bitmapImageRep: rep) else { return nil }
        NSGraphicsContext.current = ctx
        ctx.imageInterpolation = .high
        icon.draw(
            in: NSRect(origin: .zero, size: rep.size),
            from: .zero,
            operation: .copy,
            fraction: 1
        )
        guard let cg = rep.cgImage else { return nil }
        return NSImage(cgImage: cg, size: rep.size)
    }
}
