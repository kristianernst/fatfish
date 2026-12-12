import AppKit
import Darwin
import FatfishCore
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
        guard maxPixelSize > 0 else { return nil }
        return withVerifiedView(atPath: path, viewsDirectory: viewsDirectory) { dirFD, fileName, fd, st in
            let expected = Int(st.st_size)
            var data = Data()
            data.reserveCapacity(min(expected, maxImageBytes))
            defer { scrubData(&data) }

            var buf = [UInt8](repeating: 0, count: 65_536)
            defer { scrubBytes(&buf) }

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
            unlinkVerifiedInode(dirFD: dirFD, fileName: fileName, expected: st)
            return decodeThumbnail(from: data, maxPixelSize: maxPixelSize)
        }
    }

    /// Unlinks an owner-only regular PNG/WebP view file strictly confined to `viewsDirectory`
    /// without decoding it (used to clean up late replies from cancelled `show_image` RPCs).
    /// Refuses (without unlinking) anything outside `viewsDirectory`, symlinks, open permissions,
    /// or non-image files. Returns `true` only when a verified view file was unlinked.
    @discardableResult
    public static func unlinkViewIfSafe(
        atPath path: String,
        viewsDirectory: URL = defaultViewsDirectory()
    ) -> Bool {
        withVerifiedView(atPath: path, viewsDirectory: viewsDirectory) { dirFD, fileName, fd, st in
            var header = [UInt8](repeating: 0, count: 12)
            defer { scrubBytes(&header) }
            var totalRead = 0
            while totalRead < header.count {
                let count = header.withUnsafeMutableBytes { raw -> Int in
                    guard let base = raw.baseAddress else { return 0 }
                    return Darwin.read(fd, base + totalRead, raw.count - totalRead)
                }
                if count > 0 {
                    totalRead += count
                } else if count == 0 {
                    break
                } else if errno == EINTR {
                    continue
                } else {
                    return false
                }
            }
            guard hasSupportedImageMagic(header[..<totalRead]) else { return false }
            return unlinkVerifiedInode(dirFD: dirFD, fileName: fileName, expected: st)
        } ?? false
    }

    /// Opens an owner-only (`0600`) regular file strictly confined to canonical `viewsDirectory`,
    /// verifies directory and file metadata, and invokes `body`.
    private static func withVerifiedView<R>(
        atPath path: String,
        viewsDirectory: URL,
        _ body: (_ dirFD: Int32, _ fileName: String, _ fd: Int32, _ st: stat) -> R?
    ) -> R? {
        guard FatfishClient.isSafeAbsolutePath(path) else { return nil }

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

        return body(dirFD, fileName, fd, st)
    }

    /// Confirms the directory entry still names the exact same verified inode before unlinking.
    @discardableResult
    private static func unlinkVerifiedInode(dirFD: Int32, fileName: String, expected st: stat) -> Bool {
        var entrySt = stat()
        guard Darwin.fstatat(dirFD, fileName, &entrySt, AT_SYMLINK_NOFOLLOW) == 0,
            entrySt.st_dev == st.st_dev,
            entrySt.st_ino == st.st_ino
        else { return false }
        return Darwin.unlinkat(dirFD, fileName, 0) == 0
    }

    private static func canonicalPath(of path: String) -> String? {
        guard let resolved = Darwin.realpath(path, nil) else { return nil }
        defer { Darwin.free(resolved) }
        return String(cString: resolved)
    }

    private static func hasSupportedImageMagic<C: RandomAccessCollection>(_ bytes: C) -> Bool where C.Element == UInt8 {
        let count = bytes.count
        // PNG signature: 89 50 4E 47 0D 0A 1A 0A
        if count >= 8, bytes.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
            return true
        }
        // WebP signature: "RIFF" + 4-byte length + "WEBP"
        if count >= 12 {
            let start = bytes.startIndex
            func byte(_ offset: Int) -> UInt8 { bytes[bytes.index(start, offsetBy: offset)] }
            if byte(0) == 0x52, byte(1) == 0x49, byte(2) == 0x46, byte(3) == 0x46,
                byte(8) == 0x57, byte(9) == 0x45, byte(10) == 0x42, byte(11) == 0x50
            {
                return true
            }
        }
        return false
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

    /// Resolves and rasterizes an installed app's icon to a crisp Retina `64x64` px bitmap off
    /// `@MainActor`, rejecting any traversal characters in `app`. Resolution order:
    /// 1. `runningBundleURL` (already matched from `NSWorkspace.shared.runningApplications`)
    /// 2. LaunchServices lookup (`NSWorkspace.shared.urlForApplication(withBundleIdentifier:)`)
    ///    across canonical bundle IDs in `SupportedApps` (covers CoreServices like `Finder`,
    ///    aliased `.app` names like `Code` -> `Visual Studio Code.app`, `iTerm2` -> `iTerm.app`,
    ///    and apps installed in custom directories)
    /// 3. Direct `<folder>/<app>.app` probe across standard Applications directories.
    public static func loadAppIcon(
        named app: String,
        runningBundleURL: URL?,
        bundleID: String? = nil
    ) async -> NSImage? {
        guard isSafeAppName(app) else { return nil }
        return await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                let bundleURL = runningBundleURL
                    ?? resolveInstalledBundleURL(forAppName: app, bundleID: bundleID)
                guard let bundleURL else {
                    continuation.resume(returning: nil)
                    return
                }
                let raw = NSWorkspace.shared.icon(forFile: bundleURL.path)
                continuation.resume(returning: rasterizeIcon(raw, pixels: 64))
            }
        }
    }

    /// Cached index of installed `.app` bundles keyed by lowercased filename stem, `CFBundleDisplayName`,
    /// and `CFBundleName` across standard macOS application folders (including Setapp, JetBrains Toolbox,
    /// Chrome Apps, Utilities, and CoreServices). Built once lazily off `@MainActor`.
    private static let installedAppIndex: [String: URL] = buildInstalledAppIndex()

    private static func buildInstalledAppIndex() -> [String: URL] {
        let fm = FileManager.default
        let homeApps = fm.homeDirectoryForCurrentUser.appending(path: "Applications").path
        let roots = [
            "/Applications",
            "/Applications/Utilities",
            "/Applications/Setapp",
            homeApps,
            homeApps + "/JetBrains Toolbox",
            homeApps + "/Chrome Apps.localized",
            "/System/Applications",
            "/System/Applications/Utilities",
            "/System/Library/CoreServices",
        ]
        var index: [String: URL] = [:]

        func register(_ appURL: URL) {
            let stem = appURL.deletingPathExtension().lastPathComponent
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .lowercased()
            if !stem.isEmpty, index[stem] == nil {
                index[stem] = appURL
            }
            if let bundle = Bundle(url: appURL), let info = bundle.infoDictionary {
                for key in ["CFBundleDisplayName", "CFBundleName"] {
                    if let raw = info[key] as? String {
                        let name = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                        if !name.isEmpty, index[name] == nil {
                            index[name] = appURL
                        }
                    }
                }
            }
        }

        for root in roots {
            let rootURL = URL(fileURLWithPath: root)
            guard let children = try? fm.contentsOfDirectory(
                at: rootURL,
                includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey],
                options: [.skipsHiddenFiles]
            ) else { continue }
            for child in children {
                if child.pathExtension.caseInsensitiveCompare("app") == .orderedSame {
                    register(child)
                } else if (root == "/Applications" || root == homeApps),
                    let vals = try? child.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey]),
                    vals.isDirectory == true,
                    vals.isSymbolicLink != true,
                    let nested = try? fm.contentsOfDirectory(
                        at: child,
                        includingPropertiesForKeys: nil,
                        options: [.skipsHiddenFiles]
                    )
                {
                    for entry in nested where entry.pathExtension.caseInsensitiveCompare("app") == .orderedSame {
                        register(entry)
                    }
                }
            }
        }
        return index
    }

    /// Resolves an installed macOS `.app` bundle URL via explicit `bundleID`, `SupportedApps`
    /// bundle IDs, direct Applications probe, or the cached multi-directory `.app` index so ANY
    /// installed Mac app gets its authentic `.app` icon even when not running or listed.
    public static func resolveInstalledBundleURL(forAppName app: String, bundleID: String? = nil) -> URL? {
        guard isSafeAppName(app) else { return nil }
        let workspace = NSWorkspace.shared
        var candidateIDs: [String] = []
        if let bundleID, !bundleID.isEmpty {
            candidateIDs.append(bundleID)
        }
        for knownID in SupportedApps.bundleIDs(forAppName: app) where !candidateIDs.contains(knownID) {
            candidateIDs.append(knownID)
        }
        for candidateID in candidateIDs {
            if let url = workspace.urlForApplication(withBundleIdentifier: candidateID) {
                return url
            }
        }
        let homeApps = FileManager.default.homeDirectoryForCurrentUser.appending(path: "Applications").path
        let folders = [
            "/Applications",
            "/Applications/Utilities",
            "/Applications/Setapp",
            "/System/Applications",
            "/System/Applications/Utilities",
            homeApps,
            homeApps + "/JetBrains Toolbox",
        ]
        if let direct = folders
            .map({ URL(fileURLWithPath: $0).appendingPathComponent(app + ".app") })
            .first(where: { FileManager.default.fileExists(atPath: $0.path) })
        {
            return direct
        }
        var key = app.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if key.hasSuffix(".app") {
            key = String(key.dropLast(4))
        }
        return installedAppIndex[key]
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
