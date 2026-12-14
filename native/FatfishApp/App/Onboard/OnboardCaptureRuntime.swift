import FatfishAppKit
import FatfishCore
import FatfishOnboard
import Foundation

/// Only a single recording owns these pixels. All queue mutations happen on the main actor.
final class OnboardCaptureRuntime {
    var finishing = false
    struct HeldPostClickFrame {
        var tsMs: Int64
        var png: Data
        var dirtyRect: OnboardWireMessage.Rect?
        var app: String
        var bundle: String
        var windowTitle: String
        var geometry: OnboardFrameGeometry?
        var signature: OnboardFrameSignature?
        var bitmap: RedactedBitmap?
    }

    struct QueuedOCRJob {
        var frame: OnboardWireMessage.Frame
        var bitmap: RedactedBitmap?
        var signature: OnboardFrameSignature?
        var isClickRelated: Bool
        var addToFilmstrip: Bool
        var generation: UInt64
    }

    struct PendingReadyFrame: Sendable {
        var frame: OnboardWireMessage.Frame
        var isKeyframe: Bool
        var addToFilmstrip: Bool
        var signature: OnboardFrameSignature?
        var isClickRelated: Bool
        var generation: UInt64
    }

    var coordinator = OnboardInteractionCoordinator()
    var preClickPNG: Data?
    var heldPostClick: HeldPostClickFrame?
    var ocrQueue = OnboardKeyframeQueue<QueuedOCRJob>(capacity: OnboardInteractionCoordinator.maxQueuedOCRJobs)
    var ocrTask: Task<Void, Never>?
    var activeOCRJobID: UInt64 = 0
    var activeOCRFrameTsMs: Int64?
    var delivery = OnboardKeyframeQueue<PendingReadyFrame>(capacity: 3)
    var privacyCheck: Task<Void, Never>?
    var privacyInterval = OnboardPrivacyInterval()
    var speechDraft = OnboardSpeechDraft()
    var releaseSpeechTask: Task<Void, Never>?
    var clickSettleTask: Task<Void, Never>?
    var stillFrameTask: Task<Void, Never>?
    var lastSharedWindowTitle = ""

    var hasUndeliveredKeyframes: Bool {
        ocrTask != nil || !ocrQueue.isEmpty || !delivery.isEmpty
    }

    func setPreClickPNG(_ png: Data) {
        clearPreClick()
        preClickPNG = png
    }

    func clearPreClick() {
        if var old = preClickPNG {
            preClickPNG = nil
            OnboardModel.scrubLocalData(&old)
        }
    }

    func setHeldPostClick(_ candidate: HeldPostClickFrame) {
        clearHeldPostClick()
        heldPostClick = candidate
    }

    func takeHeldPostClick() -> HeldPostClickFrame? {
        let taken = heldPostClick
        heldPostClick = nil
        return taken
    }

    func clearHeldPostClick() {
        if var old = heldPostClick {
            heldPostClick = nil
            old.bitmap?.scrub()
            OnboardModel.scrubLocalData(&old.png)
        }
    }

    func enqueueOCR(_ job: QueuedOCRJob) {
        if var evicted = ocrQueue.enqueue(job, click: job.isClickRelated) {
            coordinator.noteOCRDropped(tsMs: evicted.frame.tsMs)
            evicted.bitmap?.scrub()
            OnboardModel.scrubLocalData(&evicted.frame.png)
        }
    }

    func drop(_ ready: inout PendingReadyFrame) {
        coordinator.noteOCRDropped(tsMs: ready.frame.tsMs)
        OnboardModel.scrubLocalData(&ready.frame.png)
    }

    func clearQueues() {
        privacyCheck?.cancel()
        privacyCheck = nil
        while var job = ocrQueue.dequeue() {
            coordinator.noteOCRDropped(tsMs: job.frame.tsMs)
            job.bitmap?.scrub()
            OnboardModel.scrubLocalData(&job.frame.png)
        }
        while var queued = delivery.dequeue() { drop(&queued) }
    }

    func cancelTimers() {
        releaseSpeechTask?.cancel()
        releaseSpeechTask = nil
        clickSettleTask?.cancel()
        clickSettleTask = nil
        stillFrameTask?.cancel()
        stillFrameTask = nil
    }

    func cancelOCRWorker() {
        activeOCRJobID &+= 1
        if let activeTs = activeOCRFrameTsMs {
            coordinator.noteOCRDropped(tsMs: activeTs)
            activeOCRFrameTsMs = nil
        }
        ocrTask?.cancel()
        ocrTask = nil
    }

    func purgeForHardGateClose(atMs nowMs: Int64) {
        cancelTimers()
        cancelOCRWorker()
        clearQueues()
        clearHeldPostClick()
        clearPreClick()
        coordinator.noteGateBlockedOrPaused(atMs: nowMs)
    }

    func resetAll() {
        purgeForHardGateClose(atMs: 0)
        speechDraft = OnboardSpeechDraft()
        finishing = false
        privacyInterval.resolve()
        coordinator.reset()
        lastSharedWindowTitle = ""
    }
}
