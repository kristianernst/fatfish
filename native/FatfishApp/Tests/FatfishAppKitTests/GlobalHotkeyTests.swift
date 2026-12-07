import Carbon
import Testing

@testable import FatfishAppKit

@Suite struct GlobalHotkeyTests {
    /// ⌃⌥⌘F keeps id 1; ⌃⌥⌘O is id 2. The id is how the handler tells them apart.
    @Test func eachShortcutHasItsOwnIdAndKey() {
        #expect(GlobalHotkey.Shortcut.capture.rawValue == 1 && GlobalHotkey.Shortcut.capture.keyCode == kVK_ANSI_F)
        #expect(GlobalHotkey.Shortcut.onboard.rawValue == 2 && GlobalHotkey.Shortcut.onboard.keyCode == kVK_ANSI_O)
        #expect(GlobalHotkey.Shortcut.allCases.count == 2)
    }
}
