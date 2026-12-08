import AppKit
import Carbon
import FatfishCore
import Testing

@testable import FatfishAppKit

@Suite struct GlobalHotkeyTests {
    /// Capture keeps id 1 (default: Left ⌥ + Right ⌥); onboard keeps id 2 (default: ⌃⌥⌘O).
    @Test func eachShortcutHasItsOwnIdAndDefaultBinding() {
        #expect(GlobalHotkey.Shortcut.capture.rawValue == 1)
        #expect(GlobalHotkey.Shortcut.capture.defaultBinding == .bothOptions)
        #expect(GlobalHotkey.Shortcut.onboard.rawValue == 2)
        #expect(GlobalHotkey.Shortcut.onboard.defaultBinding == .keyCombo(
            keyCode: UInt32(kVK_ANSI_O),
            modifiers: [.control, .option, .command]
        ))
        #expect(GlobalHotkey.Shortcut.allCases.count == 2)
    }

    /// Verifies Foundation-only virtual key code constants match Carbon HIToolbox values.
    @Test func virtualKeyCodesAndModifiersMatchCarbonAndAppKit() {
        #expect(ShortcutBinding.keyCodeA == UInt32(kVK_ANSI_A))
        #expect(ShortcutBinding.keyCodeF == UInt32(kVK_ANSI_F))
        #expect(ShortcutBinding.keyCodeO == UInt32(kVK_ANSI_O))
        #expect(ShortcutBinding.keyCodeSpace == UInt32(kVK_Space))
        #expect(ShortcutBinding.keyCodeReturn == UInt32(kVK_Return))
        #expect(ShortcutBinding.keyCodeEscape == UInt32(kVK_Escape))
        #expect(ShortcutBinding.keyCodeLeftArrow == UInt32(kVK_LeftArrow))
        #expect(ShortcutBinding.keyCodeF1 == UInt32(kVK_F1))
        #expect(ShortcutBinding.keyCodeF12 == UInt32(kVK_F12))

        let mods: ShortcutModifiers = [.control, .option, .command]
        #expect(mods.carbonFlags == UInt32(controlKey | optionKey | cmdKey))
        #expect(mods.nsModifierFlags == [.control, .option, .command])
        #expect(ShortcutModifiers(nsModifierFlags: [.control, .option, .shift, .command]) == .allSupported)
        #expect(ShortcutBinding.bothOptions.nsModifierFlags.isEmpty)
        #expect(ShortcutBinding.bothOptions.carbonKeyCodeAndModifiers == nil)
        #expect(ShortcutBinding.defaultOnboard.carbonKeyCodeAndModifiers?.keyCode == UInt32(kVK_ANSI_O))
        #expect(ShortcutBinding.defaultOnboard.carbonKeyCodeAndModifiers?.modifiers == UInt32(controlKey | optionKey | cmdKey))
    }

    @Test func flagsChangedMaskContainsModifierFlagsOnly() {
        #expect(GlobalHotkey.flagsChangedMask == [.flagsChanged])
        for forbidden: NSEvent.EventTypeMask in [.keyDown, .keyUp, .leftMouseDown, .mouseMoved] {
            #expect(GlobalHotkey.flagsChangedMask.isDisjoint(with: forbidden))
        }
    }

    @Test func bothOptionsChordDetectorFiresOncePerChordAndLatches() {
        let left = BothOptionsChordDetector.leftOptionMask | NSEvent.ModifierFlags.option.rawValue
        let right = BothOptionsChordDetector.rightOptionMask | NSEvent.ModifierFlags.option.rawValue
        let both = left | right
        let caps = NSEvent.ModifierFlags.capsLock.rawValue

        var detector = BothOptionsChordDetector()
        func step(_ flags: UInt) -> Bool { detector.process(rawFlags: flags) }

        // Pressing only left or only right never triggers.
        #expect(!step(left))
        #expect(!step(0))
        #expect(!step(right))
        #expect(!step(0))

        // Transition left -> both triggers strictly once.
        #expect(!step(left))
        #expect(step(both))

        // Repeated / bounced flagsChanged events while both held do NOT re-trigger.
        #expect(!step(both))
        #expect(!step(both | caps))
        #expect(!step(both))

        // Releasing one Option unlatches; pressing it again triggers cleanly.
        #expect(!step(left))
        #expect(step(both))
        #expect(!step(both))

        // Releasing both Options resets; pressing right -> both triggers cleanly (even with Caps Lock on).
        #expect(!step(caps))
        #expect(!step(right | caps))
        #expect(step(both | caps))
        #expect(!step(both | caps))
    }

    @Test func bothOptionsChordDetectorCancelsCleanlyOnOtherPrimaryModifiers() {
        let left = BothOptionsChordDetector.leftOptionMask | NSEvent.ModifierFlags.option.rawValue
        let right = BothOptionsChordDetector.rightOptionMask | NSEvent.ModifierFlags.option.rawValue
        let both = left | right

        for other in [NSEvent.ModifierFlags.command.rawValue, NSEvent.ModifierFlags.control.rawValue, NSEvent.ModifierFlags.shift.rawValue] {
            var detector = BothOptionsChordDetector()
            func step(_ flags: UInt) -> Bool { detector.process(rawFlags: flags) }

            // Holding another primary modifier with both Options does not trigger.
            #expect(!step(both | other))

            // Releasing the other modifier while BOTH Options remain held stays cancelled (no accidental trigger).
            #expect(!step(both))

            // Releasing at least one Option clears cancellation so the next clean chord fires.
            #expect(!step(left))
            #expect(step(both))

            // Explicit reset clears latch immediately.
            detector.reset()
            #expect(step(both))
        }
    }

    @MainActor
    @Test func invalidBindingRefusesRegistrationWithoutLeaking() {
        _ = NSApplication.shared
        defer { GlobalHotkey.unregisterAll() }
        let invalid = ShortcutBinding.keyCombo(keyCode: ShortcutBinding.keyCodeF, modifiers: [])
        #expect(!GlobalHotkey.register(.capture, binding: invalid) {})
    }
}
