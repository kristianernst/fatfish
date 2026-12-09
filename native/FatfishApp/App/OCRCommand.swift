import FatfishAppKit
import Foundation

/// Headless `--ocr-stdin` entrypoint invoked from `FatfishEntrypoint.main()` BEFORE SwiftUI,
/// `NSApplication`, `AppDelegate`, `AppModel`, or `FatfishTransport` ever initialize.
///
/// Never touches `agents.key`, `journal.db`, AppKit windows, or the network.
nonisolated enum OCRCommand {
    /// Default timeout for cold headless `--ocr-stdin` CLI invocations (interactive window
    /// captures in `WindowCaptureBridge` stay capped at `VisionOCR.defaultTimeout` = 400 ms).
    static let defaultTimeout: Duration = .seconds(15)

    /// Parses an optional `--timeout-ms <positive-int>` CLI override (capped at 120 s), falling
    /// back to `defaultTimeout` when absent or invalid.
    static func parseTimeout(
        arguments: [String],
        defaultTimeout: Duration = OCRCommand.defaultTimeout
    ) -> Duration {
        guard let idx = arguments.firstIndex(of: "--timeout-ms"),
            idx + 1 < arguments.count,
            let ms = Int(arguments[idx + 1]),
            ms > 0
        else {
            return defaultTimeout
        }
        return .milliseconds(min(ms, 120_000))
    }

    /// Reads raw PNG bytes from `input` (capped strictly at 16 MiB), validates PNG magic and pixel
    /// bounds, runs strictly on-device Vision OCR (`vn-text/3`), writes one JSON line to `output`,
    /// flushes `stdout`, and scrubs all transient buffers in place.
    static func runFromStdin(
        arguments: [String] = CommandLine.arguments,
        input: FileHandle = .standardInput,
        output: FileHandle = .standardOutput,
        timeout: Duration? = nil
    ) -> Int32 {
        let effectiveTimeout = timeout ?? parseTimeout(arguments: arguments)
        return VisionOCR.runStdin(input: input, output: output, timeout: effectiveTimeout)
    }

    /// Processes an in-memory PNG payload directly, returning the wire `OCRResult` and exit status.
    static func process(
        pngData: Data,
        timeout: Duration = VisionOCR.defaultTimeout
    ) -> VisionOCR.StdinOutcome {
        VisionOCR.processPNGData(pngData, timeout: timeout)
    }
}
