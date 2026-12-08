import AppKit
import Darwin
import Foundation
import ImageIO

/// Loads materialized appshot view files safely off `@MainActor` (confining reads and unlinks to
/// the canonical views directory, rejecting symlinks, non-regular files, open permissions, non-image
/// payloads, and oversized files), unlinks the plaintext view file via `unlinkat` once verified,
/// zeroizes transient pixel buffers, and decodes downsampled thumbnails via `CGImageSource`. Also
/// loads rasterized app icons off `@MainActor` with path-traversal protection.
public enum SecureImageLoader {
    public static let maxImageBytes = 16 * 1024 * 1024

    /// Resolves the fatfish materialized views cache directory matching `src/bin/fatfish/main.rs`:
    /// `<FATFISH_HOME>/cache/views`, else `<XDG_CACHE_HOME>/fatfish/views`, else `~/.cache/fatfish/views`.
    public static func defaultViewsDirectory(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        homeDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
    ) -> URL {
        if let fatfishHome = environment["FATFISH_HOME"], !fatfishHome.isEmpty {
            return URL(fileURLWithPath: fatfishHome, isDirectory: true)
                .appendingPathComponent("cache/views", isDirectory: true)
        }
        if let xdgCache = environment["XDG_CACHE_HOME"], xdgCache.hasPrefix("/") {
            return URL(fileURLWithPath: xdgCache, isDirectory: true)
                .appendingPathComponent("fatfish/views", isDirectory: true)
        }
        return homeDirectory.appendingPathComponent(".cache/fatfish/views", isDirectory: true)
    }

    /// Reads an owner-only (`0600`) regular image file confined to `viewsDirectory`, verifies its
    /// image magic header and inode identity, unlinks it via `unlinkat`, scrubs transient buffers,
    /// and decodes a thumbnail bounded by `maxPixelSize` off `@MainActor`.
    public static func loadAndUnlinkThumbnail(
        atPath path: String,
        viewsDirectory: URL = defaultViewsDirectory(),
        maxPixelSize: Int = 960
    ) async -> NSImage? {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(
                    returning: loadAndUnlinkThumbnailSync(
                        atPath: path,
                        viewsDirectory: viewsDirectory,
                        maxPixelSize: maxPixelSize
                    )
                )
            }
        }
    }

    /// Synchronous helper for unit tests and background queue execution.
    /// Refuses (without unlinking) any path whose canonical parent directory is not `viewsDirectory`,
    /// any symlink, any file with group/other permissions, or any non-PNG/WebP payload.
    public static func loadAndUnlinkThumbnailSync(
        atPath path: String,
        viewsDirectory: URL = defaultViewsDirectory(),
        maxPixelSize: Int = 960
    ) -> NSImage? {
        guard isSafeAbsolutePath(path), maxPixelSize > 0 else { return nil }

        let targetURL = URL(fileURLWithPath: path)
        let fileName = targetURL.lastPathComponent
        let parentPath = targetURL.deletingLastPathComponent().path
        guard !fileName.isEmpty, fileName != ".", fileName != "..",
            !fileName.contains("/"), !fileName.contains("\0")
        else { return nil }

        // Confine strictly to the canonical views directory BEFORE opening or unlinking anything.
        var viewsLstat = stat()
        guard Darwin.lstat(viewsDirectory.path, &viewsLstat) == 0,
            (viewsLstat.st_mode & S_IFMT) == S_IFDIR,
            let canonicalViews = canonicalPath(of: viewsDirectory.path),
            let canonicalParent = canonicalPath(of: parentPath),
            canonicalParent == canonicalViews
        else { return nil }

        let dirFD = Darwin.open(canonicalViews, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard dirFD >= 0 else { return nil }
        defer { Darwin.close(dirFD) }

        var dirSt = stat()
        guard Darwin.fstat(dirFD, &dirSt) == 0,
            (dirSt.st_mode & S_IFMT) == S_IFDIR,
            dirSt.st_uid == geteuid(),
            (dirSt.st_mode & 0o022) == 0
        else { return nil }

        let fd = Darwin.openat(dirFD, fileName, O_RDONLY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { return nil }
        defer { Darwin.close(fd) }

        var st = stat()
        guard Darwin.fstat(fd, &st) == 0 else { return nil }
        guard (st.st_mode & S_IFMT) == S_IFREG else { return nil }
        guard st.st_uid == geteuid() else { return nil }
        guard (st.st_mode & 0o077) == 0 else { return nil }
        guard st.st_size > 0, st.st_size <= Int64(maxImageBytes) else { return nil }

        let expected = Int(st.st_size)
        var data = Data()
        data.reserveCapacity(min(expected, maxImageBytes))
        defer { scrub(&data) }

        var buf = [UInt8](repeating: 0, count: 65_536)
        defer { scrub(&buf) }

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
        guard !data.isEmpty, hasSupportedImageMagic(data) else { return nil }

        // Confirm the directory entry still names the exact same verified inode before unlinking.
        var entrySt = stat()
        if Darwin.fstatat(dirFD, fileName, &entrySt, AT_SYMLINK_NOFOLLOW) == 0,
            entrySt.st_dev == st.st_dev,
            entrySt.st_ino == st.st_ino
        {
            _ = Darwin.unlinkat(dirFD, fileName, 0)
        }

        return decodeThumbnail(from: data, maxPixelSize: maxPixelSize)
    }

    private static func canonicalPath(of path: String) -> String? {
        guard let resolved = Darwin.realpath(path, nil) else { return nil }
        defer { Darwin.free(resolved) }
        return String(cString: resolved)
    }

    private static func hasSupportedImageMagic(_ data: Data) -> Bool {
        // PNG signature: 89 50 4E 47 0D 0A 1A 0A
        if data.count >= 8, data.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
            return true
        }
        // WebP signature: "RIFF" + 4-byte length + "WEBP"
        if data.count >= 12,
            data[0] == 0x52, data[1] == 0x49, data[2] == 0x46, data[3] == 0x46,
            data[8] == 0x57, data[9] == 0x45, data[10] == 0x42, data[11] == 0x50
        {
            return true
        }
        return false
    }

    private static func scrub(_ bytes: inout [UInt8]) {
        bytes.withUnsafeMutableBytes { raw in
            guard let base = raw.baseAddress, raw.count > 0 else { return }
            _ = Darwin.memset_s(base, raw.count, 0, raw.count)
        }
    }

    private static func scrub(_ data: inout Data) {
        data.withUnsafeMutableBytes { raw in
            guard let base = raw.baseAddress, raw.count > 0 else { return }
            _ = Darwin.memset_s(base, raw.count, 0, raw.count)
        }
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
