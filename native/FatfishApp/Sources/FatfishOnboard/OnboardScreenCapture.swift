import CoreGraphics
import CoreMedia
import Darwin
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
        var configPolicy = OnboardStreamConfigPolicy()
        var throttleTask: Task<Void, Never>?
        var stills = OnboardStillRequests()
        var deliveryPending = false
        var openedAtMs: Int64 = 0
        var lastEncodedAtMs: Int64 = 0
        var pickerRegistered = false
        var pickerLifecycle = OnboardPickerLifecycle()
        var picking: CheckedContinuation<Result<Void, Refusal>, Never>?
        /// Fail-closed by default: stays false until `OnboardInteractionMonitor` completes its first check.
        var isOpen = false
        /// Bumped whenever `isOpen` changes so frames encoded across a close+reopen transition are dropped.
        var gateEpoch: UInt64 = 0
        /// Backpressure gate checked before decoding/encoding pixels.
        var acceptingFrames = true
        /// True while clicks, dwells, or initial frames need full 4 FPS responsiveness.
        var isUrgentFrameRequested = true
        /// Forces the very next incoming frame past the static visual filter.
        var forceNextFrame = true
        var visualFilter = OnboardVisualChangeFilter()
        /// Exact screen-to-frame mapping for the active shared content.
        var geometry = OnboardFrameGeometry.empty
        var bundleIDs: Set<String> = []
        var sharedWindowID: CGWindowID?
        var lastStopWasPermissionDenied = false
    }

    private static let pauseThrottleDelay: Duration = .milliseconds(1_500)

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
            let action: (
                stream: StreamBox?,
                gen: UInt64,
                epoch: UInt64,
                update: OnboardStreamConfigPolicy.Update?,
                cancelTask: Task<Void, Never>?,
                scheduleThrottle: Bool
            ) = state.withLock { state in
                guard state.isOpen != newValue else { return (nil, 0, 0, nil, nil, false) }
                state.isOpen = newValue
                state.gateEpoch &+= 1
                let priorTask = state.throttleTask
                state.throttleTask = nil
                let nowMs = Self.monotonicNowMs()
                if newValue {
                    state.openedAtMs = Int64(Date.now.timeIntervalSince1970 * 1000)
                    state.lastEncodedAtMs = 0
                    let update = state.configPolicy.requestThrottle(false, nowMs: nowMs)
                    return (state.stream.map(StreamBox.init), state.streamGeneration, state.gateEpoch, update, priorTask, false)
                } else {
                    state.stills.cancelPending()
                    state.visualFilter.reset()
                    state.forceNextFrame = true
                    state.lastEncodedAtMs = 0
                    return (state.stream.map(StreamBox.init), state.streamGeneration, state.gateEpoch, nil, priorTask, state.stream != nil)
                }
            }
            action.cancelTask?.cancel()
            if let streamBox = action.stream, let update = action.update {
                applyStreamConfigurationUpdate(update, for: streamBox.stream, generation: action.gen)
            } else if action.scheduleThrottle {
                schedulePauseThrottle(streamGeneration: action.gen, gateEpoch: action.epoch)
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

    /// Captures the current privacy gate epoch independently of video pipe backpressure.
    package func openGateEpoch() -> UInt64? {
        state.withLock { $0.isOpen ? $0.gateEpoch : nil }
    }

    /// True only if the privacy gate remained continuously open (unchanged epoch).
    package func isGateEpochStillOpen(_ epoch: UInt64) -> Bool {
        state.withLock { $0.isOpen && $0.gateEpoch == epoch }
    }

    /// True while an underlying ScreenCaptureKit stream is currently active.
    public var isStreaming: Bool { state.withLock { $0.stream != nil } }

    /// True when the most recent unexpected stream stop was caused by Screen Recording denial/revocation.
    public var lastStopWasPermissionDenied: Bool { state.withLock { $0.lastStopWasPermissionDenied } }

    /// False while the recorder is still taking the previous frame, avoiding wasted PNG work.
    public var isAcceptingFrames: Bool {
        get { state.withLock { $0.acceptingFrames } }
        set { state.withLock { $0.acceptingFrames = newValue } }
    }

    /// True when clicks, dwells, or initial frames need full 4 FPS responsiveness instead of paced visuals.
    public var isUrgentFrameRequested: Bool {
        get { state.withLock { $0.isUrgentFrameRequested } }
        set { state.withLock { $0.isUrgentFrameRequested = newValue } }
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
            let width = state.configPolicy.appliedWidth > 0 ? state.configPolicy.appliedWidth : OnboardFrameEncoder.maxLongEdge
            let height = state.configPolicy.appliedHeight > 0 ? state.configPolicy.appliedHeight : 980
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

    /// Maps ScreenCaptureKit startup/share errors to semantic refusals (detecting live Screen
    /// Recording revocation even when cached `CGPreflightScreenCaptureAccess()` returned true).
    package static func classifyStartError(_ error: any Error) -> Refusal {
        let nsError = error as NSError
        guard nsError.domain == SCStreamErrorDomain else { return .failed }
        switch nsError.code {
        case SCStreamError.userDeclined.rawValue:
            return .screenRecordingMissing
        case SCStreamError.userStopped.rawValue:
            return .cancelled
        default:
            return .failed
        }
    }

    package static func isPermissionDeniedError(_ error: any Error) -> Bool {
        let nsError = error as NSError
        return nsError.domain == SCStreamErrorDomain && nsError.code == SCStreamError.userDeclined.rawValue
    }

    private static func isProcessAlive(_ pid: pid_t) -> Bool {
        guard pid > 0 else { return false }
        if Darwin.kill(pid, 0) == 0 { return true }
        return errno == EPERM
    }

    /// One click: the front window of the app `pid`, and only that window. Screen Recording is
    /// read without prompting. Checks Accessibility focus and browser window titles first so
    /// excluded/private/password-focused windows are refused even if Screen Recording is off.
    public func shareFrontWindow(of app: AppIdentity, pid: pid_t) async -> Result<Void, Refusal> {
        guard Self.isProcessAlive(pid) else { return .failure(.failed) }
        let startGen = state.withLock { state -> UInt64 in
            state.lastStopWasPermissionDenied = false
            return state.streamGeneration
        }
        let precheck = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: OnboardInteractionMonitor.evaluateFocusWithWindow(app: app, pid: pid))
            }
        }
        guard state.withLock({ $0.streamGeneration == startGen }) else {
            return .failure(.cancelled)
        }
        guard precheck.gate.isOpen else {
            return .failure(.notShareable(app: app.name))
        }
        guard CGPreflightScreenCaptureAccess() else { return .failure(.screenRecordingMissing) }
        return await withCheckedContinuation { continuation in
            SCShareableContent.getExcludingDesktopWindows(true, onScreenWindowsOnly: true) { [self] content, error in
                guard state.withLock({ $0.streamGeneration == startGen }) else {
                    continuation.resume(returning: .failure(.cancelled))
                    return
                }
                if let error {
                    continuation.resume(returning: .failure(Self.classifyStartError(error)))
                    return
                }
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
                let apps = [ownerApp.bundleID].compactMap { $0 }.filter { !$0.isEmpty }
                begin(
                    SCContentFilter(desktopIndependentWindow: window),
                    apps: apps,
                    window: window,
                    expectedGeneration: startGen
                ) {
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
            let canPresent = state.withLock { state -> Bool in
                guard state.picking == nil, state.pickerLifecycle.beginPresenting() else { return false }
                state.picking = continuation
                state.pickerRegistered = true
                state.lastStopWasPermissionDenied = false
                return true
            }
            guard canPresent else {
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
        let (stream, picking, hadPicker, throttleTask) = state.withLock { state -> (SCStream?, CheckedContinuation<Result<Void, Refusal>, Never>?, Bool, Task<Void, Never>?) in
            let s = state.stream
            let p = state.picking
            let registered = state.pickerRegistered
            let task = state.throttleTask
            state.streamGeneration &+= 1
            state.stream = nil
            state.filter = nil
            state.configPolicy.reset()
            state.throttleTask = nil
            state.picking = nil
            state.pickerRegistered = false
            state.pickerLifecycle.reset()
            state.isOpen = false
            state.stills.cancelPending()
            state.gateEpoch &+= 1
            state.lastEncodedAtMs = 0
            state.forceNextFrame = true
            state.visualFilter.reset()
            state.geometry = .empty
            state.bundleIDs = []
            state.sharedWindowID = nil
            return (s, p, registered, task)
        }
        throttleTask?.cancel()
        if let stream {
            try? stream.removeStreamOutput(self, type: .screen)
            stream.stopCapture(completionHandler: nil)
        }
        if hadPicker {
            closePickerOnMain()
        }
        picking?.resume(returning: .failure(.cancelled))
    }

    private func makeStreamConfiguration(width: Int, height: Int, throttled: Bool = false) -> SCStreamConfiguration {
        let configuration = SCStreamConfiguration()
        // The compositor scales to the size sent, so a full-size frame is never held here.
        configuration.width = width
        configuration.height = height
        configuration.scalesToFit = true
        configuration.pixelFormat = kCVPixelFormatType_32BGRA
        // 4 FPS (250 ms) captures fast menus and click reactions cleanly while pre-encode
        // static filtering keeps idle CPU near zero; throttled to 0.5 FPS while paused/held.
        configuration.minimumFrameInterval = throttled ? CMTime(value: 2, timescale: 1) : CMTime(value: 1, timescale: 4)
        configuration.queueDepth = 3
        configuration.showsCursor = true
        configuration.showMouseClicks = true
        configuration.capturesAudio = false
        return configuration
    }

    private func begin(
        _ filter: SCContentFilter,
        apps: [String],
        window: SCWindow? = nil,
        expectedGeneration: UInt64? = nil,
        done: @escaping @Sendable (Result<Void, Refusal>) -> Void
    ) {
        let rawScale = Double(filter.pointPixelScale)
        let scale = (rawScale.isFinite && rawScale >= 0.5 && rawScale <= 16.0) ? rawScale : 2.0
        var rect = window?.frame ?? filter.contentRect
        var hasRealRect = rect.width.isFinite && rect.height.isFinite && rect.width > 0 && rect.height > 0
        if !hasRealRect {
            if let winRect = filter.includedWindows.first?.frame, winRect.width > 0, winRect.height > 0 {
                rect = winRect
                hasRealRect = true
            } else if let displayRect = filter.includedDisplays.first?.frame, displayRect.width > 0, displayRect.height > 0 {
                rect = displayRect
                hasRealRect = true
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
        let initialGeometry: OnboardFrameGeometry = if hasRealRect {
            OnboardFrameGeometry.resolve(
                screenRect: rect,
                surfaceSize: CGSize(width: size.width, height: size.height),
                encodedSize: size
            )
        } else {
            .empty
        }
        let install: (replaced: SCStream?, gen: UInt64, priorThrottle: Task<Void, Never>?)? = state.withLock { state in
            if let expectedGeneration, state.streamGeneration != expectedGeneration {
                return nil
            }
            let old = state.stream
            let priorThrottle = state.throttleTask
            state.throttleTask = nil
            state.streamGeneration &+= 1
            state.stream = stream
            state.filter = filter
            state.configPolicy.reset(width: size.width, height: size.height)
            state.geometry = initialGeometry
            state.visualFilter.reset()
            state.forceNextFrame = true
            state.lastEncodedAtMs = 0
            state.bundleIDs = Set(apps)
            state.sharedWindowID = window?.windowID
            state.lastStopWasPermissionDenied = false
            return (old, state.streamGeneration, priorThrottle)
        }
        guard let install else {
            try? stream.removeStreamOutput(self, type: .screen)
            closePickerIfRegistered()
            done(.failure(.cancelled))
            return
        }
        install.priorThrottle?.cancel()
        if let replaced = install.replaced {
            try? replaced.removeStreamOutput(self, type: .screen)
            replaced.stopCapture(completionHandler: nil)
        }
        let gen = install.gen
        let streamBox = StreamBox(stream)
        stream.startCapture { [self, streamBox] error in
            let (stillActive, hadPicker) = state.withLock { state -> (Bool, Bool) in
                let active = state.stream === streamBox.stream && state.streamGeneration == gen
                if error != nil || !active {
                    let registered = state.pickerRegistered
                    if state.streamGeneration == gen {
                        state.stream = nil
                        state.filter = nil
                        state.configPolicy.reset()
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
                let refusal: Refusal = if let error { Self.classifyStartError(error) } else { .cancelled }
                done(.failure(refusal))
            } else {
                done(.success(()))
            }
        }
    }

    private func handleStreamEnded(_ stream: SCStream, permissionDenied: Bool = false) {
        try? stream.removeStreamOutput(self, type: .screen)
        let (shouldNotify, hadPicker, throttleTask) = state.withLock { state -> (Bool, Bool, Task<Void, Never>?) in
            guard state.stream === stream else { return (false, false, nil) }
            let registered = state.pickerRegistered
            let task = state.throttleTask
            state.stream = nil
            state.filter = nil
            state.configPolicy.reset()
            state.throttleTask = nil
            state.pickerRegistered = false
            state.pickerLifecycle.reset()
            state.isOpen = false
            state.stills.cancelPending()
            state.gateEpoch &+= 1
            state.lastEncodedAtMs = 0
            state.visualFilter.reset()
            state.forceNextFrame = true
            state.lastStopWasPermissionDenied = permissionDenied
            return (true, registered, task)
        }
        throttleTask?.cancel()
        if hadPicker {
            closePickerOnMain()
        }
        if shouldNotify {
            onEnd()
        }
    }

    private func schedulePauseThrottle(streamGeneration: UInt64, gateEpoch: UInt64) {
        let task = Task.detached(priority: .utility) { [weak self] in
            try? await Task.sleep(for: Self.pauseThrottleDelay)
            guard !Task.isCancelled, let self else { return }
            let plan: (stream: StreamBox, update: OnboardStreamConfigPolicy.Update)? = self.state.withLock { state in
                guard !state.isOpen,
                    state.streamGeneration == streamGeneration,
                    state.gateEpoch == gateEpoch,
                    let stream = state.stream
                else { return nil }
                state.throttleTask = nil
                guard let update = state.configPolicy.requestThrottle(true, nowMs: Self.monotonicNowMs()) else {
                    return nil
                }
                return (StreamBox(stream), update)
            }
            if let plan {
                self.applyStreamConfigurationUpdate(plan.update, for: plan.stream.stream, generation: streamGeneration)
            }
        }
        let replaced = state.withLock { state -> Task<Void, Never>? in
            guard !state.isOpen, state.streamGeneration == streamGeneration, state.gateEpoch == gateEpoch else {
                return task
            }
            let old = state.throttleTask
            state.throttleTask = task
            return old
        }
        replaced?.cancel()
    }

    private func maybeUpdateStreamConfiguration(
        for stream: SCStream,
        screenRect: CGRect,
        scaleFactor: Double
    ) {
        let updatePlan: (gen: UInt64, update: OnboardStreamConfigPolicy.Update)? = state.withLock { state in
            guard state.stream === stream else { return nil }
            guard let update = state.configPolicy.requestResize(
                screenRect: screenRect,
                scaleFactor: scaleFactor,
                nowMs: Self.monotonicNowMs()
            ) else { return nil }
            return (state.streamGeneration, update)
        }
        guard let updatePlan else { return }
        applyStreamConfigurationUpdate(updatePlan.update, for: stream, generation: updatePlan.gen)
    }

    private func applyStreamConfigurationUpdate(
        _ update: OnboardStreamConfigPolicy.Update,
        for stream: SCStream,
        generation: UInt64
    ) {
        let config = makeStreamConfiguration(width: update.width, height: update.height, throttled: update.throttled)
        let streamBox = StreamBox(stream)
        stream.updateConfiguration(config) { [weak self, streamBox] error in
            guard let self else { return }
            let followUp: OnboardStreamConfigPolicy.Update? = self.state.withLock { state in
                guard state.streamGeneration == generation, state.stream === streamBox.stream else { return nil }
                let succeeded = (error == nil)
                if succeeded && !update.throttled {
                    state.forceNextFrame = true
                }
                return state.configPolicy.completeUpdate(
                    update,
                    succeeded: succeeded,
                    nowMs: Self.monotonicNowMs()
                )
            }
            if let followUp {
                self.applyStreamConfigurationUpdate(followUp, for: streamBox.stream, generation: generation)
            }
        }
    }

    private static func monotonicNowMs() -> Int64 {
        let uptime = ProcessInfo.processInfo.systemUptime
        guard uptime.isFinite, uptime >= 0 else { return 0 }
        return Int64((uptime * 1000).rounded(.towardZero))
    }

    private static func bgraSignature(from pixelBuffer: CVPixelBuffer) -> OnboardFrameSignature? {
        guard CVPixelBufferGetPixelFormatType(pixelBuffer) == kCVPixelFormatType_32BGRA,
            !CVPixelBufferIsPlanar(pixelBuffer)
        else { return nil }
        guard CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly) == kCVReturnSuccess else { return nil }
        defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(pixelBuffer) else { return nil }
        let width = CVPixelBufferGetWidth(pixelBuffer)
        let height = CVPixelBufferGetHeight(pixelBuffer)
        let bytesPerRow = CVPixelBufferGetBytesPerRow(pixelBuffer)
        let dataSize = max(CVPixelBufferGetDataSize(pixelBuffer), bytesPerRow * height)
        let raw = UnsafeRawBufferPointer(start: base, count: dataSize)
        return OnboardFrameSignature.fromBGRA(raw, width: width, height: height, bytesPerRow: bytesPerRow)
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

            let allowFrame = state.withLock { state -> Bool in
                guard state.isOpen, state.gateEpoch == captureEpoch, state.acceptingFrames,
                    !state.deliveryPending, capturedAtMs >= state.openedAtMs
                else { return false }
                if !state.forceNextFrame && !state.isUrgentFrameRequested && state.lastEncodedAtMs > 0
                    && capturedAtMs >= state.lastEncodedAtMs
                    && capturedAtMs - state.lastEncodedAtMs < OnboardInteractionCoordinator.visualFrameMinIntervalMs
                {
                    return false
                }
                return true
            }
            guard allowFrame else { return }

            // Zero-copy pre-encode visual change check directly over the locked BGRA CVPixelBuffer,
            // avoiding VTCreateCGImage + 6 MiB RedactedBitmap allocation/redraw/scrub on static frames.
            let preSignature = Self.bgraSignature(from: pixels)
            if let preSignature {
                let shouldProceed = state.withLock { state -> Bool in
                    guard state.isOpen && state.acceptingFrames && state.gateEpoch == captureEpoch else { return false }
                    guard state.visualFilter.shouldEncode(preSignature, forced: state.forceNextFrame) else { return false }
                    state.forceNextFrame = false
                    return true
                }
                guard shouldProceed else { return }
            }

            var image: CGImage?
            VTCreateCGImageFromCVPixelBuffer(pixels, options: nil, imageOut: &image)
            guard let image, let bitmap = RedactedBitmap(image) else {
                if preSignature != nil {
                    state.withLock { if $0.gateEpoch == captureEpoch { $0.forceNextFrame = true } }
                }
                return
            }

            let signature = OnboardFrameSignature.from(bitmap)
            if preSignature == nil {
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
            }

            guard let encoded = OnboardFrameEncoder.png(bitmap) else {
                bitmap.scrub()
                state.withLock { if $0.gateEpoch == captureEpoch { $0.forceNextFrame = true } }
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
            let queued = state.withLock { state -> Bool in
                guard state.isOpen && state.acceptingFrames && state.gateEpoch == captureEpoch else { return false }
                state.deliveryPending = true
                state.lastEncodedAtMs = capturedAtMs
                return true
            }
            guard queued else {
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
        handleStreamEnded(stream, permissionDenied: Self.isPermissionDeniedError(error))
    }

    // MARK: SCContentSharingPickerObserver

    public func contentSharingPicker(_ picker: SCContentSharingPicker, didUpdateWith filter: SCContentFilter, for stream: SCStream?) {
        let action = state.withLock { state in
            state.pickerLifecycle.receivePickerUpdate(hasActiveStream: state.stream != nil)
        }
        switch action {
        case .ignore:
            return
        case .teardownActiveStream:
            stop()
            onEnd()
            return
        case .startStream:
            break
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
            let expectedGen = state.withLock { $0.streamGeneration }
            let bundles = filter.includedApplications.map(\.bundleIdentifier).filter { !$0.isEmpty }
            // The picker stays active while its choice is being captured, and is let go in `stop`.
            begin(filter, apps: bundles, expectedGeneration: expectedGen) { [self] in picked($0) }
        }
    }

    public func contentSharingPicker(_ picker: SCContentSharingPicker, didCancelFor stream: SCStream?) {
        let action = state.withLock { $0.pickerLifecycle.receivePickerCancelOrFailure() }
        switch action {
        case .ignore:
            return
        case .finishCancelled(let stopInFlightStream):
            if stopInFlightStream {
                stop()
            } else {
                close(picker)
                picked(.failure(.cancelled))
            }
        }
    }

    public func contentSharingPickerStartDidFailWithError(_ error: any Error) {
        let action = state.withLock { $0.pickerLifecycle.receivePickerCancelOrFailure() }
        switch action {
        case .ignore:
            return
        case .finishCancelled(let stopInFlightStream):
            if stopInFlightStream {
                let waiting = state.withLock { state -> CheckedContinuation<Result<Void, Refusal>, Never>? in
                    defer { state.picking = nil }
                    return state.picking
                }
                stop()
                waiting?.resume(returning: .failure(Self.classifyStartError(error)))
            } else {
                closePickerIfRegistered()
                picked(.failure(Self.classifyStartError(error)))
            }
        }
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
            state.pickerLifecycle.finishStartAttempt()
            defer { state.picking = nil }
            return state.picking
        }
        waiting?.resume(returning: result)
    }
}
