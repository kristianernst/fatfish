import AppKit
import Foundation

/// Safe modal-sheet dismissal and detached app relaunch helpers.
///
/// AppKit refuses `kAEQuitApplication` (including System Settings' "Quit & Reopen" after granting
/// Screen Recording) and plays `NSBeep()` whenever a document-modal sheet is attached to a window.
/// Dismissing non-blocking sheets before calling `NSApp.terminate(_:)` lets Quit & Reopen and
/// in-app Update & Relaunch exit cleanly without hanging or beeping.
@MainActor
public enum RelaunchHelper {
    /// Ends every sheet attached to `windows` so AppKit will not block termination with a beep.
    @discardableResult
    public static func dismissModalSheets(in windows: [NSWindow]) -> Int {
        var dismissed = 0
        for window in windows {
            for sheet in window.sheets {
                window.endSheet(sheet)
                sheet.orderOut(nil)
                dismissed += 1
            }
        }
        return dismissed
    }

    /// Spawns a detached shell helper that waits for `waitForPID` to exit (up to 15 s) and then
    /// opens `appURL` via `/usr/bin/open -n --`. Arguments are passed positionally (`$1`, `$2`),
    /// never interpolated into shell syntax, and the helper runs with a minimal sanitized environment.
    public static func spawnRelaunchAfterExit(
        appURL: URL,
        waitForPID: Int32 = ProcessInfo.processInfo.processIdentifier
    ) throws {
        guard appURL.isFileURL,
            appURL.pathExtension.lowercased() == "app",
            !appURL.path.contains("\0")
        else {
            throw CocoaError(.fileNoSuchFile)
        }
        let script = """
        pid="$1"
        app="$2"
        i=0
        while /bin/kill -0 "$pid" 2>/dev/null && [ "$i" -lt 150 ]; do
          /bin/sleep 0.1
          i=$((i + 1))
        done
        /bin/sleep 0.3
        /usr/bin/open -- "$app"
        """
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-c", script, "fatfish-relaunch", String(waitForPID), appURL.path]
        process.environment = ["PATH": "/usr/bin:/bin"]
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
    }
}
