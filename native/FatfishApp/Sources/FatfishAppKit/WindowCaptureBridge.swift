import AppKit
import ApplicationServices
import FatfishCore

/// The front window, read through Accessibility and stored with `fatfish capture`. Which text to
/// keep is the CLI's call (engine::Window). This enforces Layer-1 exclusions and window consent
/// BEFORE touching Accessibility, never reads a secure field's metadata/value/children, caps total
/// collected bytes and walk wall-clock time, and uses typed `JSONEncoder` (never `try!`).
public enum WindowCaptureBridge {
    public static let maxAxNodes = 20_000
    /// The most of one value that is sent: the end of a long text, where a terminal's news is.
    static let maxValueCharacters = 1_000_000
    /// Total collected UTF-8 text budget per walk (safely below `fatfish`'s 8 MiB `MAX_INPUT_BYTES`).
    static let maxTotalTextBytes = 4 * 1024 * 1024
    /// Overall wall-clock deadline for one AX tree walk.
    static let maxWalkDuration: Duration = .seconds(5)

    enum Refusal: Error {
        case noWindow, secureFieldFocused, excludedApp, privateWindow, tooLarge, serializationFailed
    }

    private struct CapturedNode: Encodable {
        let depth: Int
        let role: String?
        let subrole: String?
        let title: String?
        let description: String?
        let value: String?
        let url: String?
        let selected: Bool?
        let focused: Bool?
    }

    private struct CapturedWindow: Encodable {
        let v: Int
        let app: String
        let bundle: String
        let nodes: [CapturedNode]
    }

    /// Captures the window in front and says what became of it. Consent and Layer-1 exclusions are
    /// checked BEFORE touching Accessibility, and permission is read without prompting.
    @MainActor
    public static func captureFrontWindow(into client: FatfishClient, now: Date = .now) async -> AppshotPreview {
        let front = NSWorkspace.shared.frontmostApplication.flatMap { $0.processIdentifier == getpid() ? nil : $0 }
        let app = AppIdentity(name: front?.localizedName ?? "fatfish", bundleID: front?.bundleIdentifier)
        func preview(_ title: String, _ outcome: CaptureOutcome) -> AppshotPreview {
            AppshotPreview(id: UUID().uuidString, app: app, windowTitle: title, capturedAt: now, outcome: outcome, allowMask: false)
        }
        // Layer-1 bundle denylist: never touch AXUIElement or mutate AXManualAccessibility on excluded apps.
        if front != nil, WindowExclusion.isExcludedApp(bundleID: app.bundleID, appName: app.name) {
            return preview("", .excludedApp(name: app.name))
        }
        // Consent gate: never walk Accessibility when window capture is off or paused.
        do {
            let status = try await client.status()
            switch status.source(.window).state {
            case .off: return preview("", .captureOff)
            case .paused: return preview("", .capturePaused)
            default: break
            }
        } catch {
            return preview("", CaptureOutcome(error: error))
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
        case .failure(.excludedApp): return preview("", .excludedApp(name: app.name))
        case .failure(.privateWindow): return preview("", .failed("Private windows are never captured"))
        case .failure(.tooLarge): return preview("", .failed("This window is too large to capture"))
        case .failure(.serializationFailed): return preview("", .failed("This couldn't be saved"))
        }
    }

    /// The focused window of `pid` as `fatfish capture` reads it: `{"v":1,"app":…,"bundle":…,"nodes":[…]}`,
    /// the nodes in document order and flat, each with its depth, which keeps a deep page under
    /// JSON's nesting limits.
    static func tree(pid: pid_t, app: AppIdentity) throws(Refusal) -> (title: String, tree: Data) {
        if WindowExclusion.isExcludedApp(bundleID: app.bundleID, appName: app.name) {
            throw .excludedApp
        }
        let deadline = ContinuousClock.now + maxWalkDuration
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

        // Check window title for private/incognito browsing or OS auth prompts BEFORE walking children.
        let windowTitle = sanitizeText(attribute(window, kAXTitleAttribute) as? String ?? "")
        if let reason = WindowExclusion.checkWindowTitle(windowTitle, bundleID: app.bundleID) {
            switch reason {
            case .privateWindow: throw .privateWindow
            case .excludedApp: throw .excludedApp
            }
        }

        // One round trip per node for everything but the value, which is asked for only once the
        // node is known not to be a secure field.
        let names = [
            kAXRoleAttribute, kAXSubroleAttribute, kAXTitleAttribute, kAXDescriptionAttribute, kAXURLAttribute,
            kAXSelectedAttribute, kAXChildrenAttribute,
        ] as CFArray
        var nodes: [CapturedNode] = []
        var totalTextBytes = 0
        var stack = [(window, 0)]
        while let (node, depth) = stack.popLast() {
            // What was left unread could hold the very thing that should stop a capture.
            guard nodes.count < maxAxNodes, ContinuousClock.now < deadline else { throw .tooLarge }
            var raw: CFArray?
            let read = AXUIElementCopyMultipleAttributeValues(node, names, AXCopyMultipleAttributeOptions(rawValue: 0), &raw)
            let values = read == .success ? raw as? [AnyObject] : nil
            let isFocused = focused.map { CFEqual($0, node) } == true
            if let values, values.count == 7 {
                let role = (values[0] as? String).flatMap { $0.isEmpty ? nil : sanitizeText($0) }
                let subrole = (values[1] as? String).flatMap { $0.isEmpty ? nil : sanitizeText($0) }
                if isSecure(role: values[0], subrole: values[1]) {
                    // Fail closed on secure nodes: skip title, description, value, url, and all children.
                    nodes.append(CapturedNode(
                        depth: depth, role: role, subrole: subrole,
                        title: nil, description: nil, value: nil, url: nil, selected: nil,
                        focused: isFocused ? true : nil
                    ))
                    continue
                }
                let title = (values[2] as? String).flatMap { $0.isEmpty ? nil : sanitizeText($0) }
                let desc = (values[3] as? String).flatMap { $0.isEmpty ? nil : sanitizeText($0) }
                let value: String? = (attribute(node, kAXValueAttribute) as? String).flatMap { rawValue in
                    rawValue.isEmpty ? nil : sanitizeText(String(rawValue.suffix(maxValueCharacters)))
                }
                let url = (values[4] as? URL).map { sanitizeText($0.absoluteString) }
                let selected = (values[5] as? Bool == true) ? true : nil

                for piece in [title, desc, value, url] {
                    if let piece {
                        totalTextBytes += piece.utf8.count
                        if totalTextBytes > maxTotalTextBytes { throw .tooLarge }
                    }
                }
                nodes.append(CapturedNode(
                    depth: depth, role: role, subrole: subrole,
                    title: title, description: desc, value: value, url: url,
                    selected: selected, focused: isFocused ? true : nil
                ))
                stack += (values[6] as? [AnyObject] ?? []).compactMap(element).reversed().map { ($0, depth + 1) }
            } else {
                nodes.append(CapturedNode(
                    depth: depth, role: nil, subrole: nil,
                    title: nil, description: nil, value: nil, url: nil, selected: nil,
                    focused: isFocused ? true : nil
                ))
            }
        }
        let payload = CapturedWindow(
            v: 1,
            app: sanitizeText(app.name),
            bundle: sanitizeText(app.bundleID ?? ""),
            nodes: nodes
        )
        let data: Data? = autoreleasepool {
            try? JSONEncoder().encode(payload)
        }
        guard let data else { throw .serializationFailed }
        return (windowTitle, data)
    }

    private static func sanitizeText(_ text: String) -> String {
        String(decoding: text.utf8, as: UTF8.self)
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
