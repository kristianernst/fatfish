import Foundation
import Testing

/// Mechanically enforces `DesignTokens.swift` and `Palette.swift` across the native macOS app:
/// - No raw RGB / sRGB / HSB color literals outside token definitions and synthetic snapshot plates.
/// - No hardcoded chromatic SwiftUI system colors in app views.
/// - No raw `Font.system(...)` / `.font(.system(...))` outside `DesignTokens.swift` and `MiniWindow.swift`.
/// - Crimson (`danger`) is used only for the irreversible forget control.
@Suite("DesignTokensGuardTests")
struct DesignTokensGuardTests {
    private static func repoRoot() -> URL {
        // .../native/FatfishApp/Tests/FatfishCoreTests/DesignTokensGuardTests.swift -> repo root
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
    }

    private static func swiftFiles(under relativeDir: String) throws -> [(path: String, text: String)] {
        let root = repoRoot()
        let dir = root.appendingPathComponent(relativeDir)
        let fm = FileManager.default
        guard let enumerator = fm.enumerator(at: dir, includingPropertiesForKeys: nil) else {
            return []
        }
        var results: [(String, String)] = []
        for case let url as URL in enumerator where url.pathExtension == "swift" {
            let rel = url.path.replacingOccurrences(of: root.path + "/", with: "")
            let text = try String(contentsOf: url, encoding: .utf8)
            results.append((rel, text))
        }
        return results.sorted { $0.0 < $1.0 }
    }

    private static func stripLineComment(_ line: String) -> String {
        guard let range = line.range(of: "//") else { return line }
        return String(line[..<range.lowerBound])
    }

    private static func matches(_ pattern: String, in text: String) throws -> Bool {
        let regex = try NSRegularExpression(pattern: pattern)
        let range = NSRange(text.startIndex..<text.endIndex, in: text)
        return regex.firstMatch(in: text, range: range) != nil
    }

    @Test("App views read color tokens from Palette/DesignTokens, never raw color literals")
    func noRawColorLiteralsOutsideTokensAndPlates() throws {
        let allowRawRGB: Set<String> = [
            "native/FatfishApp/Sources/FatfishCore/Palette.swift",
            "native/FatfishApp/Sources/FatfishCore/Orb.swift",
            "native/FatfishApp/App/DesignTokens.swift",
            "native/FatfishApp/Sources/FatfishAppKit/StatusBarController.swift",
            "native/FatfishApp/App/MiniWindow.swift",
            "native/FatfishApp/App/Snapshot.swift",
            "native/FatfishApp/App/Onboard/OnboardPlates.swift",
        ]
        let rawColorPattern =
            #"(?:\bRGB\(|\bColor\(\s*(?:\.sRGB|red:|hue:)|\bNSColor\(\s*(?:srgbRed:|red:|calibratedRed:))"#
        let chromaticSystemColorPattern =
            #"(?:\bColor|\.)\s*(?:red|green|blue|orange|yellow|purple|pink|mint|teal|cyan|indigo)\b"#

        let files = try Self.swiftFiles(under: "native/FatfishApp/App")
            + Self.swiftFiles(under: "native/FatfishApp/Sources")
        var violations: [String] = []

        for (rel, text) in files {
            for (idx, rawLine) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                let code = Self.stripLineComment(String(rawLine))
                if !allowRawRGB.contains(rel), try Self.matches(rawColorPattern, in: code) {
                    violations.append("\(rel):\(idx + 1): raw color literal outside token definitions: \(code.trimmingCharacters(in: .whitespaces))")
                }
                if rel.hasPrefix("native/FatfishApp/App/"),
                   rel != "native/FatfishApp/App/MiniWindow.swift",
                   try Self.matches(chromaticSystemColorPattern, in: code)
                {
                    violations.append("\(rel):\(idx + 1): hardcoded chromatic system color: \(code.trimmingCharacters(in: .whitespaces))")
                }
            }
        }
        #expect(violations.isEmpty, "Design token color violations:\n\(violations.joined(separator: "\n"))")
    }

    @Test("App views use Font tokens from DesignTokens.swift instead of raw Font.system calls")
    func noRawSystemFontsOutsideDesignTokens() throws {
        let allowSystemFont: Set<String> = [
            "native/FatfishApp/App/DesignTokens.swift",
            "native/FatfishApp/App/MiniWindow.swift",
        ]
        let fontPattern = #"(?:\.font\(\s*\.system\(|Font\.system\()"#
        let files = try Self.swiftFiles(under: "native/FatfishApp/App")
        var violations: [String] = []

        for (rel, text) in files where !allowSystemFont.contains(rel) {
            for (idx, rawLine) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                let code = Self.stripLineComment(String(rawLine))
                if try Self.matches(fontPattern, in: code) {
                    violations.append("\(rel):\(idx + 1): raw Font.system outside DesignTokens.swift: \(code.trimmingCharacters(in: .whitespaces))")
                }
            }
        }
        #expect(violations.isEmpty, "Design token typography violations:\n\(violations.joined(separator: "\n"))")
    }

    @Test("Crimson (.danger) token is restricted to irreversible forget controls")
    func crimsonDangerOnlyInForgetControls() throws {
        let allowDanger: Set<String> = [
            "native/FatfishApp/Sources/FatfishCore/Palette.swift",
            "native/FatfishApp/App/Controls.swift",
            "native/FatfishApp/App/SettingsSheetView.swift",
        ]
        let files = try Self.swiftFiles(under: "native/FatfishApp/App")
            + Self.swiftFiles(under: "native/FatfishApp/Sources")
        var violations: [String] = []

        for (rel, text) in files where !allowDanger.contains(rel) {
            for (idx, rawLine) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                let code = Self.stripLineComment(String(rawLine))
                if try Self.matches(#"\.danger\b"#, in: code) {
                    violations.append("\(rel):\(idx + 1): .danger token used outside irreversible forget control")
                }
            }
        }
        #expect(violations.isEmpty, "Crimson danger violations:\n\(violations.joined(separator: "\n"))")
    }
}
