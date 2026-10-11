import AppKit
import ApplicationServices
import Carbon
import WebKit

// The fatfish window: ui/space/app.html over the installed fatfish CLI. The page asks for one of
// four fixed commands; init and forget stay in the terminal. Nothing listens on a port.
// Control-Option-Command-F (or --capture) stores the front window's text as a window capture,
// only when pressed.

private let cli = FileManager.default.homeDirectoryForCurrentUser
    .appendingPathComponent(".local/bin/fatfish")

private func arguments(_ body: Any) -> [String]? {
    guard let message = body as? [String: String] else { return nil }
    switch message["cmd"] {
    case "status": return ["status", "--json"]
    case "recent": return ["recent", "--json", "--limit", "50", "--snippet-bytes", "2000"]
    case "search":
        let terms = (message["terms"] ?? "").split(separator: " ").map(String.init)
        return ["search", "--json", "--limit", "50", "--snippet-bytes", "2000"] + terms
    case "note": return message["text"].map { ["ingest", "--feeder", "note", "--text", $0] }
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
    input.fileHandleForWriting.write(Data((stdin ?? "").utf8))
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

// ingest refuses text over 32 KiB; JSON escaping happens after this cut.
private let maxText = 30 * 1024

private func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
    var value: AnyObject?
    return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}

/// The front window as one ingest line: its title and accessibility text, with the app's name as
/// the locator. Secure text fields are skipped; ingest's secret check still runs on the rest.
private func captureLine() -> Result<String, CaptureError> {
    guard let front = NSWorkspace.shared.frontmostApplication,
        front.bundleIdentifier != Bundle.main.bundleIdentifier
    else { return .failure(.noWindow) }
    let app = AXUIElementCreateApplication(front.processIdentifier)
    AXUIElementSetMessagingTimeout(app, 1)
    // Chromium and Electron build their web accessibility tree only when a client asks.
    AXUIElementSetAttributeValue(app, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    guard let window = attribute(app, kAXFocusedWindowAttribute) else { return .failure(.noWindow) }
    let root = window as! AXUIElement
    var lines = [attribute(root, kAXTitleAttribute) as? String ?? ""]
    var bytes = 0
    var stack = [root]
    var visited = 0
    while let element = stack.popLast(), visited < 20_000, bytes < maxText {
        visited += 1
        if attribute(element, kAXSubroleAttribute) as? String == kAXSecureTextFieldSubrole { continue }
        if let value = attribute(element, kAXValueAttribute) as? String {
            let line = value.trimmingCharacters(in: .whitespacesAndNewlines)
            if !line.isEmpty, line != lines.last {
                lines.append(line)
                bytes += line.utf8.count + 1
            }
        }
        stack += (attribute(element, kAXChildrenAttribute) as? [AXUIElement] ?? []).reversed()
    }
    var text = lines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    if text.utf8.count > maxText {
        var end = text.utf8.index(text.utf8.startIndex, offsetBy: maxText)
        while end.samePosition(in: text) == nil { end = text.utf8.index(before: end) }
        text = String(text[..<end])
    }
    guard !text.isEmpty else { return .failure(.noText) }
    let name = front.localizedName ?? front.bundleIdentifier ?? "app"
    let line: [String: Any] = [
        "v": 1, "feeder": "window", "text": text, "locator": name.replacingOccurrences(of: "/", with: "-"),
    ]
    let json = try! JSONSerialization.data(withJSONObject: line)
    return .success(String(decoding: json, as: UTF8.self) + "\n")
}

private enum CaptureError: Error {
    case noWindow, noText

    var message: String {
        switch self {
        case .noWindow: return "No window in front"
        case .noText: return "No text in the front window"
        }
    }
}

/// One capture, stored: what the menu bar says afterwards.
private func captureAndStore() -> String {
    switch captureLine() {
    case .failure(let error): return error.message
    case .success(let line):
        let result = run(["ingest"], stdin: line)
        let out = (result["out"] as? String ?? "").split(separator: "\n").first.map(String.init) ?? ""
        let reply = (try? JSONSerialization.jsonObject(with: Data(out.utf8))) as? [String: Any]
        if reply?["status"] as? String == "ok" { return "Captured" }
        if reply?["code"] as? String == "secret_detected" { return "Not saved: it looks like a secret" }
        let err = (result["err"] as? String ?? "").split(separator: "\n").first.map(String.init)
        return "Not saved: \(reply?["code"] as? String ?? err ?? "unknown")"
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
        "svg": "image/svg+xml", "txt": "text/plain",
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
final class App: NSObject, NSApplicationDelegate, WKScriptMessageHandlerWithReply,
    WKNavigationDelegate
{
    private var window: NSWindow!
    private var web: WKWebView!
    private var item: NSStatusItem!

    static func main() {
        if CommandLine.arguments.contains("--capture") {
            guard trusted(prompt: true) else {
                print("Allow fatfish in System Settings, Privacy & Security, Accessibility")
                exit(1)
            }
            let said = captureAndStore()
            print(said)
            exit(said == "Captured" ? 0 : 1)
        }
        let app = NSApplication.shared
        let delegate = App()
        app.delegate = delegate
        app.run()
    }

    func applicationDidFinishLaunching(_: Notification) {
        let config = WKWebViewConfiguration()
        config.setURLSchemeHandler(Files(), forURLScheme: "fatfish")
        config.userContentController.addScriptMessageHandler(self, contentWorld: .page, name: "fatfish")
        web = WKWebView(frame: .zero, configuration: config)
        web.navigationDelegate = self
        web.load(URLRequest(url: URL(string: "fatfish://app/app.html")!))

        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1240, height: 820),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered, defer: false)
        window.title = "fatfish"
        window.isReleasedWhenClosed = false
        window.contentView = web
        window.center()

        let menu = NSMenu()
        menu.addItem(withTitle: "Open fatfish", action: #selector(open), keyEquivalent: "").target = self
        let shot = menu.addItem(withTitle: "Capture front window", action: #selector(capture), keyEquivalent: "f")
        shot.keyEquivalentModifierMask = [.control, .option, .command]
        shot.target = self
        menu.addItem(withTitle: "Quit", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.image = NSImage(systemSymbolName: "fish", accessibilityDescription: "fatfish")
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
        open()
    }

    @objc private func capture() {
        guard trusted(prompt: true) else {
            return flash("Allow fatfish in System Settings, Privacy & Security, Accessibility")
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let said = captureAndStore()
            DispatchQueue.main.async {
                self.flash(said)
                self.web.evaluateJavaScript("refresh()")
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

    @objc private func open() {
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
    }

    func userContentController(
        _: WKUserContentController, didReceive message: WKScriptMessage,
        replyHandler: @escaping (Any?, String?) -> Void
    ) {
        guard let args = arguments(message.body) else { return replyHandler(nil, "unknown command") }
        DispatchQueue.global(qos: .userInitiated).async {
            let result = run(args)
            DispatchQueue.main.async { replyHandler(result, nil) }
        }
    }

    // FATFISH_APP_SNAPSHOT=out.png: write the rendered window once the page is ready, then quit.
    func webView(_: WKWebView, didFinish _: WKNavigation!) {
        guard let path = ProcessInfo.processInfo.environment["FATFISH_APP_SNAPSHOT"] else { return }
        snapshot(to: URL(fileURLWithPath: path), tries: 50)
    }

    private func snapshot(to url: URL, tries: Int) {
        web.evaluateJavaScript("document.documentElement.dataset.ready") { ready, _ in
            guard ready as? String == "1" || tries == 0 else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { self.snapshot(to: url, tries: tries - 1) }
                return
            }
            self.web.takeSnapshot(with: nil) { image, _ in
                let png = image.flatMap { NSBitmapImageRep(data: $0.tiffRepresentation!) }?
                    .representation(using: .png, properties: [:])
                try? png?.write(to: url)
                NSApp.terminate(nil)
            }
        }
    }
}
