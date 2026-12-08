import AppKit
import Carbon
import FatfishCore

extension ShortcutModifiers {
    /// Carbon modifier bitmask for `RegisterEventHotKey`.
    public var carbonFlags: UInt32 {
        var flags: Int = 0
        if contains(.control) { flags |= controlKey }
        if contains(.option) { flags |= optionKey }
        if contains(.shift) { flags |= shiftKey }
        if contains(.command) { flags |= cmdKey }
        return UInt32(flags)
    }

    /// AppKit `NSEvent.ModifierFlags` for menus and shortcut display.
    public var nsModifierFlags: NSEvent.ModifierFlags {
        var flags: NSEvent.ModifierFlags = []
        if contains(.control) { flags.insert(.control) }
        if contains(.option) { flags.insert(.option) }
        if contains(.shift) { flags.insert(.shift) }
        if contains(.command) { flags.insert(.command) }
        return flags
    }

    public init(nsModifierFlags flags: NSEvent.ModifierFlags) {
        var result: ShortcutModifiers = []
        if flags.contains(.control) { result.insert(.control) }
        if flags.contains(.option) { result.insert(.option) }
        if flags.contains(.shift) { result.insert(.shift) }
        if flags.contains(.command) { result.insert(.command) }
        self = result
    }
}

extension ShortcutBinding {
    /// AppKit modifier flags for `NSMenuItem.keyEquivalentModifierMask` (empty for `.bothOptions`).
    public var nsModifierFlags: NSEvent.ModifierFlags {
        switch self {
        case .bothOptions: []
        case .keyCombo(_, let modifiers): modifiers.nsModifierFlags
        }
    }

    /// Carbon virtual key code and modifier bitmask when this binding is a `.keyCombo`.
    public var carbonKeyCodeAndModifiers: (keyCode: UInt32, modifiers: UInt32)? {
        switch self {
        case .bothOptions: nil
        case .keyCombo(let keyCode, let modifiers):
            isValid ? (keyCode, modifiers.carbonFlags) : nil
        }
    }
}

/// Pure, testable state machine for the simultaneous `Left ⌥ + Right ⌥` chord.
/// Fires strictly once on the transition into "both Left Option and Right Option held with no
/// other primary modifiers (`⌘`, `⌃`, `⇧`)", latches until at least one Option key is released,
/// and cancels cleanly if another primary modifier was held during the press.
public struct BothOptionsChordDetector: Sendable {
    /// `NX_DEVICELALTKEYMASK`: device-dependent Left Option bit.
    public static let leftOptionMask: UInt = 0x0000_0020
    /// `NX_DEVICERALTKEYMASK`: device-dependent Right Option bit.
    public static let rightOptionMask: UInt = 0x0000_0040
    /// Primary modifiers that disqualify a bare dual-Option chord (`⌘ | ⌃ | ⇧`).
    public static let otherPrimaryMask: UInt =
        NSEvent.ModifierFlags.command.rawValue
        | NSEvent.ModifierFlags.control.rawValue
        | NSEvent.ModifierFlags.shift.rawValue

    private var latched = false
    private var cancelledByOtherModifier = false

    public init() {}

    /// Evaluates `event.modifierFlags.rawValue` from a `.flagsChanged` event.
    /// Returns `true` strictly once per simultaneous Left ⌥ + Right ⌥ chord.
    public mutating func process(rawFlags: UInt) -> Bool {
        let leftOption = (rawFlags & Self.leftOptionMask) != 0
        let rightOption = (rawFlags & Self.rightOptionMask) != 0
        let otherPrimary = (rawFlags & Self.otherPrimaryMask) != 0
        let bothOptions = leftOption && rightOption

        if !leftOption && !rightOption {
            latched = false
            cancelledByOtherModifier = false
            return false
        }

        if otherPrimary {
            cancelledByOtherModifier = true
            if !bothOptions {
                latched = false
            }
            return false
        }

        if !bothOptions {
            latched = false
            cancelledByOtherModifier = false
            return false
        }

        guard !latched, !cancelledByOtherModifier else {
            return false
        }
        latched = true
        return true
    }

    public mutating func reset() {
        latched = false
        cancelledByOtherModifier = false
    }
}

/// The two shortcuts that work anywhere on the Mac.
/// - `.keyCombo` bindings use Carbon's `RegisterEventHotKey` (zero permissions needed, never sees other keys).
/// - `.bothOptions` uses `.flagsChanged` monitors ONLY (modifier flags alone — NEVER keystrokes).
@MainActor
public enum GlobalHotkey {
    /// Modifier flags alone: never monitors regular keystrokes.
    public nonisolated static let flagsChangedMask: NSEvent.EventTypeMask = [.flagsChanged]

    /// The raw value is the hot key's id.
    public enum Shortcut: UInt32, CaseIterable, Sendable {
        /// Capture the front window (default: `Left ⌥ + Right ⌥`).
        case capture = 1
        /// Explain a task (default: `⌃⌥⌘O`).
        case onboard = 2

        public var defaultBinding: ShortcutBinding {
            switch self {
            case .capture: .defaultCapture
            case .onboard: .defaultOnboard
            }
        }
    }

    private static var pressed: [UInt32: @MainActor () -> Void] = [:]
    private static var bindings: [UInt32: ShortcutBinding] = [:]
    private static var handlerRef: EventHandlerRef?
    private static var hotKeyRefs: [UInt32: EventHotKeyRef] = [:]
    private static var bothOptionsShortcuts: Set<UInt32> = []
    private static var globalFlagsMonitor: Any?
    private static var localFlagsMonitor: Any?
    private static var chordDetector = BothOptionsChordDetector()
    private static var isSuspended = false

    /// Registers `shortcut` with its default binding.
    @discardableResult
    public static func register(_ shortcut: Shortcut, _ action: @escaping @MainActor () -> Void) -> Bool {
        register(shortcut, binding: shortcut.defaultBinding, action)
    }

    /// Registers `shortcut` with a custom `ShortcutBinding`.
    /// Returns `false` when the binding is invalid or could not be registered (e.g. another app holds it).
    @discardableResult
    public static func register(
        _ shortcut: Shortcut,
        binding: ShortcutBinding,
        _ action: @escaping @MainActor () -> Void
    ) -> Bool {
        unregisterRegistration(for: shortcut.rawValue)
        guard binding.isValid else {
            pressed.removeValue(forKey: shortcut.rawValue)
            bindings.removeValue(forKey: shortcut.rawValue)
            return false
        }
        pressed[shortcut.rawValue] = action
        bindings[shortcut.rawValue] = binding
        if isSuspended {
            return true
        }
        return applyRegistration(for: shortcut.rawValue, binding: binding)
    }

    /// Unregisters one shortcut and tears down any monitors no longer in use.
    public static func unregister(_ shortcut: Shortcut) {
        unregisterRegistration(for: shortcut.rawValue)
        pressed.removeValue(forKey: shortcut.rawValue)
        bindings.removeValue(forKey: shortcut.rawValue)
    }

    /// Unregisters every shortcut and removes all installed monitors.
    public static func unregisterAll() {
        for id in Array(hotKeyRefs.keys) {
            if let existing = hotKeyRefs.removeValue(forKey: id) {
                UnregisterEventHotKey(existing)
            }
        }
        bothOptionsShortcuts.removeAll()
        removeFlagsMonitors()
        pressed.removeAll()
        bindings.removeAll()
        isSuspended = false
    }

    /// Temporarily suspends active shortcuts while the Settings shortcut recorder is listening so
    /// pressing an existing shortcut records it instead of triggering its action.
    public static func setSuspended(_ suspended: Bool) {
        guard isSuspended != suspended else { return }
        isSuspended = suspended
        chordDetector.reset()
        if suspended {
            for id in Array(hotKeyRefs.keys) {
                if let existing = hotKeyRefs.removeValue(forKey: id) {
                    UnregisterEventHotKey(existing)
                }
            }
        } else {
            for (id, binding) in bindings {
                unregisterRegistration(for: id)
                _ = applyRegistration(for: id, binding: binding)
            }
        }
    }

    private static func applyRegistration(for id: UInt32, binding: ShortcutBinding) -> Bool {
        switch binding {
        case .bothOptions:
            bothOptionsShortcuts.insert(id)
            return installFlagsMonitors()
        case .keyCombo:
            guard let carbon = binding.carbonKeyCodeAndModifiers else { return false }
            ensureCarbonHandler()
            var hotKey: EventHotKeyRef?
            let registered = RegisterEventHotKey(
                carbon.keyCode,
                carbon.modifiers,
                EventHotKeyID(signature: 0x6666_7368, id: id),
                GetApplicationEventTarget(),
                0,
                &hotKey) == noErr
            if registered, let hotKey {
                hotKeyRefs[id] = hotKey
            }
            return registered
        }
    }

    private static func unregisterRegistration(for id: UInt32) {
        if let existing = hotKeyRefs.removeValue(forKey: id) {
            UnregisterEventHotKey(existing)
        }
        if bothOptionsShortcuts.remove(id) != nil, bothOptionsShortcuts.isEmpty {
            removeFlagsMonitors()
        }
    }

    private static func ensureCarbonHandler() {
        guard handlerRef == nil else { return }
        var event = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        var installed: EventHandlerRef?
        let status = InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
            var id = EventHotKeyID()
            GetEventParameter(
                event,
                EventParamName(kEventParamDirectObject),
                EventParamType(typeEventHotKeyID),
                nil,
                MemoryLayout<EventHotKeyID>.size,
                nil,
                &id)
            // Carbon delivers a hot key on the main thread.
            MainActor.assumeIsolated {
                guard !GlobalHotkey.isSuspended else { return }
                GlobalHotkey.pressed[id.id]?()
            }
            return noErr
        }, 1, &event, nil, &installed)
        if status == noErr { handlerRef = installed }
    }

    private static func installFlagsMonitors() -> Bool {
        if globalFlagsMonitor == nil {
            globalFlagsMonitor = NSEvent.addGlobalMonitorForEvents(matching: Self.flagsChangedMask) { event in
                let rawFlags = event.modifierFlags.rawValue
                MainActor.assumeIsolated { GlobalHotkey.handleFlagsChanged(rawFlags: rawFlags) }
            }
        }
        if localFlagsMonitor == nil {
            localFlagsMonitor = NSEvent.addLocalMonitorForEvents(matching: Self.flagsChangedMask) { event in
                let rawFlags = event.modifierFlags.rawValue
                MainActor.assumeIsolated { GlobalHotkey.handleFlagsChanged(rawFlags: rawFlags) }
                return event
            }
        }
        return globalFlagsMonitor != nil || localFlagsMonitor != nil
    }

    private static func removeFlagsMonitors() {
        if let monitor = globalFlagsMonitor {
            NSEvent.removeMonitor(monitor)
            globalFlagsMonitor = nil
        }
        if let monitor = localFlagsMonitor {
            NSEvent.removeMonitor(monitor)
            localFlagsMonitor = nil
        }
        chordDetector.reset()
    }

    private static func handleFlagsChanged(rawFlags: UInt) {
        guard !isSuspended, !bothOptionsShortcuts.isEmpty else { return }
        guard chordDetector.process(rawFlags: rawFlags) else { return }
        for id in bothOptionsShortcuts.sorted() {
            pressed[id]?()
        }
    }
}
