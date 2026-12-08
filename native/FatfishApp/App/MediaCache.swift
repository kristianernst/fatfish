import AppKit
import FatfishAppKit
import FatfishCore
import Observation

/// Bounded LRU caches for downsampled moment thumbnails and rasterized 36x36 app icons,
/// loaded asynchronously off `@MainActor`.
@Observable
final class MediaCache {
    private static let maxCachedPictures = 12
    private static let maxCachedIcons = 64

    /// Downsampled thumbnails of recently visited moments' windows.
    private(set) var pictures: [MomentItem.ID: NSImage] = [:]
    /// Items whose image lookup returned none (prevents stuck placeholders in mixed moments).
    private(set) var missingPictures: Set<MomentItem.ID> = []
    /// Rasterized 36x36 app icons.
    private(set) var icons: [String: NSImage] = [:]

    @ObservationIgnored private var pictureGeneration = 0
    @ObservationIgnored private var iconGeneration = 0
    @ObservationIgnored private var pictureCache = BoundedLRU<MomentItem.ID, NSImage>(capacity: maxCachedPictures)
    @ObservationIgnored private var pictureLoading: Set<MomentItem.ID> = []
    @ObservationIgnored private var iconCache = BoundedLRU<String, NSImage?>(capacity: maxCachedIcons)
    @ObservationIgnored private var iconAttempted: Set<String> = []

    func clearPictures() {
        pictureGeneration += 1
        pictureCache.removeAll()
        pictures = [:]
        missingPictures = []
        pictureLoading = []
    }

    func clearAll() {
        clearPictures()
        iconGeneration += 1
        iconCache.removeAll()
        icons = [:]
        iconAttempted = []
    }

    /// Lazily loads a single visible card's downsampled thumbnail off MainActor, unlinking the
    /// materialized view file immediately after `fstat` and maintaining a bounded LRU cache.
    func ensurePicture(for item: MomentItem, fetchURL: () async -> URL?) async {
        if pictureCache.touch(item.id) != nil || missingPictures.contains(item.id) {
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

        guard let url = await fetchURL() else {
            if generation == pictureGeneration {
                missingPictures.insert(item.id)
            }
            return
        }
        // Always unlink & decode off MainActor so no materialized view file is left behind.
        let decoded = await SecureImageLoader.loadAndUnlinkThumbnail(atPath: url.path, maxPixelSize: 960)
        guard generation == pictureGeneration else { return }
        if let decoded {
            pictureCache.insert(decoded, for: item.id)
            pictures = pictureCache.storage
        } else {
            missingPictures.insert(item.id)
        }
    }

    /// Asynchronously resolves and caches 36x36 rasterized icons for `apps` in one batch off MainActor.
    /// Guarded by `iconGeneration` (not `Task.isCancelled`) so a scrolled-away row still delivers
    /// its decoded icons without poisoning `iconAttempted`. Tracks misses in LRU order so
    /// `iconAttempted` stays strictly bounded to `maxCachedIcons`.
    func ensureIcons(for apps: [String]) async {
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
        var runningBundles: [String: URL] = [:]
        for running in NSWorkspace.shared.runningApplications {
            if let name = running.localizedName, safeSet.contains(name), runningBundles[name] == nil, let url = running.bundleURL {
                runningBundles[name] = url
            }
        }

        var loaded: [(String, NSImage)] = []
        for app in safe {
            if let image = await SecureImageLoader.loadAppIcon(named: app, runningBundleURL: runningBundles[app]) {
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
    func ensureIcon(for app: String) async {
        await ensureIcons(for: [app])
    }
}
