import Carbon

/// ⌃⌥⌘F anywhere on the Mac: capture the front window. Carbon's hot keys need no permission
/// and see no other key.
@MainActor
public enum GlobalHotkey {
    private static var pressed: (@MainActor () -> Void)?
    private static var handlerRef: EventHandlerRef?
    private static var hotKeyRef: EventHotKeyRef?

    /// False when the shortcut could not be registered, as when another app holds it.
    @discardableResult
    public static func register(_ action: @escaping @MainActor () -> Void) -> Bool {
        pressed = action
        if let existing = hotKeyRef {
            UnregisterEventHotKey(existing)
            hotKeyRef = nil
        }
        if handlerRef == nil {
            var event = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
            var installed: EventHandlerRef?
            let status = InstallEventHandler(GetApplicationEventTarget(), { _, _, _ in
                // Carbon delivers a hot key on the main thread.
                MainActor.assumeIsolated { GlobalHotkey.pressed?() }
                return noErr
            }, 1, &event, nil, &installed)
            if status == noErr { handlerRef = installed }
        }
        var hotKey: EventHotKeyRef?
        let registered = RegisterEventHotKey(
            UInt32(kVK_ANSI_F), UInt32(controlKey | optionKey | cmdKey), EventHotKeyID(signature: 0x6666_7368, id: 1),
            GetApplicationEventTarget(), 0, &hotKey) == noErr
        if registered { hotKeyRef = hotKey }
        return registered
    }
}
