import CoreGraphics
import CoreMedia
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
    }

    public enum Refusal: Error, Hashable, Sendable {
        /// Screen Recording is not allowed. The picker needs no permission; the one-click share does.
        case screenRecordingMissing
        case cancelled
        case notShareable(app: String)
        case failed
    }

    private struct State: Sendable {
        // SCStream is not marked Sendable. The lock hands it to one caller at a time.
        nonisolated(unsafe) var stream: SCStream?
        var streamGeneration: UInt64 = 0
        var picking: CheckedContinuation<Result<Void, Refusal>, Never>?
        /// Fail-closed by default: stays false until `OnboardInteractionMonitor` completes its first check.
        var isOpen = false
        /// Bumped whenever `isOpen` changes so frames encoded across a close+reopen transition are dropped.
        var gateEpoch: UInt64 = 0
        /// Backpressure gate checked before decoding/encoding pixels.
        var acceptingFrames = true
        /// What is captured, in screen points, and how many frame pixels a point is.
        var contentRect = CGRect.zero
        var scale = 1.0
        var bundleIDs: Set<String> = []
    }

    private let state = Mutex(State())
    private let queue = DispatchQueue(label: "org.fatfish.onboard.screen", qos: .userInitiated)
    private let onFrame: @Sendable (Frame) -> Void
    private let onEnd: @Sendable () -> Void

    /// `onFrame` is called on the capture's own queue. `onEnd` is called when the stream stops by
    /// itself, as when the person ends sharing from the menu bar.
    public init(onFrame: @escaping @Sendable (Frame) -> Void, onEnd: @escaping @Sendable () -> Void) {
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

    /// The apps whose windows are in the frame.
    public var sharedBundleIDs: Set<String> { state.withLock { $0.bundleIDs } }

    /// The shared window's screen rect in top-left global points, when known.
    public var sharedContentRect: CGRect { state.withLock { $0.contentRect } }

    /// Where a point on the screen falls in the frames being sent, or nil outside what is shared.
    public func framePoint(forScreenPoint point: CGPoint) -> (x: Int, y: Int)? {
        let (rect, scale) = state.withLock { ($0.contentRect, $0.scale) }
        guard rect.contains(point) else { return nil }
        return (Int((point.x - rect.minX) * scale), Int((point.y - rect.minY) * scale))
    }

    /// One click: the front window of the app `pid`, and only that window. Screen Recording is
    /// read without prompting. Checks Accessibility focus and browser window titles first so
    /// excluded/private/password-focused windows are refused even if Screen Recording is off.
    public func shareFrontWindow(of app: AppIdentity, pid: pid_t) async -> Result<Void, Refusal> {
        let precheck = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: OnboardInteractionMonitor.evaluateFocus(app: app, pid: pid))
            }
        }
        guard precheck.isOpen else {
            return .failure(.notShareable(app: app.name))
        }
        guard CGPreflightScreenCaptureAccess() else { return .failure(.screenRecordingMissing) }
        return await withCheckedContinuation { continuation in
            SCShareableContent.getExcludingDesktopWindows(true, onScreenWindowsOnly: true) { [self] content, _ in
                guard let window = content?.windows.first(where: { $0.owningApplication?.processID == pid && $0.windowLayer == 0 }) else {
                    continuation.resume(returning: .failure(.failed))
                    return
                }
                guard ShareGate(app: app, windowTitle: window.title, secureFieldFocused: false).isOpen else {
                    continuation.resume(returning: .failure(.notShareable(app: app.name)))
                    return
                }
                begin(SCContentFilter(desktopIndependentWindow: window), apps: [app.bundleID].compactMap { $0 }) { continuation.resume(returning: $0) }
            }
        }
    }

    /// The system's picker, for this capture only: the person chooses the apps there, and nothing
    /// is captured before they do. `excluding` are bundle ids the picker does not offer.
    @MainActor
    public func chooseApps(excluding bundleIDs: [String]) async -> Result<Void, Refusal> {
        await withCheckedContinuation { continuation in
            let alreadyPicking = state.withLock { state in
                defer { if state.picking == nil { state.picking = continuation } }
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

    public func stop() {
        let (stream, picking) = state.withLock { state -> (SCStream?, CheckedContinuation<Result<Void, Refusal>, Never>?) in
            let s = state.stream
            let p = state.picking
            state.streamGeneration &+= 1
            state.stream = nil
            state.picking = nil
            state.isOpen = false
            state.gateEpoch &+= 1
            state.bundleIDs = []
            return (s, p)
        }
        if let stream {
            try? stream.removeStreamOutput(self, type: .screen)
            stream.stopCapture(completionHandler: nil)
        }
        close(.shared)
        picking?.resume(returning: .failure(.cancelled))
    }

    private func begin(_ filter: SCContentFilter, apps: [String], done: @escaping @Sendable (Result<Void, Refusal>) -> Void) {
        let scale = Double(filter.pointPixelScale)
        let rect = filter.contentRect
        let size = OnboardFrameEncoder.fittedSize(width: Int(rect.width * scale), height: Int(rect.height * scale))
        let configuration = SCStreamConfiguration()
        // The compositor scales to the size sent, so a full-size frame is never held here.
        configuration.width = size.width
        configuration.height = size.height
        configuration.scalesToFit = true
        configuration.pixelFormat = kCVPixelFormatType_32BGRA
        configuration.minimumFrameInterval = CMTime(value: 1, timescale: 2)
        configuration.queueDepth = 3
        configuration.showsCursor = true
        configuration.showMouseClicks = true
        configuration.capturesAudio = false
        let stream = SCStream(filter: filter, configuration: configuration, delegate: self)
        do {
            try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: queue)
        } catch {
            close(.shared)
            done(.failure(.failed))
            return
        }
        let (replaced, gen) = state.withLock { state -> (SCStream?, UInt64) in
            let old = state.stream
            state.streamGeneration &+= 1
            state.stream = stream
            state.contentRect = rect
            state.scale = rect.width > 0 ? Double(size.width) / rect.width : 1
            state.bundleIDs = Set(apps)
            return (old, state.streamGeneration)
        }
        if let replaced {
            try? replaced.removeStreamOutput(self, type: .screen)
            replaced.stopCapture(completionHandler: nil)
        }
        let streamBox = StreamBox(stream)
        stream.startCapture { [self, streamBox] error in
            let stillActive = state.withLock { state -> Bool in
                let active = state.stream === streamBox.stream && state.streamGeneration == gen
                if error != nil || !active {
                    if state.streamGeneration == gen {
                        state.stream = nil
                        state.bundleIDs = []
                    }
                    return false
                }
                return true
            }
            if error != nil || !stillActive {
                try? streamBox.stream.removeStreamOutput(self, type: .screen)
                if error == nil {
                    // stop() raced in-flight startCapture: stop the now-started stream so it cannot orphan.
                    streamBox.stream.stopCapture(completionHandler: nil)
                }
                close(.shared)
                done(.failure(error != nil ? .failed : .cancelled))
            } else {
                done(.success(()))
            }
        }
    }

    // MARK: SCStreamOutput

    public func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        autoreleasepool {
            guard type == .screen,
                let captureEpoch = beginCaptureGateEpoch(),
                let attachments = (CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]])?.first,
                (attachments[.status] as? Int).flatMap(SCFrameStatus.init) == .complete,
                let pixels = CMSampleBufferGetImageBuffer(sampleBuffer)
            else { return }
            // Stamp capture time BEFORE PNG encoding so a frame captured near a taint window
            // can never drift outside the taint interval during encoding.
            let capturedAtMs = Int64(Date.now.timeIntervalSince1970 * 1000)
            var image: CGImage?
            VTCreateCGImageFromCVPixelBuffer(pixels, options: nil, imageOut: &image)
            guard let image, let encoded = OnboardFrameEncoder.png(image) else { return }
            if let screenRectDict = attachments[.screenRect] as? NSDictionary,
                let updatedRect = CGRect(dictionaryRepresentation: screenRectDict),
                updatedRect.width > 0, updatedRect.height > 0
            {
                state.withLock { state in
                    state.contentRect = updatedRect
                    state.scale = Double(encoded.width) / updatedRect.width
                }
            }
            let dirty = (attachments[.dirtyRects] as? [NSDictionary])?
                .compactMap { CGRect(dictionaryRepresentation: $0) }
                .reduce(CGRect.null) { $0.union($1) }
            let rect = dirty.flatMap {
                $0.isNull || $0.isEmpty ? nil : OnboardWireMessage.Rect(x: Int($0.minX), y: Int($0.minY), width: Int($0.width), height: Int($0.height))
            }
            // The gate must have remained continuously open across the entire encode.
            guard isCaptureGateEpochStillOpen(captureEpoch) else { return }
            onFrame(Frame(tsMs: capturedAtMs, png: encoded.data, dirtyRect: rect))
        }
    }

    // MARK: SCStreamDelegate

    public func stream(_ stream: SCStream, didStopWithError error: any Error) {
        try? stream.removeStreamOutput(self, type: .screen)
        state.withLock {
            if $0.stream === stream { $0.stream = nil }
            $0.isOpen = false
            $0.gateEpoch &+= 1
        }
        close(.shared)
        onEnd()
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
        close(.shared)
        picked(.failure(.failed))
    }

    private func close(_ picker: SCContentSharingPicker) {
        picker.isActive = false
        picker.remove(self)
    }

    private func picked(_ result: Result<Void, Refusal>) {
        let waiting = state.withLock { state in
            defer { state.picking = nil }
            return state.picking
        }
        waiting?.resume(returning: result)
    }
}
