import CoreGraphics
import FatfishAppKit
import FatfishCore
import Foundation
import Testing

@testable import FatfishOnboard

@Suite struct OnboardControlScopeTests {
    @Test func aSameAppWindowOrTitleChangeCannotBorrowAControl() throws {
        let rect = CGRect(x: 45, y: 30, width: 900, height: 600)
        func scope(pid: pid_t = 12, window: Int = 51, point: CGPoint = CGPoint(x: 120, y: 110)) -> OnboardControlScope? {
            OnboardControlScope(pid: pid, targetPID: 12, windowNumber: window, windowID: 51,
                                rect: rect, point: point, title: "Shipping")
        }
        let share = try #require(scope())
        #expect(scope(pid: 13) == nil)
        #expect(scope(window: 50) == nil)
        #expect(scope(point: .zero) == nil)
        #expect(share.matches(window: rect, title: "Shipping"))
        #expect(!share.matches(window: rect, title: "Payment"))
        #expect(!share.matches(window: rect.offsetBy(dx: 4, dy: 0), title: "Shipping"))
        #expect(share.read(allowed: { false }) == nil)
    }

    @Test func onlyShortNonSensitiveControlTitlesMayBeRecorded() {
        #expect(OnboardControlScope.permits(role: "AXButton", subrole: nil))
        #expect(!OnboardControlScope.permits(role: "AXButton", subrole: "AXSecureTextField"))
        for role in ["AXTextField", "AXTextArea", "AXStaticText", "AXCell", "AXLink", "AXSecureTextField"] {
            #expect(!OnboardControlScope.permits(role: role, subrole: nil))
        }
        #expect(OnboardControlScope.shortTitle(" Continue to payment ") == "Continue to payment")
        for unsafe in ["", "a\nb", "a@example.org", "https://example.org", "/tmp/file", "ghp_ aaaaaaaaaaaaaaaaaaaa",
                       "Use ghp_ aaaaaaaaaaa", "Use Bearer abcdefgh ijklmnop",
                       String(repeating: "a", count: 25), String(repeating: "a ", count: 40)] {
            #expect(OnboardControlScope.shortTitle(unsafe) == nil)
        }
    }
}

private func makeSolidBitmap(
    width: Int,
    height: Int,
    background: (CGFloat, CGFloat, CGFloat),
    patch: (rect: CGRect, color: (CGFloat, CGFloat, CGFloat))? = nil
) throws -> RedactedBitmap {
    let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
    let ctx = try #require(CGContext(
        data: nil,
        width: width,
        height: height,
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: space,
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
    ))
    ctx.setFillColor(CGColor(colorSpace: space, components: [background.0, background.1, background.2, 1])!)
    ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
    if let patch {
        ctx.setFillColor(CGColor(colorSpace: space, components: [patch.color.0, patch.color.1, patch.color.2, 1])!)
        ctx.fill(patch.rect)
    }
    let image = try #require(ctx.makeImage())
    return try #require(RedactedBitmap(image))
}

@Suite struct OnboardFrameGeometryTests {
    @Test func mapsRetinaWindowPointsAccuratelyAndRejectsOutOfBounds() {
        // Window at (100, 50) of size 1000x800 pt on a 2x display, fitted to 1568x1254 px.
        let screenRect = CGRect(x: 100, y: 50, width: 1000, height: 800)
        let geometry = OnboardFrameGeometry.resolve(
            screenRect: screenRect,
            surfaceSize: CGSize(width: 1568, height: 1254),
            encodedSize: (1568, 1254),
            contentRectInSurfacePoints: CGRect(x: 0, y: 0, width: 784, height: 627),
            scaleFactor: 2.0,
            contentScale: 0.784
        )

        let center = geometry.framePoint(forScreenPoint: CGPoint(x: 600, y: 450))
        #expect(center?.x == 784 && center?.y == 627)

        let topLeft = geometry.framePoint(forScreenPoint: CGPoint(x: 100, y: 50))
        #expect(topLeft?.x == 0 && topLeft?.y == 0)

        let nearBottomRight = geometry.framePoint(forScreenPoint: CGPoint(x: 1099.9, y: 849.9))
        #expect(nearBottomRight?.x == 1567 && nearBottomRight?.y == 1253)

        // Points outside the shared window return nil.
        #expect(geometry.framePoint(forScreenPoint: CGPoint(x: 99, y: 450)) == nil)
        #expect(geometry.framePoint(forScreenPoint: CGPoint(x: 1100, y: 450)) == nil)
        #expect(geometry.framePoint(forScreenPoint: CGPoint(x: 600, y: 49)) == nil)
        #expect(geometry.framePoint(forScreenPoint: CGPoint(x: 600, y: 850)) == nil)
    }

    @Test func pillarboxedResizedWindowMapsClicksInsideActiveContentRect() {
        // Stream surface is still 1568x1254 after the user narrowed the window from 1000x800 to 500x800.
        // SCK pillarboxes the 500x800 window into 784x1254 px centered at x=392 (contentRect in 2x points: x=196, w=392, h=627).
        let screenRect = CGRect(x: 200, y: 100, width: 500, height: 800)
        let geometry = OnboardFrameGeometry.resolve(
            screenRect: screenRect,
            surfaceSize: CGSize(width: 1568, height: 1254),
            encodedSize: (1568, 1254),
            contentRectInSurfacePoints: CGRect(x: 196, y: 0, width: 392, height: 627),
            scaleFactor: 2.0,
            contentScale: 0.78375
        )

        // Left edge of the narrowed window lands at x=392 (start of active content, not x=0).
        let leftEdge = geometry.framePoint(forScreenPoint: CGPoint(x: 200, y: 500))
        #expect(leftEdge?.x == 392 && leftEdge?.y == 627)

        // Center of the narrowed window lands at center of frame (784, 627).
        let mid = geometry.framePoint(forScreenPoint: CGPoint(x: 450, y: 500))
        #expect(mid?.x == 784 && mid?.y == 627)

        // Bottom of window stays within 1253 (never overshoots like naive single-axis width scaling).
        let bottom = geometry.framePoint(forScreenPoint: CGPoint(x: 450, y: 899.5))
        #expect(bottom?.x == 784 && bottom?.y == 1253)
    }

    @Test func dirtyRectMapsScalesAndClampsIntoEncodedPixels() {
        let geometry = OnboardFrameGeometry.resolve(
            screenRect: CGRect(x: 0, y: 0, width: 1000, height: 500),
            surfaceSize: CGSize(width: 2000, height: 1000),
            encodedSize: (1000, 500)
        )
        let mapped = geometry.mapDirtyRect(
            CGRect(x: 200, y: 100, width: 400, height: 200),
            surfaceSize: CGSize(width: 2000, height: 1000)
        )
        #expect(mapped == OnboardWireMessage.Rect(x: 100, y: 50, width: 200, height: 100))

        // Out-of-bounds edges clamp safely without going negative or past encoded dimensions.
        let clamped = geometry.mapDirtyRect(
            CGRect(x: -50, y: 900, width: 3000, height: 500),
            surfaceSize: CGSize(width: 2000, height: 1000)
        )
        #expect(clamped == OnboardWireMessage.Rect(x: 0, y: 450, width: 1000, height: 50))
    }

    @Test func parsesDirtyRectsFromBothNSDictionaryAndNSValue() {
        let r1 = CGRect(x: 10, y: 20, width: 100, height: 50)
        let r2 = CGRect(x: 80, y: 40, width: 120, height: 60)

        let fromDicts = OnboardScreenCapture.parseDirtyRectUnion([
            r1.dictionaryRepresentation as NSDictionary,
            r2.dictionaryRepresentation as NSDictionary,
        ])
        #expect(fromDicts == CGRect(x: 10, y: 20, width: 190, height: 80))

        let fromValues = OnboardScreenCapture.parseDirtyRectUnion([
            NSValue(rect: r1),
            NSValue(rect: r2),
        ])
        #expect(fromValues == CGRect(x: 10, y: 20, width: 190, height: 80))

        #expect(OnboardScreenCapture.parseDirtyRectUnion([]) == nil)
    }

    @Test func cocoaToCGConversionHandlesSingleAndMultiDisplayLayouts() {
        // Primary display height = 900.
        #expect(OnboardFrameGeometry.screenPointFromCocoa(CGPoint(x: 400, y: 900), primaryScreenHeight: 900) == CGPoint(x: 400, y: 0))
        #expect(OnboardFrameGeometry.screenPointFromCocoa(CGPoint(x: 400, y: 0), primaryScreenHeight: 900) == CGPoint(x: 400, y: 900))
        // Secondary display stacked ABOVE primary (Cocoa y = 1200 -> CG y = -300).
        #expect(OnboardFrameGeometry.screenPointFromCocoa(CGPoint(x: 150, y: 1200), primaryScreenHeight: 900) == CGPoint(x: 150, y: -300))
        // Secondary display to the LEFT (negative x preserved).
        #expect(OnboardFrameGeometry.screenPointFromCocoa(CGPoint(x: -500, y: 600), primaryScreenHeight: 900) == CGPoint(x: -500, y: 300))
        #expect(OnboardFrameGeometry.screenPointFromCocoa(CGPoint(x: CGFloat.nan, y: 10), primaryScreenHeight: 900) == nil)
        #expect(OnboardFrameGeometry.screenPointFromCocoa(CGPoint(x: 10, y: 10), primaryScreenHeight: 0) == nil)
    }

    @Test func resizeDetectionIgnoresTinyJitterAndTriggersOnRealResize() {
        let unchanged = OnboardFrameGeometry.updatedStreamSize(
            current: (1568, 980),
            screenRect: CGRect(x: 0, y: 0, width: 785, height: 492),
            scaleFactor: 2.0
        )
        #expect(unchanged == nil)

        let narrowed = OnboardFrameGeometry.updatedStreamSize(
            current: (1568, 980),
            screenRect: CGRect(x: 0, y: 0, width: 500, height: 800),
            scaleFactor: 2.0
        )
        #expect(narrowed?.width == 980 && narrowed?.height == 1568)
    }
}

@Suite struct OnboardWindowSelectionTests {
    @Test func skipsTinyHelperWindowAndMatchesAXFocusedWindow() {
        let candidates = [
            OnboardWindowSelection.Candidate(frame: CGRect(x: 0, y: 0, width: 1, height: 1), title: ""),
            OnboardWindowSelection.Candidate(frame: CGRect(x: 50, y: 50, width: 900, height: 600), title: "Background Docs"),
            OnboardWindowSelection.Candidate(frame: CGRect(x: 200, y: 80, width: 1200, height: 760), title: "PR #42 — Checkout"),
        ]
        let exact = OnboardWindowSelection.selectShareWindowIndex(
            candidates: candidates,
            axFocusedFrame: CGRect(x: 202, y: 81, width: 1200, height: 760),
            axFocusedTitle: "PR #42 — Checkout"
        )
        #expect(exact == 2)

        // Without AX metadata, skips the 1x1 helper and picks the first substantial window.
        let fallback = OnboardWindowSelection.selectShareWindowIndex(
            candidates: candidates,
            axFocusedFrame: nil,
            axFocusedTitle: nil
        )
        #expect(fallback == 1)
    }
}

@Suite struct OnboardVisualChangeFilterTests {
    @Test func suppressesIdenticalFramesDetectsFlatColorToggleAndResetsOnGateClose() throws {
        let base = try makeSolidBitmap(width: 320, height: 240, background: (0.92, 0.92, 0.92))
        defer { base.scrub() }
        let same = try makeSolidBitmap(width: 320, height: 240, background: (0.92, 0.92, 0.92))
        defer { same.scrub() }
        // A subtle flat-color UI toggle/dialog change (solid colored panel in one region).
        let toggled = try makeSolidBitmap(
            width: 320,
            height: 240,
            background: (0.92, 0.92, 0.92),
            patch: (CGRect(x: 40, y: 40, width: 100, height: 60), (0.15, 0.45, 0.95))
        )
        defer { toggled.scrub() }

        let sigBase = try #require(OnboardFrameSignature.from(base))
        let sigSame = try #require(OnboardFrameSignature.from(same))
        let sigToggled = try #require(OnboardFrameSignature.from(toggled))

        #expect(sigBase.isVirtuallyIdentical(to: sigSame))
        #expect(sigBase.differsSignificantly(from: sigToggled))

        var filter = OnboardVisualChangeFilter()
        let first = filter.shouldEncode(sigBase, forced: false)
        #expect(first)
        let dup = filter.shouldEncode(sigSame, forced: false)
        #expect(!dup)
        // Forced frames (clicks / still refreshes) bypass static suppression.
        let forced = filter.shouldEncode(sigSame, forced: true)
        #expect(forced)
        let changed = filter.shouldEncode(sigToggled, forced: false)
        #expect(changed)
        let dupAfterChange = filter.shouldEncode(sigToggled, forced: false)
        #expect(!dupAfterChange)
        // Resetting on gate close ensures the first frame after reopening always encodes.
        filter.reset()
        let afterReset = filter.shouldEncode(sigToggled, forced: false)
        #expect(afterReset)
    }
}

@Suite struct OnboardInteractionCoordinatorTests {
    private static func sig(_ fill: UInt8) -> OnboardFrameSignature {
        let dhash = TiledDhash(tiles: Array(repeating: UInt64(fill) &* 0x0101_0101_0101_0101, count: TiledDhash.tileCount))!
        return OnboardFrameSignature(dhash: dhash, lumaCells: Array(repeating: fill, count: OnboardFrameSignature.lumaCellCount))!
    }

    @Test func droppedReversionNeverReplacesTheHeldFramesTimestampOrSignature() {
        var coordinator = OnboardInteractionCoordinator()
        coordinator.noteGateOpened(nowMs: 1_000)
        func receive(_ time: Int64, _ fill: UInt8) -> OnboardInteractionCoordinator.FrameDecision {
            coordinator.receiveFrame(
                tsMs: time, gateEpoch: 1, app: "App", bundle: "ex.app", windowTitle: "Canvas",
                signature: Self.sig(fill), geometry: nil, isStillSnapshot: false
            )
        }
        _ = receive(1_100, 10)
        _ = coordinator.beginClick(
            tsMs: 2_000, right: false, screenPoint: .zero, framePoint: (0, 0),
            app: "App", bundle: "ex.app", windowTitle: "Canvas"
        )
        #expect(receive(2_050, 150) == .holdPostClickCandidate(changed: true))
        #expect(receive(2_150, 10) == .drop)
        #expect(coordinator.preClick?.tsMs == 2_050)
        #expect(coordinator.preClick?.signature == Self.sig(150))
    }

    @Test func transientGatePendingPreservesClickWhileHardBlockPurgesAndFailsClosed() {
        var coord = OnboardInteractionCoordinator()
        let open1 = coord.noteGateOpened(nowMs: 1_000)
        #expect(open1.needsInitialStillCheck)

        // Initial frame captured at t=1100.
        let initial = coord.receiveFrame(
            tsMs: 1_100, gateEpoch: 1, app: "Safari", bundle: "com.apple.Safari", windowTitle: "Docs",
            signature: Self.sig(10), geometry: nil, isStillSnapshot: false
        )
        #expect(initial == .emit(trigger: "visual", cursorX: nil, cursorY: nil, isKeyframe: true, needsOCR: true, addToFilmstrip: true))
        coord.noteOCREmitted(tsMs: 1_100, app: "Safari", bundle: "com.apple.Safari", signature: Self.sig(10), isClickRelated: false)

        // User scrolls at t=4500 (visual frame, no OCR).
        let scroll = coord.receiveFrame(
            tsMs: 4_500, gateEpoch: 1, app: "Safari", bundle: "com.apple.Safari", windowTitle: "Docs",
            signature: Self.sig(40), geometry: nil, isStillSnapshot: false
        )
        #expect(scroll == .emit(trigger: "visual", cursorX: nil, cursorY: nil, isKeyframe: false, needsOCR: false, addToFilmstrip: false))

        // User clicks at t=5000 -> plans before_click (since screen changed since t=1100 OCR).
        let click1 = coord.beginClick(
            tsMs: 5_000, right: false, screenPoint: CGPoint(x: 300, y: 200), framePoint: (300, 200),
            app: "Safari", bundle: "com.apple.Safari", windowTitle: "Docs"
        )
        #expect(click1.beforeClick?.tsMs == 4_500)
        #expect(click1.beforeClick?.cursorX == 300 && click1.beforeClick?.cursorY == 200)

        // Clicking triggers AX focus/title notification -> transient `.gatePending` at t=5010.
        coord.noteGatePending()
        // While pending, incoming frames MUST be dropped (fail-closed!).
        let droppedWhilePending = coord.receiveFrame(
            tsMs: 5_020, gateEpoch: 2, app: "Safari", bundle: "com.apple.Safari", windowTitle: "Docs",
            signature: Self.sig(90), geometry: nil, isStillSnapshot: false
        )
        #expect(droppedWhilePending == .drop)

        // AX resolves `.open` at t=5030 -> pending click MUST STILL BE ALIVE!
        let reopened = coord.noteGateOpened(nowMs: 5_030)
        #expect(reopened.pendingClickSettle == .none)
        #expect(reopened.remainingClickSettleMs == 290)
        #expect(coord.pendingClick?.tsMs == 5_000)

        // Post-click frame arrives at t=5220 (changed >= 180ms after click) -> emits `after_click` with OCR!
        let after = coord.receiveFrame(
            tsMs: 5_220, gateEpoch: 3, app: "Safari", bundle: "com.apple.Safari", windowTitle: "Settings",
            signature: Self.sig(120), geometry: nil, isStillSnapshot: false
        )
        #expect(after == .emit(trigger: "after_click", cursorX: 300, cursorY: 200, isKeyframe: true, needsOCR: true, addToFilmstrip: true))

        // Now start a click into a password field -> `.gatePending` -> `.blocked` MUST purge everything.
        _ = coord.beginClick(
            tsMs: 6_000, right: false, screenPoint: CGPoint(x: 100, y: 100), framePoint: (100, 100),
            app: "Safari", bundle: "com.apple.Safari", windowTitle: "Login"
        )
        coord.noteGatePending()
        coord.noteGateBlockedOrPaused(atMs: 6_025)
        #expect(coord.pendingClick == nil)
        #expect(coord.preClick == nil)
        #expect(coord.lastHardGateClosedAtMs == 6_025)
        let stopFlushWhileBlocked = coord.flushPendingClickForStop()
        #expect(stopFlushWhileBlocked == .none)
        // Reopening later must still drop any stale frame stamped at or before 6_025.
        _ = coord.noteGateOpened(nowMs: 7_000)
        let staleAfterReopen = coord.receiveFrame(
            tsMs: 6_025, gateEpoch: 5, app: "Safari", bundle: "com.apple.Safari", windowTitle: "Docs",
            signature: Self.sig(10), geometry: nil, isStillSnapshot: false
        )
        #expect(staleAfterReopen == .drop)
    }

    @Test func preClickFrameArrivingLateNeverStealsPostClickTrigger() {
        var coord = OnboardInteractionCoordinator()
        _ = coord.noteGateOpened(nowMs: 1_000)

        let click = coord.beginClick(
            tsMs: 5_000, right: false, screenPoint: CGPoint(x: 200, y: 150), framePoint: (200, 150),
            app: "Code", bundle: "com.microsoft.VSCode", windowTitle: "main.swift"
        )
        // No pre-click frame existed yet at click time.
        #expect(click.beforeClick == nil)

        // A frame stamped at t=4960 (BEFORE click!) arrives on MainActor after click.
        let latePre = coord.receiveFrame(
            tsMs: 4_960, gateEpoch: 1, app: "Code", bundle: "com.microsoft.VSCode", windowTitle: "main.swift",
            signature: Self.sig(20), geometry: nil, isStillSnapshot: false
        )
        // Must NOT steal the click! Instead updates pre-click baseline and emits late `before_click`.
        if case .preClickOnly(let plan) = latePre {
            #expect(plan?.tsMs == 4_960)
            #expect(plan?.cursorX == 200 && plan?.cursorY == 150)
        } else {
            Issue.record("expected .preClickOnly, got \(latePre)")
        }
        #expect(coord.pendingClick?.tsMs == 5_000)

        // True post-click frame at t=5340 consumes the pending click as `after_click`.
        let post = coord.receiveFrame(
            tsMs: 5_340, gateEpoch: 1, app: "Code", bundle: "com.microsoft.VSCode", windowTitle: "main.swift",
            signature: Self.sig(80), geometry: nil, isStillSnapshot: false
        )
        #expect(post == .emit(trigger: "after_click", cursorX: 200, cursorY: 150, isKeyframe: true, needsOCR: true, addToFilmstrip: true))
    }

    @Test func rapidMultiClickFlushesPriorCandidateStrictlyBeforeNextClick() {
        var coord = OnboardInteractionCoordinator()
        _ = coord.noteGateOpened(nowMs: 1_000)
        _ = coord.receiveFrame(
            tsMs: 4_800, gateEpoch: 1, app: "App", bundle: "ex.app", windowTitle: "Home",
            signature: Self.sig(10), geometry: nil, isStillSnapshot: false
        )
        coord.noteOCREmitted(tsMs: 4_800, app: "App", bundle: "ex.app", signature: Self.sig(10), isClickRelated: false)

        // Click 1 at t=5000 (screen matches recent OCR at 4800 -> no duplicate before_click needed).
        let c1 = coord.beginClick(
            tsMs: 5_000, right: false, screenPoint: CGPoint(x: 100, y: 100), framePoint: (100, 100),
            app: "App", bundle: "ex.app", windowTitle: "Home"
        )
        #expect(c1.beforeClick == nil)

        // Menu opens at t=5120 (< 180ms after click 1 -> held as candidate).
        let menuFrame = coord.receiveFrame(
            tsMs: 5_120, gateEpoch: 1, app: "App", bundle: "ex.app", windowTitle: "Home",
            signature: Self.sig(60), geometry: nil, isStillSnapshot: false
        )
        #expect(menuFrame == .holdPostClickCandidate(changed: true))

        // Click 2 arrives rapidly at t=5260 -> immediately flushes Click 1's t=5120 candidate!
        let c2 = coord.beginClick(
            tsMs: 5_260, right: false, screenPoint: CGPoint(x: 120, y: 160), framePoint: (120, 160),
            app: "App", bundle: "ex.app", windowTitle: "Home"
        )
        #expect(c2.flushPriorClickCandidate?.tsMs == 5_000)
        #expect(c2.flushPriorClickCandidate?.candidateTsMs == 5_120)
        // And since t=5120 is already flushed with OCR for App, Click 2 needs no duplicate before_click.
        #expect(c2.beforeClick == nil)

        // Result of Click 2 settles at t=5580 -> emits `after_click` with OCR (never suppressed by 1.5s cooldown!).
        let result2 = coord.receiveFrame(
            tsMs: 5_580, gateEpoch: 1, app: "App", bundle: "ex.app", windowTitle: "Done",
            signature: Self.sig(110), geometry: nil, isStillSnapshot: false
        )
        #expect(result2 == .emit(trigger: "after_click", cursorX: 120, cursorY: 160, isKeyframe: true, needsOCR: true, addToFilmstrip: true))
    }

    @Test func stillScreenClickAndStopFlushRequestStillFrameOrPromoteHeldCandidate() {
        var coord = OnboardInteractionCoordinator()
        _ = coord.noteGateOpened(nowMs: 1_000)

        // Click on a completely still screen.
        _ = coord.beginClick(
            tsMs: 2_000, right: false, screenPoint: CGPoint(x: 50, y: 50), framePoint: (50, 50),
            app: "App", bundle: "ex.app", windowTitle: "Static"
        )
        let settle1 = coord.handleClickSettleTimeout(forClickTsMs: 2_000)
        #expect(settle1 == .requestStillFrame)

        // Still snapshot returns and emits `after_click` with OCR.
        let still = coord.receiveFrame(
            tsMs: 2_330, gateEpoch: 1, app: "App", bundle: "ex.app", windowTitle: "Static",
            signature: Self.sig(30), geometry: nil, isStillSnapshot: true
        )
        #expect(still == .emit(trigger: "after_click", cursorX: 50, cursorY: 50, isKeyframe: true, needsOCR: true, addToFilmstrip: true))

        // Another click right before Stop with an early candidate -> stop flush promotes it immediately.
        _ = coord.beginClick(
            tsMs: 4_000, right: false, screenPoint: CGPoint(x: 80, y: 80), framePoint: (80, 80),
            app: "App", bundle: "ex.app", windowTitle: "Static"
        )
        let early = coord.receiveFrame(
            tsMs: 4_090, gateEpoch: 1, app: "App", bundle: "ex.app", windowTitle: "Saved",
            signature: Self.sig(95), geometry: nil, isStillSnapshot: false
        )
        #expect(early == .holdPostClickCandidate(changed: true))

        if case .promoteHeldCandidate(let flushed) = coord.flushPendingClickForStop() {
            #expect(flushed.tsMs == 4_000 && flushed.candidateTsMs == 4_090)
        } else {
            Issue.record("expected .promoteHeldCandidate on stop flush")
        }
    }

    @Test func stopNeverRequestsAnotherPictureForAnUnsettledClick() {
        var coordinator = OnboardInteractionCoordinator()
        _ = coordinator.noteGateOpened(nowMs: 1_000)
        _ = coordinator.beginClick(
            tsMs: 2_000, right: false, screenPoint: .zero, framePoint: (0, 0),
            app: "App", bundle: "ex.app", windowTitle: "Page"
        )
        let decision = coordinator.flushPendingClickForStop()
        #expect(decision == .none)
        #expect(coordinator.pendingClick == nil)
    }

    @Test func slowGatePendingPastSettleDeadlineResolvesImmediatelyOnReopen() {
        var coord = OnboardInteractionCoordinator()
        _ = coord.noteGateOpened(nowMs: 1_000)
        _ = coord.beginClick(
            tsMs: 2_000, right: false, screenPoint: CGPoint(x: 50, y: 50), framePoint: (50, 50),
            app: "App", bundle: "ex.app", windowTitle: "Page"
        )
        coord.noteGatePending()
        // Settle timer fires while still pending -> no-op while pending.
        let whilePending = coord.handleClickSettleTimeout(forClickTsMs: 2_000)
        #expect(whilePending == .none)
        // Gate finally opens after settle deadline -> immediately requests still frame instead of hanging.
        let opened = coord.noteGateOpened(nowMs: 2_450)
        #expect(opened.pendingClickSettle == .requestStillFrame)
    }
}

@Suite struct OnboardSpeechClockTests {
    @Test func briefChecksShiftWordsEvenWhenTheEngineNeverPauses() {
        var clock = OnboardSpeechClock()
        clock.noteResumed(atWallMs: 0)
        for i in Int64(1)...20 {
            let audio = i * 300
            let mute = audio + (i - 1) * 150
            clock.notePaused(atWallMs: mute, audioMs: audio)
            clock.notePaused(atWallMs: mute + 100, audioMs: audio)
            clock.noteResumed(atWallMs: mute + 150)
            #expect(clock.adjustedMilliseconds(forAudioMs: audio + 1) == mute + 151)
        }
        #expect(clock.adjustedMilliseconds(forAudioMs: 6_000) == 9_000)
    }

    @Test func aSingleShiftBudgetKeepsTheTotalGap() {
        var clock = OnboardSpeechClock(maxShifts: 1)
        clock.noteResumed(atWallMs: 0)
        clock.notePaused(atWallMs: 50, audioMs: 50)
        clock.noteResumed(atWallMs: 200)
        clock.notePaused(atWallMs: 250, audioMs: 100)
        clock.noteResumed(atWallMs: 350)
        #expect(clock.adjustedMilliseconds(forAudioMs: 101) == 351)
    }

    @Test func preStartHoldDoesNotDriftAndPauseShiftsOnlyPostPauseWords() {
        var clock = OnboardSpeechClock()

        // Calling notePaused before audio has ever started does not create a phantom shift.
        clock.notePaused(atWallMs: 1_000, audioMs: 0)
        let firstStart = clock.noteResumed(atWallMs: 6_000)
        #expect(firstStart)
        #expect(clock.adjustedMilliseconds(forAudioMs: 500) == 500)

        // Pause for 20 seconds at audioMs=4_000 (wall 10_000 -> 30_000).
        clock.notePaused(atWallMs: 10_000, audioMs: 4_000)
        let secondStart = clock.noteResumed(atWallMs: 30_000)
        #expect(!secondStart)

        // Late-arriving pass-2 word from BEFORE the pause stays unshifted.
        #expect(clock.adjustedMilliseconds(forAudioMs: 3_500) == 3_500)
        // Words spoken AFTER resume shift by +20_000 ms to align with wall clock.
        #expect(clock.adjustedMilliseconds(forAudioMs: 4_000) == 24_000)
        #expect(clock.adjustedMilliseconds(forAudioMs: 4_250) == 24_250)

        // A second 5-second pause at audioMs=6_000 stacks only after 6_000.
        clock.notePaused(atWallMs: 32_000, audioMs: 6_000)
        clock.noteResumed(atWallMs: 37_000)
        #expect(clock.adjustedMilliseconds(forAudioMs: 5_000) == 25_000)
        #expect(clock.adjustedMilliseconds(forAudioMs: 6_100) == 31_100)

        clock.reset()
        #expect(clock.adjustedMilliseconds(forAudioMs: 6_100) == 6_100)
    }

    @Test func staysBoundedAcrossManyPauses() {
        var clock = OnboardSpeechClock(maxShifts: 4)
        clock.noteResumed(atWallMs: 0)
        for i in 0..<20 {
            let audioMs = Int64((i + 1) * 1_000)
            let pauseWall = Int64(i * 3_000 + 1_000)
            clock.notePaused(atWallMs: pauseWall, audioMs: audioMs)
            clock.noteResumed(atWallMs: pauseWall + 1_000)
        }
        // Total accumulated shift = 20 * 1_000 ms = 20_000 ms.
        #expect(clock.adjustedMilliseconds(forAudioMs: 21_000) == 41_000)
    }
}

@Suite struct OnboardPrivacyAndHitTestTests {
    @Test func ownInteractiveWindowsFilterOrbAndTimelineButNeverEdgeGlow() {
        let windows = [
            // Edge glow panel covers the full display with ignoresMouseEvents = true.
            OnboardInteractionMonitor.OwnWindowDescriptor(
                frame: CGRect(x: 0, y: 0, width: 1512, height: 982),
                isVisible: true,
                ignoresMouseEvents: true
            ),
            // Floating Orb HUD panel in top-right corner is interactive.
            OnboardInteractionMonitor.OwnWindowDescriptor(
                frame: CGRect(x: 1120, y: 900, width: 380, height: 64),
                isVisible: true,
                ignoresMouseEvents: false, number: 42
            ),
            // Hidden window must not swallow clicks.
            OnboardInteractionMonitor.OwnWindowDescriptor(
                frame: CGRect(x: 100, y: 100, width: 400, height: 300),
                isVisible: false,
                ignoresMouseEvents: false
            ),
        ]

        // Click on shared app area (only covered by mouse-transparent edge glow): NOT own interactive UI.
        #expect(!OnboardInteractionMonitor.isPointInOwnInteractiveWindow(CGPoint(x: 500, y: 500), windows: windows))
        // Click over hidden window: NOT own interactive UI.
        #expect(!OnboardInteractionMonitor.isPointInOwnInteractiveWindow(CGPoint(x: 200, y: 200), windows: windows))
        // Click on floating Orb HUD: IS own interactive UI -> suppressed from emitting phantom clicks.
        #expect(OnboardInteractionMonitor.isPointInOwnInteractiveWindow(CGPoint(x: 1200, y: 920), windows: windows, target: 42))
        // Same coordinates, routed by the window server through clear pixels.
        #expect(!OnboardInteractionMonitor.isPointInOwnInteractiveWindow(CGPoint(x: 1200, y: 920), windows: windows, target: 73))
    }

    @Test func attachedAuthAndPrivateSheetsTripShareGate() {
        let app = AppIdentity(name: "Design", bundleID: "example.design")
        #expect(OnboardInteractionMonitor.checkSheetTitles([nil, "Export PNG"], app: app) == .open)
        #expect(OnboardInteractionMonitor.checkSheetTitles(["Unlock login keychain"], app: app) == .blocked(.excludedApp, app: "Design"))
        #expect(OnboardInteractionMonitor.checkSheetTitles(["Sign in with passkey"], app: app) == .blocked(.excludedApp, app: "Design"))
        #expect(OnboardInteractionMonitor.checkSheetTitles(["Private Window"], app: app) == .blocked(.privateWindow, app: "Design"))
    }
}
