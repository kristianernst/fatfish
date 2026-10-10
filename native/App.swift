import AppKit
import WebKit

// The fatfish window: ui/space/app.html over the installed fatfish CLI. The page asks for one of
// four fixed commands; init and forget stay in the terminal. Nothing listens on a port.

private let cli = FileManager.default.homeDirectoryForCurrentUser
    .appendingPathComponent(".local/bin/fatfish")

private func arguments(_ body: Any) -> [String]? {
    guard let message = body as? [String: String] else { return nil }
    switch message["cmd"] {
    case "status": return ["status", "--json"]
    case "recent": return ["recent", "--json", "--limit", "20"]
    case "search":
        let terms = (message["terms"] ?? "").split(separator: " ").map(String.init)
        return ["search", "--json", "--limit", "20"] + terms
    case "note": return message["text"].map { ["ingest", "--feeder", "note", "--text", $0] }
    default: return nil
    }
}

private func run(_ arguments: [String]) -> [String: Any] {
    let process = Process()
    process.executableURL = cli
    process.arguments = arguments
    let out = Pipe()
    let err = Pipe()
    process.standardOutput = out
    process.standardError = err
    do {
        try process.run()
    } catch {
        return ["code": 127, "out": "", "err": "fatfish isn't installed at ~/.local/bin/fatfish."]
    }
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

/// Serves the bundled ui/ folder at fatfish://app/ so the page can fetch its fixtures.
private final class Files: NSObject, WKURLSchemeHandler {
    private let root = Bundle.main.resourceURL!.appendingPathComponent("ui").standardizedFileURL
    private let types = [
        "html": "text/html", "js": "text/javascript", "css": "text/css",
        "svg": "image/svg+xml", "txt": "text/plain",
    ]

    func webView(_: WKWebView, start task: WKURLSchemeTask) {
        let url = task.request.url!
        let file = root.appendingPathComponent(url.path).standardizedFileURL
        guard file.path.hasPrefix(root.path + "/"), let data = try? Data(contentsOf: file) else {
            task.didFailWithError(URLError(.fileDoesNotExist))
            return
        }
        let type = types[file.pathExtension] ?? "application/octet-stream"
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
            contentRect: NSRect(x: 0, y: 0, width: 1040, height: 720),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered, defer: false)
        window.title = "fatfish"
        window.isReleasedWhenClosed = false
        window.contentView = web
        window.center()

        let menu = NSMenu()
        menu.addItem(withTitle: "Open fatfish", action: #selector(open), keyEquivalent: "").target = self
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
        open()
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
