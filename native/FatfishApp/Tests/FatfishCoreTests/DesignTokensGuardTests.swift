import FatfishCore
import Foundation
import Testing

/// Mechanically enforces `DesignTokens.swift` and `Palette.swift` across the native macOS app:
/// - No raw RGB / sRGB / HSB color literals outside token definitions and synthetic snapshot plates.
/// - No hardcoded chromatic SwiftUI system colors in app views.
/// - No raw `Font.system(...)` / `.font(.system(...))` outside `DesignTokens.swift` and `MiniWindow.swift`.
/// - Crimson (`danger`) is used only for the irreversible forget control.
/// - Both palettes, and their Increase Contrast variants, meet WCAG 2.1 AA contrast floors.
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
            "native/FatfishApp/App/LiquidGlassMenu.swift",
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

    /// WCAG 2.1 relative luminance of an sRGB colour.
    private static func luminance(_ rgb: RGB) -> Double {
        func linear(_ c: Double) -> Double { c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4) }
        return 0.2126 * linear(rgb.red) + 0.7152 * linear(rgb.green) + 0.0722 * linear(rgb.blue)
    }

    private static func contrast(_ a: RGB, _ b: RGB) -> Double {
        let (la, lb) = (luminance(a), luminance(b))
        return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)
    }

    @Test("AppPalette dark and light meet WCAG 2.1 AA contrast floors")
    func paletteMeetsWCAGContrastFloors() {
        let white = RGB(0xFFFFFF)
        let schemes: [(String, AppPalette)] = [
            ("dark", .dark), ("light", .light),
            ("dark+contrast", AppPalette.dark.increasedContrast), ("light+contrast", AppPalette.light.increasedContrast),
        ]
        var failures: [String] = []
        func check(_ scheme: String, _ name: String, _ a: RGB, _ b: RGB, _ floor: Double) {
            let ratio = Self.contrast(a, b)
            if ratio < floor { failures.append("\(scheme): \(name) is \(String(format: "%.2f", ratio)):1, needs \(floor):1") }
        }
        for (scheme, p) in schemes {
            let grounds: [(String, RGB)] = [
                ("canvas", p.canvas), ("surface", p.surface), ("panel", p.panel), ("elevated", p.elevated), ("selection", p.selection),
            ]
            let indicatorGrounds: [(String, RGB)] = [("canvas", p.canvas), ("surface", p.surface), ("selection", p.selection)]
            for (text, ink) in [("ink", p.ink), ("ink2", p.ink2), ("ink3", p.ink3)] {
                for (ground, color) in grounds { check(scheme, "\(text) on \(ground)", ink, color, 4.5) }
            }
            for (mark, color) in [("icon", p.icon), ("live", p.live), ("attention", p.attention)] {
                for (ground, base) in indicatorGrounds { check(scheme, "\(mark) on \(ground)", color, base, 3.0) }
            }
            check(scheme, "onControl on control", p.onControl, p.control, 7.0)
            check(scheme, "white on danger", white, p.danger, 4.5)
            check(scheme, "danger on canvas", p.danger, p.canvas, 3.0)
            check(scheme, "trackOff on surface", p.trackOff, p.surface, 3.0)
            check(scheme, "white knob on trackOff", white, p.trackOff, 3.0)
            check(scheme, "ink2 selection bar on selection", p.ink2, p.selection, 4.5)
        }
        #expect(AppPalette.attention(dark: true) == AppPalette.dark.attention)
        #expect(AppPalette.attention(dark: false) == AppPalette.light.attention)
        #expect(failures.isEmpty, "WCAG contrast failures:\n\(failures.joined(separator: "\n"))")
    }

    @Test("Zero borders-in-borders: strokeBorder is restricted to sanctioned outer, picture, and focus rims")
    func strokeBorderRestrictedToSanctionedSites() throws {
        let allowStrokeBorder: Set<String> = [
            "native/FatfishApp/App/DesignTokens.swift",
            "native/FatfishApp/App/ReadingColumnView.swift",
            "native/FatfishApp/App/Onboard/OnboardView.swift",
            "native/FatfishApp/App/Onboard/DreamyOrb.swift",
            "native/FatfishApp/App/QuickNoteView.swift",
            "native/FatfishApp/App/SettingsSheetView.swift",
            "native/FatfishApp/App/Snapshot.swift",
            "native/FatfishApp/App/QACapture.swift",
            "native/FatfishApp/App/Onboard/OnboardPlates.swift",
            "native/FatfishApp/App/MiniWindow.swift",
        ]
        let files = try Self.swiftFiles(under: "native/FatfishApp/App")
        var violations: [String] = []
        for (rel, text) in files where !allowStrokeBorder.contains(rel) {
            for (idx, rawLine) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                let code = Self.stripLineComment(String(rawLine))
                if code.contains("strokeBorder") {
                    violations.append("\(rel):\(idx + 1): disallowed strokeBorder: \(code.trimmingCharacters(in: .whitespaces))")
                }
            }
        }
        #expect(violations.isEmpty, "Nested-border guard violations:\n\(violations.joined(separator: "\n"))")
    }

    @Test("Divider-free layout: no RowDivider, SwiftUI Divider(), or structural hairline divider bars")
    func noDividerLinesInSwiftUIViews() throws {
        // Native NSMenu separator inside CommandMenu("Capture") is a system menu divider.
        let allowMenuDivider: Set<String> = [
            "native/FatfishApp/App/FatfishApp.swift",
        ]
        // MiniWindow draws miniature mockups of third-party apps (Design tool, Browser, Code editor).
        let allowThirdPartyMockups: Set<String> = [
            "native/FatfishApp/App/MiniWindow.swift",
        ]
        let rowDividerPattern = #"\bRowDivider\b"#
        let swiftUIDividerPattern = #"\bDivider\s*\("#
        let hairlineFramePattern =
            #"\.frame\s*\([^)]*\b(?:width|height)\s*:\s*(?:Metric\.hairline\b|hairline\b|0\.5\b|1(?:\.0)?\b)"#
        let rectDividerPattern =
            #"\bRectangle\s*\(\s*\)(?:\s*\.[a-zA-Z0-9_]+\([^)]*\))*\s*\.frame\s*\(\s*(?:width|height)\s*:[^,)]*\)"#
        let lineColorFramePattern = #"\.line\.color\s*\.\s*frame\s*\("#

        let files = try Self.swiftFiles(under: "native/FatfishApp/App")
        var violations: [String] = []

        for (rel, text) in files where !allowThirdPartyMockups.contains(rel) {
            var codeLines: [String] = []
            for (idx, rawLine) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                let code = Self.stripLineComment(String(rawLine))
                codeLines.append(code)
                let trimmed = code.trimmingCharacters(in: .whitespaces)
                if try Self.matches(rowDividerPattern, in: code) {
                    violations.append("\(rel):\(idx + 1): disallowed RowDivider: \(trimmed)")
                }
                if !allowMenuDivider.contains(rel), try Self.matches(swiftUIDividerPattern, in: code) {
                    violations.append("\(rel):\(idx + 1): disallowed SwiftUI Divider(): \(trimmed)")
                }
                if try Self.matches(hairlineFramePattern, in: code) {
                    violations.append("\(rel):\(idx + 1): disallowed hairline divider frame: \(trimmed)")
                }
            }
            let strippedFile = codeLines.joined(separator: "\n")
            if try Self.matches(rectDividerPattern, in: strippedFile) {
                violations.append("\(rel): disallowed single-axis Rectangle divider")
            }
            if try Self.matches(lineColorFramePattern, in: strippedFile) {
                violations.append("\(rel): disallowed palette.line.color divider frame")
            }
        }
        #expect(violations.isEmpty, "Divider-free layout guard violations:\n\(violations.joined(separator: "\n"))")
    }
}
