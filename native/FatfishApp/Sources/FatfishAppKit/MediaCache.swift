import AppKit
import FatfishCore
import Foundation
import Observation

/// Bounded LRU caches for downsampled moment thumbnails, confirmed missing pictures, and
/// rasterized Retina 64x64 app icons, loaded asynchronously off `@MainActor`.
@MainActor
@Observable
public final class MediaCache {
    public static let defaultMaxCachedPictures = 12
    public static let defaultMaxCachedFullPictures = 4
    public static let lightboxPixelSize = 1568
    public static let defaultMaxMissingPictures = 256
    public static let defaultMaxCachedIcons = 128

    /// Downsampled thumbnails of recently visited moments' windows.
    public private(set) var pictures: [MomentItem.ID: NSImage] = [:]
    /// Items whose image lookup confirmed no picture exists (prevents stuck placeholders in mixed moments).
    /// Strictly bounded via `missingPictureCache` so memory stays capped across long sessions.
    public private(set) var missingPictures: Set<MomentItem.ID> = []
    /// Rasterized 64x64 Retina app icons.
    public private(set) var icons: [String: NSImage] = [:]

    @ObservationIgnored private let viewsDirectory: URL
    @ObservationIgnored private var pictureGeneration = 0
    @ObservationIgnored private var lightboxGeneration = 0
    @ObservationIgnored private var iconGeneration = 0
    @ObservationIgnored private var pictureCache: BoundedLRU<MomentItem.ID, NSImage>
    @ObservationIgnored private var fullPictureCache: BoundedLRU<MomentItem.ID, NSImage>
    @ObservationIgnored private var missingPictureCache: BoundedLRU<MomentItem.ID, Bool>
    @ObservationIgnored private var pictureLoading: Set<MomentItem.ID> = []
    @ObservationIgnored private var iconCache: BoundedLRU<String, NSImage?>
    @ObservationIgnored private var iconAttempted: Set<String> = []

    public init(
        maxCachedPictures: Int = defaultMaxCachedPictures,
        maxCachedFullPictures: Int = defaultMaxCachedFullPictures,
        maxMissingPictures: Int = defaultMaxMissingPictures,
        maxCachedIcons: Int = defaultMaxCachedIcons,
        viewsDirectory: URL = SecureImageLoader.defaultViewsDirectory()
    ) {
        self.viewsDirectory = viewsDirectory
        self.pictureCache = BoundedLRU(capacity: maxCachedPictures)
        self.fullPictureCache = BoundedLRU(capacity: maxCachedFullPictures)
        self.missingPictureCache = BoundedLRU(capacity: maxMissingPictures)
        self.iconCache = BoundedLRU(capacity: maxCachedIcons)
    }

    /// Leave the timeline's small thumbnails in place on the way into an
    /// interview. A pending decode may finish but must not refill this cache.
    public func clearLightboxPictures() {
        lightboxGeneration &+= 1
        fullPictureCache.removeAll()
    }

    public func clearPictures() {
        pictureGeneration += 1
        pictureCache.removeAll()
        clearLightboxPictures()
        missingPictureCache.removeAll()
        pictures = [:]
        missingPictures = []
        pictureLoading = []
    }

    public func clearAll() {
        clearPictures()
        iconGeneration += 1
        iconCache.removeAll()
        icons = [:]
        iconAttempted = []
    }

    /// Lazily loads a single visible card's downsampled thumbnail off MainActor, unlinking the
    /// materialized view file immediately after `fstat` and maintaining bounded LRU caches.
    /// Marks `item.id` in `missingPictures` ONLY on genuine `.notFound` or
    /// `.refused(code: "image_not_found")`; task cancellation, `.busy`, and transient errors
    /// return cleanly without poisoning `missingPictures`.
    public func ensurePicture(
        for item: MomentItem,
        fetchURL: () async throws(FatfishError) -> URL
    ) async {
        if pictureCache.touch(item.id) != nil || missingPictureCache.touch(item.id) != nil {
            return
        }
        guard !pictureLoading.contains(item.id) else { return }
        let generation = pictureGeneration
        pictureLoading.insert(item.id)
        defer {
            if generation == pictureGeneration {
                pictureLoading.remove(item.id)
            }
        }

        let url: URL
        do throws(FatfishError) {
            url = try await fetchURL()
        } catch .notFound, .refused(code: "image_not_found") {
            if !Task.isCancelled, generation == pictureGeneration {
                markPictureMissing(item.id)
            }
            return
        } catch {
            // Cancellation, `.busy`, or transient/unsafe errors never poison `missingPictures`.
            return
        }

        // Always unlink & decode off MainActor so no materialized view file is left behind,
        // even if the SwiftUI view task was cancelled after `show_image` already materialized it.
        let decoded = await SecureImageLoader.loadAndUnlinkThumbnail(
            atPath: url.path,
            viewsDirectory: viewsDirectory,
            maxPixelSize: 960
        )
        guard generation == pictureGeneration else { return }
        if let decoded {
            pictureCache.insert(decoded, for: item.id)
            pictures = pictureCache.storage
        }
    }

    /// Only cache the lightbox size. A larger clipboard or file export must
    /// fetch the original and should be released when the export completes.
    public func loadFullPicture(
        for item: MomentItem,
        maxPixelSize: Int = MediaCache.lightboxPixelSize,
        fetchURL: () async throws(FatfishError) -> URL
    ) async -> NSImage? {
        let isLightbox = maxPixelSize == Self.lightboxPixelSize
        let lightbox = lightboxGeneration
        if isLightbox, let cached = fullPictureCache.touch(item.id) {
            return cached
        }
        if missingPictureCache.touch(item.id) != nil {
            return nil
        }
        let generation = pictureGeneration

        let url: URL
        do throws(FatfishError) {
            url = try await fetchURL()
        } catch .notFound, .refused(code: "image_not_found") {
            if !Task.isCancelled, generation == pictureGeneration {
                markPictureMissing(item.id)
            }
            return nil
        } catch {
            // Cancellation, `.busy`, or transient/unsafe errors never poison `missingPictures`.
            return nil
        }

        // Always unlink & decode off MainActor so no materialized view file is left behind,
        // even if the lightbox task was cancelled after `show_image` already materialized it.
        let decoded = await SecureImageLoader.loadAndUnlinkThumbnail(
            atPath: url.path,
            viewsDirectory: viewsDirectory,
            maxPixelSize: maxPixelSize
        )
        guard !Task.isCancelled, generation == pictureGeneration, let decoded else { return nil }
        if isLightbox, lightbox == lightboxGeneration {
            fullPictureCache.insert(decoded, for: item.id)
        }
        return decoded
    }

    /// Asynchronously resolves and caches 64x64 Retina rasterized icons for `apps` in one batch off MainActor.
    /// Guarded by `iconGeneration` (not `Task.isCancelled`) so a scrolled-away row still delivers
    /// its decoded icons without poisoning `iconAttempted`. Tracks misses in LRU order so
    /// `iconAttempted` stays strictly bounded to `maxCachedIcons`.
    public func ensureIcons(for apps: [String]) async {
        var missing: [String] = []
        for app in apps {
            if iconAttempted.contains(app) {
                iconCache.touch(app)
            } else {
                iconAttempted.insert(app)
                missing.append(app)
            }
        }
        guard !missing.isEmpty else { return }
        let generation = iconGeneration
        var evictedIcons = false
        var nextIcons = icons
        for app in missing {
            for evicted in iconCache.insert(nil, for: app) {
                iconAttempted.remove(evicted)
                if nextIcons.removeValue(forKey: evicted) != nil {
                    evictedIcons = true
                }
            }
        }
        if evictedIcons {
            icons = nextIcons
        }

        let safe = missing.filter { iconAttempted.contains($0) && SecureImageLoader.isSafeAppName($0) }
        guard !safe.isEmpty else { return }
        let safeSet = Set(safe)
        var runningByName: [String: URL] = [:]
        var runningByBundleID: [String: URL] = [:]
        for running in NSWorkspace.shared.runningApplications {
            guard let url = running.bundleURL else { continue }
            if let name = running.localizedName, safeSet.contains(name), runningByName[name] == nil {
                runningByName[name] = url
            }
            if let bundleID = running.bundleIdentifier?.lowercased(), runningByBundleID[bundleID] == nil {
                runningByBundleID[bundleID] = url
            }
        }

        var loaded: [(String, NSImage)] = []
        for app in safe {
            let runningURL = runningByName[app]
                ?? SupportedApps.bundleIDs(forAppName: app)
                    .compactMap { runningByBundleID[$0.lowercased()] }
                    .first
            if let image = await SecureImageLoader.loadAppIcon(named: app, runningBundleURL: runningURL) {
                loaded.append((app, image))
            }
        }
        guard generation == iconGeneration, !loaded.isEmpty else { return }

        var updated = icons
        var changed = false
        for (app, image) in loaded where iconAttempted.contains(app) {
            for evicted in iconCache.insert(image, for: app) {
                iconAttempted.remove(evicted)
                updated.removeValue(forKey: evicted)
            }
            updated[app] = image
            changed = true
        }
        if changed {
            icons = updated
        }
    }

    /// Single-app fallback for views whose app name wasn't prefetched from the timeline.
    public func ensureIcon(for app: String) async {
        await ensureIcons(for: [app])
    }

    private func markPictureMissing(_ id: MomentItem.ID) {
        for evicted in missingPictureCache.insert(true, for: id) {
            missingPictures.remove(evicted)
        }
        missingPictures.insert(id)
    }
}
