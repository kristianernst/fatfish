import CoreGraphics
import ScreenCaptureKit
import Synchronization

/// What this process may do with the screen, read without prompting and without presenting anything.
public struct ScreenCaptureStatus: Codable, Equatable, Sendable {
    /// `CGPreflightScreenCaptureAccess()`: the Screen Recording grant of the responsible process.
    public let screenRecordingGranted: Bool
    /// `SCContentSharingPicker.shared.isAvailable` (macOS 27).
    public let pickerAvailable: Bool
    /// `SCContentSharingPicker.shared.isActive`.
    public let pickerActive: Bool

    public static func read() -> ScreenCaptureStatus {
        let picker = SCContentSharingPicker.shared
        let available = if #available(macOS 27.0, *) { picker.isAvailable } else { true }
        return ScreenCaptureStatus(
            screenRecordingGranted: CGPreflightScreenCaptureAccess(), pickerAvailable: available, pickerActive: picker.isActive)
    }
}

public enum Appshot {
    /// A still of one of this process's own windows, as the window server composites it, or nil when
    /// the process has no such window. `currentProcess` lists only what the process may capture
    /// "without user consent via TCC", so no other app's window can be reached from here.
    public static func ownWindow(_ id: CGWindowID) async throws -> CGImage? {
        let content = try await SCShareableContent.currentProcess
        guard let window = content.windows.first(where: { $0.windowID == id }) else { return nil }
        let filter = SCContentFilter(desktopIndependentWindow: window)
        return try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: still(of: filter))
    }

    /// One frame at the content's own pixel size, without the pointer or the window's shadow.
    static func still(of filter: SCContentFilter) -> SCStreamConfiguration {
        let configuration = SCStreamConfiguration()
        let scale = CGFloat(filter.pointPixelScale)
        configuration.width = Int(filter.contentRect.width * scale)
        configuration.height = Int(filter.contentRect.height * scale)
        configuration.showsCursor = false
        configuration.ignoreShadowsSingleWindow = true
        return configuration
    }
}

/// The system's own window picker, then one still of what the person picked. The person chooses the
/// window in system UI each time; nothing is listed, and nothing is captured before they choose.
public final class WindowPicker: NSObject, SCContentSharingPickerObserver, Sendable {
    private let waiting = Mutex<CheckedContinuation<CGImage?, any Error>?>(nil)

    /// Presents the picker. Returns nil when the person cancels.
    public func pickAndCapture() async throws -> CGImage? {
        let picker = SCContentSharingPicker.shared
        var configuration = SCContentSharingPickerConfiguration()
        configuration.allowedPickerModes = .singleWindow
        configuration.allowsChangingSelectedContent = false
        picker.defaultConfiguration = configuration
        picker.add(self)
        picker.isActive = true
        defer {
            picker.isActive = false
            picker.remove(self)
        }
        return try await withCheckedThrowingContinuation { continuation in
            waiting.withLock { $0 = continuation }
            picker.present(using: .window)
        }
    }

    private func finish(_ result: Result<CGImage?, any Error>) {
        waiting.withLock { continuation in
            continuation?.resume(with: result)
            continuation = nil
        }
    }

    // The filter is not Sendable, so the still is taken here, where the picker handed it over.
    public func contentSharingPicker(_ picker: SCContentSharingPicker, didUpdateWith filter: SCContentFilter, for stream: SCStream?) {
        SCScreenshotManager.captureImage(contentFilter: filter, configuration: Appshot.still(of: filter)) { [self] image, error in
            finish(error.map(Result.failure) ?? .success(image))
        }
    }

    public func contentSharingPicker(_ picker: SCContentSharingPicker, didCancelFor stream: SCStream?) {
        finish(.success(nil))
    }

    public func contentSharingPickerStartDidFailWithError(_ error: any Error) {
        finish(.failure(error))
    }
}
