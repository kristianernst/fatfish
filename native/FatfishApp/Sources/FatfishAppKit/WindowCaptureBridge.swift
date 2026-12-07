import AppKit
import ApplicationServices
import FatfishCore

/// The front window, read through Accessibility and stored with `fatfish capture`. Which text to
/// keep is the CLI's call (engine::Window). This only walks the tree, and stops rather than guess:
/// a secure field's value is never asked for, a focused password field stops the capture, and so
/// does a window too large to read whole.
public enum WindowCaptureBridge {
    public static let maxAxNodes = 20_000
    /// The most of one value that is sent: the end of a long text, where a terminal's news is.
    static let maxValueCharacters = 1_000_000

    enum Refusal: Error {
        case noWindow, secureFieldFocused, tooLarge
    }

    /// Captures the window in front and says what became of it. Permission is read, never asked
    /// for: without it nothing is walked.
    @MainActor
    public static func captureFrontWindow(into client: FatfishClient, now: Date = .now) async -> AppshotPreview {
        let front = NSWorkspace.shared.frontmostApplication.flatMap { $0.processIdentifier == getpid() ? nil : $0 }
        let app = AppIdentity(name: front?.localizedName ?? "fatfish", bundleID: front?.bundleIdentifier)
        func preview(_ title: String, _ outcome: CaptureOutcome) -> AppshotPreview {
            AppshotPreview(id: UUID().uuidString, app: app, windowTitle: title, capturedAt: now, outcome: outcome)
        }
        guard AXIsProcessTrusted() else { return preview("", .permissionNeeded) }
        guard let pid = front?.processIdentifier else {
            return preview("", .failed("Bring the window you want to capture to the front"))
        }
        // Accessibility calls block on the other app, so they stay off the main actor and the shared pool.
        let read: Result<(title: String, tree: Data), Refusal> = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: Result { () throws(Refusal) in try tree(pid: pid, app: app) })
            }
        }
        switch read {
        case .success(let window): return preview(window.title, await client.capture(window: window.tree, app: app.name))
        case .failure(.noWindow): return preview("", .failed("There's no window in front to capture"))
        case .failure(.secureFieldFocused): return preview("", .failed("Not captured while a password field is focused"))
        case .failure(.tooLarge): return preview("", .failed("This window is too large to capture"))
        }
    }

    /// The focused window of `pid` as `fatfish capture` reads it: `{"v":1,"app":…,"bundle":…,"nodes":[…]}`,
    /// the nodes in document order and flat, each with its depth, which keeps a deep page under
    /// JSON's nesting limits.
    static func tree(pid: pid_t, app: AppIdentity) throws(Refusal) -> (title: String, tree: Data) {
        let application = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(application, 1)
        // Chromium and Electron build their web accessibility tree only when a client asks.
        AXUIElementSetAttributeValue(application, "AXManualAccessibility" as CFString, true as CFTypeRef)
        let focused = element(attribute(application, kAXFocusedUIElementAttribute))
        // A password is being typed: nothing of this window is read.
        if let focused, isSecure(role: attribute(focused, kAXRoleAttribute), subrole: attribute(focused, kAXSubroleAttribute)) {
            throw .secureFieldFocused
        }
        guard let window = element(attribute(application, kAXFocusedWindowAttribute))
            ?? element(attribute(application, kAXMainWindowAttribute))
        else { throw .noWindow }

        // One round trip per node for everything but the value, which is asked for only once the
        // node is known not to be a secure field.
        let names = [
            kAXRoleAttribute, kAXSubroleAttribute, kAXTitleAttribute, kAXDescriptionAttribute, kAXURLAttribute,
            kAXSelectedAttribute, kAXChildrenAttribute,
        ] as CFArray
        var nodes: [[String: Any]] = []
        var stack = [(window, 0)]
        while let (node, depth) = stack.popLast() {
            // What was left unread could hold the very thing that should stop a capture.
            guard nodes.count < maxAxNodes else { throw .tooLarge }
            var raw: CFArray?
            let read = AXUIElementCopyMultipleAttributeValues(node, names, AXCopyMultipleAttributeOptions(rawValue: 0), &raw)
            let values = read == .success ? raw as? [AnyObject] : nil
            var fields: [String: Any] = ["depth": depth]
            if let values, values.count == 7 {
                for (key, value) in zip(["role", "subrole", "title", "description"], values) {
                    if let text = value as? String, !text.isEmpty { fields[key] = text }
                }
                if !isSecure(role: values[0], subrole: values[1]), let value = attribute(node, kAXValueAttribute) as? String, !value.isEmpty {
                    fields["value"] = String(value.suffix(maxValueCharacters))
                }
                if let url = values[4] as? URL { fields["url"] = url.absoluteString }
                if values[5] as? Bool == true { fields["selected"] = true }
                stack += (values[6] as? [AnyObject] ?? []).compactMap(element).reversed().map { ($0, depth + 1) }
            }
            if let focused, CFEqual(focused, node) { fields["focused"] = true }
            nodes.append(fields)
        }
        let capture: [String: Any] = ["v": 1, "app": app.name, "bundle": app.bundleID ?? "", "nodes": nodes]
        // Strings, numbers and booleans always serialize.
        return (attribute(window, kAXTitleAttribute) as? String ?? "", try! JSONSerialization.data(withJSONObject: capture))
    }

    private static func isSecure(role: AnyObject?, subrole: AnyObject?) -> Bool {
        subrole as? String == kAXSecureTextFieldSubrole || role as? String == "AXSecureTextField"
    }

    private static func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
        var value: AnyObject?
        return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
    }

    /// A Core Foundation type passes any Swift cast, so the type is checked by its id.
    private static func element(_ object: AnyObject?) -> AXUIElement? {
        guard let object, CFGetTypeID(object) == AXUIElementGetTypeID() else { return nil }
        return unsafeDowncast(object, to: AXUIElement.self)
    }
}
