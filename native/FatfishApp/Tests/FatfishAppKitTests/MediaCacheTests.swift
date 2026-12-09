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
}
