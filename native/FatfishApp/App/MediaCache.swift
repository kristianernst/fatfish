import AppKit
import FatfishAppKit
import FatfishCore
import Observation

/// Bounded LRU caches for downsampled moment thumbnails and rasterized 36x36 app icons,
/// loaded asynchronously off `@MainActor`.
@Observable
final class MediaCache {
    private static let maxCachedPictures = 8
    private static let maxCachedIcons = 64

    /// Downsampled thumbnails of the selected moment's windows.
    private(set) var pictures: [MomentItem.ID: NSImage] = [:]
    /// Rasterized 36x36 app icons.
    private(set) var icons: [String: NSImage] = [:]

    @ObservationIgnored private var pictureGeneration = 0
    @ObservationIgnored private var iconGeneration = 0
    @ObservationIgnored private var pictureOrder: [MomentItem.ID] = []
    @ObservationIgnored private var pictureLoading: Set<MomentItem.ID> = []
    @ObservationIgnored private var mountedPictures: Set<MomentItem.ID> = []
    @ObservationIgnored private var iconAttempted: Set<String> = []
    @ObservationIgnored private var iconOrder: [String] = []

    func clearPictures() {
        pictureGeneration += 1
        pictures = [:]
        pictureOrder = []
        pictureLoading = []
        mountedPictures = []
    }

    func clearAll() {
        clearPictures()
        iconGeneration += 1
        icons = [:]
        iconAttempted = []
        iconOrder = []
    }

    func pictureAppeared(_ id: MomentItem.ID) {
        mountedPictures.insert(id)
    }

    func pictureDisappeared(_ id: MomentItem.ID) {
        mountedPictures.remove(id)
    }

    /// Lazily loads a single visible card's downsampled thumbnail off MainActor, unlinking the
    /// materialized view file immediately after `fstat` and maintaining a bounded LRU cache.
    func ensurePicture(for item: MomentItem, fetchURL: () async -> URL?) async {
        if pictures[item.id] != nil {
            touchPictureLRU(item.id)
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

        guard let url = await fetchURL() else { return }
        // Always unlink & decode off MainActor so no materialized view file is left behind.
        let decoded = await SecureImageLoader.loadAndUnlinkThumbnail(atPath: url.path, maxPixelSize: 960)
        guard generation == pictureGeneration else { return }
        if let decoded {
            storePicture(decoded, for: item.id)
        }
    }

    /// Asynchronously resolves and caches a 36x36 rasterized icon for `app` off MainActor.
    /// Guarded by `iconGeneration` (not `Task.isCancelled`) so a scrolled-away row still delivers
    /// its decoded icon to remaining rows without poisoning `iconAttempted`. Tracks misses in LRU
    /// order so `iconAttempted` stays strictly bounded to `maxCachedIcons`.
    func ensureIcon(for app: String) async {
        guard !iconAttempted.contains(app) else { return }
        let generation = iconGeneration
        iconAttempted.insert(app)
        iconOrder.removeAll { $0 == app }
        iconOrder.append(app)
        while iconOrder.count > Self.maxCachedIcons {
            let evicted = iconOrder.removeFirst()
            icons.removeValue(forKey: evicted)
            iconAttempted.remove(evicted)
        }
        guard SecureImageLoader.isSafeAppName(app) else { return }
        let runningBundleURL = NSWorkspace.shared.runningApplications.first { $0.localizedName == app }?.bundleURL
        guard let image = await SecureImageLoader.loadAppIcon(named: app, runningBundleURL: runningBundleURL) else { return }
        guard generation == iconGeneration, iconAttempted.contains(app) else { return }
        icons[app] = image
    }

    private func touchPictureLRU(_ id: MomentItem.ID) {
        pictureOrder.removeAll { $0 == id }
        pictureOrder.append(id)
    }

    private func storePicture(_ image: NSImage, for id: MomentItem.ID) {
        pictures[id] = image
        touchPictureLRU(id)
        // Prefer evicting unmounted off-screen thumbnails first so still-mounted cards never blank.
        while pictureOrder.count > Self.maxCachedPictures {
            if let unmountedIdx = pictureOrder.firstIndex(where: { !mountedPictures.contains($0) && $0 != id }) {
                let evicted = pictureOrder.remove(at: unmountedIdx)
                pictures.removeValue(forKey: evicted)
            } else if pictureOrder.count > Self.maxCachedPictures * 2 {
                let evicted = pictureOrder.removeFirst()
                pictures.removeValue(forKey: evicted)
            } else {
                break
            }
        }
    }
}
