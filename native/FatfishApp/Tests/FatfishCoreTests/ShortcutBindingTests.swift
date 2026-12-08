import Foundation
import Testing

@testable import FatfishCore

@Suite struct ShortcutBindingTests {
    @Test func defaultsMatchExpectedBindingsAndLabels() {
        #expect(ShortcutBinding.defaultCapture == .bothOptions)
        #expect(ShortcutBinding.defaultCapture.displayLabel == "Left ⌥ + Right ⌥")
        #expect(ShortcutBinding.defaultCapture.accessibilityLabel == "Left Option plus Right Option")
        #expect(ShortcutBinding.defaultCapture.menuKeyEquivalent == nil)
        #expect(ShortcutBinding.defaultCapture.isValid)

        #expect(
            ShortcutBinding.defaultOnboard
                == .keyCombo(keyCode: ShortcutBinding.keyCodeO, modifiers: [.control, .option, .command])
        )
        #expect(ShortcutBinding.defaultOnboard.displayLabel == "⌃⌥⌘O")
        #expect(ShortcutBinding.defaultOnboard.accessibilityLabel == "Control Option Command O")
        #expect(ShortcutBinding.defaultOnboard.menuKeyEquivalent == "o")
        #expect(ShortcutBinding.defaultOnboard.isValid)

        #expect(ShortcutBinding.classicCapture.displayLabel == "⌃⌥⌘F")
        #expect(ShortcutBinding.classicCapture.menuKeyEquivalent == "f")
    }

    @Test func displayLabelsFollowMacOSModifierOrder() {
        let allMods = ShortcutBinding.keyCombo(
            keyCode: ShortcutBinding.keyCodeK,
            modifiers: [.command, .shift, .option, .control]
        )
        #expect(allMods.displayLabel == "⌃⌥⇧⌘K")
        #expect(allMods.accessibilityLabel == "Control Option Shift Command K")
        #expect(allMods.menuKeyEquivalent == "k")

        let spaceCombo = ShortcutBinding.keyCombo(
            keyCode: ShortcutBinding.keyCodeSpace,
            modifiers: [.option, .command]
        )
        #expect(spaceCombo.displayLabel == "⌥⌘Space")
        #expect(spaceCombo.menuKeyEquivalent == " ")

        let f6Combo = ShortcutBinding.keyCombo(
            keyCode: ShortcutBinding.keyCodeF6,
            modifiers: [.control]
        )
        #expect(f6Combo.displayLabel == "⌃F6")
    }

    @Test func codableRoundTripPreservesBothOptionsAndKeyCombo() throws {
        let samples: [ShortcutBinding] = [
            .bothOptions,
            .defaultOnboard,
            .classicCapture,
            .keyCombo(keyCode: ShortcutBinding.keyCodeSpace, modifiers: [.control, .shift, .command]),
            .keyCombo(keyCode: ShortcutBinding.keyCode9, modifiers: [.option]),
        ]
        let encoder = JSONEncoder()
        let decoder = JSONDecoder()
        for sample in samples {
            let data = try encoder.encode(sample)
            let decoded = try decoder.decode(ShortcutBinding.self, from: data)
            #expect(decoded == sample)
        }
    }

    @Test func keyComboValidationRejectsBareKeysShiftOnlyEscapeAndUnknownKeys() {
        // Bare key with no modifiers.
        #expect(ShortcutBinding.validatedKeyCombo(keyCode: ShortcutBinding.keyCodeF, modifiers: []) == nil)
        #expect(!ShortcutBinding.keyCombo(keyCode: ShortcutBinding.keyCodeF, modifiers: []).isValid)

        // Shift-only key combo (would hijack normal capital letters).
        #expect(ShortcutBinding.validatedKeyCombo(keyCode: ShortcutBinding.keyCodeA, modifiers: [.shift]) == nil)
        #expect(!ShortcutBinding.keyCombo(keyCode: ShortcutBinding.keyCodeA, modifiers: [.shift]).isValid)

        // Escape key cannot be bound globally.
        #expect(ShortcutBinding.validatedKeyCombo(keyCode: ShortcutBinding.keyCodeEscape, modifiers: [.command]) == nil)

        // Modifier-only key codes (e.g. kVK_Option = 0x3A, kVK_Command = 0x37) cannot be keyCombo targets.
        #expect(ShortcutBinding.validatedKeyCombo(keyCode: 0x3A, modifiers: [.command]) == nil)
        #expect(ShortcutBinding.validatedKeyCombo(keyCode: 0x37, modifiers: [.option]) == nil)

        // Unknown/out-of-range key codes rejected.
        #expect(ShortcutBinding.validatedKeyCombo(keyCode: 0xFFFF, modifiers: [.command]) == nil)

        // Decoding a tampered bare-key JSON fails closed.
        let tampered = Data(#"{"kind":"keyCombo","keyCode":3,"modifiers":0}"#.utf8)
        #expect((try? JSONDecoder().decode(ShortcutBinding.self, from: tampered)) == nil)

        // Valid primary modifier combos pass and strip unknown modifier bits.
        let noisyModifiers = ShortcutModifiers(rawValue: ShortcutModifiers.command.rawValue | (1 << 16))
        let validated = ShortcutBinding.validatedKeyCombo(keyCode: ShortcutBinding.keyCodeF, modifiers: noisyModifiers)
        #expect(validated == .keyCombo(keyCode: ShortcutBinding.keyCodeF, modifiers: [.command]))
    }

    @Test func preferencesStoreRoundTripsAndResolvesCollisionsInIsolatedSuite() throws {
        let suiteName = "org.fatfish.tests.shortcuts.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }

        // Empty defaults yield defaults.
        #expect(ShortcutPreferencesStore.loadCapture(from: defaults) == .defaultCapture)
        #expect(ShortcutPreferencesStore.loadOnboard(from: defaults) == .defaultOnboard)

        // Save custom bindings and read them back.
        let customCapture = ShortcutBinding.classicCapture
        let customOnboard = ShortcutBinding.bothOptions
        ShortcutPreferencesStore.saveCapture(customCapture, to: defaults)
        ShortcutPreferencesStore.saveOnboard(customOnboard, to: defaults)
        let pair = ShortcutPreferencesStore.loadPair(from: defaults)
        #expect(pair.capture == customCapture)
        #expect(pair.onboard == customOnboard)

        // Saving default removes key cleanly.
        ShortcutPreferencesStore.saveCapture(.defaultCapture, to: defaults)
        #expect(defaults.data(forKey: ShortcutPreferencesStore.captureKey) == nil)
        #expect(ShortcutPreferencesStore.loadCapture(from: defaults) == .defaultCapture)

        // Corrupt payload falls back to default.
        defaults.set(Data("not-json".utf8), forKey: ShortcutPreferencesStore.onboardKey)
        #expect(ShortcutPreferencesStore.loadOnboard(from: defaults) == .defaultOnboard)

        // External collision falls back cleanly without duplicate bindings.
        let same = try JSONEncoder().encode(ShortcutBinding.classicCapture)
        defaults.set(same, forKey: ShortcutPreferencesStore.captureKey)
        defaults.set(same, forKey: ShortcutPreferencesStore.onboardKey)
        let resolved = ShortcutPreferencesStore.loadPair(from: defaults)
        #expect(resolved.capture == .classicCapture)
        #expect(resolved.onboard == .defaultOnboard)
        #expect(resolved.capture != resolved.onboard)
    }
}
