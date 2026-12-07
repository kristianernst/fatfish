import Carbon

/// The two shortcuts that work anywhere on the Mac. Carbon's hot keys need no permission and see
/// no other key: this is not an event tap.
@MainActor
public enum GlobalHotkey {
    /// The raw value is the hot key's id.
    public enum Shortcut: UInt32, CaseIterable, Sendable {
        /// ⌃⌥⌘F: capture the front window.
        case capture = 1
        /// ⌃⌥⌘O: explain a task.
        case onboard = 2

        var keyCode: Int { self == .capture ? kVK_ANSI_F : kVK_ANSI_O }
    }

    private static var pressed: [UInt32: @MainActor () -> Void] = [:]
    private static var handlerRef: EventHandlerRef?
    private static var hotKeyRefs: [UInt32: EventHotKeyRef] = [:]

    /// False when the shortcut could not be registered, as when another app holds it.
    @discardableResult
    public static func register(_ shortcut: Shortcut, _ action: @escaping @MainActor () -> Void) -> Bool {
        pressed[shortcut.rawValue] = action
        if let existing = hotKeyRefs.removeValue(forKey: shortcut.rawValue) { UnregisterEventHotKey(existing) }
        if handlerRef == nil {
            var event = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
            var installed: EventHandlerRef?
            let status = InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
                var id = EventHotKeyID()
                GetEventParameter(
                    event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID), nil, MemoryLayout<EventHotKeyID>.size, nil, &id)
                // Carbon delivers a hot key on the main thread.
                MainActor.assumeIsolated { GlobalHotkey.pressed[id.id]?() }
                return noErr
            }, 1, &event, nil, &installed)
            if status == noErr { handlerRef = installed }
        }
        var hotKey: EventHotKeyRef?
        let registered = RegisterEventHotKey(
            UInt32(shortcut.keyCode), UInt32(controlKey | optionKey | cmdKey), EventHotKeyID(signature: 0x6666_7368, id: shortcut.rawValue),
            GetApplicationEventTarget(), 0, &hotKey) == noErr
        if registered { hotKeyRefs[shortcut.rawValue] = hotKey }
        return registered
    }
}
