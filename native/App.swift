import AppKit
import ApplicationServices
import Carbon
import WebKit

// The fatfish window: ui/space/app.html over the installed fatfish CLI. The page asks for one of
// five fixed commands; init and forget stay in the terminal. Nothing listens on a port.
// Control-Option-Command-F (or --capture) stores the front window as a window capture through
// fatfish capture, only when pressed.

private let cli = FileManager.default.homeDirectoryForCurrentUser
    .appendingPathComponent(".local/bin/fatfish")

private enum HostAction {
    case cli([String])
    case capabilities
    case capture
}

private func arguments(_ body: Any) -> HostAction? {
    guard let message = body as? [String: String] else { return nil }
    switch message["cmd"] {
    case "capabilities": return .capabilities
    case "capture": return .capture
    case "status": return .cli(["status", "--json"])
    case "recent": return .cli(["recent", "--json", "--limit", "50", "--snippet-bytes", "2000"])
    case "search":
        let terms = (message["terms"] ?? "").split(separator: " ").map(String.init)
        return .cli(["search", "--json", "--limit", "50", "--snippet-bytes", "2000"] + terms)
    case "note": return message["text"].map { .cli(["ingest", "--feeder", "note", "--text", $0]) }
    case "show": return message["id"].map { .cli(["show", "--json", "--id", $0]) }
    default: return nil
    }
}

private func run(_ arguments: [String], stdin: String? = nil) -> [String: Any] {
    let process = Process()
    process.executableURL = cli
    process.arguments = arguments
    let input = Pipe()
    let out = Pipe()
    let err = Pipe()
    process.standardInput = input
    process.standardOutput = out
    process.standardError = err
    do {
        try process.run()
    } catch {
        return ["code": 127, "out": "", "err": "fatfish isn't installed at ~/.local/bin/fatfish."]
    }
    _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
    try? input.fileHandleForWriting.write(contentsOf: Data((stdin ?? "").utf8))
    try? input.fileHandleForWriting.close()
    // stderr is one or two lines, so reading stdout first cannot fill its pipe.
    let stdout = out.fileHandleForReading.readDataToEndOfFile()
    let stderr = err.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    return [
        "code": Int(process.terminationStatus),
        "out": String(decoding: stdout, as: UTF8.self),
        "err": String(decoding: stderr, as: UTF8.self),
    ]
}

private let nodeAttributes: CFArray = [
    kAXRoleAttribute,
    kAXTitleAttribute,
    kAXDescriptionAttribute,
    kAXSubroleAttribute,
    kAXValueAttribute,
    kAXURLAttribute,
    kAXSelectedAttribute,
    kAXChildrenAttribute,
] as CFArray

private func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
    var value: AnyObject?
    return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}

/// CoreFoundation types bypass Swift's runtime type checks on `as?`/`as!`; verify `CFGetTypeID`.
private func asAXElement(_ object: AnyObject?) -> AXUIElement? {
    guard let object, CFGetTypeID(object) == AXUIElementGetTypeID() else { return nil }
    return (object as! AXUIElement)
}

private func asAXElements(_ object: AnyObject?) -> [AXUIElement] {
    guard let array = object as? [AnyObject] else { return [] }
    return array.compactMap(asAXElement)
}

/// The front window's accessibility tree for `fatfish capture`: nodes in document order, flat,
/// each with its depth, which keeps a deep page under JSON's nesting limits. A secure text
/// field's value is never read. Which text to keep is the CLI's call (engine::Window).
private func captureTree(fallback: NSRunningApplication? = nil) -> Data? {
    let front = NSWorkspace.shared.frontmostApplication
    let target: NSRunningApplication?
    if let front, front.bundleIdentifier != Bundle.main.bundleIdentifier {
        target = front
    } else if let fallback,
        fallback.bundleIdentifier != Bundle.main.bundleIdentifier,
        !fallback.isTerminated
    {
        target = fallback
    } else {
        target = nil
    }
    guard let target else { return nil }
    let app = AXUIElementCreateApplication(target.processIdentifier)
    AXUIElementSetMessagingTimeout(app, 1)
    // Chromium and Electron build their web accessibility tree only when a client asks.
    AXUIElementSetAttributeValue(app, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    guard let window = asAXElement(attribute(app, kAXFocusedWindowAttribute))
        ?? asAXElement(attribute(app, kAXMainWindowAttribute))
        ?? asAXElements(attribute(app, kAXWindowsAttribute)).first
    else { return nil }
    let focused = asAXElement(attribute(app, kAXFocusedUIElementAttribute))
    var nodes: [[String: Any]] = []
    var stack = [(window, 0)]
    while let (element, depth) = stack.popLast(), nodes.count < 20_000 {
        var raw: CFArray?
        let values = AXUIElementCopyMultipleAttributeValues(
            element, nodeAttributes, AXCopyMultipleAttributeOptions(rawValue: 0), &raw
        ) == .success ? (raw as? [AnyObject]) : nil
        var node: [String: Any] = ["depth": depth]
        var children: [AXUIElement] = []
        if let values, values.count == 8 {
            if let text = values[0] as? String, !text.isEmpty { node["role"] = text }
            if let text = values[1] as? String, !text.isEmpty { node["title"] = text }
            if let text = values[2] as? String, !text.isEmpty { node["description"] = text }
            let subrole = values[3] as? String
            if let subrole, !subrole.isEmpty { node["subrole"] = subrole }
            if subrole != kAXSecureTextFieldSubrole,
                let value = values[4] as? String, !value.isEmpty
            {
                node["value"] = String(value.suffix(1_000_000))
            }
            if let url = values[5] as? URL { node["url"] = url.absoluteString }
            if values[6] as? Bool == true { node["selected"] = true }
            children = asAXElements(values[7])
        }
        if let focused, CFEqual(focused, element) { node["focused"] = true }
        nodes.append(node)
        stack += children.reversed().map { ($0, depth + 1) }
    }
    let capture: [String: Any] = [
        "v": 1, "app": target.localizedName ?? target.bundleIdentifier ?? "app",
        "bundle": target.bundleIdentifier ?? "", "nodes": nodes,
    ]
    return try? JSONSerialization.data(withJSONObject: capture)
}

private enum CaptureResult {
    case captured
    case noWindow
    case emptyText
    case secretDetected
    case failed(String)

    var succeeded: Bool {
        if case .captured = self { return true }
        return false
    }

    var message: String {
        switch self {
        case .captured: return "Captured"
        case .noWindow: return "No window in front"
        case .emptyText: return "No text in the front window"
        case .secretDetected: return "Not saved: it looks like a secret"
        case .failed(let reason): return "Not saved: \(reason)"
        }
    }

    var reply: [String: Any] {
        ["code": succeeded ? 0 : 1, "out": "", "err": succeeded ? "" : message]
    }
}

/// One capture, stored: typed outcome for both CLI exit status and menu-bar feedback.
private func captureAndStore(fallback: NSRunningApplication? = nil) -> CaptureResult {
    guard let tree = captureTree(fallback: fallback) else { return .noWindow }
    let result = run(["capture"], stdin: String(decoding: tree, as: UTF8.self))
    let out = (result["out"] as? String ?? "").split(separator: "\n").first.map(String.init) ?? ""
    let reply = (try? JSONSerialization.jsonObject(with: Data(out.utf8))) as? [String: Any]
    switch (reply?["status"] as? String, reply?["code"] as? String) {
    case ("ok", _): return .captured
    case (_, "empty_text"): return .emptyText
    case (_, "secret_detected"): return .secretDetected
    case (_, let code?): return .failed(code)
    default:
        let err = (result["err"] as? String ?? "").split(separator: "\n").first.map(String.init)
        return .failed(err ?? "unknown")
    }
}

/// One paired appshot capture, stored via `fatfish capture --image`.
private func captureImageAndStore() -> String {
    guard let payload = AppshotCapture.captureFrontWindowPayload() else {
        return "No capturable window in front"
    }
    let result = run(["capture", "--image"], stdin: String(decoding: payload, as: UTF8.self))
    let out = (result["out"] as? String ?? "").split(separator: "\n").first.map(String.init) ?? ""
    let reply = (try? JSONSerialization.jsonObject(with: Data(out.utf8))) as? [String: Any]
    switch (reply?["status"] as? String, reply?["code"] as? String) {
    case ("ok", _): return "Captured"
    case (_, "appshot_excluded_app"): return "Not saved: excluded app"
    case (_, "appshot_private_window"): return "Not saved: private window"
    case (_, "window_images_disabled"): return "Not saved: window images off"
    case (_, "secret_detected"): return "Not saved: it looks like a secret"
    case (_, let code?): return "Not saved: \(code)"
    default:
        let err = (result["err"] as? String ?? "").split(separator: "\n").first.map(String.init)
        return "Not saved: \(err ?? "unknown")"
    }
}

private func trusted(prompt: Bool) -> Bool {
    AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue(): prompt] as CFDictionary)
}

private var hotKeyPressed: (@MainActor () -> Void)?

/// The installed app's icon at 64 px, by the name a window capture stored as its locator.
private func appIcon(named name: String) -> Data? {
    let running = NSWorkspace.shared.runningApplications.first { $0.localizedName == name }?.bundleURL
    let folders = ["/Applications", "/System/Applications", "/System/Applications/Utilities", NSHomeDirectory() + "/Applications"]
    let installed = folders.map { URL(fileURLWithPath: $0).appendingPathComponent(name + ".app") }
        .first { FileManager.default.fileExists(atPath: $0.path) }
    guard let app = running ?? installed,
        let rep = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 64, pixelsHigh: 64, bitsPerSample: 8, samplesPerPixel: 4,
            hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)
    else { return nil }
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSWorkspace.shared.icon(forFile: app.path).draw(in: NSRect(x: 0, y: 0, width: 64, height: 64))
    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])
}

/// Serves the bundled ui/ folder at fatfish://app/ so the page can fetch its fixtures, and app icons
/// at fatfish://app/appicon/<name>.
private final class Files: NSObject, WKURLSchemeHandler {
    private let root = Bundle.main.resourceURL!.appendingPathComponent("ui").standardizedFileURL
    private let types = [
        "html": "text/html", "js": "text/javascript", "css": "text/css",
        "svg": "image/svg+xml", "png": "image/png", "txt": "text/plain",
    ]

    func webView(_: WKWebView, start task: WKURLSchemeTask) {
        let url = task.request.url!
        let file = root.appendingPathComponent(url.path).standardizedFileURL
        let (data, type) = url.path.hasPrefix("/appicon/")
            ? (appIcon(named: String(url.path.dropFirst("/appicon/".count))), "image/png")
            : (file.path.hasPrefix(root.path + "/") ? try? Data(contentsOf: file) : nil,
                types[file.pathExtension] ?? "application/octet-stream")
        guard let data else {
            task.didFailWithError(URLError(.fileDoesNotExist))
            return
        }
        task.didReceive(HTTPURLResponse(
            url: url, statusCode: 200, httpVersion: nil, headerFields: ["Content-Type": type])!)
        task.didReceive(data)
        task.didFinish()
    }

    func webView(_: WKWebView, stop _: WKURLSchemeTask) {}
}

@main
@MainActor
final class App: NSObject, NSApplicationDelegate, NSWindowDelegate, WKScriptMessageHandlerWithReply,
    WKNavigationDelegate
{
    private var window: NSWindow!
    private var web: WKWebView?
    private var item: NSStatusItem!
    private var lastExternalApp: NSRunningApplication?

    static func main() {
        // --dump PATH writes the raw tree, unencrypted, for building fixtures from synthetic windows.
        if let i = CommandLine.arguments.firstIndex(of: "--dump"), i + 1 < CommandLine.arguments.count {
            guard trusted(prompt: true), let tree = captureTree() else { exit(1) }
            exit((try? tree.write(to: URL(fileURLWithPath: CommandLine.arguments[i + 1]))) == nil ? 1 : 0)
        }
        if CommandLine.arguments.contains("--capture") {
            guard trusted(prompt: true) else {
                print("Allow fatfish in System Settings, Privacy & Security, Accessibility")
                exit(1)
            }
            let result = captureAndStore()
            print(result.message)
            exit(result.succeeded ? 0 : 1)
        }
        if CommandLine.arguments.contains("--capture-image") {
            guard trusted(prompt: true) else {
                print("Allow fatfish in System Settings, Privacy & Security, Accessibility")
                exit(1)
            }
            let said = captureImageAndStore()
            print(said)
            exit(said == "Captured" ? 0 : 1)
        }
        let app = NSApplication.shared
        let delegate = App()
        app.delegate = delegate
        app.run()
    }

    private func attachWebView() {
        let config = WKWebViewConfiguration()
        config.setURLSchemeHandler(Files(), forURLScheme: "fatfish")
        config.userContentController.addScriptMessageHandler(self, contentWorld: .page, name: "fatfish")
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = self
        view.load(URLRequest(url: URL(string: "fatfish://app/app.html")!))
        window.contentView = view
        web = view
    }

    func applicationDidFinishLaunching(_: Notification) {
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1240, height: 820),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered, defer: false)
        window.title = "fatfish"
        // The title bar takes the page's canvas color (--color-bg-canvas) and keeps only the traffic lights.
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.backgroundColor = NSColor(srgbRed: 8 / 255, green: 8 / 255, blue: 8 / 255, alpha: 1)
        window.appearance = NSAppearance(named: .darkAqua)
        window.minSize = NSSize(width: 880, height: 560)
        window.isReleasedWhenClosed = false
        window.delegate = self
        window.center()

        let menu = NSMenu()
        menu.addItem(withTitle: "Open fatfish", action: #selector(open), keyEquivalent: "").target = self
        let shot = menu.addItem(withTitle: "Capture front window", action: #selector(capture), keyEquivalent: "f")
        shot.keyEquivalentModifierMask = [.control, .option, .command]
        shot.target = self
        menu.addItem(withTitle: "Quit", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        // The fish silhouette from the bundle, drawn as a template so it follows the menu bar's color.
        let icon = NSImage(named: "MenuBarIcon") ?? NSImage(systemSymbolName: "fish", accessibilityDescription: nil)
        icon?.isTemplate = true
        icon?.accessibilityDescription = "fatfish"
        item.button?.image = icon
        item.menu = menu

        // A menu-bar app has no visible main menu, but its key equivalents still route text editing.
        let edit = NSMenu(title: "Edit")
        for (title, action, key) in [
            ("Cut", #selector(NSText.cut(_:)), "x"), ("Copy", #selector(NSText.copy(_:)), "c"),
            ("Paste", #selector(NSText.paste(_:)), "v"), ("Select All", #selector(NSText.selectAll(_:)), "a"),
            ("Close", #selector(NSWindow.performClose(_:)), "w"),
            ("Quit", #selector(NSApplication.terminate(_:)), "q"),
        ] {
            edit.addItem(withTitle: title, action: action, keyEquivalent: key)
        }
        let editItem = NSMenuItem()
        editItem.submenu = edit
        NSApp.mainMenu = NSMenu()
        NSApp.mainMenu?.addItem(editItem)

        hotKeyPressed = { [weak self] in self?.capture() }
        var pressed = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        InstallEventHandler(GetApplicationEventTarget(), { _, _, _ in
            MainActor.assumeIsolated { hotKeyPressed?() }
            return noErr
        }, 1, &pressed, nil, nil)
        var hotKey: EventHotKeyRef?
        RegisterEventHotKey(
            UInt32(kVK_ANSI_F), UInt32(controlKey | optionKey | cmdKey),
            EventHotKeyID(signature: 0x6666_7368, id: 1), GetApplicationEventTarget(), 0, &hotKey)
        if let front = NSWorkspace.shared.frontmostApplication,
            front.bundleIdentifier != Bundle.main.bundleIdentifier
        {
            lastExternalApp = front
        }
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(appActivated(_:)),
            name: NSWorkspace.didActivateApplicationNotification, object: nil)
        open()
    }

    @objc private func appActivated(_ note: Notification) {
        guard let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
            app.bundleIdentifier != Bundle.main.bundleIdentifier
        else { return }
        lastExternalApp = app
    }

    @objc private func capture() {
        guard trusted(prompt: true) else {
            return flash("Allow fatfish in System Settings, Privacy & Security, Accessibility")
        }
        let fallback = lastExternalApp
        DispatchQueue.global(qos: .userInitiated).async {
            let result = captureAndStore(fallback: fallback)
            DispatchQueue.main.async {
                self.flash(result.message)
                self.web?.evaluateJavaScript("refresh()")
            }
        }
    }

    /// The menu bar says what a capture did, for a few seconds.
    private func flash(_ text: String) {
        item.button?.title = " " + text
        DispatchQueue.main.asyncAfter(deadline: .now() + 3) { self.item.button?.title = "" }
    }

    func applicationShouldHandleReopen(_: NSApplication, hasVisibleWindows _: Bool) -> Bool {
        open()
        return false
    }

    func windowWillClose(_: Notification) {
        guard let web else { return }
        web.stopLoading()
        web.navigationDelegate = nil
        web.configuration.userContentController.removeScriptMessageHandler(
            forName: "fatfish", contentWorld: .page)
        window.contentView = nil
        self.web = nil
    }

    @objc private func open() {
        if web == nil { attachWebView() }
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
    }

    func userContentController(
        _: WKUserContentController, didReceive message: WKScriptMessage,
        replyHandler: @escaping (Any?, String?) -> Void
    ) {
        guard let action = arguments(message.body) else { return replyHandler(nil, "unknown command") }
        switch action {
        case .capabilities:
            replyHandler(["code": 0, "out": "{\"capture\":true}", "err": ""], nil)
        case .capture:
            guard trusted(prompt: true) else {
                let message = "Allow fatfish in System Settings, Privacy & Security, Accessibility"
                flash(message)
                replyHandler(["code": 1, "out": "", "err": message], nil)
                return
            }
            let fallback = lastExternalApp
            DispatchQueue.global(qos: .userInitiated).async {
                let result = captureAndStore(fallback: fallback)
                DispatchQueue.main.async {
                    self.flash(result.message)
                    replyHandler(result.reply, nil)
                }
            }
        case .cli(let args):
            DispatchQueue.global(qos: .userInitiated).async {
                let result = run(args)
                DispatchQueue.main.async { replyHandler(result, nil) }
            }
        }
    }

    // FATFISH_APP_SNAPSHOT=out.png: write the rendered window once the page is ready, then quit.
    func webView(_: WKWebView, didFinish _: WKNavigation!) {
        guard let path = ProcessInfo.processInfo.environment["FATFISH_APP_SNAPSHOT"] else { return }
        snapshot(to: URL(fileURLWithPath: path), tries: 50)
    }

    private func snapshot(to url: URL, tries: Int) {
        guard let web else { return }
        web.evaluateJavaScript("document.documentElement.dataset.ready") { ready, _ in
            guard ready as? String == "1" || tries == 0 else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { self.snapshot(to: url, tries: tries - 1) }
                return
            }
            self.web?.takeSnapshot(with: nil) { image, _ in
                let png = image.flatMap { NSBitmapImageRep(data: $0.tiffRepresentation!) }?
                    .representation(using: .png, properties: [:])
                try? png?.write(to: url)
                NSApp.terminate(nil)
            }
        }
    }
}
