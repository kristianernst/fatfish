import AppKit
import CaptureSpike

/// The two FAT-28 spike entry points (SPIKE.md). Neither stores a pixel.
enum SpikeProbe {
    private struct Report: Encodable {
        let bundleIdentifier: String?
        let executable: String
        let status: ScreenCaptureStatus
    }

    /// --spike-report <file>: what this process may capture, as JSON. Reads only; prompts for nothing.
    static func writeReport(to file: URL) -> Int32 {
        let report = Report(
            bundleIdentifier: Bundle.main.bundleIdentifier, executable: Bundle.main.executablePath ?? CommandLine.arguments[0],
            status: .read())
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        guard let json = try? encoder.encode(report), (try? json.write(to: file)) != nil else { return 1 }
        return 0
    }

    /// --spike-pick: for a person at the keyboard. Presents the system window picker, takes one still of
    /// what they pick, prints its size and the Screen Recording grant before and after, and drops the
    /// image. Gives up after a minute so a script that runs it by mistake cannot hang.
    static func pick() -> Never {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        let before = ScreenCaptureStatus.read()
        Task {
            do {
                let image = try await WindowPicker().pickAndCapture()
                print(image.map { "Picked: one still, \($0.width)x\($0.height) px, not stored" } ?? "Cancelled")
            } catch {
                print("Picker failed: \(error)")
            }
            print("Screen Recording granted before: \(before.screenRecordingGranted), after: \(ScreenCaptureStatus.read().screenRecordingGranted)")
            exit(0)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 60) {
            print("No window picked in 60 s")
            exit(3)
        }
        app.run()
        exit(0)
    }
}
