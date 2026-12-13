import CoreGraphics
import CoreMedia
import FatfishAppKit
import FatfishCore
import Foundation
import ScreenCaptureKit
import Synchronization
import VideoToolbox

/// The screen, for one `/onboard` capture. It only ever captures through an inclusion filter the
/// person made: the one window they shared with a click, or the apps they chose in the system's
/// picker. There is no whole-desktop filter in this file.
///
/// A frame is dropped before its pixels are read while `isOpen` is false, which is how a password
/// field, an excluded app or a private window stays out (ShareGate). What is sent is at most
/// 1568 px on its long edge, as a PNG with nothing but pixels in it.
public final class OnboardScreenCapture: NSObject, SCStreamOutput, SCStreamDelegate, SCContentSharingPickerObserver, Sendable {
    public struct Frame: Sendable {
        /// Wall-clock timestamp stamped at capture time BEFORE PNG encoding.
        public let tsMs: Int64
        public let png: Data
        /// What changed since the last frame, in the frame's own pixels.
        public let dirtyRect: OnboardWireMessage.Rect?
        public let width: Int
        public let height: Int
        public let gateEpoch: UInt64
        public let geometry: OnboardFrameGeometry?
        public let signature: OnboardFrameSignature?
        public let isStillSnapshot: Bool
        /// Canonical sRGB bitmap this PNG was encoded from, enabling single-pass Vision OCR
        /// without PNG decode + re-encode. Consumers should call `scrubBitmap()` once done.
        public let bitmap: RedactedBitmap?

        public init(
            tsMs: Int64,
            png: Data,
            dirtyRect: OnboardWireMessage.Rect?,
            width: Int = 0,
            height: Int = 0,
            gateEpoch: UInt64 = 0,
            geometry: OnboardFrameGeometry? = nil,
            signature: OnboardFrameSignature? = nil,
            isStillSnapshot: Bool = false,
            bitmap: RedactedBitmap? = nil
        ) {
            self.tsMs = tsMs
            self.png = png
            self.dirtyRect = dirtyRect
            self.width = width
            self.height = height
            self.gateEpoch = gateEpoch
            self.geometry = geometry
            self.signature = signature
            self.isStillSnapshot = isStillSnapshot
            self.bitmap = bitmap
        }

        public func scrubBitmap() {
            bitmap?.scrub()
        }
    }

    public enum Refusal: Error, Hashable, Sendable {
        /// Screen Recording is not allowed. The picker needs no permission; the one-click share does.
        case screenRecordingMissing
        case cancelled
        case notShareable(app: String)
        case failed
    }

    private struct State: Sendable {
        // SCStream and SCContentFilter are not marked Sendable; the lock hands them out safely.
        nonisolated(unsafe) var stream: SCStream?
        nonisolated(unsafe) var filter: SCContentFilter?
        var streamGeneration: UInt64 = 0
        var streamSize: (width: Int, height: Int) = (0, 0)
        var isUpdatingConfig = false
        var lastConfigUpdateAt: ContinuousClock.Instant?
        var stills = OnboardStillRequests()
        var deliveryPending = false
        var openedAtMs: Int64 = 0
        var pickerRegistered = false
        var picking: CheckedContinuation<Result<Void, Refusal>, Never>?
        /// Fail-closed by default: stays false until `OnboardInteractionMonitor` completes its first check.
        var isOpen = false
        /// Bumped whenever `isOpen` changes so frames encoded across a close+reopen transition are dropped.
        var gateEpoch: UInt64 = 0
        /// Backpressure gate checked before decoding/encoding pixels.
        var acceptingFrames = true
        /// Forces the very next incoming frame past the static visual filter.
        var forceNextFrame = true
        var visualFilter = OnboardVisualChangeFilter()
        /// Exact screen-to-frame mapping for the active shared content.
        var geometry = OnboardFrameGeometry.empty
        var bundleIDs: Set<String> = []
        var sharedWindowID: CGWindowID?
    }

    private let state = Mutex(State())
    private let queue = DispatchQueue(label: "org.fatfish.onboard.screen", qos: .userInitiated)
    private let onFrame: @MainActor @Sendable (Frame) -> Void
    private let onEnd: @Sendable () -> Void

    /// `onFrame` runs on the main actor with at most one stream frame queued. `onEnd` is called when the stream stops by
    /// itself, as when the person ends sharing from the menu bar.
    public init(onFrame: @escaping @MainActor @Sendable (Frame) -> Void, onEnd: @escaping @Sendable () -> Void) {
        self.onFrame = onFrame
        self.onEnd = onEnd
    }

    /// False while what is in front must not be captured (and before the first AX gate check).
    public var isOpen: Bool {
        get { state.withLock { $0.isOpen } }
        set {
            state.withLock {
                if $0.isOpen != newValue {
                    $0.isOpen = newValue
                    $0.gateEpoch &+= 1
                    if newValue {
                        $0.openedAtMs = Int64(Date.now.timeIntervalSince1970 * 1000)
                    } else {
                        $0.stills.cancelPending()
                        $0.visualFilter.reset()
                        $0.forceNextFrame = true
                    }
                }
            }
        }
    }

    /// Captures the current gate epoch when open and accepting frames, or nil when closed.
    package func beginCaptureGateEpoch() -> UInt64? {
        state.withLock { ($0.isOpen && $0.acceptingFrames) ? $0.gateEpoch : nil }
    }

    /// True only if the gate remained continuously open (unchanged epoch) and still accepts frames.
    package func isCaptureGateEpochStillOpen(_ epoch: UInt64) -> Bool {
        state.withLock { $0.isOpen && $0.acceptingFrames && $0.gateEpoch == epoch }
    }

    /// False while the recorder is still taking the previous frame, avoiding wasted PNG work.
    public var isAcceptingFrames: Bool {
        get { state.withLock { $0.acceptingFrames } }
        set { state.withLock { $0.acceptingFrames = newValue } }
    }

    /// Forces the next live stream frame to bypass the static visual deduplicator.
    public func requestNextFrame() {
        state.withLock { $0.forceNextFrame = true }
    }

    /// The apps whose windows are in the frame.
    public var sharedBundleIDs: Set<String> { state.withLock { $0.bundleIDs } }
    public var sharedWindowID: CGWindowID? { state.withLock { $0.sharedWindowID } }

    /// The shared window's screen rect in top-left global points, when known.
    public var sharedContentRect: CGRect { state.withLock { $0.geometry.screenRect } }

    /// The active frame's screen-to-pixel geometry, when known.
    public var frameGeometry: OnboardFrameGeometry { state.withLock { $0.geometry } }

    /// Where a point on the screen falls in the frames being sent, or nil outside what is shared.
    public func framePoint(forScreenPoint point: CGPoint) -> (x: Int, y: Int)? {
        let geometry = state.withLock { $0.geometry }
        return geometry.framePoint(forScreenPoint: point)
    }

    /// Captures a single fresh frame of the already-shared inclusion filter when the screen is
    /// still (e.g. initial open, resume, or a click on a static screen) and delivers it via `onFrame`.
    public func captureStillFrame() {
        guard state.withLock({ $0.isOpen && $0.stream != nil && $0.stills.request() }) else { return }
        Task.detached(priority: .userInitiated) { [weak self] in
            guard let self else { return }
            repeat {
                if let frame = await self.captureStillFrameNow() {
                    await self.deliver(frame)
                }
            } while self.state.withLock { state in state.stills.finish() }
        }
    }

    @MainActor private func deliver(_ frame: Frame) {
        guard state.withLock({ $0.isOpen && $0.gateEpoch == frame.gateEpoch }) else {
            frame.scrubBitmap()
            return
        }
        onFrame(frame)
    }

    private func captureStillFrameNow() async -> Frame? {
        let context: (epoch: UInt64, filterBox: FilterBox, size: (width: Int, height: Int), geometry: OnboardFrameGeometry)? = state.withLock { state in
            guard state.isOpen,
                state.stream != nil,
                let filter = state.filter
            else { return nil }
            let width = state.streamSize.width > 0 ? state.streamSize.width : OnboardFrameEncoder.maxLongEdge
            let height = state.streamSize.height > 0 ? state.streamSize.height : 980
            return (state.gateEpoch, FilterBox(filter), (width, height), state.geometry)
        }
        guard let context else { return nil }

        let config = SCStreamConfiguration()
        config.width = context.size.width
        config.height = context.size.height
        config.scalesToFit = true
        config.showsCursor = true
        config.capturesAudio = false

        // The image may return after a later click. Its request, never its completion,
        // determines whether these pixels can be evidence for that click.
        let capturedAtMs = Int64(Date.now.timeIntervalSince1970 * 1000)
        let cgImage: CGImage
        do {
            cgImage = try await SCScreenshotManager.captureImage(contentFilter: context.filterBox.filter, configuration: config)
        } catch {
            return nil
        }

        // Verify the gate remained continuously open across screenshot acquisition.
        guard state.withLock({ $0.isOpen && $0.gateEpoch == context.epoch }) else { return nil }

        return autoreleasepool {
            guard let bitmap = RedactedBitmap(cgImage) else { return nil }
            let signature = OnboardFrameSignature.from(bitmap)
            guard let encoded = OnboardFrameEncoder.png(bitmap) else {
                bitmap.scrub()
                return nil
            }
            let updatedGeometry: OnboardFrameGeometry = if context.geometry.screenRect.width > 0, context.geometry.screenRect.height > 0 {
                OnboardFrameGeometry.resolve(
                    screenRect: context.geometry.screenRect,
                    surfaceSize: CGSize(width: cgImage.width, height: cgImage.height),
                    encodedSize: (encoded.width, encoded.height)
                )
            } else {
                context.geometry
            }
            // The stream may have moved or resized while this still was in flight. Its
            // old geometry and signature must never replace a newer live mapping.
            let stillOpen = state.withLock { $0.isOpen && $0.gateEpoch == context.epoch }
            guard stillOpen else {
                bitmap.scrub()
                return nil
            }
            return Frame(
                tsMs: capturedAtMs,
                png: encoded.data,
                dirtyRect: nil,
                width: encoded.width,
                height: encoded.height,
                gateEpoch: context.epoch,
                geometry: updatedGeometry.screenRect.width > 0 ? updatedGeometry : nil,
                signature: signature,
                isStillSnapshot: true,
                bitmap: bitmap
            )
        }
    }

    /// One click: the front window of the app `pid`, and only that window. Screen Recording is
    /// read without prompting. Checks Accessibility focus and browser window titles first so
    /// excluded/private/password-focused windows are refused even if Screen Recording is off.
    public func shareFrontWindow(of app: AppIdentity, pid: pid_t) async -> Result<Void, Refusal> {
        let precheck = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: OnboardInteractionMonitor.evaluateFocusWithWindow(app: app, pid: pid))
            }
        }
        guard precheck.gate.isOpen else {
            return .failure(.notShareable(app: app.name))
        }
        guard CGPreflightScreenCaptureAccess() else { return .failure(.screenRecordingMissing) }
        return await withCheckedContinuation { continuation in
            SCShareableContent.getExcludingDesktopWindows(true, onScreenWindowsOnly: true) { [self] content, _ in
                let matchingWindows = (content?.windows ?? []).filter { $0.owningApplication?.processID == pid && $0.windowLayer == 0 }
                let candidates = matchingWindows.map { OnboardWindowSelection.Candidate(frame: $0.frame, title: $0.title) }
                guard let idx = OnboardWindowSelection.selectShareWindowIndex(
                    candidates: candidates,
                    axFocusedFrame: precheck.windowFrame,
                    axFocusedTitle: precheck.windowTitle
                ) else {
                    continuation.resume(returning: .failure(.failed))
                    return
                }
                let window = matchingWindows[idx]
                let ownerApp = AppIdentity(
                    name: window.owningApplication?.applicationName ?? app.name,
                    bundleID: window.owningApplication?.bundleIdentifier ?? app.bundleID
                )
                guard ShareGate(app: ownerApp, windowTitle: window.title, secureFieldFocused: false).isOpen else {
                    continuation.resume(returning: .failure(.notShareable(app: ownerApp.name)))
                    return
                }
                begin(SCContentFilter(desktopIndependentWindow: window), apps: [ownerApp.bundleID].compactMap { $0 }, window: window) {
                    continuation.resume(returning: $0)
                }
            }
        }
    }

    /// The system's picker, for this capture only: the person chooses the apps there, and nothing
    /// is captured before they do. `excluding` are bundle ids the picker does not offer.
    @MainActor
    public func chooseApps(excluding bundleIDs: [String]) async -> Result<Void, Refusal> {
        await withCheckedContinuation { continuation in
            let alreadyPicking = state.withLock { state in
                defer {
                    if state.picking == nil {
                        state.picking = continuation
                        state.pickerRegistered = true
                    }
                }
                return state.picking != nil
            }
            guard !alreadyPicking else {
                continuation.resume(returning: .failure(.failed))
                return
            }
            let picker = SCContentSharingPicker.shared
            var configuration = SCContentSharingPickerConfiguration()
            configuration.allowedPickerModes = .multipleApplications
            configuration.excludedBundleIDs = bundleIDs
            configuration.allowsChangingSelectedContent = false
            picker.defaultConfiguration = configuration
            picker.add(self)
            picker.isActive = true
            picker.present(using: .application)
        }
    }

    private final class StreamBox: @unchecked Sendable {
        let stream: SCStream
        init(_ stream: SCStream) { self.stream = stream }
    }

    private final class FilterBox: @unchecked Sendable {
        let filter: SCContentFilter
        init(_ filter: SCContentFilter) { self.filter = filter }
    }

    public func stop() {
        let (stream, picking, hadPicker) = state.withLock { state -> (SCStream?, CheckedContinuation<Result<Void, Refusal>, Never>?, Bool) in
            let s = state.stream
            let p = state.picking
            let registered = state.pickerRegistered
            state.streamGeneration &+= 1
            state.stream = nil
            state.filter = nil
            state.streamSize = (0, 0)
            state.isUpdatingConfig = false
            state.lastConfigUpdateAt = nil
            state.picking = nil
            state.pickerRegistered = false
            state.isOpen = false
            state.stills.cancelPending()
            state.gateEpoch &+= 1
            state.forceNextFrame = true
            state.visualFilter.reset()
            state.geometry = .empty
            state.bundleIDs = []
            state.sharedWindowID = nil
            return (s, p, registered)
        }
        if let stream {
            try? stream.removeStreamOutput(self, type: .screen)
            stream.stopCapture(completionHandler: nil)
        }
        if hadPicker {
            closePickerOnMain()
        }
        picking?.resume(returning: .failure(.cancelled))
    }

    private func makeStreamConfiguration(width: Int, height: Int) -> SCStreamConfiguration {
        let configuration = SCStreamConfiguration()
        // The compositor scales to the size sent, so a full-size frame is never held here.
        configuration.width = width
        configuration.height = height
        configuration.scalesToFit = true
        configuration.pixelFormat = kCVPixelFormatType_32BGRA
        // 4 FPS (250 ms) captures fast menus and click reactions cleanly while pre-encode
        // static filtering keeps idle CPU near zero.
        configuration.minimumFrameInterval = CMTime(value: 1, timescale: 4)
        configuration.queueDepth = 3
        configuration.showsCursor = true
        configuration.showMouseClicks = true
        configuration.capturesAudio = false
        return configuration
    }

    private func begin(_ filter: SCContentFilter, apps: [String], window: SCWindow? = nil,
                       done: @escaping @Sendable (Result<Void, Refusal>) -> Void) {
        let rawScale = Double(filter.pointPixelScale)
        let scale = (rawScale.isFinite && rawScale >= 0.5 && rawScale <= 16.0) ? rawScale : 2.0
        var rect = window?.frame ?? filter.contentRect
        if !(rect.width.isFinite && rect.height.isFinite && rect.width > 0 && rect.height > 0) {
            if let winRect = filter.includedWindows.first?.frame, winRect.width > 0, winRect.height > 0 {
                rect = winRect
            } else if let displayRect = filter.includedDisplays.first?.frame, displayRect.width > 0, displayRect.height > 0 {
                rect = displayRect
            } else {
                rect = CGRect(x: 0, y: 0, width: 1280, height: 800)
            }
        }
        let size = OnboardFrameEncoder.fittedSize(
            width: max(1, Int((rect.width * scale).rounded())),
            height: max(1, Int((rect.height * scale).rounded()))
        )
        let configuration = makeStreamConfiguration(width: size.width, height: size.height)
        let stream = SCStream(filter: filter, configuration: configuration, delegate: self)
        do {
            try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: queue)
        } catch {
            closePickerIfRegistered()
            done(.failure(.failed))
            return
        }
        let initialGeometry = OnboardFrameGeometry.resolve(
            screenRect: rect,
            surfaceSize: CGSize(width: size.width, height: size.height),
            encodedSize: size
        )
        let (replaced, gen) = state.withLock { state -> (SCStream?, UInt64) in
            let old = state.stream
            state.streamGeneration &+= 1
            state.stream = stream
            state.filter = filter
            state.streamSize = size
            state.isUpdatingConfig = false
            state.lastConfigUpdateAt = nil
            state.geometry = initialGeometry
            state.visualFilter.reset()
            state.forceNextFrame = true
            state.bundleIDs = Set(apps)
            state.sharedWindowID = window?.windowID
            return (old, state.streamGeneration)
        }
        if let replaced {
            try? replaced.removeStreamOutput(self, type: .screen)
            replaced.stopCapture(completionHandler: nil)
        }
        let streamBox = StreamBox(stream)
        stream.startCapture { [self, streamBox] error in
            let (stillActive, hadPicker) = state.withLock { state -> (Bool, Bool) in
                let active = state.stream === streamBox.stream && state.streamGeneration == gen
                if error != nil || !active {
                    let registered = state.pickerRegistered
                    if state.streamGeneration == gen {
                        state.stream = nil
                        state.filter = nil
                        state.streamSize = (0, 0)
                        state.bundleIDs = []
                        state.sharedWindowID = nil
                        state.pickerRegistered = false
                    }
                    return (false, registered)
                }
                return (true, false)
            }
            if error != nil || !stillActive {
                try? streamBox.stream.removeStreamOutput(self, type: .screen)
                if error == nil {
                    // stop() raced in-flight startCapture: stop the now-started stream so it cannot orphan.
                    streamBox.stream.stopCapture(completionHandler: nil)
                }
                if hadPicker {
                    closePickerOnMain()
                }
                done(.failure(error != nil ? .failed : .cancelled))
            } else {
                done(.success(()))
            }
        }
    }

    private func handleStreamEnded(_ stream: SCStream) {
        try? stream.removeStreamOutput(self, type: .screen)
        let (shouldNotify, hadPicker) = state.withLock { state -> (Bool, Bool) in
            guard state.stream === stream else { return (false, false) }
            let registered = state.pickerRegistered
            state.stream = nil
            state.filter = nil
            state.streamSize = (0, 0)
            state.isUpdatingConfig = false
            state.pickerRegistered = false
            state.isOpen = false
            state.stills.cancelPending()
            state.gateEpoch &+= 1
            state.visualFilter.reset()
            state.forceNextFrame = true
            return (true, registered)
        }
        if hadPicker {
            closePickerOnMain()
        }
        if shouldNotify {
            onEnd()
        }
    }

    private func maybeUpdateStreamConfiguration(
        for stream: SCStream,
        screenRect: CGRect,
        scaleFactor: Double
    ) {
        let updatePlan: (gen: UInt64, size: (width: Int, height: Int))? = state.withLock { state in
            guard state.stream === stream, !state.isUpdatingConfig else { return nil }
            let now = ContinuousClock.now
            if let last = state.lastConfigUpdateAt, now - last < .milliseconds(300) {
                return nil
            }
            guard let targetSize = OnboardFrameGeometry.updatedStreamSize(
                current: state.streamSize,
                screenRect: screenRect,
                scaleFactor: scaleFactor
            ) else { return nil }
            state.isUpdatingConfig = true
            state.lastConfigUpdateAt = now
            return (state.streamGeneration, targetSize)
        }
        guard let updatePlan else { return }

        let config = makeStreamConfiguration(width: updatePlan.size.width, height: updatePlan.size.height)
        stream.updateConfiguration(config) { [weak self] error in
            guard let self else { return }
            self.state.withLock { state in
                guard state.streamGeneration == updatePlan.gen else { return }
                state.isUpdatingConfig = false
                if error == nil {
                    state.streamSize = updatePlan.size
                    state.forceNextFrame = true
                }
            }
        }
    }

    // MARK: SCStreamOutput

    public func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        autoreleasepool {
            guard type == .screen,
                let attachments = (CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]])?.first,
                let status = (attachments[.status] as? Int).flatMap(SCFrameStatus.init)
            else { return }

            if status == .stopped {
                handleStreamEnded(stream)
                return
            }
            guard status == .complete || status == .started,
                let captureEpoch = state.withLock({ $0.isOpen && $0.stream === stream ? $0.gateEpoch : nil }),
                let pixels = CMSampleBufferGetImageBuffer(sampleBuffer)
            else { return }

            let wallMs = Int64(Date.now.timeIntervalSince1970 * 1000)
            let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
            let host = CMClockGetTime(CMClockGetHostTimeClock())
            guard let capturedAtMs = OnboardSampleTiming.timestamp(
                wallMs: wallMs, hostSeconds: host.seconds, sampleSeconds: pts.seconds
            ) else { return }
            let surfaceSize = CGSize(
                width: CVPixelBufferGetWidth(pixels),
                height: CVPixelBufferGetHeight(pixels)
            )
            // A window can move while every pixel stays the same. Read its location even
            // if backpressure or duplicate filtering will skip all pixel work.
            let screenRect = Self.parseRect(attachments[.screenRect]) ?? state.withLock { $0.geometry.screenRect }
            let contentRect = Self.parseRect(attachments[.contentRect])
            let scaleFactor = (attachments[.scaleFactor] as? NSNumber)?.doubleValue
            let contentScale = (attachments[.contentScale] as? NSNumber)?.doubleValue

            let resolvedGeometry = OnboardFrameGeometry.resolve(
                screenRect: screenRect,
                surfaceSize: surfaceSize,
                encodedSize: OnboardFrameEncoder.fittedSize(width: Int(surfaceSize.width), height: Int(surfaceSize.height)),
                contentRectInSurfacePoints: contentRect,
                scaleFactor: scaleFactor,
                contentScale: contentScale
            )
            if resolvedGeometry.screenRect.width > 0 {
                state.withLock { state in
                    if state.isOpen && state.gateEpoch == captureEpoch && state.stream === stream {
                        state.geometry = resolvedGeometry
                    }
                }
                if let scaleFactor {
                    maybeUpdateStreamConfiguration(for: stream, screenRect: resolvedGeometry.screenRect, scaleFactor: scaleFactor)
                }
            }

            guard state.withLock({
                $0.isOpen && $0.gateEpoch == captureEpoch && $0.acceptingFrames
                    && !$0.deliveryPending && capturedAtMs >= $0.openedAtMs
            }) else { return }
            var image: CGImage?
            VTCreateCGImageFromCVPixelBuffer(pixels, options: nil, imageOut: &image)
            guard let image, let bitmap = RedactedBitmap(image) else { return }

            let signature = OnboardFrameSignature.from(bitmap)
            let shouldProceed = state.withLock { state -> Bool in
                guard state.isOpen && state.acceptingFrames && state.gateEpoch == captureEpoch else { return false }
                let forced = state.forceNextFrame
                if let signature {
                    guard state.visualFilter.shouldEncode(signature, forced: forced) else { return false }
                }
                state.forceNextFrame = false
                return true
            }
            guard shouldProceed else {
                bitmap.scrub()
                return
            }

            guard let encoded = OnboardFrameEncoder.png(bitmap) else {
                bitmap.scrub()
                return
            }

            let dirtyUnion = Self.parseDirtyRectUnion(attachments[.dirtyRects])
            let mappedDirty: OnboardWireMessage.Rect? = dirtyUnion.flatMap { rect in
                if resolvedGeometry.encodedWidth > 0 {
                    return resolvedGeometry.mapDirtyRect(rect, surfaceSize: surfaceSize)
                }
                return OnboardFrameGeometry(
                    screenRect: CGRect(x: 0, y: 0, width: encoded.width, height: encoded.height),
                    contentRectInPixels: CGRect(x: 0, y: 0, width: encoded.width, height: encoded.height),
                    encodedWidth: encoded.width,
                    encodedHeight: encoded.height
                ).mapDirtyRect(rect, surfaceSize: surfaceSize)
            }

            // The gate must have remained continuously open across the entire encode.
            guard isCaptureGateEpochStillOpen(captureEpoch) else {
                bitmap.scrub()
                return
            }
            let frame = Frame(
                tsMs: capturedAtMs,
                png: encoded.data,
                dirtyRect: mappedDirty,
                width: encoded.width,
                height: encoded.height,
                gateEpoch: captureEpoch,
                geometry: resolvedGeometry.screenRect.width > 0 ? resolvedGeometry : nil,
                signature: signature,
                isStillSnapshot: false,
                bitmap: bitmap
            )
            state.withLock { $0.deliveryPending = true }
            DispatchQueue.main.async { [self] in
                defer { state.withLock { $0.deliveryPending = false } }
                deliver(frame)
            }
        }
    }

    private static func parseRect(_ raw: Any?) -> CGRect? {
        if let dict = raw as? NSDictionary,
            let rect = CGRect(dictionaryRepresentation: dict),
            rect.width > 0, rect.height > 0
        {
            return rect
        }
        if let value = raw as? NSValue {
            let rect = value.rectValue
            if rect.width.isFinite, rect.height.isFinite, rect.width > 0, rect.height > 0 {
                return rect
            }
        }
        return nil
    }

    /// Parses `SCStreamFrameInfo.dirtyRects`, supporting both `[NSDictionary]` and `[NSValue]`.
    package static func parseDirtyRectUnion(_ raw: Any?) -> CGRect? {
        guard let list = raw as? [Any], !list.isEmpty else { return nil }
        let union = list
            .compactMap(parseRect)
            .reduce(CGRect.null) { $0.union($1) }
        return (union.isNull || union.isEmpty) ? nil : union
    }

    // MARK: SCStreamDelegate

    public func stream(_ stream: SCStream, didStopWithError error: any Error) {
        handleStreamEnded(stream)
    }

    // MARK: SCContentSharingPickerObserver

    public func contentSharingPicker(_ picker: SCContentSharingPicker, didUpdateWith filter: SCContentFilter, for stream: SCStream?) {
        // Ignore or tear down unsolicited post-pick updates once picking is over, notifying the model.
        guard state.withLock({ $0.picking != nil }) else {
            stop()
            onEnd()
            return
        }
        guard !filter.includedApplications.isEmpty else {
            close(picker)
            picked(.failure(.cancelled))
            return
        }
        // The picker leaves out what it was told to. A choice that still holds an excluded app is refused whole.
        let excluded = filter.includedApplications.first { WindowExclusion.isExcludedApp(bundleID: $0.bundleIdentifier, appName: $0.applicationName) }
        if let excluded {
            close(picker)
            picked(.failure(.notShareable(app: excluded.applicationName)))
        } else {
            // The picker stays active while its choice is being captured, and is let go in `stop`.
            begin(filter, apps: filter.includedApplications.map(\.bundleIdentifier)) { [self] in picked($0) }
        }
    }

    public func contentSharingPicker(_ picker: SCContentSharingPicker, didCancelFor stream: SCStream?) {
        close(picker)
        picked(.failure(.cancelled))
    }

    public func contentSharingPickerStartDidFailWithError(_ error: any Error) {
        closePickerIfRegistered()
        picked(.failure(.failed))
    }

    private func close(_ picker: SCContentSharingPicker) {
        state.withLock { $0.pickerRegistered = false }
        if Thread.isMainThread {
            picker.isActive = false
            picker.remove(self)
        } else {
            DispatchQueue.main.async { [self] in
                SCContentSharingPicker.shared.isActive = false
                SCContentSharingPicker.shared.remove(self)
            }
        }
    }

    private func closePickerIfRegistered() {
        let shouldClose = state.withLock { state -> Bool in
            defer { state.pickerRegistered = false }
            return state.pickerRegistered
        }
        if shouldClose {
            closePickerOnMain()
        }
    }

    private func closePickerOnMain() {
        if Thread.isMainThread {
            SCContentSharingPicker.shared.isActive = false
            SCContentSharingPicker.shared.remove(self)
        } else {
            DispatchQueue.main.async { [self] in
                SCContentSharingPicker.shared.isActive = false
                SCContentSharingPicker.shared.remove(self)
            }
        }
    }

    private func picked(_ result: Result<Void, Refusal>) {
        let waiting = state.withLock { state in
            defer { state.picking = nil }
            return state.picking
        }
        waiting?.resume(returning: result)
    }
}
