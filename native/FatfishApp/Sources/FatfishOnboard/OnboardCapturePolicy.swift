import CoreGraphics
import FatfishAppKit
import FatfishCore
import Foundation

/// Exact screen-to-frame coordinate mapping for one captured frame, accounting for ScreenCaptureKit
/// letterboxing/pillarboxing (`SCStreamFrameInfo.contentRect` * `scaleFactor`) and any encoder scaling.
public struct OnboardFrameGeometry: Equatable, Hashable, Sendable {
    /// On-screen bounds of the shared content in global CoreGraphics top-left screen points.
    public let screenRect: CGRect
    /// Bounds of the active captured content inside the encoded PNG frame, in encoded pixels.
    public let contentRectInPixels: CGRect
    /// Full encoded PNG width in pixels.
    public let encodedWidth: Int
    /// Full encoded PNG height in pixels.
    public let encodedHeight: Int

    public init(screenRect: CGRect, contentRectInPixels: CGRect, encodedWidth: Int, encodedHeight: Int) {
        self.screenRect = screenRect
        self.contentRectInPixels = contentRectInPixels
        self.encodedWidth = max(0, encodedWidth)
        self.encodedHeight = max(0, encodedHeight)
    }

    public static let empty = OnboardFrameGeometry(
        screenRect: .zero,
        contentRectInPixels: .zero,
        encodedWidth: 0,
        encodedHeight: 0
    )

    /// Resolves exact frame geometry from ScreenCaptureKit sample attachments and encoded dimensions.
    /// Cross-checks `contentRectInSurfacePoints * scaleFactor` against `surfaceSize` and `contentScale`
    /// so resized/letterboxed windows and multi-display setups always map clicks accurately.
    public static func resolve(
        screenRect: CGRect,
        surfaceSize: CGSize,
        encodedSize: (width: Int, height: Int),
        contentRectInSurfacePoints: CGRect? = nil,
        scaleFactor: Double? = nil,
        contentScale: Double? = nil
    ) -> OnboardFrameGeometry {
        let encW = max(0, encodedSize.width)
        let encH = max(0, encodedSize.height)
        guard screenRect.isFiniteAndPositive, encW > 0, encH > 0 else {
            return .empty
        }

        let surfW = (surfaceSize.width.isFinite && surfaceSize.width > 0) ? surfaceSize.width : CGFloat(encW)
        let surfH = (surfaceSize.height.isFinite && surfaceSize.height > 0) ? surfaceSize.height : CGFloat(encH)
        let surfaceBounds = CGRect(x: 0, y: 0, width: surfW, height: surfH)
        let safeScale = scaleFactor.flatMap { ($0.isFinite && $0 >= 0.5 && $0 <= 16.0) ? $0 : nil } ?? 1.0

        let contentInSurface: CGRect
        if let rawContent = contentRectInSurfacePoints, rawContent.isFiniteAndPositive {
            let scaled = CGRect(
                x: rawContent.origin.x * safeScale,
                y: rawContent.origin.y * safeScale,
                width: rawContent.size.width * safeScale,
                height: rawContent.size.height * safeScale
            )
            let expectedFromContentScale: CGSize? = contentScale.flatMap { cs in
                guard cs.isFinite, cs > 0, cs <= 16 else { return nil }
                return CGSize(
                    width: screenRect.width * safeScale * cs,
                    height: screenRect.height * safeScale * cs
                )
            }
            if fits(scaled, within: surfaceBounds) {
                // If `contentScale` strongly agrees with unscaled `rawContent` and NOT `scaled`,
                // prefer `rawContent`; otherwise honor Apple's spec (`contentRect` in surface points * `scaleFactor`).
                if safeScale > 1.01,
                    let expected = expectedFromContentScale,
                    fits(rawContent, within: surfaceBounds),
                    sizeError(rawContent.size, expected) + 4.0 < sizeError(scaled.size, expected)
                {
                    contentInSurface = clamp(rawContent, to: surfaceBounds)
                } else {
                    contentInSurface = clamp(scaled, to: surfaceBounds)
                }
            } else if fits(rawContent, within: surfaceBounds) {
                contentInSurface = clamp(rawContent, to: surfaceBounds)
            } else {
                contentInSurface = aspectFit(contentAspect: screenRect.size, into: surfaceBounds.size)
            }
        } else {
            contentInSurface = aspectFit(contentAspect: screenRect.size, into: surfaceBounds.size)
        }

        let scaleToEncodedX = CGFloat(encW) / surfW
        let scaleToEncodedY = CGFloat(encH) / surfH
        let contentInEncoded = CGRect(
            x: contentInSurface.origin.x * scaleToEncodedX,
            y: contentInSurface.origin.y * scaleToEncodedY,
            width: contentInSurface.size.width * scaleToEncodedX,
            height: contentInSurface.size.height * scaleToEncodedY
        )

        return OnboardFrameGeometry(
            screenRect: screenRect,
            contentRectInPixels: contentInEncoded,
            encodedWidth: encW,
            encodedHeight: encH
        )
    }

    /// Maps a global CoreGraphics top-left screen point into encoded frame pixel coordinates,
    /// returning `nil` when the point lies outside `screenRect`.
    public func framePoint(forScreenPoint point: CGPoint) -> (x: Int, y: Int)? {
        guard point.x.isFinite, point.y.isFinite,
            screenRect.isFiniteAndPositive,
            contentRectInPixels.isFiniteAndPositive,
            encodedWidth > 0, encodedHeight > 0,
            screenRect.contains(point)
        else { return nil }

        let nx = (point.x - screenRect.minX) / screenRect.width
        let ny = (point.y - screenRect.minY) / screenRect.height
        let px = contentRectInPixels.minX + nx * contentRectInPixels.width
        let py = contentRectInPixels.minY + ny * contentRectInPixels.height
        let clampedX = min(max(Int(px.rounded()), 0), encodedWidth - 1)
        let clampedY = min(max(Int(py.rounded()), 0), encodedHeight - 1)
        return (clampedX, clampedY)
    }

    /// Scales and clamps a ScreenCaptureKit surface-pixel dirty rect into encoded PNG pixel space.
    public func mapDirtyRect(_ surfaceDirtyRect: CGRect, surfaceSize: CGSize) -> OnboardWireMessage.Rect? {
        guard surfaceDirtyRect.isFiniteAndPositive,
            encodedWidth > 0, encodedHeight > 0,
            surfaceSize.width.isFinite, surfaceSize.height.isFinite,
            surfaceSize.width > 0, surfaceSize.height > 0
        else { return nil }

        let sx = CGFloat(encodedWidth) / surfaceSize.width
        let sy = CGFloat(encodedHeight) / surfaceSize.height
        let scaled = CGRect(
            x: surfaceDirtyRect.minX * sx,
            y: surfaceDirtyRect.minY * sy,
            width: surfaceDirtyRect.width * sx,
            height: surfaceDirtyRect.height * sy
        )
        let bounds = CGRect(x: 0, y: 0, width: encodedWidth, height: encodedHeight)
        let clipped = scaled.intersection(bounds)
        guard !clipped.isNull, !clipped.isEmpty else { return nil }

        let x0 = max(0, min(encodedWidth - 1, Int(clipped.minX.rounded(.down))))
        let y0 = max(0, min(encodedHeight - 1, Int(clipped.minY.rounded(.down))))
        let x1 = max(x0 + 1, min(encodedWidth, Int(clipped.maxX.rounded(.up))))
        let y1 = max(y0 + 1, min(encodedHeight, Int(clipped.maxY.rounded(.up))))
        return OnboardWireMessage.Rect(x: x0, y: y0, width: x1 - x0, height: y1 - y0)
    }

    /// Converts a Cocoa global point (origin bottom-left of primary screen) into CoreGraphics
    /// global top-left screen points across single- and multi-display layouts.
    public static func screenPointFromCocoa(_ cocoaPoint: CGPoint, primaryScreenHeight: CGFloat) -> CGPoint? {
        guard cocoaPoint.x.isFinite, cocoaPoint.y.isFinite,
            primaryScreenHeight.isFinite, primaryScreenHeight > 0
        else { return nil }
        return CGPoint(x: cocoaPoint.x, y: primaryScreenHeight - cocoaPoint.y)
    }

    /// Returns a new fitted stream pixel size when a resized window's target dimensions diverge
    /// meaningfully (`>= 16 px`) from `current`, avoiding letterbox blur without thrashing on jitter.
    public static func updatedStreamSize(
        current: (width: Int, height: Int),
        screenRect: CGRect,
        scaleFactor: Double,
        tolerancePixels: Int = 16
    ) -> (width: Int, height: Int)? {
        guard screenRect.isFiniteAndPositive,
            scaleFactor.isFinite, scaleFactor >= 0.5, scaleFactor <= 16.0
        else { return nil }
        let rawW = max(1, Int((screenRect.width * scaleFactor).rounded()))
        let rawH = max(1, Int((screenRect.height * scaleFactor).rounded()))
        let target = StrippedPNGEncoder.fittedSize(width: rawW, height: rawH)
        guard abs(target.width - current.width) >= tolerancePixels
            || abs(target.height - current.height) >= tolerancePixels
        else { return nil }
        return target
    }

    private static func fits(_ rect: CGRect, within bounds: CGRect) -> Bool {
        rect.minX >= -2.0
            && rect.minY >= -2.0
            && rect.maxX <= bounds.width + 2.0
            && rect.maxY <= bounds.height + 2.0
    }

    private static func clamp(_ rect: CGRect, to bounds: CGRect) -> CGRect {
        let clamped = rect.intersection(bounds)
        return (!clamped.isNull && clamped.isFiniteAndPositive) ? clamped : bounds
    }

    private static func sizeError(_ a: CGSize, _ b: CGSize) -> CGFloat {
        abs(a.width - b.width) + abs(a.height - b.height)
    }

    private static func aspectFit(contentAspect: CGSize, into surface: CGSize) -> CGRect {
        guard contentAspect.width > 0, contentAspect.height > 0, surface.width > 0, surface.height > 0 else {
            return CGRect(origin: .zero, size: surface)
        }
        let scale = min(surface.width / contentAspect.width, surface.height / contentAspect.height)
        let w = contentAspect.width * scale
        let h = contentAspect.height * scale
        return CGRect(x: (surface.width - w) * 0.5, y: (surface.height - h) * 0.5, width: w, height: h)
    }
}

private extension CGRect {
    var isFiniteAndPositive: Bool {
        origin.x.isFinite && origin.y.isFinite
            && size.width.isFinite && size.height.isFinite
            && size.width > 0 && size.height > 0
    }
}

/// Pure window selection helper for choosing the real focused app window over tiny 1x1 helper windows.
public enum OnboardWindowSelection {
    public static let minimumSubstantialEdge: CGFloat = 32

    public struct Candidate: Equatable, Sendable {
        public let frame: CGRect
        public let title: String?

        public init(frame: CGRect, title: String?) {
            self.frame = frame
            self.title = title
        }

        public var isSubstantial: Bool {
            frame.width.isFinite && frame.height.isFinite
                && frame.width >= OnboardWindowSelection.minimumSubstantialEdge
                && frame.height >= OnboardWindowSelection.minimumSubstantialEdge
        }
    }

    /// Picks the frontmost matching window among layer-0 candidates for a single app PID.
    /// Prefers exact AX frame + title match, then AX frame match, then AX title match, then the
    /// frontmost substantial (`>= 32x32 pt`) window, falling back to the first non-empty window.
    public static func selectShareWindowIndex(
        candidates: [Candidate],
        axFocusedFrame: CGRect?,
        axFocusedTitle: String?
    ) -> Int? {
        guard !candidates.isEmpty else { return nil }
        let cleanTitle = axFocusedTitle?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

        func framesMatch(_ a: CGRect, _ b: CGRect, tolerance: CGFloat) -> Bool {
            abs(a.minX - b.minX) <= tolerance
                && abs(a.minY - b.minY) <= tolerance
                && abs(a.width - b.width) <= tolerance
                && abs(a.height - b.height) <= tolerance
        }

        func titleMatches(_ candidateTitle: String?) -> Bool {
            guard !cleanTitle.isEmpty,
                let raw = candidateTitle?.trimmingCharacters(in: .whitespacesAndNewlines),
                !raw.isEmpty
            else { return false }
            return raw == cleanTitle
        }

        let substantialIndices = candidates.indices.filter { candidates[$0].isSubstantial }
        let searchOrder = substantialIndices.isEmpty ? Array(candidates.indices) : substantialIndices

        if let axFocusedFrame, axFocusedFrame.isFiniteAndPositive {
            if let exact = searchOrder.first(where: { framesMatch(candidates[$0].frame, axFocusedFrame, tolerance: 4) && titleMatches(candidates[$0].title) }) {
                return exact
            }
            if let byFrame = searchOrder.first(where: { framesMatch(candidates[$0].frame, axFocusedFrame, tolerance: 12) }) {
                return byFrame
            }
        }
        if !cleanTitle.isEmpty, let byTitle = searchOrder.first(where: { titleMatches(candidates[$0].title) }) {
            return byTitle
        }
        if let firstSubstantial = substantialIndices.first {
            return firstSubstantial
        }
        return candidates.indices.first { candidates[$0].frame.isFiniteAndPositive } ?? 0
    }
}

/// Compact visual fingerprint (`4x4` `TiledDhash` + `8x8` mean-luma cells = 192 B) computed directly
/// from a canonical `RedactedBitmap` in `< 0.25 ms` to filter static frames before PNG encoding and
/// detect subtle flat-color UI changes (checkboxes, toggles, highlights) after clicks.
public struct OnboardFrameSignature: Equatable, Hashable, Sendable {
    public static let lumaGrid = 8
    public static let lumaCellCount = lumaGrid * lumaGrid

    public let dhash: TiledDhash
    /// 64 row-major mean Rec.601 luma values (`8x8` grid).
    public let lumaCells: [UInt8]

    public init?(dhash: TiledDhash, lumaCells: [UInt8]) {
        guard lumaCells.count == Self.lumaCellCount else { return nil }
        self.dhash = dhash
        self.lumaCells = lumaCells
    }

    /// Computes both `TiledDhash` and the `8x8` luma grid directly from a canonical `RedactedBitmap`.
    public static func from(_ bitmap: RedactedBitmap) -> OnboardFrameSignature? {
        bitmap.withUnsafeRGBABytes { rgba in
            fromRGBA(rgba, width: bitmap.width, height: bitmap.height)
        }
    }

    public static func fromRGBA(_ rgba: UnsafeBufferPointer<UInt8>, width: Int, height: Int) -> OnboardFrameSignature? {
        guard let dhash = TiledDhash.fromRGBA(rgba, width: width, height: height),
            let base = rgba.baseAddress
        else { return nil }

        var cells = [UInt8](repeating: 0, count: lumaCellCount)
        let maxSamplesPerAxis = 8
        for cy in 0..<lumaGrid {
            let y0 = (cy * height) / lumaGrid
            let y1 = min(max(((cy + 1) * height) / lumaGrid, y0 + 1), height)
            let stepY = max((y1 - y0) / maxSamplesPerAxis, 1)
            for cx in 0..<lumaGrid {
                let x0 = (cx * width) / lumaGrid
                let x1 = min(max(((cx + 1) * width) / lumaGrid, x0 + 1), width)
                let stepX = max((x1 - x0) / maxSamplesPerAxis, 1)
                var sum: UInt32 = 0
                var count: UInt32 = 0
                var y = y0
                while y < y1 {
                    let rowOff = y * width
                    var x = x0
                    while x < x1 {
                        let off = (rowOff + x) * 4
                        let luma = (77 &* UInt32(base[off]) &+ 150 &* UInt32(base[off + 1]) &+ 29 &* UInt32(base[off + 2])) >> 8
                        sum &+= luma
                        count &+= 1
                        x += stepX
                    }
                    y += stepY
                }
                cells[cy * lumaGrid + cx] = UInt8(truncatingIfNeeded: sum / max(count, 1))
            }
        }
        return OnboardFrameSignature(dhash: dhash, lumaCells: cells)
    }

    /// Computes the exact same `4x4` `TiledDhash` + `8x8` luma signature directly from a locked
    /// CoreVideo `kCVPixelFormatType_32BGRA` buffer (handling arbitrary `bytesPerRow` padding) with
    /// zero intermediate image or `RedactedBitmap` allocations.
    public static func fromBGRA(
        _ bgra: UnsafeRawBufferPointer,
        width: Int,
        height: Int,
        bytesPerRow: Int
    ) -> OnboardFrameSignature? {
        guard width > 0, height > 0 else { return nil }
        let (minRowBytes, rowOverflow) = width.multipliedReportingOverflow(by: 4)
        guard !rowOverflow, bytesPerRow >= minRowBytes else { return nil }
        let (priorRowsBytes, priorOverflow) = (height - 1).multipliedReportingOverflow(by: bytesPerRow)
        guard !priorOverflow else { return nil }
        let (requiredBytes, totalOverflow) = priorRowsBytes.addingReportingOverflow(minRowBytes)
        guard !totalOverflow, bgra.count >= requiredBytes,
            let rawBase = bgra.baseAddress
        else { return nil }
        let base = rawBase.assumingMemoryBound(to: UInt8.self)

        // 4x4 tiled 9x8 dHash matching TiledDhash.fromRGBA bit-for-bit (BGRA byte order: B, G, R, A).
        let tileGrid = TiledDhash.tileGrid
        let sampleRows = 8
        let sampleCols = 9
        let maxCellSamples = 6
        var hashes = [UInt64](repeating: 0, count: TiledDhash.tileCount)
        for ty in 0..<tileGrid {
            let tileY0 = (ty * height) / tileGrid
            let tileY1 = min(max(((ty + 1) * height) / tileGrid, tileY0 + 1), height)
            let tileH = tileY1 - tileY0
            for tx in 0..<tileGrid {
                let tileX0 = (tx * width) / tileGrid
                let tileX1 = min(max(((tx + 1) * width) / tileGrid, tileX0 + 1), width)
                let tileW = tileX1 - tileX0

                var hash: UInt64 = 0
                var bit: UInt32 = 0
                for r in 0..<sampleRows {
                    let y0 = tileY0 + (r * tileH) / sampleRows
                    let y1 = min(max(tileY0 + ((r + 1) * tileH) / sampleRows, y0 + 1), height)
                    let stepY = max((y1 - y0) / maxCellSamples, 1)

                    var prevMean: UInt32 = 0
                    for c in 0..<sampleCols {
                        let x0 = tileX0 + (c * tileW) / sampleCols
                        let x1 = min(max(tileX0 + ((c + 1) * tileW) / sampleCols, x0 + 1), width)
                        let stepX = max((x1 - x0) / maxCellSamples, 1)

                        var sum: UInt32 = 0
                        var count: UInt32 = 0
                        var y = y0
                        while y < y1 {
                            let rowOff = y * bytesPerRow
                            var x = x0
                            while x < x1 {
                                let off = rowOff + x * 4
                                let luma =
                                    (77 &* UInt32(base[off + 2])
                                        &+ 150 &* UInt32(base[off + 1])
                                        &+ 29 &* UInt32(base[off])) >> 8
                                sum &+= luma
                                count &+= 1
                                x += stepX
                            }
                            y += stepY
                        }
                        let mean = sum / max(count, 1)
                        if c > 0 {
                            if prevMean > mean {
                                hash |= UInt64(1) &<< bit
                            }
                            bit &+= 1
                        }
                        prevMean = mean
                    }
                }
                hashes[ty * tileGrid + tx] = hash
            }
        }
        guard let dhash = TiledDhash(tiles: hashes) else { return nil }

        // 8x8 mean Rec.601 luma grid matching fromRGBA bit-for-bit.
        var cells = [UInt8](repeating: 0, count: lumaCellCount)
        let maxSamplesPerAxis = 8
        for cy in 0..<lumaGrid {
            let y0 = (cy * height) / lumaGrid
            let y1 = min(max(((cy + 1) * height) / lumaGrid, y0 + 1), height)
            let stepY = max((y1 - y0) / maxSamplesPerAxis, 1)
            for cx in 0..<lumaGrid {
                let x0 = (cx * width) / lumaGrid
                let x1 = min(max(((cx + 1) * width) / lumaGrid, x0 + 1), width)
                let stepX = max((x1 - x0) / maxSamplesPerAxis, 1)
                var sum: UInt32 = 0
                var count: UInt32 = 0
                var y = y0
                while y < y1 {
                    let rowOff = y * bytesPerRow
                    var x = x0
                    while x < x1 {
                        let off = rowOff + x * 4
                        let luma =
                            (77 &* UInt32(base[off + 2])
                                &+ 150 &* UInt32(base[off + 1])
                                &+ 29 &* UInt32(base[off])) >> 8
                        sum &+= luma
                        count &+= 1
                        x += stepX
                    }
                    y += stepY
                }
                cells[cy * lumaGrid + cx] = UInt8(truncatingIfNeeded: sum / max(count, 1))
            }
        }
        return OnboardFrameSignature(dhash: dhash, lumaCells: cells)
    }

    /// True when two frames are visually indistinguishable (suppressing cursor-twitch and
    /// blinking-caret noise before PNG compression while letting real UI edits pass through).
    public func isVirtuallyIdentical(to other: OnboardFrameSignature) -> Bool {
        var maxTileHamming = 0
        var totalHamming = 0
        for index in 0..<TiledDhash.tileCount {
            let dist = (dhash.tiles[index] ^ other.dhash.tiles[index]).nonzeroBitCount
            if dist > maxTileHamming { maxTileHamming = dist }
            totalHamming += dist
        }
        if maxTileHamming > 1 || totalHamming > 2 {
            return false
        }
        var maxLumaDelta = 0
        var shiftedCells = 0
        for index in 0..<Self.lumaCellCount {
            let delta = abs(Int(lumaCells[index]) - Int(other.lumaCells[index]))
            if delta > maxLumaDelta { maxLumaDelta = delta }
            if delta >= 3 { shiftedCells += 1 }
        }
        return maxLumaDelta <= 4 && shiftedCells <= 1
    }

    /// True when two frames differ meaningfully (used to detect post-click visual reactions).
    public func differsSignificantly(from other: OnboardFrameSignature) -> Bool {
        !isVirtuallyIdentical(to: other)
    }
}

/// Pure, bounded Swift-side visual change gate used before PNG encoding in `OnboardScreenCapture`.
public struct OnboardVisualChangeFilter: Sendable {
    private var lastSignature: OnboardFrameSignature?

    public init() {}

    public mutating func reset() {
        lastSignature = nil
    }

    /// Returns `true` if `signature` should be PNG-encoded and emitted (always `true` for the first
    /// frame after start/reopen or when `forced == true`), updating the reference signature when kept.
    public mutating func shouldEncode(_ signature: OnboardFrameSignature, forced: Bool) -> Bool {
        if forced {
            lastSignature = signature
            return true
        }
        guard let previous = lastSignature else {
            lastSignature = signature
            return true
        }
        if previous.isVirtuallyIdentical(to: signature) {
            return false
        }
        lastSignature = signature
        return true
    }
}

/// Coalesces `SCStream.updateConfiguration` resize and idle/pause throttling updates so rapid
/// window resizes or pause/resume toggles never thrash ScreenCaptureKit or get stuck stale.
package struct OnboardStreamConfigPolicy: Equatable, Sendable {
    package struct Update: Equatable, Sendable {
        package let width: Int
        package let height: Int
        package let throttled: Bool

        package init(width: Int, height: Int, throttled: Bool) {
            self.width = width
            self.height = height
            self.throttled = throttled
        }
    }

    package static let resizeCooldownMs: Int64 = 300
    package static let failureBackoffMs: Int64 = 1_000

    package private(set) var appliedWidth: Int = 0
    package private(set) var appliedHeight: Int = 0
    package private(set) var desiredWidth: Int = 0
    package private(set) var desiredHeight: Int = 0
    package private(set) var appliedThrottled = false
    package private(set) var desiredThrottled = false
    package private(set) var isUpdating = false
    private var lastResizeAttemptMs: Int64?
    private var nextAllowedAfterFailureMs: Int64?

    package init() {}

    package mutating func reset(width: Int = 0, height: Int = 0) {
        appliedWidth = max(0, width)
        appliedHeight = max(0, height)
        desiredWidth = appliedWidth
        desiredHeight = appliedHeight
        appliedThrottled = false
        desiredThrottled = false
        isUpdating = false
        lastResizeAttemptMs = nil
        nextAllowedAfterFailureMs = nil
    }

    package mutating func requestResize(
        screenRect: CGRect,
        scaleFactor: Double,
        nowMs: Int64
    ) -> Update? {
        guard appliedWidth > 0, appliedHeight > 0 else { return nil }
        let reference = (desiredWidth > 0 && desiredHeight > 0) ? (desiredWidth, desiredHeight) : (appliedWidth, appliedHeight)
        if let target = OnboardFrameGeometry.updatedStreamSize(
            current: reference,
            screenRect: screenRect,
            scaleFactor: scaleFactor
        ) {
            desiredWidth = target.width
            desiredHeight = target.height
        }
        return nextUpdate(nowMs: nowMs, prioritizeThrottleChange: false)
    }

    package mutating func requestThrottle(_ throttled: Bool, nowMs: Int64) -> Update? {
        desiredThrottled = throttled
        return nextUpdate(nowMs: nowMs, prioritizeThrottleChange: true)
    }

    package mutating func completeUpdate(
        _ completed: Update,
        succeeded: Bool,
        nowMs: Int64
    ) -> Update? {
        isUpdating = false
        if succeeded {
            appliedWidth = completed.width
            appliedHeight = completed.height
            appliedThrottled = completed.throttled
            nextAllowedAfterFailureMs = nil
        } else {
            nextAllowedAfterFailureMs = nowMs + Self.failureBackoffMs
            return nil
        }
        return nextUpdate(nowMs: nowMs, prioritizeThrottleChange: desiredThrottled != appliedThrottled)
    }

    private mutating func nextUpdate(nowMs: Int64, prioritizeThrottleChange: Bool) -> Update? {
        guard !isUpdating, appliedWidth > 0, appliedHeight > 0 else { return nil }
        let sizeChanged = desiredWidth > 0 && desiredHeight > 0
            && (desiredWidth != appliedWidth || desiredHeight != appliedHeight)
        let throttleChanged = desiredThrottled != appliedThrottled
        guard sizeChanged || throttleChanged else { return nil }
        if !prioritizeThrottleChange, let retryAfter = nextAllowedAfterFailureMs, nowMs < retryAfter {
            return nil
        }
        if !throttleChanged {
            if let last = lastResizeAttemptMs, nowMs - last < Self.resizeCooldownMs {
                return nil
            }
            lastResizeAttemptMs = nowMs
        } else if sizeChanged {
            lastResizeAttemptMs = nowMs
        }
        isUpdating = true
        return Update(
            width: desiredWidth > 0 ? desiredWidth : appliedWidth,
            height: desiredHeight > 0 ? desiredHeight : appliedHeight,
            throttled: desiredThrottled
        )
    }
}

/// Deterministic state machine for `SCContentSharingPicker` lifecycle so duplicate callbacks,
/// cancel-during-startCapture, and post-stop callbacks can never orphan a live stream or emit
/// spurious `onEnd` events.
package struct OnboardPickerLifecycle: Equatable, Sendable {
    package enum Phase: Equatable, Sendable {
        case idle
        case presenting
        case startingStream
    }

    package enum UpdateAction: Equatable, Sendable {
        case startStream
        case ignore
        case teardownActiveStream
    }

    package enum CancelAction: Equatable, Sendable {
        case finishCancelled(stopInFlightStream: Bool)
        case ignore
    }

    package private(set) var phase: Phase = .idle

    package init() {}

    package mutating func beginPresenting() -> Bool {
        guard phase == .idle else { return false }
        phase = .presenting
        return true
    }

    package mutating func receivePickerUpdate(hasActiveStream: Bool) -> UpdateAction {
        switch phase {
        case .presenting:
            phase = .startingStream
            return .startStream
        case .startingStream:
            return .ignore
        case .idle:
            return hasActiveStream ? .teardownActiveStream : .ignore
        }
    }

    package mutating func receivePickerCancelOrFailure() -> CancelAction {
        switch phase {
        case .presenting:
            phase = .idle
            return .finishCancelled(stopInFlightStream: false)
        case .startingStream:
            phase = .idle
            return .finishCancelled(stopInFlightStream: true)
        case .idle:
            return .ignore
        }
    }

    package mutating func finishStartAttempt() {
        phase = .idle
    }

    package mutating func reset() {
        phase = .idle
    }
}

/// Pause-aware audio-to-wall-clock timestamp mapper for `OnboardSpeechCapture`.
/// Keeps transcript word timestamps aligned with clicks and frames across pause/resume and
/// gate-block gaps without double-counting any pre-start `startPaused: true` hold.
public struct OnboardSpeechClock: Equatable, Sendable {
    public struct Shift: Equatable, Sendable {
        public let fromAudioMs: Int64
        public let deltaMs: Int64

        public init(fromAudioMs: Int64, deltaMs: Int64) {
            self.fromAudioMs = fromAudioMs
            self.deltaMs = deltaMs
        }
    }

    private var hasStartedAudio = false
    private var pausedAtWallMs: Int64?
    private var pausedAtAudioMs: Int64 = 0
    private var shifts: [Shift] = []
    private let maxShifts: Int

    public init(maxShifts: Int = 256) {
        self.maxShifts = max(1, maxShifts)
    }

    public var isAudioActive: Bool { hasStartedAudio && pausedAtWallMs == nil }

    /// Records transition into paused/muted state at `(wallMs, audioMs)`.
    /// Ignored before audio has ever started so `start(startPaused: true)` does not drift.
    public mutating func notePaused(atWallMs wallMs: Int64, audioMs: Int64) {
        guard hasStartedAudio, pausedAtWallMs == nil else { return }
        pausedAtWallMs = wallMs
        pausedAtAudioMs = max(0, audioMs)
    }

    /// Records transition into active audio flow at `wallMs`.
    /// Returns `true` on the very first activation (signaling the caller to anchor `listeningSinceMs`).
    @discardableResult
    public mutating func noteResumed(atWallMs wallMs: Int64) -> Bool {
        if !hasStartedAudio {
            hasStartedAudio = true
            pausedAtWallMs = nil
            return true
        }
        if let pauseStart = pausedAtWallMs {
            pausedAtWallMs = nil
            let gap = max(0, wallMs - pauseStart)
            if gap > 0 {
                if let last = shifts.last, last.fromAudioMs == pausedAtAudioMs {
                    shifts[shifts.count - 1] = Shift(fromAudioMs: last.fromAudioMs, deltaMs: last.deltaMs + gap)
                } else {
                    if maxShifts == 1, let last = shifts.last {
                        shifts[0] = Shift(fromAudioMs: pausedAtAudioMs, deltaMs: last.deltaMs + gap)
                        return false
                    } else if shifts.count >= maxShifts {
                        // Fold oldest two shifts together to stay strictly bounded in memory.
                        let merged = Shift(fromAudioMs: shifts[1].fromAudioMs, deltaMs: shifts[0].deltaMs + shifts[1].deltaMs)
                        shifts.removeFirst(2)
                        shifts.insert(merged, at: 0)
                    }
                    shifts.append(Shift(fromAudioMs: pausedAtAudioMs, deltaMs: gap))
                }
            }
        }
        return false
    }

    /// Maps an audio-stream-relative timestamp (ms since audio began) to wall-elapsed ms since
    /// first unpause, shifting only words whose audio occurred at or after each pause boundary.
    public func adjustedMilliseconds(forAudioMs audioMs: Int64) -> Int64 {
        let clamped = max(0, audioMs)
        var offset: Int64 = 0
        for shift in shifts where clamped >= shift.fromAudioMs {
            offset += shift.deltaMs
        }
        return clamped + offset
    }

    public mutating func reset() {
        hasStartedAudio = false
        pausedAtWallMs = nil
        pausedAtAudioMs = 0
        shifts.removeAll(keepingCapacity: false)
    }
}

/// Deterministic capture-flow state machine coordinating pre-click baselines, post-click settle
/// windows, rapid multi-click sequencing, still-screen fallbacks, OCR prioritization, and
/// fail-closed privacy gate transitions.
public struct OnboardInteractionCoordinator: Sendable {
    public static let postClickSettleMs: Int64 = 320
    public static let earlyChangeMinDelayMs: Int64 = 180
    public static let beforeClickFreshnessMs: Int64 = 3_000
    public static let reviewMatchWindowMs: Int64 = 3_500
    public static let maxPendingClickAgeMs: Int64 = 2_500
    public static let nonClickOCRCooldownMs: Int64 = 1_200
    public static let visualFrameMinIntervalMs: Int64 = 500
    public static let maxQueuedOCRJobs = 2

    public struct PreClickRecord: Equatable, Sendable {
        public let tsMs: Int64
        public let gateEpoch: UInt64
        public let app: String
        public let bundle: String
        public let windowTitle: String
        public let signature: OnboardFrameSignature?
        public let geometry: OnboardFrameGeometry?

        public init(
            tsMs: Int64,
            gateEpoch: UInt64,
            app: String,
            bundle: String,
            windowTitle: String,
            signature: OnboardFrameSignature?,
            geometry: OnboardFrameGeometry?
        ) {
            self.tsMs = tsMs
            self.gateEpoch = gateEpoch
            self.app = app
            self.bundle = bundle
            self.windowTitle = windowTitle
            self.signature = signature
            self.geometry = geometry
        }
    }

    public struct PendingClick: Equatable, Sendable {
        public let tsMs: Int64
        public let right: Bool
        public let screenPoint: CGPoint
        public let framePoint: (x: Int, y: Int)?
        public let app: String
        public let bundle: String
        public let windowTitle: String
        public let preClickSignature: OnboardFrameSignature?
        public var candidateTsMs: Int64?
        public var candidateChanged: Bool

        public static func == (lhs: PendingClick, rhs: PendingClick) -> Bool {
            lhs.tsMs == rhs.tsMs
                && lhs.right == rhs.right
                && lhs.screenPoint == rhs.screenPoint
                && lhs.framePoint?.x == rhs.framePoint?.x
                && lhs.framePoint?.y == rhs.framePoint?.y
                && lhs.app == rhs.app
                && lhs.bundle == rhs.bundle
                && lhs.windowTitle == rhs.windowTitle
                && lhs.preClickSignature == rhs.preClickSignature
                && lhs.candidateTsMs == rhs.candidateTsMs
                && lhs.candidateChanged == rhs.candidateChanged
        }
    }

    public struct PendingDwell: Equatable, Sendable {
        public let tsMs: Int64
        public let screenPoint: CGPoint
        public let framePoint: (x: Int, y: Int)?
        public let app: String
        public let bundle: String
        public let windowTitle: String

        public static func == (lhs: PendingDwell, rhs: PendingDwell) -> Bool {
            lhs.tsMs == rhs.tsMs
                && lhs.screenPoint == rhs.screenPoint
                && lhs.framePoint?.x == rhs.framePoint?.x
                && lhs.framePoint?.y == rhs.framePoint?.y
                && lhs.app == rhs.app
                && lhs.bundle == rhs.bundle
                && lhs.windowTitle == rhs.windowTitle
        }
    }

    public struct BeforeClickPlan: Equatable, Sendable {
        public let tsMs: Int64
        public let cursorX: Int?
        public let cursorY: Int?
        public let app: String
        public let bundle: String
        public let windowTitle: String
    }

    public struct ClickStartOutcome: Equatable, Sendable {
        /// When a previous click already had a held post-click candidate captured strictly before
        /// this new click, flush it first as the prior click's `after_click`!
        public let flushPriorClickCandidate: PendingClick?
        /// Emit the cached pre-click frame with OCR as `before_click` when the recorder does not
        /// already have a fresh, visually matching OCR'd baseline for this app.
        public let beforeClick: BeforeClickPlan?
        /// Delay before triggering post-click settle / still-screen fallback.
        public let settleAfterMs: Int64
    }

    public enum FrameDecision: Equatable, Sendable {
        /// Drop frame (captured at/before block/pause boundary or gate closed).
        case drop
        /// Captured before a pending click (`frame.tsMs < pendingClick.tsMs`): update pre-click
        /// cache (and optionally emit `before_click` if missing) without stealing the click!
        case preClickOnly(emitBeforeClick: BeforeClickPlan?)
        /// Hold this post-click frame briefly as the active `after_click` candidate while waiting
        /// for UI animation/render to settle (or flush on next click/stop).
        case holdPostClickCandidate(changed: Bool)
        /// Emit immediately (with trigger, cursor coords, whether it is a keyframe, whether it
        /// should run OCR, and whether it should appear in the UI evidence filmstrip).
        case emit(
            trigger: String,
            cursorX: Int?,
            cursorY: Int?,
            isKeyframe: Bool,
            needsOCR: Bool,
            addToFilmstrip: Bool
        )
    }

    public enum SettleDecision: Equatable, Sendable {
        case none
        /// Promote the held post-click candidate frame as `after_click`.
        case promoteHeldCandidate(PendingClick)
        /// No post-click frame arrived yet (still screen): request a one-shot still frame.
        case requestStillFrame
    }

    public struct GateOpenedOutcome: Equatable, Sendable {
        public let needsInitialStillCheck: Bool
        public let pendingClickSettle: SettleDecision
        public let remainingClickSettleMs: Int64?

        public init(
            needsInitialStillCheck: Bool,
            pendingClickSettle: SettleDecision,
            remainingClickSettleMs: Int64?
        ) {
            self.needsInitialStillCheck = needsInitialStillCheck
            self.pendingClickSettle = pendingClickSettle
            self.remainingClickSettleMs = remainingClickSettleMs
        }
    }

    public private(set) var isGateOpen = false
    public private(set) var isGatePending = false
    public private(set) var lastHardGateClosedAtMs: Int64 = 0
    public private(set) var preClick: PreClickRecord?
    public private(set) var pendingClick: PendingClick?
    public private(set) var pendingDwell: PendingDwell?
    public private(set) var needsInitialFrame = true

    private var lastOCRFrameTsMs: Int64?
    private var lastOCRApp: String?
    private var lastOCRBundle: String?
    private var lastOCRWindowTitle: String?
    private var lastOCRSignature: OnboardFrameSignature?
    private var lastNonClickOCRAtMs: Int64?
    private var lastKeyframeApp: String?
    private var lastKeyframeWindowTitle: String?
    private var lastVisualEmitAtMs: Int64?
    private var emittedBeforeForPendingClick = false

    public init() {}

    /// Marks the gate pending while AX verifies focus/window titles.
    /// Deliberately preserves `pendingClick` and `preClick` so normal clicks that trigger AX focus
    /// or title notifications are NEVER lost — while still holding capture closed (`isGatePending`).
    public mutating func noteGatePending() {
        isGatePending = true
    }

    /// Resolves the gate to `.open`. Reports whether to schedule an initial still-screen fallback
    /// AND whether a pending click whose settle window elapsed while `.gatePending` is now ready.
    @discardableResult
    public mutating func noteGateOpened(nowMs: Int64) -> GateOpenedOutcome {
        isGateOpen = true
        isGatePending = false
        var settle: SettleDecision = .none
        var remaining: Int64?
        if let click = pendingClick {
            let elapsed = nowMs - click.tsMs
            if elapsed > Self.maxPendingClickAgeMs {
                pendingClick = nil
                emittedBeforeForPendingClick = false
                if let candTs = click.candidateTsMs, candTs - click.tsMs <= Self.maxPendingClickAgeMs {
                    lastKeyframeApp = click.app
                    lastKeyframeWindowTitle = click.windowTitle
                    settle = .promoteHeldCandidate(click)
                }
            } else if elapsed >= Self.postClickSettleMs {
                if click.candidateTsMs != nil {
                    pendingClick = nil
                    emittedBeforeForPendingClick = false
                    lastKeyframeApp = click.app
                    lastKeyframeWindowTitle = click.windowTitle
                    settle = .promoteHeldCandidate(click)
                } else {
                    settle = .requestStillFrame
                }
            } else {
                remaining = max(1, Self.postClickSettleMs - elapsed)
            }
        }
        return GateOpenedOutcome(
            needsInitialStillCheck: needsInitialFrame && pendingClick == nil,
            pendingClickSettle: settle,
            remainingClickSettleMs: remaining
        )
    }

    /// Hard privacy block or user pause: immediately invalidates all pending interactions,
    /// pre-click caches, and OCR baselines, and advances `lastHardGateClosedAtMs`.
    public mutating func noteGateBlockedOrPaused(atMs nowMs: Int64) {
        isGateOpen = false
        isGatePending = false
        lastHardGateClosedAtMs = max(lastHardGateClosedAtMs, nowMs)
        preClick = nil
        pendingClick = nil
        pendingDwell = nil
        emittedBeforeForPendingClick = false
        needsInitialFrame = true
        lastOCRFrameTsMs = nil
        lastOCRApp = nil
        lastOCRBundle = nil
        lastOCRWindowTitle = nil
        lastOCRSignature = nil
        lastVisualEmitAtMs = nil
    }

    /// Focus switched to a shared window: triggers a fresh initial capture if the screen is still.
    public mutating func noteSharedFocusChanged(app: String, bundle: String, windowTitle: String = "") -> Bool {
        if lastKeyframeApp != app || (!windowTitle.isEmpty && lastKeyframeWindowTitle != windowTitle) {
            needsInitialFrame = true
        }
        // If focus changed to a different app or window while a dwell was pending, clear stale dwell.
        if let dwell = pendingDwell,
            dwell.bundle != bundle || dwell.app != app
                || (!windowTitle.isEmpty && !dwell.windowTitle.isEmpty && dwell.windowTitle != windowTitle)
        {
            pendingDwell = nil
        }
        return needsInitialFrame
    }

    /// Expires a pending click whose settle/still window outlived `maxPendingClickAgeMs` without
    /// receiving a post-click candidate (e.g. failed still capture or clicks-only mode).
    @discardableResult
    public mutating func expirePendingClickIfNeeded(nowMs: Int64) -> Bool {
        guard let click = pendingClick, click.candidateTsMs == nil,
            nowMs - click.tsMs > Self.maxPendingClickAgeMs
        else { return false }
        pendingClick = nil
        emittedBeforeForPendingClick = false
        return true
    }

    /// Records a verified in-scope user click and decides whether to flush a prior click's held
    /// candidate and whether to emit a `before_click` OCR baseline.
    public mutating func beginClick(
        tsMs: Int64,
        right: Bool,
        screenPoint: CGPoint,
        framePoint: (x: Int, y: Int)?,
        app: String,
        bundle: String,
        windowTitle: String
    ) -> ClickStartOutcome {
        pendingDwell = nil

        // If a prior click already received a post-click frame strictly before this new click,
        // flush it now so it serves as BOTH prior click's `after_click` AND this click's `before`.
        var priorToFlush: PendingClick?
        if let prior = pendingClick, let candTs = prior.candidateTsMs, candTs < tsMs {
            priorToFlush = prior
            // That flushed frame will carry OCR right before this click for the same app.
            if prior.app == app && prior.bundle == bundle {
                lastOCRFrameTsMs = candTs
                lastOCRApp = app
                lastOCRBundle = bundle
                lastOCRWindowTitle = preClick?.windowTitle ?? prior.windowTitle
                lastOCRSignature = preClick?.signature
            }
        }
        pendingClick = nil
        emittedBeforeForPendingClick = false

        let beforePlan = makeBeforeClickPlanIfNeeded(
            clickTsMs: tsMs,
            screenPoint: screenPoint,
            fallbackFramePoint: framePoint,
            app: app,
            bundle: bundle,
            windowTitle: windowTitle
        )
        if let beforePlan {
            emittedBeforeForPendingClick = true
            lastOCRFrameTsMs = beforePlan.tsMs
            lastOCRApp = beforePlan.app
            lastOCRBundle = beforePlan.bundle
            lastOCRWindowTitle = beforePlan.windowTitle
            lastOCRSignature = preClick?.signature
        }

        pendingClick = PendingClick(
            tsMs: tsMs,
            right: right,
            screenPoint: screenPoint,
            framePoint: framePoint,
            app: app,
            bundle: bundle,
            windowTitle: windowTitle,
            preClickSignature: preClick?.signature,
            candidateTsMs: nil,
            candidateChanged: false
        )

        return ClickStartOutcome(
            flushPriorClickCandidate: priorToFlush,
            beforeClick: beforePlan,
            settleAfterMs: Self.postClickSettleMs
        )
    }

    /// Records a verified in-scope pointer dwell (ignored if a click is already settling).
    public mutating func beginDwell(
        tsMs: Int64,
        screenPoint: CGPoint,
        framePoint: (x: Int, y: Int)?,
        app: String,
        bundle: String,
        windowTitle: String
    ) {
        _ = expirePendingClickIfNeeded(nowMs: tsMs)
        guard pendingClick == nil else { return }
        pendingDwell = PendingDwell(
            tsMs: tsMs,
            screenPoint: screenPoint,
            framePoint: framePoint,
            app: app,
            bundle: bundle,
            windowTitle: windowTitle
        )
    }

    /// Evaluates an incoming clean screen frame captured at `tsMs`.
    public mutating func receiveFrame(
        tsMs: Int64,
        gateEpoch: UInt64,
        app: String,
        bundle: String,
        windowTitle: String,
        signature: OnboardFrameSignature?,
        geometry: OnboardFrameGeometry?,
        isStillSnapshot: Bool
    ) -> FrameDecision {
        guard isGateOpen, !isGatePending, tsMs > lastHardGateClosedAtMs else {
            return .drop
        }

        let record = PreClickRecord(
            tsMs: tsMs,
            gateEpoch: gateEpoch,
            app: app,
            bundle: bundle,
            windowTitle: windowTitle,
            signature: signature,
            geometry: geometry
        )

        // 1. Active pending click?
        if var click = pendingClick {
            if tsMs - click.tsMs > Self.maxPendingClickAgeMs {
                // Expired click (e.g. failed still snapshot): never mislabel a much later frame as after_click.
                pendingClick = nil
                emittedBeforeForPendingClick = false
            } else {
                // Never let a frame stamped BEFORE the click steal the post-click trigger!
                if tsMs < click.tsMs {
                    preClick = record
                    let lateBefore: BeforeClickPlan?
                    if !emittedBeforeForPendingClick {
                        lateBefore = makeBeforeClickPlanIfNeeded(
                            clickTsMs: click.tsMs,
                            screenPoint: click.screenPoint,
                            fallbackFramePoint: click.framePoint,
                            app: click.app,
                            bundle: click.bundle,
                            windowTitle: click.windowTitle
                        )
                        if let lateBefore {
                            emittedBeforeForPendingClick = true
                            lastOCRFrameTsMs = lateBefore.tsMs
                            lastOCRApp = lateBefore.app
                            lastOCRBundle = lateBefore.bundle
                            lastOCRWindowTitle = lateBefore.windowTitle
                            lastOCRSignature = signature
                        }
                    } else {
                        lateBefore = nil
                    }
                    return .preClickOnly(emitBeforeClick: lateBefore)
                }

                // Frame is at or after the click timestamp (`tsMs >= click.tsMs`).
                needsInitialFrame = false
                let changed: Bool = if let preSig = click.preClickSignature, let sig = signature {
                    sig.differsSignificantly(from: preSig)
                } else {
                    true
                }
                let elapsed = tsMs - click.tsMs

                // Emit immediately if this is the settle still-snapshot OR enough settle time has passed.
                if isStillSnapshot || elapsed >= Self.postClickSettleMs || (changed && elapsed >= Self.earlyChangeMinDelayMs) {
                    preClick = record
                    pendingClick = nil
                    emittedBeforeForPendingClick = false
                    let pt = geometry?.framePoint(forScreenPoint: click.screenPoint) ?? click.framePoint
                    lastKeyframeApp = app
                    lastKeyframeWindowTitle = windowTitle
                    lastVisualEmitAtMs = tsMs
                    return .emit(
                        trigger: "after_click",
                        cursorX: pt?.x,
                        cursorY: pt?.y,
                        isKeyframe: true,
                        needsOCR: true,
                        addToFilmstrip: true
                    )
                }

                // Otherwise hold this post-click frame as the latest candidate while waiting for the
                // short settle window to finish (preferring a changed frame over an unchanged one).
                if changed || !click.candidateChanged {
                    preClick = record
                    click.candidateTsMs = tsMs
                    click.candidateChanged = changed
                    pendingClick = click
                    return .holdPostClickCandidate(changed: changed)
                }
                return .drop
            }
        }

        // 2. Normal frame (no pending click): refresh pre-click cache.
        preClick = record
        let wasInitial = needsInitialFrame
        needsInitialFrame = false

        // 3. Pending dwell?
        if let dwell = pendingDwell {
            pendingDwell = nil
            let pt = geometry?.framePoint(forScreenPoint: dwell.screenPoint) ?? dwell.framePoint
            let needsOCR = canRunNonClickOCR(nowMs: tsMs)
            lastKeyframeApp = app
            lastKeyframeWindowTitle = windowTitle
            lastVisualEmitAtMs = tsMs
            return .emit(
                trigger: "dwell",
                cursorX: pt?.x,
                cursorY: pt?.y,
                isKeyframe: true,
                needsOCR: needsOCR,
                addToFilmstrip: true
            )
        }

        // 4. First frame after share/resume/app-switch -> keyframe with OCR!
        let appChanged = !app.isEmpty && app != lastKeyframeApp
        if wasInitial || appChanged {
            let needsOCR = wasInitial || canRunNonClickOCR(nowMs: tsMs)
            if !app.isEmpty { lastKeyframeApp = app }
            if !windowTitle.isEmpty { lastKeyframeWindowTitle = windowTitle }
            lastVisualEmitAtMs = tsMs
            return .emit(
                trigger: "visual",
                cursorX: nil,
                cursorY: nil,
                isKeyframe: true,
                needsOCR: needsOCR,
                addToFilmstrip: true
            )
        }

        // 5. Regular visual frame (no OCR): pace steady-state animations while keeping pre-click fresh.
        if let lastVisual = lastVisualEmitAtMs, tsMs >= lastVisual, tsMs - lastVisual < Self.visualFrameMinIntervalMs {
            return .preClickOnly(emitBeforeClick: nil)
        }
        lastVisualEmitAtMs = tsMs
        return .emit(
            trigger: "visual",
            cursorX: nil,
            cursorY: nil,
            isKeyframe: false,
            needsOCR: false,
            addToFilmstrip: false
        )
    }

    /// Called when the post-click settle timer fires.
    public mutating func handleClickSettleTimeout(forClickTsMs clickTsMs: Int64) -> SettleDecision {
        guard isGateOpen, !isGatePending, let click = pendingClick, click.tsMs == clickTsMs else {
            return .none
        }
        if click.candidateTsMs != nil {
            pendingClick = nil
            emittedBeforeForPendingClick = false
            lastKeyframeApp = click.app
            lastKeyframeWindowTitle = click.windowTitle
            return .promoteHeldCandidate(click)
        }
        return .requestStillFrame
    }

    /// Called right before Stop (`finishRecording`) while the gate is still open to flush any
    /// held post-click candidate without waiting for the settle timer.
    public mutating func flushPendingClickForStop() -> SettleDecision {
        let held = pendingClick
        pendingClick = nil
        emittedBeforeForPendingClick = false
        guard isGateOpen, !isGatePending, let held, held.candidateTsMs != nil else { return .none }
        lastKeyframeApp = held.app
        lastKeyframeWindowTitle = held.windowTitle
        return .promoteHeldCandidate(held)
    }

    /// Records that a frame successfully completed Vision OCR and was emitted to the recorder.
    public mutating func noteOCREmitted(
        tsMs: Int64,
        app: String,
        bundle: String,
        windowTitle: String = "",
        signature: OnboardFrameSignature?,
        isClickRelated: Bool
    ) {
        lastOCRFrameTsMs = tsMs
        lastOCRApp = app
        lastOCRBundle = bundle
        lastOCRWindowTitle = windowTitle
        lastOCRSignature = signature
        if !isClickRelated {
            lastNonClickOCRAtMs = tsMs
        }
    }

    /// Clears optimistic OCR baseline tracking if a scheduled OCR job dropped/timed out.
    public mutating func noteOCRDropped(tsMs: Int64) {
        if lastOCRFrameTsMs == tsMs {
            lastOCRFrameTsMs = nil
            lastOCRApp = nil
            lastOCRBundle = nil
            lastOCRWindowTitle = nil
            lastOCRSignature = nil
        }
    }

    /// Clears all state on session stop/reset.
    public mutating func reset() {
        isGateOpen = false
        isGatePending = false
        lastHardGateClosedAtMs = 0
        preClick = nil
        pendingClick = nil
        pendingDwell = nil
        needsInitialFrame = true
        lastOCRFrameTsMs = nil
        lastOCRApp = nil
        lastOCRBundle = nil
        lastOCRWindowTitle = nil
        lastOCRSignature = nil
        lastNonClickOCRAtMs = nil
        lastKeyframeApp = nil
        lastKeyframeWindowTitle = nil
        lastVisualEmitAtMs = nil
        emittedBeforeForPendingClick = false
    }

    private func canRunNonClickOCR(nowMs: Int64) -> Bool {
        guard let last = lastNonClickOCRAtMs else { return true }
        return nowMs - last >= Self.nonClickOCRCooldownMs
    }

    private func makeBeforeClickPlanIfNeeded(
        clickTsMs: Int64,
        screenPoint: CGPoint,
        fallbackFramePoint: (x: Int, y: Int)?,
        app: String,
        bundle: String,
        windowTitle: String
    ) -> BeforeClickPlan? {
        guard let pre = preClick,
            pre.tsMs > lastHardGateClosedAtMs,
            pre.app == app,
            bundle.isEmpty || pre.bundle.isEmpty || pre.bundle == bundle,
            pre.windowTitle.isEmpty || windowTitle.isEmpty || pre.windowTitle == windowTitle
        else { return nil }

        // If we already emitted an OCR'd frame for this app within `beforeClickFreshnessMs` and
        // the screen hasn't visually changed since then, `review.rs` already has a fresh baseline!
        if let lastTs = lastOCRFrameTsMs,
            lastTs < clickTsMs,
            clickTsMs - lastTs <= Self.beforeClickFreshnessMs,
            lastOCRApp == app,
            bundle.isEmpty || lastOCRBundle == bundle,
            windowTitle.isEmpty || (lastOCRWindowTitle ?? "").isEmpty || lastOCRWindowTitle == windowTitle
        {
            let unchanged: Bool = if let preSig = pre.signature, let ocrSig = lastOCRSignature {
                preSig.isVirtuallyIdentical(to: ocrSig)
            } else {
                pre.tsMs <= lastTs
            }
            if unchanged {
                return nil
            }
        }

        // Preserve real capture timestamp when within review's 4s match window; if the screen was
        // genuinely still for > 3.5 s inside this same continuously open gate epoch, stamp just
        // before the click (`clickTsMs - 1`, strictly > `lastHardGateClosedAtMs`) so `review.rs`
        // pairs the still pre-click state with the click.
        let effectiveTs: Int64
        if pre.tsMs < clickTsMs && (clickTsMs - pre.tsMs) <= Self.reviewMatchWindowMs {
            effectiveTs = pre.tsMs
        } else {
            let candidate = clickTsMs - 1
            guard candidate > lastHardGateClosedAtMs else { return nil }
            effectiveTs = candidate
        }

        let pt = pre.geometry?.framePoint(forScreenPoint: screenPoint) ?? fallbackFramePoint
        return BeforeClickPlan(
            tsMs: effectiveTs,
            cursorX: pt?.x,
            cursorY: pt?.y,
            app: app,
            bundle: bundle.isEmpty ? pre.bundle : bundle,
            windowTitle: windowTitle.isEmpty ? pre.windowTitle : windowTitle
        )
    }
}
