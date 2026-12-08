import Foundation

/// Modifier keys supported by standard global hotkey combinations (`⌃`, `⌥`, `⇧`, `⌘`).
public struct ShortcutModifiers: OptionSet, Codable, Hashable, Sendable {
    public let rawValue: UInt32

    public init(rawValue: UInt32) {
        self.rawValue = rawValue
    }

    public static let control = ShortcutModifiers(rawValue: 1 << 0)
    public static let option = ShortcutModifiers(rawValue: 1 << 1)
    public static let shift = ShortcutModifiers(rawValue: 1 << 2)
    public static let command = ShortcutModifiers(rawValue: 1 << 3)

    public static let allSupported: ShortcutModifiers = [.control, .option, .shift, .command]

    /// True when at least one primary chord modifier (`⌃`, `⌥`, or `⌘`) is present.
    /// Rejects bare keys and Shift-only combos so global hotkeys never swallow normal typing.
    public var hasPrimaryModifier: Bool {
        !intersection([.control, .option, .command]).isEmpty
    }

    /// Standard macOS modifier glyph order (`⌃⌥⇧⌘`).
    public var displaySymbols: String {
        var out = ""
        if contains(.control) { out.append("⌃") }
        if contains(.option) { out.append("⌥") }
        if contains(.shift) { out.append("⇧") }
        if contains(.command) { out.append("⌘") }
        return out
    }

    /// Spoken modifier names for VoiceOver.
    public var accessibilityWords: [String] {
        var words: [String] = []
        if contains(.control) { words.append("Control") }
        if contains(.option) { words.append("Option") }
        if contains(.shift) { words.append("Shift") }
        if contains(.command) { words.append("Command") }
        return words
    }
}

/// A customizable global shortcut binding: either the simultaneous `Left ⌥ + Right ⌥` chord or
/// a standard modifier+key combination (`⌃⌥⌘O`, `⌃⌥⌘F`, etc.).
public enum ShortcutBinding: Codable, Equatable, Hashable, Sendable {
    /// Simultaneous Left Option + Right Option chord (monitored via `.flagsChanged` only).
    case bothOptions
    /// Standard modifier+key combo registered with Carbon `RegisterEventHotKey`.
    case keyCombo(keyCode: UInt32, modifiers: ShortcutModifiers)

    // macOS HIToolbox ANSI virtual key codes (Foundation-only; verified against Carbon in FatfishAppKitTests).
    public static let keyCodeA: UInt32 = 0x00
    public static let keyCodeS: UInt32 = 0x01
    public static let keyCodeD: UInt32 = 0x02
    public static let keyCodeF: UInt32 = 0x03
    public static let keyCodeH: UInt32 = 0x04
    public static let keyCodeG: UInt32 = 0x05
    public static let keyCodeZ: UInt32 = 0x06
    public static let keyCodeX: UInt32 = 0x07
    public static let keyCodeC: UInt32 = 0x08
    public static let keyCodeV: UInt32 = 0x09
    public static let keyCodeB: UInt32 = 0x0B
    public static let keyCodeQ: UInt32 = 0x0C
    public static let keyCodeW: UInt32 = 0x0D
    public static let keyCodeE: UInt32 = 0x0E
    public static let keyCodeR: UInt32 = 0x0F
    public static let keyCodeY: UInt32 = 0x10
    public static let keyCodeT: UInt32 = 0x11
    public static let keyCode1: UInt32 = 0x12
    public static let keyCode2: UInt32 = 0x13
    public static let keyCode3: UInt32 = 0x14
    public static let keyCode4: UInt32 = 0x15
    public static let keyCode6: UInt32 = 0x16
    public static let keyCode5: UInt32 = 0x17
    public static let keyCodeEqual: UInt32 = 0x18
    public static let keyCode9: UInt32 = 0x19
    public static let keyCode7: UInt32 = 0x1A
    public static let keyCodeMinus: UInt32 = 0x1B
    public static let keyCode8: UInt32 = 0x1C
    public static let keyCode0: UInt32 = 0x1D
    public static let keyCodeRightBracket: UInt32 = 0x1E
    public static let keyCodeO: UInt32 = 0x1F
    public static let keyCodeU: UInt32 = 0x20
    public static let keyCodeLeftBracket: UInt32 = 0x21
    public static let keyCodeI: UInt32 = 0x22
    public static let keyCodeP: UInt32 = 0x23
    public static let keyCodeReturn: UInt32 = 0x24
    public static let keyCodeL: UInt32 = 0x25
    public static let keyCodeJ: UInt32 = 0x26
    public static let keyCodeQuote: UInt32 = 0x27
    public static let keyCodeK: UInt32 = 0x28
    public static let keyCodeSemicolon: UInt32 = 0x29
    public static let keyCodeBackslash: UInt32 = 0x2A
    public static let keyCodeComma: UInt32 = 0x2B
    public static let keyCodeSlash: UInt32 = 0x2C
    public static let keyCodeN: UInt32 = 0x2D
    public static let keyCodeM: UInt32 = 0x2E
    public static let keyCodePeriod: UInt32 = 0x2F
    public static let keyCodeTab: UInt32 = 0x30
    public static let keyCodeSpace: UInt32 = 0x31
    public static let keyCodeGrave: UInt32 = 0x32
    public static let keyCodeDelete: UInt32 = 0x33
    public static let keyCodeEscape: UInt32 = 0x35
    public static let keyCodeF5: UInt32 = 0x60
    public static let keyCodeF6: UInt32 = 0x61
    public static let keyCodeF7: UInt32 = 0x62
    public static let keyCodeF3: UInt32 = 0x63
    public static let keyCodeF8: UInt32 = 0x64
    public static let keyCodeF9: UInt32 = 0x65
    public static let keyCodeF11: UInt32 = 0x67
    public static let keyCodeF10: UInt32 = 0x6D
    public static let keyCodeF12: UInt32 = 0x6F
    public static let keyCodeForwardDelete: UInt32 = 0x75
    public static let keyCodeF4: UInt32 = 0x76
    public static let keyCodeF2: UInt32 = 0x78
    public static let keyCodeF1: UInt32 = 0x7A
    public static let keyCodeLeftArrow: UInt32 = 0x7B
    public static let keyCodeRightArrow: UInt32 = 0x7C
    public static let keyCodeDownArrow: UInt32 = 0x7D
    public static let keyCodeUpArrow: UInt32 = 0x7E

    /// Default "Capture front window" shortcut: simultaneous Left ⌥ + Right ⌥ chord.
    public static let defaultCapture: ShortcutBinding = .bothOptions

    /// Default "Explain a task" (`/onboard`) shortcut: `⌃⌥⌘O`.
    public static let defaultOnboard: ShortcutBinding = .keyCombo(
        keyCode: keyCodeO,
        modifiers: [.control, .option, .command]
    )

    /// Classic `⌃⌥⌘F` key combo (available if a user prefers a standard key combo for capture).
    public static let classicCapture: ShortcutBinding = .keyCombo(
        keyCode: keyCodeF,
        modifiers: [.control, .option, .command]
    )

    private struct KeyMeta: Sendable {
        let display: String
        let spoken: String
        let menuEquivalent: String?
    }

    private static let keyTable: [UInt32: KeyMeta] = [
        keyCodeA: KeyMeta(display: "A", spoken: "A", menuEquivalent: "a"),
        keyCodeB: KeyMeta(display: "B", spoken: "B", menuEquivalent: "b"),
        keyCodeC: KeyMeta(display: "C", spoken: "C", menuEquivalent: "c"),
        keyCodeD: KeyMeta(display: "D", spoken: "D", menuEquivalent: "d"),
        keyCodeE: KeyMeta(display: "E", spoken: "E", menuEquivalent: "e"),
        keyCodeF: KeyMeta(display: "F", spoken: "F", menuEquivalent: "f"),
        keyCodeG: KeyMeta(display: "G", spoken: "G", menuEquivalent: "g"),
        keyCodeH: KeyMeta(display: "H", spoken: "H", menuEquivalent: "h"),
        keyCodeI: KeyMeta(display: "I", spoken: "I", menuEquivalent: "i"),
        keyCodeJ: KeyMeta(display: "J", spoken: "J", menuEquivalent: "j"),
        keyCodeK: KeyMeta(display: "K", spoken: "K", menuEquivalent: "k"),
        keyCodeL: KeyMeta(display: "L", spoken: "L", menuEquivalent: "l"),
        keyCodeM: KeyMeta(display: "M", spoken: "M", menuEquivalent: "m"),
        keyCodeN: KeyMeta(display: "N", spoken: "N", menuEquivalent: "n"),
        keyCodeO: KeyMeta(display: "O", spoken: "O", menuEquivalent: "o"),
        keyCodeP: KeyMeta(display: "P", spoken: "P", menuEquivalent: "p"),
        keyCodeQ: KeyMeta(display: "Q", spoken: "Q", menuEquivalent: "q"),
        keyCodeR: KeyMeta(display: "R", spoken: "R", menuEquivalent: "r"),
        keyCodeS: KeyMeta(display: "S", spoken: "S", menuEquivalent: "s"),
        keyCodeT: KeyMeta(display: "T", spoken: "T", menuEquivalent: "t"),
        keyCodeU: KeyMeta(display: "U", spoken: "U", menuEquivalent: "u"),
        keyCodeV: KeyMeta(display: "V", spoken: "V", menuEquivalent: "v"),
        keyCodeW: KeyMeta(display: "W", spoken: "W", menuEquivalent: "w"),
        keyCodeX: KeyMeta(display: "X", spoken: "X", menuEquivalent: "x"),
        keyCodeY: KeyMeta(display: "Y", spoken: "Y", menuEquivalent: "y"),
        keyCodeZ: KeyMeta(display: "Z", spoken: "Z", menuEquivalent: "z"),
        keyCode0: KeyMeta(display: "0", spoken: "0", menuEquivalent: "0"),
        keyCode1: KeyMeta(display: "1", spoken: "1", menuEquivalent: "1"),
        keyCode2: KeyMeta(display: "2", spoken: "2", menuEquivalent: "2"),
        keyCode3: KeyMeta(display: "3", spoken: "3", menuEquivalent: "3"),
        keyCode4: KeyMeta(display: "4", spoken: "4", menuEquivalent: "4"),
        keyCode5: KeyMeta(display: "5", spoken: "5", menuEquivalent: "5"),
        keyCode6: KeyMeta(display: "6", spoken: "6", menuEquivalent: "6"),
        keyCode7: KeyMeta(display: "7", spoken: "7", menuEquivalent: "7"),
        keyCode8: KeyMeta(display: "8", spoken: "8", menuEquivalent: "8"),
        keyCode9: KeyMeta(display: "9", spoken: "9", menuEquivalent: "9"),
        keyCodeMinus: KeyMeta(display: "-", spoken: "Minus", menuEquivalent: "-"),
        keyCodeEqual: KeyMeta(display: "=", spoken: "Equals", menuEquivalent: "="),
        keyCodeLeftBracket: KeyMeta(display: "[", spoken: "Left Bracket", menuEquivalent: "["),
        keyCodeRightBracket: KeyMeta(display: "]", spoken: "Right Bracket", menuEquivalent: "]"),
        keyCodeBackslash: KeyMeta(display: "\\", spoken: "Backslash", menuEquivalent: "\\"),
        keyCodeSemicolon: KeyMeta(display: ";", spoken: "Semicolon", menuEquivalent: ";"),
        keyCodeQuote: KeyMeta(display: "'", spoken: "Quote", menuEquivalent: "'"),
        keyCodeComma: KeyMeta(display: ",", spoken: "Comma", menuEquivalent: ","),
        keyCodePeriod: KeyMeta(display: ".", spoken: "Period", menuEquivalent: "."),
        keyCodeSlash: KeyMeta(display: "/", spoken: "Slash", menuEquivalent: "/"),
        keyCodeGrave: KeyMeta(display: "`", spoken: "Grave", menuEquivalent: "`"),
        keyCodeSpace: KeyMeta(display: "Space", spoken: "Space", menuEquivalent: " "),
        keyCodeReturn: KeyMeta(display: "↩", spoken: "Return", menuEquivalent: "\r"),
        keyCodeTab: KeyMeta(display: "⇥", spoken: "Tab", menuEquivalent: "\t"),
        keyCodeDelete: KeyMeta(display: "⌫", spoken: "Delete", menuEquivalent: "\u{0008}"),
        keyCodeForwardDelete: KeyMeta(display: "⌦", spoken: "Forward Delete", menuEquivalent: "\u{007F}"),
        keyCodeLeftArrow: KeyMeta(display: "←", spoken: "Left Arrow", menuEquivalent: "\u{F702}"),
        keyCodeRightArrow: KeyMeta(display: "→", spoken: "Right Arrow", menuEquivalent: "\u{F703}"),
        keyCodeDownArrow: KeyMeta(display: "↓", spoken: "Down Arrow", menuEquivalent: "\u{F701}"),
        keyCodeUpArrow: KeyMeta(display: "↑", spoken: "Up Arrow", menuEquivalent: "\u{F700}"),
        keyCodeF1: KeyMeta(display: "F1", spoken: "F1", menuEquivalent: "\u{F704}"),
        keyCodeF2: KeyMeta(display: "F2", spoken: "F2", menuEquivalent: "\u{F705}"),
        keyCodeF3: KeyMeta(display: "F3", spoken: "F3", menuEquivalent: "\u{F706}"),
        keyCodeF4: KeyMeta(display: "F4", spoken: "F4", menuEquivalent: "\u{F707}"),
        keyCodeF5: KeyMeta(display: "F5", spoken: "F5", menuEquivalent: "\u{F708}"),
        keyCodeF6: KeyMeta(display: "F6", spoken: "F6", menuEquivalent: "\u{F709}"),
        keyCodeF7: KeyMeta(display: "F7", spoken: "F7", menuEquivalent: "\u{F70A}"),
        keyCodeF8: KeyMeta(display: "F8", spoken: "F8", menuEquivalent: "\u{F70B}"),
        keyCodeF9: KeyMeta(display: "F9", spoken: "F9", menuEquivalent: "\u{F70C}"),
        keyCodeF10: KeyMeta(display: "F10", spoken: "F10", menuEquivalent: "\u{F70D}"),
        keyCodeF11: KeyMeta(display: "F11", spoken: "F11", menuEquivalent: "\u{F70E}"),
        keyCodeF12: KeyMeta(display: "F12", spoken: "F12", menuEquivalent: "\u{F70F}"),
    ]

    /// True when `keyCode` is a supported, bindable non-modifier key.
    public static func isSupportedKeyCode(_ keyCode: UInt32) -> Bool {
        keyTable[keyCode] != nil
    }

    /// Builds a validated `.keyCombo`, rejecting bare keys, shift-only combos, Escape,
    /// modifier-only key codes, and unknown virtual key codes.
    public static func validatedKeyCombo(keyCode: UInt32, modifiers: ShortcutModifiers) -> ShortcutBinding? {
        let clean = modifiers.intersection(.allSupported)
        guard clean.hasPrimaryModifier, isSupportedKeyCode(keyCode) else { return nil }
        return .keyCombo(keyCode: keyCode, modifiers: clean)
    }

    /// True when this binding is safe to register globally.
    public var isValid: Bool {
        switch self {
        case .bothOptions:
            true
        case .keyCombo(let keyCode, let modifiers):
            modifiers.intersection(.allSupported).hasPrimaryModifier && Self.isSupportedKeyCode(keyCode)
        }
    }

    /// Human-readable label shown in Settings, tooltips, and menus.
    public var displayLabel: String {
        switch self {
        case .bothOptions:
            return "Left ⌥ + Right ⌥"
        case .keyCombo(let keyCode, let modifiers):
            let key = Self.keyTable[keyCode]?.display ?? "Key \(keyCode)"
            return "\(modifiers.intersection(.allSupported).displaySymbols)\(key)"
        }
    }

    /// Spoken label for VoiceOver.
    public var accessibilityLabel: String {
        switch self {
        case .bothOptions:
            return "Left Option plus Right Option"
        case .keyCombo(let keyCode, let modifiers):
            let words = modifiers.intersection(.allSupported).accessibilityWords
            let key = Self.keyTable[keyCode]?.spoken ?? "Key \(keyCode)"
            return (words + [key]).joined(separator: " ")
        }
    }

    /// Single-character AppKit `NSMenuItem.keyEquivalent` for `.keyCombo`, or `nil` for `.bothOptions`.
    public var menuKeyEquivalent: String? {
        switch self {
        case .bothOptions: nil
        case .keyCombo(let keyCode, _): Self.keyTable[keyCode]?.menuEquivalent
        }
    }

    // MARK: Codable

    private enum CodingKeys: String, CodingKey {
        case kind, keyCode, modifiers
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "bothOptions":
            self = .bothOptions
        case "keyCombo":
            let keyCode = try container.decode(UInt32.self, forKey: .keyCode)
            let rawModifiers = try container.decode(UInt32.self, forKey: .modifiers)
            let modifiers = ShortcutModifiers(rawValue: rawModifiers).intersection(.allSupported)
            guard modifiers.hasPrimaryModifier, Self.isSupportedKeyCode(keyCode) else {
                throw DecodingError.dataCorruptedError(
                    forKey: .keyCode,
                    in: container,
                    debugDescription: "Shortcut keyCombo must have a primary modifier and supported key code")
            }
            self = .keyCombo(keyCode: keyCode, modifiers: modifiers)
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .kind,
                in: container,
                debugDescription: "Unknown shortcut binding kind: \(kind)")
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .bothOptions:
            try container.encode("bothOptions", forKey: .kind)
        case .keyCombo(let keyCode, let modifiers):
            try container.encode("keyCombo", forKey: .kind)
            try container.encode(keyCode, forKey: .keyCode)
            try container.encode(modifiers.intersection(.allSupported).rawValue, forKey: .modifiers)
        }
    }
}

/// Persists customized shortcuts in `UserDefaults` (never called in synthetic/snapshot/QA mode).
public enum ShortcutPreferencesStore {
    public static let captureKey = "fatfish.shortcuts.capture"
    public static let onboardKey = "fatfish.shortcuts.onboard"

    public static func loadCapture(from defaults: UserDefaults = .standard) -> ShortcutBinding {
        load(forKey: captureKey, default: .defaultCapture, from: defaults)
    }

    public static func loadOnboard(from defaults: UserDefaults = .standard) -> ShortcutBinding {
        load(forKey: onboardKey, default: .defaultOnboard, from: defaults)
    }

    /// Loads both shortcuts, guaranteeing they never collide even if edited externally.
    public static func loadPair(from defaults: UserDefaults = .standard) -> (capture: ShortcutBinding, onboard: ShortcutBinding) {
        let capture = loadCapture(from: defaults)
        let onboard = loadOnboard(from: defaults)
        if capture == onboard {
            if capture != .defaultOnboard {
                return (capture, .defaultOnboard)
            }
            return (.defaultCapture, .defaultOnboard)
        }
        return (capture, onboard)
    }

    public static func saveCapture(_ binding: ShortcutBinding, to defaults: UserDefaults = .standard) {
        save(binding, default: .defaultCapture, forKey: captureKey, to: defaults)
    }

    public static func saveOnboard(_ binding: ShortcutBinding, to defaults: UserDefaults = .standard) {
        save(binding, default: .defaultOnboard, forKey: onboardKey, to: defaults)
    }

    private static func load(forKey key: String, default fallback: ShortcutBinding, from defaults: UserDefaults) -> ShortcutBinding {
        guard let data = defaults.data(forKey: key),
            let decoded = try? JSONDecoder().decode(ShortcutBinding.self, from: data),
            decoded.isValid
        else { return fallback }
        return decoded
    }

    private static func save(_ binding: ShortcutBinding, default fallback: ShortcutBinding, forKey key: String, to defaults: UserDefaults) {
        guard binding.isValid else { return }
        if binding == fallback {
            defaults.removeObject(forKey: key)
        } else if let encoded = try? JSONEncoder().encode(binding) {
            defaults.set(encoded, forKey: key)
        }
    }
}
