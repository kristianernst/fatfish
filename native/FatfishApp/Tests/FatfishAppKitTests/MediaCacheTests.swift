import AppKit
import FatfishCore
import Foundation
import Testing

@testable import FatfishAppKit

@MainActor
@Suite struct MediaCacheTests {
    private static func sampleItem(id: String) -> MomentItem {
        MomentItem(
            id: id,
            kind: .appshot,
            app: AppIdentity(name: "Editor"),
            place: nil,
            title: "Window \(id)",
            body: "",
            capturedAt: SyntheticFatfishData.now,
            hasImage: true
        )
    }

    private static func writeViewPNG(named name: String, in viewsDir: URL) throws -> URL {
        guard let rep = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 32, pixelsHigh: 20,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ), let png = rep.representation(using: .png, properties: [:]) else {
            throw FatfishError.unreadable
        }
        let file = viewsDir.appending(path: name)
        try png.write(to: file)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
        return file
    }

    /// Cancelling mid-`showImage` must NEVER poison `missingPictures`, so revisiting the card
    /// loads the thumbnail cleanly on retry.
    @Test func cancellingMidShowImageDoesNotMarkMissingAndRetriesCleanly() async throws {
        let fm = FileManager.default
        let viewsDir = fm.temporaryDirectory.appending(path: "fatfish-media-\(UUID().uuidString)")
        try fm.createDirectory(at: viewsDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: viewsDir) }

        let viewFile = try Self.writeViewPNG(named: "pic-1.png", in: viewsDir)
        let cache = MediaCache(viewsDirectory: viewsDir)
        let item = Self.sampleItem(id: "pic-1")

        var enteredContinuation: CheckedContinuation<Void, Never>?
        var releaseContinuation: CheckedContinuation<Void, Never>?

        let entered = Task {
            await withCheckedContinuation { continuation in
                enteredContinuation = continuation
            }
        }
        let firstTask = Task {
            await cache.ensurePicture(for: item) { () async throws(FatfishError) -> URL in
                enteredContinuation?.resume()
                await withCheckedContinuation { continuation in
                    releaseContinuation = continuation
                }
                if Task.isCancelled {
                    throw .busy
                }
                return viewFile
            }
        }

        await entered.value
        firstTask.cancel()
        releaseContinuation?.resume()
        await firstTask.value

        #expect(!cache.missingPictures.contains(item.id))
        #expect(cache.pictures[item.id] == nil)
        #expect(fm.fileExists(atPath: viewFile.path))

        // Even if a backend returns `.refused(code: "image_not_found")` after task cancellation,
        // the cancelled task must not mark the item missing.
        let cancelledNotFound = Task {
            await cache.ensurePicture(for: item) { () async throws(FatfishError) -> URL in
                throw .refused(code: "image_not_found")
            }
        }
        cancelledNotFound.cancel()
        await cancelledNotFound.value
        #expect(!cache.missingPictures.contains(item.id))

        // Uncancelled retry loads the thumbnail and unlinks the materialized view file.
        await cache.ensurePicture(for: item) { () async throws(FatfishError) -> URL in
            viewFile
        }
        #expect(cache.pictures[item.id] != nil)
        #expect(!cache.missingPictures.contains(item.id))
        #expect(!fm.fileExists(atPath: viewFile.path))
    }

    @Test func busyAndTransientErrorsDoNotMarkPictureMissing() async throws {
        let fm = FileManager.default
        let viewsDir = fm.temporaryDirectory.appending(path: "fatfish-media-err-\(UUID().uuidString)")
        try fm.createDirectory(at: viewsDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: viewsDir) }

        let cache = MediaCache(viewsDirectory: viewsDir)
        let item = Self.sampleItem(id: "transient-1")

        for error in [FatfishError.busy, .unreadable, .journalUnavailable, .usage] {
            await cache.ensurePicture(for: item) { () async throws(FatfishError) -> URL in
                throw error
            }
            #expect(!cache.missingPictures.contains(item.id), "transient error \(error) must not mark missing")
        }
    }

    @Test func genuineMissingErrorsMarkMissingAndStayLRUBounded() async throws {
        let fm = FileManager.default
        let viewsDir = fm.temporaryDirectory.appending(path: "fatfish-media-lru-\(UUID().uuidString)")
        try fm.createDirectory(at: viewsDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: viewsDir) }

        let cache = MediaCache(maxMissingPictures: 3, viewsDirectory: viewsDir)
        let m1 = Self.sampleItem(id: "m1")
        let m2 = Self.sampleItem(id: "m2")
        let m3 = Self.sampleItem(id: "m3")
        let m4 = Self.sampleItem(id: "m4")

        await cache.ensurePicture(for: m1) { () async throws(FatfishError) -> URL in
            throw .refused(code: "image_not_found")
        }
        await cache.ensurePicture(for: m2) { () async throws(FatfishError) -> URL in
            throw .notFound
        }
        await cache.ensurePicture(for: m3) { () async throws(FatfishError) -> URL in
            throw .refused(code: "image_not_found")
        }
        #expect(cache.missingPictures == ["m1", "m2", "m3"])

        // Revisiting m1 touches its LRU entry without invoking fetchURL again.
        var refetchedM1 = false
        await cache.ensurePicture(for: m1) { () async throws(FatfishError) -> URL in
            refetchedM1 = true
            throw .notFound
        }
        #expect(!refetchedM1)

        // Inserting m4 evicts the least recently used missing entry (m2), keeping capacity capped at 3.
        await cache.ensurePicture(for: m4) { () async throws(FatfishError) -> URL in
            throw .notFound
        }
        #expect(cache.missingPictures == ["m1", "m3", "m4"])
        #expect(cache.missingPictures.count == 3)
    }

    /// End-to-end proof across `MediaCache` + `FatfishClient` + `FatfishTransport`: cancelling
    /// mid-`show_image` keeps the warm RPC child alive, unlinks the late view file, leaves
    /// `missingPictures` clean, and lets the next visit decode and cache the thumbnail.
    @Test func cancelledTransportShowImageKeepsWarmChildUnlinksLateViewAndRetries() async throws {
        let fm = FileManager.default
        let folder = fm.temporaryDirectory.appending(path: "fatfish-media-e2e-\(UUID().uuidString)")
        let viewsDir = folder.appending(path: "views", directoryHint: .isDirectory)
        try fm.createDirectory(at: viewsDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: folder) }

        let fixture = try Self.writeViewPNG(named: "fixture.png", in: folder)
        let executable = folder.appending(path: "fatfish")
        let script = #"""
            #!/bin/sh
            echo "$1" >> "$0.spawns"
            if [ "$1" = rpc ]; then
              count=0
              while IFS= read -r line; do
                id=${line#*\"id\":}; id=${id%%[,\}]*}
                if printf '%s' "$line" | grep -q '"cmd":"show_image"'; then
                  count=$((count + 1))
                  if [ "$count" -eq 1 ]; then
                    : > "$0.first_started"
                    waited=0
                    while [ ! -f "$0.release" ] && [ "$waited" -lt 400 ]; do
                      sleep 0.01
                      waited=$((waited + 1))
                    done
                    cp "$0.fixture" "$0.views/first.png"
                    chmod 0600 "$0.views/first.png"
                    : > "$0.first_materialized"
                    printf '{"id":%s,"ok":true,"result":{"id":"e2e-1","image_path":"%s","mime_type":"image/png","width":32,"height":20}}\n' "$id" "$0.views/first.png"
                  else
                    cp "$0.fixture" "$0.views/second.png"
                    chmod 0600 "$0.views/second.png"
                    printf '{"id":%s,"ok":true,"result":{"id":"e2e-1","image_path":"%s","mime_type":"image/png","width":32,"height":20}}\n' "$id" "$0.views/second.png"
                  fi
                else
                  printf '{"id":%s,"ok":false,"code":"usage","retryable":false}\n' "$id"
                fi
              done
              exit 0
            fi
            """#
            .replacingOccurrences(of: "$0.fixture", with: fixture.path)
            .replacingOccurrences(of: "$0.views", with: viewsDir.path)
        try Data(script.utf8).write(to: executable)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)

        let transport = FatfishTransport(executable: executable, viewsDirectory: viewsDir)
        defer { transport.shutdown() }
        let client = FatfishClient(backend: transport)
        let cache = MediaCache(viewsDirectory: viewsDir)
        let item = Self.sampleItem(id: "e2e-1")

        let firstTask = Task {
            await cache.ensurePicture(for: item) { () async throws(FatfishError) -> URL in
                try await client.image(of: item.id)
            }
        }
        let startedURL = URL(fileURLWithPath: executable.path + ".first_started")
        let deadline = ContinuousClock.now + .seconds(2)
        while ContinuousClock.now < deadline && !fm.fileExists(atPath: startedURL.path) {
            try? await Task.sleep(for: .milliseconds(5))
        }
        #expect(fm.fileExists(atPath: startedURL.path))
        firstTask.cancel()
        // Wait briefly so Swift cancellation propagates into `FatfishTransport` before releasing the child reply.
        try? await Task.sleep(for: .milliseconds(30))
        try Data().write(to: URL(fileURLWithPath: executable.path + ".release"))
        await firstTask.value

        #expect(!cache.missingPictures.contains(item.id))
        #expect(cache.pictures[item.id] == nil)
        #expect(fm.fileExists(atPath: executable.path + ".first_materialized"))
        #expect(!fm.fileExists(atPath: viewsDir.appending(path: "first.png").path))

        // Retry over the exact same warm child succeeds and unlinks the second view file.
        await cache.ensurePicture(for: item) { () async throws(FatfishError) -> URL in
            try await client.image(of: item.id)
        }
        #expect(cache.pictures[item.id] != nil)
        #expect(!cache.missingPictures.contains(item.id))
        #expect(!fm.fileExists(atPath: viewsDir.appending(path: "second.png").path))

        let spawns = (try? String(contentsOf: URL(fileURLWithPath: executable.path + ".spawns"), encoding: .utf8))?
            .split(separator: "\n").map(String.init) ?? []
        #expect(spawns == ["rpc"])
    }

    @Test func interviewReleasesLargeImagesWithoutDowngradingExportsOrDroppingThumbnails() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appending(path: "fatfish-cache-\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: dir) }
        let cache = MediaCache(viewsDirectory: dir)
        let item = Self.sampleItem(id: "sample")
        let thumb = try Self.writeViewPNG(named: "thumb.png", in: dir)
        await cache.ensurePicture(for: item) { () async throws(FatfishError) in thumb }
        let thumbnail = try #require(cache.pictures[item.id])
        let small = try Self.writeViewPNG(named: "lightbox.png", in: dir)
        let preview = await cache.loadFullPicture(for: item) { () async throws(FatfishError) in small }
        #expect(preview != nil)
        let large = try Self.writeViewPNG(named: "export.png", in: dir)
        let export = await cache.loadFullPicture(for: item, maxPixelSize: 4096) { () async throws(FatfishError) in large }
        #expect(export != nil && export !== preview)
        #expect(!fm.fileExists(atPath: large.path))
        let stillCached = await cache.loadFullPicture(for: item) { () async throws(FatfishError) in throw .usage }
        #expect(stillCached === preview)

        let other = Self.sampleItem(id: "in-flight")
        let pending = try Self.writeViewPNG(named: "pending.png", in: dir)
        let result = await cache.loadFullPicture(for: other) { () async throws(FatfishError) in
            cache.clearLightboxPictures()
            return pending
        }
        #expect(result != nil)
        #expect(!fm.fileExists(atPath: pending.path))
        #expect(cache.pictures[item.id] === thumbnail)
        for missed in [item, other] {
            let image = await cache.loadFullPicture(for: missed) { () async throws(FatfishError) in throw .busy }
            #expect(image == nil)
        }
    }

    @Test func loadFullPictureEnforcesLRUUnlinksViewsAndStaysCancelSafe() async throws {
        let fm = FileManager.default
        let viewsDir = fm.temporaryDirectory.appending(path: "fatfish-full-pic-\(UUID().uuidString)")
        try fm.createDirectory(at: viewsDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: viewsDir) }

        #expect(MediaCache.defaultMaxCachedFullPictures == 4)
        let cache = MediaCache(maxCachedFullPictures: 2, viewsDirectory: viewsDir)
        let p1 = Self.sampleItem(id: "full-1")
        let p2 = Self.sampleItem(id: "full-2")
        let p3 = Self.sampleItem(id: "full-3")

        // 1. Load p1 and p2 -> both decoded, view files unlinked immediately.
        var fetches: [String] = []
        let f1 = try Self.writeViewPNG(named: "full-1.png", in: viewsDir)
        let img1 = await cache.loadFullPicture(for: p1) { () async throws(FatfishError) -> URL in
            fetches.append(p1.id)
            return f1
        }
        #expect(img1 != nil)
        #expect(!fm.fileExists(atPath: f1.path))

        let f2 = try Self.writeViewPNG(named: "full-2.png", in: viewsDir)
        let img2 = await cache.loadFullPicture(for: p2) { () async throws(FatfishError) -> URL in
            fetches.append(p2.id)
            return f2
        }
        #expect(img2 != nil)
        #expect(!fm.fileExists(atPath: f2.path))
        #expect(fetches == ["full-1", "full-2"])

        // 2. Touch p1 from LRU cache without invoking fetchURL; loading p3 evicts p2.
        let cached1 = await cache.loadFullPicture(for: p1) { () async throws(FatfishError) -> URL in
            fetches.append("unexpected-\(p1.id)")
            throw .usage
        }
        #expect(cached1 != nil)
        #expect(fetches == ["full-1", "full-2"])

        let f3 = try Self.writeViewPNG(named: "full-3.png", in: viewsDir)
        let img3 = await cache.loadFullPicture(for: p3) { () async throws(FatfishError) -> URL in
            fetches.append(p3.id)
            return f3
        }
        #expect(img3 != nil)
        #expect(!fm.fileExists(atPath: f3.path))

        // p2 was evicted, so loading it again invokes fetchURL; p1 is still cached.
        let f2Again = try Self.writeViewPNG(named: "full-2-again.png", in: viewsDir)
        let img2Again = await cache.loadFullPicture(for: p2) { () async throws(FatfishError) -> URL in
            fetches.append(p2.id)
            return f2Again
        }
        #expect(img2Again != nil)
        #expect(!fm.fileExists(atPath: f2Again.path))
        #expect(fetches == ["full-1", "full-2", "full-3", "full-2"])

        // 3. clearPictures() clears the full-picture cache too.
        cache.clearPictures()
        let f3Again = try Self.writeViewPNG(named: "full-3-again.png", in: viewsDir)
        let img3Again = await cache.loadFullPicture(for: p3) { () async throws(FatfishError) -> URL in
            fetches.append("after-clear-\(p3.id)")
            return f3Again
        }
        #expect(img3Again != nil)
        #expect(!fm.fileExists(atPath: f3Again.path))
        #expect(fetches.last == "after-clear-full-3")

        // 4. Busy and cancellation never poison missingPictures, and a file materialized before cancel is still unlinked.
        let pBusy = Self.sampleItem(id: "full-busy")
        let busyImg = await cache.loadFullPicture(for: pBusy) { () async throws(FatfishError) -> URL in
            throw .busy
        }
        #expect(busyImg == nil)
        #expect(!cache.missingPictures.contains(pBusy.id))

        let pCancel = Self.sampleItem(id: "full-cancel")
        let fCancel = try Self.writeViewPNG(named: "full-cancel.png", in: viewsDir)
        let cancelTask = Task { () -> NSImage? in
            await cache.loadFullPicture(for: pCancel) { () async throws(FatfishError) -> URL in
                fCancel
            }
        }
        cancelTask.cancel()
        let cancelledResult = await cancelTask.value
        #expect(cancelledResult == nil)
        #expect(!cache.missingPictures.contains(pCancel.id))
        #expect(!fm.fileExists(atPath: fCancel.path))

        // Retrying after cancel succeeds cleanly.
        let fCancelRetry = try Self.writeViewPNG(named: "full-cancel-retry.png", in: viewsDir)
        let retryImg = await cache.loadFullPicture(for: pCancel) { () async throws(FatfishError) -> URL in
            fCancelRetry
        }
        #expect(retryImg != nil)
        #expect(!fm.fileExists(atPath: fCancelRetry.path))
    }
}
